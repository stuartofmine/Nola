// SPDX-License-Identifier: AGPL-3.0-only
//! Local service configuration lives in the user vault. The service manager only sees
//! the binary, a fixed subcommand and the home directory. No shell evaluates a pairing.
use super::*;
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

#[path = "service/sharing.rs"]
mod sharing;

#[cfg(unix)]
#[path = "service/unix.rs"]
mod platform;
#[cfg(windows)]
#[path = "service/windows.rs"]
mod platform;

#[derive(Serialize, Deserialize)]
struct Profile {
    args: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    bot_database: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    published: Vec<BotProfile>,
    enabled: bool,
    desktop: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Import {
    #[serde(default)]
    command: String,
    address: Option<String>,
    code: Option<String>,
    fingerprint: Option<String>,
    slots: Option<usize>,
    tasks: Option<String>,
    source: Option<String>,
    #[serde(default)]
    share_bots: Vec<sharing::Choice>,
}

fn read_input<T: serde::de::DeserializeOwned>() -> Result<T, String> {
    let mut bytes = Zeroizing::new(Vec::new());
    std::io::stdin().take(16385).read_to_end(&mut bytes).map_err(err)?;
    if bytes.len() > 16384 {
        return Err("Pairing too large".into());
    }
    serde_json::from_slice(&bytes).map_err(|_| "Invalid pairing input".into())
}

fn profile(input: &[String], preview: bool, desktop: bool) -> Result<Profile, String> {
    let mut args = input.to_vec();
    let mut publication = None;
    if args.first().is_some_and(|a| a == "--pair") && !preview {
        args = code::interactive(&args)?;
    }
    if args == ["--stdin"] {
        let import: Import = read_input()?;
        // Check the local owner's exact choices before consuming a one-time code.
        if !import.share_bots.is_empty() {
            if preview || !desktop { return Err(messages::options().into()); }
            publication = Some(sharing::select(
                import.share_bots,
                import.source.as_deref().unwrap_or_default(),
                import.tasks.as_deref().unwrap_or_default(),
                None,
            )?);
        }
        if let Some(pin) = import.code {
            if !import.command.is_empty() || (!preview && import.fingerprint.is_none()) {
                return Err("Invalid pairing".into());
            }
            if !preview
                && (!matches!(import.slots, Some(1..=32))
                    || !matches!(import.tasks.as_deref(), Some("all" | "models" | "commands")))
            {
                return Err("Invalid worker options".into());
            }
            #[cfg(windows)]
            if !preview && import.tasks.as_deref() != Some("models") {
                if import.slots != Some(1) {
                    return Err("Windows command jobs require one slot".into());
                }
                windows_sandbox::check()?;
            }
            args = code::exchange(
                import.address.as_deref().ok_or("Missing host")?,
                &Zeroizing::new(pin),
                preview,
                import.source.as_deref(),
                import.fingerprint.as_deref(),
            )
            .ok_or("Pairing failed")?;
        } else {
            let mut parts = import.command.split_ascii_whitespace();
            if parts.next() != Some("nola") || parts.next() != Some("worker") {
                return Err("Invalid pairing command".into());
            }
            args = parts.map(str::to_owned).collect();
            let mut seen = std::collections::BTreeSet::new();
            for pair in args.chunks(2) {
                if pair.len() != 2
                    || !matches!(
                        pair[0].as_str(),
                        "--host"
                            | "--token"
                            | "--trust"
                            | "--model-source"
                            | "--os"
                            | "--slots"
                            | "--cap"
                    )
                    || !seen.insert(pair[0].clone())
                    || pair[1].starts_with('-')
                    || pair[1].chars().any(char::is_control)
                {
                    return Err("Unexpected pairing parameter".into());
                }
            }
            if seen.len() != 7 {
                return Err("Incomplete pairing command".into());
            }
        }
        let original = parse_worker_args(&args, BotStore::Inspect)?;
        if !matches!(original.caps[0].as_str(), "gui" | "headless" | "default")
            || !original.token.starts_with("nola_wrk_")
            || original.token.len() != 57
        {
            return Err("Invalid pairing".into());
        }
        if !preview {
            if import.source.as_deref() != Some(original.model_source.as_str()) {
                return Err("Model source differs from pairing".into());
            }
            let slots = import.slots.ok_or("Missing slots")?;
            if !(1..=32).contains(&slots) {
                return Err("Invalid slots".into());
            }
            let pos = args.iter().position(|s| s == "--slots").unwrap();
            args[pos + 1] = slots.to_string();
            args.extend(["--tasks".into(), import.tasks.ok_or("Missing task scope")?]);
        }
    }
    if args.iter().any(|arg| arg == "--relay-stdin") {
        return Err(messages::options().into());
    }
    if args.iter().any(|arg| arg == "--once") {
        return Err("Services cannot use --once".into());
    }
    let store = if preview { BotStore::Inspect } else { BotStore::Local };
    let cfg = parse_worker_args(&args, store)?;
    if cfg.pin.is_none() {
        return Err("Install requires a TLS pairing command".into());
    }
    if !args
        .iter()
        .any(|s| s == "--token" || s.starts_with("--token="))
    {
        args.extend(["--token".into(), cfg.token]);
    }
    if !args
        .iter()
        .any(|s| s == "--host" || s.starts_with("--host="))
    {
        return Err("Install requires an explicit host".into());
    }
    if cfg.config_path.is_some_and(|v| !v.is_absolute()) || !cfg.work_dir.is_absolute() {
        return Err("Service paths must be absolute".into());
    }
    let (bot_database, published) = publication.unwrap_or((cfg.bot_database, cfg.shared_bots));
    Ok(Profile { args, bot_database, published, enabled: false, desktop })
}

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}
fn home() -> Result<PathBuf, String> {
    let root = crate::config::default_home_dir();
    if !root.is_absolute() {
        return Err("Invalid worker home".into());
    }
    Ok(root)
}

