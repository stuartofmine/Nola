// SPDX-License-Identifier: AGPL-3.0-only
//! The interface is drawn for a dark terminal. Light terminals get the same
//! colors with their brightness turned around.

use std::borrow::Cow;

/// `NOLA_THEME` wins, then what the terminal reports.
pub(super) fn has_light_background() -> bool {
    // One question: later answers would mix with what is being typed.
    static LIGHT: std::sync::LazyLock<bool> = std::sync::LazyLock::new(detect_light_background);
    *LIGHT
}

fn detect_light_background() -> bool {
    match std::env::var("NOLA_THEME").as_deref() {
        Ok("light") => return true,
        Ok("dark") => return false,
        _ => {}
    }
    if let Some(background) = std::env::var("COLORFGBG").ok().and_then(|v| v.rsplit(';').next()?.parse::<u8>().ok()) {
        return matches!(background, 7 | 9..=15);
    }
    terminal_background().is_some_and(|[r, g, b]| 299 * r + 587 * g + 114 * b > 128 * 1000)
}

/// Asks the terminal for its background color. A device report follows the
/// question, so a terminal that does not know colors answers right away too.
#[cfg(unix)]
fn terminal_background() -> Option<[u32; 3]> {
    use std::io::{ErrorKind, IsTerminal, Read, Write};
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::OpenOptionsExt;
    use std::time::{Duration, Instant};

    struct RawGuard {
        restore: bool,
    }
    impl Drop for RawGuard {
        fn drop(&mut self) {
            if self.restore {
                let _ = crossterm::terminal::disable_raw_mode();
            }
        }
    }

    // Wait for readability using `select(2)` rather than `poll(2)`: on macOS/Darwin,
    // `poll("/dev/tty")` immediately returns 1 with `POLLNVAL` on character special devices.
    fn wait_tty_readable(fd: libc::c_int, timeout: Duration) -> bool {
        if fd < 0 || (fd as usize) >= libc::FD_SETSIZE {
            return false;
        }
        loop {
            unsafe {
                let mut rfds: libc::fd_set = std::mem::zeroed();
                libc::FD_ZERO(&mut rfds);
                libc::FD_SET(fd, &mut rfds);
                let mut tv = libc::timeval {
                    tv_sec: timeout.as_secs() as libc::time_t,
                    tv_usec: timeout.subsec_micros() as libc::suseconds_t,
                };
                let ready = libc::select(
                    fd + 1,
                    &mut rfds,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    &mut tv,
                );
                if ready > 0 {
                    return libc::FD_ISSET(fd, &rfds);
                }
                if ready < 0 && std::io::Error::last_os_error().kind() == ErrorKind::Interrupted {
                    continue;
                }
                return false;
            }
        }
    }

    // Wait for the trailing Primary Device Attributes response (`\x1b[?...c`),
    // NOT any hex `'c'` inside `rgb:1c1c/1c1c/1e1e`, otherwise remaining bytes
    // stay unread in `/dev/tty` and spill into the TUI composer as typed garbage.
    fn ends_with_csi_da1(buf: &[u8]) -> bool {
        if buf.last() != Some(&b'c') {
            return false;
        }
        let body = &buf[..buf.len() - 1];
        let Some(pos) = body.windows(3).rposition(|w| w == b"\x1b[?") else {
            return false;
        };
        body[pos + 3..].iter().all(|b| b.is_ascii_digit() || *b == b';')
    }

    fn parse_hex_channel(part: &str) -> Option<u32> {
        let raw = u32::from_str_radix(part, 16).ok()?;
        Some(match part.len() {
            1 => raw * 17,
            2 => raw,
            3 => raw >> 4,
            4 => raw >> 8,
            _ => u32::from_str_radix(part.get(..2)?, 16).ok()?,
        })
    }

    // Never probe over SSH, when stdio is redirected, or if TUI raw mode is already active
    // (probing mid-session would race with crossterm's event reader and tear down raw mode).
    if std::env::var_os("SSH_CONNECTION").is_some()
        || !std::io::stdin().is_terminal()
        || (!std::io::stdout().is_terminal() && !std::io::stderr().is_terminal())
        || crossterm::terminal::is_raw_mode_enabled().unwrap_or(false)
    {
        return None;
    }
    // IMPORTANT: NEVER pass `O_NONBLOCK` when opening `/dev/tty`! On Darwin/BSD,
    // character-device `open("/dev/tty", O_NONBLOCK)` toggles `FIONBIO` on the
    // shared kernel `struct tty`, corrupting blocking semantics on stdin/stdout
    // and breaking crossterm's `Esc` sequence parser and large PTY frame writes.
    // Instead, pair `select(2)` readiness with 1-byte reads so `read` never blocks.
    let mut tty = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(libc::O_NOCTTY)
        .open("/dev/tty")
        .ok()?;
    // Do NOT probe if the caller already queued initial keystrokes on stdin/tty before startup.
    if wait_tty_readable(tty.as_raw_fd(), Duration::ZERO) {
        return None;
    }
    crossterm::terminal::enable_raw_mode().ok()?;
    let _raw_guard = RawGuard { restore: true };

    let mut answer = Vec::with_capacity(64);
    if tty.write_all(b"\x1b]11;?\x1b\\\x1b[c").and_then(|()| tty.flush()).is_ok() {
        let deadline = Instant::now() + Duration::from_millis(80);
        while !ends_with_csi_da1(&answer) {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() || !wait_tty_readable(tty.as_raw_fd(), left) {
                break;
            }
            let mut byte = [0u8; 1];
            match tty.read(&mut byte) {
                Ok(0) => break,
                Ok(_) => {
                    answer.push(byte[0]);
                    if ends_with_csi_da1(&answer) || answer.len() >= 256 {
                        break;
                    }
                }
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(_) => break,
            }
        }
    }
    drop(_raw_guard);
    let answer = String::from_utf8_lossy(&answer);
    let color = answer.split_once("rgb:")?.1;
    let mut parts = color
        .split(|c: char| !c.is_ascii_hexdigit())
        .filter(|s| !s.is_empty())
        .take(3)
        .map(parse_hex_channel);
    Some([parts.next()??, parts.next()??, parts.next()??])
}

#[cfg(not(unix))]
fn terminal_background() -> Option<[u32; 3]> { None }

pub(super) fn for_light_background(line: &str) -> Cow<'_, str> {
    if !line.contains("8;5;") { return line.into(); }
    let mut out = String::with_capacity(line.len() + 8);
    let mut parts = line.split("8;5;");
    out.push_str(parts.next().unwrap_or_default());
    for part in parts {
        out.push_str("8;5;");
        let digits = part.len() - part.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        match part[..digits].parse::<u8>() {
            // "48;5;" sets the background. Fills stay close to the page.
            Ok(232..=236) if out.ends_with("48;5;") => out.push_str("255"),
            Ok(237 | 238) if out.ends_with("48;5;") => out.push_str("254"),
            Ok(color) => out.push_str(&light_color(color).to_string()),
            Err(_) => out.push_str(&part[..digits]),
        }
        out.push_str(&part[digits..]);
    }
    out.into()
}

fn light_color(color: u8) -> u8 {
    match color {
        232..=255 => 255 - (color - 232),
        75 | 110 => 25,
        78 | 114 => 28,
        141 => 91,
        203 => 160,
        215 => 130,
        222 => 94,
        other => other,
    }
}
