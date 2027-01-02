// SPDX-License-Identifier: AGPL-3.0-only
//! Runs the slash commands of `nola_types::commands` for every client and for
//! the terminal. A command that only a terminal has lives in `tui.rs`.

mod copy;

use crate::json_args::JsonValueExt;
use crate::runtime_state::{normalize_reasoning_effort, patch_control_ack, read_control};
use crate::tui::i18n::TuiLocale;
use nola_engine::load_session_plan;
use nola_modules::command_lists::{self as lists, Lists};
use nola_modules::ModulesSuite;
use nola_store::Store;
use nola_types::commands::{find_slash_command, slash_commands, Group, SlashCommand, APP, TERMINAL};
use nola_types::PermissionProfile;
use serde::Serialize;
use serde_json::{json, Value};

#[derive(Debug, Clone, Serialize)]
pub struct SlashCommandSpec {
    pub name: &'static str,
    /// Other names that work when typed.
    pub aliases: &'static [&'static str],
    pub usage: String,
    pub description: &'static str,
    pub accepts_argument: bool,
    pub allow_mid_run: bool,
    pub mid_run_scope: &'static str,
    pub requires_conversation: bool,
    pub category: &'static str,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub arguments: Vec<&'static str>,
}

/// How a command is written in one place, with its arguments.
pub(crate) fn written(command: &SlashCommand, place: u8, loc: TuiLocale) -> String {
    format!("{} {}", command.name, loc.pick(command.arguments(place))).trim_end().to_owned()
}

/// Every command of one place under its heading.
pub(crate) fn help_text(place: u8, loc: TuiLocale, running: bool) -> String {
    let mut out = String::new();
    for group in Group::ALL {
        let rows = slash_commands(place).filter(|c| c.group == group && (!running || c.during_reply.covers("")))
            .map(|c| format!("  {} — {}\n", written(c, place, loc), loc.pick(c.text))).collect::<String>();
        if !rows.is_empty() { out.push_str(&format!("\n{}\n{rows}", loc.pick(group.title()))); }
    }
    out.trim_end().to_owned()
}

fn resolve_locale(locale: Option<&str>) -> TuiLocale {
    match locale.map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => TuiLocale::from_lang_str(raw),
        None => TuiLocale::detect(),
    }
}

