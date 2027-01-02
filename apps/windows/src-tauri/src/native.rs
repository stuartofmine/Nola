// SPDX-License-Identifier: AGPL-3.0-only
use serde_json::{json, Value};
use std::{
    io::Write,
    path::{Path, PathBuf},
    sync::{atomic::Ordering, LazyLock, Mutex},
};
use tauri::{
    menu::MenuBuilder,
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    AppHandle, Emitter, Manager, WebviewWindow,
};
use tauri_plugin_autostart::ManagerExt;
use tauri_plugin_window_state::{StateFlags, WindowExt};

const TRAY_ID: &str = "nola-tray";
pub const TRAY_ACTION_ERROR_EVENT: &str = "nola://tray-action-error";
const MAX_DESKTOP_ACTION_LOG_BYTES: usize = 16 * 1024;

static CATALOG: LazyLock<Value> = LazyLock::new(|| {
    serde_json::from_str(include_str!(concat!(env!("OUT_DIR"), "/locales.json")))
        .expect("checked desktop translations")
});

pub fn normalize_locale(raw: &str) -> &'static str {
    let language = raw.trim().to_lowercase().replace('_', "-");
    if language.starts_with("zh") {
        if ["zh-hant", "zh-tw", "zh-hk", "zh-mo"]
            .iter()
            .any(|prefix| language.starts_with(prefix))
        {
            return "zh-Hant";
        }
        return "zh-Hans";
    }
    match language.split('-').next().unwrap_or("en") {
        "ar" => "ar",
        "de" => "de",
        "es" => "es",
        "fr" => "fr",
        "hi" => "hi",
        "id" | "in" => "id",
        "it" => "it",
        "ja" => "ja",
        "ko" => "ko",
        "pt" => "pt-BR",
        "ru" => "ru",
        _ => "en",
    }
}

static LANGUAGE: LazyLock<String> = LazyLock::new(|| {
    let detected = sys_locale::get_locale().unwrap_or_default();
    normalize_locale(&detected).into()
});

static LOCALE_OVERRIDE: Mutex<Option<&'static str>> = Mutex::new(None);

/// In-app language (from the SPA) wins over the OS language for tray text.
pub fn effective_language(override_lang: Option<&'static str>, detected: &'static str) -> &'static str {
    override_lang.unwrap_or(detected)
}

pub fn language() -> &'static str {
    effective_language(*super::lock_unpoisoned(&LOCALE_OVERRIDE), LANGUAGE.as_str())
}

pub fn label(key: &str) -> &'static str {
    label_for(None, key)
}

pub fn label_for(locale: Option<&str>, key: &str) -> &'static str {
    let lang = locale
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(normalize_locale)
        .unwrap_or_else(language);
    CATALOG[lang][key]
        .as_str()
        .expect("checked desktop translation key")
}

pub fn theme_background(theme: tauri::Theme) -> tauri::window::Color {
    match theme {
        tauri::Theme::Dark => tauri::window::Color(0x0b, 0x0b, 0x0d, 0xff),
        _ => tauri::window::Color(0xfa, 0xfa, 0xfb, 0xff),
    }
}

pub fn desktop_data_dir(app: &AppHandle) -> Result<PathBuf, String> {
    if let Some(dir) = std::env::var_os("NOLA_E2E_USER_DATA") {
        return Ok(PathBuf::from(dir));
    }
    app.path().app_local_data_dir().map_err(|e| e.to_string())
}

pub fn desktop_workspace_dir(app: &AppHandle) -> Result<PathBuf, String> {
    let base = if let Some(dir) = std::env::var_os("NOLA_E2E_USER_DATA") {
        PathBuf::from(dir)
    } else {
        app.path().document_dir().map_err(|e| e.to_string())?
    };
    Ok(base.join("Nola Workspace"))
}

fn theme_preference_path(app: &AppHandle) -> Option<PathBuf> {
    Some(desktop_data_dir(app).ok()?.join("theme-preference.txt"))
}

pub fn load_persisted_theme(app: &AppHandle) -> (String, Option<tauri::Theme>) {
    let raw = theme_preference_path(app)
        .and_then(|path| std::fs::read_to_string(path).ok())
        .unwrap_or_default();
    match raw.trim() {
        "dark" => ("dark".into(), Some(tauri::Theme::Dark)),
        "light" => ("light".into(), Some(tauri::Theme::Light)),
        _ => ("system".into(), None),
    }
}

