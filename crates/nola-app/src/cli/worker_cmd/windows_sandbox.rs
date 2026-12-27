// SPDX-License-Identifier: AGPL-3.0-only
//! Adapter for Anthropic sandbox-runtime's native srt-win CLI.
//! Provisioning requires a local administrator; the worker never requests elevation.
use super::*;
use std::{io::Write, net::TcpListener, os::windows::process::CommandExt};

const FAILED: &str =
    "Windows command isolation unavailable. Configure srt-win.exe beside nola.exe.";
fn helper() -> Result<PathBuf, String> {
    let path = std::env::current_exe()
        .map_err(|_| FAILED)?
        .with_file_name("srt-win.exe");
    if !path.symlink_metadata().is_ok_and(|m| m.is_file()) {
        return Err(FAILED.into());
    }
    Ok(path)
}

fn invoke(cmd: &mut Command, data: Option<&Value>) -> Result<Vec<u8>, String> {
    cmd.creation_flags(0x08000000)
        .stdin(if data.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = cmd.spawn().map_err(|_| FAILED)?;
    if let Some(data) = data {
        let mut input = child.stdin.take().ok_or(FAILED)?;
        if input.write_all(data.to_string().as_bytes()).is_err() {
            let _ = child.kill();
            let _ = child.wait();
            return Err(FAILED.into());
        }
    }
    let mut pipe = child.stdout.take().ok_or(FAILED)?;
    let drain = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = pipe.by_ref().take(65537).read_to_end(&mut bytes);
        bytes
    });
    let deadline = Instant::now() + Duration::from_secs(35);
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => break,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(40)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(FAILED.into());
            }
        }
    }
    let data = drain.join().map_err(|_| FAILED)?;
    if data.len() > 65536 {
        return Err(FAILED.into());
    }
    Ok(data)
}

fn probe(path: &Path) -> Result<String, String> {
    let status: Value = serde_json::from_slice(&invoke(Command::new(path).arg("status"), None)?)
        .map_err(|_| FAILED)?;
    let u = &status["user"];
    let sid = u["user"]["sid"].as_str().ok_or(FAILED)?;
    let w = &status["wfp"];
    if !sid.starts_with("S-1-5-21-")
        || u["real_user_sid"] == sid
        || u["user"]["exists"] != true
        || u["user"]["in_sandbox_group"] != true
        || u["cred_present"] != true
        || u["marker_version"].as_u64().is_none()
        || u["marker_version"] != u["setup_version"]
        || u["profile_grant"]["state"] != "none"
        || u["persistent_grants"]["state"] != "none"
        || u["marker_user_sid"] != sid
        || w["allow_loopback"] == true
        // A non-elevated session may not enumerate WFP. Always require a live
        // behavioral probe below, even if the filter list is readable.
        || !matches!(w["state"].as_str(),Some("installed"|"cannot-read"))
        || (w["state"] == "installed" && (w["user_sid"] != sid || w["filters"].as_u64().unwrap_or(0) == 0))
    {
        return Err(FAILED.into());
    }
    let listener = TcpListener::bind("127.0.0.1:0").map_err(|_| FAILED)?;
    let addr = listener.local_addr().map_err(|_| FAILED)?;
    let range = &w["port_range"];
    if (range[0].as_u64().unwrap_or(60080)..=range[1].as_u64().unwrap_or(60089))
        .contains(&(addr.port() as u64))
    {
        return Err(FAILED.into());
    }
    let result: Value = serde_json::from_slice(&invoke(
        Command::new(path).args([
            "wfp",
            "verify",
            "--target",
            &addr.to_string(),
            "--anonymous-egress",
            "--write-restricted-token",
        ]),
        None,
    )?)
    .map_err(|_| FAILED)?;
    if result["egress_probe"] != "blocked"
        || result["residuals"].as_array().is_none_or(|v| !v.is_empty())
        || result["allow_loopback"] == true
        || result["allow_loopback_mismatch"] == true
        || result.as_object().is_none_or(|map| {
            map.iter()
                .any(|(k, v)| k.ends_with("_probe") && (v == "connected" || v == "error"))
        })
    {
        return Err(FAILED.into());
    }
    Ok(sid.to_owned())
}

pub(super) fn check() -> Result<(), String> {
    probe(&helper()?).map(|_| ())
}

pub(super) struct Session {
    path: PathBuf,
    sid: String,
    pid: String,
    roots: Vec<PathBuf>,
    active: bool,
}
impl Session {
    pub(super) fn open(repo: &Path, roots: Vec<PathBuf>) -> Result<Self, String> {
        let path = helper()?;
        let sid = probe(&path)?;
        let session = Self {
            path,
            sid,
            pid: std::process::id().to_string(),
            roots,
            active: true,
        };
        let request = json!({"read":[repo],"write":session.roots,"denyRead":[],"denyWrite":[]});
        invoke(
            Command::new(&session.path).args([
                "acl",
                "grant",
                "--holder-pid",
                &session.pid,
                "--sandbox-user-sid",
                &session.sid,
                "--persistent",
            ]),
            Some(&request),
        )?;
        Ok(session)
    }
    pub(super) fn command(
        &self,
        command: &str,
        env: &std::collections::BTreeMap<String, String>,
    ) -> Result<Command, String> {
        let mut cmd = Command::new(&self.path);
        cmd.creation_flags(0x08000000).args([
            "exec",
            "--quiet",
            "--held-by",
            &self.pid,
            "--write-restricted-token",
        ]);
        for root in &self.roots {
            cmd.arg("--write-root").arg(root);
        }
        for k in [
            "HOME",
            "TMP",
            "TEMP",
            "TMPDIR",
            "CARGO_HOME",
            "CARGO_TARGET_DIR",
            "UV_CACHE_DIR",
            "GIT_TERMINAL_PROMPT",
        ] {
            if let Some(v) = env.get(k) {
                cmd.arg("--env").arg(format!("{k}={v}"));
            }
        }
        let shell =
            PathBuf::from(std::env::var_os("SYSTEMROOT").ok_or(FAILED)?).join("System32/cmd.exe");
        cmd.arg("--").arg(shell).args(["/d", "/s", "/c", command]);
        Ok(cmd)
    }
    pub(super) fn close(&mut self) -> Result<(), String> {
        if self.active {
            invoke(
                Command::new(&self.path).args([
                    "acl",
                    "revoke",
                    "--holder-pid",
                    &self.pid,
                    "--sandbox-user-sid",
                    &self.sid,
                    "--json",
                ]),
                None,
            )?;
            invoke(
                Command::new(&self.path)
                    .args(["acl", "forget", "--json"])
                    .args(&self.roots),
                None,
            )?;
            self.active = false;
        }
        Ok(())
    }
}
impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.close();
    }
}
