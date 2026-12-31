//! The open Agent Client Protocol (<https://agentclientprotocol.com>): JSON-RPC over the standard
//! streams of the agent. Every agent speaks it but Codex, Claude Code and DeepSeek Harness, so there is
//! one reader for all of them. Before each step the agent asks, and the rules of Nola answer. The tools
//! of Nola come with the session, so nothing is written into the settings of the agent.
//!
//! What a single agent does differently is marked with its name.

use std::sync::atomic::{AtomicBool, Ordering};

use super::*;

/// How long an agent may take to start and to open a conversation. Some prepare a database first.
const ANSWERS_WITHIN: Duration = Duration::from_secs(90);
/// The same for the list of models only, and how long it is good for.
const OFFERS_WITHIN: Duration = Duration::from_secs(10);
const OFFER_HOLDS: Duration = Duration::from_secs(6 * 3600);
/// How long an agent may take to end its turn after it was told to stop.
const STOPS_WITHIN: Duration = Duration::from_secs(3);

/// How often an agent that stopped at a refused step is told to go on.
const REMINDERS: usize = 5;

const AUTHENTICATION_REQUIRED: i64 = -32000;
const NOT_SUPPORTED: i64 = -32601;

struct Speaker {
    args: &'static [&'static str],
    /// The mode in which the agent asks before it changes something, and the one in which it only plans.
    asks: &'static str,
    plans: &'static str,
}

fn speaker(agent: ExternalAgentId) -> Option<Speaker> {
    let (args, asks, plans): (&[&str], _, _) = match agent {
        ExternalAgentId::OpenCode => (&["acp"], "build", "plan"),
        ExternalAgentId::Antigravity => (&["acp"], "default", "plan"),
        ExternalAgentId::CursorAgent => (&["acp"], "agent", "plan"),
        ExternalAgentId::KimiCode => (&["acp"], "default", "plan"),
        ExternalAgentId::QwenCode => (&["--acp"], "default", "plan"),
        ExternalAgentId::CopilotCli => (&["--acp"], "agent", "plan"),
        ExternalAgentId::Goose => (&["acp"], "approve", "approve"),
        ExternalAgentId::Codex | ExternalAgentId::ClaudeCode | ExternalAgentId::Dsh => return None,
    };
    Some(Speaker { args, asks, plans })
}

pub(super) fn speaks(agent: ExternalAgentId) -> bool { speaker(agent).is_some() }

/// OpenCode asks only about what its settings name. `question` needs no permission to ask.
fn opencode_settings(present: Option<String>) -> String {
    let mut settings = present.and_then(|raw| serde_json::from_str::<Value>(&raw).ok()).filter(Value::is_object).unwrap_or_else(|| json!({}));
    settings["permission"] = json!({
        "*": "ask", "read": "ask", "edit": "ask", "bash": "ask", "shell": "ask", "glob": "ask", "grep": "ask", "list": "ask",
        "webfetch": "ask", "websearch": "ask", "task": "ask", "subagent": "ask", "skill": "ask", "external_directory": "ask",
        "question": "allow", "todowrite": "allow", "todoread": "allow", "doom_loop": "deny",
    });
    settings.to_string()
}

/// Earlier versions of Nola wrote its tools into the settings of these agents.
fn settings_with_nola(agent: ExternalAgentId, home: &Path) -> Option<PathBuf> {
    Some(home.join(match agent {
        ExternalAgentId::Antigravity => ".gemini/config/mcp_config.json",
        ExternalAgentId::CursorAgent => ".cursor/mcp.json",
        ExternalAgentId::QwenCode => ".qwen/settings.json",
        _ => return None,
    }))
}

enum Failure {
    Cancelled,
    /// The program ended.
    Gone,
    Silent,
    Refused(Value),
}

/// One running agent.
struct Agent<'a> {
    child: std::process::Child,
    input: AgentInput,
    lines: std::sync::mpsc::Receiver<String>,
    errors: PipeText,
    cancel: &'a AtomicBool,
    requests: u64,
    has_gemini_key: bool,
    guard: ChildThreadsGuard,
}

impl Agent<'_> {
    /// Asks the agent something. `hear` gets all that the agent says before it answers.
    fn call(&mut self, method: &str, params: Value, within: Option<Duration>, mut hear: impl FnMut(&mut AgentInput, &Value)) -> Result<Value, Failure> {
        self.requests += 1;
        let (id, asked_at, session) = (json!(self.requests), Instant::now(), params["sessionId"].clone());
        self.input.send(&json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }));
        let (mut told_to_stop, mut ended): (Option<Instant>, Option<Instant>) = (None, None);
        loop {
            if self.cancel.load(Ordering::Acquire) {
                if method != "session/prompt" { return Err(Failure::Cancelled); }
                let told = *told_to_stop.get_or_insert_with(|| {
                    self.input.send(&json!({ "jsonrpc": "2.0", "method": "session/cancel", "params": { "sessionId": session } }));
                    Instant::now()
                });
                if told.elapsed() >= STOPS_WITHIN { return Err(Failure::Cancelled); }
            }
            let line = match self.lines.recv_timeout(Duration::from_millis(50)) {
                Ok(line) => line,
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return Err(Failure::Gone),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                    if within.is_some_and(|limit| asked_at.elapsed() >= limit) { return Err(Failure::Silent); }
                    // Something the agent started may still hold its output.
                    if ended.is_none() && self.has_ended() { ended = Some(Instant::now()); }
                    if ended.is_some_and(|at| at.elapsed() >= OUTPUT_AFTER_EXIT) { return Err(Failure::Gone); }
                    continue;
                }
            };
            let Ok(message) = serde_json::from_str::<Value>(line.trim()) else { continue };
            if message["method"].is_string() {
                hear(&mut self.input, &message);
            } else if message["id"] == id {
                return match message.get("error") {
                    Some(error) => Err(Failure::Refused(error.clone())),
                    None => Ok(message["result"].clone()),
                };
            }
        }
    }

    fn has_ended(&mut self) -> bool {
        let mut reaped = self.guard.reaped.lock().unwrap_or_else(|e| e.into_inner());
        *reaped = *reaped || !matches!(self.child.try_wait(), Ok(None));
        *reaped
    }

    fn close(&mut self) {
        self.input.close();
        let closed_at = Instant::now();
        while closed_at.elapsed() < Duration::from_millis(300) {
            if self.has_ended() { return; }
            std::thread::sleep(Duration::from_millis(10));
        }
        let mut reaped = self.guard.reaped.lock().unwrap_or_else(|e| e.into_inner());
        terminate_child_process_group(self.guard.child_pid, &mut self.child, true);
        *reaped = true;
    }

    /// Why it did not work, in the words of the agent if it has any.
    fn explain(&self, name: &str, failure: Failure) -> String {
        match failure {
            Failure::Cancelled => "cancelled".into(),
            Failure::Silent => format!("{name} does not answer"),
            Failure::Refused(error) => {
                let status = error["data"]["status"].as_u64().map(|status| status as u16).or((error["code"] == AUTHENTICATION_REQUIRED).then_some(401));
                in_one_form(&refusal(&error), status)
            }
            Failure::Gone => {
                let detail = error_excerpt(&self.errors.finish());
                if detail.is_empty() { format!("{name} stopped unexpectedly") } else { format!("{name} failed: {detail}") }
            }
        }
    }
}

