// SPDX-License-Identifier: Apache-2.0
//! Shared crate-internal process-group management, bounded pipe draining,
//! and exited-session ring pruning across shell, git, browser, and PTY runtimes.

use std::collections::BTreeMap;
use std::io::Read;
use std::process::{Child, Command};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

/// Place the spawned child in its own process group (`setpgid(0, 0)`) on Unix so
/// the entire process tree can be terminated atomically.
pub(crate) fn configure_process_group(cmd: &mut Command) {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    #[cfg(not(unix))]
    let _ = cmd;
}

#[cfg(unix)]
pub(crate) fn child_exited_without_reap(child: &Child) -> bool {
    let pid = child.id() as libc::pid_t;
    if pid <= 0 {
        return false;
    }
    let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
    let rc = unsafe {
        libc::waitid(
            libc::P_PID,
            pid as libc::id_t,
            &mut info,
            libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
        )
    };
    #[cfg(any(target_os = "linux", target_os = "android"))]
    let exited_pid = unsafe { info.si_pid() };
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    let exited_pid = info.si_pid;
    rc == 0 && exited_pid == pid
}

/// Terminate a process-group leader and all descendants with `SIGTERM` followed by
/// `SIGKILL` after `grace`, keeping the leader unreaped until `SIGKILL` is sent so
/// the PGID cannot be recycled while grandchildren are still alive.
pub(crate) fn kill_process_group(child: &mut Child, grace: Duration) {
    #[cfg(unix)]
    {
        let pgid = child.id() as libc::pid_t;
        if pgid > 0 {
            unsafe {
                libc::kill(-pgid, libc::SIGTERM);
            }
            let deadline = Instant::now() + grace;
            while Instant::now() < deadline {
                if child_exited_without_reap(child) {
                    break;
                }
                thread::sleep(Duration::from_millis(15));
            }
            unsafe {
                libc::kill(-pgid, libc::SIGKILL);
            }
        }
    }
    #[cfg(not(unix))]
    let _ = grace;
    let _ = child.kill();
    let _ = child.wait();
}

/// Drain a pipe reader into a mutex-protected buffer up to `cap` bytes while
/// continuing to consume EOF so the child never blocks on a full pipe.
pub(crate) fn drain_pipe_bounded(reader: &mut dyn Read, target: &Mutex<Vec<u8>>, cap: usize) {
    let mut chunk = [0u8; 4096];
    while let Ok(n) = reader.read(&mut chunk) {
        if n == 0 {
            break;
        }
        if let Ok(mut buf) = target.lock() {
            let remaining = cap.saturating_sub(buf.len());
            if remaining > 0 {
                buf.extend_from_slice(&chunk[..n.min(remaining)]);
            }
        }
    }
}

/// Wait for stdout/stderr reader threads to finish draining after child exit,
/// escalating to process-group termination (only if `!reaped`) when lingering
/// grandchildren keep pipe write-ends open past `grace_deadline`.
/// Returns `true` if `cancel` fired during the grace wait.
pub(crate) fn finish_pipe_readers(
    child: &mut Child,
    reaped: bool,
    t_out: Option<JoinHandle<()>>,
    t_err: Option<JoinHandle<()>>,
    grace_deadline: Instant,
    kill_grace: Duration,
    kill_wait: Duration,
    cancel: Option<&Arc<AtomicBool>>,
) -> bool {
    let pipes_done = |a: &Option<JoinHandle<()>>, b: &Option<JoinHandle<()>>| {
        a.as_ref().is_none_or(JoinHandle::is_finished)
            && b.as_ref().is_none_or(JoinHandle::is_finished)
    };
    let mut cancelled = false;
    if !pipes_done(&t_out, &t_err) {
        while !pipes_done(&t_out, &t_err) {
            if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                cancelled = true;
                break;
            }
            if Instant::now() >= grace_deadline {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        if !pipes_done(&t_out, &t_err) {
            if !reaped {
                kill_process_group(child, kill_grace);
            }
            let kill_deadline = Instant::now() + kill_wait;
            while !pipes_done(&t_out, &t_err) && Instant::now() < kill_deadline {
                thread::sleep(Duration::from_millis(10));
            }
        }
    }
    for handle in [t_out, t_err].into_iter().flatten() {
        if handle.is_finished() {
            let _ = handle.join();
        }
    }
    cancelled
}

/// Evict the oldest exited entries from `map` whenever the number of exited entries
/// exceeds `max_retained`, using `exited_key` to identify exited entries and order them
/// from oldest to newest.
pub(crate) fn prune_exited_entries<K, V, O>(
    map: &mut BTreeMap<K, V>,
    max_retained: usize,
    exited_key: impl Fn(&K, &V) -> Option<O>,
) where
    K: Ord + Clone,
    O: Ord,
{
    let mut exited: Vec<(O, K)> = map
        .iter()
        .filter_map(|(k, v)| exited_key(k, v).map(|ord| (ord, k.clone())))
        .collect();
    if exited.len() <= max_retained {
        return;
    }
    exited.sort_unstable_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    let to_evict = exited.len() - max_retained;
    for (_, key) in exited.into_iter().take(to_evict) {
        map.remove(&key);
    }
}