fn save_persisted_theme(app: &AppHandle, theme: &str) {
    if let Some(path) = theme_preference_path(app) {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(path, theme);
    }
}

pub fn apply_theme_background(window: &WebviewWindow, explicit: Option<tauri::Theme>) {
    let effective = explicit
        .or_else(|| window.theme().ok())
        .unwrap_or(tauri::Theme::Light);
    let _ = window.set_background_color(Some(theme_background(effective)));
}

fn require_host(window: &WebviewWindow) -> Result<(), String> {
    let url = window.url().map_err(|e| e.to_string())?;
    if window.label() == "main"
        && super::lock_unpoisoned(&window.state::<super::Desktop>().origin).as_ref()
            == Some(&url.origin())
    {
        Ok(())
    } else {
        Err("Desktop setting requires the local workspace".into())
    }
}

#[tauri::command]
pub fn native_runtime(window: WebviewWindow) -> Result<Value, String> {
    require_host(&window)?;
    let path = window.path().resource_dir().map_err(|e| e.to_string())?;
    let bytes = std::fs::read(path.join("native-runtime.json")).map_err(|e| e.to_string())?;
    let runtime: Value = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    Ok(json!({"architecture":runtime["architecture"],"backend":runtime["backend"]}))
}

pub fn login_item_available() -> bool {
    login_item_available_for_build(cfg!(debug_assertions))
}

fn login_item_available_for_build(debug_build: bool) -> bool {
    !debug_build
}

#[tauri::command]
pub fn login_item(window: WebviewWindow, locale: Option<String>) -> Result<Value, String> {
    require_host(&window)?;
    let available = login_item_available();
    let enabled = if available {
        window
            .autolaunch()
            .is_enabled()
            .map_err(|e| e.to_string())?
    } else {
        false
    };
    let requested = locale.as_deref();
    Ok(json!({"available":available,"enabled":enabled,"labels":{
        "title":label_for(requested, "startAtLogin"),
        "body":label_for(requested, "startAtLoginBody"),
        "enabled":label_for(requested, "enabled"),
        "disabled":label_for(requested, "disabled"),
        "unavailable":label_for(requested, "packagedOnly")
    }}))
}

#[tauri::command]
pub fn set_login_item(
    window: WebviewWindow,
    enabled: bool,
    locale: Option<String>,
) -> Result<Value, String> {
    require_host(&window)?;
    if !login_item_available() {
        return Err(label_for(locale.as_deref(), "packagedOnly").into());
    }
    let manager = window.autolaunch();
    if enabled {
        manager.enable()
    } else {
        manager.disable()
    }
    .map_err(|e| e.to_string())?;
    login_item(window, locale)
}

#[tauri::command]
pub fn set_theme(window: WebviewWindow, theme: String) -> Result<(), String> {
    require_host(&window)?;
    let target = match theme.as_str() {
        "light" => Some(tauri::Theme::Light),
        "dark" => Some(tauri::Theme::Dark),
        "system" => None,
        _ => return Err("Unsupported theme".into()),
    };
    *super::lock_unpoisoned(&window.state::<super::Desktop>().theme_preference) = theme.clone();
    save_persisted_theme(window.app_handle(), &theme);
    window.set_theme(target).map_err(|e| e.to_string())?;
    apply_theme_background(&window, target);
    Ok(())
}

