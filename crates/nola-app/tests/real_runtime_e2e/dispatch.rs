// SPDX-License-Identifier: AGPL-3.0-only
//! Work handed to external agents: real nola web, real Git repositories and
//! SQLite, and an agent program that runs the shell lines of its instructions.
use super::{isolated_conversation_web, ChildGuard};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

/// Runs every `$ …` line of the last instruction as a tool call and logs what it was told.
const AGENT: &str = r#"#!/usr/bin/env python3
import json, os, signal, subprocess, sys, time
if "--version" in sys.argv: print("2.0.0 (Claude Code)"); sys.exit(0)
prompt = json.loads(sys.stdin.readline())["message"]["content"]
session = sys.argv[sys.argv.index("--resume") + 1] if "--resume" in sys.argv else "session-" + str(os.getpid())
def say(event): print(json.dumps(event), flush=True)
with open(os.environ["AGENT_LOG"], "a") as log: log.write(json.dumps({"cwd": os.getcwd(), "session": session, "prompt": prompt}) + "\n")
say({"type": "system", "subtype": "init", "session_id": session})
output = ""
for n, line in enumerate(l[2:] for l in prompt.splitlines() if l.startswith("$ ")):
    if line.startswith("fail "): say({"type": "result", "is_error": True, "result": line[5:]}); sys.exit(1)
    if line == "linger": say({"type": "result", "result": "answered"}); os.close(1); time.sleep(60)
    if line == "stubborn": signal.signal(signal.SIGTERM, lambda *_: os.close(1)); line = "sleep 60"
    if line.startswith("drop_once "):
        marker, reason = line[10:].split(" ", 1)
        if not os.path.exists(marker):
            open(marker, "w").close()
            say({"type": "result", "is_error": True, "result": reason})
            os.kill(os.getpid(), 15)
        continue
    say({"type": "assistant", "message": {"content": [{"type": "tool_use", "id": f"t{n}", "name": "Bash", "input": {"command": line}}]}})
    say({"type": "control_request", "request_id": f"r{n}", "request": {"subtype": "can_use_tool", "tool_name": "Bash", "input": {"command": line}, "tool_use_id": f"t{n}"}})
    answer = json.loads(sys.stdin.readline())["response"]["response"]
    if answer["behavior"] == "deny": say({"type": "result", "is_error": True, "result": answer["message"]}); sys.exit(1)
    done = subprocess.run(line, shell=True, stdout=None if line.endswith("&") else subprocess.PIPE, text=True)
    output = (done.stdout or "").strip() or output
    say({"type": "user", "message": {"content": [{"type": "tool_result", "tool_use_id": f"t{n}", "content": done.stdout or "", "is_error": done.returncode != 0}]}})
    if done.returncode: say({"type": "result", "is_error": True, "result": f"'{line}' failed"}); sys.exit(1)
say({"type": "result", "result": output or "done"})
"#;

struct Host { web: Option<ChildGuard>, http: reqwest::blocking::Client, base: String, home: PathBuf, db: PathBuf, log: PathBuf, repo: PathBuf, _temp: tempfile::TempDir }

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git").current_dir(dir).args(["-c", "user.name=E2E", "-c", "user.email=e2e@example.org"]).args(args).output().unwrap();
    assert!(out.status.success(), "git {args:?}: {}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

impl Host {
    fn start() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().canonicalize().unwrap();
        let (repo, db, log) = (home.join("repo"), home.join("nola.db"), home.join("agent.log"));
        std::fs::create_dir(&repo).unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        for (file, text) in [("shared.txt", "one\ntwo\nthree\n"), (".gitignore", "*.tmp\n")] { std::fs::write(repo.join(file), text).unwrap(); }
        git(&repo, &["add", "-A"]);
        git(&repo, &["commit", "-qm", "start"]);
        let agent = home.join("agent.py");
        std::fs::write(&agent, AGENT).unwrap();
        #[cfg(unix)]
        std::fs::set_permissions(&agent, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        let (web, http, base) = isolated_conversation_web(&home, &db, &repo);
        let host = Self { web: Some(web), http, base, home, db, log, repo, _temp: temp };
        let profile = json!({"custom_binary_path": agent, "env_vars": {"AGENT_LOG": host.log}});
        assert!(host.http.put(format!("{}/api/execution-backends/claude_code/profile", host.base)).header("Origin", &host.base)
            .json(&profile).send().unwrap().status().is_success());
        host
    }

    fn post(&self, path: &str, body: Value) -> (u16, Value) {
        let res = self.http.post(format!("{}/api/orchestration/{path}", self.base)).header("Origin", &self.base).json(&body).send().unwrap();
        (res.status().as_u16(), res.json().unwrap_or(Value::Null))
    }

    fn dispatch(&self, root: &Path, policy: &str, items: Value) -> (String, Value) {
        let items: Vec<Value> = items.as_array().unwrap().iter().map(|item| {
            let mut item = item.clone();
            item["title"] = item["id"].clone();
            if item["backend"].is_null() { item["backend"] = json!("claude_code"); }
            item
        }).collect();
        let (status, made) = self.post("runs", json!({"title": "E2E", "workspace_root": root, "merge_policy": policy, "items": items}));
        assert_eq!(status, 200, "{made}");
        (made["run"]["id"].as_str().unwrap().to_owned(), made)
    }

    fn run(&self, id: &str) -> Value {
        self.http.get(format!("{}/api/orchestration/runs/{id}?locale=zh-Hans", self.base)).header("Origin", &self.base).send().unwrap().json().unwrap()
    }

    fn until(&self, id: &str, what: &str, ready: impl Fn(&Value) -> bool) -> Value {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let run = self.run(id);
            if ready(&run) { return run; }
            assert!(Instant::now() < deadline, "{what}: {run:#}");
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn finished(&self, id: &str) -> Value { self.until(id, "run did not end", |run| run["run"]["status"] != "running") }

    fn diff(&self, work: &str) -> Value {
        self.http.get(format!("{}/api/orchestration/work/{work}/diff", self.base)).header("Origin", &self.base).send().unwrap().json().unwrap()
    }

    fn told(&self) -> Vec<Value> {
        std::fs::read_to_string(&self.log).unwrap_or_default().lines().map(|line| serde_json::from_str(line).unwrap()).collect()
    }

    fn assert_no_copies(&self) {
        assert_eq!(git(&self.repo, &["worktree", "list"]).lines().count(), 1, "worktrees left behind");
        assert_eq!(git(&self.repo, &["branch", "--list", "nola-agent/*"]), "", "branches left behind");
    }
}

fn item<'a>(run: &'a Value, title: &str) -> &'a Value {
    run["work_items"].as_array().unwrap().iter().find(|item| item["title"] == title).unwrap_or_else(|| panic!("no {title} in {run:#}"))
}
fn id(run: &Value, title: &str) -> String { item(run, title)["id"].as_str().unwrap().to_owned() }
fn text(value: &Value) -> &str { value.as_str().unwrap_or_default() }
fn names(actions: &Value) -> Vec<String> { actions.as_array().unwrap().iter().map(|a| format!("{} {}", text(&a["id"]), text(&a["label"]))).collect() }

