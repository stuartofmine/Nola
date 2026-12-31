// SPDX-License-Identifier: AGPL-3.0-only
//! Optional macOS adapter for the signed Codex Computer Use service. Keep it
//! below the regular computer policy gate. Never send a model turn, run a
//! plugin-supplied command or expose JS as a tool. A failed dispatch is final.

use super::{guided_error, merge_computer_params, ComputerTool, NEXT_REQ_ID};
use crate::{process_util, RuntimeManager, ToolContext, ToolHandler};
use base64::{engine::general_purpose::STANDARD as BASE64, Engine};
use nola_types::{sha256_hex, MediaAttachment, ToolExecutionResult, ToolSpec};
use serde_json::{json, Value};
use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{atomic::Ordering, mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

const BANNER: &str = r#"await import("@oai/cua/tinyskyAlt");"#;
const PLUGIN: &str = "unified-computer-use";
const NAME: &str = "codex_computer_use";
const FRAME_LIMIT: u64 = 12 << 20;
const LIFETIME: Duration = Duration::from_secs(45);

pub type DesktopApproval = Arc<dyn Fn(&ToolSpec, &Value, &str) -> bool + Send + Sync>;

#[derive(Default)]
pub(crate) struct CodexSession(Mutex<Option<Broker>>);

fn bounded_file(path: &Path) -> Option<String> {
    let metadata = fs::symlink_metadata(path).ok()?;
    if !metadata.is_file() || metadata.len() > 1024 * 1024 {
        return None;
    }
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() > 1024 * 1024 || meta.uid() != unsafe { libc::geteuid() } {
        return None;
    }
    let mut text = String::new();
    file.take(1024 * 1024).read_to_string(&mut text).ok()?;
    (text.len() <= 1024 * 1024).then_some(text)
}

fn signed_by_openai(path: &Path, id: &str) -> bool {
    let requirement = format!(
        r#"-R=anchor apple generic and identifier "{id}" and certificate leaf[subject.OU] = "2DC432GLL2""#
    );
    Command::new("/usr/bin/codesign")
        .env_clear()
        .args(["--verify", "--strict"])
        .arg(requirement)
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

struct Runtime {
    home: PathBuf,
    cli: PathBuf,
    repl: PathBuf,
    node: PathBuf,
    service: PathBuf,
    modules: PathBuf,
    version: String,
}

impl Runtime {
    fn installed() -> Option<Self> {
        let home = RuntimeManager::real_user_home()?.canonicalize().ok()?;
        let root = home.join(".codex");
        let cache = root.join("plugins/cache/openai-bundled").join(PLUGIN);
        let latest = fs::read_dir(cache)
            .ok()?
            .flatten()
            .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
            .filter_map(|e| {
                let v = e.file_name().into_string().ok()?;
                let order = v
                    .split('.')
                    .map(str::parse::<u32>)
                    .collect::<Result<Vec<_>, _>>()
                    .ok()?;
                Some((order, v, e.path()))
            })
            .max_by(|a, b| a.0.cmp(&b.0))?;
        let config = bounded_file(&root.join("config.toml"))?
            .parse::<toml::Value>()
            .ok()?;
        if !config
            .get("plugins")?
            .get("unified-computer-use@openai-bundled")?
            .get("enabled")?
            .as_bool()?
        {
            return None;
        }
        // This is capability discovery only. No shell, path, environment, or
        // JavaScript fragment from the manifest is ever executed.
        let manifest: Value =
            serde_json::from_str(&bounded_file(&latest.2.join(".mcp.json"))?).ok()?;
        let env = manifest.pointer("/mcpServers/cua_repl/env")?;
        if !env
            .get("CUA_REPL_ENABLED_SURFACES")?
            .as_str()?
            .split(',')
            .any(|v| v.trim() == "computer")
            || env.get("NODE_REPL_JS_BANNER")?.as_str()?.trim() != BANNER
        {
            return None;
        }
        let app = [
            PathBuf::from("/Applications/ChatGPT.app"),
            home.join("Applications/ChatGPT.app"),
        ]
        .into_iter()
        .find(|app| app.is_dir() && app.canonicalize().ok().as_ref() == Some(app))?;
        let resources = app.join("Contents/Resources");
        let service = root.join("computer-use/Codex Computer Use.app");
        let cli = resources.join("codex-cli/CodexCLI.app/Contents/MacOS/codex");
        let node = resources.join("cua_node/bin/node");
        let repl = resources.join("cua_node/bin/node_repl");
        let modules = resources.join("cua_node/lib/node_modules");
        if ![&cli, &node, &repl, &service, &modules]
            .into_iter()
            .all(|p| p.canonicalize().ok().as_ref() == Some(p))
            || env["NODE_REPL_NODE_PATH"].as_str() != node.to_str()
            || env["NODE_REPL_NODE_MODULE_DIRS"].as_str() != modules.to_str()
            || env["SKY_CUA_SERVICE_PATH"].as_str() != service.to_str()
            || !signed_by_openai(&app, "com.openai.codex")
            || !signed_by_openai(&service, "com.openai.sky.CUAService")
            || !signed_by_openai(&cli, "codex")
            || !signed_by_openai(&node, "node")
            || !signed_by_openai(&repl, "node_repl")
        {
            return None;
        }
        Some(Self {
            home,
            cli,
            node,
            repl,
            modules,
            service,
            version: latest.1,
        })
    }

    fn start(self) -> Option<Broker> {
        // The temporary client cannot access the user's Codex account via
        // auth.json or register any other local plugins, MCPs or workspaces.
        let dir = tempfile::Builder::new()
            .prefix("nola-cua-")
            .tempdir()
            .ok()?;
        let cwd = dir.path().canonicalize().ok()?;
        fs::set_permissions(&cwd, fs::Permissions::from_mode(0o700)).ok()?;
        let tmp = std::env::temp_dir();
        let path = "/usr/bin:/bin:/usr/sbin:/sbin";
        let user = self.home.file_name()?.to_str()?;
        let env = json!({
            "PATH":path,"USER":user,"HOME":self.home,"TMPDIR":tmp,
            "CODEX_HOME":cwd,"CODEX_CLI_PATH":self.cli,
            "NODE_REPL_NODE_MODULE_DIRS":self.modules, "NODE_REPL_NODE_PATH":self.node,
            "NODE_REPL_TRUSTED_CODE_PATHS":self.modules, "NODE_REPL_JS_BANNER":BANNER,
            "NODE_REPL_TRUSTED_SERVICES":r#"{"sky":"@oai/sky/service"}"#,
            "NODE_REPL_UNTRUSTED_ENV_ALLOWLIST":"CUA_REPL_ENABLED_SURFACES",
            "NODE_REPL_NATIVE_PIPE_CONNECT_TIMEOUT_MS":"5000", "NODE_REPL_ENABLE_AUDIO":"0",
            "NODE_REPL_INSTRUCTIONS_USE_CASE_COMPUTER_USE":"Control desktop apps on macOS through Computer Use.",
            "SKY_CUA_SERVICE_PATH":self.service,"SKY_ENABLE_AUDIO":"0",
            "BROWSER_USE_TINYSKY_ENABLED":"1", "BROWSER_USE_CODEX_APP_BUILD_FLAVOR":"prod",
            "BROWSER_USE_CODEX_APP_VERSION":self.version, "CUA_REPL_ENABLED_SURFACES":"computer"
        });
        let mut config = format!(
            r#"check_for_update_on_startup = false
cli_auth_credentials_store = "file"
mcp_oauth_credentials_store = "file"
[analytics]
enabled = false
[feedback]
enabled = false
[mcp_servers.cua_repl]
command = {}
cwd = {}
[mcp_servers.cua_repl.env]
"#,
            json!(self.repl),
            json!(cwd)
        );
        for (k, v) in env.as_object()? {
            config.push_str(&format!("{k} = {v}\n"));
        }
        fs::write(cwd.join("config.toml"), config).ok()?;
        let mut cmd = Command::new(self.cli);
        cmd.args(["app-server", "--listen", "stdio://"])
            .current_dir(&cwd)
            .env_clear()
            .env("HOME", &cwd)
            .env("CODEX_HOME", &cwd)
            .env("PATH", path)
            .env("USER", user)
            .env("TMPDIR", tmp)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        process_util::configure_process_group(&mut cmd);
        let mut child = cmd.spawn().ok()?;
        let stdout = child.stdout.take()?;
        let (tx, rx) = mpsc::sync_channel(4);
        std::thread::spawn(move || {
            let mut input = BufReader::new(stdout);
            loop {
                let mut frame = Vec::new();
                if !matches!(input.by_ref().take(FRAME_LIMIT).read_until(b'\n',&mut frame), Ok(n) if n>0)
                    || frame.last() != Some(&b'\n')
                {
                    break;
                }
                let Ok(msg) = serde_json::from_slice::<Value>(&frame) else {
                    break;
                };
                if msg.get("id").is_some() && tx.send(msg).is_err() {
                    break;
                }
            }
        });
        Some(Broker {
            child,
            rx,
            dir,
            tid: String::new(),
            last: Instant::now(),
            serial: 0,
        })
    }
}

struct Broker {
    child: Child,
    rx: mpsc::Receiver<Value>,
    dir: tempfile::TempDir,
    tid: String,
    serial: u64,
    last: Instant,
}

impl Drop for Broker {
    fn drop(&mut self) {
        self.child.stdin.take();
        process_util::kill_process_group(&mut self.child, Duration::from_millis(120));
    }
}

#[derive(Copy, Clone, Debug)]
enum Problem {
    Unavailable,
    Denied,
    Interrupted,
    Stale,
    Inactive,
    NoWindow,
    Cancelled,
}
type Attempt<T> = Result<T, Problem>;

struct Request<'a> {
    ctx: &'a ToolContext,
    cancelled: &'a dyn Fn() -> bool,
    action: &'a str,
    app: &'a str,
}

impl Request<'_> {
    fn check(&self) -> Attempt<()> {
        if (self.cancelled)() {
            Err(Problem::Cancelled)
        } else {
            Ok(())
        }
    }

    // Accept only a typed request for the actual app. Never mirror a web sign-in,
    // free-form fields, a "remember always" grant, or a different permission.
    fn ask(&self, p: &Value) -> bool {
        let meta = &p["_meta"];
        let Some(id) = meta.pointer("/tool_params/app").and_then(Value::as_str) else {
            return false;
        };
        if p["mode"] != "form"
            || p["serverName"] != "cua_repl"
            || p["requestedSchema"] != json!({"type":"object","properties":{}})
            || meta["codex_approval_kind"] != "mcp_tool_call"
            || meta["connector_name"] != "Computer Use"
            || meta["tool_name"] != "get_app_state"
            || meta["tool_params"] != json!({"app":id})
            || !id.eq_ignore_ascii_case(self.app)
            || id.is_empty()
            || id.len() > 256
            || !id
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b".-_".contains(&c))
        {
            return false;
        }
        let Some(cb) = &self.ctx.desktop_approval else {
            return false;
        };
        let copy = strings(self.ctx.locale);
        let args = json!({"action":"codex_app_access", "app":id, "requested_action":self.action, "backend":NAME});
        cb(
            &ComputerTool.spec(),
            &args,
            &format!("{} · {id}", copy.access),
        )
    }
}

