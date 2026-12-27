// SPDX-License-Identifier: AGPL-3.0-only
use super::*;

fn label() -> Result<String, String> {
    let hash = nola_types::sha256_hex(home()?.as_os_str().as_encoded_bytes());
    Ok(format!("com.nola.worker.{}", &hash[..16]))
}
fn unit() -> Result<PathBuf, String> {
    let user = std::env::var_os("NOLA_REAL_HOME")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .filter(|v| v.is_absolute())
        .ok_or("Missing user home")?;
    if cfg!(target_os = "macos") {
        Ok(user
            .join("Library/LaunchAgents")
            .join(format!("{}.plist", label()?)))
    } else {
        let config = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|v| v.is_absolute())
            .unwrap_or_else(|| user.join(".config"));
        Ok(config
            .join("systemd/user")
            .join(format!("{}.service", label()?)))
    }
}
fn definition() -> Result<String, String> {
    let exe = std::env::current_exe().map_err(err)?;
    let home = home()?;
    let exe = exe.to_str().ok_or("Invalid executable path")?;
    let home = home.to_str().ok_or("Invalid home path")?;
    if [home, exe].iter().any(|s| s.chars().any(char::is_control)) {
        return Err("Invalid service path".into());
    }
    let label = label()?;
    if cfg!(target_os = "macos") {
        let xml = |s: &str| {
            s.replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;")
        };
        let exe = xml(exe);
        let home = xml(home);
        Ok(format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>Label</key><string>{label}</string>
<key>ProgramArguments</key><array><string>{exe}</string><string>worker</string><string>supervise</string></array>
<key>EnvironmentVariables</key><dict><key>NOLA_HOME</key><string>{home}</string>
<key>PATH</key><string>/usr/bin:/bin:/usr/sbin:/sbin:/opt/homebrew/bin:/usr/local/bin</string></dict>
<key>RunAtLoad</key><true/><key>KeepAlive</key><dict><key>SuccessfulExit</key><false/></dict>
<key>ThrottleInterval</key><integer>10</integer><key>ProcessType</key><string>Background</string>
</dict></plist>"#
        ))
    } else {
        let escape = |v: &str| {
            v.replace('\\', "\\\\")
                .replace('"', "\\\"")
                .replace('%', "%%")
        };
        let exe = escape(exe).replace('$', "$$");
        let home = escape(home);
        Ok(format!(
            r#"[Unit]
Description=Nola Worker {label}
[Service]
ExecStart="{exe}" worker supervise
Environment="NOLA_HOME={home}"
Restart=on-failure
RestartSec=10
KillMode=mixed
TimeoutStopSec=15
UMask=0077
[Install]
WantedBy=default.target
"#
        ))
    }
}
fn manager(args: &[&str]) -> Result<(), String> {
    let mut cmd = if cfg!(target_os = "macos") {
        Command::new("/bin/launchctl")
    } else {
        let mut c = Command::new("/usr/bin/systemctl");
        c.arg("--user");
        c
    };
    let output = cmd.args(args).output().map_err(err)?;
    if output.status.success() {
        Ok(())
    } else {
        Err(format!(
            "Worker manager {} failed: {}",
            args[0],
            String::from_utf8_lossy(&output.stderr).trim()
        ))
    }
}
fn domain() -> String {
    format!("gui/{}", unsafe { libc::geteuid() })
}
fn target() -> Result<String, String> {
    Ok(format!("{}/{}", domain(), label()?))
}
fn owned() -> Result<(), String> {
    let path = unit()?;
    if !path.symlink_metadata().map_err(err)?.is_file() {
        return Err("Unrecognized service definition".into());
    }
    let contents = fs::read_to_string(&path).map_err(err)?;
    let name = label()?;
    if !contents.contains(&format!("Nola Worker {name}"))
        && !contents.contains(&format!("<key>Label</key><string>{name}</string>"))
    {
        return Err("Unrecognized service definition".into());
    }
    Ok(())
}
pub(super) fn install(_: &Profile, _: Option<String>) -> Result<(), String> {
    let path = unit()?;
    fs::create_dir_all(path.parent().unwrap()).map_err(err)?;
    let bytes = definition()?;
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)
        .map_err(err)?;
    let res = (|| {
        f.write_all(bytes.as_bytes()).map_err(err)?;
        f.sync_all().map_err(err)?;
        if !cfg!(target_os = "macos") {
            manager(&["daemon-reload"])?;
        }
        Ok(())
    })();
    if res.is_err() {
        let _ = fs::remove_file(path);
    }
    res
}
pub(super) fn start(_: &Profile) -> Result<(), String> {
    owned()?;
    if cfg!(target_os = "macos") {
        let target = target()?;
        if manager(&["print", &target]).is_ok() {
            manager(&["kickstart", &target])
        } else {
            manager(&[
                "bootstrap",
                &domain(),
                unit()?.to_str().ok_or("Invalid service file")?,
            ])
        }
    } else {
        manager(&["enable", "--now", &format!("{}.service", label()?)])
    }
}
pub(super) fn stop(_: &Profile) -> Result<(), String> {
    if cfg!(target_os = "macos") {
        let target = target()?;
        if manager(&["print", &target]).is_ok() {
            manager(&["bootout", &target])?;
        }
        Ok(())
    } else {
        manager(&["disable", "--now", &format!("{}.service", label()?)])
    }
}
pub(super) fn uninstall(_: &Profile) -> Result<(), String> {
    if unit()?.try_exists().map_err(err)? {
        owned()?;
        fs::remove_file(unit()?).map_err(err)?;
    }
    if !cfg!(target_os = "macos") {
        manager(&["daemon-reload"])?;
    }
    Ok(())
}