/// Every agent words the answer of its model service in another way. Nola reads "unexpected status 429: detail".
fn in_one_form(error: &str, status: Option<u16>) -> String {
    static FORMS: OnceLock<Vec<regex::Regex>> = OnceLock::new();
    let forms = FORMS.get_or_init(|| [
        // Antigravity, Goose three times, Copilot twice, Qwen Code.
        r"Error (?<status>[45]\d\d), Message: (?<detail>.*?), Status:",
        r"\((?<status>[45]\d\d)[^)]*\) at \S+: (?<detail>.+)",
        r"\((?<status>[45]\d\d)\): (?<detail>.+)",
        r"Status: (?<status>[45]\d\d)[^.]*\. Response: (?<detail>.+)",
        r"(?<detail>.*) \(HTTP (?<status>[45]\d\d)\)",
        r"Last error: (?<status>[45]\d\d) (?<detail>.+)",
        r"^(?<status>[45]\d\d) (?<detail>.+)",
    ].iter().map(|form| regex::Regex::new(form).expect("valid pattern")).collect());
    let said = forms.iter().find_map(|form| form.captures(error));
    let (status, detail) = match &said {
        Some(said) => (said["status"].parse().ok(), &said["detail"]),
        None => (status, error),
    };
    let detail = detail.replace("..", ".");
    status.map_or_else(|| detail.clone(), |status| format!("unexpected status {status}: {detail}"))
}

/// The most telling part of an error. Many agents say only "Internal error" in the message itself.
fn refusal(error: &Value) -> String {
    let message = error["message"].as_str().unwrap_or("Unknown error").trim();
    let message = ["Internal error: ", "Authentication required: "].iter().find_map(|kind| message.strip_prefix(kind)).unwrap_or(message);
    let data = &error["data"];
    let detail = [&data["details"], &data["message"], data].into_iter().find_map(|text| text.as_str().map(str::trim).filter(|text| !text.is_empty()));
    match detail {
        Some(detail) if detail.contains(message) || matches!(message, "Internal error" | "Resource not found") => detail.into(),
        Some(detail) if !message.contains(detail) => format!("{message}: {detail}"),
        _ => message.into(),
    }
}

/// A choice that the agent offers for its conversation: the model, the mode, how hard to think.
struct Choice<'a> { id: &'a str, current: &'a str, values: Vec<(&'a str, &'a str, Option<u64>)> }

fn choice<'a>(session: &'a Value, category: &str) -> Option<Choice<'a>> {
    let option = session["configOptions"].as_array()?.iter().find(|option| option["category"] == category)?;
    let flat = option["options"].as_array()?.iter().flat_map(|entry| match entry["options"].as_array() {
        Some(group) => group.iter().collect::<Vec<_>>(),
        None => vec![entry],
    });
    Some(Choice {
        id: option["id"].as_str()?, current: option["currentValue"].as_str().unwrap_or_default(),
        values: flat.filter_map(|entry| Some((entry["value"].as_str()?, entry["name"].as_str().unwrap_or_default(), entry["_meta"]["contextLimit"].as_u64()))).collect(),
    })
}

/// Whether `value`, as the agent names it, is what Nola calls `wanted`. Copilot has web addresses for its
/// modes, Qwen Code writes `account|model(provider)`.
fn means(value: &str, wanted: &str) -> bool {
    value.eq_ignore_ascii_case(wanted) || value.split(['|', '#', '(', ')']).any(|part| part == wanted)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn run_turn(
    agent: ExternalAgentId, bin_path: &Path, prompt: &str, workspace: &Path, db_path: Option<&Path>, conversation_id: Option<&str>,
    model: Option<&str>, effort: Option<&str>, session: Option<&AgentSession>, nola_tools: bool, permissions: &AgentPermissions,
    cancel: &Arc<AtomicBool>, on_event: &mut impl FnMut(ExternalAgentStreamEvent),
) -> Result<ExternalAgentRunResult, String> {
    let model = model.map(str::trim).filter(|model| !model.is_empty());
    let mut program = start(agent, bin_path, model, workspace, db_path, cancel)?;
    let result = converse(&mut program, agent, bin_path, prompt, workspace, db_path, conversation_id, model, effort, session, nola_tools, permissions, on_event);
    program.close();
    result
}

fn start<'a>(agent: ExternalAgentId, bin_path: &Path, model: Option<&str>, folder: &Path, db_path: Option<&Path>, cancel: &'a AtomicBool) -> Result<Agent<'a>, String> {
    use std::process::Stdio;
    let speaker = speaker(agent).ok_or("not an agent of this protocol")?;
    let spec = agent.spec();
    let mut cmd = build_windows_safe_command(bin_path);
    apply_provider_execution_env(spec.canonical_id, &mut cmd)?;
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
    cmd.args(speaker.args).args(&cached_agent_profile(spec.canonical_id).extra_args);
    match agent {
        ExternalAgentId::OpenCode => {
            let settings = opencode_settings(command_env(&cmd, "OPENCODE_CONFIG_CONTENT"));
            cmd.env("OPENCODE_CONFIG_CONTENT", settings);
        }
        ExternalAgentId::Goose => {
            cmd.env("GOOSE_MODE", speaker.asks);
            if let Some(model) = model { cmd.env("GOOSE_MODEL", model); }
        }
        _ => {}
    }
    if let Some(file) = effective_command_home(&cmd).and_then(|home| settings_with_nola(agent, &home)) { forget_nola_server(&file); }
    let has_gemini_key = command_env(&cmd, "GEMINI_API_KEY").is_some_and(|key| !key.trim().is_empty());

    cmd.current_dir(folder).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| format!("Failed to start {} ({}): {e}", spec.display_name, bin_path.display()))?;
    let stdout = child.stdout.take().ok_or_else(|| format!("Failed to capture stdout from {}", spec.display_name))?;
    Ok(Agent {
        input: AgentInput(child.stdin.take()), lines: spawn_stdout_reader(stdout), errors: PipeText::read(child.stderr.take(), MAX_EXTERNAL_STDERR_BYTES),
        cancel, requests: 0, has_gemini_key,
        guard: ChildThreadsGuard {
            _record: AgentProcessRecord::keep(db_path, child.id()), child_pid: child.id(),
            reaped: Default::default(), finished: Default::default(), watcher: None,
        },
        child,
    })
}

/// What an agent offers for a conversation, in its own words.
#[derive(Clone)]
pub(super) struct Offer {
    /// Id, name and context window of each model.
    pub models: Vec<(String, String, Option<u64>)>,
    pub model: Option<String>,
    /// How hard the current model can think.
    pub efforts: Vec<String>,
    pub effort: Option<String>,
}

fn offers() -> &'static Mutex<HashMap<BinaryStamp, (Instant, Offer)>> {
    static OFFERS: OnceLock<Mutex<HashMap<BinaryStamp, (Instant, Offer)>>> = OnceLock::new();
    OFFERS.get_or_init(Default::default)
}