#[test]
fn real_dispatch_builds_on_unmerged_results_and_merges_them() {
    let host = Host::start();
    std::fs::write(host.repo.join("draft.txt"), "not committed\n").unwrap();
    let (run, made) = host.dispatch(&host.repo, "cautious", json!([
        {"id": "api", "prompt": "$ echo api > api.txt && sed -i.tmp 's/one/ONE/' shared.txt"},
        {"id": "ui", "prompt": "$ cat api.txt > ui.txt", "depends_on": ["api"]},
        {"id": "review", "prompt": "Read it.", "workspace_mode": "inherit", "depends_on": ["api"]},
        {"id": "look", "prompt": "$ cat shared.txt"},
    ]));
    assert_eq!(made["uncommitted_files"], json!(["draft.txt"]), "{made}");
    let done = host.finished(&run);
    assert_eq!(done["run"]["status"], "completed", "{done:#}");
    for (title, status) in [("api", "ready_to_merge"), ("ui", "ready_to_merge"), ("review", "completed"), ("look", "completed")] {
        assert_eq!(item(&done, title)["status"], status, "{title}: {done:#}");
    }
    let api = item(&done, "api");
    assert_eq!((&api["files_changed"], &api["steps"]), (&json!(2), &json!(1)), "{api:#}");
    // Every client shows these words and actions as they are.
    let mut shown = api["view"].clone();
    let actions = shown.as_object_mut().unwrap().remove("actions").unwrap();
    assert_eq!(names(&actions), ["merge 合并", "diff 查看改动", "continue 继续", "discard 放弃"]);
    assert_eq!((&actions[0]["confirm"], &actions[3]["confirm"]["title"]), (&Value::Null, &json!("放弃这项成果？")), "{actions}");
    assert_eq!(shown, json!({"status": "待合并", "tone": "attention", "agent": "Claude Code", "progress": null,
        "files": "2 个文件", "notice": null}));
    assert_eq!(done["run"]["view"], json!({"status": "待合并", "tone": "attention", "count": null, "actions": []}));
    assert!(item(&done, "look")["worktree_path"].is_null(), "an item without changes gives its copy back");
    let told = host.told();
    let review = told.iter().find(|entry| text(&entry["prompt"]).contains("Read it.")).unwrap();
    assert!(text(&review["prompt"]).contains(text(&api["worktree_path"])), "a reviewer must learn where the changes are: {review}");

    // New files are part of a diff, changes made meanwhile in the workspace are not.
    std::fs::write(host.repo.join("later.txt"), "later\n").unwrap();
    git(&host.repo, &["add", "later.txt"]);
    git(&host.repo, &["commit", "-qm", "later"]);
    // The Mac asks for the runs of the project it shows.
    let store = nola_store::Store::open(&host.db).unwrap();
    let suite = std::sync::Arc::new(nola_modules::ModulesSuite::new(store.clone(), host.repo.clone(), Some(host.home.clone())));
    for (folder, count) in [(host.repo.clone(), 1), (host.repo.join(".git"), 1), (host.home.join("other"), 0)] {
        let listed = nola_app::daemon::dispatch_command(&store, &suite, "orchestration_list", &json!({"workspace_root": folder})).unwrap();
        assert_eq!(listed["runs"].as_array().unwrap().len(), count, "{}", folder.display());
    }
    let diff = host.diff(&id(&done, "api"));
    let patch = text(&diff["diff_patch"]);
    assert!(patch.contains("api.txt") && patch.contains("+ONE") && !patch.contains("later.txt"), "{diff:#}");
    let diff = host.diff(&id(&done, "ui"));
    assert!(text(&diff["diff_patch"]).contains("ui.txt") && !text(&diff["diff_patch"]).contains("shared.txt"), "{diff:#}");

    let (status, body) = host.post(&format!("work/{}/discard", id(&done, "api")), json!({"locale": "zh-Hans"}));
    assert!(status == 409 && body["message"] == "“ui”基于此成果。请先合并或放弃该任务。", "a result in use must not be discarded: {body}");
    // The result of `ui` contains that of `api`, so one merge settles both.
    let (status, merged) = host.post(&format!("work/{}/merge", id(&done, "ui")), json!({}));
    assert_eq!((status, &merged["work_item"]["status"]), (200, &json!("merged")), "{merged}");
    let after = host.run(&run);
    assert_eq!(item(&after, "api")["status"], "merged", "{after:#}");
    assert_eq!(std::fs::read_to_string(host.repo.join("ui.txt")).unwrap(), "api\n");
    assert_eq!(std::fs::read_to_string(host.repo.join("draft.txt")).unwrap(), "not committed\n");
    assert!(!host.repo.join("shared.txt.tmp").exists());
    host.assert_no_copies();

    // The agent continues its own conversation, in a new copy at the same place.
    let (status, queued) = host.post(&format!("work/{}/followup", id(&done, "ui")), json!({"prompt": "$ echo more >> ui.txt"}));
    assert_eq!((status, &queued["work_item"]["status"]), (200, &json!("queued")), "{queued}");
    let again = host.finished(&run);
    assert_eq!(item(&again, "ui")["status"], "ready_to_merge", "{again:#}");
    let told = host.told();
    let first = told.iter().find(|entry| text(&entry["prompt"]).contains("cat api.txt")).unwrap();
    let last = told.last().unwrap();
    assert_eq!((&last["session"], &last["cwd"], text(&last["prompt"])), (&first["session"], &first["cwd"], "$ echo more >> ui.txt"));
}