impl Broker {
    fn send(&mut self, msg: Value) -> Attempt<()> {
        let mut buf = serde_json::to_vec(&msg).map_err(|_| Problem::Interrupted)?;
        buf.push(b'\n');
        self.child
            .stdin
            .as_mut()
            .ok_or(Problem::Interrupted)?
            .write_all(&buf)
            .map_err(|_| Problem::Interrupted)
    }

    fn call(
        &mut self,
        req: &Request<'_>,
        method: &str,
        params: Value,
        seconds: u64,
    ) -> Attempt<Value> {
        req.check()?;
        self.serial += 1;
        let id = self.serial;
        self.send(json!({"id":id,"method":method,"params":params}))?;
        let mut deadline = Instant::now() + Duration::from_secs(seconds);
        let mut requested = false;
        loop {
            req.check()?;
            if Instant::now() >= deadline {
                return Err(Problem::Interrupted);
            }
            let msg = match self.rx.recv_timeout(Duration::from_millis(50)) {
                Ok(v) => v,
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(_) => return Err(Problem::Interrupted),
            };
            if let Some(m) = msg.get("method") {
                if m != "mcpServer/elicitation/request"
                    || requested
                    || self.tid.is_empty()
                    || msg["params"]["threadId"] != self.tid
                {
                    return Err(Problem::Denied);
                }
                requested = true;
                let before = Instant::now();
                let accepted = req.ask(&msg["params"]);
                deadline += before.elapsed();
                req.check()?;
                let outcome = if accepted {
                    json!({"action":"accept","content":{}})
                } else {
                    json!({"action":"decline","content":null})
                };
                self.send(json!({"id":msg["id"],"result":outcome}))?;
                if !accepted {
                    return Err(Problem::Denied);
                }
                continue;
            }
            if msg["id"] != id {
                return Err(Problem::Interrupted);
            }
            if msg["error"].is_object() {
                return Err(Problem::Interrupted);
            }
            return msg.get("result").cloned().ok_or(Problem::Interrupted);
        }
    }

