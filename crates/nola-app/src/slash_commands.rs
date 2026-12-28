// SPDX-License-Identifier: AGPL-3.0-only
//! Authoritative Core slash-command catalog and executor shared across Web/Windows,
//! macOS, iOS, Android, and Daemon/FFI transports.
//!
//! Client menus are generated from this table and the localized descriptions.

mod copy;

use crate::json_args::JsonValueExt;
use crate::runtime_state::{normalize_reasoning_effort, patch_control_ack, read_control};
use crate::tui::i18n::{slash_command_description, TuiLocale};
use nola_engine::{compact_session_now, load_session_plan};
use nola_modules::ModulesSuite;
use nola_store::Store;
use nola_types::PermissionProfile;
use serde::Serialize;
use serde_json::{json, Value};

#[derive(Debug, Clone, Serialize)]
pub struct SlashCommandSpec {
    pub name: &'static str,
    pub usage: &'static str,
    pub description: String,
    pub accepts_argument: bool,
    pub allow_mid_run: bool,
    pub category: &'static str,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub arguments: Vec<&'static str>,
}

struct CommandDef {
    name: &'static str,
    usage: &'static str,
    accepts_argument: bool,
    allow_mid_run: bool,
    category: &'static str,
    arguments: &'static [&'static str],
}

const REQUIRES_CONVERSATION: &[&str] = &["/compact", "/thinking", "/allow", "/btw", "/history", "/checkpoints", "/tasks", "/jobs"];

const COMPOSER_COMMANDS: &[CommandDef] = &[
    CommandDef { name: "/help", usage: "/help", accepts_argument: false, allow_mid_run: true, category: "session", arguments: &[] },
    CommandDef { name: "/status", usage: "/status", accepts_argument: false, allow_mid_run: true, category: "session", arguments: &[] },
    CommandDef { name: "/new", usage: "/new", accepts_argument: false, allow_mid_run: false, category: "session", arguments: &[] },
    CommandDef { name: "/clear", usage: "/clear", accepts_argument: false, allow_mid_run: false, category: "session", arguments: &[] },
    CommandDef { name: "/compact", usage: "/compact", accepts_argument: false, allow_mid_run: false, category: "session", arguments: &[] },
    CommandDef { name: "/continue", usage: "/continue [note]", accepts_argument: true, allow_mid_run: false, category: "session", arguments: &[] },
    CommandDef { name: "/btw", usage: "/btw <question>", accepts_argument: true, allow_mid_run: true, category: "session", arguments: &[] },
    CommandDef { name: "/history", usage: "/history [1–50]", accepts_argument: true, allow_mid_run: true, category: "session", arguments: &[] },
    CommandDef { name: "/config", usage: "/config", accepts_argument: false, allow_mid_run: true, category: "session", arguments: &[] },
    CommandDef { name: "/search", usage: "/search [query]", accepts_argument: true, allow_mid_run: true, category: "session", arguments: &[] },
    CommandDef { name: "/model", usage: "/model [id] [effort]", accepts_argument: true, allow_mid_run: true, category: "control", arguments: &[] },
    CommandDef { name: "/thinking", usage: "/thinking [auto|none|minimal|low|medium|high|xhigh|max|ultra]", accepts_argument: true, allow_mid_run: true, category: "control", arguments: &["auto", "none", "minimal", "low", "medium", "high", "xhigh", "max", "ultra"] },
    CommandDef { name: "/allow", usage: "/allow [workspace_auto|cautious|allow_all]", accepts_argument: true, allow_mid_run: false, category: "control", arguments: &["workspace_auto", "cautious", "allow_all"] },
    CommandDef { name: "/permissions", usage: "/permissions", accepts_argument: false, allow_mid_run: true, category: "control", arguments: &[] },
    CommandDef { name: "/plan", usage: "/plan [on|off|show|approve]", accepts_argument: true, allow_mid_run: true, category: "control", arguments: &["on", "off", "show", "approve"] },
    CommandDef { name: "/stop", usage: "/stop", accepts_argument: false, allow_mid_run: true, category: "runtime", arguments: &[] },
    CommandDef { name: "/now", usage: "/now [message]", accepts_argument: true, allow_mid_run: true, category: "runtime", arguments: &[] },
    CommandDef { name: "/guide", usage: "/guide <instruction>", accepts_argument: true, allow_mid_run: true, category: "runtime", arguments: &[] },
    CommandDef { name: "/tasks", usage: "/tasks", accepts_argument: false, allow_mid_run: true, category: "runtime", arguments: &[] },
    CommandDef { name: "/jobs", usage: "/jobs", accepts_argument: false, allow_mid_run: true, category: "runtime", arguments: &[] },
    CommandDef { name: "/experts", usage: "/experts", accepts_argument: false, allow_mid_run: true, category: "agents", arguments: &[] },
    CommandDef { name: "/agent", usage: "/agent [name|clear]", accepts_argument: true, allow_mid_run: false, category: "agents", arguments: &["clear"] },
    CommandDef { name: "/rooms", usage: "/rooms", accepts_argument: false, allow_mid_run: true, category: "agents", arguments: &[] },
    CommandDef { name: "/goal", usage: "/goal [objective]", accepts_argument: true, allow_mid_run: true, category: "modules", arguments: &[] },
    CommandDef { name: "/goals", usage: "/goals", accepts_argument: false, allow_mid_run: true, category: "modules", arguments: &[] },
    CommandDef { name: "/resources", usage: "/resources", accepts_argument: false, allow_mid_run: true, category: "modules", arguments: &[] },
    CommandDef { name: "/sources", usage: "/sources", accepts_argument: false, allow_mid_run: true, category: "modules", arguments: &[] },
    CommandDef { name: "/mcp", usage: "/mcp", accepts_argument: false, allow_mid_run: true, category: "modules", arguments: &[] },
    CommandDef { name: "/memory", usage: "/memory [query]", accepts_argument: true, allow_mid_run: true, category: "modules", arguments: &[] },
    CommandDef { name: "/skills", usage: "/skills", accepts_argument: false, allow_mid_run: true, category: "modules", arguments: &[] },
    CommandDef { name: "/tools", usage: "/tools [query]", accepts_argument: true, allow_mid_run: true, category: "modules", arguments: &[] },
    CommandDef { name: "/diff", usage: "/diff [--staged]", accepts_argument: true, allow_mid_run: true, category: "workspace", arguments: &["--staged"] },
    CommandDef { name: "/checkpoints", usage: "/checkpoints", accepts_argument: false, allow_mid_run: true, category: "workspace", arguments: &[] },
];

