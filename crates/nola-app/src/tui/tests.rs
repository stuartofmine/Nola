// SPDX-License-Identifier: Apache-2.0

use super::*;

fn is_readonly_safe_shell_command(cmd: &str) -> bool {
    nola_engine::is_readonly_safe_shell_command(cmd, std::path::Path::new("."))
}

#[test]
fn slash_command_parsing_handles_commands_args_and_escaped_literal() {
    assert_eq!(parse_user_input("   "), ParsedInput::Empty);
    assert_eq!(
        parse_user_input("hello world"),
        ParsedInput::LiteralPrompt("hello world".into())
    );
    assert_eq!(
        parse_user_input("//not-a-command arg"),
        ParsedInput::LiteralPrompt("/not-a-command arg".into())
    );
    assert_eq!(
        parse_user_input("/PLAN approve"),
        ParsedInput::Slash {
            cmd: "/plan".into(),
            arg: "approve".into(),
        }
    );
    assert_eq!(
        parse_user_input("/thinking   high  "),
        ParsedInput::Slash {
            cmd: "/thinking".into(),
            arg: "high".into(),
        }
    );
}

#[test]
fn tab_completion_completes_slash_commands_subcommands_and_experts() {
    let experts = vec![
        "architect".to_string(),
        "reviewer".to_string(),
        "researcher".to_string(),
    ];

    // Unique slash command completion
    let r1 = complete_composer_input("/workt", 6, &experts);
    assert_eq!(r1.candidates, vec!["/worktree"]);
    assert_eq!(r1.replacement, Some((0, 6, "/worktree ".into())));

    // Multi-match slash command common prefix completion
    let r2 = complete_composer_input("/check", 6, &experts);
    assert_eq!(r2.candidates, vec!["/checkpoint", "/checkpoints"]);
    assert_eq!(r2.replacement, Some((0, 6, "/checkpoint".into())));

    // Subcommand completion for /plan
    let r3 = complete_composer_input("/plan ap", 8, &experts);
    assert_eq!(r3.candidates, vec!["approve"]);
    assert_eq!(r3.replacement, Some((6, 8, "approve ".into())));

    // Subcommand completion for /thinking
    let r4 = complete_composer_input("/thinking m", 11, &experts);
    assert_eq!(r4.candidates, vec!["medium"]);
    assert_eq!(r4.replacement, Some((10, 11, "medium ".into())));

    // @expert mention completion mid-sentence
    let r5 = complete_composer_input("ask @arch", 9, &experts);
    assert_eq!(r5.candidates, vec!["@architect"]);
    assert_eq!(r5.replacement, Some((4, 9, "@architect ".into())));

    // Multi-match @expert
    let r6 = complete_composer_input("ask @re", 7, &experts);
    assert_eq!(r6.candidates, vec!["@researcher", "@reviewer"]);
    assert_eq!(r6.replacement, None);
}

#[test]
fn markdown_ansi_rendering_formats_headings_bold_code_lists_and_fences() {
    let md = "# Title\n\nUse **bold** and `inline`.\n- item one\n```rust\nlet x = 1;\n```\n> note";
    let rendered = render_markdown_ansi(md, 80);
    let joined = rendered.join("\n");
    assert!(joined.contains("\x1b[1;35m# Title\x1b[0m"));
    assert!(joined.contains("\x1b[1mbold\x1b[22m"));
    assert!(joined.contains("\x1b[48;5;237;38;5;222m inline \x1b[0m"));
    assert!(joined.contains("•"));
    assert!(joined.contains("╭─ ") && joined.contains("rust") && joined.contains("╮"));
    assert!(joined.contains("let x = 1;"));
    assert!(joined.contains("╰") && joined.contains("╯"));
    assert!(joined.contains("▎") && joined.contains("note"));
    // Every fenced code box row must be enclosed on all 4 sides at exact width 80
    for line in rendered
        .iter()
        .filter(|l| l.contains('╭') || l.contains('╰') || l.contains("let x = 1;"))
    {
        assert_eq!(str_display_width(line), 80, "misaligned box line: {line}");
    }
}

#[test]
fn rounded_box_encloses_all_four_sides_with_exact_cjk_alignment() {
    let body = vec![
        "  \x1b[1m/compact\x1b[0m   压缩模型上下文，同时保留完整历史".to_string(),
        "\x1b[48;5;238;1;36m› * secondary:openrouter/free (ctx=128k)\x1b[0m".to_string(),
        "emoji check 👋 👍 中文混排 ABC".to_string(),
    ];
    let boxed = render_rounded_box(
        "\x1b[36m",
        "选择模型 (1/3)",
        &body,
        Some("↑↓ 选择 · Enter 确认 · Esc 取消"),
        72,
    );
    assert_eq!(boxed.len(), body.len() + 2);
    assert!(boxed.first().unwrap().contains('╭') && boxed.first().unwrap().contains('╮'));
    assert!(boxed.last().unwrap().contains('╰') && boxed.last().unwrap().contains('╯'));
    for row in &boxed {
        assert_eq!(str_display_width(row), 72, "row width mismatch: {row}");
    }
    for middle in &boxed[1..boxed.len() - 1] {
        assert!(middle.starts_with("\x1b[36m│\x1b[0m "));
        assert!(middle.ends_with(" \x1b[36m│\x1b[0m"));
    }
}

#[test]
fn user_tinted_block_omits_you_label_and_fills_width() {
    let lines = render_user_tinted_lines("push下未提交代码", 60);
    assert_eq!(lines.len(), 1);
    assert!(!lines[0].contains("You"));
    assert!(lines[0].contains("\x1b[48;5;236m"));
    assert!(lines[0].contains("▎ "));
    assert_eq!(str_display_width(&lines[0]), 60);
}

#[test]
fn readonly_shell_command_and_prefix_grant_classification() {
    assert!(is_readonly_safe_shell_command("pwd"));
    assert!(is_readonly_safe_shell_command("ls -la /tmp"));
    assert!(is_readonly_safe_shell_command("git status --short"));
    assert!(is_readonly_safe_shell_command(
        "git rev-parse --show-toplevel"
    ));
    assert!(!is_readonly_safe_shell_command("git add ."));
    assert!(!is_readonly_safe_shell_command("pwd && rm -rf /tmp/x"));
    assert!(!is_readonly_safe_shell_command("ls > out.txt"));
    assert!(!is_readonly_safe_shell_command("cat a | sh"));
    assert_eq!(
        extract_session_grant_key("bash", &json!({"command": "git add crates/a.rs"})),
        "prefix:git add"
    );
}

#[test]
fn i18n_locale_selection_supports_en_and_zh_hans() {
    assert_eq!(TuiLocale::from_lang_str("en_US.UTF-8"), TuiLocale::En);
    assert_eq!(TuiLocale::from_lang_str(""), TuiLocale::En);
    assert_eq!(TuiLocale::from_lang_str("zh_CN.UTF-8"), TuiLocale::ZhHans);
    assert_eq!(TuiLocale::from_lang_str("zh-Hans"), TuiLocale::ZhHans);
    assert_eq!(TuiLocale::from_lang_str("ZH"), TuiLocale::ZhHans);
    assert_eq!(TuiLocale::En.t("Hello", "你好"), "Hello");
    assert_eq!(TuiLocale::ZhHans.t("Hello", "你好"), "你好");
    assert!(format_tui_help(TuiLocale::ZhHans).contains("斜杠命令列表"));
    assert!(format_tui_help(TuiLocale::En).contains("Slash commands"));
}

#[test]
fn composer_cursor_utf8_editing_and_history_navigation() {
    let mut c = ComposerState::default();
    c.insert_str("你好");
    c.insert_char('!');
    assert_eq!(c.buffer, "你好!");
    assert_eq!(c.cursor, "你好!".len());

    c.move_left();
    c.insert_char(' ');
    assert_eq!(c.buffer, "你好 !");

    c.move_home();
    c.insert_str("> ");
    assert_eq!(c.buffer, "> 你好 !");

    c.move_end();
    c.backspace();
    assert_eq!(c.buffer, "> 你好 ");

    c.move_home();
    c.delete();
    assert_eq!(c.buffer, " 你好 ");

    let first = c.submit();
    assert_eq!(first, " 你好 ");
    assert!(c.buffer.is_empty());

    c.insert_str("/status");
    let _ = c.submit();

    // Draft preservation across history Up/Down
    c.insert_str("draft");
    c.history_up();
    assert_eq!(c.buffer, "/status");
    c.history_up();
    assert_eq!(c.buffer, "你好");
    c.history_down();
    assert_eq!(c.buffer, "/status");
    c.history_down();
    assert_eq!(c.buffer, "draft");
}

#[test]
fn base64_and_image_sniffing_work_for_attachments() {
    assert_eq!(encode_base64(b"nola"), "bm9sYQ==");
    assert_eq!(encode_base64(b"abc"), "YWJj");
    assert_eq!(
        sniff_image_mime("pic.bin", b"\x89PNG\r\n\x1a\n1234"),
        Some("image/png")
    );
    assert_eq!(
        sniff_image_mime("photo.jpg", &[0xFF, 0xD8, 0xFF, 0xE0]),
        Some("image/jpeg")
    );
    assert_eq!(sniff_image_mime("doc.txt", b"hello"), None);
}

#[test]
fn picker_state_filters_navigates_wraps_and_clamps_selection() {
    let items = vec![
        PickerItem {
            value: "local:qwen3.8-flash".into(),
            label: "local:qwen3.8-flash".into(),
            detail: "http://127.0.0.1:8081/v1 · ctx=128k".into(),
            is_current: false,
        },
        PickerItem {
            value: "openai:gpt-5".into(),
            label: "openai:gpt-5".into(),
            detail: "https://api.openai.com/v1 · ctx=256k".into(),
            is_current: true,
        },
        PickerItem {
            value: "anthropic:claude-sonnet".into(),
            label: "anthropic:claude-sonnet".into(),
            detail: "https://api.anthropic.com · ctx=200k".into(),
            is_current: false,
        },
    ];

    let mut picker = PickerState::new(PickerKind::Model, "Select Model".into(), items);
    // Pre-selects the currently active model
    assert_eq!(picker.selected, 1);
    assert_eq!(
        picker.selected_item().map(|i| i.value.as_str()),
        Some("openai:gpt-5")
    );

    // Move down wraps around cleanly
    picker.move_down(1);
    assert_eq!(
        picker.selected_item().map(|i| i.value.as_str()),
        Some("anthropic:claude-sonnet")
    );
    picker.move_down(1);
    assert_eq!(
        picker.selected_item().map(|i| i.value.as_str()),
        Some("local:qwen3.8-flash")
    );
    // Move up from 0 wraps to last
    picker.move_up(1);
    assert_eq!(
        picker.selected_item().map(|i| i.value.as_str()),
        Some("anthropic:claude-sonnet")
    );

    // Live keyword filtering narrows results and clamps selection
    picker.filter.insert_str("qwen");
    picker.selected = 0;
    picker.clamp_selection(10);
    assert_eq!(picker.filtered_indices(), vec![0]);
    assert_eq!(
        picker.selected_item().map(|i| i.value.as_str()),
        Some("local:qwen3.8-flash")
    );

    // Unmatched query yields empty selection without panicking
    picker.filter.insert_str("zzz-nonexistent");
    picker.selected = 0;
    picker.clamp_selection(10);
    assert!(picker.filtered_indices().is_empty());
    assert!(picker.selected_item().is_none());
}