    fn initialize(&mut self, req: &Request<'_>) -> Attempt<()> {
        self.call(
            req,
            "initialize",
            json!({"capabilities":{"experimentalApi":true},
            "clientInfo":{"name":"nola","title":"Nola","version":env!("CARGO_PKG_VERSION")}}),
            8,
        )?;
        self.send(json!({"method":"initialized","params":{}}))?;
        let result = self.call(
            req,
            "thread/start",
            json!({"ephemeral":true,"sandbox":"read-only",
            "approvalPolicy":"on-request","cwd":self.dir.path()}),
            10,
        )?;
        self.tid = result
            .pointer("/thread/id")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or(Problem::Unavailable)?
            .to_owned();
        Ok(())
    }

    fn dispatch(&mut self, req: &Request<'_>, input: &Value) -> Attempt<Value> {
        if req.action == "list_apps" {
            return self.invoke(&Request { app: "", ..*req }, input);
        }
        // Resolve display names before asking for access. Only a bundle ID may
        // cross the approval boundary, even if two apps have the same name.
        let resolved;
        let id = if req.app.contains('.') && req.app.is_ascii() && !req.app.contains(' ') {
            req.app
        } else {
            resolved = self.invoke(
                &Request { app: "", ..*req },
                &json!({"action":"resolve","app":req.app}),
            )?;
            resolved["application"].as_str().ok_or(Problem::Inactive)?
        };
        let mut target = input.clone();
        target["app"] = json!(id);
        let receipt = self.invoke(&Request { app: id, ..*req }, &target)?;
        if !receipt["application"]
            .as_str()
            .is_some_and(|a| a.eq_ignore_ascii_case(id))
        {
            return Err(Problem::Interrupted);
        }
        Ok(receipt)
    }