// Commands shared with the TUI sometimes perform different actions in a
// graphical composer. /command itself opens the local command palette.
const COMPOSER_DESCRIPTIONS: &[(&str, [&str; 9])] = &[
    ("/status", copy::DESC_STATUS),
    ("/clear", copy::DESC_CLEAR),
    ("/config", copy::DESC_CONFIG),
    ("/thinking", copy::DESC_THINKING),
    ("/stop", copy::DESC_STOP),
    ("/guide", copy::DESC_GUIDE),
    ("/tasks", copy::DESC_TASKS),
    ("/sources", copy::DESC_SOURCES),
    ("/mcp", copy::DESC_MCP),
    ("/memory", copy::DESC_MEMORY),
    ("/command", copy::DESC_COMMAND),
    ("/jobs", copy::DESC_TASKS),
];

const COMPOSER_USAGES: &[(&str, [&str; 9])] = &[
    ("/btw", copy::USAGE_BTW),
    ("/continue", copy::USAGE_CONTINUE),
    ("/search", copy::USAGE_SEARCH),
    ("/memory", copy::USAGE_MEMORY),
    ("/tools", copy::USAGE_TOOLS),
    ("/model", copy::USAGE_MODEL),
    ("/thinking", copy::USAGE_THINKING),
    ("/allow", copy::USAGE_ALLOW),
    ("/now", copy::USAGE_NOW),
    ("/guide", copy::USAGE_GUIDE),
    ("/goal", copy::USAGE_GOAL),
    ("/agent", copy::USAGE_AGENT),
];

fn composer_usage(def: &CommandDef, loc: TuiLocale) -> &'static str {
    COMPOSER_USAGES.iter().find(|row| row.0 == def.name)
        .map(|row| loc.pick(row.1)).unwrap_or(def.usage)
}

fn composer_description(name: &str, loc: TuiLocale) -> &'static str {
    COMPOSER_DESCRIPTIONS.iter().find(|row| row.0 == name)
        .map(|row| loc.pick(row.1))
        .unwrap_or_else(|| slash_command_description(name, loc))
}

fn resolve_locale(locale: Option<&str>) -> TuiLocale {
    match locale.map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => TuiLocale::from_lang_str(raw),
        None => TuiLocale::detect(),
    }
}

pub fn list_slash_commands(locale: Option<&str>, running: bool) -> Value {
    let loc = resolve_locale(locale);
    let commands: Vec<SlashCommandSpec> = COMPOSER_COMMANDS
        .iter()
        .filter(|def| !running || def.allow_mid_run)
        .map(|def| SlashCommandSpec {
            name: def.name,
            usage: composer_usage(def, loc),
            description: composer_description(def.name, loc).to_string(),
            accepts_argument: def.accepts_argument,
            allow_mid_run: def.allow_mid_run,
            category: def.category,
            arguments: def.arguments.to_vec(),
        })
        .collect();
    json!({
        "ok": true,
        "commands": commands,
    })
}

fn ok_message(cmd: &str, title: impl Into<String>, output: impl Into<String>, state_changed: bool) -> Value {
    json!({
        "ok": true,
        "command": cmd,
        "kind": "message",
        "title": title.into(),
        "output": output.into(),
        "state_changed": state_changed,
    })
}

