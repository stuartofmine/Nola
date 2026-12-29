// SPDX-License-Identifier: AGPL-3.0-only
//! Work on other computers keeps going through a lost connection and moves on
//! when its worker leaves. Real host, real worker programs, a proxy to unplug.
use super::{isolated_conversation_web, ChildGuard};
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Forwards connections until it is unplugged, and drops every open one then.
fn cable(to: String) -> (String, Arc<AtomicBool>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let unplugged = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&unplugged);
    std::thread::spawn(move || for near in listener.incoming().flatten() {
        if flag.load(Ordering::SeqCst) { continue; }
        let Ok(far) = TcpStream::connect(&to) else { continue };
        for (mut from, mut into) in [(near.try_clone().unwrap(), far.try_clone().unwrap()), (far, near)] {
            let flag = Arc::clone(&flag);
            std::thread::spawn(move || {
                from.set_read_timeout(Some(Duration::from_millis(50))).unwrap();
                let mut chunk = [0u8; 16 * 1024];
                while !flag.load(Ordering::SeqCst) {
                    match from.read(&mut chunk) {
                        Ok(0) => break,
                        Ok(n) => if into.write_all(&chunk[..n]).is_err() { break },
                        Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
                        Err(_) => break,
                    }
                }
                let _ = (from.shutdown(Shutdown::Both), into.shutdown(Shutdown::Both));
            });
        }
    });
    (address, unplugged)
}

#[cfg(unix)]
#[test]
fn real_worker_keeps_its_task_through_an_outage_and_hands_it_over() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().canonicalize().unwrap();
    let (repo, database) = (home.join("repo"), home.join("host.db"));
    std::fs::create_dir(&repo).unwrap();
    std::fs::write(repo.join("a.txt"), "a\n").unwrap();
    for args in [&["init", "-q"][..], &["add", "."], &["-c", "user.name=E2E", "-c", "user.email=e2e@example.org", "commit", "-qm", "a"]] {
        assert!(Command::new("git").current_dir(&repo).args(args).status().unwrap().success());
    }
    let (_host, http, base) = isolated_conversation_web(&home, &database, &repo);
    let post = |path: &str, body: Value| -> Value {
        http.post(format!("{base}{path}")).header("Origin", &base).json(&body).send().unwrap().json().unwrap()
    };
    let token = |node: &str| post("/api/verify/tokens", json!({"node_id": node, "os": std::env::consts::OS, "allowed_caps": ["headless"]}))["token"]
        .as_str().unwrap().to_owned();
    let worker = |address: &str, token: &str, name: &str| ChildGuard(Command::new(env!("CARGO_BIN_EXE_nola"))
        .args(["worker", "--host", address, "--token", token, "--cap", "headless", "--poll-ms", "200", "--work-dir"]).arg(home.join(name))
        .env("HOME", &home).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap());
    let start = |command: &str| {
        let made = post("/api/verify/runs", json!({"conversation_id": "lease", "repo_root": repo, "specs": [{
            "subtask_id": "check", "mode": "deterministic_job", "access": "read_only", "target_os": std::env::consts::OS,
            "target_cap": "headless", "command": command}]}));
        assert_eq!(made["ok"], true, "{made}");
        made["run"]["run_id"].as_str().unwrap().to_owned()
    };
    let job = |run: &str| -> Value {
        http.get(format!("{base}/api/verify/runs/{run}")).header("Origin", &base).send().unwrap().json::<Value>().unwrap()["jobs"][0].clone()
    };
    let until = |run: &str, what: &str, ready: &dyn Fn(&Value) -> bool| {
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            let job = job(run);
            if ready(&job) { return job; }
            assert!(Instant::now() < deadline, "{what}: {job:#}");
            std::thread::sleep(Duration::from_millis(100));
        }
    };
    let online = |node: &str| {
        let deadline = Instant::now() + Duration::from_secs(20);
        while !http.get(format!("{base}/api/verify/nodes")).header("Origin", &base).send().unwrap().text().unwrap().contains(node) {
            assert!(Instant::now() < deadline, "{node} did not register");
            std::thread::sleep(Duration::from_millis(100));
        }
    };

    // The connection is gone for longer than several renewals, also at the moment the task ends.
    let (address, unplugged) = cable(base.trim_start_matches("http://").to_owned());
    let (first, second) = (token("first"), token("second"));
    let mut far = worker(&address, &first, "far");
    online("first");
    let run = start("sleep 5 && echo finished-in-the-dark");
    until(&run, "the task did not start", &|job| job["status"] == "running");
    std::thread::sleep(Duration::from_millis(1500));
    unplugged.store(true, Ordering::SeqCst);
    std::thread::sleep(Duration::from_secs(9));
    let dark = job(&run);
    assert_eq!(dark["status"], "running", "{dark:#}");
    unplugged.store(false, Ordering::SeqCst);
    let done = until(&run, "the result was lost", &|job| job["status"] != "running");
    assert!(done["status"] == "completed" && done["claims"] == 1 && done["summary"].as_str().unwrap().contains("finished-in-the-dark"), "{done:#}");

    // A worker that is shut down gives the task back, and the next one runs it.
    let run = start("sleep 3 && echo second-try");
    until(&run, "the task did not start", &|job| job["claimed_by_node_id"] == "first");
    unsafe { libc::kill(far.0.id() as i32, libc::SIGTERM); }
    let waiting = until(&run, "the task was not given back", &|job| job["status"] != "running");
    assert!(waiting["status"] == "queued" && waiting["claimed_by_node_id"].is_null(), "{waiting:#}");
    let stopped = Instant::now();
    while far.0.try_wait().unwrap().is_none() { assert!(stopped.elapsed() < Duration::from_secs(15), "the worker did not stop"); std::thread::sleep(Duration::from_millis(50)); }
    let near = worker(&base, &second, "near");
    let done = until(&run, "nobody took over", &|job| job["status"] == "completed");
    assert_eq!(done["claimed_by_node_id"], "second");
    drop(near);

    // A task that takes its worker down every time ends instead of going round forever.
    let run = start("true && echo never");
    let store = nola_store::Store::open(&database).unwrap();
    let ask = |path: &str, body: Value| -> Value {
        http.post(format!("{base}/api/workers/{path}")).bearer_auth(&first).json(&body).send().unwrap().json().unwrap()
    };
    ask("heartbeat", json!({"capabilities": ["headless"], "max_slots": 1, "busy_slots": 0}));
    for attempt in 1..=3 {
        let pulled = ask("jobs/pull", json!({"slot_id": 0, "lease_protocol": 2}));
        assert_eq!(pulled["job"]["run_id"], run.as_str(), "attempt {attempt}: {pulled}");
        let id = pulled["job"]["job_id"].as_str().unwrap();
        let mut record: Value = store.get_module_record("verify_job", id).unwrap().unwrap();
        record["lease_expires_at_ms"] = json!(1);
        store.put_module_record("verify_job", id, &record).unwrap();
    }
    assert!(ask("jobs/pull", json!({"slot_id": 0, "lease_protocol": 2}))["job"].is_null());
    let ended = job(&run);
    assert!(ended["status"] == "failed" && ended["summary"].as_str().unwrap().contains("3 workers"), "{ended:#}");
}