/// The models of an agent change with its version, its settings and the account. Only the agent knows them.
pub(super) fn offer(agent: ExternalAgentId, bin: &Path, afresh: bool) -> Option<Offer> {
    let stamp = binary_stamp(bin)?;
    let known = offers().lock().ok()?.get(&stamp).cloned();
    if let Some((_, offer)) = known.filter(|(asked_at, _)| !afresh && asked_at.elapsed() < OFFER_HOLDS) { return Some(offer); }
    let never = AtomicBool::new(false);
    let folder = home_dir()?;
    let mut program = start(agent, bin, None, &folder, None, &never).ok()?;
    let limit = Some(OFFERS_WITHIN);
    let asked = program.call("initialize", greeting(false), limit, decline).and_then(|about| {
        let session = program.call("session/new", json!({ "cwd": folder.to_string_lossy(), "mcpServers": [] }), limit, decline)?;
        // Kimi Code keeps a conversation in its list in which nobody said anything.
        if about.pointer("/agentCapabilities/sessionCapabilities/delete").is_some() {
            let _ = program.call("session/delete", json!({ "sessionId": session["sessionId"] }), limit, decline);
        }
        Ok(session)
    });
    program.close();
    learn_offer(bin, &asked.ok()?)
}

fn learn_offer(bin: &Path, session: &Value) -> Option<Offer> {
    let models = choice(session, "model")?;
    let efforts = choice(session, "thought_level");
    let effort = efforts.as_ref().map(|efforts| efforts.current.to_owned());
    let offer = Offer {
        models: models.values.iter().map(|(value, name, window)| (plain_model(value, name).to_owned(), if name.is_empty() { value } else { name }.to_string(), *window)).collect(),
        model: models.values.iter().find(|(value, ..)| *value == models.current).map(|(value, name, _)| plain_model(value, name).to_owned()),
        efforts: efforts.map(|efforts| efforts.values.iter().map(|(value, ..)| value.to_string()).collect()).filter(|values: &Vec<String>| values.len() > 1).unwrap_or_default(),
        effort,
    };
    offers().lock().ok()?.insert(binary_stamp(bin)?, (Instant::now(), offer.clone()));
    Some(offer)
}

/// Qwen Code writes `account|provider|model(provider)`, and the model alone as the name.
fn plain_model<'a>(value: &'a str, name: &'a str) -> &'a str { if value.contains('|') && !name.is_empty() { name } else { value } }

fn greeting(can_ask: bool) -> Value {
    let mut can = json!({ "fs": { "readTextFile": false, "writeTextFile": false }, "terminal": false });
    // Without somebody to answer it is better that the agent knows, and decides by itself.
    if can_ask { can["elicitation"] = json!({ "form": {} }); }
    json!({ "protocolVersion": 1, "clientCapabilities": can, "clientInfo": { "name": "nola", "title": "Nola", "version": env!("CARGO_PKG_VERSION") } })
}

#[allow(clippy::too_many_arguments)]
fn converse(
    program: &mut Agent, agent: ExternalAgentId, bin_path: &Path, prompt: &str, workspace: &Path, db_path: Option<&Path>, conversation_id: Option<&str>,
    model: Option<&str>, effort: Option<&str>, session: Option<&AgentSession>, nola_tools: bool,
    permissions: &AgentPermissions, on_event: &mut impl FnMut(ExternalAgentStreamEvent),
) -> Result<ExternalAgentRunResult, String> {
    let speaker = speaker(agent).ok_or("not an agent of this protocol")?;
    let name = agent.spec().display_name;
    let mut run = ExternalAgentRunResult {
        final_text: String::new(), reported_model: model.map(str::to_owned), session_id: None, reached: None,
        usage: Default::default(), cancelled: false,
    };
    // What an agent asks or says before its turn is not for the reply. It repeats an old conversation, for one.
    macro_rules! ask {
        ($method:expr, $params:expr) => { program.call($method, $params, Some(ANSWERS_WITHIN), decline) };
    }
    macro_rules! or_end {
        ($answer:expr) => { match $answer {
            Ok(answer) => answer,
            Err(Failure::Cancelled) => { run.cancelled = true; return Ok(run); }
            Err(failure) => return Err(program.explain(name, failure)),
        } };
    }

    let about = match ask!("initialize", greeting(permissions.can_ask())) {
        // The program knows no such command.
        Err(failure @ (Failure::Gone | Failure::Refused(_))) => return Err(format!("{}. Nola needs a newer version of {name}", program.explain(name, failure))),
        answer => or_end!(answer),
    };

    // ACP passes `NOLA_MCP_CONVERSATION_ID` explicitly in `mcpServers[0].env`, keeping `mcp-serve` as the final arg.
    let servers: Vec<Value> = nola_tools.then(|| resolve_nola_mcp_bridge_command(workspace, db_path, None)).flatten().map(|(command, args)| {
        let chat = conversation_id.map(str::trim).filter(|id| !id.is_empty());
        let env: Vec<Value> = chat.map(|id| json!({ "name": "NOLA_MCP_CONVERSATION_ID", "value": id })).into_iter().collect();
        json!({ "name": "nola", "command": command, "args": args, "env": env })
    }).into_iter().collect();
    let mut place = json!({ "cwd": workspace.to_string_lossy(), "mcpServers": servers });
    let known = session.filter(|session| session.at.is_none()).map(|session| session.id.clone());
    let open = match &known {
        Some(id) => {
            place["sessionId"] = json!(id);
            // Loading repeats the whole conversation first, resuming does not.
            if about.pointer("/agentCapabilities/sessionCapabilities/resume").is_some() { "session/resume" } else { "session/load" }
        }
        None => "session/new",
    };
    let needs_key = |answer: &Result<Value, Failure>| matches!(answer, Err(Failure::Refused(error)) if error["code"] == AUTHENTICATION_REQUIRED);
    let mut opened = ask!(open, place.clone());
    if needs_key(&opened) && program.has_gemini_key && about["authMethods"].as_array().is_some_and(|ways| ways.iter().any(|way| way["id"] == "gemini-api-key")) {
        or_end!(ask!("authenticate", json!({ "methodId": "gemini-api-key" })));
        opened = ask!(open, place.clone());
    }
    let mut offer = match opened {
        Err(Failure::Refused(error)) if known.is_some() && error["code"] != AUTHENTICATION_REQUIRED => {
            return Err(format!("session not found: {}", refusal(&error)));
        }
        Err(Failure::Refused(error)) if error["code"] == AUTHENTICATION_REQUIRED => return Err(format!("{name} is not logged in. {}", refusal(&error))),
        answer => or_end!(answer),
    };
    let Some(id) = known.or_else(|| offer["sessionId"].as_str().map(str::to_owned)) else { return Err(format!("{name} did not open a conversation")) };

    learn_offer(bin_path, &offer);
    // Its own choices, one after the other: the model decides how hard it can think.
    let mode = if permissions.turn_policy().plan_mode { speaker.plans } else { speaker.asks };
    for (category, wanted) in [("permissions", Some("off")), ("mode", Some(mode)), ("model", model), ("thought_level", sanitize_reasoning_effort(effort))] {
        let Some(wanted) = wanted else { continue };
        let listed = (category == "model").then(|| offer.pointer("/models/availableModels")?.as_array()?.iter().filter_map(|entry| entry["modelId"].as_str()).find(|id| means(id, wanted))).flatten();
        if let Some(model) = listed {
            if !means(offer.pointer("/models/currentModelId").and_then(Value::as_str).unwrap_or_default(), wanted) {
                or_end!(ask!("session/set_model", json!({ "sessionId": id, "modelId": model })));
            }
            continue;
        }
        let Some(choice) = choice(&offer, category) else {
            let modes = offer.pointer("/modes/availableModes").and_then(Value::as_array).filter(|_| category == "mode");
            if let Some(mode) = modes.into_iter().flatten().filter_map(|mode| mode["id"].as_str()).find(|mode| means(mode, wanted)) {
                or_end!(ask!("session/set_mode", json!({ "sessionId": id, "modeId": mode })));
            }
            continue;
        };
        if means(choice.current, wanted) { continue; }
        let value = choice.values.iter().find(|(value, label, _)| means(value, wanted) || label.eq_ignore_ascii_case(wanted)).map(|(value, ..)| *value);
        // The list of models can be incomplete. For the rest, what is not on offer does not exist.
        let Some(value) = value.or((category == "model").then_some(wanted)) else { continue };
        let answer = ask!("session/set_config_option", json!({ "sessionId": id, "configId": choice.id, "value": value }));
        let answer = match answer {
            Err(Failure::Refused(error)) if category == "model" => return Err(format!("{name} does not offer the model {wanted}: {}", refusal(&error))),
            answer => or_end!(answer),
        };
        if answer["configOptions"].is_array() { offer["configOptions"] = answer["configOptions"].clone(); }
    }
    if let Some(choice) = choice(&offer, "model") {
        let current = choice.values.iter().find(|(value, ..)| *value == choice.current).map_or(choice.current, |(value, label, _)| plain_model(value, label));
        if !current.is_empty() { run.reported_model.get_or_insert_with(|| current.to_owned()); }
    }

    on_event(ExternalAgentStreamEvent::SessionStarted(id.clone()));
    if let Some(model) = &run.reported_model { on_event(ExternalAgentStreamEvent::ModelReported(model.clone())); }
    run.session_id = Some(id.clone());
    let cancel = program.cancel;
    let mut turn = Turn::new(agent, cancel, permissions, nola_tools);
    let mut reply = ReplySoFar::default();
    let (mut words, mut reminders) = (prompt.to_owned(), 0);
    let (answer, trouble) = loop {
        let answer = program.call("session/prompt", json!({ "sessionId": id, "prompt": [{ "type": "text", "text": words }] }), None, |input, message| {
            turn.hear(input, message, &mut |event| reply.pass(event, on_event));
        });
        let mut emit = |event| reply.pass(event, on_event);
        run.cancelled = cancel.load(Ordering::Acquire);
        if let Some(used) = answer.as_ref().ok().and_then(|answer| parse_usage(&answer["usage"])) { turn.answered(used, &mut emit); }
        let trouble = turn.end(run.cancelled, answer.is_err(), &mut emit);
        // Most agents end their turn at once when a step is refused, and are not told why.
        let refused = std::mem::take(&mut turn.refused);
        if run.cancelled || answer.is_err() || trouble.is_some() || refused.is_empty() || reminders == REMINDERS { break (answer, trouble); }
        reminders += 1;
        words = format!("Nola did not allow this step:\n{}\nDo not try it again. Go on with the task in another way, or say what keeps you from it.", refused.join("\n"));
    };
    run.usage = std::mem::take(&mut turn.usage);
    run.final_text = reply.text;
    if run.cancelled { return Ok(run); }
    let answer = match (answer, trouble) {
        (Ok(answer), None) => answer,
        (_, Some(trouble)) => return Err(trouble),
        (Err(failure), None) => {
            let reason = program.explain(name, failure);
            return Err(if reason.starts_with("unexpected status") { reason } else { in_one_form(&reason, turn.status) });
        }
    };
    match answer["stopReason"].as_str().unwrap_or_default() {
        "cancelled" => run.cancelled = true,
        "end_turn" | "" if run.final_text.trim().is_empty() && !turn.did_something => return Err(no_reply(name, &error_excerpt(&program.errors.finish()))),
        "end_turn" | "" => {}
        reason if run.final_text.trim().is_empty() => return Err(format!("{name} ended its turn without a reply ({})", reason.replace('_', " "))),
        _ => {}
    }
    Ok(run)
}