    fn invoke(&mut self, req: &Request<'_>, input: &Value) -> Attempt<Value> {
        // Frame the result with a fresh nonce. A window's untrusted AX text or
        // the broker's implicit documentation must not become control messages.
        let token = format!("nola-{}:", nola_types::new_id());
        let encoded =
            BASE64.encode(serde_json::to_vec(&json!({"input":input, "token":token})).unwrap());
        let code = include_str!("codex_app.js").replace("__NOLA_BASE64__", &encoded);
        let result = self.call(
            req,
            "mcpServer/tool/call",
            json!({
                "threadId":self.tid,"server":"cua_repl","tool":"js",
                "arguments":{"code":code,"title":"Nola · Computer Use","timeout_ms":120000}
            }),
            35,
        )?;
        if result["isError"] == true {
            return Err(Problem::Interrupted);
        }
        let content = result["content"].as_array().ok_or(Problem::Interrupted)?;
        let mut receipt: Value = content
            .iter()
            .filter_map(|c| c.get("text")?.as_str()?.strip_prefix(&token))
            .find_map(|s| serde_json::from_str(s).ok())
            .ok_or(Problem::Interrupted)?;
        match receipt["outcome"].as_str() {
            Some("inactive") => return Err(Problem::Inactive),
            Some("no_window") => return Err(Problem::NoWindow),
            Some("stale") => return Err(Problem::Stale),
            Some("ok") => {}
            _ => return Err(Problem::Interrupted),
        }
        if input["capture"] == true && receipt["post_action_screenshot"] != false {
            if let Some(pic) = content.iter().rev().find(|v| v["type"] == "image") {
                receipt["image"] = pic["data"].clone();
            }
        }
        Ok(receipt)
    }
}

