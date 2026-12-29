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
    use std::io::{Read, Write};
    use std::os::fd::AsRawFd;
    use std::time::{Duration, Instant};

    // A late answer over a slow connection would end up in the editor.
    if std::env::var_os("SSH_CONNECTION").is_some() { return None; }
    let mut tty = std::fs::OpenOptions::new().read(true).write(true).open("/dev/tty").ok()?;
    crossterm::terminal::enable_raw_mode().ok()?;
    let mut answer = Vec::new();
    if tty.write_all(b"\x1b]11;?\x1b\\\x1b[c").and_then(|()| tty.flush()).is_ok() {
        let deadline = Instant::now() + Duration::from_millis(150);
        while !answer.ends_with(b"c") {
            let left = deadline.saturating_duration_since(Instant::now()).as_millis() as libc::c_int;
            let mut wait = libc::pollfd { fd: tty.as_raw_fd(), events: libc::POLLIN, revents: 0 };
            if left == 0 || unsafe { libc::poll(&mut wait, 1, left) } <= 0 { break; }
            let mut byte = [0u8; 1];
            if tty.read(&mut byte).ok()? == 0 { break; }
            answer.push(byte[0]);
            if answer.len() > 256 { break; }
        }
    }
    let _ = crossterm::terminal::disable_raw_mode();
    let answer = String::from_utf8_lossy(&answer);
    let color = answer.split_once("rgb:")?.1;
    let mut parts = color.split(|c: char| !c.is_ascii_hexdigit()).take(3)
        .map(|part| u32::from_str_radix(part.get(..2).unwrap_or(part), 16).ok());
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
            Ok(232..=238) if out.ends_with("48;5;") => out.push_str("254"),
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
