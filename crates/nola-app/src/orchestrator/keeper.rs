// SPDX-License-Identifier: AGPL-3.0-only
//! A program that ends with its reply, or with its terminal window, cannot look after
//! the work it handed out. It gives each run to a process of its own, which ends with the run.

use std::process::{Child, Command, Stdio};

use super::*;

/// How long the new process may take to take the run over.
const HAND_OVER: Duration = Duration::from_secs(5);

static ENDS_EARLY: AtomicBool = AtomicBool::new(false);

/// Said once at the start of a program that does not stay, such as `nola run` or the terminal.
pub(crate) fn this_program_ends_early() { ENDS_EARLY.store(true, Ordering::Relaxed); }

/// Give the run to a process of its own. False when this program has to look after it after all.
pub(super) fn hand_over(store: &Store, run_id: &str, owner: &Value) -> bool {
    if !ENDS_EARLY.load(Ordering::Relaxed) { return false; }
    let Some(mut keeper) = start(store, run_id, owner) else { return false };
    let deadline = Instant::now() + HAND_OVER;
    let check_ours = || -> Option<bool> {
        store.get_kv(&owner_key(run_id)).ok().map(|stored| stored.as_ref() == Some(owner))
    };
    while check_ours().unwrap_or(true) {
        if Instant::now() >= deadline || !matches!(keeper.try_wait(), Ok(None)) {
            // Re-check before killing so we never SIGKILL a keeper that just claimed ownership.
            if check_ours() == Some(false) { break; }
            let _ = keeper.kill();
            let _ = keeper.wait();
            if check_ours() != Some(false) { return false; }
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let store = store.clone();
    std::thread::spawn(move || {
        let _ = keeper.wait();
        // Nothing to do unless it was killed.
        recover_interrupted_runs(&store);
        notify_scheduler();
    });
    true
}

fn start(store: &Store, run_id: &str, owner: &Value) -> Option<Child> {
    let program = std::env::current_exe().ok()?;
    let database = store.database_path().ok().flatten()?;
    let mut command = Command::new(program);
    command.args(["orch", "keep", run_id, owner["token"].as_str()?]).arg("--db").arg(database)
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    // Neither Ctrl+C nor closing the window may reach it.
    #[cfg(unix)]
    unsafe {
        use std::os::unix::process::CommandExt;
        command.pre_exec(|| if libc::setsid() < 0 { Err(std::io::Error::last_os_error()) } else { Ok(()) });
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW);
    }
    command.spawn().map_err(|error| eprintln!("nola: this program looks after {run_id} itself: {error}")).ok()
}

/// The process of one run: take it over, work it off, and end.
pub(crate) fn keep(store: &Store, run_id: &str, token: &str) -> Result<(), String> {
    let owner = store.with_write_tx(|tx| {
        if tx.get_kv(&owner_key(run_id))?.is_none_or(|owner| owner["token"] != token) { return refuse(format!("run '{run_id}' has another owner")); }
        claim_run(tx, run_id)
    }).map_err(plain)?;
    let orchestrator = ExternalAgentOrchestrator::global();
    let cancel = orchestrator.accept(run_id, owner.clone());
    #[cfg(unix)]
    if let Ok(mut signals) = signal_hook::iterator::Signals::new([signal_hook::consts::SIGINT, signal_hook::consts::SIGTERM]) {
        let store = store.clone();
        std::thread::spawn(move || if signals.forever().next().is_some() { orchestrator.close(&store); });
    }
    orchestrator.run_scheduler_loop(store.clone(), run_id.to_owned(), owner, cancel, WorkerSources::default());
    Ok(())
}