fn dir() -> Result<PathBuf, String> {
    let path = home()?.join(".nola/worker-service");
    fs::create_dir_all(&path).map_err(err)?;
    if !path.symlink_metadata().map_err(err)?.is_dir() {
        return Err("Invalid service directory".into());
    }
    Ok(path)
}

fn vault() -> Result<Arc<nola_store::Vault>, String> {
    nola_store::Vault::open_shared(&dir()?.join("profile.vault")).map_err(err)
}
const PROFILE: &str = "service_v1";
fn load() -> Result<Option<Profile>, String> {
    if !home()?
        .join(".nola/worker-service/profile.vault")
        .try_exists()
        .map_err(err)?
    {
        return Ok(None);
    }
    vault()?
        .get_secret(PROFILE)
        .map_err(err)?
        .map(|raw| {
            serde_json::from_str(&Zeroizing::new(raw)).map_err(|_| "Invalid service profile".into())
        })
        .transpose()
}
fn save(p: &Profile) -> Result<(), String> {
    let data = Zeroizing::new(serde_json::to_string(p).map_err(err)?);
    vault()?.set_secret(PROFILE, &data).map_err(err)
}

fn file(name: &str) -> Result<fs::File, String> {
    let mut opts = fs::OpenOptions::new();
    opts.create(true).truncate(false).read(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let f = opts.open(dir()?.join(name)).map_err(err)?;
    if !f.metadata().map_err(err)?.is_file() {
        return Err("Invalid service file".into());
    }
    Ok(f)
}
fn running() -> Result<bool, String> {
    match file("supervisor.lock")?.try_lock() {
        Ok(()) => Ok(false),
        Err(std::fs::TryLockError::WouldBlock) => Ok(true),
        Err(e) => Err(err(e)),
    }
}

// Reading the indicator must not create a service directory, open the vault,
// or start a CLI process. A leftover heartbeat does not prove liveness.
fn read_service_file(dir: &Path, name: &str) -> Option<fs::File> {
    let path = dir.join(name);
    if !path.symlink_metadata().ok()?.is_file() { return None; }
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(0x0020_0000); // FILE_FLAG_OPEN_REPARSE_POINT
    }
    let f = options.open(path).ok()?;
    f.metadata().ok()?.is_file().then_some(f)
}

fn recent_health(dir: &Path) -> Option<Value> {
    let heartbeat = read_service_file(dir, "heartbeat.json")?;
    let health: Value = serde_json::from_reader(heartbeat.take(1024)).ok()?;
    let age = nola_types::now_ms().checked_sub(health["at"].as_i64()?)?;
    (0..30_000).contains(&age).then_some(health)
}

pub(crate) fn desktop_worker_slots() -> Option<u64> {
    let dir = home().ok()?.join(".nola/worker-service");
    if !dir.symlink_metadata().ok()?.is_dir() { return None; }
    let slots = recent_health(&dir)?["busy"].as_u64().unwrap_or_default();
    let lock = read_service_file(&dir, "supervisor.lock")?;
    if !matches!(lock.try_lock(), Err(std::fs::TryLockError::WouldBlock)) { return None; }
    Some(slots)
}

fn summary(p: &Profile, live: bool) -> Result<Value, String> {
    let cfg = parse_worker_args(&p.args, BotStore::Inspect)?;
    let pin = cfg.pin.ok_or("Missing trust pin")?;
    let cert = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(&pin.certificate)
        .map_err(|_| "Invalid certificate")?;
    let health = if live { recent_health(&dir()?) } else { None };
    // Report the validated target, never an untrusted earlier --host argument.
    let host = health.as_ref().and_then(|health| health["host"].as_str()).map_or_else(|| format!("https://{}", pin.address), str::to_owned);
    let slots = health.map(|health| health["busy"].as_u64().unwrap_or_default());
    let connected = slots.is_some();
    Ok(
        json!({"installed":true,"enabled":p.enabled,"running":live,"connected":connected,"busy":slots.unwrap_or_default(),
        "host":host,"fingerprint":nola_types::sha256_hex(&cert),"source":cfg.model_source,"slots":cfg.slots,"tasks":cfg.tasks,"cap":cfg.caps[0],"desktop":p.desktop}),
    )
}

