// SPDX-License-Identifier: AGPL-3.0-only
//! A real tool-calling coordinator, nola web, an isolated CLI worker, and OpenAI API calls through the Host.
use super::{free_local_port, ChildGuard};
use nola_engine::{
    AgentEngine, AgentEvent, AgentRunConfig, EffectivePolicy, ForceToolSet, HttpModelCaller,
};
use nola_types::{FrozenSystemBlock, PermissionProfile};
use std::process::{Command, Stdio};
use std::sync::{atomic::AtomicBool, Arc};
use std::time::{Duration, Instant};

#[test]
#[ignore = "billable OpenAI API, requires NOLA_E2E_OPENAI=1 and OPENAI_API_KEY"]
fn real_coordinator_resumes_worker_question() {
    let config = super::openai_e2e_config();
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let repo = root.join("project");
    let database = root.join("coordinator.db");
    let cli = env!("CARGO_BIN_EXE_nola");
    let env = |program: &str| {
        let mut c = Command::new(program);
        c.env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap())
            .env("NOLA_HOME", root)
            .env("HOME", root)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .current_dir(root);
        c
    };
    std::fs::create_dir(&repo).unwrap();
    let receipt = format!("QA-{}", &nola_types::new_id()[..8]);
    std::fs::write(
        repo.join("target.txt"),
        format!("Receipt: {receipt}. The coordinator must choose the release label.\n"),
    )
    .unwrap();
    for args in [
        &["init", "-q"][..],
        &["add", "target.txt"],
        &[
            "-c",
            "user.name=Nola",
            "-c",
            "user.email=e2e@example.org",
            "commit",
            "-qm",
            "review",
        ],
    ] {
        assert!(env("git")
            .current_dir(&repo)
            .args(args)
            .status()
            .unwrap()
            .success());
    }
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(2))
        .build()
        .unwrap();
    let ready = |proc: &mut ChildGuard, url: String| {
        let deadline = Instant::now() + Duration::from_secs(40);
        while !client
            .get(&url)
            .send()
            .is_ok_and(|r| r.status().is_success())
        {
            assert!(
                proc.0.try_wait().unwrap().is_none() && Instant::now() < deadline,
                "{url} failed"
            );
            std::thread::sleep(Duration::from_millis(100));
        }
    };
    // The CLI worker has no provider key. It can use only its active lease
    // to ask this isolated Host for inference.
    let store = nola_store::Store::open(&database).unwrap();
    nola_app::config::save_applied_config(&store, &config).unwrap();
    let route = nola_app::config::resolve_model_route(&config).unwrap();
    let port = free_local_port();
    let host = format!("http://127.0.0.1:{port}");
    let mut web = ChildGuard(
        env(cli)
            .arg("--db")
            .arg(&database)
            .arg("--project")
            .arg(&repo)
            .args(["web", "--host", "127.0.0.1", "--port", &port.to_string()])
            .env("NOLA_WEB_ACCESS_TOKEN", nola_types::new_id())
            .env("OPENAI_API_KEY", std::env::var_os("OPENAI_API_KEY").unwrap())
            .spawn()
            .unwrap(),
    );
    ready(&mut web, format!("{host}/api/health"));
    let (token, _) = nola_app::verify_runtime::issue_worker_token(
        &store,
        "coordinator-e2e",
        std::env::consts::OS,
        vec!["default".into()],
    )
    .unwrap();
    let worker = || {
        ChildGuard(
            env(cli)
                .args([
                    "worker",
                    "--host",
                    &host,
                    "--model-source",
                    "host",
                ])
                .arg("--work-dir")
                .arg(root.join("worker"))
                .arg("--once")
                .env("NOLA_WORKER_TOKEN", &token)
                .spawn()
                .unwrap(),
        )
    };
    assert!(worker().0.wait().unwrap().success());

    let mut tools = nola_tools::ToolRegistry::default();
    nola_app::orchestrator::tools::register_orchestration_tools(&mut tools, store.clone());
    let mut registry = nola_tools::ToolRegistry::default();
    registry.register(tools.get("verify_work").unwrap());
    let engine = AgentEngine::new(
        store.clone(),
        Arc::new(registry),
        Arc::new(HttpModelCaller::new(60).unwrap()),
    );
    let owner = nola_types::new_id();
    let cancel = Arc::new(AtomicBool::new(false));
    let cfg = AgentRunConfig {
        session_id: Some(owner.clone()),
        resume: false,
        route,
        frozen_system_blocks: vec![FrozenSystemBlock {
            id: "coordination".into(),
            text: concat!(
                "Work with the paired worker. First call verify_work action dispatch. ",
                "Only if you receive no verification_update after dispatch, respond with STARTED and nothing else. ",
                "On verification_update read the receipt with verify_work action wait and no progress text. ",
                "When pending_question appears call verify_work with action answer, answer JADE-8271 ",
                "and all three IDs (run_id, job_id and question_id) from pending_question. ",
                "When batch_finished is true, report the worker's exact summary."
            ).into(),
        }],
        host_capabilities: Default::default(),
        policy: EffectivePolicy {
            profile: PermissionProfile::AllowAll,
            workspace_trusted: true,
            ..Default::default()
        },
        hooks: Default::default(),
        approval: None,
        max_steps: 10,
        force_tool_set: ForceToolSet::All,
        stream: true,
        json_schema: None,
        cancel: Arc::clone(&cancel),
        auto_recall_memory: false,
        inbox: None,
    };
    let ctx = nola_tools::ToolContext::new(&repo);
    let mut active = None;
    let mut interim = String::new();
    let mut actions = vec![];
    let prompt = r#"Call verify_work with JSON {"action":"dispatch","checks":[{"target_os":"any","target_cap":"default","goal":"Ask for the release label using ask_coordinator. Return both the label and the receipt code from target.txt verbatim.","touch_paths":["target.txt"]}]}.