fn ok_action(
    cmd: &str,
    action: &str,
    argument: Option<&str>,
    prompt: Option<&str>,
    output: Option<String>,
    state_changed: bool,
) -> Value {
    json!({
        "ok": true,
        "command": cmd,
        "kind": "action",
        "action": action,
        "argument": argument.unwrap_or(""),
        "prompt": prompt.unwrap_or(""),
        "output": output.unwrap_or_default(),
        "state_changed": state_changed,
    })
}

fn ok_prompt(cmd: &str, prompt: impl Into<String>, state_changed: bool) -> Value {
    json!({
        "ok": true,
        "command": cmd,
        "kind": "prompt",
        "prompt": prompt.into(),
        "state_changed": state_changed,
    })
}

fn err_result(cmd: &str, message: impl Into<String>) -> Value {
    json!({
        "ok": false,
        "command": cmd,
        "kind": "error",
        "output": message.into(),
        "state_changed": false,
    })
}

pub(crate) fn is_side_question(args: &Value) -> bool {
    args.str_non_empty(&["input", "command", "text"])
        .and_then(parse_slash_input).is_some_and(|(cmd, _)| cmd == "/btw")
}

fn parse_slash_input(input: &str) -> Option<(String, String)> {
    let trimmed = input.trim();
    if !trimmed.starts_with('/') || trimmed.starts_with("//") {
        return None;
    }
    let mut parts = trimmed.splitn(2, char::is_whitespace);
    let raw_cmd = parts.next()?.trim().to_ascii_lowercase();
    if raw_cmd.len() <= 1 {
        return None;
    }
    let arg = parts.next().map(str::trim).unwrap_or("").to_string();
    Some((raw_cmd, arg))
}

const MAX_RECEIPT_BYTES: usize = 16 * 1024;

fn single_line(value: &str, limit: usize) -> String {
    let mut chars = value.trim().chars();
    let mut out = String::new();
    for c in chars.by_ref().take(limit) {
        out.push(if c.is_control() { ' ' } else { c });
    }
    if chars.next().is_some() { out.push('…'); }
    out
}

fn display_list(
    loc: TuiLocale, rows: impl IntoIterator<Item = String>, count: usize, empty: &str,
) -> String {
    let mut output = String::new();
    for (index, row) in rows.into_iter().enumerate() {
        if index >= count || output.len() + row.len() + 4 > MAX_RECEIPT_BYTES {
            output.push('\n');
            output.push_str(loc.pick(copy::TRUNCATED));
            break;
        }
        if index != 0 { output.push('\n'); }
        output.push_str(&row);
    }
    if output.is_empty() { empty.to_owned() } else { output }
}

fn status_label(loc: TuiLocale, value: &str) -> &str {
    use nola_engine::TaskStatus;
    match value {
        "completed" | "succeeded" | "done" | "sealed" => loc.task_status_label(&TaskStatus::Completed),
        "running" | "active" => loc.task_status_label(&TaskStatus::Running),
        "stopped" | "canceled" | "cancelled" => loc.task_status_label(&TaskStatus::Stopped),
        "interrupted" => loc.task_status_label(&TaskStatus::Interrupted),
        "failed" => loc.pick(copy::FAILED),
        "cancelling" => loc.pick(copy::CANCELLING),
        "queued" | "pending" => loc.pick(copy::PENDING),
        "needs_user" | "waiting" | "waiting_interaction" => loc.pick(copy::WAITING),
        "paused" => loc.pick(copy::PAUSED),
        "scheduled" => loc.pick(copy::SCHEDULED),
        "timed_out" => loc.pick(copy::TIMED_OUT),
        "draft" => loc.pick(copy::DRAFT),
        "approved" => loc.pick(copy::APPROVED),
        _ => value,
    }
}

fn phase_label(loc: TuiLocale, phase: nola_engine::ConversationPhase) -> &'static str {
    use nola_engine::ConversationPhase;
    loc.pick(match phase {
        ConversationPhase::Idle => copy::IDLE,
        ConversationPhase::Running => copy::RUNNING,
        ConversationPhase::WaitingInteraction => copy::WAITING,
        ConversationPhase::Cancelling => copy::CANCELLING,
        ConversationPhase::Failed => copy::FAILED,
    })
}

fn inventory_row(id: &str, name: &str, detail: &str) -> String {
    let mut row = format!("• {}", single_line(name, 96));
    if !id.is_empty() && id != name {
        row.push_str(&format!("  ({})", single_line(id, 100)));
    }
    if !detail.is_empty() {
        row.push_str(&format!(" — {}", single_line(detail, 160)));
    }
    row
}