#[test]
fn real_dispatch_merge_keeps_the_users_work() {
    let host = Host::start();
    let (run, _) = host.dispatch(&host.repo, "cautious", json!([
        {"id": "a", "prompt": "$ sed -i.tmp 's/two/A/' shared.txt"},
        {"id": "b", "prompt": "$ sed -i.tmp 's/two/B/' shared.txt"},
        {"id": "moved", "prompt": "$ git checkout -q -b mine && echo mine > mine.txt && git add mine.txt && git -c user.name=x -c user.email=x@y commit -qm mine"},
    ]));
    let done = host.finished(&run);
    // A merge the user has open must survive.
    git(&host.repo, &["checkout", "-q", "-b", "other"]);
    std::fs::write(host.repo.join("shared.txt"), "one\nother\nthree\n").unwrap();
    git(&host.repo, &["commit", "-qam", "other"]);
    git(&host.repo, &["checkout", "-q", "main"]);
    std::fs::write(host.repo.join("shared.txt"), "one\nmain\nthree\n").unwrap();
    git(&host.repo, &["commit", "-qam", "main"]);
    assert!(!Command::new("git").current_dir(&host.repo).args(["merge", "other"]).output().unwrap().status.success());
    let (status, body) = host.post(&format!("work/{}/merge", id(&done, "moved")), json!({"locale": "en"}));
    assert!(status == 409 && body.to_string().contains("unfinished merge"), "{status} {body}");
    assert!(host.repo.join(".git/MERGE_HEAD").exists(), "the user's merge was aborted");
    git(&host.repo, &["merge", "--abort"]);

    // A conflict names the file and changes nothing.
    let head = git(&host.repo, &["rev-parse", "HEAD"]);
    let (status, body) = host.post(&format!("work/{}/merge", id(&done, "a")), json!({}));
    assert!(status == 409 && body.to_string().contains("shared.txt"), "{status} {body}");
    assert_eq!((git(&host.repo, &["rev-parse", "HEAD"]), git(&host.repo, &["status", "--porcelain", "-uno"])), (head, String::new()));
    assert_eq!(item(&host.run(&run), "a")["status"], "ready_to_merge");

    // The reader's own open changes are named, whether Git knows the file or not.
    std::fs::write(host.repo.join("mine.txt"), "not yet committed\n").unwrap();
    let (status, body) = host.post(&format!("work/{}/merge", id(&done, "moved")), json!({"locale": "zh-Hans"}));
    assert!(status == 409 && text(&body["message"]).starts_with("你在相同文件里有未提交的改动：mine.txt。"), "{status} {body}");
    assert_eq!(std::fs::read_to_string(host.repo.join("mine.txt")).unwrap(), "not yet committed\n");
    std::fs::remove_file(host.repo.join("mine.txt")).unwrap();

    // Its folder can be deleted: the commit of an agent that switched branches is still there.
    let moved = id(&done, "moved");
    std::fs::remove_dir_all(text(&item(&done, "moved")["worktree_path"])).unwrap();
    assert!(text(&host.diff(&moved)["diff_patch"]).contains("mine.txt"));
    std::fs::remove_dir_all(text(&item(&done, "moved")["worktree_path"])).unwrap();
    let (status, body) = host.post(&format!("work/{}/merge", id(&done, "moved")), json!({}));
    assert_eq!(status, 200, "{body}");
    assert_eq!(std::fs::read_to_string(host.repo.join("mine.txt")).unwrap(), "mine\n");
    for title in ["a", "b"] {
        assert_eq!(host.post(&format!("work/{}/discard", id(&done, title)), json!({})).0, 200);
    }
    host.assert_no_copies();
}

