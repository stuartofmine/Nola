// SPDX-License-Identifier: AGPL-3.0-only
//! Entrypoint for the `nola` v2 unified binary.

use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    #[cfg(unix)]
    {
        let long_running = args.iter().any(|a| {
            matches!(
                a.as_str(),
                "server" | "daemon" | "web" | "mcp-serve" | "worker"
                    | "model-import-bridge" | "model-siwc-bridge" | "relay" | "channel" | "channels"
            )
        });
        if !long_running {
            // Reset SIGPIPE to default for short-lived CLI commands so piping to `head`
            // exits cleanly instead of panicking on println! with BrokenPipe (exit 101).
            unsafe { libc::signal(libc::SIGPIPE, libc::SIG_DFL); }
        }
    }
    #[cfg(windows)]
    if args == ["--internal-computer-worker"] {
        return match nola_tools::computer::serve_windows_worker() {
            Ok(()) => ExitCode::SUCCESS,
            Err(_) => ExitCode::FAILURE,
        };
    }
    let debug = args.iter().any(|a| a == "--debug")
        || std::env::var("NOLA_DEBUG")
            .ok()
            .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
    match nola_app::cli::run_with_args(&args) {
        Ok(code) => ExitCode::from(code),
        Err(err) => {
            if debug {
                eprintln!("nola error [debug]: {err}");
            } else {
                eprintln!("nola error: {}", nola_app::cli::error_for_reader(&err));
            }
            ExitCode::from(1)
        }
    }
}