pub fn list_slash_commands(locale: Option<&str>, running: bool) -> Value {
    use nola_types::commands::Extent;
    let loc = resolve_locale(locale);
    let commands: Vec<SlashCommandSpec> = slash_commands(APP)
        .filter(|command| !running || command.during_reply.covers(""))
        .map(|command| SlashCommandSpec {
            name: command.name,
            aliases: command.aliases,
            usage: written(command, APP, loc),
            description: loc.pick(command.text),
            accepts_argument: command.takes_arguments(APP),
            allow_mid_run: command.during_reply.covers(""),
            mid_run_scope: match command.during_reply {
                Extent::Never => "never",
                Extent::Alone => "alone",
                Extent::Always => "always",
            },
            requires_conversation: command.needs_chat,
            category: command.group.id(),
            arguments: command.choices(APP),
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

pub(crate) fn is_side_question(args: &Value) -> bool { asks_for(args, "/btw") }

/// It waits for a model.
pub(crate) fn is_compaction(args: &Value) -> bool { asks_for(args, "/compact") }

fn asks_for(args: &Value, command: &str) -> bool {
    args.str_non_empty(&["input", "command", "text"])
        .and_then(parse_slash_input).is_some_and(|(cmd, _)| cmd == command)
}

fn parse_slash_input(input: &str) -> Option<(String, String)> {
    let trimmed = input.trim();
    if !trimmed.starts_with('/') || trimmed.starts_with("//") {
        return None;
    }
    let mut parts = trimmed.splitn(2, char::is_whitespace);
    let raw_cmd = parts.next()?.trim().to_ascii_lowercase();
    if raw_cmd.len() <= 1 || raw_cmd[1..].contains('/') {
        return None;
    }
    let arg = parts.next().map(str::trim).unwrap_or("").to_string();
    Some((raw_cmd, arg))
}

fn phase_label(loc: TuiLocale, phase: nola_engine::ConversationPhase) -> &'static str {
    use nola_engine::ConversationPhase;
    loc.pick(match phase {
        ConversationPhase::Idle => copy::IDLE,
        ConversationPhase::Running => copy::RUNNING,
        ConversationPhase::WaitingInteraction => lists::WAITING,
        ConversationPhase::Cancelling => lists::CANCELLING,
        ConversationPhase::Failed => lists::FAILED,
    })
}

/// A terminal scrolls, so it shows longer lists than a chat bubble.
pub(crate) fn list_style(place: u8, loc: TuiLocale) -> Lists {
    Lists { language: loc as usize, rows: if place == TERMINAL { 200 } else { 60 }, detail: 160 }
}

pub(crate) fn busy_text(loc: TuiLocale) -> &'static str { loc.pick(copy::BUSY) }

fn labeled(loc: TuiLocale, key: [&str; 14], value: &str) -> String { format!("{}  {value}", loc.pick(key)) }

/// How to write a command, and its fixed words.
pub(crate) fn usage_text(command: &SlashCommand, place: u8, loc: TuiLocale) -> String {
    let choices = command.choices(place);
    let mut text = labeled(loc, copy::USAGE, &written(command, place, loc));
    // The usage of the others already lists every word.
    if !choices.iter().all(|word| command.arguments(place)[0].contains(word)) {
        text.push('\n');
        text.push_str(&labeled(loc, copy::OPTIONS, &choices.join(" · ")));
    }
    text
}

/// The value of a setting now, and those it can take.
pub(crate) fn setting_text(command: &SlashCommand, place: u8, loc: TuiLocale, value: &str) -> String {
    let key = if command.name == "/thinking" { copy::REASONING } else { copy::PERMISSION };
    format!("{}\n{}", labeled(loc, key, value), labeled(loc, copy::OPTIONS, &command.choices(place).join(" · ")))
}

/// The saved plan of a conversation with its status and its steps.
pub(crate) fn plan_text(store: &Store, conversation: &str, loc: TuiLocale) -> String {
    let plan = load_session_plan(store, conversation);
    let Some(body) = plan.str_non_empty(&["content", "plan"]) else { return loc.pick(copy::NO_PLAN).to_owned() };
    let status = lists::status(plan.str_or(&["status"], "draft"), loc as usize);
    let mut text = format!("{}\n\n{}", labeled(loc, copy::STATUS, status), body.trim_end());
    let steps = nola_engine::planning::session_todo_items(&nola_engine::load_session_todos(store, conversation));
    if !steps.is_empty() { text.push('\n'); }
    for step in steps {
        let done = matches!(step.status.as_str(), "completed" | "done");
        text.push_str(&format!("\n{} {}", if done { "✓" } else { "○" }, step.title));
    }
    text
}

/// Approves the saved plan, or says why that is not possible.
pub(crate) fn approve_plan(store: &Store, conversation: &str, loc: TuiLocale) -> Result<Value, String> {
    if load_session_plan(store, conversation).str_non_empty(&["content", "plan"]).is_none() {
        return Err(loc.pick(copy::NO_PLAN).to_owned());
    }
    crate::runtime_state::change_plan(store, conversation, nola_engine::planning::PlanChange::Approve).map_err(|(_, message)| message)
}

/// Starts the work of an approved plan. A reply in progress goes on with it,
/// even when it is already writing its last words. Any other time the returned
/// message has to be sent.
pub(crate) fn start_approved_plan(store: &Store, conversation: &str, loc: TuiLocale) -> Option<&'static str> {
    let (runtime, prompt) = (crate::shared_conversation_runtime(), loc.pick(copy::PLAN_APPROVED));
    let taken = runtime.active_run_id(conversation).is_some_and(|run| {
        runtime.offer_guidance(store, conversation, &run, prompt) == nola_engine::runtime::GuidanceAdmission::Accepted
    });
    (!taken).then_some(prompt)
}

/// `list`, `search words` or only the words: what a memory command looks for.
fn memory_words(arg: &str) -> &str {
    if arg.eq_ignore_ascii_case("list") { "" } else { arg.strip_prefix("search ").unwrap_or(arg).trim() }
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

/// The `AGENTS.md` files in use, named from the workspace where possible.
pub(crate) fn project_instruction_line(loc: TuiLocale, workspace: &std::path::Path, separator: &str) -> Option<String> {
    let base = nola_tools::canonicalize_clean(workspace).unwrap_or_else(|_| workspace.to_path_buf());
    let names = nola_engine::project_instructions::find(workspace).iter()
        .map(|file| file.path.strip_prefix(&base).unwrap_or(&file.path).display().to_string())
        .collect::<Vec<_>>().join(", ");
    (!names.is_empty()).then(|| format!("{}{separator}{names}", loc.pick(copy::PROJECT_RULES)))
}

pub(crate) enum ReviewScope<'a> { Uncommitted, Base(&'a str), Commit(&'a str) }

/// The request that starts a review, for conversations and `nola review`.
pub(crate) fn review_prompt(loc: TuiLocale, scope: ReviewScope<'_>, focus: &str) -> String {
    let scope = match scope {
        ReviewScope::Uncommitted => loc.pick(copy::REVIEW_UNCOMMITTED).to_owned(),
        ReviewScope::Base(name) => loc.pick(copy::REVIEW_BASE).replace("{0}", name),
        ReviewScope::Commit(id) => loc.pick(copy::REVIEW_COMMIT).replace("{0}", id),
    };
    let prompt = loc.pick(copy::REVIEW).replace("{0}", &scope);
    if focus.is_empty() { prompt } else { format!("{prompt}\n\n{}\n{focus}", loc.pick(copy::REVIEW_FOCUS)) }
}

/// `base main`, `commit 1a2b3c` and any text after them, or only the text.
fn typed_review_prompt(loc: TuiLocale, arg: &str) -> Option<String> {
    let (word, rest) = arg.split_once(char::is_whitespace).unwrap_or((arg, ""));
    let (name, focus) = rest.trim().split_once(char::is_whitespace).unwrap_or((rest.trim(), ""));
    Some(match word {
        "base" | "commit" if name.is_empty() => return None,
        "base" => review_prompt(loc, ReviewScope::Base(name), focus.trim()),
        "commit" => review_prompt(loc, ReviewScope::Commit(name), focus.trim()),
        _ => review_prompt(loc, ReviewScope::Uncommitted, arg),
    })
}

pub(crate) fn checked_effort(input: &str) -> Option<Option<String>> {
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
    execute_in(APP, store, suite, conversation_id, input, locale)
}

pub(crate) fn execute_in(
    place: u8,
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

    let Some((typed, arg)) = parse_slash_input(trimmed) else {
        return Ok(err_result("", loc.pick(copy::INVALID)));
    };
    let Some(def) = find_slash_command(&typed, place) else {
        return Ok(err_result(&typed, loc.pick(copy::INVALID)));
    };
    let cmd = def.name;

    let canonical = conversation_id.map(str::trim).filter(|s| !s.is_empty())
        .map(|id| crate::runtime_state::resolve_canonical_session_id(store, id));
    let conv_id = canonical.as_deref();
    let rt = crate::shared_conversation_runtime();
    let storage = |_: nola_store::StoreError| ("storage_error", loc.pick(copy::READ_ERROR).to_owned());
    let workspace = || match conv_id {
        Some(cid) => crate::turn_context::session_workspace(store, cid, &suite.workspace_root),
        None => crate::turn_context::checked_workspace(&suite.workspace_root),
    };
    let no_workspace = || err_result(cmd, loc.pick(copy::NO_WORKSPACE));
    let no_conversation = || err_result(cmd, loc.pick(copy::SELECT_CONVERSATION));
    let limits = || nola_store::conversation_access::bot_capabilities(store, conv_id.unwrap_or_default()).map_err(storage);
    let control = |cid: &str| store.with_read_snapshot(|view| read_control(view, cid)).map_err(storage);
    let field = |key: [&str; 14], value: &str| labeled(loc, key, value);
    let toggle = |on| loc.pick(if on { lists::ON } else { lists::OFF });
    let message = |mut text: String, changed: bool| {
        if text.len() > lists::MAX_BYTES {
            let mut end = lists::MAX_BYTES;
            while !text.is_char_boundary(end) { end -= 1; }
            text.truncate(end);
            text.push('\n');
            text.push_str(loc.pick(lists::TRUNCATED));
        }
        ok_message(cmd, cmd, text, changed)
    };
    let list = list_style(place, loc);
    let usage = || err_result(cmd, usage_text(def, place, loc));
    if !def.takes_arguments(place) && !arg.is_empty() { return Ok(usage()); }
    // A terminal has a folder before its chat is stored.
    let has_folder = place == TERMINAL && def.group == Group::Project;
    if conv_id.is_none() && def.needs_chat && !has_folder {
        return Ok(err_result(cmd, loc.pick(copy::SELECT_CONVERSATION)));
    }
    let active_run = conv_id.and_then(|cid| rt.active_run_id(cid));
    if !def.during_reply.covers(&arg) {
        if let Some(cid) = conv_id {
            if active_run.is_some() || rt.is_conversation_active(cid) || crate::daemon::foreground_run(store, cid)?.is_some() {
                return Ok(err_result(cmd, loc.pick(copy::BUSY)));
            }
        }
    }

    match cmd {
        "/help" => {
            let head = loc.pick([
                "Use //text to send a message that starts with a slash.",
                "要发送以斜杠开头的文字，请输入 //文字。",
                "要傳送以斜線開頭的文字，請輸入 //文字。",
                "スラッシュで始まる文を送るには //テキスト と入力します。",
                "슬래시로 시작하는 글을 보내려면 //텍스트 를 입력하세요.",
                "Mit //Text sendest du Text, der mit einem Schrägstrich beginnt.",
                "Usa //texto para enviar texto que empieza con una barra.",
                "Utilisez //texte pour envoyer un texte commençant par une barre oblique.",
                "Чтобы отправить текст с косой чертой в начале, введите //текст.", "Use //text para enviar uma mensagem que começa com uma barra.", "استخدم //text لإرسال رسالة تبدأ بشرطة مائلة.", "Usa //text per inviare un messaggio che inizia con una barra.", "स्लैश से शुरू होने वाला संदेश भेजने के लिए //text का उपयोग करें।", "Gunakan //text untuk mengirim pesan yang diawali garis miring.",
            ]);
            Ok(ok_message(cmd, "/help", format!("{}\n\n{head}", help_text(place, loc, active_run.is_some())), false))
        }

        "/new" => Ok(ok_action(cmd, "new_conversation", None, None, None, false)),

        "/search" => Ok(ok_action(
            cmd,
            "open_search",
            (!arg.is_empty()).then_some(arg.as_str()),
            None,
            None,
            false,
        )),

        "/resources" => Ok(ok_action(cmd, "open_resources", None, None, None, false)),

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
                        "Сигнал остановки отправлен текущему ходу.", "Sinal de parada enviado ao turno ativo.", "تم إرسال إشارة الإيقاف إلى الدور النشط.", "Segnale di arresto inviato al turno attivo.", "सक्रिय टर्न को रोकने का सिग्नल भेजा गया।", "Sinyal berhenti dikirim ke giliran aktif.",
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
                        "В этом диалоге нет активного выполнения.", "Nenhum turno ativo em execução nesta conversa.", "لا يوجد دور نشط قيد التشغيل في هذه المحادثة.", "Nessun turno attivo in esecuzione in questa conversazione.", "इस बातचीत में कोई सक्रिय टर्न नहीं चल रहा है।", "Tidak ada giliran aktif yang berjalan dalam percakapan ini.",
                    ])
                };
                Ok(ok_action(cmd, "stop", None, None, Some(msg.to_string()), false))
            } else {
                Ok(ok_action(cmd, "stop", None, None, None, false))
            }
        }

        "/now" => {
            // A bare command has no queue item identity. Clients that display a
            // queue must steer its observed head by item ID and expected run ID.
            if arg.is_empty() { return Ok(usage()); }
            if let (Some(cid), Some(id)) = (conv_id, active_run.as_deref()) {
                rt.request_cancel_run(cid, id);
            }
            Ok(ok_action(cmd, "steer_now", None, Some(arg.as_str()), None, false))
        }

        "/guide" => {
            if arg.is_empty() { return Ok(usage()); }
            if let Some(cid) = conv_id {
                if let Some(id) = active_run.as_deref() {
                    return Ok(guide_run(store, cid, id, &arg, loc));
                }
                if rt.is_conversation_active(cid) || crate::daemon::foreground_run(store, cid)?.is_some() {
                    return Ok(err_result(cmd, loc.pick(copy::GUIDE_CLOSED)));
                }
            }
            Ok(ok_prompt(cmd, arg, false))
        }

        "/continue" => {
            let prompt = if arg.is_empty() {
                loc.pick(copy::CONTINUE).to_string()
            } else {
                format!("{}\n\n{arg}", loc.pick(copy::CONTINUE_WITH))
            };
            Ok(ok_prompt(cmd, prompt, false))
        }

        "/review" | "/init" => {
            if workspace().is_err() { return Ok(no_workspace()); }
            let prompt = if cmd == "/init" {
                loc.pick(copy::INIT).to_owned()
            } else if let Some(prompt) = typed_review_prompt(loc, &arg) {
                prompt
            } else {
                return Ok(usage());
            };
            Ok(ok_prompt(cmd, prompt, false))
        }

        "/fork" => {
            let Some(cid) = conv_id else { return Ok(no_conversation()) };
            let copy = crate::daemon::fork_conversation(store, cid, None, &arg)?;
            let output = loc.pick(copy::FORKED).replace("{0}", &copy.title);
            Ok(ok_action(cmd, "open_conversation", Some(&copy.id), None, Some(output), false))
        }

        "/rename" => {
            if arg.is_empty() { return Ok(usage()); }
            let saved = crate::daemon::dispatch_command(store, suite, "rename_conversation", &json!({"conversation_id": conv_id, "title": arg}))?;
            Ok(message(loc.pick(copy::RENAMED).replace("{0}", saved.str_or(&["title"], &arg)), true))
        }

        "/archive" => {
            crate::daemon::dispatch_command(store, suite, "patch_conversation_configuration", &json!({"conversation_id": conv_id, "isArchived": true}))?;
            Ok(message(loc.pick(copy::ARCHIVED).to_owned(), true))
        }

        "/status" => {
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
                lines.push(field(copy::CONVERSATION, loc.pick(nola_engine::conversation_title::NEW_CONVERSATION)));
            }
            match workspace() {
                Ok(path) => {
                    lines.push(field(copy::WORKSPACE, &path.to_string_lossy()));
                    lines.extend(project_instruction_line(loc, &path, "  "));
                }
                Err(_) => lines.push(loc.pick(copy::NO_WORKSPACE).into()),
            }
            Ok(message(lines.join("\n"), false))
        }

        "/compact" => {
            let Some(cid) = conv_id else { return Ok(no_conversation()) };
            let result = match crate::turn_context::compact_now(store, cid) {
                Ok(value) => value,
                Err(("active_run_in_progress", _)) => return Ok(err_result(cmd, busy_text(loc))),
                Err(_) => return Ok(err_result(cmd, loc.pick(copy::COMPACT_FAILED))),
            };
            if result["compacted"] != true {
                return Ok(message(loc.pick(copy::NOT_COMPACTED).to_owned(), false));
            }
            let summary = result.str_non_empty(&["summary", "message"]).unwrap_or(loc.pick(copy::COMPACTED));
            Ok(message(summary.to_owned(), true))
        }

        "/thinking" => {
            let Some(cid) = conv_id else { return Ok(no_conversation()) };
            if arg.is_empty() {
                let ctrl = control(cid)?;
                let value = ctrl.reasoning_effort.as_deref().unwrap_or("auto");
                return Ok(message(setting_text(def, place, loc, value), false));
            }
            let Some(effort) = checked_effort(&arg) else { return Ok(usage()) };
            patch_control_ack(store, &rt, cid, &json!({"reasoning_effort": effort}))?;
            Ok(message(field(copy::REASONING, effort.as_deref().unwrap_or("auto")), true))
        }

        "/permissions" => {
            if arg.is_empty() {
                let output = match conv_id {
                    Some(cid) => Some(setting_text(def, place, loc, &control(cid)?.permission_profile)),
                    None => None,
                };
                return Ok(ok_action(cmd, "open_permissions", None, None, output, false));
            }
            let Some(cid) = conv_id else { return Ok(no_conversation()) };
            let Ok(profile) = PermissionProfile::parse_strict(&arg) else { return Ok(usage()) };
            patch_control_ack(store, &rt, cid, &json!({"permission_profile": profile.as_str()}))?;
            Ok(message(field(copy::PERMISSION, profile.as_str()), true))
        }

        "/plan" => {
            let Some(cid) = conv_id else {
                return Ok(ok_action(cmd, "toggle_plan", (!arg.is_empty()).then_some(arg.as_str()), None, None, false));
            };
            let next = match arg.to_ascii_lowercase().as_str() {
                "" => !control(cid)?.plan_mode,
                "on" | "true" | "enable" => true,
                "off" | "false" | "disable" => false,
                "show" => return Ok(message(plan_text(store, cid, loc), false)),
                "approve" => {
                    if let Err(message) = approve_plan(store, cid, loc) { return Ok(err_result(cmd, message)); }
                    return Ok(match start_approved_plan(store, cid, loc) {
                        Some(prompt) => ok_prompt(cmd, prompt, true),
                        None => message(field(copy::PLAN, loc.pick(lists::APPROVED)), true),
                    });
                }
                _ => {
                    patch_control_ack(store, &rt, cid, &json!({ "plan_mode": true }))?;
                    return Ok(ok_prompt(cmd, arg, true));
                }
            };
            patch_control_ack(store, &rt, cid, &json!({ "plan_mode": next }))?;
            Ok(message(field(copy::PLAN, toggle(next)), true))
        }

        "/model" => {
            if arg.is_empty() {
                return Ok(ok_action(cmd, "open_model_picker", None, None, None, false));
            }
            let Some(cid) = conv_id else {
                return Ok(ok_action(cmd, "open_model_picker", Some(arg.as_str()), None, None, false));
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
            if arg.is_empty() {
                let chosen = match conv_id {
                    Some(cid) => control(cid)?.draft_experts.iter()
                        .filter_map(|v| v.str_non_empty(&["name", "id", "agent_id"]).or_else(|| v.as_str()))
                        .map(|name| format!("@{}", lists::single_line(name, 96))).collect::<Vec<_>>().join(", "),
                    None => String::new(),
                };
                let experts = suite.list_records::<Value>("expert_peer").map_err(storage)?;
                let rows = experts.iter().filter(|e| nola_engine::subagents::is_callable_expert_record(e))
                    .map(|e| list.row(e.str_or(&["id"], ""), e.str_or(&["name", "id"], ""), e.str_or(&["description", "role"], "")));
                let chosen = if chosen.is_empty() { loc.pick(copy::NO_SELECTION) } else { &chosen };
                let output = format!("{}\n\n{}", field(copy::EXPERTS, chosen), list.show(rows, copy::NO_EXPERTS));
                return Ok(ok_action(cmd, "open_experts", None, None, Some(output), false));
            }
            let Some(cid) = conv_id else {
                return Ok(ok_action(cmd, "open_experts", Some(&arg), None, None, false));
            };
            if arg.eq_ignore_ascii_case("clear") || arg.eq_ignore_ascii_case("none") {
                patch_control_ack(store, &rt, cid, &json!({ "draft_experts": [] }))?;
                return Ok(message(field(copy::EXPERTS, loc.pick(copy::NO_SELECTION)), true));
            }
            let (expert, raw) = match nola_engine::subagents::find_callable_expert(store, &arg) {
                Ok(Some(found)) => found,
                Ok(None) => return Ok(err_result(cmd, loc.pick(copy::NO_EXPERT))),
                Err(_) => return Ok(err_result(cmd, loc.pick(copy::AMBIGUOUS_EXPERT))),
            };
            let mut draft = json!({"id": expert.id, "name": expert.name, "role": expert.role});
            if let Some(revision) = raw["revision"].as_u64() { draft["revision"] = json!(revision); }
            patch_control_ack(store, &rt, cid, &json!({ "draft_experts": [draft] }))?;
            Ok(message(field(copy::EXPERTS, &format!("@{}", expert.name)), true))
        }

        "/tasks" => {
            let Some(cid) = conv_id else { return Ok(no_conversation()) };
            let tasks = crate::runtime_state::try_load_conversation_background_tasks(store, cid, Some(loc)).map_err(storage)?;
            let rows = tasks.iter().map(|t| list.row(&t.id, &t.title, t.view.as_ref().and_then(|view| view["status"].as_str()).unwrap_or_else(|| lists::status(&t.status, loc as usize))));
            Ok(message(list.show(rows, copy::NO_TASKS), false))
        }

        "/goal" => {
            let output = list.goals(suite).map_err(storage)?;
            Ok(ok_action(cmd, "open_goal", (!arg.is_empty()).then_some(arg.as_str()), None, Some(output), false))
        }

        "/rooms" => {
            let rooms = suite.list_records::<Value>("agent_room").map_err(storage)?;
            let rows = rooms.iter().filter(|v| v["deleted_at_ms"].is_null())
                .map(|v| list.row(v.str_or(&["id"], ""), v.str_or(&["title", "name", "id"], ""), ""));
            Ok(message(list.show(rows, copy::NO_ROOMS), false))
        }

        "/sources" => {
            let sources = crate::web_api::conversation_data_source_catalog(store, conv_id).map_err(storage)?;
            let rows = sources.iter().map(|v| {
                let state = if conv_id.is_some() || v["blocked"] == true || v["enabled"] == true {
                    toggle(v["enabled"] == true && v["validation_ready"] == true)
                } else {
                    loc.pick(copy::MANUAL)
                };
                list.row(v.str_or(&["id"], ""), v.str_or(&["name", "id"], ""), state)
            });
            Ok(message(list.show(rows, copy::NO_SOURCES), false))
        }

        "/mcp" => {
            let Ok(path) = workspace() else { return Ok(no_workspace()) };
            Ok(message(list.mcp(store, &path, &limits()?).map_err(storage)?, false))
        }

        "/memory" => {
            let (word, typed) = arg.split_once(char::is_whitespace).unwrap_or((&arg, ""));
            if word != "save" {
                return Ok(message(list.memory(store, memory_words(&arg)).map_err(storage)?, false));
            }
            // `title | text`. Without a bar, the text also gives the title.
            let typed = typed.trim();
            let (title, content) = typed.split_once('|').map_or_else(
                || (lists::single_line(typed, 48), typed), |(title, content)| (title.trim().to_owned(), content.trim()),
            );
            if title.is_empty() || content.is_empty() { return Ok(usage()); }
            let Ok(path) = workspace() else { return Ok(no_workspace()) };
            let draft = json!({
                "title": title, "content": content, "kind": "fact", "source": "user",
                "scope": nola_modules::MemoryScope::Workspace(path.display().to_string()).as_string(),
                "provenance": {"session_id": conv_id},
            });
            let (saved, _) = crate::memory_control::edit(store, "create", &draft, &Value::Null, None)?;
            Ok(message(loc.pick(copy::SAVED_MEMORY).replace("{0}", &saved.title), true))
        }

        "/skills" => {
            let Ok(path) = workspace() else { return Ok(no_workspace()) };
            Ok(message(list.skills(store, &path, suite.user_home.as_deref(), &limits()?).map_err(storage)?, false))
        }

        "/tools" => {
            let Ok(path) = workspace() else { return Ok(no_workspace()) };
            let scoped = std::sync::Arc::new(ModulesSuite::new(store.clone(), path, suite.user_home.clone()));
            Ok(message(list.tools(&scoped.tool_registry().search_specs(&arg)), false))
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

        "/diff" => {
            if !matches!(arg.as_str(), "" | "--staged" | "--cached") { return Ok(usage()); }
            let Ok(path) = workspace() else { return Ok(no_workspace()) };
            match crate::web_api::workspace_diff_summary(&path, !arg.is_empty()) {
                Ok((mut text, truncated)) => {
                    if text.is_empty() { text.push_str(loc.pick(copy::CLEAN)); }
                    if truncated {
                        text.push('\n');
                        text.push_str(loc.pick(lists::TRUNCATED));
                    }
                    Ok(message(text, false))
                }
                Err(_) => Ok(err_result(cmd, loc.pick(if crate::web_api::workspace_is_git_repository(&path) { copy::GIT_ERROR } else { copy::NOT_GIT }))),
            }
        }

        "/checkpoints" => {
            let Ok(path) = workspace() else { return Ok(no_workspace()) };
            if !arg.is_empty() && arg != "list" {
                let (id, files) = nola_tools::CheckpointManager::default().create(&path, &arg)
                    .map_err(|error| ("checkpoint_not_saved", error))?;
                return Ok(message(loc.pick(copy::SAVED_CHECKPOINT).replace("{0}", &id).replace("{1}", &files.to_string()), false));
            }
            let items = crate::web_api::list_workspace_checkpoints(suite, &path)
                .map_err(|_| ("storage_error", loc.pick(copy::READ_ERROR).to_owned()))?;
            let rows = items.iter().rev().map(|c| list.row(
                c.str_or(&["id"], ""), c.str_non_empty(&["label", "title"]).unwrap_or(loc.pick(copy::CHECKPOINT)), "",
            ));
            Ok(message(list.show(rows, copy::NO_CHECKPOINTS), false))
        }

        _ => Ok(err_result(cmd, loc.pick(copy::INVALID))),
    }
}