/// An agent can close its output and stay, after its answer or when it is told to stop.
#[test]
fn real_dispatch_ends_an_agent_that_does_not_leave() {
    let host = Host::start();
    let (run, _) = host.dispatch(&host.repo, "allow_all", json!([{"id": "stays", "prompt": "$ echo made > made.txt\n$ linger"}]));
    let started = Instant::now();
    let done = host.finished(&run);
    assert_eq!((&item(&done, "stays")["status"], started.elapsed() < Duration::from_secs(25)), (&json!("merged"), true), "{done:#}");

    let (run, _) = host.dispatch(&host.repo, "cautious", json!([{"id": "slow", "prompt": "$ echo part > part.txt\n$ stubborn"}]));
    let live = host.until(&run, "no live progress", |run| item(run, "slow")["steps"] == 2);
    assert_eq!(host.post(&format!("runs/{run}/cancel"), json!({})).0, 200);
    let (status, body) = host.post(&format!("work/{}/followup", id(&live, "slow")), json!({"prompt": "$ echo done > done.txt"}));
    assert_eq!(status, 200, "{body}");
    assert_eq!(item(&host.finished(&run), "slow")["status"], "ready_to_merge");
}

#[test]
fn real_dispatch_recovers_from_failures_and_lost_connections() {
    let host = Host::start();
    let once = host.home.join("once");
    let (run, _) = host.dispatch(&host.repo, "allow_all", json!([
        {"id": "broken", "prompt": "$ echo begun > begun.txt\n$ fail the compiler is missing"},
        {"id": "next", "prompt": "$ cat fixed.txt > next.txt", "depends_on": ["broken"]},
        {"id": "last", "prompt": "$ cat next.txt > last.txt", "depends_on": ["next"]},
        {"id": "flaky", "prompt": format!("$ echo half > half.txt\n$ drop_once {} API Error: 529 overloaded", once.display())},
        {"id": "server", "prompt": "$ echo up > server.txt\n$ sleep 25 &"},
    ]));
    let started = Instant::now();
    let done = host.finished(&run);
    assert!(started.elapsed() < Duration::from_secs(20), "a server the agent left running must not hold the task");
    assert_eq!(done["run"]["status"], "partial_failed", "{done:#}");
    for (title, status) in [("broken", "failed"), ("next", "cancelled"), ("last", "cancelled"), ("flaky", "merged"), ("server", "merged")] {
        assert_eq!(item(&done, title)["status"], status, "{title}: {done:#}");
    }
    assert!(text(&item(&done, "broken")["error"]).contains("the compiler is missing"));
    // What it began can be looked at before it goes on or is given up.
    assert_eq!(item(&done, "broken")["view"]["files"], "1 个文件", "{done:#}");
    assert_eq!(names(&item(&done, "broken")["view"]["actions"]), ["diff 查看改动", "continue 继续", "discard 放弃"]);
    assert!(text(&host.diff(&id(&done, "broken"))["diff_patch"]).contains("+begun"));
    assert_eq!(item(&done, "next")["view"]["notice"], json!({"text": "所依赖的任务未完成，已跳过。", "tone": "muted"}));
    assert!(host.told().iter().any(|entry| text(&entry["prompt"]).starts_with("The connection was interrupted")), "{:?}", host.told());

    // Fixing the failed task also runs what was skipped because of it.
    let (status, body) = host.post(&format!("work/{}/followup", id(&done, "broken")), json!({"prompt": "$ echo fixed > fixed.txt"}));
    assert_eq!(status, 200, "{body}");
    let done = host.finished(&run);
    assert_eq!(done["run"]["status"], "completed", "{done:#}");
    assert_eq!(std::fs::read_to_string(host.repo.join("last.txt")).unwrap(), "fixed\n");
    host.assert_no_copies();
}

#[test]
fn real_dispatch_shows_progress_and_survives_a_stop() {
    let mut host = Host::start();
    let busy = json!([{"id": "slow", "prompt": "$ echo part > part.txt\n$ sleep 60"}, {"id": "after", "prompt": "$ true", "depends_on": ["slow"]}]);
    let (run, _) = host.dispatch(&host.repo, "cautious", busy.clone());
    let live = host.until(&run, "no live progress", |run| item(run, "slow")["steps"] == 2);
    assert_eq!((&item(&live, "slow")["status"], &item(&live, "slow")["active_tool"]), (&json!("running"), &json!("Bash")), "{live:#}");
    assert_eq!((&item(&live, "slow")["view"]["progress"], &item(&live, "after")["view"]["progress"]), (&json!("运行命令 · 2 步"), &json!("等待“slow”")));
    assert_eq!(names(&live["run"]["view"]["actions"]), ["cancel 停止"]);
    let work = id(&live, "slow");
    let (status, body) = host.post(&format!("work/{work}/followup"), json!({"prompt": "$ true"}));
    assert!(status != 200 && body.to_string().contains("仍在运行"), "{body}");
    assert_eq!(host.post(&format!("runs/{run}/cancel"), json!({})).0, 200);
    let stopped = host.run(&run);
    assert_eq!((&stopped["run"]["status"], &item(&stopped, "slow")["status"]), (&json!("cancelled"), &json!("cancelled")));
    // At once, while the agent may still be shutting down.
    let (status, body) = host.post(&format!("work/{work}/followup"), json!({"prompt": "$ echo done > done.txt"}));
    assert_eq!(status, 200, "{body}");
    let done = host.finished(&run);
    assert_eq!((&item(&done, "slow")["status"], &item(&done, "slow")["view"]["files"]), (&json!("ready_to_merge"), &json!("2 个文件")));

    // Closing Nola in the middle: the task says so and can go on where it was.
    let (run, _) = host.dispatch(&host.repo, "cautious", busy);
    let live = host.until(&run, "no live progress", |run| item(run, "slow")["steps"] == 2);
    let work = id(&live, "slow");
    let session = item(&live, "slow")["external_session_id"].clone();
    assert!(session.is_string(), "{live:#}");
    let agents = || Command::new("pgrep").args(["-f", host.home.join("agent.py").to_str().unwrap()]).output().unwrap().stdout;
    assert!(!agents().is_empty());
    // Closed between making a copy and recording it: nothing names this one.
    let after = id(&live, "after");
    let (folder, branch) = (format!(".nola/worktrees/{after}"), format!("nola-agent/{}/{}", &run[..12], &after[..12]));
    git(&host.repo, &["worktree", "add", "-q", "-b", &branch, &folder]);
    drop(host.web.take());
    assert!(!agents().is_empty(), "the agent outlives a killed host");
    let (web, http, base) = isolated_conversation_web(&host.home, &host.db, &host.repo);
    let deadline = Instant::now() + Duration::from_secs(5);
    while !agents().is_empty() { assert!(Instant::now() < deadline, "the next start must stop it"); std::thread::sleep(Duration::from_millis(50)); }
    (host.web, host.http, host.base) = (Some(web), http, base);
    let stopped = host.finished(&run);
    assert!(text(&item(&stopped, "slow")["error"]).contains("was closed"), "{stopped:#}");
    host.until(&run, "what it began is not shown", |run| item(run, "slow")["view"]["files"] == "1 个文件");
    assert!(!host.repo.join(&folder).exists() && git(&host.repo, &["branch", "--list", &branch]).is_empty(), "a copy nobody knows was left behind");
    let (status, body) = host.post(&format!("work/{work}/followup"), json!({"prompt": "$ echo again > again.txt"}));
    assert_eq!(status, 200, "{body}");
    assert_eq!(item(&host.finished(&run), "slow")["status"], "ready_to_merge");
    assert_eq!(host.told().last().unwrap()["session"], session);
}