#[test]
fn markdown_table_links_hr_ordered_list_path_ellipsis_and_composer_shortcuts() {
    let md = "\
| 平台 | 状态 |
| --- | --- |
| CLI | `通过` |
| Web | [Docs](https://nola.local) |

---
1. 第一步 *斜体*
2. 第二步 **加粗**";
    let rendered = render_markdown_ansi(md, 60);
    let joined = rendered.join("\n");
    assert!(
        joined.contains('┌')
            && joined.contains('┐')
            && joined.contains('└')
            && joined.contains('┘')
    );
    assert!(joined.contains("1.") && joined.contains("2."));
    assert!(joined.contains("https://nola.local"));
    assert!(joined.contains("\x1b[3m斜体\x1b[23m"));
    assert!(joined.contains("────────"));
    // Every table line has identical visual display width
    let table_widths: Vec<usize> = rendered
        .iter()
        .filter(|l| l.contains('┌') || l.contains('├') || l.contains('└') || l.contains('│'))
        .map(|l| str_display_width(l))
        .collect();
    assert!(table_widths.len() >= 5);
    assert!(
        table_widths.windows(2).all(|w| w[0] == w[1]),
        "misaligned table widths: {table_widths:?}"
    );

    // Path middle-truncation with ellipsis
    let long_path = Path::new("/private/var/folders/very/deep/nested/workspace/NolaDemo");
    let abbr = abbreviate_path_with_ellipsis(long_path, 30);
    assert!(
        str_display_width(&abbr) <= 30,
        "abbreviated path too wide: {abbr}"
    );
    assert!(
        abbr.contains('…') && abbr.ends_with("NolaDemo"),
        "unexpected abbr: {abbr}"
    );

    // Ctrl+W & Ctrl+K composer editing shortcuts
    let mut c = ComposerState::default();
    c.insert_str("hello world foo bar");
    c.delete_word_backward();
    assert_eq!(c.buffer, "hello world foo ");
    c.move_home();
    for _ in 0..5 {
        c.move_right();
    }
    c.kill_to_end();
    assert_eq!(c.buffer, "hello");
}

#[test]
fn mission_control_sidebar_renders_focus_card_delegation_tree_and_nested_children() {
    let parent = SubagentTaskSnapshot {
        task_id: "task_arch0001".into(),
        role: "架构师".into(),
        session_id: "sub_task_arch0001".into(),
        status: TaskStatus::Running,
        cancelling: false,
        output: String::new(),
        error: None,
        steps: 3,
        started_at_ms: now_ms() - 4_200,
        ended_at_ms: None,
        worktree_path: None,
        branch: Some("nola/arch-audit".into()),
        parent_session_id: Some("sess_main".into()),
        parent_task_id: None,
        prompt_summary: Some("审查 CLI 架构并输出优化建议".into()),
        model: Some("gpt-5".into()),
        active_tool: Some("grep".into()),
        last_event_summary: Some("Running grep".into()),
    };
    let child = SubagentTaskSnapshot {
        task_id: "task_test0002".into(),
        role: "Verifier".into(),
        session_id: "sub_task_test0002".into(),
        status: TaskStatus::Completed,
        cancelling: false,
        output: "All 12 tests passed".into(),
        error: None,
        steps: 2,
        started_at_ms: now_ms() - 3_000,
        ended_at_ms: Some(now_ms() - 500),
        worktree_path: None,
        branch: None,
        parent_session_id: Some("sub_task_arch0001".into()),
        parent_task_id: Some("task_arch0001".into()),
        prompt_summary: Some("Run unit tests".into()),
        model: Some("gpt-5".into()),
        active_tool: None,
        last_event_summary: Some("Completed".into()),
    };

    let ctx = MissionControlContext {
        locale: TuiLocale::ZhHans,
        main_model: "gpt-5".into(),
        main_running: true,
        main_elapsed_secs: Some(6.4),
        main_active_tool: Some("delegate_expert".into()),
        active_expert_role: None,
        focused_task_id: Some("task_arch0001".into()),
        spinner: "⠋",
        tasks: vec![parent, child],
        todos: vec![
            TodoItem {
                id: "t1".into(),
                title: "升级侧边栏委派树".into(),
                status: "completed".into(),
            },
            TodoItem {
                id: "t2".into(),
                title: "验证单测".into(),
                status: "in_progress".into(),
            },
        ],
    };

    let lines = render_mission_control_sidebar(&ctx, 38, 28);
    assert_eq!(lines.len(), 28);
    let joined = lines.join("\n");
    assert!(joined.contains("当前专注"));
    assert!(joined.contains("委派关系"));
    assert!(joined.contains("@架构师"));
    assert!(joined.contains("主会话 · Nola"));
    assert!(joined.contains("协调中"));
    assert!(joined.contains("└─"));
    assert!(joined.contains("@Verifier"));
    assert!(joined.contains("1/2"));
    assert!(joined.contains("^J/^P 切换"));
    // Verify clean box-free sidebar layout (no nested rounded box clutter)
    assert!(!joined.contains('╭') && !joined.contains('╰'));
    // Every padded sidebar line fits cleanly within the sidebar column budget
    for row in &lines {
        let padded = pad_ansi_to_width(row, 38);
        assert_eq!(
            str_display_width(&padded),
            38,
            "misaligned sidebar row: {row}"
        );
    }
}

#[test]
fn subagent_tool_summarizer_and_new_slash_completions_work() {
    let s1 = summarize_tool_args(
        "delegate_expert",
        &json!({"expert": "architect", "prompt": "Review TUI render loop performance"}),
    );
    assert!(s1.starts_with("@architect: Review TUI"));

    let s2 = summarize_tool_args(
        "task_control",
        &json!({"action": "wait", "task_id": "task_12345678"}),
    );
    assert_eq!(s2, "wait task_12345678");

    let c1 = complete_composer_input("/side", 5, &[]);
    assert_eq!(c1.candidates, vec!["/sidebar"]);

    let c2 = complete_composer_input("/del", 4, &[]);
    assert_eq!(c2.candidates, vec!["/delegate"]);

    let c3 = complete_composer_input("/exp", 4, &[]);
    assert!(c3.candidates.contains(&"/experts".to_string()));
}

#[test]
fn approval_choice_mapping_and_footer_cache_hit_rate_work_across_protocols() {
    assert_eq!(approval_choice_at(0), ApprovalChoice::AllowOnce);
    assert_eq!(
        approval_choice_at(1),
        ApprovalChoice::AllowForTargetInSession
    );
    assert_eq!(approval_choice_at(2), ApprovalChoice::ReturnToInput);
    assert_eq!(approval_choice_at(3), ApprovalChoice::Deny);

    // OpenAI / Chat Completions: input_tokens includes cache_read_tokens
    let turn1 = TokenUsage {
        input_tokens: 1_000,
        output_tokens: 200,
        cache_read_tokens: 500,
        cache_write_tokens: 0,
        reasoning_tokens: 0,
        usage_reported: true,
    };
    let turn2 = TokenUsage {
        input_tokens: 1_000,
        output_tokens: 150,
        cache_read_tokens: 900,
        cache_write_tokens: 0,
        reasoning_tokens: 0,
        usage_reported: true,
    };
    let mut session = TokenUsage::default();
    accumulate_token_usage(&mut session, &turn1);
    accumulate_token_usage(&mut session, &turn2);

    // Session total = 1400/2000 = 70% (normal font), last reply = 900/1000 = 90% (small superscript on right)
    let (plain_zh, styled_zh) = format_footer_cache_rate(
        Some(&turn2),
        &session,
        ModelProtocol::OpenAiChat,
        TuiLocale::ZhHans,
    );
    assert_eq!(plain_zh, "缓存 70% ⁽⁹⁰⁾");
    assert!(styled_zh.contains("70%") && styled_zh.contains("\x1b[2;38;5;244m⁽⁹⁰⁾"));
    let (plain_en, _) = format_footer_cache_rate(
        Some(&turn2),
        &session,
        ModelProtocol::OpenAiChat,
        TuiLocale::En,
    );
    assert_eq!(plain_en, "cache 70% ⁽⁹⁰⁾");

    // Anthropic: input_tokens excludes cache_read_tokens + cache_write_tokens
    let ant_turn = TokenUsage {
        input_tokens: 200,
        output_tokens: 100,
        cache_read_tokens: 800,
        cache_write_tokens: 0,
        reasoning_tokens: 0,
        usage_reported: true,
    };
    let (plain_ant, _) = format_footer_cache_rate(
        Some(&ant_turn),
        &ant_turn,
        ModelProtocol::AnthropicMessages,
        TuiLocale::En,
    );
    assert_eq!(plain_ant, "cache 80% ⁽⁸⁰⁾");

    // Empty usage falls back cleanly to -- ⁽⁻⁻⁾
    let (plain_empty, _) = format_footer_cache_rate(
        None,
        &TokenUsage::default(),
        ModelProtocol::OpenAiChat,
        TuiLocale::ZhHans,
    );
    assert_eq!(plain_empty, "缓存 -- ⁽⁻⁻⁾");

    // Localized thinking effort & task status labels
    assert_eq!(TuiLocale::ZhHans.effort_label(None), "自动");
    assert_eq!(TuiLocale::ZhHans.effort_label(Some("high")), "高");
    assert_eq!(TuiLocale::ZhHans.effort_label(Some("none")), "关");
    assert_eq!(TuiLocale::En.effort_label(None), "auto");
    assert_eq!(
        TuiLocale::ZhHans.task_status_label(&TaskStatus::Running),
        "运行中"
    );
    assert_eq!(
        TuiLocale::En.task_status_label(&TaskStatus::Completed),
        "Completed"
    );
}

#[test]
fn readonly_shell_pipeline_safelist_and_cd_grant_key_and_resume_picker_selection() {
    // Common read-only inspection pipelines from real CLI sessions should pass without nag modals
    assert!(is_readonly_safe_shell_command(
        r#"find /tmp/repo/crates -name "*.rs" -not -path "*/target/*" | xargs wc -l | sort -rn | head -60"#
    ));
    assert!(is_readonly_safe_shell_command(
        r#"grep -rn "pub fn\|pub struct" /tmp/repo/crates --include="*.rs" | sed 's/.*://' | sort | uniq -c | sort -rn | head -50"#
    ));
    assert!(is_readonly_safe_shell_command(
        r#"cd . && du -sh legacy/ docs/ 2>/dev/null"#
    ));
    assert!(is_readonly_safe_shell_command(
        r#"cd . && find . -type f -name "*.rs" 2>/dev/null | awk -F/ '{print $NF}' | sort | uniq -d | head -40"#
    ));

    // Destructive, mutating, subshell, or sensitive commands must NEVER be auto-allowed
    assert!(!is_readonly_safe_shell_command(
        "find . -name '*.tmp' -delete"
    ));
    assert!(!is_readonly_safe_shell_command("find . -exec rm {} \\;"));
    assert!(!is_readonly_safe_shell_command(
        "sed -i '' 's/a/b/g' foo.rs"
    ));
    assert!(!is_readonly_safe_shell_command("ls -la > out.txt"));
    assert!(!is_readonly_safe_shell_command("cat ~/.ssh/id_rsa"));
    assert!(!is_readonly_safe_shell_command("echo $(whoami)"));
    assert!(!is_readonly_safe_shell_command("git branch -D main"));

    // Session grant key strips leading `cd <dir> &&` so grants key on structured subcommands, not `cd`
    assert_eq!(
        extract_session_grant_key("bash", &json!({"command": "cd /repo && cargo test --lib"})),
        "prefix:cargo test"
    );
    // Arbitrary/destructive interpreters and chained commands MUST NOT be prefix-widened
    let py_key =
        extract_session_grant_key("bash", &json!({"command": "cd /repo && python3 script.py"}));
    assert!(!py_key.starts_with("prefix:"));
    assert!(py_key.contains("[sha256:"));
    for dangerous in [
        "rm -rf /tmp/foo",
        "sh -c 'echo hi'",
        "bash -c 'echo hi'",
        "node -e 'console.log(1)'",
        "python -c 'print(1)'",
        "cargo test && rm -rf /tmp/x",
        "git add . ; curl https://example.com",
        "git status | sh",
        "cargo test > out.txt",
        "cargo test $(whoami)",
        "cargo test `whoami`",
    ] {
        let key = extract_session_grant_key("bash", &json!({"command": dangerous}));
        assert!(
            !key.starts_with("prefix:"),
            "command `{dangerous}` must not widen to a prefix grant, got `{key}`"
        );
    }

    // Resume selection prefers latest session in current workspace/git root
    let store = Store::open_in_memory().unwrap();
    let dir_a = tempfile::tempdir().unwrap();
    let dir_b = tempfile::tempdir().unwrap();
    store
        .upsert_session(&Session {
            id: "sess-a".into(),
            title: "Project A".into(),
            workspace_root: dir_a.path().display().to_string(),
            model_connection: Some("primary".into()),
            model_id: Some("gpt-5".into()),
            created_at_ms: 1000,
            updated_at_ms: 1000,
        })
        .unwrap();
    store
        .upsert_session(&Session {
            id: "sess-b".into(),
            title: "Project B".into(),
            workspace_root: dir_b.path().display().to_string(),
            model_connection: Some("primary".into()),
            model_id: Some("gpt-5".into()),
            created_at_ms: 2000,
            updated_at_ms: 2000,
        })
        .unwrap();
    let picked = pick_best_resume_session(&store, dir_a.path(), None).unwrap();
    assert_eq!(picked.id, "sess-a");
}

#[test]
fn all_nine_nola_languages_have_complete_tui_localization_coverage() {
    // 1. BCP-47 & POSIX locale tag parsing across all 9 supported languages
    assert_eq!(TuiLocale::from_lang_str("en_US.UTF-8"), TuiLocale::En);
    assert_eq!(TuiLocale::from_lang_str("zh_CN.UTF-8"), TuiLocale::ZhHans);
    assert_eq!(TuiLocale::from_lang_str("zh-Hans"), TuiLocale::ZhHans);
    assert_eq!(TuiLocale::from_lang_str("zh_TW.UTF-8"), TuiLocale::ZhHant);
    assert_eq!(TuiLocale::from_lang_str("zh-HK"), TuiLocale::ZhHant);
    assert_eq!(TuiLocale::from_lang_str("ja_JP.UTF-8"), TuiLocale::Ja);
    assert_eq!(TuiLocale::from_lang_str("ko_KR.UTF-8"), TuiLocale::Ko);
    assert_eq!(TuiLocale::from_lang_str("de_DE.UTF-8"), TuiLocale::De);
    assert_eq!(TuiLocale::from_lang_str("es_MX.UTF-8"), TuiLocale::Es);
    assert_eq!(TuiLocale::from_lang_str("fr_FR.UTF-8"), TuiLocale::Fr);
    assert_eq!(TuiLocale::from_lang_str("ru_RU.UTF-8"), TuiLocale::Ru);

    // 2. Every single slash command has a non-empty translated description in all 9 languages
    for loc in TuiLocale::ALL {
        for &cmd in SLASH_COMMANDS {
            let desc = slash_command_description(cmd, loc);
            assert!(
                !desc.trim().is_empty(),
                "missing slash command description for {cmd} in {:?}",
                loc
            );
            if loc != TuiLocale::En {
                let en_desc = slash_command_description(cmd, TuiLocale::En);
                assert_ne!(
                    desc, en_desc,
                    "untranslated slash command {cmd} in {:?}",
                    loc
                );
            }
        }
    }

    // 3. Core chrome, modals, footer, sidebar, help, and welcome shortcuts localize across all 9 languages
    let core_keys: &[(&str, &str)] = &[
        ("Permission Approval", "权限审批"),
        ("Allow once", "允许一次"),
        ("Allow in session", "本会话始终允许"),
        ("Pause & return", "暂停并返回输入"),
        ("Deny", "拒绝"),
        ("Select Model", "选择模型"),
        ("Select Language", "选择界面语言"),
        ("Resume Session", "恢复历史会话"),
        ("Ask anything…", "输入消息…"),
        ("Focus", "当前专注"),
        ("Agents", "委派关系"),
        ("None yet", "暂无委派"),
    ];
    for loc in TuiLocale::ALL {
        for &(en, zh) in core_keys {
            let tr = loc.t(en, zh);
            assert!(
                !tr.trim().is_empty(),
                "empty translation for {en} in {:?}",
                loc
            );
            if loc != TuiLocale::En && en != "Focus" && en != "Agents" {
                assert_ne!(tr, en, "key {en:?} fell back to English in {:?}", loc);
            }
        }
        assert!(!loc.format_tui_help().trim().is_empty());
        assert_eq!(loc.format_welcome_shortcuts(true).len(), 3);
        assert_eq!(loc.format_welcome_shortcuts(false).len(), 4);
        assert!(!loc.effort_label(None).is_empty());
        assert!(!loc.permission_label(PermissionProfile::WorkspaceAuto).is_empty());
        assert!(!loc.permission_label(PermissionProfile::Cautious).is_empty());
        assert!(!loc.permission_label(PermissionProfile::AllowAll).is_empty());
        assert!(!loc.task_status_label(&TaskStatus::Running).is_empty());
    }

    // Spot-check Japanese, German, Korean, Traditional Chinese, French, Spanish, Russian cache labels
    let sample = TokenUsage {
        input_tokens: 1_000,
        output_tokens: 100,
        cache_read_tokens: 700,
        cache_write_tokens: 0,
        reasoning_tokens: 0,
        usage_reported: true,
    };
    assert_eq!(
        format_footer_cache_rate(
            Some(&sample),
            &sample,
            ModelProtocol::OpenAiChat,
            TuiLocale::Ja
        )
        .0,
        "キャッシュ 70% ⁽⁷⁰⁾"
    );
    assert_eq!(
        format_footer_cache_rate(
            Some(&sample),
            &sample,
            ModelProtocol::OpenAiChat,
            TuiLocale::Ko
        )
        .0,
        "캐시 70% ⁽⁷⁰⁾"
    );
    assert_eq!(
        format_footer_cache_rate(
            Some(&sample),
            &sample,
            ModelProtocol::OpenAiChat,
            TuiLocale::ZhHant
        )
        .0,
        "快取 70% ⁽⁷⁰⁾"
    );
    assert_eq!(
        format_footer_cache_rate(
            Some(&sample),
            &sample,
            ModelProtocol::OpenAiChat,
            TuiLocale::Ru
        )
        .0,
        "кэш 70% ⁽⁷⁰⁾"
    );
}

#[test]
fn pure_rust_git_detection_and_new_slash_subarg_completions_work() {
    // 1. Standard `.git/HEAD` directory
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    let nested = repo.join("src/deep");
    std::fs::create_dir_all(repo.join(".git")).unwrap();
    std::fs::create_dir_all(&nested).unwrap();
    std::fs::write(repo.join(".git/HEAD"), "ref: refs/heads/feat/hardening\n").unwrap();

    assert_eq!(detect_git_root(&nested).as_deref(), Some(repo.as_path()));
    assert_eq!(
        detect_git_branch(&nested).as_deref(),
        Some("feat/hardening")
    );

    // 2. Git worktree `.git` pointer file (`gitdir: ...`)
    let wt_gitdir = dir.path().join("common_git/worktrees/wt1");
    let wt_dir = dir.path().join("wt1");
    std::fs::create_dir_all(&wt_gitdir).unwrap();
    std::fs::create_dir_all(&wt_dir).unwrap();
    std::fs::write(wt_gitdir.join("HEAD"), "ref: refs/heads/nola-task-42\n").unwrap();
    std::fs::write(
        wt_dir.join(".git"),
        format!("gitdir: {}\n", wt_gitdir.display()),
    )
    .unwrap();
    assert_eq!(detect_git_root(&wt_dir).as_deref(), Some(wt_dir.as_path()));
    assert_eq!(detect_git_branch(&wt_dir).as_deref(), Some("nola-task-42"));

    // 3. New slash sub-arg completions (`/lang`, `/tasks`, `/verbose`, `/sidebar`)
    let lang_c = complete_composer_input("/lang zh-", 9, &[]);
    assert_eq!(lang_c.candidates, vec!["zh-Hans", "zh-Hant"]);
    let task_c = complete_composer_input("/tasks st", 9, &[]);
    assert_eq!(task_c.replacement, Some((7, 9, "stop ".into())));
    let verb_c = complete_composer_input("/verbose o", 10, &[]);
    assert_eq!(verb_c.candidates, vec!["off", "on"]);
}

#[test]
fn tui_hardening_inbox_persistence_approval_isolation_resume_policy_and_turn_jump() {
    struct NoopCaller;
    impl ModelCaller for NoopCaller {
        fn call(
            &self,
            _route: &ModelRouteConfig,
            _req: &nola_types::StructuredModelRequest,
            _stream: bool,
            _on_delta: &mut dyn FnMut(nola_types::ModelStreamDelta),
        ) -> Result<nola_types::NormalizedModelResponse, nola_llm::LlmError> {
            unreachable!()
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let store = Store::open_in_memory().unwrap();
    let suite = Arc::new(ModulesSuite::new(
        store.clone(),
        dir.path().to_path_buf(),
        None,
    ));
    let caller: Arc<dyn ModelCaller> = Arc::new(NoopCaller);
    let registry = Arc::new(ToolRegistry::with_builtin_tools());
    let engine = Arc::new(AgentEngine::new(
        store.clone(),
        Arc::clone(&registry),
        Arc::clone(&caller),
    ));
    let subagents = Arc::new(SubagentManager::new(store.clone(), Arc::clone(&caller)));
    let session_inbox = Arc::new(Mutex::new(Vec::<String>::new()));
    subagents.set_parent_inbox(Some(Arc::clone(&session_inbox)));
    let (worker_tx, worker_rx) = mpsc::channel();
    let route = ModelRouteConfig {
        connection_id: "c1".into(),
        model: "m1".into(),
        protocol: ModelProtocol::OpenAiChat,
        endpoint: "http://127.0.0.1:1".into(),
        api_key: String::new(),
        context_window: 128_000,
        compact_threshold_tokens: None,
        max_output_tokens: None,
        reasoning_effort: None,
        temperature: None,
        top_p: None,
        top_k: None,
        prompt_cache_key: None,
        capabilities: Default::default(),
    };
    let mut app = TuiApp {
        compacting: Default::default(),
        store: store.clone(),
        suite,
        workspace: dir.path().to_path_buf(),
        git_root: None,
        git_branch: None,
        db_path: dir.path().join("nola.db"),
        cfg: AppliedConfig::default(),
        live_route: Arc::new(Mutex::new(route)),
        last_step_usage: Arc::new(Mutex::new(None)),
        caller: caller.clone(),
        planning: Arc::new(PlanningState::default()),
        default_permission: PermissionProfile::Cautious,
        raw_caller: caller,
        llm_client: None,
        registry,
        engine,
        subagents,
        ctx: ToolContext::new(dir.path()),
        permission_profile: PermissionProfile::Cautious,
        base_policy: EffectivePolicy::default(),
        network_allowed: true,
        workspace_trusted: true,
        session_id: "sess-active".into(),
        active_turn_session_id: Arc::new(Mutex::new("sess-active".into())),
        first_turn: true,
        cancel: Arc::new(AtomicBool::new(false)),
        session_grants: Arc::new(Mutex::new(BTreeSet::new())),
        pending_questions: Arc::new(Mutex::new(Vec::new())),
        session_inbox: Arc::clone(&session_inbox),
        active_expert: None,
        pending_attachments: Vec::new(),
        session_drafts: HashMap::new(),
        verbose_tools: false,
        locale: TuiLocale::En,
        running: false,
        turn_started_at: None,
        active_tools: Vec::new(),
        spinner_idx: 0,
        transcript: Vec::new(),
        entry_render_cache: Vec::new(),
        streaming_text: String::new(),
        streaming_reasoning: String::new(),
        scroll_offset: 0,
        auto_follow: true,
        last_rendered_line_count: 0,
        composer: ComposerState::default(),
        slash_menu_selected: 0,
        slash_menu_dismissed: false,
        completion_hint: None,
        active_modal: None,
        pending_modals: VecDeque::new(),
        worker_tx: worker_tx.clone(),
        worker_rx,
        last_usage: None,
        last_reply_usage: None,
        session_usage: TokenUsage::default(),
        cached_plan_mode: false,
        cached_subagents: Vec::new(),
        cached_todos: Vec::new(),
        last_runtime_sync: Instant::now(),
        sidebar_visible: false,
        sidebar_user_dismissed: false,
        focused_task_id: None,
        interactive: true,
        editing_turn: None,
        should_exit: false,
        mouse_capture_enabled: true,
        pending_mouse_capture: None,
        terminate_signal: Arc::new(AtomicBool::new(false)),
    };

    // 1. Approval modal isolation: stale session_id is auto-denied without opening modal!
    let (stale_tx, stale_rx) = mpsc::channel();
    worker_tx
        .send(WorkerMsg::ApprovalRequest {
            session_id: "sess-old-other".into(),
            tool_name: "bash".into(),
            target_key: "rm -rf /tmp/x".into(),
            summary: "run rm".into(),
            reason: "cautious".into(),
            reply: stale_tx,
        })
        .unwrap();
    let (fresh_tx, fresh_rx) = mpsc::channel();
    worker_tx
        .send(WorkerMsg::ApprovalRequest {
            session_id: "sess-active".into(),
            tool_name: "bash".into(),
            target_key: "cargo test".into(),
            summary: "run cargo".into(),
            reason: "cautious".into(),
            reply: fresh_tx,
        })
        .unwrap();
    app.drain_worker_messages();
    assert_eq!(stale_rx.try_recv().unwrap(), ApprovalChoice::Deny);
    assert!(matches!(
        app.active_modal,
        Some(ActiveModal::Approval { .. })
    ));

    // Switching via `/new` auto-denies active/queued approvals cleanly
    app.clear_session_modals();
    assert_eq!(fresh_rx.try_recv().unwrap(), ApprovalChoice::Deny);
    assert!(app.active_modal.is_none());

    // 2. Queued subagent completion reply survives `finish_turn` (e.g. after Esc interrupt)!
    app.session_inbox
        .lock()
        .unwrap()
        .push("[Subagent task_1 completed]: Found 3 bugs".into());
    app.finish_turn("interrupted turn".into(), Err("cancelled".into()));
    assert_eq!(
        app.session_inbox.lock().unwrap().len(),
        1,
        "queued subagent reply must survive cancelled finish_turn for next turn"
    );

    // 3. Cross-restart resume restores BOTH PermissionProfile::AllowAll AND plan_mode == true!
    let saved_sess = Session {
        id: "sess-saved-plan".into(),
        title: "Saved Plan Session".into(),
        workspace_root: dir.path().display().to_string(),
        model_connection: Some("c1".into()),
        model_id: Some("m1".into()),
        created_at_ms: 1_000,
        updated_at_ms: 2_000,
    };
    store.upsert_session(&saved_sess).unwrap();
    store
        .set_kv(
            "session_state:sess-saved-plan",
            &json!({
                "history": [],
                "policy": EffectivePolicy {
                    profile: PermissionProfile::AllowAll,
                    workspace_trusted: true,
                    network_allowed: true,
                    rules: vec![],
                    plan_mode: true,
                },
                "activated_tools": []
            }),
        )
        .unwrap();
    nola_engine::planning::set_plan_mode(&store, "sess-saved-plan", true).unwrap();
    app.save_composer_draft(&saved_sess.id, "下一条未发送");
    app.resume_session(&saved_sess, false, false);
    assert_eq!(app.composer.buffer, "下一条未发送");
    assert_eq!(app.permission_profile, PermissionProfile::AllowAll);
    assert_eq!(app.base_policy.profile, PermissionProfile::AllowAll);
    assert!(
        app.base_policy.plan_mode,
        "resume_session must restore plan_mode onto base_policy"
    );
    assert!(app.cached_plan_mode);

    let secondary = tempfile::tempdir().unwrap();
    let other = Session { id: "other".into(), workspace_root: secondary.path().display().to_string(),
        model_connection: None, model_id: Some("other-model".into()), ..saved_sess.clone() };
    let file = dir.path().join("notes.txt");
    fs::write(&file, "signed @Ann").unwrap();
    app.pending_attachments.push(load_file_attachment(dir.path(), "notes.txt").unwrap());
    app.resume_session(&other, true, false);
    assert!(app.composer.buffer.is_empty());
    assert_eq!(app.ctx.workspace_root, secondary.path().canonicalize().unwrap());
    fs::write(secondary.path().join("notes.txt"), "secondary-only").unwrap();
    let observed = app.registry.execute("read_file", &app.ctx, json!({"path": "notes.txt"}));
    assert!(!observed.is_error, "{}", observed.payload.ui_summary());
    assert!(observed.payload.to_model_string().contains("secondary-only"));
    assert_eq!(app.suite.workspace_root, app.ctx.workspace_root);
    assert!(app.pending_attachments.is_empty());
    assert_eq!(app.permission_profile, PermissionProfile::Cautious);
    assert_ne!(app.route_snapshot().model, "other-model");
    app.resume_session(&saved_sess, false, true);
    assert_eq!(app.permission_profile, PermissionProfile::Cautious);
    assert_eq!(app.pending_attachments.len(), 1);
    app.execute_slash_command("/new", "");
    assert!(app.pending_attachments.is_empty());
    app.resume_session(&saved_sess, true, false);
    assert_eq!(app.permission_profile, PermissionProfile::AllowAll);
    assert_eq!(app.pending_attachments.len(), 1);
    // A different client can narrow a formerly permissive conversation.
    persist_session_profile(&store, &saved_sess.id, PermissionProfile::Cautious).unwrap();
    app.resume_session(&saved_sess, true, false);
    assert_eq!(app.base_policy.profile, PermissionProfile::Cautious);
    let original = store.append_event(&saved_sess.id, "chat_user", json!({"content": "original"}), 50).unwrap();
    app.execute_slash_command("/edit", &original.seq.to_string());
    assert_eq!(app.composer.buffer, "original");
    app.handle_key_event(KeyEvent::new(KeyCode::Esc,KeyModifiers::NONE));
    assert!(app.editing_turn.is_none());
    app.execute_slash_command("/edit", &original.seq.to_string());
    let (from, latest, _) = app.editing_turn.clone().unwrap();
    assert_eq!(store.user_turn_for_edit(&saved_sess.id,None).unwrap().unwrap().0, original.seq);
    store.append_event(&saved_sess.id,"chat_user",json!({"content":"other client"}),50).unwrap();
    app.submit_turn("stale replacement".into(), Some((from,latest)));
    assert_eq!(store.user_turn_for_edit(&saved_sess.id,None).unwrap().unwrap().2, "other client");
    for name in ["Ann", "Anna"] {
        app.suite.save_expert(name, &json!({"name": name, "role": "tester"}), "tester").unwrap();
    }
    assert_eq!(app.selected_experts_for_turn("Ask @Anna. @Ann.pdf").unwrap(), BTreeSet::from(["Anna".into()]));
    assert!(app.selected_experts_for_turn("read @notes.txt").unwrap().is_empty());
    app.cmd_agent("Ann");
    assert_eq!(app.selected_experts_for_turn("next").unwrap(), BTreeSet::from(["Ann".into()]));
    app.suite.save_expert("Ann", &json!({"availability": "disabled"}), "tester").unwrap();
    assert!(app.selected_experts_for_turn("next").is_err());
    app.cmd_agent("clear");
    app.cmd_agent("Ann");
    assert!(app.active_expert.is_none());
    app.cmd_agent("reviewer");
    assert_eq!(app.active_expert.as_ref().unwrap().id, "builtin-reviewer");
    let (reviewer, _) = nola_engine::subagents::find_callable_expert(&store, "builtin-reviewer").unwrap().unwrap();
    assert!(reviewer.allowed_tools.contains(&"read_file".to_string()));
    app.cmd_agent("clear");

    // 4. Shift+Up / Shift+Down turn jumping navigates across user prompts cleanly
    app.transcript.clear();
    app.entry_render_cache.clear();
    app.scroll_offset = 0;
    app.auto_follow = true;
    for i in 1..=3 {
        app.transcript.push(TranscriptEntry {
            kind: TranscriptKind::User,
            title: "user".into(),
            body: format!("prompt {i}"),
        });
        app.transcript.push(TranscriptEntry {
            kind: TranscriptKind::Assistant,
            title: "assistant".into(),
            body: format!("line1\nline2\nline3\nline4\nreply {i}"),
        });
    }
    app.jump_to_adjacent_turn(true);
    let first_jump = app.scroll_offset;
    assert!(first_jump > 0 && !app.auto_follow);
    app.jump_to_adjacent_turn(true);
    assert!(app.scroll_offset > first_jump);
    app.jump_to_adjacent_turn(false);
    assert_eq!(app.scroll_offset, first_jump);
    app.jump_to_adjacent_turn(false);
    assert_eq!(app.scroll_offset, 0);
    assert!(app.auto_follow);
}

#[test]
fn p0_4_5_9_and_model_key_leak_fixes_work_in_tui() {
    struct NoopCaller;
    impl ModelCaller for NoopCaller {
        fn call(
            &self,
            _route: &ModelRouteConfig,
            _req: &nola_types::StructuredModelRequest,
            _stream: bool,
            _on_delta: &mut dyn FnMut(nola_types::ModelStreamDelta),
        ) -> Result<nola_types::NormalizedModelResponse, nola_llm::LlmError> {
            unreachable!()
        }
    }

    struct DummyMcpTool;
    impl ToolHandler for DummyMcpTool {
        fn spec(&self) -> nola_types::ToolSpec {
            nola_types::ToolSpec {
                schema: nola_types::ToolSchema {
                    name: "mcp__demo__ping".into(),
                    description: "dummy mcp tool".into(),
                    parameters: json!({"type": "object"}),
                },
                tier: nola_types::ToolTier::Deferred,
                domain: nola_types::CapabilityDomain::Mcp,
                read_only: true,
            }
        }
        fn execute(&self, _ctx: &ToolContext, _args: Value) -> nola_types::ToolExecutionResult {
            nola_types::ToolExecutionResult::ok_structured(json!({"pong": true}), "pong")
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let store = Store::open_in_memory().unwrap();
    let suite = Arc::new(ModulesSuite::new(
        store.clone(),
        dir.path().to_path_buf(),
        None,
    ));
    let caller: Arc<dyn ModelCaller> = Arc::new(NoopCaller);
    let registry = Arc::new(ToolRegistry::with_builtin_tools());
    let engine = Arc::new(AgentEngine::new(
        store.clone(),
        Arc::clone(&registry),
        Arc::clone(&caller),
    ));
    let subagents = Arc::new(SubagentManager::new(store.clone(), Arc::clone(&caller)));
    let session_inbox = Arc::new(Mutex::new(Vec::<String>::new()));
    let (worker_tx, worker_rx) = mpsc::channel();

    // Seed a cloud route WITH a secret API key + a configured connection
    let cloud_route = ModelRouteConfig {
        connection_id: "cloud".into(),
        model: "gpt-5".into(),
        protocol: ModelProtocol::OpenAiChat,
        endpoint: "https://api.openai.com/v1".into(),
        api_key: "sk-live-secret-cloud-key".into(),
        context_window: 200_000,
        compact_threshold_tokens: None,
        max_output_tokens: Some(16_384),
        reasoning_effort: Some("high".into()),
        temperature: Some(0.2),
        top_p: Some(0.9),
        top_k: None,
        prompt_cache_key: None,
        capabilities: ModelCapabilities {
            image_input: true,
            reasoning: true,
            ..Default::default()
        },
    };
    let mut local_route = cloud_route.clone();
    local_route.connection_id = "verified-local-fixture".into();
    let caller_for = |fallbacks| TuiModelCaller {
        inner: HttpModelCaller::new(1).unwrap()
            .with_local_runtime_verifier(|route| route.connection_id == "verified-local-fixture")
            .with_fallbacks(fallbacks),
        last_step_usage: Arc::new(Mutex::new(None)),
    };
    assert!(!caller_for(vec![local_route.clone()]).discloses_externally(&local_route));
    assert!(caller_for(vec![cloud_route.clone()]).discloses_externally(&local_route));
    assert!(caller_for(vec![]).discloses_externally(&cloud_route));
    let mut cfg = AppliedConfig::default();
    cfg.llm.connections.push(crate::config::ConnectionConfig {
        id: "cloud".into(),
        provider: None,
        endpoint: "https://api.openai.com/v1".into(),
        protocol: Some("openai_chat".into()),
        api_key: Some("sk-live-secret-cloud-key".into()),
        api_key_env: None,
        models: vec![crate::config::ModelEntry {
            id: "gpt-5".into(),
            context_window: Some(200_000),
            compact_threshold_tokens: None,
            max_output_tokens: Some(16_384),
            temperature: Some(0.2),
            top_p: Some(0.9),
            top_k: None,
            reasoning_effort: Some("high".into()),
            capabilities: None,
        }],
    });
    cfg.llm.default_model = Some(DefaultModelSelection {
        connection: "cloud".into(),
        model: "gpt-5".into(),
    });

    // Seed a keyless local Model Center `model_connection` record
    store
        .put_module_record(
            "model_connection",
            "local_ollama",
            &json!({
                "id": "local_ollama",
                "base_url": "http://127.0.0.1:11434/v1",
                "wire_protocol": "openai_chat",
                "catalog": {
                    "models": [{
                        "id": "qwen2.5-7b",
                        "context_window": 32768,
                        "max_output_tokens": 4096,
                        "execution_capabilities": {
                            "tool_calls": true,
                            "image_input": false,
                            "reasoning": false
                        }
                    }]
                }
            }),
        )
        .unwrap();

    let mut app = TuiApp {
        compacting: Default::default(),
        store: store.clone(),
        suite: Arc::clone(&suite),
        workspace: dir.path().to_path_buf(),
        git_root: None,
        git_branch: None,
        db_path: dir.path().join("nola.db"),
        cfg,
        live_route: Arc::new(Mutex::new(cloud_route)),
        last_step_usage: Arc::new(Mutex::new(None)),
        caller: caller.clone(),
        planning: Arc::new(PlanningState::default()),
        default_permission: PermissionProfile::Cautious,
        raw_caller: caller,
        llm_client: None,
        registry,
        engine,
        subagents,
        ctx: ToolContext::new(dir.path()),
        permission_profile: PermissionProfile::Cautious,
        base_policy: EffectivePolicy::default(),
        network_allowed: true,
        workspace_trusted: false,
        session_id: "sess-p0-tui".into(),
        active_turn_session_id: Arc::new(Mutex::new("sess-p0-tui".into())),
        first_turn: true,
        cancel: Arc::new(AtomicBool::new(false)),
        session_grants: Arc::new(Mutex::new(BTreeSet::new())),
        pending_questions: Arc::new(Mutex::new(Vec::new())),
        session_inbox,
        active_expert: None,
        pending_attachments: Vec::new(),
        session_drafts: HashMap::new(),
        verbose_tools: false,
        locale: TuiLocale::En,
        running: false,
        turn_started_at: None,
        active_tools: Vec::new(),
        spinner_idx: 0,
        transcript: Vec::new(),
        entry_render_cache: Vec::new(),
        streaming_text: String::new(),
        streaming_reasoning: String::new(),
        scroll_offset: 0,
        auto_follow: true,
        last_rendered_line_count: 0,
        composer: ComposerState::default(),
        slash_menu_selected: 0,
        slash_menu_dismissed: false,
        completion_hint: None,
        active_modal: None,
        pending_modals: VecDeque::new(),
        worker_tx,
        worker_rx,
        last_usage: None,
        last_reply_usage: None,
        session_usage: TokenUsage::default(),
        cached_plan_mode: false,
        cached_subagents: Vec::new(),
        cached_todos: Vec::new(),
        last_runtime_sync: Instant::now(),
        sidebar_visible: false,
        sidebar_user_dismissed: false,
        focused_task_id: None,
        interactive: false,
        editing_turn: None,
        should_exit: false,
        mouse_capture_enabled: true,
        pending_mouse_capture: None,
        terminate_signal: Arc::new(AtomicBool::new(false)),
    };

    // 1. Security/P0: switching `/model` to keyless local `model_connection` MUST clear cloud API key
    //    and update context_window/max_output_tokens/capabilities from the record!
    app.cmd_model("local_ollama:qwen2.5-7b");
    let switched = app.route_snapshot();
    assert_eq!(switched.connection_id, "local_ollama");
    assert_eq!(switched.model, "qwen2.5-7b");
    assert_eq!(switched.endpoint, "http://127.0.0.1:11434/v1");
    assert!(
        switched.api_key.is_empty(),
        "switching to keyless local endpoint MUST clear previous cloud API key!"
    );
    assert_eq!(switched.context_window, 32_768);
    assert_eq!(switched.max_output_tokens, Some(4_096));
    assert!(!switched.capabilities.image_input);
    assert!(!switched.capabilities.reasoning);

    // Unknown connection:model is rejected without mutating route or default_model
    app.cmd_model("unknown_conn:bad_model");
    assert_eq!(app.route_snapshot().model, "qwen2.5-7b");
    assert_eq!(
        app.cfg.llm.default_model.as_ref().map(|d| d.model.as_str()),
        Some("gpt-5")
    );

    // Unrecognized bare model typo does NOT overwrite saved default_model
    app.cmd_model("gpt-5-typoo");
    assert_eq!(app.route_snapshot().model, "gpt-5-typoo");
    assert_eq!(
        app.cfg.llm.default_model.as_ref().map(|d| d.model.as_str()),
        Some("gpt-5"),
        "typo model ID must not be silently saved into default_model"
    );

    // 2. P0-4: `/mouse [on|off]` toggles mouse capture dynamically & `/copy` formats OSC 52 cleanly
    app.cmd_mouse("off");
    assert!(!app.mouse_capture_enabled);
    assert_eq!(app.pending_mouse_capture, Some(false));
    app.cmd_mouse("on");
    assert!(app.mouse_capture_enabled);
    assert_eq!(app.pending_mouse_capture, Some(true));
    app.cmd_mouse("");
    assert!(!app.mouse_capture_enabled);
    assert_eq!(app.pending_mouse_capture, Some(false));

    assert_eq!(
        encode_osc52_clipboard("hello nola"),
        "\x1b]52;c;aGVsbG8gbm9sYQ==\x07"
    );
    app.transcript.push(TranscriptEntry {
        kind: TranscriptKind::Assistant,
        title: "assistant".into(),
        body: "Final verified answer".into(),
    });
    app.cmd_copy();
    assert!(
        app.transcript
            .last()
            .is_some_and(|e| e.body.contains("OSC 52") && e.body.contains("21")),
        "expected OSC 52 copy confirmation with char count"
    );

    // 3. P0-5: ScopedTerminalPanicHook runs cleanup BEFORE delegating to prior hook on panic,
    //    and restores hook cleanly on normal drop without running cleanup.
    let cleanup_count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let c1 = Arc::clone(&cleanup_count);
    {
        let _normal_guard = ScopedTerminalPanicHook::install_with_cleanup(move || {
            c1.fetch_add(1, Ordering::SeqCst);
        });
    }
    assert_eq!(cleanup_count.load(Ordering::SeqCst), 0);

    let c2 = Arc::clone(&cleanup_count);
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        let _guard = ScopedTerminalPanicHook::install_with_cleanup(move || {
            c2.fetch_add(1, Ordering::SeqCst);
        });
        panic!("simulated tui panic");
    }));
    assert_eq!(
        cleanup_count.load(Ordering::SeqCst),
        1,
        "panic hook must invoke terminal restoration cleanup on panic"
    );

    // 4. P0-9: build_subagent_tool_factory equips child subagents with built-ins + ModulesSuite + MCP tools
    //    while omitting recursive subagent spawning tools (`spawn_agent`, `delegate_expert`).
    let factory = crate::build_subagent_tool_factory(&suite, vec![Arc::new(DummyMcpTool)]);
    let child_reg = factory(dir.path());
    assert!(child_reg.get("read_file").is_some());
    assert!(
        child_reg.get("memory_search").is_some(),
        "subagent must inherit ModulesSuite tools"
    );
    assert!(
        child_reg.get("mcp__demo__ping").is_some(),
        "subagent must inherit MCP tools"
    );
    assert!(
        child_reg.get("spawn_agent").is_none(),
        "subagent must not recurse spawn_agent"
    );
    assert!(
        child_reg.get("delegate_expert").is_none(),
        "subagent must not recurse delegate_expert"
    );

    // 5. P0-2: build_line_mode_approval_callback auto-allows readonly safe commands and honors cancel
    let cancel_flag = Arc::new(AtomicBool::new(false));
    let line_cb = build_line_mode_approval_callback(
        store,
        "sess-cli".into(),
        dir.path().to_path_buf(),
        Arc::clone(&cancel_flag),
    );
    let bash_spec = nola_tools::ToolRegistry::with_builtin_tools()
        .get("bash")
        .unwrap()
        .spec();
    // Core classifies read-only commands before dispatching approval. An explicit
    // approval request still requires a user decision and must never trust argv alone.
    assert!(nola_engine::is_readonly_safe_shell_command("git status", dir.path()));
    cancel_flag.store(true, Ordering::SeqCst);
    assert!(!line_cb(
        &bash_spec,
        &json!({"command": "rm -rf tmp"}),
        "test"
    ));
}

#[test]
fn p1_1_multiline_composer_paste_shift_enter_backslash_and_layout() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open_in_memory().unwrap();
    let suite = Arc::new(ModulesSuite::new(
        store.clone(),
        dir.path().to_path_buf(),
        None,
    ));
    let route = ModelRouteConfig {
        connection_id: "primary".into(),
        endpoint: "http://127.0.0.1:8080/v1".into(),
        protocol: ModelProtocol::OpenAiChat,
        model: "gpt-5".into(),
        api_key: "test".into(),
        context_window: 128_000,
        compact_threshold_tokens: None,
        max_output_tokens: Some(4096),
        temperature: None,
        top_p: None,
        top_k: None,
        capabilities: ModelCapabilities::default(),
        reasoning_effort: None,
        prompt_cache_key: None,
    };
    let live_route = Arc::new(Mutex::new(route.clone()));
    let caller: Arc<dyn ModelCaller> = Arc::new(HttpModelCaller::new(30).unwrap());
    let subagents = Arc::new(SubagentManager::new(store.clone(), Arc::clone(&caller)));
    let registry = Arc::new(ToolRegistry::with_builtin_tools());
    let engine = Arc::new(AgentEngine::new(
        store.clone(),
        Arc::clone(&registry),
        Arc::clone(&caller),
    ));
    let (worker_tx, worker_rx) = mpsc::channel();

    let mut app = TuiApp {
        compacting: Default::default(),
        store,
        suite,
        workspace: dir.path().to_path_buf(),
        git_root: None,
        git_branch: None,
        db_path: dir.path().join("nola.db"),
        cfg: AppliedConfig::default(),
        live_route,
        last_step_usage: Arc::new(Mutex::new(None)),
        caller: caller.clone(),
        planning: Arc::new(PlanningState::default()),
        default_permission: PermissionProfile::Cautious,
        raw_caller: caller,
        llm_client: None,
        registry,
        engine,
        subagents,
        ctx: ToolContext::new(dir.path()),
        permission_profile: PermissionProfile::Cautious,
        base_policy: EffectivePolicy::default(),
        network_allowed: true,
        workspace_trusted: false,
        session_id: "sess-ml".into(),
        active_turn_session_id: Arc::new(Mutex::new("sess-ml".into())),
        first_turn: true,
        cancel: Arc::new(AtomicBool::new(false)),
        session_grants: Arc::new(Mutex::new(BTreeSet::new())),
        pending_questions: Arc::new(Mutex::new(Vec::new())),
        session_inbox: Arc::new(Mutex::new(Vec::new())),
        active_expert: None,
        pending_attachments: Vec::new(),
        session_drafts: HashMap::new(),
        verbose_tools: false,
        locale: TuiLocale::En,
        running: false,
        turn_started_at: None,
        active_tools: Vec::new(),
        spinner_idx: 0,
        transcript: Vec::new(),
        entry_render_cache: Vec::new(),
        streaming_text: String::new(),
        streaming_reasoning: String::new(),
        scroll_offset: 0,
        auto_follow: true,
        last_rendered_line_count: 0,
        composer: ComposerState::default(),
        slash_menu_selected: 0,
        slash_menu_dismissed: false,
        completion_hint: None,
        active_modal: None,
        pending_modals: VecDeque::new(),
        worker_tx,
        worker_rx,
        last_usage: None,
        last_reply_usage: None,
        session_usage: TokenUsage::default(),
        cached_plan_mode: false,
        cached_subagents: Vec::new(),
        cached_todos: Vec::new(),
        last_runtime_sync: Instant::now(),
        sidebar_visible: false,
        sidebar_user_dismissed: false,
        focused_task_id: None,
        interactive: true,
        editing_turn: None,
        should_exit: false,
        mouse_capture_enabled: true,
        pending_mouse_capture: None,
        terminate_signal: Arc::new(AtomicBool::new(false)),
    };

    // 1. Pasting multiline code into main composer preserves `\n` and expands `\t`!
    app.handle_paste("fn main() {\r\n\tprintln!(\"hi\");\n}");
    assert_eq!(app.composer.buffer, "fn main() {\n    println!(\"hi\");\n}");

    // 2. Shift+Enter and Alt+Enter insert newlines without submitting.
    app.composer.clear();
    app.composer.insert_str("line1");
    app.handle_key_event(KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT));
    app.composer.insert_str("line2");
    app.handle_key_event(KeyEvent::new(KeyCode::Enter, KeyModifiers::ALT));
    app.composer.insert_str("line3\\");
    // 3. Trailing backslash + plain Enter inserts newline instead of submitting.
    app.handle_key_event(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    app.composer.insert_str("line4");
    assert_eq!(app.composer.buffer, "line1\nline2\nline3\nline4");
    assert!(!app.running, "newline keys must not submit turn");

    app.compacting.store(true, Ordering::SeqCst);
    app.handle_key_event(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert_eq!(app.composer.buffer, "line1\nline2\nline3\nline4");
    app.compacting.store(false, Ordering::SeqCst);

    // 4. Multiline layout caps at 6 visible rows and tracks exact CJK + ASCII cursor position.
    let buf = "一二\n三四\n5\n6\n7\n8\n9";
    let layout = layout_multiline_composer(buf, buf.len(), 20, 6);
    assert_eq!(layout.total_lines, 7);
    assert_eq!(layout.lines.len(), 6);
    assert_eq!(layout.first_visible_line, 1);
    assert_eq!(layout.cursor_row, 5);
    assert_eq!(layout.cursor_col, 1);

    // Cursor after "一二" on row 0 is at display col 4 (2 CJK chars = 4 cols)
    let cjk_cursor = "一二".len();
    let layout_top = layout_multiline_composer(buf, cjk_cursor, 20, 6);
    assert_eq!(layout_top.first_visible_line, 0);
    assert_eq!(layout_top.cursor_row, 0);
    assert_eq!(layout_top.cursor_col, 4);

    // 5. Pasting into AskUser modal still flattens newlines cleanly.
    let (reply_tx, _reply_rx) = mpsc::channel();
    app.active_modal = Some(ActiveModal::AskUser {
        id: "q1".into(),
        question: "Pick".into(),
        options: vec![],
        input: ComposerState::default(),
        reply: reply_tx,
    });
    app.handle_paste("optA\noptB");
    if let Some(ActiveModal::AskUser { input, .. }) = &app.active_modal {
        assert_eq!(input.buffer, "optA optB");
    } else {
        panic!("expected AskUser modal");
    }
}

#[test]
fn p1_2_approval_and_ask_user_modals_wrap_long_fields_and_allow_transcript_scroll() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open_in_memory().unwrap();
    let suite = Arc::new(ModulesSuite::new(
        store.clone(),
        dir.path().to_path_buf(),
        None,
    ));
    let route = ModelRouteConfig {
        connection_id: "primary".into(),
        endpoint: "http://127.0.0.1:8080/v1".into(),
        protocol: ModelProtocol::OpenAiChat,
        model: "gpt-5".into(),
        api_key: "test".into(),
        context_window: 128_000,
        compact_threshold_tokens: None,
        max_output_tokens: Some(4096),
        temperature: None,
        top_p: None,
        top_k: None,
        capabilities: ModelCapabilities::default(),
        reasoning_effort: None,
        prompt_cache_key: None,
    };
    let live_route = Arc::new(Mutex::new(route));
    let caller: Arc<dyn ModelCaller> = Arc::new(HttpModelCaller::new(30).unwrap());
    let subagents = Arc::new(SubagentManager::new(store.clone(), Arc::clone(&caller)));
    let registry = Arc::new(ToolRegistry::with_builtin_tools());
    let engine = Arc::new(AgentEngine::new(
        store.clone(),
        Arc::clone(&registry),
        Arc::clone(&caller),
    ));
    let (worker_tx, worker_rx) = mpsc::channel();

    let mut app = TuiApp {
        compacting: Default::default(),
        store,
        suite,
        workspace: dir.path().to_path_buf(),
        git_root: None,
        git_branch: None,
        db_path: dir.path().join("nola.db"),
        cfg: AppliedConfig::default(),
        live_route,
        last_step_usage: Arc::new(Mutex::new(None)),
        caller: caller.clone(),
        planning: Arc::new(PlanningState::default()),
        default_permission: PermissionProfile::Cautious,
        raw_caller: caller,
        llm_client: None,
        registry,
        engine,
        subagents,
        ctx: ToolContext::new(dir.path()),
        permission_profile: PermissionProfile::Cautious,
        base_policy: EffectivePolicy::default(),
        network_allowed: true,
        workspace_trusted: false,
        session_id: "sess-modal".into(),
        active_turn_session_id: Arc::new(Mutex::new("sess-modal".into())),
        first_turn: true,
        cancel: Arc::new(AtomicBool::new(false)),
        session_grants: Arc::new(Mutex::new(BTreeSet::new())),
        pending_questions: Arc::new(Mutex::new(Vec::new())),
        session_inbox: Arc::new(Mutex::new(Vec::new())),
        active_expert: None,
        pending_attachments: Vec::new(),
        session_drafts: HashMap::new(),
        verbose_tools: false,
        locale: TuiLocale::En,
        running: true,
        turn_started_at: None,
        active_tools: Vec::new(),
        spinner_idx: 0,
        transcript: Vec::new(),
        entry_render_cache: Vec::new(),
        streaming_text: String::new(),
        streaming_reasoning: String::new(),
        scroll_offset: 0,
        auto_follow: true,
        last_rendered_line_count: 0,
        composer: ComposerState::default(),
        slash_menu_selected: 0,
        slash_menu_dismissed: false,
        completion_hint: None,
        active_modal: None,
        pending_modals: VecDeque::new(),
        worker_tx,
        worker_rx,
        last_usage: None,
        last_reply_usage: None,
        session_usage: TokenUsage::default(),
        cached_plan_mode: false,
        cached_subagents: Vec::new(),
        cached_todos: Vec::new(),
        last_runtime_sync: Instant::now(),
        sidebar_visible: false,
        sidebar_user_dismissed: false,
        focused_task_id: None,
        interactive: true,
        editing_turn: None,
        should_exit: false,
        mouse_capture_enabled: true,
        pending_mouse_capture: None,
        terminate_signal: Arc::new(AtomicBool::new(false)),
    };

    // 1. Approval modal wraps long command/reason instead of truncating to 1 line
    let (rep_tx, _rep_rx) = mpsc::channel();
    let long_cmd = "cargo test --locked --workspace --lib -- --nocapture && git status --short && echo tail_marker_visible";
    let long_reason = "Writing files and executing shell verification commands outside readonly allowlist requires user consent";
    app.active_modal = Some(ActiveModal::Approval {
        tool_name: "bash".into(),
        target_key: "/very/long/path/inside/workspace/crates/nola-app/src/tui.rs".into(),
        summary: long_cmd.into(),
        reason: long_reason.into(),
        selected: 0,
        reply: rep_tx,
    });
    let lines = app.build_modal_lines(60, 24);
    let joined = lines.join("\n");
    assert!(
        joined.contains("tail_marker_visible"),
        "long command detail must wrap across lines so tail is visible:\n{joined}"
    );
    assert!(
        joined.contains("user consent"),
        "long reason must wrap across lines:\n{joined}"
    );

    // PageUp / PageDown must scroll transcript while Approval modal stays open!
    app.handle_key_event(KeyEvent::new(KeyCode::PageUp, KeyModifiers::NONE));
    assert!(!app.auto_follow);
    assert_eq!(app.scroll_offset, 12);
    assert!(matches!(
        app.active_modal,
        Some(ActiveModal::Approval { .. })
    ));
    app.handle_key_event(KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE));
    assert_eq!(app.scroll_offset, 0);
    assert!(app.auto_follow);

    // 2. AskUser modal wraps long question AND permits PageUp/PageDown scrolling!
    let (q_tx, _q_rx) = mpsc::channel();
    app.active_modal = Some(ActiveModal::AskUser {
        id: "q-wrap".into(),
        question: "Which deployment strategy should we use for the canary rollout across US and EU regions ending with question_tail_visible?".into(),
        options: vec!["Rolling".into(), "Blue-Green".into()],
        input: ComposerState::default(),
        reply: q_tx,
    });
    let q_lines = app.build_modal_lines(54, 24);
    let q_joined = q_lines.join("\n");
    assert!(
        q_joined.contains("question_tail_visible?"),
        "long AskUser question must wrap across lines:\n{q_joined}"
    );
    app.handle_key_event(KeyEvent::new(KeyCode::PageUp, KeyModifiers::NONE));
    assert!(!app.auto_follow);
    assert_eq!(app.scroll_offset, 12);
    assert!(matches!(
        app.active_modal,
        Some(ActiveModal::AskUser { .. })
    ));
}

