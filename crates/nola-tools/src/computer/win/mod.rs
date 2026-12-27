// SPDX-License-Identifier: AGPL-3.0-only
//! Isolated Windows desktop worker. The parent owns cancellation and never retries input.
use serde_json::{json, Value};
use std::{
    io::{self, BufRead, Write},
    path::Path,
    thread::sleep,
    time::{Duration, Instant},
};
use windows::{
    core::*,
    Win32::{
        Foundation::*,
        System::{Com::*, StationsAndDesktops::*, Threading::*, WinRT::*},
        UI::{Accessibility::*, HiDpi::*, WindowsAndMessaging::*},
    },
};
mod capture;
mod elements;
mod input;
mod messages;
pub(super) use messages::message;
type R<T> = std::result::Result<T, &'static str>;

fn string<'a>(a: &'a Value, k: &str) -> &'a str {
    a[k].as_str().unwrap_or("")
}
fn number(a: &Value, k: &str) -> R<i32> {
    a[k].as_f64()
        .filter(|v| v.abs() <= 100000.)
        .map(|v| v.round() as i32)
        .ok_or("invalid")
}
fn bounded(a: &Value, k: &str, default: u64, max: u64) -> R<u64> {
    match a.get(k) {
        None => Ok(default),
        Some(v) => v.as_u64().filter(|n| *n <= max).ok_or("invalid"),
    }
}
fn point(a: &Value) -> R<POINT> {
    Ok(POINT {
        x: number(a, "x")?,
        y: number(a, "y")?,
    })
}
fn rect(r: RECT) -> Value {
    json!({"x":r.left,"y":r.top,"width":r.right-r.left,"height":r.bottom-r.top})
}
fn desktop() -> R<()> {
    unsafe {
        let d = OpenInputDesktop(
            DESKTOP_CONTROL_FLAGS(0),
            false,
            DESKTOP_ACCESS_FLAGS(DESKTOP_READOBJECTS.0 | DESKTOP_SWITCHDESKTOP.0),
        )
        .map_err(|_| "desktop")?;
        let _ = CloseDesktop(d);
    }
    Ok(())
}
struct Window {
    hwnd: HWND,
    title: String,
    app: String,
    bounds: RECT,
    pid: u32,
}
impl Window {
    fn describe(&self) -> Value {
        json!({"window":self.title,"title":self.title,"app":self.app,"pid":self.pid,"bounds":rect(self.bounds),"foreground":unsafe{GetForegroundWindow()}==self.hwnd})
    }
    fn focus(&self) -> R<()> {
        unsafe {
            if IsIconic(self.hwnd).as_bool() {
                let _ = ShowWindow(self.hwnd, SW_RESTORE);
            }
            if GetForegroundWindow() != self.hwnd {
                let _ = SetForegroundWindow(self.hwnd);
            }
            if GetForegroundWindow() != self.hwnd {
                return Err("focus");
            }
        }
        Ok(())
    }
}
fn windows_list() -> R<Vec<Window>> {
    unsafe extern "system" fn visit(h: HWND, p: LPARAM) -> BOOL {
        let list = &mut *(p.0 as *mut Vec<Window>);
        if list.len() >= 256 || !IsWindowVisible(h).as_bool() {
            return TRUE;
        }
        let mut name = [0u16; 512];
        let len = GetWindowTextW(h, &mut name);
        let mut bounds = RECT::default();
        if len <= 0 || GetWindowRect(h, &mut bounds).is_err() {
            return TRUE;
        }
        let mut pid = 0;
        GetWindowThreadProcessId(h, Some(&mut pid));
        let mut app = String::new();
        if let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) {
            let mut buf = [0u16; 1024];
            let mut n = buf.len() as u32;
            if QueryFullProcessImageNameW(
                process,
                PROCESS_NAME_FORMAT(0),
                PWSTR(buf.as_mut_ptr()),
                &mut n,
            )
            .is_ok()
            {
                app = Path::new(&String::from_utf16_lossy(&buf[..n as usize]))
                    .file_stem()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned();
            }
            let _ = CloseHandle(process);
        }
        list.push(Window {
            hwnd: h,
            title: String::from_utf16_lossy(&name[..len as usize]),
            app,
            pid,
            bounds,
        });
        TRUE
    }
    let mut list = Vec::new();
    unsafe {
        EnumWindows(Some(visit), LPARAM(&mut list as *mut _ as isize)).map_err(|_| "desktop")?
    }
    Ok(list)
}
fn window(a: &Value, explicit: bool) -> R<Window> {
    let title = string(a, "window").to_lowercase();
    let app = string(a, "app").to_lowercase();
    let current = app.is_empty() && title.is_empty();
    if current && explicit {
        return Err("invalid");
    }
    let mut list = windows_list()?.into_iter().filter(|w| {
        if current {
            w.hwnd == unsafe { GetForegroundWindow() }
        } else {
            (app.is_empty() || w.app.to_lowercase() == app.trim_end_matches(".exe"))
                && w.title.to_lowercase().contains(&title)
        }
    });
    let w = list.next().ok_or("target")?;
    if list.next().is_some() {
        return Err("target");
    }
    Ok(w)
}
fn change_window(action: &str, a: &Value) -> R<()> {
    let w = window(a, true)?;
    let op = match action {
        "perform_window_action" => string(a, "window_action"),
        "close_window" | "quit_app" => "close",
        _ => "raise",
    };
    unsafe {
        let show = match op {
            "raise" => return w.focus(),
            "close" => {
                return PostMessageW(Some(w.hwnd), WM_CLOSE, WPARAM(0), LPARAM(0))
                    .map_err(|_| "access")
            }
            "minimize" => SW_MINIMIZE,
            "zoom" | "toggle_full_screen" => {
                if IsZoomed(w.hwnd).as_bool() {
                    SW_RESTORE
                } else {
                    SW_MAXIMIZE
                }
            }
            "enter_full_screen" | "maximize" => SW_MAXIMIZE,
            "exit_full_screen" | "restore" => SW_RESTORE,
            _ => return Err("invalid"),
        };
        let _ = ShowWindow(w.hwnd, show);
    }
    Ok(())
}
fn open_url(a: &Value) -> R<()> {
    use windows::Win32::UI::Shell::ShellExecuteW;
    let url = url::Url::parse(string(a, "target")).map_err(|_| "invalid")?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err("invalid");
    }
    let res = unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            &HSTRING::from(url.as_str()),
            None,
            None,
            SW_SHOWNORMAL,
        )
    };
    if res.0 as usize <= 32 {
        return Err("access");
    }
    Ok(())
}
fn run(action: &str, a: &Value, dir: &Path) -> R<Value> {
    if action == "status" {
        return Ok(
            json!({"platform":"windows","desktop_control_supported":true,"interactive":desktop().is_ok(),"coordinates":"physical_pixels","open_item":"http/https","backend":"Win32/UIAutomation"}),
        );
    }
    desktop()?;
    if matches!(
        action,
        "type_text"
            | "press_key"
            | "hotkey"
            | "copy_selection"
            | "screenshot_window"
            | "screenshot_element"
            | "move_mouse"
            | "drag"
            | "click"
            | "scroll"
    ) && (a.get("app").is_some() || a.get("window").is_some())
        && window(a, true)?.hwnd != unsafe { GetForegroundWindow() }
    {
        return Err("focus");
    }
    if let Some(kind) = action.strip_prefix("wait_for_") {
        let start = Instant::now();
        let timeout = Duration::from_millis(bounded(a, "timeout_ms", 5000, 110000)?);
        loop {
            let result = match kind {
                "app" | "window" => window(a, true).map(|w| w.describe()),
                "text" | "element" => elements::run(action, a, dir),
                _ => return Err("invalid"),
            };
            if !matches!(result, Err("target")) || start.elapsed() >= timeout {
                return result;
            }
            sleep(Duration::from_millis(180));
        }
    }
    match action {
        "list_apps" | "list_windows" => {
            let list = windows_list()?;
            if action == "list_apps" {
                let mut seen = std::collections::HashSet::new();
                Ok(
                    json!({"apps":list.iter().filter(|w|seen.insert(w.pid)).map(|w|json!({"app":w.app,"pid":w.pid})).collect::<Vec<_>>()}),
                )
            } else {
                Ok(json!({"windows":list.iter().map(Window::describe).collect::<Vec<_>>() }))
            }
        }
        "list_displays" => capture::displays(),
        "screenshot" | "zoom" | "screenshot_window" => {
            let bounds = match action {
                "screenshot_window" => {
                    let w = window(a, false)?;
                    if unsafe { IsIconic(w.hwnd).as_bool() } {
                        return Err("focus");
                    }
                    w.bounds
                }
                "zoom" => capture::region(&a["region"])?,
                _ => capture::area(a)?,
            };
            capture::shot(bounds, dir)
        }
        "focus_window" | "activate_app" | "close_window" | "quit_app" | "perform_window_action" => {
            change_window(action, a).map(|_| json!({}))
        }
        "open_item" => open_url(a).map(|_| json!({})),
        "wait" => {
            sleep(Duration::from_millis(bounded(
                a,
                "duration_ms",
                1000,
                110000,
            )?));
            Ok(json!({}))
        }
        "get_position" | "move_mouse" | "click" | "drag" | "scroll" | "type_text" | "press_key"
        | "hotkey" | "get_clipboard" | "set_clipboard" | "copy_selection" => input::run(action, a),
        _ => elements::run(action, a, dir),
    }
}