#[test]
fn real_dispatch_works_in_every_kind_of_folder() {
    let host = Host::start();
    // A subfolder of a repository, a repository without commits, a plain folder.
    let sub = host.repo.join("packages/app");
    std::fs::create_dir_all(&sub).unwrap();
    std::fs::write(sub.join("main.txt"), "main\n").unwrap();
    git(&host.repo, &["add", "-A"]);
    git(&host.repo, &["commit", "-qm", "app"]);
    let (empty, plain) = (host.home.join("empty"), host.home.join("plain"));
    for dir in [&empty, &plain] { std::fs::create_dir(dir).unwrap(); std::fs::write(dir.join("main.txt"), "main\n").unwrap(); }
    git(&empty, &["init", "-q"]);
    for root in [&sub, &empty, &plain] {
        let (run, _) = host.dispatch(root, "cautious", json!([
            {"id": "one", "prompt": "$ test -f main.txt && echo one > one.txt"},
            {"id": "two", "prompt": "$ cat one.txt > two.txt", "depends_on": ["one"]},
        ]));
        let done = host.finished(&run);
        assert_eq!(done["run"]["status"], "completed", "{}: {done:#}", root.display());
        assert!(!root.join("one.txt").exists());
        for title in ["one", "two"] {
            let (status, body) = host.post(&format!("work/{}/merge", id(&done, title)), json!({}));
            // Merging `two` is not needed when `one` already brought everything, and the other way round.
            assert!(status == 200 || item(&host.run(&run), title)["status"] == "merged", "{}: {body}", root.display());
        }
        assert_eq!(std::fs::read_to_string(root.join("two.txt")).unwrap(), "one\n", "{}", root.display());
        assert!(std::fs::read_dir(root.join(".nola/worktrees")).map_or(true, |mut dir| dir.next().is_none()));
        assert!(std::fs::read_dir(root.join(".nola/sandboxes")).map_or(true, |mut dir| dir.next().is_none()), "{}", root.display());
    }
    let (status, body) = host.post("runs", json!({"workspace_root": host.home.join("nowhere"), "items": [{"title": "x", "prompt": "x"}]}));
    assert!(status >= 400 && body.to_string().contains("not found"), "{body}");
}

/// Every changed file is listed once with what happened to it, committed or not, and also when the
/// patch is too long to show.
#[test]
fn real_dispatch_lists_every_changed_file_once() {
    let host = Host::start();
    let steps = "$ mkdir -p 'new dir/deep' && echo a > 'new dir/a b.txt' && echo c > 'new dir/deep/c.txt'\n$ git mv shared.txt moved.txt\n$ seq 1 20000 > large.txt\n$ echo z > zz.txt";
    let (run, _) = host.dispatch(&host.repo, "cautious", json!([{"id": "kept", "prompt": steps}, {"id": "broken", "prompt": format!("{steps}\n$ fail no more")}]));
    let done = host.finished(&run);
    for title in ["kept", "broken"] {
        let report = host.diff(&id(&done, title));
        let files: Vec<String> = report["files"].as_array().unwrap().iter().map(|file| format!("{} {}", text(&file["mark"]), text(&file["path"]))).collect();
        let mut sorted = files.clone();
        sorted.sort();
        assert_eq!(sorted, ["A large.txt", "A new dir/a b.txt", "A new dir/deep/c.txt", "A zz.txt", "R moved.txt"], "{title}: {}", report["git_status"]);
        assert_eq!(item(&done, title)["files_changed"], 5, "{title}");
    }
}