pub(crate) fn guide_run(
    store: &Store, conversation_id: &str, run_id: &str, text: &str, loc: TuiLocale,
) -> Value {
    use nola_engine::runtime::GuidanceAdmission;
    let runtime = crate::shared_conversation_runtime();
    match runtime.offer_guidance(store, conversation_id, run_id, text) {
        GuidanceAdmission::Accepted => ok_message("/guide", "/guide", loc.pick(copy::GUIDED), false),
        GuidanceAdmission::Full => err_result("/guide", loc.pick(copy::GUIDE_FULL)),
        GuidanceAdmission::Unavailable => err_result("/guide", loc.pick(copy::GUIDE_CLOSED)),
    }
}

pub(crate) fn guide_host_turn(store: &Store, conversation_id: &str, request: &Value) -> Value {
    let loc = resolve_locale(request["locale"].as_str());
    let run_id = request["run_id"].as_str().unwrap_or_default();
    let input = request["input"].as_str().and_then(parse_slash_input);
    match input {
        Some((cmd, text)) if cmd == "/guide" && request["conversation_id"] == conversation_id
            && !run_id.is_empty() && !text.is_empty() => guide_run(store, conversation_id, run_id, &text, loc),
        _ => err_result("/guide", loc.pick(copy::GUIDE_CLOSED)),
    }
}

fn checked_effort(input: &str) -> Option<Option<String>> {
    match input.to_ascii_lowercase().as_str() {
        "off" => Some(Some("none".to_owned())),
        "auto" | "automatic" | "default" => Some(None),
        value => normalize_reasoning_effort(Some(value)).map(Some),
    }
}

