// SPDX-License-Identifier: AGPL-3.0-only
//! Real model, tools, SQLite history and native conversation projection.
use nola_engine::{
    AgentEngine, AgentEvent, AgentRunConfig, EffectivePolicy, ForceToolSet, HttpModelCaller,
};
use nola_types::{FrozenSystemBlock, HistoryMessage, PermissionProfile};
use serde_json::json;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

#[test]
#[ignore = "billable OpenAI API, requires NOLA_E2E_OPENAI=1 and OPENAI_API_KEY"]
fn real_tool_activity_order_and_history() {
    let route = nola_app::config::resolve_model_route(&super::openai_e2e_config()).unwrap();
    let root = tempfile::tempdir().unwrap();
    let repo = root.path().join("workspace");
    std::fs::create_dir(&repo).unwrap();
    let store = nola_store::Store::open(&root.path().join("tools.db")).unwrap();
    let suite =
        nola_modules::ModulesSuite::new(store.clone(), repo.clone(), Some(root.path().to_owned()));
    // These are real regular files. Scanning and hashing the first takes much
    // longer than reading the second, independent of the model's output time.
    std::fs::write(repo.join("report.txt"), "large report\n".repeat(850_000)).unwrap();
    std::fs::write(repo.join("code.txt"), "small\n").unwrap();
    let builtin = nola_tools::ToolRegistry::with_builtin_tools();
    for (name, prompt, paths) in [
        ("read_file", "同时读取 report.txt 和 code.txt 两个文件，输出它们的内容。请一次返回两个工具调用。", ["report.txt","code.txt"]),
        ("write_file", "同时调用两次 write_file，先在 first.txt 写入 alpha，再在 second.txt 写入 beta。请一次返回两个工具调用。", ["first.txt","second.txt"]),
    ] {
        let mut tools = nola_tools::ToolRegistry::default();
        tools.register(builtin.get(name).unwrap());
        let engine = AgentEngine::new(store.clone(), Arc::new(tools), Arc::new(HttpModelCaller::new(60).unwrap()));
        let session = nola_types::new_id();
        let cancel = Arc::new(AtomicBool::new(false));
        let cfg = AgentRunConfig {
            session_id: Some(session.clone()), resume: false, route: route.clone(),
            frozen_system_blocks: vec![FrozenSystemBlock {
                id: "batch".into(), text: format!("Always call tools. You can call {name} more than once in a single response."),
            }],
            host_capabilities: Default::default(),
            policy: EffectivePolicy { profile: PermissionProfile::Cautious, workspace_trusted: true, ..Default::default() },
            hooks: Default::default(),
            approval: Some(Arc::new(|spec, args, _| match spec.schema.name.as_str() {
                "write_file" => args["path"] == "first.txt" && args["content"] == "alpha",
                "read_file" => args["path"] == "report.txt" || args["path"] == "code.txt",
                _ => false,
            })),
            max_steps: 1, force_tool_set: ForceToolSet::All, stream: true, json_schema: None,
            cancel: cancel.clone(), auto_recall_memory: false, inbox: None,
        };
        let mut calls = Vec::new();
        let mut events = Vec::new();
        let runtime = nola_engine::runtime::ConversationRuntime::new();
        let run_id = nola_types::new_id();
        assert!(runtime.try_reserve_turn(&session, cancel.clone()));
        runtime.begin_turn(&session, run_id.clone(), super::OPENAI_MODEL.into(), cancel.clone());
        let run = engine.run_identified(
            &nola_tools::ToolContext::new(&repo), prompt, vec![], cfg, Some(&run_id), |event| {
            runtime.apply_event(&session, &event);
            match event {
                AgentEvent::ToolStarted { call_id, arguments, .. } => {
                    let expected = paths.get(calls.len()).expect("unexpected extra call");
                    assert_eq!(arguments["path"], *expected);
                    events.push(("start", calls.len()));
                    calls.push(call_id);
                    // Stop the second mutation at admission, before it touches disk.
                    if name == "write_file" && calls.len() == 2 { cancel.store(true, Ordering::Release); }
                }
                AgentEvent::ToolFinished { call_id, is_error, cancelled, .. } => {
                    let index = calls.iter().position(|c| *c == call_id).unwrap();
                    events.push(("finish", index));
                    assert_eq!(cancelled, name == "write_file" && index == 1);
                    assert_eq!(is_error, cancelled);
                }
                _ => {}
            }
        }).unwrap();
        assert_eq!(run.cancelled, name == "write_file");
        // Stop the read after the real provider returned and before the
        // transport seals its results. No completed tool may be relabelled.
        if name == "read_file" {
            assert!(runtime.request_cancel_run(&session, &run_id));
        }
        let receipt = runtime.finish_turn_ok(&session, &run.final_text, run.usage, run.cancelled).unwrap();
        assert!(receipt.cancelled && receipt.error.is_none());
        assert_eq!(receipt.tool_calls.len(), 2);
        assert!(!receipt.tool_calls[0].cancelled);
        assert_eq!(receipt.tool_calls[1].cancelled, name == "write_file");
        assert!(!runtime.request_cancel_run(&session, &run_id));
        runtime.release_turn_slot(&session, &cancel);
        eprintln!("{name} {events:?}");
        if name == "read_file" {
            assert_eq!(events, [("start",0), ("start",1), ("finish",1), ("finish",0)]);
        } else {
            assert_eq!(events, [("start",0), ("finish",0), ("start",1), ("finish",1)]);
            assert_eq!(std::fs::read_to_string(repo.join("first.txt")).unwrap(), "alpha");
            assert!(!repo.join("second.txt").exists());
        }
        // Completions are delivered as they arrive. The next model request
        // must still see one result per call in the assistant's original order.
        let state = store.get_kv(&format!("session_state:{session}")).unwrap().unwrap();
        let history: Vec<HistoryMessage> = serde_json::from_value(state["history"].clone()).unwrap();
        let persisted = history.iter().filter_map(|message| match message {
            HistoryMessage::Tool { call_id, .. } => Some(call_id.as_str()),
            _ => None,
        }).collect::<Vec<_>>();
        assert_eq!(persisted, calls);
        let window = nola_app::daemon::dispatch_command(
            &store, &suite, "load_conversation_projection_window_v1",
            &json!({"conversation_id":session,"limit":20}),
        ).unwrap();
        let tools = window["messages"].as_array().unwrap().iter()
            .flat_map(|message| message["parts"].as_array().into_iter().flatten())
            .filter(|part| part["kind"] == "tool").collect::<Vec<_>>();
        assert_eq!(tools.len(), 2);
        for (index, tool) in tools.iter().enumerate() {
            assert_eq!(tool["tool_call_id"], calls[index]);
            assert_eq!(tool["part_id"], format!("tool:{}", calls[index]));
            assert_eq!(tool["state"], if name == "write_file" && index == 1 { "cancelled" } else { "completed" });
        }
        // Reopen exactly what the engine wrote through the shipped TUI. The
        // model data stays verbatim while each display language is resolved.
        if name == "write_file" {
            for (language, written, cancelled) in [
                ("zh-Hans", "已写入", "已取消执行"),
                ("zh-Hant", "已寫入", "已取消執行"),
                ("en", "Saved", "Execution cancelled"),
                ("de", "gespeichert", "Ausführung abgebrochen"),
                ("es", "Guardado en", "Ejecución cancelada"),
                ("fr", "Écriture dans", "Exécution annulée"),
                ("ja", "に書き込みました", "実行をキャンセルしました"),
                ("ko", "저장됨", "실행이 취소되었습니다"),
                ("ru", "Записано в", "Выполнение отменено"),
            ] {
                let output = std::process::Command::new(env!("CARGO_BIN_EXE_nola"))
                    .args(["tui", "--resume", "--lang", language])
                    .current_dir(&repo)
                    .env_clear()
                    .env("PATH", std::env::var_os("PATH").unwrap())
                    .env("HOME", root.path())
                    .env("NOLA_HOME", root.path())
                    .env("NOLA_LLM_MODEL", super::OPENAI_MODEL)
                    .env("NOLA_LLM_ENDPOINT", super::OPENAI_ENDPOINT)
                    .env("NOLA_DB_PATH", root.path().join("tools.db"))
                    .env("NOLA_PROJECT_ROOT", &repo)
                    .env("NOLA_CLI_PROJECT_ROOT", &repo)
                    .output()
                    .unwrap();
                let rendered = String::from_utf8_lossy(&output.stderr);
                assert!(output.status.success(), "{language}: {rendered}");
                assert!(rendered.contains(written) && rendered.contains(cancelled),
                    "Missing {language} tool results: {rendered}");
            }
        }
    }
}