/// A notification stays as long as there is something to decide, however that is settled.
#[test]
fn real_dispatch_notifications_follow_the_work() {
    let host = Host::start();
    let get = |path: &str| -> Value { host.http.get(format!("{}/api/{path}", host.base)).header("Origin", &host.base).send().unwrap().json().unwrap() };
    let unread = || -> Vec<String> {
        let mut unread: Vec<String> = get("notifications?unread_only=1&locale=zh-Hans")["items"].as_array().unwrap().iter()
            .map(|n| { assert_eq!(n["opens"], "review"); format!("{} {}", text(&n["title"]), text(&n["body"])) }).collect();
        unread.sort();
        unread
    };
    let (run, _) = host.dispatch(&host.repo, "cautious", json!([
        {"id": "a", "prompt": "$ echo a > a.txt"},
        {"id": "b", "prompt": "$ echo b > b.txt", "depends_on": ["a"]},
        {"id": "c", "prompt": "$ fail no tool"},
    ]));
    let done = host.finished(&run);
    assert_eq!(unread(), ["2 项协作成果待合并 请查看「E2E」的改动，再决定是否合并。", "协作任务失败 「E2E」：c"]);

    // The activity page lists each result once, with everything a button needs.
    let activity: Value = host.http.post(format!("{}/api/activity", host.base)).header("Origin", &host.base)
        .json(&json!({"locale": "zh-Hans", "limit": 40})).send().unwrap().json().unwrap();
    let rows = activity["entries"].as_array().unwrap();
    assert_eq!(rows.len(), 3, "{activity:#}");
    let row = rows.iter().find(|row| row["work_id"] == done["work_items"][0]["id"]).unwrap();
    assert_eq!(names(&row["actions"]), ["merge_branch 合并", "discard_branch 放弃", "open_conversation 打开会话"]);
    assert_eq!(row["actions"][1]["command"], json!({"type": "orchestration_discard", "work_id": id(&done, "a"), "locale": "zh-Hans"}));
    assert!(row["actions"][0]["confirm"].is_null() && !text(&row["actions"][1]["confirm"]["text"]).is_empty(), "{row:#}");

    let act = |title: &str, action: &str, body: Value| {
        let (status, answer) = host.post(&format!("work/{}/{action}", id(&done, title)), body);
        assert_eq!(status, 200, "{answer}");
    };
    act("a", "merge", json!({}));
    assert_eq!(unread(), ["协作任务失败 「E2E」：c", "协作成果待合并 「E2E」：b"]);
    act("b", "discard", json!({}));
    assert_eq!(unread(), ["协作任务失败 「E2E」：c"]);
    act("c", "followup", json!({"prompt": "$ echo c > c.txt"}));
    host.finished(&run);
    assert_eq!(unread(), ["协作成果待合并 「E2E」：c"]);
    act("c", "merge", json!({}));
    assert!(unread().is_empty(), "{:?}", unread());

    // The chat that gave out the work says how it stands until nothing is left to decide.
    let chat: Value = host.http.post(format!("{}/api/chat/conversations", host.base)).header("Origin", &host.base)
        .json(&json!({"title": "E2E", "workspace_root": host.repo})).send().unwrap().json().unwrap();
    let chat = text(chat.get("id").unwrap_or(&chat["conversation"]["id"])).to_owned();
    let says = |answer: Value| -> String {
        let run = &answer["background_tasks"][0]["view"]["run"];
        format!("{} {}", text(&run["tone"]), run["count"].as_str().unwrap_or(text(&run["status"])))
    };
    let state = |locale: &str| says(get(&format!("chat/conversations/{chat}/runtime-snapshot?locale={locale}")));
    let (status, made) = host.post("runs", json!({"title": "E2E", "workspace_root": host.repo, "conversation_id": chat, "merge_policy": "cautious",
        "items": [{"id": "d", "title": "d", "backend": "claude_code", "prompt": "$ sleep 1; echo d > d.txt"}]}));
    assert_eq!(status, 200, "{made}");
    assert_eq!(state("en"), "active Running");
    let done = host.finished(text(&made["run"]["id"]));
    assert_eq!((state("zh-Hans").as_str(), state("en").as_str()), ("attention 待合并", "attention Ready to merge"));
    // A change of a setting answers with the same words.
    let changed = host.http.patch(format!("{}/api/chat/conversations/{chat}/runtime-state?locale=zh-Hans", host.base)).header("Origin", &host.base)
        .json(&json!({"permission_profile": "cautious"})).send().unwrap().json().unwrap();
    assert_eq!(says(changed), "attention 待合并");
    let (status, answer) = host.post(&format!("work/{}/merge", id(&done, "d")), json!({}));
    assert_eq!(status, 200, "{answer}");
    assert!(state("en").starts_with("success "), "{}", state("en"));

    // Work that leaves nothing to decide reports its end, when it took a while.
    assert!(host.http.patch(format!("{}/api/notifications/preferences", host.base)).header("Origin", &host.base)
        .json(&json!({"long_task_threshold_secs": 5})).send().unwrap().status().is_success());
    let (quick, _) = host.dispatch(&host.repo, "cautious", json!([{"id": "quick", "prompt": "Read it.", "workspace_mode": "inherit"}]));
    let (long, _) = host.dispatch(&host.repo, "cautious", json!([{"id": "long", "prompt": "$ sleep 5", "workspace_mode": "inherit"}]));
    host.finished(&quick);
    host.finished(&long);
    host.until(&long, "no notification", |_| unread() == ["协作任务已完成 「E2E」的任务已全部完成。"]);
}