#[test]
fn p1_3_scroll_anchor_holds_viewport_steady_during_streaming() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open_in_memory().unwrap();
    let suite = Arc::new(ModulesSuite::new(
        store.clone(),
        dir.path().to_path_buf(),
        None,
    ));
    let route = ModelRouteConfig {
        connection_id: "primary".into(),
        endpoint: "http://127.0.0.1:8080/v1".into(),
        protocol: ModelProtocol::OpenAiChat,
        model: "gpt-5".into(),
        api_key: "test".into(),
        context_window: 128_000,
        compact_threshold_tokens: None,
        max_output_tokens: Some(4096),
        temperature: None,
        top_p: None,
        top_k: None,
        capabilities: ModelCapabilities::default(),
        reasoning_effort: None,
        prompt_cache_key: None,
    };
    let live_route = Arc::new(Mutex::new(route));
    let caller: Arc<dyn ModelCaller> = Arc::new(HttpModelCaller::new(30).unwrap());
    let subagents = Arc::new(SubagentManager::new(store.clone(), Arc::clone(&caller)));
    let registry = Arc::new(ToolRegistry::with_builtin_tools());
    let engine = Arc::new(AgentEngine::new(
        store.clone(),
        Arc::clone(&registry),
        Arc::clone(&caller),
    ));
    let (worker_tx, worker_rx) = mpsc::channel();

    let mut app = TuiApp {
        compacting: Default::default(),
        store,
        suite,
        workspace: dir.path().to_path_buf(),
        git_root: None,
        git_branch: None,
        db_path: dir.path().join("nola.db"),
        cfg: AppliedConfig::default(),
        live_route,
        last_step_usage: Arc::new(Mutex::new(None)),
        caller: caller.clone(),
        planning: Arc::new(PlanningState::default()),
        default_permission: PermissionProfile::Cautious,
        raw_caller: caller,
        llm_client: None,
        registry,
        engine,
        subagents,
        ctx: ToolContext::new(dir.path()),
        permission_profile: PermissionProfile::Cautious,
        base_policy: EffectivePolicy::default(),
        network_allowed: true,
        workspace_trusted: false,
        session_id: "sess-scroll".into(),
        active_turn_session_id: Arc::new(Mutex::new("sess-scroll".into())),
        first_turn: true,
        cancel: Arc::new(AtomicBool::new(false)),
        session_grants: Arc::new(Mutex::new(BTreeSet::new())),
        pending_questions: Arc::new(Mutex::new(Vec::new())),
        session_inbox: Arc::new(Mutex::new(Vec::new())),
        active_expert: None,
        pending_attachments: Vec::new(),
        session_drafts: HashMap::new(),
        verbose_tools: false,
        locale: TuiLocale::En,
        running: true,
        turn_started_at: None,
        active_tools: Vec::new(),
        spinner_idx: 0,
        transcript: Vec::new(),
        entry_render_cache: Vec::new(),
        streaming_text: String::new(),
        streaming_reasoning: String::new(),
        scroll_offset: 0,
        auto_follow: true,
        last_rendered_line_count: 0,
        composer: ComposerState::default(),
        slash_menu_selected: 0,
        slash_menu_dismissed: false,
        completion_hint: None,
        active_modal: None,
        pending_modals: VecDeque::new(),
        worker_tx,
        worker_rx,
        last_usage: None,
        last_reply_usage: None,
        session_usage: TokenUsage::default(),
        cached_plan_mode: false,
        cached_subagents: Vec::new(),
        cached_todos: Vec::new(),
        last_runtime_sync: Instant::now(),
        sidebar_visible: false,
        sidebar_user_dismissed: false,
        focused_task_id: None,
        interactive: true,
        editing_turn: None,
        should_exit: false,
        mouse_capture_enabled: true,
        pending_mouse_capture: None,
        terminate_signal: Arc::new(AtomicBool::new(false)),
    };

    // Initial frame: 100 lines, viewport 20, following bottom.
    app.reconcile_scroll_anchor(100, 20);
    assert_eq!(app.scroll_offset, 0);
    assert_eq!(app.last_rendered_line_count, 100);

    // User scrolls up 15 lines -> reading lines 65..85.
    app.auto_follow = false;
    app.scroll_offset = 15;
    app.reconcile_scroll_anchor(100, 20);
    let end1 = 100 - app.scroll_offset;
    let start1 = end1 - 20;
    assert_eq!((start1, end1), (65, 85));

    // Streaming appends 7 new lines (total = 107) -> viewport must stay pinned on 65..85!
    app.reconcile_scroll_anchor(107, 20);
    assert_eq!(app.scroll_offset, 22);
    let end2 = 107 - app.scroll_offset;
    let start2 = end2 - 20;
    assert_eq!((start2, end2), (65, 85));

    // Streaming appends 10 more lines (total = 117) -> still pinned on 65..85!
    app.reconcile_scroll_anchor(117, 20);
    assert_eq!(app.scroll_offset, 32);
    assert_eq!(117 - app.scroll_offset, 85);
}