fn execute(req: &Request<'_>, input: &Value) -> Attempt<ToolExecutionResult> {
    req.check()?;
    let session = &req.ctx.desktop;
    let mut slot = loop {
        match session.0.try_lock() {
            Ok(g) => break g,
            Err(std::sync::TryLockError::Poisoned(e)) => break e.into_inner(),
            Err(_) => {
                req.check()?;
                std::thread::sleep(Duration::from_millis(35));
            }
        }
    };
    if slot.is_none() {
        let runtime = Runtime::installed().ok_or(Problem::Unavailable)?;
        req.check()?;
        let mut broker = runtime.start().ok_or(Problem::Unavailable)?;
        broker.initialize(req)?;
        let id = broker.child.id();
        *slot = Some(broker);
        let owner = Arc::downgrade(session);
        std::thread::spawn(move || {
            let mut wait = LIFETIME;
            loop {
                std::thread::sleep(wait);
                let Some(owner) = owner.upgrade() else { break };
                let Ok(mut slot) = owner.0.lock() else { break };
                let Some(broker) = slot.as_ref().filter(|b| b.child.id() == id) else {
                    break;
                };
                wait = LIFETIME.saturating_sub(broker.last.elapsed());
                if wait.is_zero() {
                    *slot = None;
                    break;
                }
            }
        });
    }
    let broker = slot.as_mut().ok_or(Problem::Interrupted)?;
    let result = broker.dispatch(req, input);
    broker.last = Instant::now();
    if matches!(
        result,
        Err(Problem::Interrupted | Problem::Denied | Problem::Cancelled)
    ) {
        *slot = None;
    }
    drop(slot);
    let mut output = result?;
    let mut media = vec![];
    if let Some(encoded) = output
        .as_object_mut()
        .and_then(|o| o.remove("image"))
        .and_then(|v| v.as_str().map(String::from))
    {
        if let Some(pic) = image_attachment(&encoded, input, &mut output) {
            media.push(pic)
        }
    }
    if input["capture"] == true && media.is_empty() {
        if req.action == "screenshot_window" {
            return Err(Problem::Interrupted);
        }
        output["post_action_screenshot"] = json!(false);
    }
    let req_id = NEXT_REQ_ID.fetch_add(1, Ordering::Relaxed);
    output["ok"] = json!(true);
    output["req_id"] = json!(req_id);
    output["backend"] = json!(NAME);
    let mut answer = ToolExecutionResult::ok_structured(output, strings(req.ctx.locale).done);
    answer.media = media;
    Ok(answer)
}

fn image_attachment(encoded: &str, input: &Value, output: &mut Value) -> Option<MediaAttachment> {
    let bytes = BASE64.decode(encoded).ok()?;
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(72 << 20);
    reader.limits(limits);
    let original = reader.decode().ok()?;
    let width = input["width"].as_u64()?.clamp(320, 4096) as u32;
    let pic = original.resize(
        width.min(original.width()),
        4096,
        image::imageops::FilterType::Triangle,
    );
    let mut png = std::io::Cursor::new(Vec::new());
    pic.write_to(&mut png, image::ImageFormat::Png).ok()?;
    let bytes = png.into_inner();
    if bytes.len() > 8 << 20 {
        return None;
    }
    output["coordinate_space"] = json!({"scope":"window","image_width":pic.width(),"image_height":pic.height(),
        "original_width":original.width(),"original_height":original.height()});
    Some(MediaAttachment {
        sha256: sha256_hex(&bytes),
        raw_bytes_len: bytes.len(),
        document: None,
        bytes_base64: BASE64.encode(bytes),
        mime_type: "image/png".into(),
        filename: "window.png".into(),
    })
}

fn key_name(key: &str) -> Option<String> {
    let k = key.to_ascii_lowercase();
    let k = match k.as_str() {
        "command" | "cmd" | "super" => "super",
        "option" | "alt" => "alt",
        "ctrl" | "control" => "ctrl",
        "shift" => "shift",
        "return" | "enter" => "Return",
        "esc" | "escape" => "Escape",
        "backspace" => "BackSpace",
        "tab" => "Tab",
        "space" => "space",
        "up" => "Up",
        "down" => "Down",
        "left" => "Left",
        "right" => "Right",
        _ if k.len() == 1 && k.as_bytes()[0].is_ascii_alphanumeric() => &k,
        _ => return None,
    };
    Some(k.to_owned())
}