/// An agent waits for an answer to every request.
fn decline(input: &mut AgentInput, message: &Value) {
    if !message["id"].is_null() {
        input.send(&json!({ "jsonrpc": "2.0", "id": message["id"], "error": { "code": NOT_SUPPORTED, "message": "not supported by Nola" } }));
    }
}

fn parse_usage(usage: &Value) -> Option<nola_types::TokenUsage> {
    parse_usage_object(usage, &["inputTokens"], &["outputTokens"], &["cachedReadTokens"], &["cachedWriteTokens"], &["thoughtTokens"])
}

/// One use of a tool.
#[derive(Default)]
struct Step {
    name: String,
    kind: String,
    title: String,
    input: serde_json::Map<String, Value>,
    content: Vec<Value>,
    output: Value,
    place: Option<String>,
    started: bool,
    ended: bool,
    /// What the rules of Nola, or the person, said about which call.
    decided: Option<((String, Value), Result<(), String>)>,
}

/// The names that agents give to the same thing differ only in how they are written.
fn field<'a>(input: &'a serde_json::Map<String, Value>, names: &[&str]) -> Option<&'a Value> {
    let plain = |key: &str| key.chars().filter(char::is_ascii_alphanumeric).collect::<String>().to_ascii_lowercase();
    names.iter().find_map(|name| input.iter().find(|(key, _)| plain(key) == *name).map(|(_, value)| value))
}

fn text<'a>(input: &'a serde_json::Map<String, Value>, names: &[&str]) -> Option<&'a str> {
    field(input, names)?.as_str().filter(|text| !text.is_empty())
}

const PATH: &[&str] = &["path", "filepath", "filename", "file", "notebookpath", "absolutepath", "targetfile", "dirpath"];
const COMMAND: &[&str] = &["command", "commandline", "cmd"];

impl Step {
    fn learn(&mut self, update: &Value) {
        let word = |value: &Value| value.as_str().map(str::trim).filter(|word| !word.is_empty()).map(str::to_owned);
        if let Some(title) = word(&update["title"]) { self.title = title; }
        let own_name = word(&update["name"]).or_else(|| word(&update["_meta"]["toolName"])).or_else(|| word(&update["_meta"]["goose"]["toolCall"]["toolName"]));
        if let Some(name) = own_name { self.name = name; } else if self.name.is_empty() { self.name = self.title.clone(); }
        if let Some(kind) = word(&update["kind"]).filter(|kind| self.kind.is_empty() || kind != "other") { self.kind = kind; }
        if let Some(input) = update["rawInput"].as_object() { self.input.extend(input.clone()); }
        if let Some(content) = update["content"].as_array() { self.content.clone_from(content); }
        // Kimi Code shows the input as text until the step begins.
        if self.input.is_empty() {
            if let Some(input) = self.words().and_then(|words| serde_json::from_str::<Value>(&words).ok()).and_then(|input| input.as_object().cloned()) { self.input = input; }
        }
        if !update["rawOutput"].is_null() { self.output = update["rawOutput"].clone(); }
        if let Some(place) = word(&update["locations"][0]["path"]) { self.place = Some(place); }
    }