#[test]
fn p1_4_char_display_width_and_sanitization_handle_tabs_cr_symbols_cjk_emoji() {
    assert_eq!(char_display_width('\t'), 4);
    assert_eq!(char_display_width('\r'), 0);

    // Width-1 symbols commonly used in TUI chrome & status markers
    for ch in ['✓', '✗', '✦', '●', '○', '◆', '▸', '▾', '─', '│', '╭', '╯'] {
        assert_eq!(
            char_display_width(ch),
            1,
            "symbol '{ch}' (U+{:04X}) must measure as 1 display column",
            ch as u32
        );
    }

    // Wide CJK, fullwidth, and emoji_presentation symbols
    for ch in ['中', '文', '한', 'Ａ', '✅', '❌', '⚡', '🚀'] {
        assert_eq!(
            char_display_width(ch),
            2,
            "wide char '{ch}' (U+{:04X}) must measure as 2 display columns",
            ch as u32
        );
    }

    // Box rendering with tabs, CR, and status glyphs aligns every row to exact box width!
    let box_lines = render_rounded_box(
        "\x1b[36m",
        "Status ✓",
        &[
            "✓\tpassed\r".to_string(),
            "✗ 失败\tcheck".to_string(),
            "✦ ready".to_string(),
        ],
        Some("hint"),
        36,
    );
    for line in &box_lines {
        assert!(
            !line.contains('\t'),
            "rendered box must expand tabs: {line:?}"
        );
        assert!(!line.contains('\r'), "rendered box must strip CR: {line:?}");
        assert_eq!(
            str_display_width(line),
            36,
            "every rounded box row must have exact column width 36: {line:?}"
        );
    }
}