#[tauri::command]
pub fn open_logs_folder(window: WebviewWindow) -> Result<(), String> {
    require_host(&window)?;
    let dir = desktop_data_dir(window.app_handle())?;
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    open::that_detached(dir).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn focus_window(window: WebviewWindow) -> Result<(), String> {
    require_host(&window)?;
    show(window.app_handle());
    Ok(())
}

pub fn register_account_url_scheme() {
    #[cfg(windows)]
    {
        let Ok(exe) = std::env::current_exe() else { return };
        let exe_str = exe.display().to_string();
        let command_val = format!("\"{exe_str}\" \"%1\"");
        let run_reg = |args: &[&str]| {
            let mut cmd = std::process::Command::new("reg");
            std::os::windows::process::CommandExt::creation_flags(&mut cmd, 0x0800_0000);
            let _ = cmd
                .args(args)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status();
        };
        run_reg(&["add", r"HKCU\Software\Classes\nola-account", "/ve", "/d", "URL:Nola Account Protocol", "/f"]);
        run_reg(&["add", r"HKCU\Software\Classes\nola-account", "/v", "URL Protocol", "/d", "", "/f"]);
        run_reg(&["add", r"HKCU\Software\Classes\nola-account\shell\open\command", "/ve", "/d", &command_val, "/f"]);
    }
}

pub fn dispatch_account_callback_url(app: &AppHandle, raw_url: &str) {
    if !raw_url.starts_with("nola-account://") || raw_url.len() > 2048 {
        return;
    }
    let state = app.state::<super::Desktop>();
    let window = app.get_webview_window("main");
    let on_host = window.as_ref().and_then(|window| window.url().ok())
        .is_some_and(|url| super::lock_unpoisoned(&state.origin).as_ref() == Some(&url.origin()));
    if !on_host {
        // The start page cannot take it. It goes to the first page of the host.
        *super::lock_unpoisoned(&state.account_callback) = Some(raw_url.to_owned());
        return;
    }
    if let Some(window) = window {
        let payload = serde_json::to_string(raw_url)
            .unwrap_or_else(|_| "\"\"".into())
            .replace('\u{2028}', "\\u2028")
            .replace('\u{2029}', "\\u2029");
        let _ = window.eval(&format!(
            "window.dispatchEvent(new CustomEvent('nola:account-callback', {{ detail: {payload} }}));"
        ));
    }
}

pub fn show(app: &AppHandle) {
    app.state::<super::Desktop>().hide_after_notice.store(false, Ordering::SeqCst);
    if let Some(window) = app.get_webview_window("main") {
        let explicit_theme = match super::lock_unpoisoned(&app.state::<super::Desktop>().theme_preference).as_str() {
            "dark" => Some(tauri::Theme::Dark),
            "light" => Some(tauri::Theme::Light),
            _ => None,
        };
        apply_theme_background(&window, explicit_theme);
        if app
            .state::<super::Desktop>()
            .pending_window_state_restore
            .swap(false, Ordering::SeqCst)
        {
            let _ = window.restore_state(
                StateFlags::SIZE | StateFlags::POSITION | StateFlags::MAXIMIZED,
            );
        }
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
        if super::lock_unpoisoned(&app.state::<super::Desktop>().failure).is_none() {
            set_tray_tooltip(app, label("appName"));
        }
    }
}

pub fn background_hint_tooltip(locale: Option<&str>) -> String {
    format!(
        "{} — {}",
        label_for(locale, "backgroundTitle"),
        label_for(locale, "backgroundBody")
    )
}

/// Script showing the one-time "still running in the tray" banner in the SPA.
#[cfg(test)]
pub fn background_notice_dispatch_script(locale: Option<&str>) -> String {
    let message = background_hint_tooltip(locale);
    tray_error_dispatch_script(&TrayActionError {
        action: "background".into(),
        message,
        detail: String::new(),
    })
}

pub fn notify_background_hidden_once(app: &AppHandle) -> bool {
    let state = app.state::<super::Desktop>();
    if state.background_notice_shown.swap(true, Ordering::SeqCst) {
        return false;
    }
    if super::lock_unpoisoned(&state.failure).is_none() {
        set_tray_tooltip(app, &background_hint_tooltip(None));
    }
    true
}

pub fn resolve_licenses_dir(resource_dir: &Path) -> Option<PathBuf> {
    let bundled = resource_dir.join("licenses");
    if bundled.is_dir() {
        return Some(bundled);
    }
    let fallback = resource_dir.join("resources").join("licenses");
    if fallback.is_dir() {
        return Some(fallback);
    }
    None
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayFolderAction {
    Logs,
    Licenses,
    Workspace,
}

impl TrayFolderAction {
    pub fn id(self) -> &'static str {
        match self {
            Self::Logs => "logs",
            Self::Licenses => "licenses",
            Self::Workspace => "workspace",
        }
    }

    pub fn label_key(self) -> &'static str {
        match self {
            Self::Logs => "openLogFolder",
            Self::Licenses => "thirdPartyLicenses",
            Self::Workspace => "openWorkspace",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrayActionError {
    pub action: String,
    pub message: String,
    pub detail: String,
}

impl TrayActionError {
    pub fn to_json(&self) -> Value {
        json!({
            "action": self.action,
            "message": self.message,
            "detail": self.detail,
            "dismissLabel": label("dismiss"),
        })
    }
}

pub fn format_tray_open_error(action: TrayFolderAction, locale: Option<&str>) -> String {
    format!(
        "{} — {}",
        label_for(locale, action.label_key()),
        label_for(locale, "openFolderFailed")
    )
}

pub fn format_tray_licenses_missing_error(locale: Option<&str>) -> String {
    format!(
        "{} — {}",
        label_for(locale, TrayFolderAction::Licenses.label_key()),
        label_for(locale, "licensesUnavailable")
    )
}

pub fn open_tray_folder_with<F, O>(
    action: TrayFolderAction,
    locale: Option<&str>,
    resolve_dir: F,
    create_if_missing: bool,
    open_path: O,
) -> Result<PathBuf, TrayActionError>
where
    F: FnOnce() -> Result<Option<PathBuf>, String>,
    O: FnOnce(&Path) -> Result<(), String>,
{
    let dir = match resolve_dir() {
        Ok(Some(dir)) => dir,
        Ok(None) => {
            let (message, detail) = match action {
                TrayFolderAction::Licenses => (
                    format_tray_licenses_missing_error(locale),
                    "Bundled third-party licenses directory was not found".into(),
                ),
                _ => (
                    format_tray_open_error(action, locale),
                    "Target directory is unavailable".into(),
                ),
            };
            return Err(TrayActionError {
                action: action.id().into(),
                message,
                detail,
            });
        }
        Err(err) => {
            return Err(TrayActionError {
                action: action.id().into(),
                message: format_tray_open_error(action, locale),
                detail: format!("resolve directory failed: {err}"),
            });
        }
    };

    if create_if_missing {
        if let Err(err) = std::fs::create_dir_all(&dir) {
            return Err(TrayActionError {
                action: action.id().into(),
                message: format_tray_open_error(action, locale),
                detail: format!("create_dir_all failed: {err}"),
            });
        }
    }

    if let Err(err) = open_path(&dir) {
        return Err(TrayActionError {
            action: action.id().into(),
            message: format_tray_open_error(action, locale),
            detail: format!("open failed: {err}"),
        });
    }

    Ok(dir)
}

pub fn log_tray_action_error(log_dir: Option<&Path>, error: &TrayActionError) {
    let entry = format!(
        "[nola-desktop] tray action '{}' failed: {} ({})",
        error.action, error.message, error.detail
    );
    eprintln!("{entry}");
    let Some(dir) = log_dir else {
        return;
    };
    if std::fs::create_dir_all(dir).is_err() {
        return;
    }
    let log_path = dir.join("desktop-actions.log");
    let current_len = std::fs::metadata(&log_path)
        .map(|meta| meta.len() as usize)
        .unwrap_or(0);
    if current_len + entry.len() + 1 > MAX_DESKTOP_ACTION_LOG_BYTES {
        return;
    }
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_path)
    {
        let _ = writeln!(file, "{entry}");
    }
}

pub fn tray_error_dispatch_script(error: &TrayActionError) -> String {
    let payload = serde_json::to_string(&error.to_json())
        .unwrap_or_else(|_| "{}".into())
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029");
    format!(
        "window.dispatchEvent(new CustomEvent('nola:desktop-error', {{ detail: {payload} }}));"
    )
}

pub fn workspace_navigation_dispatch_script(path: &str) -> String {
    let payload = serde_json::to_string(path)
        .unwrap_or_else(|_| "\"/settings\"".into())
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029");
    format!(
        "(function(href){{if(window.dispatchEvent(new CustomEvent('nola:workspace-navigation',{{detail:href,cancelable:true}})))window.location.assign(href);}})({payload});"
    )
}

fn should_soft_navigate_to_host(
    current_url: Option<&url::Url>,
    host_origin: &url::Origin,
) -> bool {
    current_url.is_some_and(|url| &url.origin() == host_origin)
}

pub fn clear_tray_action_error(app: &AppHandle) {
    let state = app.state::<super::Desktop>();
    *super::lock_unpoisoned(&state.tray_error) = None;
    if super::lock_unpoisoned(&state.failure).is_none() {
        set_tray_tooltip(app, label("appName"));
    }
}

pub fn report_tray_action_error(app: &AppHandle, error: TrayActionError) {
    log_tray_action_error(desktop_data_dir(app).ok().as_deref(), &error);
    {
        let state = app.state::<super::Desktop>();
        *super::lock_unpoisoned(&state.tray_error) = Some(error.clone());
    }
    let _ = app.emit(TRAY_ACTION_ERROR_EVENT, error.to_json());
    show(app);
    set_tray_tooltip(app, &format!("{} — {}", label("appName"), error.message));
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.eval(&tray_error_dispatch_script(&error));
    }
}

fn handle_tray_folder_action(app: &AppHandle, action: TrayFolderAction) {
    let result = match action {
        TrayFolderAction::Logs => open_tray_folder_with(
            action,
            None,
            || desktop_data_dir(app).map(Some),
            true,
            |path| open::that_detached(path).map_err(|e| e.to_string()),
        ),
        TrayFolderAction::Licenses => open_tray_folder_with(
            action,
            None,
            || {
                let resource_dir = app.path().resource_dir().map_err(|e| e.to_string())?;
                Ok(resolve_licenses_dir(&resource_dir))
            },
            false,
            |path| open::that_detached(path).map_err(|e| e.to_string()),
        ),
        TrayFolderAction::Workspace => open_tray_folder_with(
            action,
            None,
            || desktop_workspace_dir(app).map(Some),
            true,
            |path| open::that_detached(path).map_err(|e| e.to_string()),
        ),
    };
    match result {
        Ok(_) => clear_tray_action_error(app),
        Err(error) => report_tray_action_error(app, error),
    }
}

pub fn set_tray_tooltip(app: &AppHandle, tooltip: &str) {
    if let Some(tray) = app.tray_by_id(TRAY_ID) {
        let _ = tray.set_tooltip(Some(tooltip));
    }
}

fn build_tray_menu(app: &AppHandle) -> tauri::Result<tauri::menu::Menu<tauri::Wry>> {
    MenuBuilder::new(app)
        .text("show", label("showNola"))
        .text("settings", label("settings"))
        .text("workspace", label("openWorkspace"))
        .text("logs", label("openLogFolder"))
        .text("licenses", label("thirdPartyLicenses"))
        .text("restart", label("restartEngine"))
        .separator()
        .text("quit", label("quit"))
        .build()
}

/// Apply the SPA's in-app language to tray menu and tooltip.
#[tauri::command]
pub fn set_locale(window: WebviewWindow, locale: String) -> Result<(), String> {
    require_host(&window)?;
    let normalized = normalize_locale(&locale);
    *super::lock_unpoisoned(&LOCALE_OVERRIDE) = Some(normalized);
    let app = window.app_handle();
    if let Some(tray) = app.tray_by_id(TRAY_ID) {
        let menu = build_tray_menu(app).map_err(|e| e.to_string())?;
        tray.set_menu(Some(menu)).map_err(|e| e.to_string())?;
    }
    let state = app.state::<super::Desktop>();
    if super::lock_unpoisoned(&state.failure).is_none() {
        let hint = state.background_notice_shown.load(Ordering::SeqCst);
        set_tray_tooltip(app, &if hint { background_hint_tooltip(None) } else { label("appName").to_string() });
    }
    Ok(())
}

// Only called with a fixed workspace path or a checked local Connections URL.
// Let the mounted workspace select its existing tab before falling back to a load.
pub fn open_workspace(app: &AppHandle, href: &str) {
    show(app);
    let Some(window) = app.get_webview_window("main") else {
        return;
    };
    let origin = super::lock_unpoisoned(&app.state::<super::Desktop>().origin).clone();
    let Some(origin) = origin else { return };
    let Ok(target) =
        url::Url::parse(&origin.ascii_serialization()).and_then(|base| base.join(href))
    else {
        return;
    };
    if target.origin() != origin || !target.username().is_empty() || target.password().is_some() {
        return;
    }
    // Bootstrap consumes relay fragments before routing. Never embed them in a tab URL.
    if target.fragment().is_none()
        && should_soft_navigate_to_host(window.url().ok().as_ref(), &origin)
        && window
            .eval(&workspace_navigation_dispatch_script(href))
            .is_ok()
    {
        return;
    }
    let _ = window.navigate(target);
}

pub fn tray(app: &AppHandle) -> tauri::Result<()> {
    let menu = build_tray_menu(app)?;
    let mut tray = TrayIconBuilder::with_id(TRAY_ID)
        .tooltip(label("appName"))
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "show" => show(app),
            "settings" => open_workspace(app, "/settings"),
            "logs" => handle_tray_folder_action(app, TrayFolderAction::Logs),
            "licenses" => handle_tray_folder_action(app, TrayFolderAction::Licenses),
            "workspace" => handle_tray_folder_action(app, TrayFolderAction::Workspace),
            "restart" => {
                super::restart_host(app);
            }
            "quit" => {
                if let Some(window) = app.get_webview_window("main") {
                    let _ = window.hide();
                }
                let handle = app.clone();
                std::thread::spawn(move || {
                    super::stop_host(&handle);
                    handle.exit(0);
                });
            }
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if matches!(
                event,
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                }
            ) {
                show(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon() {
        tray = tray.icon(icon.clone());
    }
    tray.build(app)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_locale_handles_all_supported_prefixes() {
        assert_eq!(normalize_locale("en-US"), "en");
        assert_eq!(normalize_locale("zh-CN"), "zh-Hans");
        assert_eq!(normalize_locale("zh_TW"), "zh-Hant");
        assert_eq!(normalize_locale("zh-Hant-HK"), "zh-Hant");
        assert_eq!(normalize_locale("ja-JP"), "ja");
        assert_eq!(normalize_locale("ko-KR"), "ko");
        assert_eq!(normalize_locale("de-DE"), "de");
        assert_eq!(normalize_locale("es-419"), "es");
        assert_eq!(normalize_locale("fr-FR"), "fr");
        assert_eq!(normalize_locale("ru-RU"), "ru");
        assert_eq!(normalize_locale("pt-BR"), "pt-BR");
        assert_eq!(normalize_locale("pt-PT"), "pt-BR");
        assert_eq!(normalize_locale("ar-SA"), "ar");
        assert_eq!(normalize_locale("it-IT"), "it");
        assert_eq!(normalize_locale("hi-IN"), "hi");
        assert_eq!(normalize_locale("id-ID"), "id");
        assert_eq!(normalize_locale("in-ID"), "id");
        assert_eq!(normalize_locale("unknown"), "en");
    }

    #[test]
    fn label_for_respects_requested_locale_override() {
        assert_eq!(
            label_for(Some("zh-Hans"), "startAtLogin"),
            "登录 Windows 时启动 Nola"
        );
        assert_eq!(
            label_for(Some("ja"), "startAtLogin"),
            "Windows サインイン時に Nola を起動"
        );
        assert_eq!(
            label_for(Some("en"), "startAtLogin"),
            "Start Nola when I sign in"
        );
    }

    #[test]
    fn login_item_availability_disables_debug_builds_and_enables_packaged_builds() {
        assert!(!login_item_available_for_build(true));
        assert!(login_item_available_for_build(false));
        assert_eq!(login_item_available(), !cfg!(debug_assertions));
    }

    #[test]
    fn effective_language_prefers_in_app_override() {
        assert_eq!(effective_language(None, "en"), "en");
        assert_eq!(effective_language(Some("zh-Hans"), "en"), "zh-Hans");
        assert_eq!(normalize_locale("ja-JP"), "ja");
    }

    #[test]
    fn background_notice_script_dispatches_localized_desktop_error() {
        let script = background_notice_dispatch_script(Some("zh-Hans"));
        assert!(script.contains("nola:desktop-error"));
        assert!(script.contains(label_for(Some("zh-Hans"), "backgroundTitle")));
    }

    #[test]
    fn background_hint_tooltip_combines_localized_title_and_body() {
        let en = background_hint_tooltip(Some("en"));
        assert!(en.contains(label_for(Some("en"), "backgroundTitle")));
        assert!(en.contains(label_for(Some("en"), "backgroundBody")));
        let zh = background_hint_tooltip(Some("zh-Hans"));
        assert!(zh.contains(label_for(Some("zh-Hans"), "backgroundTitle")));
        assert!(zh.contains(label_for(Some("zh-Hans"), "backgroundBody")));
    }

    #[test]
    fn resolve_licenses_dir_finds_bundled_and_fallback_directories() {
        let root = std::env::temp_dir().join(format!("nola-licenses-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        assert_eq!(resolve_licenses_dir(&root), None);

        let fallback = root.join("resources").join("licenses");
        std::fs::create_dir_all(&fallback).unwrap();
        assert_eq!(resolve_licenses_dir(&root), Some(fallback));

        let bundled = root.join("licenses");
        std::fs::create_dir_all(&bundled).unwrap();
        assert_eq!(resolve_licenses_dir(&root), Some(bundled));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn open_tray_folder_surfaces_open_failures_for_logs_licenses_and_workspace() {
        let root = std::env::temp_dir().join(format!("nola-tray-open-err-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();

        for (action, create) in [
            (TrayFolderAction::Logs, true),
            (TrayFolderAction::Workspace, true),
            (TrayFolderAction::Licenses, false),
        ] {
            let target = root.join(action.id());
            if !create {
                std::fs::create_dir_all(&target).unwrap();
            }
            let err = open_tray_folder_with(
                action,
                Some("en"),
                || Ok(Some(target.clone())),
                create,
                |_| Err("ShellExecute failed".into()),
            )
            .unwrap_err();
            assert_eq!(err.action, action.id());
            assert_eq!(err.message, format_tray_open_error(action, Some("en")));
            assert!(err.detail.contains("ShellExecute failed"));
        }

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn open_tray_folder_licenses_surfaces_clear_error_when_missing() {
        let root = std::env::temp_dir().join(format!("nola-tray-lic-missing-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();

        let mut opener_called = false;
        let err = open_tray_folder_with(
            TrayFolderAction::Licenses,
            Some("en"),
            || Ok(resolve_licenses_dir(&root)),
            false,
            |_| {
                opener_called = true;
                Ok(())
            },
        )
        .unwrap_err();
        assert!(!opener_called);
        assert_eq!(err.action, "licenses");
        assert_eq!(err.message, format_tray_licenses_missing_error(Some("en")));
        assert!(err.message.contains(label_for(Some("en"), "licensesUnavailable")));
        assert!(err.detail.contains("not found"));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn open_tray_folder_surfaces_resolve_and_create_dir_errors() {
        let resolve_err = open_tray_folder_with(
            TrayFolderAction::Logs,
            Some("en"),
            || Err("app_local_data_dir unavailable".into()),
            true,
            |_| Ok(()),
        )
        .unwrap_err();
        assert_eq!(resolve_err.action, "logs");
        assert_eq!(
            resolve_err.message,
            format_tray_open_error(TrayFolderAction::Logs, Some("en"))
        );
        assert!(resolve_err.detail.contains("app_local_data_dir unavailable"));

        let root = std::env::temp_dir().join(format!("nola-tray-create-err-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let blocker = root.join("blocker-file");
        std::fs::write(&blocker, b"not a directory").unwrap();
        let blocked_child = blocker.join("workspace");

        let create_err = open_tray_folder_with(
            TrayFolderAction::Workspace,
            Some("en"),
            || Ok(Some(blocked_child)),
            true,
            |_| Ok(()),
        )
        .unwrap_err();
        assert_eq!(create_err.action, "workspace");
        assert!(create_err.detail.contains("create_dir_all failed"));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn open_tray_folder_succeeds_and_creates_directory_when_requested() {
        let root = std::env::temp_dir().join(format!("nola-tray-ok-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let target = root.join("Nola Workspace");

        let mut opened = None;
        let result = open_tray_folder_with(
            TrayFolderAction::Workspace,
            Some("en"),
            || Ok(Some(target.clone())),
            true,
            |path| {
                opened = Some(path.to_path_buf());
                Ok(())
            },
        )
        .unwrap();

        assert_eq!(result, target);
        assert_eq!(opened.as_deref(), Some(target.as_path()));
        assert!(target.is_dir());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn log_tray_action_error_writes_bounded_log_and_dispatch_script_escapes_payload() {
        let root = std::env::temp_dir().join(format!("nola-tray-log-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();

        let error = TrayActionError {
            action: "licenses".into(),
            message: "Third-party licenses — <script>alert(\"x\")</script>\u{2028}line".into(),
            detail: "Bundled third-party licenses directory was not found".into(),
        };
        log_tray_action_error(Some(&root), &error);
        let content = std::fs::read_to_string(root.join("desktop-actions.log")).unwrap();
        assert!(content.contains("tray action 'licenses' failed"));
        assert!(content.contains("Bundled third-party licenses directory was not found"));

        let script = tray_error_dispatch_script(&error);
        assert!(script.starts_with("window.dispatchEvent(new CustomEvent('nola:desktop-error'"));
        assert!(!script.contains('\u{2028}'));
        assert!(script.contains("\\u2028"));
        assert!(script.contains("\\\"x\\\""));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn workspace_navigation_dispatch_and_host_origin_check_preserve_spa_shell() {
        let script = workspace_navigation_dispatch_script("/settings");
        assert_eq!(
            script,
            "(function(href){if(window.dispatchEvent(new CustomEvent('nola:workspace-navigation',{detail:href,cancelable:true})))window.location.assign(href);})(\"/settings\");"
        );
        let escaped = workspace_navigation_dispatch_script("/settings?q=\u{2028}x");
        assert!(!escaped.contains('\u{2028}'));
        assert!(escaped.contains("\\u2028"));

        let host_origin = url::Url::parse("http://127.0.0.1:28421").unwrap().origin();
        let on_chat = url::Url::parse("http://127.0.0.1:28421/chat?conversation=c1").unwrap();
        let on_startup = url::Url::parse("http://tauri.localhost/index.html").unwrap();
        let on_other_port = url::Url::parse("http://127.0.0.1:28422/chat").unwrap();

        assert!(should_soft_navigate_to_host(Some(&on_chat), &host_origin));
        assert!(!should_soft_navigate_to_host(Some(&on_startup), &host_origin));
        assert!(!should_soft_navigate_to_host(Some(&on_other_port), &host_origin));
        assert!(!should_soft_navigate_to_host(None, &host_origin));
    }
}

/// Only the local desktop settings can invoke the bundled worker manager. The
/// pairing command travels over stdin, never through a command interpreter.
#[tauri::command]
pub async fn worker_service(window: WebviewWindow, action: String, payload: Option<Value>) -> Result<Value, String> {
    require_host(&window)?;
    if !matches!(action.as_str(),"preview"|"install"|"share"|"start"|"stop"|"status"|"uninstall")
        || matches!(action.as_str(),"preview"|"install"|"share")!=payload.is_some(){
        return Err("worker_invalid_action".into());
    }
    let binary=window.app_handle().path().resource_dir().map_err(|_|"worker_runtime")?.join("bin/nola.exe");
    // Match Host::spawn_and_handshake for the Bot catalog only. Worker service
    // profiles and their vault must continue to use the existing worker home.
    let database = match std::env::var_os("NOLA_DB_PATH").map(PathBuf::from) {
        None => Some(desktop_data_dir(window.app_handle())?.join("nola-v2.db")),
        // The host resolves a relative override in its desktop workspace.
        Some(path) if !path.as_os_str().is_empty() && path.is_relative() => {
            Some(desktop_workspace_dir(window.app_handle())?.join(path))
        }
        Some(_) => None,
    };
    tauri::async_runtime::spawn_blocking(move || -> Result<Value,String>{
        use std::process::{Command,Stdio};
        let mut command=Command::new(binary);
        if let Some(path) = database {
            command.env("NOLA_DB_PATH", path);
        }
        command.args(["worker",&action,"--desktop"]).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
        #[cfg(windows)]
        std::os::windows::process::CommandExt::creation_flags(&mut command,0x08000000);
        let input=payload.map(|p|p.to_string());
        if input.as_ref().is_some_and(|s|s.len()>16384){return Err("worker_invalid_input".into());}
        if input.is_some(){command.arg("--stdin").stdin(Stdio::piped());}
        let mut child=command.spawn().map_err(|_|"worker_runtime")?;
        let stdout_pipe=child.stdout.take().ok_or("worker_runtime")?;
        let stdout_reader=std::thread::spawn(move ||{
            let mut buf=Vec::new();
            let mut r=stdout_pipe;
            let _=std::io::Read::read_to_end(&mut r,&mut buf);
            buf
        });
        if let Some(data)=input{
            let mut pipe=child.stdin.take().ok_or("worker_pipe")?;
            if pipe.write_all(data.as_bytes()).is_err(){
                drop(pipe);
                let _=child.kill();
                let _=child.wait();
                let _=stdout_reader.join();
                return Err("worker_pipe".into());
            }
            drop(pipe);
        }
        let deadline=std::time::Instant::now()+std::time::Duration::from_secs(30);
        let status=loop{
            match child.try_wait(){
                Ok(Some(status))=>break status,
                Ok(None)=>{
                    if std::time::Instant::now()>=deadline{
                        let _=child.kill();
                        let _=child.wait();
                        let _=stdout_reader.join();
                        return Err("worker_timeout".into());
                    }
                    std::thread::sleep(std::time::Duration::from_millis(25));
                }
                Err(_)=>{
                    let _=child.kill();
                    let _=child.wait();
                    let _=stdout_reader.join();
                    return Err("worker_runtime".into());
                }
            }
        };
        let stdout=stdout_reader.join().map_err(|_|"worker_runtime")?;
        if !status.success(){return Err("worker_action_failed".into());}
        serde_json::from_slice(&stdout).map_err(|_|"worker_response".to_owned())
    }).await.map_err(|_|"worker_runtime".to_owned())?
}