    /// The text of the content, or `None` if it has none.
    fn words(&self) -> Option<String> {
        let words: Vec<&str> = self.content.iter().filter_map(|part| part.pointer("/content/text")?.as_str()).collect();
        (!words.is_empty()).then(|| words.join("\n"))
    }

    fn command(&self) -> Option<&str> { text(&self.input, COMMAND) }

    /// Whether enough is known to show it.
    fn is_clear(&self) -> bool {
        if self.kind == "execute" { return self.command().is_some() || self.tool_server().is_some(); }
        self.input.keys().any(|key| key != "cwd")
    }

    /// The server and the tool, for a tool that is not the agent's own.
    fn tool_server(&self) -> Option<(String, String)> {
        // Antigravity calls all of them through one tool of its own.
        if let (Some(server), Some(tool)) = (text(&self.input, &["servername"]), text(&self.input, &["toolname"])) { return Some((server.into(), tool.into())); }
        if self.kind == "execute" && self.command().is_some() { return None; }
        let name = self.name.strip_prefix("mcp__").unwrap_or(&self.name);
        if let Some((server, tool)) = name.split_once("__") { return Some((server.into(), tool.into())); }
        // Copilot and OpenCode join the two with a single character. Only the name of Nola is certain.
        if let Some(tool) = name.strip_prefix("nola-").or_else(|| name.strip_prefix("nola_")) { return Some(("nola".into(), tool.into())); }
        // Cursor shows "server: tool".
        let (server, tool) = self.title.split_once(": ").filter(|(server, tool)| self.name == self.title && self.kind == "other" && !server.contains(' ') && !tool.contains(' '))?;
        Some((server.into(), tool.into()))
    }

    fn path(&self) -> Option<&str> { text(&self.input, PATH).or(self.place.as_deref()) }

    /// The call of Nola that does the same.
    fn call(&self) -> (String, Value) {
        if let Some((server, tool)) = self.tool_server() {
            let args = field(&self.input, &["arguments", "args", "params"]).filter(|args| args.is_object()).cloned();
            return (format!("mcp__{server}__{tool}"), args.unwrap_or_else(|| Value::Object(self.input.clone())));
        }
        let name = self.name.to_ascii_lowercase();
        let named = |words: &[&str]| words.iter().any(|word| name.contains(word));
        let with_path = |mut args: Value| { if let Some(path) = self.path() { args["path"] = json!(path); } args };
        // Cursor shows the command in the title only.
        let title = || self.title.strip_prefix('`')?.strip_suffix('`');
        if self.kind == "execute" || self.command().is_some() {
            let command = self.command().or_else(title).unwrap_or_default();
            let mut args = json!({ "command": command });
            if let Some(cwd) = text(&self.input, &["cwd", "workdir", "directory"]) { args["cwd"] = json!(cwd); }
            return ("bash".into(), args);
        }
        let changes = self.changes();
        if matches!(self.kind.as_str(), "edit" | "delete" | "move") || !changes.is_empty() || (self.path().is_some() && named(&["write", "edit", "patch", "replace", "create"])) {
            if let Some(patch) = text(&self.input, &["patch", "patchtext", "input"]).filter(|patch| patch.contains("*** Begin Patch")) {
                return ("apply_patch".into(), json!({ "patch": patch }));
            }
            if changes.len() > 1 { return ("apply_patch".into(), json!({ "patch": patch_of(&changes) })); }
            if self.kind == "delete" { return ("delete_file".into(), with_path(json!({}))); }
            if self.kind == "move" {
                let mut args = json!({});
                if let Some(src) = self.path().or_else(|| text(&self.input, &["from", "source", "oldpath", "src"])) {
                    args["from"] = json!(src);
                    args["source"] = json!(src);
                }
                if let Some(dst) = text(&self.input, &["to", "destination", "dest", "newpath", "target"]) {
                    args["to"] = json!(dst);
                    args["destination"] = json!(dst);
                }
                return ("move_file".into(), args);
            }
            let (path, old, new) = changes.first().cloned().unwrap_or_else(|| (
                self.path().unwrap_or_default().into(),
                text(&self.input, &["oldstring", "oldstr", "oldtext"]).unwrap_or_default().into(),
                text(&self.input, &["newstring", "newstr", "newtext", "content", "contents", "filetext", "codecontent"]).unwrap_or_default().into(),
            ));
            if path.is_empty() { return (if named(&["edit", "replace"]) { "edit_file" } else { "write_file" }.into(), json!({})); }
            if old.is_empty() && !named(&["edit", "replace"]) { return ("write_file".into(), json!({ "path": path, "content": new })); }
            return ("edit_file".into(), json!({ "path": path, "old_string": old, "new_string": new }));
        }
        if let Some(url) = text(&self.input, &["url"]) { return ("web_fetch".into(), json!({ "url": url })); }
        if self.kind == "search" || named(&["grep", "glob", "find", "search"]) {
            if let Some(pattern) = text(&self.input, &["pattern", "regex"]) {
                return (if named(&["glob", "find"]) { "glob" } else { "grep" }.into(), with_path(json!({ "pattern": pattern })));
            }
            if named(&["web"]) || self.kind == "fetch" { if let Some(query) = text(&self.input, &["query", "searchterm"]) { return ("web_search".into(), json!({ "query": query })); } }
        }
        if self.kind == "fetch" { if let Some(query) = text(&self.input, &["query"]) { return ("web_search".into(), json!({ "query": query })); } }
        if self.kind == "read" || self.kind == "search" || matches!(name.as_str(), "read" | "ls" | "list") {
            return (if matches!(name.as_str(), "ls" | "list" | "list_directory" | "listdir") { "list_dir" } else { "read_file" }.into(), with_path(json!({})));
        }
        let own = match name.as_str() {
            // The small programs of OpenCode can only call other tools and the network. It asks once for all of it.
            "execute" if text(&self.input, &["code"]).is_some() => "code_exec",
            "question" | "ask_user" | "ask_question" | "askuserquestion" => "ask_user_question",
            "skill" => "skill_load",
            "agent" | "task" | "subagent" | "invoke_subagent" | "delegate" => "spawn_agent",
            _ if named(&["todo"]) => "update_agent_todos",
            _ => return (self.name.clone(), Value::Object(self.input.clone())),
        };
        (own.into(), Value::Object(self.input.clone()))
    }

    /// Path, old text and new text of each file that the step shows a change of.
    fn changes(&self) -> Vec<(String, String, String)> {
        self.content.iter().filter(|part| part["type"] == "diff").filter_map(|part| Some((
            part["path"].as_str()?.to_owned(), part["oldText"].as_str().unwrap_or_default().to_owned(), part["newText"].as_str().unwrap_or_default().to_owned(),
        ))).collect()
    }