fn dispatch(req: &Value) -> R<Value> {
    let action = string(req, "action")
        .strip_prefix("computer_")
        .ok_or("invalid")?;
    let a = &req["args"];
    let dir = Path::new(string(req, "state_dir"));
    if a.get("path").is_some() {
        return Err("invalid");
    }
    let observe = match a.get("include_screenshot").or_else(|| a.get("screenshot")) {
        Some(v) => v.as_bool().ok_or("invalid")?,
        None => action == "observe",
    };
    let settle = bounded(a, "settle_ms", 250, 3000)?;
    let mut result = run(action, a, dir)?;
    if observe && result.get("screenshot_path").is_none() && action != "status" {
        sleep(Duration::from_millis(settle));
        match desktop()
            .and_then(|_| capture::default_area(a))
            .and_then(|bounds| capture::shot(bounds, dir))
        {
            Ok(shot) => {
                result
                    .as_object_mut()
                    .unwrap()
                    .extend(shot.as_object().unwrap().clone());
                result["post_action_screenshot"] = json!(true);
            }
            Err(_) => result["post_action_screenshot"] = json!(false),
        }
    }
    result["ok"] = json!(true);
    result["action"] = json!(action);
    Ok(result)
}

pub fn serve() -> io::Result<()> {
    unsafe {
        let _ = SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        RoInitialize(RO_INIT_MULTITHREADED).map_err(io::Error::other)?;
    }
    let mut out = io::stdout().lock();
    for line in io::stdin().lock().lines() {
        let req: Value = serde_json::from_str(&line?)?;
        let mut result =
            dispatch(&req).unwrap_or_else(|code| json!({"ok":false,"windows_error":code}));
        result["req_id"] = req["req_id"].clone();
        writeln!(out, "{result}")?;
        out.flush()?;
    }
    unsafe { RoUninitialize() };
    Ok(())
}