#[test]
fn p1_5_strict_workspace_resume_rejects_home_ancestor_and_other_projects() {
    let fake_home = tempfile::tempdir().unwrap();
    let repo_root = fake_home.path().join("repo-alpha");
    let repo_sub = repo_root.join("crates/app");
    let other_proj = fake_home.path().join("repo-beta");
    fs::create_dir_all(&repo_sub).unwrap();
    fs::create_dir_all(&other_proj).unwrap();

    let store = Store::open_in_memory().unwrap();
    // Session in `$HOME` (ancestor of repo_root!) — most recent timestamp!
    store
        .upsert_session(&Session {
            id: "sess-home".into(),
            title: "Home chat".into(),
            workspace_root: fake_home.path().display().to_string(),
            model_connection: None,
            model_id: None,
            created_at_ms: 5000,
            updated_at_ms: 5000,
        })
        .unwrap();
    // Session in unrelated project `repo-beta`
    store
        .upsert_session(&Session {
            id: "sess-beta".into(),
            title: "Beta chat".into(),
            workspace_root: other_proj.display().to_string(),
            model_connection: None,
            model_id: None,
            created_at_ms: 4000,
            updated_at_ms: 4000,
        })
        .unwrap();

    // Neither `$HOME` ancestor nor `repo-beta` may match `repo-alpha`!
    assert!(
        pick_best_resume_session(&store, &repo_sub, Some(&repo_root)).is_none(),
        "must not match ancestor $HOME or unrelated project"
    );

    // Adding a session inside `repo-alpha` root DOES match `repo-alpha/crates/app` via git_root!
    store
        .upsert_session(&Session {
            id: "sess-alpha-root".into(),
            title: "Alpha root".into(),
            workspace_root: repo_root.display().to_string(),
            model_connection: None,
            model_id: None,
            created_at_ms: 1000,
            updated_at_ms: 1000,
        })
        .unwrap();
    let picked = pick_best_resume_session(&store, &repo_sub, Some(&repo_root)).unwrap();
    assert_eq!(picked.id, "sess-alpha-root");

    // Exact workspace match wins over repo root match even if older or sibling.
    store
        .upsert_session(&Session {
            id: "sess-alpha-sub".into(),
            title: "Alpha sub".into(),
            workspace_root: repo_sub.display().to_string(),
            model_connection: None,
            model_id: None,
            created_at_ms: 900,
            updated_at_ms: 900,
        })
        .unwrap();
    let exact = pick_best_resume_session(&store, &repo_sub, Some(&repo_root)).unwrap();
    assert_eq!(exact.id, "sess-alpha-sub");
}