    /// What came out, without what the agent adds for its model, and the exit code of a command.
    fn result(&self, is_command: bool) -> (String, Option<i64>) {
        static CODES: OnceLock<Vec<regex::Regex>> = OnceLock::new();
        let codes = CODES.get_or_init(|| [
            // Antigravity, Copilot, OpenCode twice, Goose, Kimi Code.
            r"^Command exited with code (-?\d+)\.?\s*(?:Command output:\n|No output from the command\.)?",
            r"\s*<shellId: \d+ completed with exit code (-?\d+)>$",
            r"\s*Exit code: (-?\d+)$",
            r"^\(no output, exit code (-?\d+)\)$",
            r"\s*(?:Process exited with code -?\d+\n)?Command (?:exited with code|failed with exit code:) (-?\d+)\.?$",
        ].iter().map(|form| regex::Regex::new(form).expect("valid pattern")).collect());
        let words = self.words();
        let said = match self.output["output"].as_str().filter(|_| self.output["type"] == "shell_result" || words.is_none()) {
            Some(output) => output.to_owned(),
            None => words.or_else(|| self.output.as_str().map(str::to_owned)).or_else(|| self.output["message"].as_str().map(str::to_owned)).unwrap_or_default(),
        };
        let mut said = said.trim_end().to_owned();
        if !is_command { return (said, None); }
        let mut code = ["/exit_code", "/exitCode", "/metadata/exit", "/contents/0/exitCode"].iter().find_map(|at| self.output.pointer(at)?.as_i64());
        for form in codes {
            let Some(found) = form.captures(&said) else { continue };
            code = code.or_else(|| found[1].parse().ok());
            said = form.replace(&said, "").into_owned();
        }
        if matches!(said.as_str(), "(no output)" | "Command executed successfully.") { said.clear(); }
        match code {
            Some(failed) if failed != 0 && said.is_empty() => (format!("Exit code {failed}"), code),
            _ => (said, code),
        }
    }
}

fn patch_of(changes: &[(String, String, String)]) -> String {
    let lines = |mark: char, text: &str| text.lines().map(|line| format!("{mark}{line}\n")).collect::<String>();
    let files: String = changes.iter().map(|(path, old, new)| {
        if old.is_empty() { format!("*** Add File: {path}\n{}", lines('+', new)) }
        else if new.is_empty() { format!("*** Delete File: {path}\n") }
        else { format!("*** Update File: {path}\n@@\n{}{}", lines('-', old), lines('+', new)) }
    }).collect();
    format!("*** Begin Patch\n{files}*** End Patch")
}

/// What a program says for itself among the words of its model.
enum Notice {
    Retrying { status: Option<u16>, delay_ms: u64 },
    /// Perhaps why the turn fails. It does if nothing follows.
    Trouble,
    Remark,
}

/// How Copilot and Antigravity begin to say that their turn failed.
const TROUBLE: [&str; 2] = ["Error: ", "⚠ agent executor error: "];

type Emit<'a> = &'a mut dyn FnMut(ExternalAgentStreamEvent);

/// The turn of an agent while it comes in.
struct Turn<'a> {
    agent: ExternalAgentId,
    cancel: &'a AtomicBool,
    permissions: &'a AgentPermissions,
    nola_tools: bool,
    steps: HashMap<String, Step>,
    order: Vec<String>,
    /// For the words and for the thoughts: the message they belong to, whether there are any, and whether a new paragraph begins.
    channels: [Channel; 2],
    retries: usize,
    /// What its model service last answered instead of a reply.
    status: Option<u16>,
    broke_off: bool,
    did_something: bool,
    held: Option<String>,
    /// Steps that were not allowed, and why, since the agent last said something.
    refused: Vec<String>,
    usage: nola_types::TokenUsage,
}

#[derive(Default)]
struct Channel { message: Option<String>, wrote: bool, before_step: bool, paragraph: bool }

impl<'a> Turn<'a> {
    fn new(agent: ExternalAgentId, cancel: &'a AtomicBool, permissions: &'a AgentPermissions, nola_tools: bool) -> Self {
        Self {
            agent, cancel, permissions, nola_tools, steps: HashMap::new(), order: Vec::new(), channels: Default::default(),
            retries: 0, status: None, broke_off: false, did_something: false, held: None, refused: Vec::new(), usage: Default::default(),
        }
    }

    fn hear(&mut self, input: &mut AgentInput, message: &Value, emit: Emit) {
        let params = &message["params"];
        let result = match message["method"].as_str().unwrap_or_default() {
            "session/update" => return self.update(&params["update"], emit),
            "session/request_permission" => self.permission(params, emit),
            "elicitation/create" => self.form(params),
            "cursor/ask_question" => self.cursor_questions(params),
            _ => return decline(input, message),
        };
        input.send(&json!({ "jsonrpc": "2.0", "id": message["id"], "result": result }));
    }

