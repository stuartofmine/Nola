// SPDX-License-Identifier: AGPL-3.0-only
use super::*;
use windows::Win32::{
    System::{DataExchange::*, Memory::*},
    UI::Input::KeyboardAndMouse::*,
};

fn send(events: &[INPUT]) -> R<()> {
    if events.is_empty() || events.len() > 32768 {
        return Err("invalid");
    }
    if unsafe { SendInput(events, std::mem::size_of::<INPUT>() as i32) } != events.len() as u32 {
        return Err("access");
    }
    Ok(())
}
fn keyboard(vk: u16, scan: u16, flags: KEYBD_EVENT_FLAGS) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(vk),
                wScan: scan,
                dwFlags: flags,
                ..Default::default()
            },
        },
    }
}
fn key(name: &str) -> R<u16> {
    let k = name.to_ascii_lowercase();
    Ok(match k.as_str() {
        "ctrl" | "control" => 0x11,
        "alt" | "option" => 0x12,
        "shift" => 0x10,
        "win" | "windows" | "command" | "meta" => 0x5b,
        "enter" | "return" => 13,
        "tab" => 9,
        "space" | " " => 32,
        "escape" | "esc" => 27,
        "backspace" => 8,
        "delete" => 46,
        "insert" => 45,
        "home" => 36,
        "end" => 35,
        "pageup" => 33,
        "pagedown" => 34,
        "left" | "arrowleft" => 37,
        "up" | "arrowup" => 38,
        "right" | "arrowright" => 39,
        "down" | "arrowdown" => 40,
        _ if k.starts_with('f') && k.len() > 1 => {
            111 + k[1..]
                .parse::<u16>()
                .ok()
                .filter(|v| (1..=24).contains(v))
                .ok_or("invalid")?
        }
        _ if k.len() == 1 && k.as_bytes()[0].is_ascii_alphanumeric() => {
            k.as_bytes()[0].to_ascii_uppercase() as u16
        }
        _ if k.len() == 1 => {
            let code = unsafe { VkKeyScanW(k.as_bytes()[0] as u16) };
            if !(0..=255).contains(&code) {
                return Err("invalid");
            }
            code as u16
        }
        _ => return Err("invalid"),
    })
}
fn chord(keys: &[u16]) -> R<()> {
    if keys.is_empty() || keys.len() > 8 || matches!(keys.last(), Some(16..=18 | 91)) {
        return Err("invalid");
    }
    let mut events = Vec::new();
    for &k in keys {
        let flags = if matches!(k, 33..=40 | 45 | 46 | 91) {
            KEYEVENTF_EXTENDEDKEY
        } else {
            KEYBD_EVENT_FLAGS(0)
        };
        events.push(keyboard(k, 0, flags));
    }
    for i in (0..keys.len()).rev() {
        let mut up = events[i];
        unsafe { up.Anonymous.ki.dwFlags |= KEYEVENTF_KEYUP };
        events.push(up)
    }
    send(&events)
}
fn mouse(flags: MOUSE_EVENT_FLAGS, data: i32) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dwFlags: flags,
                mouseData: data as u32,
                ..Default::default()
            },
        },
    }
}
fn movement(p: POINT) -> R<INPUT> {
    unsafe {
        let x = p.x - GetSystemMetrics(SM_XVIRTUALSCREEN);
        let y = p.y - GetSystemMetrics(SM_YVIRTUALSCREEN);
        let w = GetSystemMetrics(SM_CXVIRTUALSCREEN);
        let h = GetSystemMetrics(SM_CYVIRTUALSCREEN);
        if !(0..w).contains(&x)
            || !(0..h).contains(&y)
            || windows::Win32::Graphics::Gdi::MonitorFromPoint(
                p,
                windows::Win32::Graphics::Gdi::MONITOR_DEFAULTTONULL,
            )
            .is_invalid()
        {
            return Err("invalid");
        }
        let mut event = mouse(
            MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK | MOUSEEVENTF_MOVE,
            0,
        );
        event.Anonymous.mi.dx = ((x as i64 * 65536 + 32768) / w as i64) as i32;
        event.Anonymous.mi.dy = ((y as i64 * 65536 + 32768) / h as i64) as i32;
        Ok(event)
    }
}
pub fn pointer(action: &str, a: &Value, p: POINT) -> R<()> {
    let mut events = vec![movement(p)?];
    let (down, up) = match string(a, "button") {
        "left" | "" => (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP),
        "right" => (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP),
        "middle" => (MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP),
        _ => return Err("invalid"),
    };
    match action {
        "click" => {
            for _ in 0..bounded(a, "clicks", 1, 3)?.max(1) {
                events.extend([mouse(down, 0), mouse(up, 0)])
            }
        }
        "drag" => {
            let end = POINT {
                x: number(a, "end_x")?,
                y: number(a, "end_y")?,
            };
            events.push(mouse(down, 0));
            for i in 1..=24 {
                events.push(movement(POINT {
                    x: p.x + (end.x - p.x) * i / 24,
                    y: p.y + (end.y - p.y) * i / 24,
                })?)
            }
            events.push(mouse(up, 0));
        }
        "scroll" => {
            for (field, flag) in [
                ("delta_y", MOUSEEVENTF_WHEEL),
                ("delta_x", MOUSEEVENTF_HWHEEL),
            ] {
                if a.get(field).is_some() {
                    let n = number(a, field)?;
                    if n != 0 {
                        events.push(mouse(flag, n * 120))
                    }
                }
            }
            if events.len() == 1 {
                return Err("invalid");
            }
        }
        "move_mouse" => {}
        _ => return Err("invalid"),
    }
    send(&events)
}
struct Clipboard(HWND);
impl Drop for Clipboard {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseClipboard();
            let _ = DestroyWindow(self.0);
        }
    }
}
fn clipboard(text: Option<&str>) -> R<Value> {
    const UNICODE: u32 = 13;
    unsafe {
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("STATIC"),
            None,
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            None,
            None,
        )
        .map_err(|_| "clipboard")?;
        if OpenClipboard(Some(hwnd)).is_err() {
            let _ = DestroyWindow(hwnd);
            return Err("clipboard");
        }
        let _guard = Clipboard(hwnd);
        if let Some(s) = text {
            if s.len() > 1024 * 1024 || s.contains('\0') {
                return Err("invalid");
            }
            let words: Vec<_> = s.encode_utf16().chain([0]).collect();
            let block = GlobalAlloc(GMEM_MOVEABLE, words.len() * 2).map_err(|_| "clipboard")?;
            let ptr = GlobalLock(block);
            if ptr.is_null() {
                let _ = GlobalFree(Some(block));
                return Err("clipboard");
            }
            std::ptr::copy_nonoverlapping(words.as_ptr(), ptr.cast(), words.len());
            let _ = GlobalUnlock(block);
            if EmptyClipboard().is_err()
                || SetClipboardData(UNICODE, Some(HANDLE(block.0))).is_err()
            {
                let _ = GlobalFree(Some(block));
                return Err("clipboard");
            }
            Ok(json!({}))
        } else {
            let block = HGLOBAL(GetClipboardData(UNICODE).map_err(|_| "clipboard")?.0);
            let len = (GlobalSize(block) / 2).min(65536);
            let ptr = GlobalLock(block);
            if ptr.is_null() {
                return Err("clipboard");
            }
            let buf = std::slice::from_raw_parts(ptr.cast::<u16>(), len);
            let text =
                String::from_utf16_lossy(&buf[..buf.iter().position(|v| *v == 0).unwrap_or(len)]);
            let _ = GlobalUnlock(block);
            Ok(json!({"text":text}))
        }
    }
}
pub fn run(action: &str, a: &Value) -> R<Value> {
    match action {
        "get_position" => {
            let mut p = POINT::default();
            unsafe { GetCursorPos(&mut p) }.map_err(|_| "desktop")?;
            return Ok(json!({"x":p.x,"y":p.y}));
        }
        "get_clipboard" => return clipboard(None),
        "set_clipboard" => return clipboard(Some(a["text"].as_str().ok_or("invalid")?)),
        "copy_selection" => {
            let before = unsafe { GetClipboardSequenceNumber() };
            chord(&[17, 67])?;
            for _ in 0..25 {
                sleep(Duration::from_millis(20));
                if unsafe { GetClipboardSequenceNumber() } != before {
                    return clipboard(None);
                }
            }
            return Err("clipboard");
        }
        "type_text" => {
            let s = string(a, "text");
            if s.len() > 16384 || s.contains('\0') {
                return Err("invalid");
            }
            let events = s
                .encode_utf16()
                .flat_map(|c| {
                    [
                        keyboard(0, c, KEYEVENTF_UNICODE),
                        keyboard(0, c, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP),
                    ]
                })
                .collect::<Vec<_>>();
            send(&events)?;
        }
        "press_key" => chord(&[key(string(a, "key"))?])?,
        "hotkey" => chord(
            &a["keys"]
                .as_array()
                .ok_or("invalid")?
                .iter()
                .map(|v| key(v.as_str().unwrap_or("")))
                .collect::<R<Vec<_>>>()?,
        )?,
        _ => {
            let mut p = POINT::default();
            if action == "scroll" && a.get("x").is_none() && a.get("y").is_none() {
                unsafe { GetCursorPos(&mut p) }.map_err(|_| "desktop")?
            } else {
                p = point(a)?
            }
            pointer(action, a, p)?;
        }
    }
    Ok(json!({}))
}