pub fn execute_slash_command(
    store: &Store,
    suite: &ModulesSuite,
    conversation_id: Option<&str>,
    input: &str,
    locale: Option<&str>,
) -> Result<Value, (&'static str, String)> {
    let loc = resolve_locale(locale);
    let trimmed = input.trim();
    if let Some(escaped) = trimmed.strip_prefix("//") {
        return Ok(ok_prompt("//", format!("/{escaped}"), false));
    }

    let Some((cmd, arg)) = parse_slash_input(trimmed) else {
        return Ok(err_result("", loc.pick(copy::INVALID)));
    };

    let canonical = conversation_id.map(str::trim).filter(|s| !s.is_empty())
        .map(|id| crate::runtime_state::resolve_canonical_session_id(store, id));
    let conv_id = canonical.as_deref();
    let rt = crate::shared_conversation_runtime();
    let Some(def) = COMPOSER_COMMANDS.iter().find(|def| def.name == cmd) else {
        return Ok(err_result(&cmd, loc.pick(copy::INVALID)));
    };
    let storage = |_: nola_store::StoreError| ("storage_error", loc.pick(copy::READ_ERROR).to_owned());
    let workspace = || match conv_id {
        Some(cid) => crate::turn_context::session_workspace(store, cid, &suite.workspace_root),
        None => crate::turn_context::checked_workspace(&suite.workspace_root),
    };
    let no_workspace = || err_result(&cmd, loc.pick(copy::NO_WORKSPACE));
    let no_conversation = || err_result(&cmd, loc.pick(copy::SELECT_CONVERSATION));
    let limits = || nola_store::conversation_access::bot_capabilities(store, conv_id.unwrap_or_default()).map_err(storage);
    let control = |cid: &str| store.with_read_snapshot(|view| read_control(view, cid)).map_err(storage);
    let field = |key: [&str; 9], value: &str| format!("{}  {}", loc.pick(key), value);
    let toggle = |on| loc.pick(if on { copy::ON } else { copy::OFF });
    let message = |mut text: String, changed: bool| {
        if text.len() > MAX_RECEIPT_BYTES {
            let mut end = MAX_RECEIPT_BYTES;
            while !text.is_char_boundary(end) { end -= 1; }
            text.truncate(end);
            text.push('\n');
            text.push_str(loc.pick(copy::TRUNCATED));
        }
        ok_message(&cmd, cmd.as_str(), text, changed)
    };
    let options = || field(copy::OPTIONS, &def.arguments.join(" · "));
    let usage = || {
        let mut text = field(copy::USAGE, composer_usage(def, loc));
        if !def.arguments.is_empty() {
            text.push('\n');
            text.push_str(&options());
        }
        err_result(&cmd, text)
    };
    if !def.accepts_argument && !arg.is_empty() { return Ok(usage()); }
    if conv_id.is_none() && REQUIRES_CONVERSATION.contains(&def.name) {
        return Ok(err_result(&cmd, loc.pick(copy::SELECT_CONVERSATION)));
    }
    let active_run = conv_id.and_then(|cid| rt.active_run_id(cid));
    if !def.allow_mid_run {
        if let Some(cid) = conv_id {
            if active_run.is_some() || rt.is_conversation_active(cid) || crate::daemon::foreground_run(store, cid)?.is_some() {
                return Ok(err_result(&cmd, loc.pick(copy::BUSY)));
            }
        }
    }

    match cmd.as_str() {
        "/help" => {
            let mut lines = Vec::with_capacity(COMPOSER_COMMANDS.len() + 2);
            lines.push(loc.pick([
                "Available slash commands (use //text to send a literal /text):",
                "可用斜杠指令（输入 //文本 可发送字面量 /文本）：",
                "可用斜線指令（輸入 //文字 可傳送字面量 /文字）：",
                "利用可能なスラッシュコマンド（//テキストで /テキスト をそのまま送信）：",
                "사용 가능한 슬래시 명령어 (//텍스트 입력 시 /텍스트 그대로 전송):",
                "Verfügbare Slash-Befehle (//Text sendet buchstäblich /Text):",
                "Comandos disponibles (usa //texto para enviar /texto literal):",
                "Commandes disponibles (utilisez //texte pour envoyer /texte) :",
                "Доступные команды (введите //текст для отправки /текст):",
            ]).to_string());
            for def in COMPOSER_COMMANDS.iter().filter(|def| active_run.is_none() || def.allow_mid_run) {
                let desc = composer_description(def.name, loc);
                lines.push(format!("• {} — {desc}", composer_usage(def, loc)));
            }
            Ok(ok_message(&cmd, "/help", lines.join("\n"), false))
        }

        "/new" | "/clear" => Ok(ok_action(&cmd, "new_conversation", None, None, None, false)),

        "/search" => Ok(ok_action(
            &cmd,
            "open_search",
            (!arg.is_empty()).then_some(arg.as_str()),
            None,
            None,
            false,
        )),

        "/resources" => Ok(ok_action(&cmd, "open_resources", None, None, None, false)),

        "/permissions" => Ok(ok_action(&cmd, "open_permissions", None, None, None, false)),

        "/stop" => {
            if let Some(cid) = conv_id {
                let cancelled = active_run.as_deref().is_some_and(|id| rt.request_cancel_run(cid, id));
                let msg = if cancelled {
                    loc.pick([
                        "Stop signal sent to active turn.",
                        "已向当前回复发送停止信号。",
                        "已向目前回覆傳送停止訊號。",
                        "実行中の応答に停止シグナルを送信しました。",
                        "실행 중인 응답에 중지 신호를 보냈습니다.",
                        "Stoppsignal an aktiven Lauf gesendet.",
                        "Señal de detención enviada al turno activo.",
                        "Signal d'arrêt envoyé au tour actif.",
                        "Сигнал остановки отправлен текущему ходу.",
                    ])
                } else {
                    loc.pick([
                        "No active turn is running in this conversation.",
                        "当前会话没有正在运行的回复。",
                        "目前對話沒有正在執行的回覆。",
                        "この会話で実行中の応答はありません。",
                        "이 대화에서 실행 중인 응답이 없습니다.",
                        "In diesem Gespräch läuft kein aktiver Durchlauf.",
                        "No hay ningún turno activo en esta conversación.",
                        "Aucun tour actif dans cette conversation.",
                        "В этом диалоге нет активного выполнения.",
                    ])
                };
                Ok(ok_action(&cmd, "stop", None, None, Some(msg.to_string()), false))
            } else {
                Ok(ok_action(&cmd, "stop", None, None, None, false))
            }
        }

        "/now" => {
            // A bare command has no queue item identity. Clients that display a
            // queue must steer its observed head by item ID and expected run ID.
            if arg.is_empty() { return Ok(usage()); }
            if let (Some(cid), Some(id)) = (conv_id, active_run.as_deref()) {
                rt.request_cancel_run(cid, id);
            }
            Ok(ok_action(&cmd, "steer_now", None, Some(arg.as_str()), None, false))
        }

        "/guide" => {
            if arg.is_empty() { return Ok(usage()); }
            if let Some(cid) = conv_id {
                if let Some(id) = active_run.as_deref() {
                    return Ok(guide_run(store, cid, id, &arg, loc));
                }
                if rt.is_conversation_active(cid) || crate::daemon::foreground_run(store, cid)?.is_some() {
                    return Ok(err_result(&cmd, loc.pick(copy::GUIDE_CLOSED)));
                }
            }
            Ok(ok_prompt(&cmd, arg, false))
        }

        "/continue" => {
            let prompt = if arg.is_empty() {
                loc.pick(copy::CONTINUE).to_string()
            } else {
                format!("{}\n\n{arg}", loc.pick(copy::CONTINUE_WITH))
            };
            Ok(ok_prompt(&cmd, prompt, false))
        }

        "/status" | "/config" => {
            use nola_engine::ConversationPhase;
            let mut lines = Vec::with_capacity(8);
            if let Some(cid) = conv_id {
                let (ctrl, latest) = store.with_read_snapshot(|view| {
                    Ok((read_control(view, cid)?, view.latest_event_sequence(cid)?))
                }).map_err(storage)?;
                let mut phase = rt.phase(cid);
                if matches!(phase, ConversationPhase::Idle | ConversationPhase::Failed) {
                    if let Some(owner) = crate::daemon::foreground_run(store, cid)? {
                        phase = match owner["status"].as_str() {
                            Some("cancelling") => ConversationPhase::Cancelling,
                            Some("waiting" | "waiting_interaction" | "needs_user") => ConversationPhase::WaitingInteraction,
                            _ => ConversationPhase::Running,
                        };
                    }
                }
                lines.push(field(copy::CONVERSATION, cid));
                lines.push(field(copy::STATUS, phase_label(loc, phase)));
                lines.push(field(copy::MODEL, ctrl.model_override.as_deref().unwrap_or(loc.pick(copy::DEFAULT))));
                lines.push(field(copy::REASONING, ctrl.reasoning_effort.as_deref().unwrap_or("auto")));
                lines.push(field(copy::PERMISSION, &ctrl.permission_profile));
                lines.push(field(copy::PLAN, toggle(ctrl.plan_mode)));
                lines.push(field(copy::EVENTS, &latest.to_string()));
            } else {
                lines.push(field(copy::CONVERSATION, loc.pick(copy::NEW)));
            }
            match workspace() {
                Ok(path) => lines.push(field(copy::WORKSPACE, &path.to_string_lossy())),
                Err(_) => lines.push(loc.pick(copy::NO_WORKSPACE).into()),
            }
            Ok(message(lines.join("\n"), false))
        }

        "/compact" => {
            let Some(cid) = conv_id else { return Ok(no_conversation()) };
            let result = match compact_session_now(store, None, None, cid) {
                Ok(value) => value,
                Err(_) => return Ok(err_result(&cmd, loc.pick(copy::COMPACT_FAILED))),
            };
            if result["compacted"] != true {
                return Ok(message(loc.pick(copy::NOT_COMPACTED).to_owned(), false));
            }
            let summary = result.str_non_empty(&["summary", "message"]).unwrap_or(loc.pick(copy::COMPACTED));
            Ok(message(summary.to_owned(), true))
        }

        "/thinking" | "/allow" => {
            let Some(cid) = conv_id else { return Ok(no_conversation()) };
            let effort = cmd == "/thinking";
            let label = if effort { copy::REASONING } else { copy::PERMISSION };
            if arg.is_empty() {
                let ctrl = control(cid)?;
                let value = if effort { ctrl.reasoning_effort.as_deref().unwrap_or("auto") } else { &ctrl.permission_profile };
                return Ok(message(format!("{}\n{}", field(label, value), options()), false));
            }
            let value = if effort {
                let Some(normalized) = checked_effort(&arg) else { return Ok(usage()) };
                patch_control_ack(store, &rt, cid, &json!({"reasoning_effort": normalized}))?;
                normalized.unwrap_or_else(|| "auto".into())
            } else {
                let Ok(profile) = PermissionProfile::parse_strict(&arg) else { return Ok(usage()) };
                patch_control_ack(store, &rt, cid, &json!({"permission_profile": profile.as_str()}))?;
                profile.as_str().to_owned()
            };
            Ok(message(field(label, &value), true))
        }

        "/plan" => {
            let Some(cid) = conv_id else {
                return Ok(ok_action(&cmd, "toggle_plan", (!arg.is_empty()).then_some(arg.as_str()), None, None, false));
            };
            let next = match arg.to_ascii_lowercase().as_str() {
                "" => !control(cid)?.plan_mode,
                "on" | "true" | "enable" => true,
                "off" | "false" | "disable" => false,
                "show" => {
                    let plan = load_session_plan(store, cid);
                    let text = match plan.str_non_empty(&["content", "plan"]) {
                        Some(body) => {
                            let status = status_label(loc, plan.str_or(&["status"], "draft"));
                            format!("{}\n\n{body}", field(copy::STATUS, status))
                        }
                        None => loc.pick(copy::NO_PLAN).to_owned(),
                    };
                    return Ok(message(text, false));
                }
                "approve" => {
                    patch_control_ack(store, &rt, cid, &json!({ "plan_mode": false }))?;
                    return Ok(ok_prompt(&cmd, loc.pick(copy::PLAN_APPROVED), true));
                }
                _ => {
                    patch_control_ack(store, &rt, cid, &json!({ "plan_mode": true }))?;
                    return Ok(ok_prompt(&cmd, arg, true));
                }
            };
            patch_control_ack(store, &rt, cid, &json!({ "plan_mode": next }))?;
            Ok(message(field(copy::PLAN, toggle(next)), true))
        }

        "/model" => {
            if arg.is_empty() {
                return Ok(ok_action(&cmd, "open_model_picker", None, None, None, false));
            }
            let Some(cid) = conv_id else {
                return Ok(ok_action(&cmd, "open_model_picker", Some(arg.as_str()), None, None, false));
            };
            let mut parts = arg.split_whitespace();
            let model_id = parts.next().unwrap_or("").trim();
            let effort = match parts.next() {
                Some(eff) => match checked_effort(eff) {
                    Some(value) if parts.next().is_none() => Some(value),
                    _ => return Ok(usage()),
                },
                None => None,
            };
            let mut patch = serde_json::Map::new();
            if model_id.eq_ignore_ascii_case("default") || model_id.eq_ignore_ascii_case("clear") {
                patch.insert("model_override".into(), Value::Null);
            } else {
                patch.insert("model_override".into(), json!(model_id));
            }
            if let Some(eff) = effort {
                patch.insert("reasoning_effort".into(), json!(eff));
            }
            let label = patch.get("model_override").and_then(Value::as_str).unwrap_or(loc.pick(copy::DEFAULT));
            let output = field(copy::MODEL, label);
            patch_control_ack(store, &rt, cid, &Value::Object(patch))?;
            Ok(message(output, true))
        }

        "/experts" => {
            let experts = suite.list_records::<Value>("expert_peer").map_err(storage)?;
            let rows = experts.iter()
                .filter(|e| nola_engine::subagents::is_callable_expert_record(e))
                .map(|e| inventory_row(
                    e.str_or(&["id"], ""), e.str_or(&["name", "id"], ""),
                    e.str_or(&["description", "role"], ""),
                ));
            let output = display_list(loc, rows, 30, loc.pick(copy::NO_EXPERTS));
            Ok(ok_action(&cmd, "open_experts", None, None, Some(output), false))
        }

        "/agent" => {
            let Some(cid) = conv_id else {
                return Ok(ok_action(&cmd, "open_experts", (!arg.is_empty()).then_some(arg.as_str()), None, None, false));
            };
            if arg.is_empty() {
                let ctrl = control(cid)?;
                let names = ctrl.draft_experts.iter()
                    .filter_map(|v| v.str_non_empty(&["name", "id", "agent_id"]).or_else(|| v.as_str()))
                    .map(|s| format!("@{}", single_line(s, 96))).collect::<Vec<_>>().join(", ");
                let value = if names.is_empty() { loc.pick(copy::NO_SELECTION) } else { &names };
                return Ok(message(field(copy::EXPERTS, value), false));
            }
            if arg.eq_ignore_ascii_case("clear") || arg.eq_ignore_ascii_case("none") {
                patch_control_ack(store, &rt, cid, &json!({ "draft_experts": [] }))?;
                return Ok(message(field(copy::EXPERTS, loc.pick(copy::NO_SELECTION)), true));
            }
            let (expert, raw) = match nola_engine::subagents::find_callable_expert(store, &arg) {
                Ok(Some(found)) => found,
                Ok(None) => return Ok(err_result(&cmd, loc.pick(copy::NO_EXPERT))),
                Err(_) => return Ok(err_result(&cmd, loc.pick(copy::AMBIGUOUS_EXPERT))),
            };
            let mut draft = json!({"id": expert.id, "name": expert.name, "role": expert.role});
            if let Some(revision) = raw["revision"].as_u64() { draft["revision"] = json!(revision); }
            patch_control_ack(store, &rt, cid, &json!({ "draft_experts": [draft] }))?;
            Ok(message(field(copy::EXPERTS, &format!("@{}", expert.name)), true))
        }

        "/tasks" | "/jobs" => {
            let Some(cid) = conv_id else { return Ok(no_conversation()) };
            let tasks = crate::runtime_state::try_load_conversation_background_tasks(store, cid).map_err(storage)?;
            let rows = tasks.iter().map(|t| inventory_row(&t.id, &t.title, status_label(loc, &t.status)));
            Ok(message(display_list(loc, rows, 20, loc.pick(copy::NO_TASKS)), false))
        }

        "/goal" => Ok(ok_action(&cmd, "open_goal", (!arg.is_empty()).then_some(arg.as_str()), None, None, false)),

        "/goals" | "/rooms" => {
            let goals = cmd == "/goals";
            let records = suite.list_records::<Value>(if goals { "goal" } else { "agent_room" }).map_err(storage)?;
            let rows = records.iter().filter(|v| v["deleted_at_ms"].is_null()).map(|v| {
                let status = if goals { status_label(loc, v.str_or(&["status"], "")) } else { "" };
                inventory_row(v.str_or(&["id"], ""), v.str_or(&["title", "name", "objective", "id"], ""), status)
            });
            let empty = if goals { copy::NO_GOALS } else { copy::NO_ROOMS };
            Ok(message(display_list(loc, rows, 20, loc.pick(empty)), false))
        }

        "/sources" => {
            let sources = crate::web_api::conversation_data_source_catalog(suite, &limits()?).map_err(storage)?;
            let rows = sources.iter().map(|v| {
                let state = match v["accessPolicy"].as_str() {
                    Some("defaultEnabled") => toggle(true),
                    Some("blocked") => toggle(false),
                    _ => loc.pick(copy::MANUAL),
                };
                inventory_row(v.str_or(&["id"], ""), v.str_or(&["name", "id"], ""), state)
            });
            Ok(message(display_list(loc, rows, 30, loc.pick(copy::NO_SOURCES)), false))
        }

        "/mcp" => {
            let Ok(path) = workspace() else { return Ok(no_workspace()) };
            let limits = limits()?;
            let servers = nola_modules::local_models_plugins::effective_mcp_servers(store, &path).map_err(storage)?;
            let rows = servers.iter().filter(|s| limits.allows_mcp(&s.id))
                .map(|s| inventory_row(&s.id, &s.name, toggle(s.enabled)));
            Ok(message(display_list(loc, rows, 30, loc.pick(copy::NO_MCP)), false))
        }

        "/memory" => {
            let filter = nola_modules::MemorySearchFilter { exclude_sensitive: true, ..Default::default() };
            let items = nola_modules::search_memory_v2(store, &arg, &filter, 15).map_err(storage)?;
            let rows = items.iter().map(|m| inventory_row("", &m.item.id, &m.item.content));
            Ok(message(display_list(loc, rows, 15, loc.pick(copy::NO_MEMORY)), false))
        }

        "/skills" => {
            let Ok(path) = workspace() else { return Ok(no_workspace()) };
            let limits = limits()?;
            let skills = nola_modules::skills::try_discover_skills(store, &path, suite.user_home.as_deref(), false)
                .map_err(storage)?;
            let rows = skills.iter().filter(|s| s["id"].as_str().is_some_and(|id| limits.allows_skill(id)))
                .map(|s| {
                    let detail = if s["enabled"] == false { toggle(false) } else { s.str_or(&["description"], "") };
                    inventory_row(s.str_or(&["id"], ""), s.str_or(&["name", "id"], ""), detail)
                });
            Ok(message(display_list(loc, rows, 30, loc.pick(copy::NO_SKILLS)), false))
        }

        "/tools" => {
            let Ok(path) = workspace() else { return Ok(no_workspace()) };
            let scoped = std::sync::Arc::new(ModulesSuite::new(store.clone(), path, suite.user_home.clone()));
            let specs = scoped.tool_registry().search_specs(&arg);
            let rows = specs.iter().map(|s| inventory_row("", &s.schema.name, s.schema.description.lines().next().unwrap_or("")));
            Ok(message(display_list(loc, rows, 30, loc.pick(copy::NO_TOOLS)), false))
        }

        "/btw" => {
            if arg.is_empty() { return Ok(usage()); }
            let Some(cid) = conv_id else { return Ok(no_conversation()) };
            let answer = crate::continuity::side_question(store, cid, &arg, locale)?;
            let mut response = message(answer.clone(), false);
            response["action"] = json!("side_question");
            response["answer"] = json!(answer);
            Ok(response)
        }

        "/history" => {
            let Some(cid) = conv_id else { return Ok(no_conversation()) };
            let limit = if arg.is_empty() { 12 }
                else if let Ok(n @ 1..=50) = arg.parse::<usize>() { n }
                else { return Ok(usage()) };
            let events = store.recent_event_previews(cid, limit).map_err(storage)?;
            let rows = events.iter().map(|(seq, kind, text)| {
                format!("#{seq}  {}  {}", single_line(kind, 64), single_line(text, 80))
            });
            Ok(message(display_list(loc, rows, limit, loc.pick(copy::NO_HISTORY)), false))
        }

        "/diff" => {
            if !matches!(arg.as_str(), "" | "--staged" | "--cached") { return Ok(usage()); }
            let Ok(path) = workspace() else { return Ok(no_workspace()) };
            match crate::web_api::workspace_diff_summary(&path, !arg.is_empty()) {
                Ok((mut text, truncated)) => {
                    if text.is_empty() { text.push_str(loc.pick(copy::CLEAN)); }
                    if truncated {
                        text.push('\n');
                        text.push_str(loc.pick(copy::TRUNCATED));
                    }
                    Ok(message(text, false))
                }
                Err(_) => Ok(err_result(&cmd, loc.pick(copy::GIT_ERROR))),
            }
        }

        "/checkpoints" => {
            let Ok(path) = workspace() else { return Ok(no_workspace()) };
            let items = crate::web_api::list_workspace_checkpoints(suite, &path)
                .map_err(|_| ("storage_error", loc.pick(copy::READ_ERROR).to_owned()))?;
            let rows = items.iter().rev().map(|c| inventory_row(
                c.str_or(&["id"], ""), c.str_non_empty(&["label", "title"]).unwrap_or(loc.pick(copy::CHECKPOINT)), "",
            ));
            Ok(message(display_list(loc, rows, 15, loc.pick(copy::NO_CHECKPOINTS)), false))
        }

        _ => Ok(err_result(&cmd, loc.pick(copy::INVALID))),
    }
}