#[test]
fn p1_6_reconstruct_session_transcript_reads_session_state_and_falls_back_to_events() {
    let store = Store::open_in_memory().unwrap();

    // 1. Primary path: rich agentic history in `session_state:{sid}` + trailing `turn_failed`
    let sid_state = "sess-rich-state";
    let history = vec![
        HistoryMessage::User {
            content: "Fix the build".into(),
            media: Vec::new(),
        },
        HistoryMessage::Assistant {
            content: "Checking Cargo.toml".into(),
            reasoning: Some("Need to inspect workspace config first".into()),
            tool_calls: vec![nola_types::ModelToolCall {
                call_id: "c1".into(),
                name: "read_file".into(),
                arguments: json!({"path": "Cargo.toml"}),
            }],
            continuation: None,
        },
        HistoryMessage::Tool {
            call_id: "c1".into(),
            tool_name: "read_file".into(),
            payload: ToolModelPayload::text("[workspace]\nmembers = []"),
            is_error: false,
            media: Vec::new(),
        },
        HistoryMessage::Assistant {
            content: "All fixed!".into(),
            reasoning: None,
            tool_calls: Vec::new(),
            continuation: None,
        },
    ];
    store
        .set_kv(
            &format!("session_state:{sid_state}"),
            &json!({
                "history": history,
                "policy": EffectivePolicy::default(),
                "activated_tools": [],
                "usage": TokenUsage::default(),
                "revision": 1
            }),
        )
        .unwrap();
    store
        .append_event(
            sid_state,
            "turn_failed",
            json!({"type": "turn_failed", "error": "Rate limit (HTTP 429)"}),
            1000,
        )
        .unwrap();
    let tail = store.read_event_range(sid_state, 0, 50).unwrap();
    let restored = reconstruct_session_transcript(&store, sid_state, "gpt-5", &tail);
    assert!(restored
        .iter()
        .any(|e| matches!(e.kind, TranscriptKind::User) && e.body == "Fix the build"));
    assert!(restored.iter().any(
        |e| matches!(e.kind, TranscriptKind::Reasoning) && e.body.contains("inspect workspace")
    ));
    assert!(restored.iter().any(
        |e| matches!(e.kind, TranscriptKind::Tool { is_error: false, .. })
            && e.title == "read_file"
            && e.body.contains("Cargo.toml")
    ));
    assert!(restored
        .iter()
        .any(|e| matches!(e.kind, TranscriptKind::Assistant) && e.body == "All fixed!"));
    assert!(restored
        .iter()
        .any(|e| matches!(e.kind, TranscriptKind::Error) && e.body.contains("HTTP 429")));

    // 2. Fallback path: when `session_state` is absent, reconstruct from events including `tool_finished` & `turn_failed`
    let sid_events = "sess-events-only";
    store
        .append_event(
            sid_events,
            "chat_user",
            json!({"content": "Run tests"}),
            1000,
        )
        .unwrap();
    store
        .append_event(
            sid_events,
            "tool_finished",
            json!({"name": "bash", "is_error": true, "summary": "exit code 101"}),
            1000,
        )
        .unwrap();
    store
        .append_event(
            sid_events,
            "turn_failed",
            json!({"error": "upstream timeout"}),
            1000,
        )
        .unwrap();
    let fallback_tail = store.read_event_range(sid_events, 0, 50).unwrap();
    let restored_fb = reconstruct_session_transcript(&store, sid_events, "gpt-5", &fallback_tail);
    assert_eq!(restored_fb.len(), 3);
    assert!(matches!(restored_fb[0].kind, TranscriptKind::User));
    assert!(matches!(
        restored_fb[1].kind,
        TranscriptKind::Tool { is_error: true, .. }
    ));
    assert!(matches!(restored_fb[2].kind, TranscriptKind::Error));
}