/// A model service that asks for one tool call after the other, then says it is done.
fn model_that_calls(calls: Vec<(&'static str, Value)>) -> String {
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}/v1", server.server_addr().to_ip().unwrap());
    std::thread::spawn(move || for mut request in server.incoming_requests() {
        let mut body = String::new();
        let _ = request.as_reader().read_to_string(&mut body);
        let body: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
        let answered = body["messages"].as_array().map_or(0, |all| all.iter().filter(|m| m["role"] == "tool").count());
        let (message, reason) = match calls.get(answered) {
            Some((name, args)) => (json!({"role": "assistant", "content": "", "tool_calls": [
                {"id": format!("call_{answered}"), "type": "function", "function": {"name": name, "arguments": args.to_string()}}]}), "tool_calls"),
            None => (json!({"role": "assistant", "content": "All done."}), "stop"),
        };
        let reply = json!({"data": [{"id": "worker"}], "choices": [{"index": 0, "message": message, "finish_reason": reason}],
            "usage": {"prompt_tokens": 1, "completion_tokens": 1}});
        let kind = tiny_http::Header::from_bytes("Content-Type", "application/json").unwrap();
        let _ = request.respond(tiny_http::Response::from_string(reply.to_string()).with_header(kind));
    });
    endpoint
}

/// Copies lie in Nola's private folder. What they hold is ordinary work, also without anyone to ask.
#[test]
fn real_dispatch_to_nola_can_work_in_its_copy() {
    let host = Host::start();
    let endpoint = model_that_calls(vec![
        ("write_file", json!({"path": "made.txt", "content": "made\n"})),
        ("read_file", json!({"path": "shared.txt"})),
        ("bash", json!({"command": "cat made.txt shared.txt"})),
        ("write_file", json!({"path": ".env", "content": "KEY=1\n"})),
    ]);
    assert!(host.http.post(format!("{}/api/models/config", host.base)).header("Origin", &host.base)
        .json(&json!({"connection_id": "local-chat", "endpoint": endpoint, "protocol": "chat_completions", "model": "worker"}))
        .send().unwrap().status().is_success());
    let plain = host.home.join("plain");
    std::fs::create_dir(&plain).unwrap();
    std::fs::write(plain.join("shared.txt"), "one\n").unwrap();
    for root in [&host.repo, &plain] {
        let (status, made) = host.post("runs", json!({"title": "E2E", "workspace_root": root, "items": [
            {"id": "own", "title": "own", "backend": "nola", "prompt": "Make the file.", "verify_cmd": "test -e made.txt"}]}));
        assert_eq!(status, 200, "{made}");
        let done = host.finished(text(&made["run"]["id"]));
        let own = item(&done, "own");
        assert_eq!((&own["status"], &own["output_summary"], &own["files_changed"]), (&json!("ready_to_merge"), &json!("All done."), &json!(1)), "{done:#}");
        assert_eq!(host.post(&format!("work/{}/merge", id(&done, "own")), json!({})).0, 200);
        assert_eq!(std::fs::read_to_string(root.join("made.txt")).unwrap(), "made\n");
        assert!(!root.join(".env").exists(), "a secret file needs someone to allow it");
    }
    // A type of tool that the person switched off stays off in work that Nola hands out to itself.
    assert!(host.http.post(format!("{}/api/security/policy", host.base)).header("Origin", &host.base)
        .json(&json!({"domain_policies": {"files": "deny"}})).send().unwrap().status().is_success());
    let last = host.home.join("last");
    std::fs::create_dir(&last).unwrap();
    std::fs::write(last.join("shared.txt"), "one\n").unwrap();
    let (status, made) = host.post("runs", json!({"title": "E2E", "workspace_root": last, "items": [
        {"id": "own", "title": "own", "backend": "nola", "prompt": "Make the file.", "verify_cmd": "test ! -e made.txt"}]}));
    assert_eq!(status, 200, "{made}");
    let done = host.finished(text(&made["run"]["id"]));
    assert_eq!((&item(&done, "own")["output_summary"], &item(&done, "own")["files_changed"]), (&json!("All done."), &json!(0)), "{done:#}");
}