fn prepare(req: &Request<'_>, params: &Value) -> Option<Value> {
    let mut input = json!({"app":req.app,"action":req.action,"limit":params["max_elements"].as_u64().unwrap_or(200).clamp(1,300),
        "capture":params["include_screenshot"].as_bool().or_else(||params["screenshot"].as_bool()).unwrap_or(false)
            || req.action=="screenshot_window","width":params["max_width"].as_u64().unwrap_or(1280)});
    // Screen rectangles, user paths, window filters and non-default keyboard
    // options have native semantics. Never reinterpret them as a window index.
    let keys = params.as_object()?.keys();
    if keys.into_iter().any(|k| {
        !matches!(
            k.as_str(),
            "app"
                | "element_id"
                | "max_width"
                | "max_apps"
                | "max_elements"
                | "include_background"
                | "include_screenshot"
                | "screenshot"
                | "key"
                | "keys"
                | "text"
                | "value"
        )
    }) {
        return None;
    }
    if req.action == "list_apps" {
        if params["include_background"].as_bool() == Some(true) || input["capture"] == true {
            return None;
        }
        input["limit"] = json!(params["max_apps"].as_u64().unwrap_or(100).clamp(1, 150));
        return Some(input);
    }
    if req.app.is_empty()
        || req.app.len() > 256
        || req.app.contains(['/', '\\'])
        || req.app.chars().any(char::is_control)
    {
        return None;
    }
    match req.action {
        "accessibility_snapshot" | "observe" | "read_text" | "screenshot_window" => {
            return Some(input)
        }
        "click_element" | "set_element_value" => {
            let mut parts = params["element_id"]
                .as_str()?
                .strip_prefix("cua:")?
                .split(':');
            let lease = parts.next()?;
            if lease.len() > 80
                || !lease
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'-')
            {
                return None;
            }
            input["element"] = json!(true);
            input["lease"] = json!(lease);
            input["index"] = json!(parts.next()?.parse::<u32>().ok()?);
            if parts.next().is_some() {
                return None;
            }
            if req.action == "set_element_value" {
                input["value"] = json!(params["value"].as_str().filter(|s| s.len() <= 16384)?);
            }
        }
        "type_text" => {
            input["text"] = json!(params["text"]
                .as_str()
                .filter(|s| !s.is_empty() && s.len() <= 16384)?)
        }
        "press_key" => input["key"] = json!(key_name(params["key"].as_str()?)?),
        "hotkey" => {
            let keys = params["keys"]
                .as_array()?
                .iter()
                .map(|v| key_name(v.as_str()?))
                .collect::<Option<Vec<_>>>()?;
            if !(2..=5).contains(&keys.len())
                || !keys[..keys.len() - 1]
                    .iter()
                    .all(|s| matches!(s.as_str(), "super" | "alt" | "shift" | "ctrl"))
            {
                return None;
            }
            input["key"] = json!(keys.join("+"));
        }
        _ => return None,
    }
    input["mutating"] = json!(true);
    Some(input)
}

/// None means no supported provider for this exact operation. Never return
/// None after an authorization prompt, an input, or an uncertain receipt.
pub fn try_codex(
    ctx: &ToolContext,
    args: &Value,
    cancelled: impl Fn() -> bool,
) -> Option<ToolExecutionResult> {
    let raw = args["action"].as_str()?;
    let action = raw.strip_prefix("computer_").unwrap_or(raw);
    let params = merge_computer_params(args);
    let element = params["element_id"]
        .as_str()
        .is_some_and(|v| v.starts_with("cua:"));
    let app = params["app"].as_str().unwrap_or_default().trim();
    let req = Request {
        ctx,
        action,
        app,
        cancelled: &cancelled,
    };
    let result = match prepare(&req, &params) {
        Some(input) => execute(&req, &input),
        None if element => Err(Problem::Stale),
        None => return None,
    };
    let copy = strings(ctx.locale);
    let error = match result {
        Ok(v) => return Some(v),
        Err(Problem::Unavailable) if !element => return None,
        Err(Problem::Unavailable | Problem::Stale) => copy.stale,
        Err(Problem::Denied) => copy.denied,
        Err(Problem::Interrupted) => copy.unknown,
        Err(Problem::Inactive) => copy.inactive,
        Err(Problem::NoWindow) => copy.no_window,
        Err(Problem::Cancelled) => copy.cancelled,
    };
    Some(guided_error(
        error,
        Some(
            json!({"backend":NAME, "req_id":NEXT_REQ_ID.fetch_add(1,Ordering::Relaxed),
        "do_not_replay":true}),
        ),
    ))
}