#[test]
fn p1_8_and_p1_9_tui_preserves_streamed_text_on_error_and_clears_on_stream_reset() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open_in_memory().unwrap();
    let suite = Arc::new(ModulesSuite::new(
        store.clone(),
        dir.path().to_path_buf(),
        None,
    ));
    let route = ModelRouteConfig {
        connection_id: "primary".into(),
        endpoint: "http://127.0.0.1:8080/v1".into(),
        protocol: ModelProtocol::OpenAiChat,
        model: "gpt-5".into(),
        api_key: "test".into(),
        context_window: 128_000,
        compact_threshold_tokens: None,
        max_output_tokens: Some(4096),
        temperature: None,
        top_p: None,
        top_k: None,
        capabilities: ModelCapabilities::default(),
        reasoning_effort: None,
        prompt_cache_key: None,
    };
    let live_route = Arc::new(Mutex::new(route));
    let caller: Arc<dyn ModelCaller> = Arc::new(HttpModelCaller::new(30).unwrap());
    let subagents = Arc::new(SubagentManager::new(store.clone(), Arc::clone(&caller)));
    let registry = Arc::new(ToolRegistry::with_builtin_tools());
    let engine = Arc::new(AgentEngine::new(
        store.clone(),
        Arc::clone(&registry),
        Arc::clone(&caller),
    ));
    let (worker_tx, worker_rx) = mpsc::channel();

    let mut app = TuiApp {
        compacting: Default::default(),
        store,
        suite,
        workspace: dir.path().to_path_buf(),
        git_root: None,
        git_branch: None,
        db_path: dir.path().join("nola.db"),
        cfg: AppliedConfig::default(),
        live_route,
        last_step_usage: Arc::new(Mutex::new(None)),
        caller: caller.clone(),
        planning: Arc::new(PlanningState::default()),
        default_permission: PermissionProfile::Cautious,
        raw_caller: caller,
        llm_client: None,
        registry,
        engine,
        subagents,
        ctx: ToolContext::new(dir.path()),
        permission_profile: PermissionProfile::Cautious,
        base_policy: EffectivePolicy::default(),
        network_allowed: true,
        workspace_trusted: false,
        session_id: "sess-err-preserve".into(),
        active_turn_session_id: Arc::new(Mutex::new("sess-err-preserve".into())),
        first_turn: true,
        cancel: Arc::new(AtomicBool::new(false)),
        session_grants: Arc::new(Mutex::new(BTreeSet::new())),
        pending_questions: Arc::new(Mutex::new(Vec::new())),
        session_inbox: Arc::new(Mutex::new(Vec::new())),
        active_expert: None,
        pending_attachments: Vec::new(),
        session_drafts: HashMap::new(),
        verbose_tools: false,
        locale: TuiLocale::En,
        running: true,
        turn_started_at: None,
        active_tools: Vec::new(),
        spinner_idx: 0,
        transcript: Vec::new(),
        entry_render_cache: Vec::new(),
        streaming_text: String::new(),
        streaming_reasoning: String::new(),
        scroll_offset: 0,
        auto_follow: true,
        last_rendered_line_count: 0,
        composer: ComposerState::default(),
        slash_menu_selected: 0,
        slash_menu_dismissed: false,
        completion_hint: None,
        active_modal: None,
        pending_modals: VecDeque::new(),
        worker_tx: worker_tx.clone(),
        worker_rx,
        last_usage: None,
        last_reply_usage: None,
        session_usage: TokenUsage::default(),
        cached_plan_mode: false,
        cached_subagents: Vec::new(),
        cached_todos: Vec::new(),
        last_runtime_sync: Instant::now(),
        sidebar_visible: false,
        sidebar_user_dismissed: false,
        focused_task_id: None,
        interactive: true,
        editing_turn: None,
        should_exit: false,
        mouse_capture_enabled: true,
        pending_mouse_capture: None,
        terminate_signal: Arc::new(AtomicBool::new(false)),
    };

    // 1. StreamReset clears stale streaming_text and streaming_reasoning!
    worker_tx
        .send(WorkerMsg::AgentEvent(AgentEvent::ReasoningDelta {
            delta: "stale thought".into(),
        }))
        .unwrap();
    worker_tx
        .send(WorkerMsg::AgentEvent(AgentEvent::TextDelta {
            delta: "stale partial".into(),
        }))
        .unwrap();
    worker_tx
        .send(WorkerMsg::AgentEvent(AgentEvent::StreamReset))
        .unwrap();
    worker_tx
        .send(WorkerMsg::AgentEvent(AgentEvent::TextDelta {
            delta: "fresh partial before drop".into(),
        }))
        .unwrap();
    app.drain_worker_messages();
    assert!(app.streaming_reasoning.is_empty());
    assert_eq!(app.streaming_text, "fresh partial before drop");

    // 2. Mid-stream error flushes non-empty streaming_text into transcript BEFORE pushing Error!
    app.finish_turn(
        "explain".into(),
        Err("Provider service temporarily unavailable (HTTP 503)".into()),
    );
    assert_eq!(app.transcript.len(), 2);
    assert!(matches!(app.transcript[0].kind, TranscriptKind::Assistant));
    assert_eq!(app.transcript[0].body, "fresh partial before drop");
    assert!(matches!(app.transcript[1].kind, TranscriptKind::Error));
    assert!(app.transcript[1].body.contains("HTTP 503"));

    app.clear_transcript();
    app.verbose_tools = true;
    for (id, name) in [("first", "read_file"), ("second", "grep")] {
        worker_tx.send(WorkerMsg::AgentEvent(AgentEvent::ToolStarted {
            call_id: id.into(), name: name.into(), arguments: json!({"path":"src"}),
        })).unwrap();
    }
    app.drain_worker_messages();
    let started = app.active_tools[0].started;
    let pending = app.render_transcript_lines(100).join("\n");
    assert!(pending.contains("Read file") && pending.contains(TuiLocale::En.tool_label("grep")));
    assert!(!pending.contains('✓'));
    worker_tx.send(WorkerMsg::AgentEvent(AgentEvent::ToolFinished {
        call_id: "second".into(), name: "grep".into(), is_error: true,
        summary: "missing file".into(), effects: vec![], full_output_ref: None,
    })).unwrap();
    app.drain_worker_messages();
    assert_eq!(app.active_tools.len(), 1);
    assert_eq!(app.active_tools[0].started, started);
    let partial = app.render_transcript_lines(100).join("\n");
    assert!(partial.contains(&format!("✗ {}", TuiLocale::En.tool_label("grep"))) && partial.contains("Read file"));
    app.finish_turn("read files".into(), Err("interrupted".into()));
    assert!(app.active_tools.is_empty());
    for name in ["glob", "read_file", "grep"] {
        app.push_entry(TranscriptKind::Tool { is_error: false, arguments: None }, name, "ok");
    }
    app.verbose_tools = false;
    let compact = app.render_transcript_lines(100).join("\n");
    assert!(compact.contains("3 tool calls completed") && compact.contains("missing file"));
    app.verbose_tools = true;
    let expanded = app.render_transcript_lines(100).join("\n");
    assert!(expanded.contains(TuiLocale::En.tool_label("glob")) && !expanded.contains("3 tool calls completed"));
    assert_eq!(TuiLocale::ZhHans.tool_label("device.files.read"), "读取文件");
}

