// SPDX-License-Identifier: AGPL-3.0-only
//! Runs inside real_heterogeneous_verify_runtime_e2e against its live web host.
//! The only work executed is a deterministic Git check. No model is invoked.
use std::path::Path;
use std::process::{Command, Stdio};

use nola_tools::{ToolContext, ToolRegistry};
use serde_json::{json, Value};

pub(super) fn check(
    store: &nola_store::Store,
    registry: &ToolRegistry,
    client: &reqwest::blocking::Client,
    host: &str,
    host_token: &str,
    [worker_a, worker_b]: [&str; 2],
    repo: &Path,
) {
    const A: &str = "mac-worker-a";
    const B: &str = "mac-worker-b";
    let home = tempfile::tempdir().unwrap();
    let suite = nola_modules::ModulesSuite::new(
        store.clone(),
        repo.to_owned(),
        Some(home.path().to_owned()),
    );
    let daemon = |cmd: &str, args: Value| {
        nola_app::daemon::dispatch_command(store, &suite, cmd, &args).unwrap()
    };
    let create_bot = |name: &str| {
        daemon(
            "bot_upsert",
            json!({"name":name, "description":"assignment-duty-only"}),
        )["bot"]["id"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let main = create_bot("Coordinator");
    let reviewer = create_bot("Reviewer");
    let conversation = daemon("bot_conversation_create", json!({"bot_id":main}));
    let owner = conversation["conversation_id"].as_str().unwrap();
    let ctx = ToolContext::new(repo).with_session_id(owner);
    let invoke = |args: Value| {
        let result = registry.execute("verify_work", &ctx, args);
        assert!(
            !result.is_error,
            "{}",
            result.payload.to_model_value()["message"]
        );
        result.payload.to_model_value()
    };
    let reject = |sender: &ToolContext, args: Value, expected: &str| {
        let result = registry.execute("verify_work", sender, args);
        assert!(result.is_error, "incorrectly accepted {expected} case");
        assert_eq!(result.payload.to_model_value()["error"], expected);
    };
    let cli = |node: &str, token: &str, tasks: &str| {
        let dir = home.path().join(node);
        std::fs::create_dir_all(&dir).unwrap();
        let status = Command::new(env!("CARGO_BIN_EXE_nola"))
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap())
            .env("HOME", &dir)
            .env("NOLA_HOME", &dir)
            .env("NOLA_WORKER_TOKEN", token)
            .current_dir(&dir)
            .args([
                "worker",
                "--host",
                host,
                "--cap",
                "headless",
                "--tasks",
                tasks,
                "--once",
                "--work-dir",
            ])
            .arg(dir.join("slots"))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .unwrap();
        assert!(status.success(), "nola worker failed on {node}: {status}");
    };
    // Both real workers have the same OS, capability and model source.
    cli(A, worker_a, "all");
    cli(B, worker_b, "all");
    let nodes = invoke(json!({"action":"nodes"}));
    let bots = nodes["bots"].as_array().unwrap();
    assert!(bots.iter().all(|b| b["bot_id"] != main));
    assert!(bots.iter().any(|b| b["bot_id"] == reviewer));
    for id in [A, B] {
        assert!(nodes["workers"].as_array().unwrap().iter().any(|n| {
            n["node_id"] == id && n["target"] == format!("{}:headless", std::env::consts::OS) && n["assignment_protocol"] == 1
        }));
    }

    let command =
        json!({"target_os":std::env::consts::OS,"target_cap":"headless","command":"cat src/hello.txt"});
    let pin = json!({"kind":"node","target_node_id":A});
    let mut pinned = command.clone();
    pinned["assignment"] = pin.clone();
    let dispatch = |check: &Value| json!({"action":"dispatch","checks":[check]});
    let goal = |assignment: Value| {
        json!({
            "target_os":std::env::consts::OS,"target_cap":"headless","goal":"Review this label.","assignment":assignment
        })
    };
    // Lineage must be checked in the store even for a mobile-style UUID and
    // even when the client uses its uppercase spelling.
    let mut child = store.get_session(owner).unwrap().unwrap();
    child.id = nola_types::new_id();
    store.upsert_session(&child).unwrap();
    nola_store::conversation_access::bind_child(store, &child.id, owner).unwrap();
    for id in [child.id.clone(), child.id.to_ascii_uppercase()] {
        let child_ctx = ToolContext::new(repo).with_session_id(id);
        reject(&child_ctx, json!({"action":"nodes"}), "spawn_gate_rejected");
        reject(&child_ctx, dispatch(&pinned), "spawn_gate_rejected");
    }
    for identity in [
        json!(null),
        json!({"bot_id":reviewer}),
        json!({"kind":"bot"}),
        json!({"kind":"bot","bot_id":reviewer,"name":"Forged"}),
        json!({"kind":"role","name":"  "}),
        json!({"kind":"role","name":"Reviewer","target_node_id":null}),
        json!({"kind":"node"}),
        json!({"kind":"node","target_node_id":A,"bot_id":reviewer}),
        json!({"kind":"node_bot","bot_id":reviewer}),
    ] {
        reject(&ctx, dispatch(&goal(identity)), "invalid_params");
    }
    for identity in [
        json!({"kind":"bot","bot_id":main}),
        json!({"kind":"bot","bot_id":"nonexistent-bot"}),
        json!({"kind":"node_bot","bot_id":reviewer,"target_node_id":A}),
        json!({"kind":"node","target_node_id":"offline-device"}),
    ] {
        reject(&ctx, dispatch(&goal(identity)), "spawn_gate_rejected");
    }
    for (key, value) in [
        ("assignment", pin.clone()),
        ("bot_id", json!(reviewer)),
        ("target_node_id", json!(A)),
    ] {
        let mut args = dispatch(&command);
        args[key] = value.clone();
        reject(&ctx, args, "invalid_params");
        let mut spec = command.clone();
        spec["mode"] = json!("deterministic_job");
        spec["access"] = json!("read_only");
        spec["subtask_id"] = json!("misplaced");
        spec[key] = value;
        let response = client
            .post(format!("{host}/api/verify/runs"))
            .bearer_auth(host_token)
            .json(&json!({"conversation_id":owner,"repo_root":repo,"specs":[spec]}))
            .send()
            .unwrap();
        assert_eq!(response.status(), 400);
        assert_eq!(response.json::<Value>().unwrap()["error"], "invalid_params");
    }

    let worker = |action: &str, body: Value| {
        client
            .post(format!("{host}/api/workers/{action}"))
            .bearer_auth(worker_a)
            .json(&body)
            .send()
            .unwrap()
            .error_for_status()
            .unwrap()
            .json::<Value>()
            .unwrap()
    };
    let pull = |protocol: bool| {
        let mut body = json!({"slot_id":0,"lease_protocol":2,"model_source":"host"});
        if protocol {
            body["assignment_protocol"] = json!(1);
        }
        let response = worker("jobs/pull", body);
        assert_eq!(response["ok"], true);
        response.get("job").unwrap().clone()
    };
    let status = |id: &Value| invoke(json!({"action":"status","run_id":id}));
    // Change the saved identity while the job is queued. The actual lease
    // endpoint must fail the stale job without returning a model request.
    let saved = goal(json!({"kind":"bot","bot_id":reviewer,"target_node_id":A}));
    let queued = invoke(dispatch(&saved));
    let job = &queued["jobs"][0];
    assert_eq!(queued["oid"], "");
    assert_eq!(job["assignment"]["name"], "Reviewer");
    assert_eq!(job["status"], "queued");
    let id = &queued["run_id"];
    let snapshot: Value = client
        .get(format!("{host}/api/verify/runs/{}", id.as_str().unwrap()))
        .bearer_auth(host_token)
        .send()
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .unwrap();
    assert_eq!(snapshot["jobs"][0]["assignment"], job["assignment"]);
    assert!(!snapshot.to_string().contains("assignment-duty-only"));
    assert!(pull(false).is_null());
    daemon("bot_upsert", json!({"id":reviewer,"enabled":false}));
    assert!(pull(true).is_null());
    let failed = status(id);
    assert_eq!(failed["jobs"][0]["status"], "failed");
    assert!(failed["jobs"][0]["claimed_by_node_id"].is_null());
    reject(&ctx, dispatch(&saved), "spawn_gate_rejected");

    // Opt-in is required on both heartbeat and pull. A legacy worker can
    // still claim ordinary v2 manual checks past an ineligible assigned job.
    let assigned = invoke(dispatch(&pinned));
    let run_id = &assigned["run_id"];
    assert!(pull(false).is_null());
    worker(
        "heartbeat",
        json!({"capabilities":["headless"],"model_source":"host","max_slots":1,"busy_slots":0}),
    );
    assert!(pull(true).is_null());
    let manual_spec = json!({
        "mode":"deterministic_job","access":"read_only","subtask_id":"manual-v2",
        "target_os":std::env::consts::OS,"target_cap":"headless","command":"cat src/hello.txt"
    });
    let manual: Value = client
        .post(format!("{host}/api/verify/runs"))
        .bearer_auth(host_token)
        .json(&json!({"conversation_id":owner,"repo_root":repo,"specs":[manual_spec]}))
        .send()
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .unwrap();
    let old_claim = pull(false);
    assert_eq!(old_claim["job_id"], manual["jobs"][0]["job_id"]);
    assert!(old_claim["assignment"].is_null());
    let stopped = invoke(json!({"action":"cancel","run_id":old_claim["run_id"]}));
    assert_eq!(stopped["phase"], "CANCELLED");

    cli(B, worker_b, "commands");
    let pending = status(run_id);
    assert_eq!(pending["jobs"][0]["status"], "queued");
    assert!(pending["jobs"][0]["claimed_by_node_id"].is_null());
    cli(A, worker_a, "commands");
    let result = status(run_id);
    let job = &result["jobs"][0];
    assert_eq!(job["status"], "completed");
    assert_eq!(job["assignment"], pin);
    assert_eq!(job["claimed_by_node_id"], A);
    let path = format!("{host}/api/verify/runs/{}", run_id.as_str().unwrap());
    let log = client
        .get(format!(
            "{path}/blobs/{}/{}-0.log",
            job["job_id"].as_str().unwrap(),
            std::env::consts::OS
        ))
        .bearer_auth(host_token)
        .send()
        .unwrap()
        .error_for_status()
        .unwrap()
        .text()
        .unwrap();
    assert!(log.contains("hello v1"));
    // Manual retry cannot strip a device pin from a completed check.
    let retry = client
        .post(format!("{path}/dispatch"))
        .bearer_auth(host_token)
        .json(&json!({"conversation_id":owner,"epoch":result["epoch"],"specs":[manual_spec]}))
        .send()
        .unwrap();
    assert!(!retry.status().is_success());
    assert_eq!(retry.json::<Value>().unwrap()["error"], "invalid_phase");
    assert_eq!(status(run_id)["epoch"], result["epoch"]);

    // A delegated registration may use the default connection only. Verify
    // against a real TLS worker with no inference credentials in the fixture.
    const DEVICE: &str = "default-route-device";
    let pair: Value = client
        .post(format!("{host}/api/verify/tokens"))
        .bearer_auth(host_token)
        .json(
            &json!({"node_id":DEVICE,"os":std::env::consts::OS,"allowed_caps":["headless"],
                      "runner_protocol":3,"model_source":"delegated"}),
        )
        .send()
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .unwrap();
    let tls = &pair["tls"];
    let endpoint = format!("https://127.0.0.1:{}", tls["port"].as_u64().unwrap());
    let exe = Command::new(env!("CARGO_BIN_EXE_nola"))
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap())
        .env("HOME", home.path())
        .env("NOLA_HOME", home.path())
        .env("NOLA_WORKER_TOKEN", pair["token"].as_str().unwrap())
        .current_dir(home.path())
        .args([
            "worker",
            "--host",
            &endpoint,
            "--trust",
            tls["certificate"].as_str().unwrap(),
            "--cap",
            "headless",
            "--tasks",
            "models",
            "--model-source",
            "delegated",
            "--once",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .status()
        .unwrap();
    assert!(exe.success());
    let connections = ["primary", "other"].map(|id| {
        json!({"id":id,
        "endpoint":"https://api.openai.com/v1","protocol":"chat_completions",
        "models":[{"id":"gpt-4.1-mini"}]})
    });
    let config = json!({"llm":{
        "connections":connections,
        "default_model":{"connection":"primary","model":"gpt-4.1-mini"}
    }});
    store
        .set_kv(nola_app::config::KV_APPLIED_CONFIG, &config)
        .unwrap();
    let test_route = |connection: &str| {
        let id = daemon(
            "bot_upsert",
            json!({"name":format!("Route {connection}"),
            "model_override":format!("{connection}:gpt-4.1-mini")}),
        )["bot"]["id"]
            .clone();
        assert!(id.is_string());
        dispatch(&goal(
            json!({"kind":"bot","bot_id":id,"target_node_id":DEVICE}),
        ))
    };
    let accepted = invoke(test_route("primary"));
    assert_eq!(accepted["jobs"][0]["status"], "queued");
    invoke(json!({"action":"cancel","run_id":accepted["run_id"]}));
    reject(&ctx, test_route("other"), "spawn_gate_rejected");
    let revoke = format!(
        "{host}/api/verify/tokens/{}/revoke",
        pair["record"]["token_id"].as_str().unwrap()
    );
    client
        .post(revoke)
        .bearer_auth(host_token)
        .json(&json!({}))
        .send()
        .unwrap()
        .error_for_status()
        .unwrap();
    store
        .delete_kv(nola_app::config::KV_APPLIED_CONFIG)
        .unwrap();
}
