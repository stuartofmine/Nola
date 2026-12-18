// SPDX-License-Identifier: Apache-2.0
//! Authoritative Core slash-command catalog and executor shared across Web/Windows,
//! macOS, iOS, Android, and Daemon/FFI transports.
//!
//! All user-facing descriptions reuse the 9-locale catalog in `crate::tui::i18n`.

use crate::runtime_state::{
    hydrated_conversation_snapshot, load_conversation_control_state, normalize_reasoning_effort,
    patch_conversation_control_state,
};
use crate::tui::i18n::{slash_command_description, TuiLocale};
use nola_engine::{compact_session_now, load_session_plan};
use nola_modules::ModulesSuite;
use nola_store::Store;
use nola_types::PermissionProfile;
use serde::Serialize;
use serde_json::{json, Value};
use std::process::Command;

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

const COMPOSER_COMMANDS: &[CommandDef] = &[
    CommandDef { name: "/help", usage: "/help", accepts_argument: false, allow_mid_run: true, category: "session", arguments: &[] },
    CommandDef { name: "/status", usage: "/status", accepts_argument: false, allow_mid_run: true, category: "session", arguments: &[] },
    CommandDef { name: "/new", usage: "/new", accepts_argument: false, allow_mid_run: false, category: "session", arguments: &[] },
    CommandDef { name: "/clear", usage: "/clear", accepts_argument: false, allow_mid_run: true, category: "session", arguments: &[] },
    CommandDef { name: "/compact", usage: "/compact", accepts_argument: false, allow_mid_run: false, category: "session", arguments: &[] },
    CommandDef { name: "/continue", usage: "/continue [note]", accepts_argument: true, allow_mid_run: false, category: "session", arguments: &[] },
    CommandDef { name: "/history", usage: "/history [n]", accepts_argument: true, allow_mid_run: true, category: "session", arguments: &[] },
    CommandDef { name: "/config", usage: "/config", accepts_argument: false, allow_mid_run: true, category: "session", arguments: &[] },
    CommandDef { name: "/search", usage: "/search [query]", accepts_argument: true, allow_mid_run: true, category: "session", arguments: &[] },
    CommandDef { name: "/model", usage: "/model [id] [effort]", accepts_argument: true, allow_mid_run: true, category: "control", arguments: &[] },
    CommandDef { name: "/thinking", usage: "/thinking [auto|none|low|medium|high]", accepts_argument: true, allow_mid_run: true, category: "control", arguments: &["auto", "none", "minimal", "low", "medium", "high", "max"] },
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
            usage: def.usage,
            description: slash_command_description(def.name, loc).to_string(),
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

fn active_workspace_for_conversation(store: &Store, suite: &ModulesSuite, conversation_id: Option<&str>) -> std::path::PathBuf {
    if let Some(cid) = conversation_id.filter(|s| !s.trim().is_empty()) {
        let meta_key = crate::web_api::session_meta_key(cid);
        if let Ok(Some(meta)) = store.get_kv(&meta_key) {
            if let Some(ws) = meta
                .get("workspace")
                .or_else(|| meta.get("workspacePath"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let p = std::path::PathBuf::from(ws);
                if p.exists() {
                    return p;
                }
            }
        }
    }
    suite.workspace_root.clone()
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
        return Err(("invalid_request", "input must start with '/'".to_string()));
    };

    let conv_id = conversation_id.map(str::trim).filter(|s| !s.is_empty());
    let rt = crate::shared_conversation_runtime();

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
            for def in COMPOSER_COMMANDS {
                let desc = slash_command_description(def.name, loc);
                lines.push(format!("• `{}` — {}", def.usage, desc));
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
                let was_running = hydrated_conversation_snapshot(store, &rt, cid).phase
                    != nola_engine::ConversationPhase::Idle;
                rt.request_cancel(cid);
                let unblocked = rt.interactions().cancel_conversation(cid, false);
                let cancelled = was_running || unblocked > 0;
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
            if let Some(cid) = conv_id {
                rt.request_cancel(cid);
                let _ = rt.interactions().cancel_conversation(cid, false);
            }
            let prompt = (!arg.is_empty()).then_some(arg.as_str());
            Ok(ok_action(&cmd, "steer_now", None, prompt, None, false))
        }

        "/guide" => {
            if arg.is_empty() {
                return Ok(err_result(
                    &cmd,
                    loc.pick([
                        "Usage: /guide <instruction>",
                        "用法：/guide <引导指令>",
                        "用法：/guide <引導指令>",
                        "使い方: /guide <指示>",
                        "사용법: /guide <안내 지시>",
                        "Verwendung: /guide <Anweisung>",
                        "Uso: /guide <instrucción>",
                        "Utilisation : /guide <directive>",
                        "Использование: /guide <указание>",
                    ]),
                ));
            }
            if let Some(cid) = conv_id {
                let snap = hydrated_conversation_snapshot(store, &rt, cid);
                if snap.phase != nola_engine::ConversationPhase::Idle {
                    rt.request_cancel(cid);
                    let _ = rt.interactions().cancel_conversation(cid, false);
                    return Ok(ok_action(&cmd, "steer_now", None, Some(arg.as_str()), None, false));
                }
            }
            Ok(ok_prompt(&cmd, arg, false))
        }

        "/continue" => {
            let prompt = if arg.is_empty() {
                "Continue from where you left off.".to_string()
            } else {
                format!("Continue: {arg}")
            };
            Ok(ok_prompt(&cmd, prompt, false))
        }

        "/status" | "/config" => {
            let ws = active_workspace_for_conversation(store, suite, conv_id);
            let mut lines = Vec::new();
            if let Some(cid) = conv_id {
                let ctrl = load_conversation_control_state(store, cid);
                let snap = hydrated_conversation_snapshot(store, &rt, cid);
                let event_count = store.latest_event_sequence(cid).unwrap_or(0);
                lines.push(format!("Conversation: `{cid}`"));
                lines.push(format!("Phase: `{:?}`", snap.phase));
                lines.push(format!(
                    "Model: `{}`",
                    ctrl.model_override.as_deref().unwrap_or("(default)")
                ));
                lines.push(format!(
                    "Reasoning: `{}`",
                    ctrl.reasoning_effort.as_deref().unwrap_or("auto")
                ));
                lines.push(format!("Permission: `{}`", ctrl.permission_profile.as_str()));
                lines.push(format!(
                    "Plan Mode: `{}`",
                    if ctrl.plan_mode { "on" } else { "off" }
                ));
                lines.push(format!("Events: `{event_count}`"));
            } else {
                lines.push("Conversation: `(new)`".to_string());
            }
            lines.push(format!("Workspace: `{}`", ws.display()));
            Ok(ok_message(&cmd, cmd.as_str(), lines.join("\n"), false))
        }

        "/compact" => {
            let Some(cid) = conv_id else {
                return Ok(err_result(
                    &cmd,
                    loc.pick([
                        "Open or start a conversation before running /compact.",
                        "请先打开或发起一个会话再执行 /compact。",
                        "請先開啟或發起一個對話再執行 /compact。",
                        "/compact を実行する前に会話を開いてください。",
                        "/compact를 실행하기 전에 대화를 열어주세요.",
                        "Öffnen Sie zuerst ein Gespräch für /compact.",
                        "Abre o inicia una conversación antes de usar /compact.",
                        "Ouvrez une conversation avant d'exécuter /compact.",
                        "Откройте диалог перед выполнением /compact.",
                    ]),
                ));
            };
            match compact_session_now(store, None, None, cid) {
                Ok(res) => {
                    let summary = res
                        .get("summary")
                        .and_then(Value::as_str)
                        .or_else(|| res.get("message").and_then(Value::as_str))
                        .unwrap_or("Context compacted.");
                    Ok(ok_message(&cmd, "/compact", summary, true))
                }
                Err(err) => Ok(err_result(&cmd, err)),
            }
        }

        "/thinking" => {
            let Some(cid) = conv_id else {
                return Ok(err_result(&cmd, "No active conversation."));
            };
            if arg.is_empty() {
                let ctrl = load_conversation_control_state(store, cid);
                return Ok(ok_message(
                    &cmd,
                    "/thinking",
                    format!(
                        "Current reasoning effort: `{}`\nOptions: `auto`, `none`, `minimal`, `low`, `medium`, `high`, `max`",
                        ctrl.reasoning_effort.as_deref().unwrap_or("auto")
                    ),
                    false,
                ));
            }
            let lower = arg.to_ascii_lowercase();
            let valid = matches!(
                lower.as_str(),
                "auto" | "automatic" | "default" | "none" | "off" | "minimal" | "low" | "medium" | "high" | "xhigh" | "max" | "ultra"
            );
            if !valid {
                return Ok(err_result(
                    &cmd,
                    format!("Unsupported reasoning effort `{arg}`. Use: auto, none, minimal, low, medium, high, max."),
                ));
            }
            let normalized = if lower == "off" {
                Some("none".to_string())
            } else {
                normalize_reasoning_effort(Some(&lower))
            };
            let patch = json!({ "reasoning_effort": normalized });
            patch_conversation_control_state(store, &rt, cid, &patch)?;
            Ok(ok_message(
                &cmd,
                "/thinking",
                format!("Reasoning effort set to `{}`.", normalized.as_deref().unwrap_or("auto")),
                true,
            ))
        }

        "/allow" => {
            let Some(cid) = conv_id else {
                return Ok(err_result(&cmd, "No active conversation."));
            };
            if arg.is_empty() {
                let ctrl = load_conversation_control_state(store, cid);
                return Ok(ok_message(
                    &cmd,
                    "/allow",
                    format!(
                        "Current permission profile: `{}`\nOptions: `workspace_auto`, `cautious`, `allow_all`",
                        ctrl.permission_profile.as_str()
                    ),
                    false,
                ));
            }
            let Ok(profile) = PermissionProfile::parse_strict(&arg) else {
                return Ok(err_result(
                    &cmd,
                    format!("Invalid permission profile `{arg}`. Use: workspace_auto, cautious, or allow_all."),
                ));
            };
            let patch = json!({ "permission_profile": profile.as_str() });
            patch_conversation_control_state(store, &rt, cid, &patch)?;
            Ok(ok_message(
                &cmd,
                "/allow",
                format!("Permission profile switched to `{}`.", profile.as_str()),
                true,
            ))
        }

        "/plan" => {
            let Some(cid) = conv_id else {
                return Ok(ok_action(
                    &cmd,
                    "toggle_plan",
                    (!arg.is_empty()).then_some(arg.as_str()),
                    None,
                    None,
                    false,
                ));
            };
            let lower = arg.to_ascii_lowercase();
            match lower.as_str() {
                "" => {
                    let ctrl = load_conversation_control_state(store, cid);
                    let next = !ctrl.plan_mode;
                    patch_conversation_control_state(store, &rt, cid, &json!({ "plan_mode": next }))?;
                    Ok(ok_message(
                        &cmd,
                        "/plan",
                        format!("Plan Mode is now `{}`.", if next { "on" } else { "off" }),
                        true,
                    ))
                }
                "on" | "true" | "enable" => {
                    patch_conversation_control_state(store, &rt, cid, &json!({ "plan_mode": true }))?;
                    Ok(ok_message(&cmd, "/plan", "Plan Mode enabled.", true))
                }
                "off" | "false" | "disable" => {
                    patch_conversation_control_state(store, &rt, cid, &json!({ "plan_mode": false }))?;
                    Ok(ok_message(&cmd, "/plan", "Plan Mode disabled.", true))
                }
                "show" => {
                    let plan = load_session_plan(store, cid);
                    let content = plan
                        .get("content")
                        .or_else(|| plan.get("plan"))
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty());
                    let text = match content {
                        Some(body) => {
                            let status = plan
                                .get("status")
                                .and_then(Value::as_str)
                                .unwrap_or("draft");
                            format!("Status: `{status}`\n\n{body}")
                        }
                        None => "No saved plan for this conversation yet.".to_string(),
                    };
                    Ok(ok_message(&cmd, "/plan", text, false))
                }
                "approve" => {
                    patch_conversation_control_state(store, &rt, cid, &json!({ "plan_mode": false }))?;
                    Ok(ok_prompt(
                        &cmd,
                        "The plan is approved. Please proceed with implementation.",
                        true,
                    ))
                }
                _ => {
                    patch_conversation_control_state(store, &rt, cid, &json!({ "plan_mode": true }))?;
                    Ok(ok_prompt(&cmd, arg, true))
                }
            }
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
            let effort = parts.next().map(str::trim);
            let mut patch = serde_json::Map::new();
            if model_id.eq_ignore_ascii_case("default") || model_id.eq_ignore_ascii_case("clear") {
                patch.insert("model_override".into(), Value::Null);
            } else {
                patch.insert("model_override".into(), json!(model_id));
            }
            if let Some(eff) = effort {
                patch.insert("reasoning_effort".into(), json!(normalize_reasoning_effort(Some(eff))));
            }
            patch_conversation_control_state(store, &rt, cid, &Value::Object(patch))?;
            Ok(ok_message(
                &cmd,
                "/model",
                format!("Session model updated to `{model_id}`."),
                true,
            ))
        }

        "/experts" => {
            let val = crate::daemon::dispatch_command(store, suite, "list_experts", &json!({}))
                .unwrap_or(Value::Null);
            let experts = val
                .get("experts")
                .or_else(|| val.get("items"))
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let summary = if experts.is_empty() {
                "No saved custom experts yet.".to_string()
            } else {
                experts
                    .iter()
                    .take(20)
                    .map(|e| {
                        let name = e.get("name").and_then(Value::as_str).unwrap_or("?");
                        let desc = e
                            .get("description")
                            .or_else(|| e.get("role"))
                            .or_else(|| e.get("id"))
                            .and_then(Value::as_str)
                            .unwrap_or("");
                        format!("• `@{name}` — {desc}")
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            };
            Ok(ok_action(&cmd, "open_experts", None, None, Some(summary), false))
        }

        "/agent" => {
            let Some(cid) = conv_id else {
                return Ok(ok_action(&cmd, "open_experts", (!arg.is_empty()).then_some(arg.as_str()), None, None, false));
            };
            if arg.is_empty() {
                let ctrl = load_conversation_control_state(store, cid);
                return Ok(ok_message(
                    &cmd,
                    "/agent",
                    format!("Active draft experts: {}", ctrl.draft_experts.len()),
                    false,
                ));
            }
            if arg.eq_ignore_ascii_case("clear") || arg.eq_ignore_ascii_case("none") {
                patch_conversation_control_state(store, &rt, cid, &json!({ "draft_experts": [] }))?;
                return Ok(ok_message(&cmd, "/agent", "Cleared active expert persona.", true));
            }
            let target = arg.trim_start_matches('@').trim();
            let val = crate::daemon::dispatch_command(store, suite, "list_experts", &json!({}))
                .unwrap_or(Value::Null);
            let experts = val
                .get("experts")
                .or_else(|| val.get("items"))
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            if let Some(found) = experts.iter().find(|e| {
                e.get("id").and_then(Value::as_str).is_some_and(|s| s.eq_ignore_ascii_case(target))
                    || e.get("name").and_then(Value::as_str).is_some_and(|s| s.eq_ignore_ascii_case(target))
            }) {
                let fid = found.get("id").and_then(Value::as_str).unwrap_or(target);
                let fname = found.get("name").and_then(Value::as_str).unwrap_or(target);
                let frole = found
                    .get("description")
                    .or_else(|| found.get("role"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let draft = json!([{
                    "id": fid,
                    "name": fname,
                    "role": frole,
                }]);
                patch_conversation_control_state(store, &rt, cid, &json!({ "draft_experts": draft }))?;
                Ok(ok_message(&cmd, "/agent", format!("Selected expert `@{fname}`."), true))
            } else {
                Ok(err_result(&cmd, format!("Expert `{target}` not found. Use /experts to browse available experts.")))
            }
        }

        "/tasks" | "/jobs" => {
            let mut lines = Vec::new();
            if let Some(cid) = conv_id {
                let snap = hydrated_conversation_snapshot(store, &rt, cid);
                for task in snap.background_tasks.iter().take(20) {
                    lines.push(format!(
                        "• `{}` [{}] — {}",
                        task.id,
                        task.status,
                        task.title
                    ));
                }
            }
            if lines.is_empty() {
                lines.push("No active or recent background tasks in this conversation.".to_string());
            }
            Ok(ok_message(&cmd, cmd.as_str(), lines.join("\n"), false))
        }

        "/goal" | "/goals" => {
            if cmd == "/goal" && !arg.is_empty() {
                return Ok(ok_action(&cmd, "open_goal", Some(arg.as_str()), None, None, false));
            }
            let val = crate::daemon::dispatch_command(store, suite, "list_goals", &json!({}))
                .unwrap_or(Value::Null);
            let goals = val
                .get("goals")
                .or_else(|| val.get("items"))
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let out = if goals.is_empty() {
                "No autonomous goals configured yet.".to_string()
            } else {
                goals
                    .iter()
                    .take(20)
                    .map(|g| {
                        let id = g.get("id").and_then(Value::as_str).unwrap_or("?");
                        let status = g.get("status").and_then(Value::as_str).unwrap_or("?");
                        let title = g.get("title").and_then(Value::as_str).unwrap_or("");
                        format!("• `{id}` [{status}] — {title}")
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            };
            Ok(ok_message(&cmd, cmd.as_str(), out, false))
        }

        "/rooms" => {
            let val = crate::daemon::dispatch_command(store, suite, "list_rooms", &json!({}))
                .unwrap_or(Value::Null);
            let rooms = val
                .get("rooms")
                .or_else(|| val.get("items"))
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let out = if rooms.is_empty() {
                "No AgentRooms yet.".to_string()
            } else {
                rooms
                    .iter()
                    .take(20)
                    .map(|r| {
                        let id = r.get("id").and_then(Value::as_str).unwrap_or("?");
                        let name = r.get("name").and_then(Value::as_str).unwrap_or("");
                        format!("• `{id}` — {name}")
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            };
            Ok(ok_message(&cmd, "/rooms", out, false))
        }

        "/sources" => {
            let val = crate::daemon::dispatch_command(
                store,
                suite,
                "data_source",
                &json!({ "command": { "type": "list" } }),
            )
            .unwrap_or(Value::Null);
            let sources = val
                .get("sources")
                .or_else(|| val.get("items"))
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let out = if sources.is_empty() {
                "No RAG data sources configured yet.".to_string()
            } else {
                sources
                    .iter()
                    .take(20)
                    .map(|s| {
                        let id = s.get("id").and_then(Value::as_str).unwrap_or("?");
                        let name = s.get("name").and_then(Value::as_str).unwrap_or("");
                        let enabled = s.get("enabled").and_then(Value::as_bool).unwrap_or(true);
                        format!("• `{id}` ({}) — {name}", if enabled { "enabled" } else { "disabled" })
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            };
            Ok(ok_message(&cmd, "/sources", out, false))
        }

        "/mcp" => {
            let val = crate::daemon::dispatch_command(store, suite, "list_mcp_servers", &json!({}))
                .unwrap_or(Value::Null);
            let servers = val
                .get("servers")
                .or_else(|| val.get("items"))
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let out = if servers.is_empty() {
                "No MCP servers configured yet.".to_string()
            } else {
                servers
                    .iter()
                    .take(20)
                    .map(|s| {
                        let id = s.get("id").or_else(|| s.get("name")).and_then(Value::as_str).unwrap_or("?");
                        let enabled = s.get("enabled").and_then(Value::as_bool).unwrap_or(true);
                        format!("• `{id}` ({})", if enabled { "enabled" } else { "disabled" })
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            };
            Ok(ok_message(&cmd, "/mcp", out, false))
        }

        "/memory" => {
            let filter = nola_modules::MemorySearchFilter::default();
            let items = nola_modules::search_memory_v2(store, &arg, &filter, 15).unwrap_or_default();
            let out = if items.is_empty() {
                "No matching persistent memories found.".to_string()
            } else {
                items
                    .iter()
                    .map(|m| {
                        let snippet: String = m.item.content.chars().take(120).collect();
                        format!("• `{}` — {}", m.item.id, snippet.replace('\n', " "))
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            };
            Ok(ok_message(&cmd, "/memory", out, false))
        }

        "/skills" => {
            let val = crate::daemon::dispatch_command(store, suite, "list_skills", &json!({}))
                .unwrap_or(Value::Null);
            let skills = val
                .get("skills")
                .or_else(|| val.get("items"))
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let out = if skills.is_empty() {
                "No skills discovered.".to_string()
            } else {
                skills
                    .iter()
                    .take(30)
                    .map(|s| {
                        let name = s.get("name").or_else(|| s.get("id")).and_then(Value::as_str).unwrap_or("?");
                        let desc = s.get("description").and_then(Value::as_str).unwrap_or("");
                        format!("• `{name}` — {desc}")
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            };
            Ok(ok_message(&cmd, "/skills", out, false))
        }

        "/tools" => {
            let reg = nola_tools::ToolRegistry::with_builtin_tools();
            let specs = reg.all_specs();
            let q = arg.to_ascii_lowercase();
            let filtered: Vec<_> = specs
                .iter()
                .filter(|s| {
                    q.is_empty()
                        || s.schema.name.to_ascii_lowercase().contains(&q)
                        || s.schema.description.to_ascii_lowercase().contains(&q)
                })
                .take(30)
                .collect();
            let out = if filtered.is_empty() {
                "No matching tools found.".to_string()
            } else {
                filtered
                    .iter()
                    .map(|s| {
                        let short_desc: String = s
                            .schema
                            .description
                            .lines()
                            .next()
                            .unwrap_or("")
                            .chars()
                            .take(90)
                            .collect();
                        format!("• `{}` — {}", s.schema.name, short_desc)
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            };
            Ok(ok_message(&cmd, "/tools", out, false))
        }

        "/history" => {
            let Some(cid) = conv_id else {
                return Ok(err_result(&cmd, "No active conversation."));
            };
            let limit = arg.parse::<usize>().ok().filter(|n| *n > 0).unwrap_or(12).min(50);
            let latest = store.latest_event_sequence(cid).unwrap_or(0);
            let after = (latest - limit as i64).max(0);
            let mut lines = Vec::new();
            if let Ok(nola_store::EventPage::Events(events)) = store.events_after(cid, after, limit) {
                for ev in events {
                    let text = ev
                        .payload
                        .get("text")
                        .or_else(|| ev.payload.get("content"))
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .replace('\n', " ");
                    let snippet: String = text.chars().take(80).collect();
                    lines.push(format!("#{} `{}` {}", ev.seq, ev.kind, snippet));
                }
            }
            if lines.is_empty() {
                lines.push("No events recorded in this conversation yet.".to_string());
            }
            Ok(ok_message(&cmd, "/history", lines.join("\n"), false))
        }

        "/diff" => {
            let ws = active_workspace_for_conversation(store, suite, conv_id);
            let status_out = Command::new("git")
                .args(["status", "--short"])
                .current_dir(&ws)
                .output();
            let mut diff_args = vec!["diff", "--stat"];
            if arg.contains("--staged") || arg.contains("--cached") {
                diff_args.push("--staged");
            }
            let diff_out = Command::new("git")
                .args(&diff_args)
                .current_dir(&ws)
                .output();
            match (status_out, diff_out) {
                (Ok(st), Ok(df)) if st.status.success() => {
                    let s1 = String::from_utf8_lossy(&st.stdout).trim().to_string();
                    let s2 = String::from_utf8_lossy(&df.stdout).trim().to_string();
                    let combined = match (s1.is_empty(), s2.is_empty()) {
                        (true, true) => "Working tree clean.".to_string(),
                        (false, true) => format!("```\n{s1}\n```"),
                        (true, false) => format!("```\n{s2}\n```"),
                        (false, false) => format!("```\n{s1}\n\n{s2}\n```"),
                    };
                    Ok(ok_message(&cmd, "/diff", combined, false))
                }
                _ => Ok(err_result(&cmd, format!("Not a Git repository: {}", ws.display()))),
            }
        }

        "/checkpoints" => {
            let Some(cid) = conv_id else {
                return Ok(err_result(&cmd, "No active conversation."));
            };
            let items = store
                .get_kv(&format!("workspace_checkpoints:{cid}"))
                .ok()
                .flatten()
                .and_then(|v| v.as_array().cloned())
                .unwrap_or_default();
            let out = if items.is_empty() {
                "No saved workspace checkpoints in this conversation.".to_string()
            } else {
                items
                    .iter()
                    .rev()
                    .take(15)
                    .map(|c| {
                        let id = c.get("id").and_then(Value::as_str).unwrap_or("?");
                        let label = c.get("label").and_then(Value::as_str).unwrap_or("checkpoint");
                        format!("• `{id}` — {label}")
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            };
            Ok(ok_message(&cmd, "/checkpoints", out, false))
        }

        _ => Ok(err_result(
            &cmd,
            loc.fmt(
                [
                    "Unknown command `{cmd}`. Type `/help` to list available commands.",
                    "未知指令 `{cmd}`，输入 `/help` 查看所有可用指令。",
                    "未知指令 `{cmd}`，輸入 `/help` 查看所有可用指令。",
                    "不明なコマンド `{cmd}` です。`/help` で一覧を確認できます。",
                    "알 수 없는 명령어 `{cmd}`입니다. `/help`를 입력해 목록을 확인하세요.",
                    "Unbekannter Befehl `{cmd}`. Tippe `/help` für alle Befehle.",
                    "Comando desconocido `{cmd}`. Escribe `/help` para ver la lista.",
                    "Commande inconnue `{cmd}`. Tapez `/help` pour voir la liste.",
                    "Неизвестная команда `{cmd}`. Введите `/help` для списка команд.",
                ],
                &[("{cmd}", &cmd)],
            ),
        )),
    }
}