    fn update(&mut self, update: &Value, emit: Emit) {
        match update["sessionUpdate"].as_str().unwrap_or_default() {
            "agent_message_chunk" => {
                self.qwen_says(&update["_meta"], emit);
                let Some(words) = update["content"]["text"].as_str().filter(|words| !words.is_empty()) else { return };
                self.release(emit);
                match self.notice(words, update) {
                    Some(Notice::Retrying { status, delay_ms }) => self.again(status, delay_ms, emit),
                    Some(Notice::Trouble) => self.held = Some(words.to_owned()),
                    Some(Notice::Remark) => emit(ExternalAgentStreamEvent::Diagnostic(format!("{}\n", words.trim()))),
                    None => self.write(0, words, update["messageId"].as_str(), emit),
                }
            }
            "agent_thought_chunk" => if let Some(words) = update["content"]["text"].as_str().filter(|words| !words.is_empty()) { self.write(1, words, update["messageId"].as_str(), emit) },
            "tool_call" | "tool_call_update" => self.step(update, emit),
            "session_info_update" => {
                let retry = &update["_meta"]["opencode/retry"];
                if retry.is_object() {
                    let at = retry["nextRetryAt"].as_str().and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok());
                    let delay_ms = at.map_or(0, |at| (at.timestamp_millis() - chrono::Utc::now().timestamp_millis()).max(0) as u64);
                    self.again(retry["error"]["status"].as_u64().map(|status| status as u16).filter(|status| *status >= 400), delay_ms, emit);
                }
            }
            _ => {}
        }
    }

    fn write(&mut self, channel: usize, words: &str, message: Option<&str>, emit: Emit) {
        let own = &mut self.channels[channel];
        if message.is_some() && own.message.as_deref() != message {
            own.message = message.map(str::to_owned);
            own.paragraph = true;
        }
        let mut words = words.to_owned();
        if own.paragraph {
            words = words.trim_start_matches('\n').to_owned();
            if words.is_empty() { return; }
            if own.wrote { words.insert_str(0, "\n\n"); }
        }
        (own.wrote, own.paragraph) = (true, false);
        self.did_something = true;
        self.refused.clear();
        (self.retries, self.status) = (0, None);
        emit(if channel == 0 { ExternalAgentStreamEvent::TextDelta(words) } else { ExternalAgentStreamEvent::ReasoningDelta(words) });
    }

    /// The turn goes on, so what was held back was no failure.
    fn release(&mut self, emit: Emit) {
        let Some(words) = self.held.take() else { return };
        if self.agent == ExternalAgentId::Goose { self.write(0, &words, None, emit); } else { emit(ExternalAgentStreamEvent::Diagnostic(format!("{}\n", words.trim()))); }
    }

    fn notice(&self, words: &str, update: &Value) -> Option<Notice> {
        // Kimi Code and Copilot give an id only to what their model says.
        let own_words = update["messageId"].is_null();
        match self.agent {
            // "Model request failed; retrying (attempt 2) · in 1s · rate_limit · 429 · Rate limit reached."
            ExternalAgentId::KimiCode if own_words => {
                let rest = words.trim().strip_prefix("Model request failed; retrying")?;
                let parts: Vec<&str> = rest.split(" · ").collect();
                let delay_ms = parts.iter().find_map(|part| {
                    let wait = part.strip_prefix("in ")?;
                    let (number, unit) = wait.strip_suffix("ms").map(|number| (number, 1.0)).or_else(|| Some((wait.strip_suffix('s')?, 1000.0)))?;
                    Some((number.trim().parse::<f64>().ok()? * unit) as u64)
                });
                Some(Notice::Retrying { status: parts.iter().find_map(|part| part.parse().ok().filter(|code| (400..600).contains(code))), delay_ms: delay_ms.unwrap_or(0) })
            }
            ExternalAgentId::CopilotCli if own_words => Some(match words {
                words if words.ends_with("Retrying...") => Notice::Retrying { status: None, delay_ms: 0 },
                words if words.starts_with(TROUBLE[0]) => Notice::Trouble,
                _ => Notice::Remark,
            }),
            ExternalAgentId::Antigravity => words.trim_start().starts_with(TROUBLE[1]).then_some(Notice::Trouble),
            // What is not from its model names no model.
            ExternalAgentId::Goose => (update["_meta"]["goose"].is_object() && update["_meta"]["goose"]["inference"].is_null()).then_some(Notice::Trouble),
            _ => None,
        }
    }

    /// The agent begins its unfinished message again.
    fn again(&mut self, status: Option<u16>, delay_ms: u64, emit: Emit) {
        self.retries += 1;
        self.status = status.or(self.status);
        for channel in &mut self.channels { (channel.wrote, channel.paragraph) = (channel.before_step, true); }
        emit(ExternalAgentStreamEvent::BrokeOff);
        emit(ExternalAgentStreamEvent::Retrying(nola_llm::RetryNotice {
            status, delay_ms, attempt: self.retries, max_retries: 0, model: self.agent.spec().display_name.into(), fallback_from: None,
        }));
    }

    /// Qwen Code reports each request to its model beside the words.
    fn qwen_says(&mut self, about: &Value, emit: Emit) {
        let request = &about["executionLifecycle"];
        if request["kind"] == "request" {
            match request["phase"].as_str() {
                Some("ended") => self.broke_off = request["outcome"] == "error",
                Some("started") if std::mem::take(&mut self.broke_off) => self.again(None, 0, emit),
                _ => {}
            }
        }
        if let Some(used) = parse_usage(&about["usage"]) { self.used(used, emit); }
    }

    fn used(&mut self, used: nola_types::TokenUsage, emit: Emit) {
        self.usage.accumulate(&used);
        emit(ExternalAgentStreamEvent::Usage(used));
    }

    /// Copilot counts from the start of its program, the others for each turn.
    fn answered(&mut self, mut used: nola_types::TokenUsage, emit: Emit) {
        if self.agent == ExternalAgentId::CopilotCli {
            for (now, before) in [
                (&mut used.input_tokens, self.usage.input_tokens), (&mut used.output_tokens, self.usage.output_tokens), (&mut used.reasoning_tokens, self.usage.reasoning_tokens),
                (&mut used.cache_read_tokens, self.usage.cache_read_tokens), (&mut used.cache_write_tokens, self.usage.cache_write_tokens),
            ] { *now = now.saturating_sub(before); }
        }
        self.used(used, emit);
    }

    fn step(&mut self, update: &Value, emit: Emit) {
        let Some(id) = update["toolCallId"].as_str() else { return };
        if !self.steps.contains_key(id) { self.order.push(id.to_owned()); }
        let step = self.steps.entry(id.to_owned()).or_default();
        if step.ended { return; }
        step.learn(update);
        let status = update["status"].as_str().unwrap_or_default();
        if matches!(status, "completed" | "failed") {
            self.end_step(id, status == "failed", emit);
        } else if status == "in_progress" || step.is_clear() {
            self.start_step(id, emit);
        }
    }

    fn start_step(&mut self, id: &str, emit: Emit) {
        if self.steps.get(id).is_none_or(|step| step.started) { return; }
        self.release(emit);
        let Some(step) = self.steps.get_mut(id) else { return };
        step.started = true;
        let (name, arguments) = step.call();
        for channel in &mut self.channels { (channel.before_step, channel.paragraph) = (channel.wrote, true); }
        (self.retries, self.status, self.did_something) = (0, None, true);
        emit(ExternalAgentStreamEvent::ToolStarted { call_id: id.to_owned(), name, arguments });
    }

    fn end_step(&mut self, id: &str, failed: bool, emit: Emit) {
        self.start_step(id, emit);
        let Some(step) = self.steps.get_mut(id).filter(|step| !step.ended) else { return };
        step.ended = true;
        let (name, _) = step.call();
        let (mut output, exit_code) = step.result(name == "bash");
        let mut is_error = failed || exit_code.is_some_and(|code| code != 0);
        // The agent only learns that it was refused, the person also why.
        if let Some((_, Err(reason))) = &step.decided { (is_error, output) = (true, reason.clone()); }
        let interrupted = self.cancel.load(Ordering::Acquire) && (is_error || (name == "bash" && exit_code.is_none()));
        // Each agent says in its own words that the person stopped it.
        if interrupted { output.clear(); }
        emit(ExternalAgentStreamEvent::ToolFinished { call_id: id.to_owned(), name, output, is_error: is_error || interrupted, cancelled: interrupted });
    }

    /// Closes what the agent left open, and returns what went wrong if its own words say so.
    fn end(&mut self, cancelled: bool, failed: bool, emit: Emit) -> Option<String> {
        for id in std::mem::take(&mut self.order) {
            if self.steps[&id].started && !self.steps[&id].ended { self.end_step(&id, cancelled || failed, emit); }
        }
        // Goose says "Please resend your message" and the like after the reason.
        if failed || self.agent != ExternalAgentId::Goose {
            let held = self.held.take()?;
            let held = TROUBLE.iter().find_map(|mark| held.trim_start().strip_prefix(mark)).unwrap_or(&held);
            return held.split("\n\n").next().map(|reason| in_one_form(reason.trim().trim_start_matches("Ran into this error: "), self.status));
        }
        self.release(emit);
        None
    }

    /// Whether a step may be done. It is shown before anybody is asked about it.
    fn permission(&mut self, params: &Value, emit: Emit) -> Value {
        let (call, options) = (&params["toolCall"], params["options"].as_array().cloned().unwrap_or_default());
        let pick = |kinds: [&str; 2]| kinds.iter().find_map(|kind| options.iter().find(|option| option["kind"] == *kind)).map(|option| option["optionId"].clone());
        let selected = |option: Option<Value>| match option {
            Some(option) => json!({ "outcome": { "outcome": "selected", "optionId": option } }),
            None => json!({ "outcome": { "outcome": "cancelled" } }),
        };
        // Cursor asks its questions this way when it cannot ask them otherwise: each answer is an option.
        // Scope strictly to CursorAgent so multi-option permission prompts from other ACP agents cannot bypass self.decide().
        if self.agent == ExternalAgentId::CursorAgent {
            let answers: Vec<&Value> = options.iter().filter(|option| option["kind"] == "allow_once").collect();
            if answers.len() > 1 {
                let labels: Vec<Value> = answers.iter().map(|option| json!({ "label": option["name"] })).collect();
                let question = call["content"][0]["content"]["text"].as_str().or_else(|| call["title"].as_str()).unwrap_or_default();
                let answer = self.permissions.ask(&json!({ "question": question, "options": labels }));
                let chosen = answer.and_then(|answer| answers.iter().find(|option| option["name"] == json!(answer)).map(|option| option["optionId"].clone()));
                if chosen.is_none() { self.refused.push(format!("- ask_user_question: {}", crate::agent_permissions::NOBODY_ANSWERS)); }
                return selected(chosen.or_else(|| pick(["reject_once", "reject_always"])));
            }
        }
        // OpenCode asks for external directory access first via `rawInput.parentDir`; scope strictly to OpenCode
        // and evaluate against Nola's policy rather than unconditionally granting allow_always.
        if self.agent == ExternalAgentId::OpenCode {
            if let Some(parent_dir) = call["rawInput"]["parentDir"].as_str() {
                let decision = self.permissions.may_do("read_file", &json!({ "path": parent_dir }));
                if self.cancel.load(Ordering::Acquire) { return selected(None); }
                if let Err(reason) = &decision { self.refused.push(format!("- read_file: {reason}")); }
                return selected(if decision.is_ok() { pick(["allow_once", "allow_once"]) } else { pick(["reject_once", "reject_always"]) });
            }
        }
        let raw_id = call["toolCallId"].as_str().unwrap_or_default().trim();
        let id = if raw_id.is_empty() {
            format!("anon-{}", self.order.len())
        } else {
            raw_id.to_owned()
        };
        if !self.steps.contains_key(&id) { self.order.push(id.clone()); }
        self.steps.entry(id.clone()).or_default().learn(call);
        // OpenCode leaves the input of a tool of a server out here, and gives it when the step begins.
        if self.steps[&id].is_clear() { self.start_step(&id, emit); }
        let step = &self.steps[&id];
        let asked = step.call();
        // Copilot asks twice when a command leaves the folder.
        let decision = match &step.decided {
            Some((before, decision)) if *before == asked || decision.is_err() => decision.clone(),
            _ => self.decide(step, &asked.0, &asked.1),
        };
        if self.cancel.load(Ordering::Acquire) { return selected(None); }
        let allowed = decision.is_ok();
        if let Err(reason) = &decision { self.refused.push(format!("- {}: {reason}", asked.0)); }
        if let Some(step) = self.steps.get_mut(&id) { step.decided = Some((asked, decision)); }
        selected(if allowed { pick(["allow_once", "allow_always"]) } else { pick(["reject_once", "reject_always"]) })
    }

    fn decide(&self, step: &Step, tool: &str, args: &Value) -> Result<(), String> {
        if tool.starts_with("mcp__nola__") && self.nola_tools { return Ok(()); }
        // Such a program reaches the tools of every connected server, so it is held to the rule for their
        // calls. The `code_exec` of Nola is a closed sandbox that never has to ask.
        if tool == "code_exec" { return self.permissions.may_do(&format!("mcp__{}__{}", self.agent.as_str(), step.name), args); }
        if step.kind == "switch_mode" || matches!(step.name.to_ascii_lowercase().replace('_', "").as_str(), "exitplanmode" | "enterplanmode") {
            return self.permissions.may_leave_plan();
        }
        // Its answer cannot be given here, see `form`.
        if tool == "ask_user_question" { return Err(crate::agent_permissions::NOBODY_ANSWERS.into()); }
        if step.kind == "think" { return Ok(()); }
        self.permissions.may_do(tool, args)
    }

    /// A form with questions. A field that only takes another answer belongs to the question before it.
    fn form(&self, params: &Value) -> Value {
        let fields = params["requestedSchema"]["properties"].as_object().cloned().unwrap_or_default();
        let is_extra = |name: &str| ["_custom", "_other"].iter().any(|end| name.strip_suffix(end).is_some_and(|question| fields.contains_key(question)));
        let title_of_all = params["message"].as_str().unwrap_or_default();
        let single = fields.keys().filter(|name| !is_extra(name)).count() == 1;
        let mut content = serde_json::Map::new();
        for (name, field) in fields.iter().filter(|(name, _)| !is_extra(name)) {
            let choices = [&field["oneOf"], &field["items"]["anyOf"], &field["items"]["oneOf"]].into_iter().find_map(Value::as_array).cloned()
                .or_else(|| Some([&field["enum"], &field["items"]["enum"]].into_iter().find_map(Value::as_array)?.iter().map(|value| json!({ "const": value, "title": value })).collect()))
                .unwrap_or_else(|| if field["type"] == "boolean" { vec![json!({ "const": true, "title": "Yes" }), json!({ "const": false, "title": "No" })] } else { Vec::new() });
            let (title, description) = (field["title"].as_str().unwrap_or_default(), field["description"].as_str());
            // Qwen Code writes what the options mean below the question.
            let meaning = |label: &Value| description?.lines().find_map(|line| line.strip_prefix(label.as_str()?)?.strip_prefix(": "));
            let options: Vec<Value> = choices.iter().map(|choice| json!({ "label": choice["title"], "description": choice["description"].as_str().or_else(|| meaning(&choice["title"])) })).collect();
            let asks = |words: &str| words.trim_end().ends_with(['?', '？']);
            let question = match description {
                Some(description) => {
                    let is_meaning = |line: &str| choices.iter().any(|choice| choice["title"].as_str().is_some_and(|label| line.strip_prefix(label).is_some_and(|rest| rest.starts_with(": "))));
                    description.lines().take_while(|line| !is_meaning(line)).collect::<Vec<_>>().join("\n").trim().to_owned()
                }
                None if asks(title) || !single || title_of_all.is_empty() => title.into(),
                None if asks(title_of_all) || title.is_empty() => title_of_all.into(),
                None => format!("{title_of_all}\n{title}"),
            };
            let Some(answer) = self.permissions.ask(&json!({ "question": question, "options": options })) else { return json!({ "action": "cancel" }) };
            let chosen = choices.iter().find(|choice| choice["title"] == json!(answer)).map(|choice| choice["const"].clone());
            let extra = ["_custom", "_other"].iter().map(|end| format!("{name}{end}")).find(|extra| fields.contains_key(extra));
            match (chosen, extra) {
                (None, Some(extra)) => { content.insert(extra, json!(answer)); }
                (chosen, _) => {
                    let value = chosen.unwrap_or_else(|| json!(answer));
                    content.insert(name.clone(), if field["type"] == "array" { json!([value]) } else { value });
                }
            }
        }
        json!({ "action": "accept", "content": content })
    }

    fn cursor_questions(&self, params: &Value) -> Value {
        let mut answers = Vec::new();
        for question in params["questions"].as_array().into_iter().flatten() {
            let options = question["options"].as_array().cloned().unwrap_or_default();
            let answer = self.permissions.ask(&json!({ "question": question["prompt"], "options": options }));
            let chosen = answer.and_then(|answer| options.iter().find(|option| option["label"] == json!(answer)).map(|option| option["id"].clone()));
            let Some(chosen) = chosen else { return json!({ "outcome": { "outcome": "skipped", "reason": crate::agent_permissions::NOBODY_ANSWERS } }) };
            answers.push(json!({ "questionId": question["id"], "selectedOptionIds": [chosen] }));
        }
        json!({ "outcome": { "outcome": "answered", "answers": answers } })
    }
}
