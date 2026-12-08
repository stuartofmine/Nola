// SPDX-License-Identifier: Apache-2.0

use super::*;
use nola_tools::ToolRegistry;

fn make_item(
    id: &str,
    mode: WorkspaceMode,
    owned_paths: Vec<&str>,
    depends_on: Vec<&str>,
) -> WorkItem {
    let now = now_ms();
    WorkItem {
        id: id.into(),
        run_id: "orch_test".into(),
        title: id.into(),
        prompt: "test".into(),
        backend: "codex".into(),
        model: None,
        workspace_mode: mode,
        owned_paths: owned_paths.into_iter().map(ToString::to_string).collect(),
        depends_on: depends_on.into_iter().map(ToString::to_string).collect(),
        verify_cmd: None,
        branch: None,
        worktree_path: None,
        external_session_id: None,
        status: WorkItemStatus::Queued,
        output_summary: None,
        verify_output: None,
        error: None,
        created_at_ms: now,
        started_at_ms: None,
        finished_at_ms: None,
        updated_at_ms: now,
    }
}

fn init_temp_git_repo() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let run_git = |args: &[&str]| {
        let out = Command::new("git")
            .current_dir(dir.path())
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    };
    run_git(&["init", "-b", "main"]);
    fs::write(dir.path().join("README.md"), "# Demo\n").unwrap();
    fs::write(dir.path().join(".env"), "API_KEY=local-test\n").unwrap();
    fs::write(
        dir.path().join(".worktreeinclude"),
        ".env\n../escape.txt\n# comment\n",
    )
    .unwrap();
    fs::write(dir.path().join(".gitignore"), ".env\n.nola-worktrees/\n").unwrap();
    run_git(&["add", "README.md", ".worktreeinclude", ".gitignore"]);
    run_git(&[
        "-c",
        "user.name=Test",
        "-c",
        "user.email=test@nola.local",
        "commit",
        "-m",
        "init",
    ]);
    dir
}

#[test]
fn dag_validation_detects_cycles_missing_deps_and_path_conflicts() {
    // 1. Valid topological order
    let a = make_item("a", WorkspaceMode::Worktree, vec!["crates/a"], vec![]);
    let b = make_item("b", WorkspaceMode::Worktree, vec!["crates/b"], vec![]);
    let c = make_item("c", WorkspaceMode::Inherit, vec![], vec!["a", "b"]);
    let order = validate_dag_no_cycles(&[a.clone(), b.clone(), c.clone()]).unwrap();
    assert_eq!(order.len(), 3);
    assert_eq!(order[2], "c");
    assert!(validate_owned_paths_disjoint(&[a, b, c]).is_ok());

    // 2. Cycle rejected
    let x = make_item("x", WorkspaceMode::Worktree, vec![], vec!["y"]);
    let y = make_item("y", WorkspaceMode::Worktree, vec![], vec!["x"]);
    assert!(validate_dag_no_cycles(&[x, y]).unwrap_err().contains("cycle"));

    // 3. Missing dependency rejected
    let orphan = make_item("o", WorkspaceMode::Worktree, vec![], vec!["missing"]);
    assert!(validate_dag_no_cycles(&[orphan])
        .unwrap_err()
        .contains("unknown item"));

    // 4. Parallel overlapping owned_paths rejected
    let p1 = make_item("p1", WorkspaceMode::Worktree, vec!["apps/web"], vec![]);
    let p2 = make_item(
        "p2",
        WorkspaceMode::Worktree,
        vec!["apps/web/src/Chat.svelte"],
        vec![],
    );
    assert!(validate_owned_paths_disjoint(&[p1.clone(), p2.clone()])
        .unwrap_err()
        .contains("overlapping owned_paths"));

    // 5. Same overlapping paths allowed when explicitly ordered via depends_on
    let mut p2_ordered = p2;
    p2_ordered.depends_on = vec!["p1".into()];
    assert!(validate_owned_paths_disjoint(&[p1, p2_ordered]).is_ok());
}

#[test]
fn real_git_worktree_provision_diff_merge_and_discard_lifecycle() {
    let repo = init_temp_git_repo();
    let store = Store::open_in_memory().unwrap();
    let orch = ExternalAgentOrchestrator::new();

    // Seed run + work item + real isolated worktree
    let now = now_ms();
    let run = OrchestrationRun {
        id: "orch_wt_1".into(),
        conversation_id: None,
        title: "Worktree lifecycle".into(),
        workspace_root: repo.path().display().to_string(),
        merge_policy: MergePolicy::Cautious,
        status: OrchestrationRunStatus::Running,
        work_item_ids: vec!["w1".into(), "w2".into()],
        created_at_ms: now,
        updated_at_ms: now,
    };
    persist_run(&store, &run).unwrap();

    let (branch1, wt1) = provision_worktree(repo.path(), &run.id, "w1").unwrap();
    // `.worktreeinclude` copied `.env` safely into the isolated worktree
    assert_eq!(
        fs::read_to_string(wt1.join(".env")).unwrap(),
        "API_KEY=local-test\n"
    );
    fs::write(wt1.join("feature.txt"), "hello from codex\n").unwrap();

    let mut w1 = make_item("w1", WorkspaceMode::Worktree, vec!["feature.txt"], vec![]);
    w1.run_id = run.id.clone();
    w1.branch = Some(branch1);
    w1.worktree_path = Some(wt1.display().to_string());
    w1.status = WorkItemStatus::ReadyToMerge;
    persist_work_item(&store, &w1).unwrap();

    // Inspect diff reports the new file cleanly
    let report = orch.inspect_work_diff(&store, "w1").unwrap();
    assert!(report.git_status.contains("feature.txt"));

    // Merge commits worktree changes, merges to main, and cleans up worktree
    let merged = orch.merge_work_branch(&store, "w1").unwrap();
    assert_eq!(merged.status, WorkItemStatus::Merged);
    assert_eq!(
        fs::read_to_string(repo.path().join("feature.txt")).unwrap(),
        "hello from codex\n"
    );
    assert!(!wt1.exists());

    // Provision a second worktree and discard it cleanly
    let (branch2, wt2) = provision_worktree(repo.path(), &run.id, "w2").unwrap();
    fs::write(wt2.join("throwaway.txt"), "discard me\n").unwrap();
    let mut w2 = make_item("w2", WorkspaceMode::Worktree, vec!["throwaway.txt"], vec![]);
    w2.run_id = run.id.clone();
    w2.branch = Some(branch2);
    w2.worktree_path = Some(wt2.display().to_string());
    w2.status = WorkItemStatus::ReadyToMerge;
    persist_work_item(&store, &w2).unwrap();

    let discarded = orch.discard_work_branch(&store, "w2").unwrap();
    assert_eq!(discarded.status, WorkItemStatus::Discarded);
    assert!(!wt2.exists());
    assert!(!repo.path().join("throwaway.txt").exists());
}

#[test]
fn coordinator_orchestration_tools_register_cleanly() {
    let store = Store::open_in_memory().unwrap();
    let mut reg = ToolRegistry::with_builtin_tools();
    tools::register_orchestration_tools(&mut reg, store);
    for name in [
        "dispatch_external_work",
        "await_external_work",
        "send_external_followup",
        "inspect_work_diff",
        "merge_or_discard_work",
    ] {
        assert!(
            reg.get(name).is_some(),
            "expected orchestration tool '{name}' to be registered"
        );
    }
}