fn report(desktop: bool) -> Result<u8, String> {
    let value = match load()? {
        Some(p) => {
            let mut value = summary(&p, running()?)?;
            if desktop { p.desktop_sharing(&mut value); }
            value
        },
        None => json!({"installed":false,"enabled":false,"running":false,"connected":false}),
    };
    println!("{value}");
    Ok(0)
}

pub(super) fn handle(args: &[String]) -> Result<u8, String> {
    let action = args[0].as_str();
    let mut rest = args[1..].to_vec();
    if action == "supervise" {
        return supervise(Arc::new(AtomicBool::new(false)));
    }
    #[cfg(windows)]
    if action == "scm" {
        return platform::dispatch();
    }
    let desktop = rest.first().is_some_and(|v| v == "--desktop");
    if desktop {
        rest.remove(0);
    }
    if action == "preview" {
        let p = profile(&rest, true, desktop)?;
        // The proposed profile has not been installed. Only status reports a saved profile.
        let mut proposal = summary(&p, false)?;
        proposal["installed"] = Value::Bool(false);
        p.desktop_sharing(&mut proposal);
        println!("{proposal}");
        return Ok(0);
    }
    if action == "status" {
        if desktop && rest == ["--activity-only"] {
            let busy = desktop_worker_slots();
            println!("{}", json!({"connected": busy.is_some(), "busy": busy.unwrap_or(0)}));
            return Ok(0);
        }
        return report(desktop);
    }
    let gate = file("manage.lock")?;
    gate.try_lock()
        .map_err(|_| "Worker service is being updated")?;
    let current = load()?;
    if action == "install" {
        if current.is_some() {
            return Err("Worker already installed. Remove it before pairing again.".into());
        }
        let account = if rest.first().is_some_and(|s| s == "--account") && rest.len() > 1 {
            rest.remove(0);
            Some(rest.remove(0))
        } else {
            None
        };
        let p = profile(&rest, false, desktop)?;
        let mut cfg = parse_worker_args(&p.args, BotStore::Inspect)?;
        #[cfg(windows)]
        if cfg.tasks != "models" {
            windows_sandbox::check()?;
        }
        if cfg.model_source == "worker" && cfg.tasks != "commands" {
            runner::validate_config(&cfg)?;
        }
        let client = identity::client(cfg.pin.as_ref(), Duration::from_secs(10))?;
        identity::authenticate(&client, &mut cfg)?;
        save(&p)?;
        if let Err(e) = platform::install(&p, account) {
            vault()?.delete_secret(PROFILE).map_err(err)?;
            return Err(e);
        }
        return report(desktop);
    }
    if action != "share" && !rest.is_empty() {
        return Err("Unexpected service option".into());
    }
    let Some(mut p) = current else {
        if matches!(action, "stop" | "uninstall") {
            return report(desktop);
        }
        return Err("Worker is not installed".into());
    };
    if desktop && !p.desktop {
        return Err("Manage this service with nola worker".into());
    }
    match action {
        "share" => p.update_sharing(desktop, &rest)?,
        "start" => {
            if !running()? {
                p.startup()?;
                p.enabled = true;
                save(&p)?;
                if let Err(e) = platform::start(&p) {
                    p.enabled = false;
                    save(&p)?;
                    return Err(e);
                }
            }
        }
        "stop" | "uninstall" => {
            p.enabled = false;
            save(&p)?;
            platform::stop(&p)?;
            for _ in 0..100 {
                if !running()? {
                    break;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            if running()? {
                return Err("Worker is still stopping".into());
            }
            if action == "uninstall" {
                platform::uninstall(&p)?;
                vault()?.delete_secret(PROFILE).map_err(err)?;
            }
        }
        _ => return Err("Unknown worker service action".into()),
    }
    report(desktop)
}

fn supervise(stop: Arc<AtomicBool>) -> Result<u8, String> {
    let owner = file("supervisor.lock")?;
    owner.try_lock().map_err(|_| "Worker already running")?;
    #[cfg(unix)]
    for signal in [signal_hook::consts::SIGINT, signal_hook::consts::SIGTERM] {
        signal_hook::flag::register(signal, stop.clone()).map_err(err)?;
    }
    let health = dir()?.join("heartbeat.json");
    nola_store::atomic_write_restricted(&health, b"{}").map_err(err)?;
    #[cfg(windows)]
    if load()?.is_some_and(|p| p.desktop && p.enabled) {
        let flag = stop.clone();
        std::thread::spawn(move || {
            while !flag.load(Ordering::Acquire) {
                std::thread::sleep(Duration::from_secs(1));
                if !matches!(load(),Ok(Some(p)) if p.enabled) {
                    flag.store(true, Ordering::Release);
                    break;
                }
            }
        });
    }
    while !stop.load(Ordering::Acquire) {
        let Some(p) = load()?.filter(|p| p.enabled) else {
            break;
        };
        let mut cfg = p.startup()?;
        cfg.health = Some(health.clone());
        if run_supervisor(cfg, stop.clone()).is_ok() {
            break;
        }
        for _ in 0..40 {
            if stop.load(Ordering::Acquire) {
                break;
            }
            std::thread::sleep(Duration::from_millis(250));
        }
    }
    Ok(0)
}
