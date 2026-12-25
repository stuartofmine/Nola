// SPDX-License-Identifier: Apache-2.0
//! Local service configuration lives in the user vault. The service manager only sees
//! the binary, a fixed subcommand and the home directory. No shell evaluates a pairing.
use super::*;
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

#[cfg(unix)]
#[path = "service/unix.rs"]
mod platform;
#[cfg(windows)]
#[path = "service/windows.rs"]
mod platform;

#[derive(Serialize, Deserialize)]
struct Profile {
    args: Vec<String>,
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
}

fn profile_args(input: &[String], preview: bool) -> Result<Vec<String>, String> {
    let mut args = input.to_vec();
    if args.first().is_some_and(|a| a == "--pair") && !preview {
        args = code::interactive(&args)?;
    }
    if args == ["--stdin"] {
        let mut bytes = Zeroizing::new(Vec::new());
        std::io::stdin()
            .take(16385)
            .read_to_end(&mut bytes)
            .map_err(err)?;
        if bytes.len() > 16384 {
            return Err("Pairing too large".into());
        }
        let import: Import = serde_json::from_slice(&bytes).map_err(|_| "Invalid pairing input")?;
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
        let original = parse_worker_args(&args)?;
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
    if args.iter().any(|arg| arg == "--once") {
        return Err("Services cannot use --once".into());
    }
    let cfg = parse_worker_args(&args)?;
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
    Ok(args)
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

fn summary(p: &Profile, live: bool) -> Result<Value, String> {
    let cfg = parse_worker_args(&p.args)?;
    let pin = cfg.pin.ok_or("Missing trust pin")?;
    let cert = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(&pin.certificate)
        .map_err(|_| "Invalid certificate")?;
    let host = p
        .args
        .windows(2)
        .find(|a| a[0] == "--host")
        .map(|a| a[1].clone())
        .unwrap_or_else(|| format!("https://{}", pin.address));
    let health = if live {
        fs::read(dir()?.join("heartbeat.json"))
            .ok()
            .and_then(|v| serde_json::from_slice::<Value>(&v).ok())
            .unwrap_or_default()
    } else {
        Value::Null
    };
    let connected = health["at"]
        .as_i64()
        .is_some_and(|v| (0..30000).contains(&(nola_types::now_ms() - v)));
    Ok(
        json!({"installed":true,"enabled":p.enabled,"running":live,"connected":connected,"busy":health["busy"].as_u64().unwrap_or_default(),
        "host":host,"fingerprint":nola_types::sha256_hex(&cert),"source":cfg.model_source,"slots":cfg.slots,"tasks":cfg.tasks,"cap":cfg.caps[0],"desktop":p.desktop}),
    )
}

fn report() -> Result<u8, String> {
    let value = match load()? {
        Some(p) => summary(&p, running()?)?,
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
        let p = Profile {
            args: profile_args(&rest, true)?,
            enabled: false,
            desktop,
        };
        // The proposed profile has not been installed. Only status reports a saved profile.
        let mut proposal = summary(&p, false)?;
        proposal["installed"] = Value::Bool(false);
        println!("{proposal}");
        return Ok(0);
    }
    if action == "status" {
        return report();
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
        let p = Profile {
            args: profile_args(&rest, false)?,
            enabled: false,
            desktop,
        };
        let mut cfg = parse_worker_args(&p.args)?;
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
        return report();
    }
    if !rest.is_empty() {
        return Err("Unexpected service option".into());
    }
    let Some(mut p) = current else {
        if matches!(action, "stop" | "uninstall") {
            return report();
        }
        return Err("Worker is not installed".into());
    };
    if desktop && !p.desktop {
        return Err("Manage this service with nola worker".into());
    }
    match action {
        "start" => {
            if !running()? {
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
    report()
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
        let mut cfg = parse_worker_args(&p.args)?;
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