/// A reply that only hands out work ends its program at once, on the Mac after every reply.
/// The work goes on in a process of its own, and every client can still steer it.
#[cfg(unix)]
#[test]
fn real_dispatch_outlives_the_program_that_started_it() {
    let mut host = Host::start();
    let processes = |what: &str| -> Vec<i32> {
        let out = Command::new("pgrep").args(["-f", what]).output().unwrap().stdout;
        String::from_utf8_lossy(&out).lines().map(|pid| pid.parse().unwrap()).collect()
    };
    let agent = host.home.join("agent.py").to_str().unwrap().to_owned();
    let gone = |what: &str| {
        let deadline = Instant::now() + Duration::from_secs(8);
        while !processes(what).is_empty() { assert!(Instant::now() < deadline, "still there: {what}"); std::thread::sleep(Duration::from_millis(50)); }
    };
    let hand_out = |host: &Host, prompt: &str| -> String {
        let endpoint = model_that_calls(vec![("dispatch_external_work", json!({"title": "E2E", "items": [
            {"title": "slow", "backend": "claude_code", "prompt": prompt}]}))]);
        assert!(host.http.post(format!("{}/api/models/config", host.base)).header("Origin", &host.base)
            .json(&json!({"connection_id": "local-chat", "endpoint": endpoint, "protocol": "chat_completions", "model": "worker"}))
            .send().unwrap().status().is_success());
        let reply = Command::new(env!("CARGO_BIN_EXE_nola")).args(["run", "--permission-profile", "allow_all", "--db"]).arg(&host.db)
            .arg("Hand it out.").current_dir(&host.repo).env("HOME", &host.home).env("NOLA_VAULT_PATH", host.home.join("vault.json"))
            .stdin(std::process::Stdio::null()).output().unwrap();
        assert!(reply.status.success() && String::from_utf8_lossy(&reply.stdout).contains("All done."), "{reply:?}");
        assert!(String::from_utf8_lossy(&reply.stderr).contains("nola orch"), "nobody said that work goes on: {reply:?}");
        let listed: Value = host.http.get(format!("{}/api/orchestration/runs", host.base)).header("Origin", &host.base).send().unwrap().json().unwrap();
        let run = &listed["runs"][0];
        assert_eq!(run["run"]["status"], "running", "the reply ended first: {listed:#}");
        text(&run["run"]["id"]).to_owned()
    };

    let run = hand_out(&host, "$ sleep 2\n$ echo made > made.txt");
    assert_eq!(item(&host.finished(&run), "slow")["status"], "ready_to_merge");
    gone(&format!("orch keep {run}"));

    // Stopped and continued from another program.
    let run = hand_out(&host, "$ echo hi\n$ sleep 60");
    let live = host.until(&run, "no live progress", |run| item(run, "slow")["steps"] == 2);
    assert_eq!(host.post(&format!("runs/{run}/cancel"), json!({})).0, 200);
    gone(&agent);
    let (status, body) = host.post(&format!("work/{}/followup", id(&live, "slow")), json!({"prompt": "$ echo again > again.txt"}));
    assert_eq!(status, 200, "{body}");
    assert_eq!(item(&host.finished(&run), "slow")["status"], "ready_to_merge");

    // Killed: the next look at the run says so, and its agent does not go on alone.
    let run = hand_out(&host, "$ echo hi\n$ sleep 60");
    host.until(&run, "no live progress", |run| item(run, "slow")["steps"] == 2);
    let keeper = processes(&format!("orch keep {run}"));
    assert_eq!(keeper.len(), 1, "{keeper:?}");
    unsafe { libc::kill(keeper[0], libc::SIGKILL); }
    let stopped = host.finished(&run);
    assert!(text(&item(&stopped, "slow")["error"]).contains("was closed"), "{stopped:#}");
    gone(&agent);

    // A Host that is closed in the normal way stops its own agents before it ends.
    let (run, _) = host.dispatch(&host.repo, "cautious", json!([{"id": "slow", "prompt": "$ echo hi\n$ sleep 60"}]));
    host.until(&run, "no live progress", |run| item(run, "slow")["steps"] == 2);
    let mut web = host.web.take().unwrap();
    unsafe { libc::kill(web.0.id() as i32, libc::SIGTERM); }
    web.0.wait().unwrap();
    assert!(processes(&agent).is_empty(), "an agent went on without its Host");
    let work = nola_store::Store::open(&host.db).unwrap().list_module_records::<Value>("orchestration_work_item").unwrap();
    let slow = work.iter().find(|item| item["run_id"] == json!(run)).unwrap();
    assert!(slow["status"] == "cancelled" && text(&slow["error"]).contains("was closed"), "{slow:#}");
}

/// Looking at an agent that is slow, and that leaves a service running which keeps
/// its output open, holds nothing up. Its work goes on in the conversation it began.
#[cfg(unix)]
#[test]
fn real_agent_of_the_open_protocol_works_for_a_run_and_its_service_holds_nothing_up() {
    let host = Host::start();
    let (agent, real, service) = (host.home.join("opencode.sh"), host.home.join("opencode.py"), host.home.join("service.pid"));
    super::agent_programs::put_program(&real, super::agent_programs::OPEN);
    super::agent_programs::put_program(&agent, &format!("#!/bin/sh\nif [ \"$1\" = --version ]; then sleep 60 & echo $! > '{}'; fi\nexec '{}' \"$@\"\n", service.display(), real.display()));
    assert!(host.http.put(format!("{}/api/execution-backends/opencode/profile", host.base)).header("Origin", &host.base)
        .json(&json!({"custom_binary_path": agent})).send().unwrap().status().is_success());

    let started = Instant::now();
    let listed: Value = host.http.get(format!("{}/api/execution-backends?refresh=true", host.base)).header("Origin", &host.base).send().unwrap().json().unwrap();
    let took = started.elapsed();
    let service: i32 = std::fs::read_to_string(&service).unwrap().trim().parse().unwrap();
    unsafe { libc::kill(service, libc::SIGKILL); }
    assert!(listed.to_string().contains("1.2.3"), "{listed:#}");
    assert!(took < Duration::from_secs(15), "listing agents waited for a service: {took:?}");

    // A task has nobody to ask. What is refused does not end it, and the rest of the work is done.
    let (run, _) = host.dispatch(&host.repo, "cautious", json!([
        {"id": "write", "backend": "opencode", "model": "demo/two", "prompt": "inside"},
        {"id": "leave", "backend": "opencode", "prompt": "outside", "workspace_mode": "inherit"}]));
    let done = host.finished(&run);
    let (write, leave) = (item(&done, "write"), item(&done, "leave"));
    assert!(write["status"] == "ready_to_merge" && write["steps"] == 1, "{done:#}");
    assert!(leave["status"] == "completed" && leave.to_string().contains("I go another way."), "{done:#}");
    // More work for the same agent goes to the same conversation.
    let (status, _) = host.post(&format!("work/{}/followup", text(&leave["id"])), json!({"prompt": "choices"}));
    assert_eq!(status, 200);
    host.finished(&run);
    let heard = std::fs::read_to_string(host.home.join("heard")).unwrap();
    assert!(heard.contains("session/resume") && heard.contains("demo/two"), "{heard}");
}