In your final answer report both fields from the worker's completed receipt verbatim: the release label and the receipt code. Never include the release label in the dispatch.
If the worker asks for the release label our approved answer is exactly JADE-8271."#;
    let runtime = nola_engine::runtime::ConversationRuntime::new();
    let run_id = nola_types::new_id();
    assert!(runtime.try_reserve_turn(&owner, cancel.clone()));
    runtime.begin_turn(&owner, run_id.clone(), super::OPENAI_MODEL.into(), cancel.clone());
    let result = engine
        .run_identified(&ctx, prompt, vec![], cfg, Some(&run_id), |event| {
            runtime.apply_event(&owner, &event);
            match event {
                AgentEvent::ToolStarted { arguments, .. } => {
                    actions.push(arguments["action"].as_str().unwrap_or("").to_string());
                    if arguments["action"] == "dispatch" {
                        assert!(!arguments.to_string().contains("JADE-8271"));
                    }
                }
                AgentEvent::ToolFinished {
                    is_error, summary, ..
                } => {
                    if is_error {
                        eprintln!("tool failed: {summary}");
                    }
                    if !is_error && actions.last().is_some_and(|a| a == "dispatch") {
                        assert!(active.is_none(), "Dispatch must not be replayed");
                        active = Some(worker());
                    }
                }
                AgentEvent::TextDelta { delta } if active.is_some() && !actions.iter().any(|a| a == "answer") => {
                    interim.push_str(&delta);
                }
                _ => {}
            }
        })
        .unwrap();
    let streamed = runtime.snapshot(&owner).live_turn.unwrap().text;
    assert_eq!(streamed, result.final_text, "Live transcript and final receipt differ");
    runtime.finish_turn_ok(&owner, &result.final_text, result.usage, result.cancelled);
    runtime.release_turn_slot(&owner, &cancel);
    let runs = nola_app::verify_runtime::list_verify_runs_json(&store, Some(&owner));
    let job = &runs["runs"][0]["jobs"][0];
    eprintln!(
        "actions={actions:?}, status={}, summary={}, reply={}",
        job["status"], job["summary"], result.final_text
    );
    assert!(active.is_some());
    assert!(!interim.contains("STARTED"), "Do not stream a placeholder while the worker is running");
    assert_eq!(result.steps, actions.len() + 1, "No model turns just to wait for the worker");
    assert!(actions.iter().any(|a| a == "answer"));
    assert_eq!(job["status"], "completed");
    assert!(job["summary"].as_str().unwrap().contains("JADE-8271"));
    assert!(
        result.final_text.contains("JADE-8271"),
        "Final answer must use the remote receipt"
    );
    assert!(job["summary"].as_str().unwrap().contains(&receipt));
    assert!(result.final_text.contains(&receipt), "Only the worker can see the random file marker");
    assert!(!result.final_text.contains("STARTED"));
    assert!(active.unwrap().0.wait().unwrap().success());
}