struct Copy {
    access: &'static str,
    done: &'static str,
    denied: &'static str,
    unknown: &'static str,
    stale: &'static str,
    inactive: &'static str,
    no_window: &'static str,
    cancelled: &'static str,
}

fn strings(locale: &str) -> Copy {
    let [access, done, denied, unknown, stale, inactive, no_window, cancelled] = match locale {
        "zh-Hans" => [
            "允许 Codex Computer Use 访问此应用？",
            "已通过 Codex 操作电脑",
            "未授权 Codex Computer Use 访问此应用。",
            "没有收到电脑操作回执。请先检查界面，避免重复操作。",
            "控件已变化，请重新获取应用界面。",
            "未找到唯一匹配的运行中应用，请先查看应用列表。",
            "应用正在运行，但没有可用窗口。请先打开或恢复窗口。",
            "已取消电脑操作。",
        ],
        "zh-Hant" => [
            "允許 Codex Computer Use 存取此應用程式？",
            "已透過 Codex 操作電腦",
            "未授權 Codex Computer Use 存取此應用程式。",
            "未收到電腦操作回執。請先檢查畫面，避免重複操作。",
            "控制項已改變，請重新取得應用程式畫面。",
            "找不到唯一符合的執行中應用程式，請先檢視應用程式清單。",
            "應用程式正在執行，但沒有可用視窗。請先開啟或還原視窗。",
            "已取消電腦操作。",
        ],
        "ja" => [
            "Codex Computer Use にこのアプリへのアクセスを許可しますか？",
            "Codex で操作しました",
            "このアプリへのアクセスは許可されませんでした。",
            "操作結果を確認できません。操作を繰り返す前に画面を確認してください。",
            "項目が変わりました。画面を再取得してください。",
            "実行中のアプリを特定できません。一覧を確認してください。",
            "アプリは実行中です。ウインドウを開くか、最小化を解除してください。",
            "操作をキャンセルしました。",
        ],
        "ko" => [
            "Codex Computer Use가 이 앱에 접근하도록 허용할까요?",
            "Codex 작업 완료",
            "이 앱에 대한 접근이 허용되지 않았습니다.",
            "작업 결과를 받지 못했습니다. 중복 실행을 방지하려면 화면을 먼저 확인하세요.",
            "요소가 변경되었습니다. 화면을 다시 확인하세요.",
            "실행 중인 앱을 식별할 수 없습니다. 앱 목록을 확인하세요.",
            "앱이 실행 중이지만 사용할 수 있는 창이 없습니다. 창을 열거나 복원하세요.",
            "작업이 취소되었습니다.",
        ],
        "de" => [
            "Darf Codex Computer Use auf diese App zugreifen?",
            "Aktion über Codex abgeschlossen",
            "Zugriff auf diese App nicht genehmigt.",
            "Keine Bestätigung erhalten. Vor einer Wiederholung den Bildschirm prüfen.",
            "Das Element hat sich geändert. Ansicht erneut abrufen.",
            "Keine eindeutige laufende App gefunden. App-Liste prüfen.",
            "Die App läuft. Öffne ein Fenster oder stelle es wieder her.",
            "Aktion abgebrochen.",
        ],
        "es" => [
            "¿Permitir que Codex Computer Use acceda a esta aplicación?",
            "Acción de Codex completada",
            "No se autorizó el acceso a esta aplicación.",
            "No llegó la confirmación. Comprueba la pantalla antes de repetir la acción.",
            "El elemento ha cambiado. Actualiza la vista.",
            "No se identificó una única aplicación en ejecución. Revisa la lista.",
            "La aplicación está en ejecución. Abre o restaura una ventana para continuar.",
            "Acción cancelada.",
        ],
        "fr" => [
            "Autoriser Codex Computer Use à accéder à cette application ?",
            "Action effectuée avec Codex",
            "Accès à cette application non autorisé.",
            "Aucune confirmation reçue. Vérifiez l’écran avant de répéter l’action.",
            "L’élément a changé. Actualisez la vue.",
            "Impossible d’identifier une seule application ouverte. Consultez la liste.",
            "L’application est en cours d’exécution. Ouvrez ou restaurez une fenêtre.",
            "Action annulée.",
        ],
        "ru" => [
            "Разрешить Codex Computer Use доступ к приложению?",
            "Действие в Codex выполнено",
            "Доступ к приложению не разрешён.",
            "Нет подтверждения. Проверьте экран, прежде чем повторять действие.",
            "Элемент изменился. Обновите снимок интерфейса.",
            "Не удалось однозначно определить открытое приложение. Проверьте список.",
            "Приложение запущено. Откройте или восстановите его окно.",
            "Действие отменено.",
        ],
        "pt-BR" => [
            "Permitir que o Codex Computer Use acesse este aplicativo?",
            "Concluído com Codex Computer Use",
            "O acesso a este aplicativo não foi aprovado.",
            "Sem confirmação do Computer Use. Verifique a tela antes de repetir qualquer ação.",
            "Este controle mudou. Observe o aplicativo novamente.",
            "Nenhum aplicativo em execução único correspondeu. Verifique a lista primeiro.",
            "O aplicativo está em execução. Abra ou restaure uma janela para continuar.",
            "Ação no computador cancelada.",
        ],
        "ar" => [
            "هل تسمح لـ Codex Computer Use بالوصول إلى هذا التطبيق؟",
            "تم التنفيذ عبر Codex Computer Use",
            "لم تتم الموافقة على الوصول إلى هذا التطبيق.",
            "لم يصل تأكيد من Computer Use. افحص الشاشة قبل تكرار أي إجراء.",
            "تغيّر عنصر التحكم هذا. أعد فحص واجهة التطبيق.",
            "لم يتم تحديد تطبيق واحد قيد التشغيل. تحقّق من قائمة التطبيقات أولاً.",
            "التطبيق قيد التشغيل. افتح نافذة أو استعدها للمتابعة.",
            "تم إلغاء إجراء الحاسوب.",
        ],
        "it" => [
            "Consentire a Codex Computer Use di accedere a questa app?",
            "Completato con Codex Computer Use",
            "L'accesso a questa app non è stato approvato.",
            "Nessuna conferma da Computer Use. Controlla lo schermo prima di ripetere l'azione.",
            "Questo controllo è cambiato. Osserva di nuovo l'app.",
            "Nessuna app in esecuzione univoca trovata. Controlla prima l'elenco delle app.",
            "L'app è in esecuzione. Apri o ripristina una finestra per continuare.",
            "Azione sul computer annullata.",
        ],
        "hi" => [
            "क्या Codex Computer Use को इस ऐप तक पहुँच की अनुमति दें?",
            "Codex Computer Use के साथ पूरा हुआ",
            "इस ऐप तक पहुँच स्वीकृत नहीं हुई।",
            "Computer Use से कोई पुष्टि नहीं मिली। कोई भी क्रिया दोहराने से पहले स्क्रीन जांचें।",
            "यह नियंत्रण बदल गया है। ऐप को फिर से देखें।",
            "कोई एकल चलता हुआ ऐप मेल नहीं खाया। पहले ऐप सूची जांचें।",
            "ऐप चल रहा है। जारी रखने के लिए एक विंडो खोलें या पुनर्स्थापित करें।",
            "कंप्यूटर क्रिया रद्द की गई।",
        ],
        "id" => [
            "Izinkan Codex Computer Use mengakses aplikasi ini?",
            "Selesai dengan Codex Computer Use",
            "Akses ke aplikasi ini tidak disetujui.",
            "Tidak ada konfirmasi dari Computer Use. Periksa layar sebelum mengulangi tindakan.",
            "Kontrol ini telah berubah. Amati aplikasi lagi.",
            "Tidak ada aplikasi berjalan yang cocok secara unik. Periksa daftar aplikasi terlebih dahulu.",
            "Aplikasi sedang berjalan. Buka atau pulihkan jendela untuk melanjutkan.",
            "Tindakan komputer dibatalkan.",
        ],
        _ => [
            "Allow Codex Computer Use to access this app?",
            "Completed with Codex Computer Use",
            "Access to this app was not approved.",
            "No receipt from Computer Use. Inspect the screen before repeating any action.",
            "This control has changed. Observe the app again.",
            "No unique running app matched. Check the app list first.",
            "The app is running. Open or restore a window to continue.",
            "Computer action cancelled.",
        ],
    };
    Copy {
        access,
        done,
        denied,
        unknown,
        stale,
        inactive,
        no_window,
        cancelled,
    }
}