#[test]
fn readonly_safe_shell_command_rejects_write_and_exec_bypasses() {
    // Dangerous commands must NOT be auto-approved
    assert!(!is_readonly_safe_shell_command("sort -o /tmp/out file.txt"));
    assert!(!is_readonly_safe_shell_command("sort --output=/tmp/out file.txt"));
    assert!(!is_readonly_safe_shell_command("sort -uo /tmp/out file.txt"));
    assert!(!is_readonly_safe_shell_command("git remote add origin https://example.com"));
    assert!(!is_readonly_safe_shell_command("git branch new-branch"));
    assert!(!is_readonly_safe_shell_command("git tag v1.0.0"));
    assert!(!is_readonly_safe_shell_command("find . -fprint0 /tmp/out"));
    assert!(!is_readonly_safe_shell_command("awk 'BEGIN{print \"x\" > \"/tmp/out\"}'"));
    assert!(!is_readonly_safe_shell_command("awk -f /tmp/evil.awk file.txt"));
    assert!(!is_readonly_safe_shell_command("awk 'BEGIN{system (\"id\")}'"));
    assert!(!is_readonly_safe_shell_command("rg --pre=sh pattern ."));
    assert!(!is_readonly_safe_shell_command("git diff --ext-diff"));
    assert!(!is_readonly_safe_shell_command("git log --output=/tmp/out"));
    assert!(!is_readonly_safe_shell_command("sort --compress-program=sh file.txt"));
    assert!(!is_readonly_safe_shell_command("date -s '2026-01-01'"));
    assert!(!is_readonly_safe_shell_command("sed '1w /tmp/out' file.txt"));
    assert!(!is_readonly_safe_shell_command("sed 's/.*/id/e' file.txt"));

    // Strictly read-only commands remain auto-approved
    assert!(is_readonly_safe_shell_command("sort -u file.txt"));
    assert!(is_readonly_safe_shell_command("git remote -v"));
    assert!(is_readonly_safe_shell_command("git branch --show-current"));
    assert!(is_readonly_safe_shell_command("git tag -l"));
    assert!(is_readonly_safe_shell_command("find . -maxdepth 2 -name '*.rs'"));
}

#[test]
fn composer_kill_to_end_respects_multiline_boundaries() {
    let mut c = ComposerState::default();
    c.buffer = "first line\nsecond line\nthird".into();
    c.cursor = 5;
    c.kill_to_end();
    assert_eq!(c.buffer, "first\nsecond line\nthird");
    // At newline, kill_to_end joins with next line
    c.kill_to_end();
    assert_eq!(c.buffer, "firstsecond line\nthird");
}
