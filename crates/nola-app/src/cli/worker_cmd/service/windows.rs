// SPDX-License-Identifier: AGPL-3.0-only
use super::*;
use std::ffi::OsString;
use std::os::windows::process::CommandExt;
use windows_service::{
    define_windows_service,
    service::*,
    service_control_handler::{self, ServiceControlHandlerResult},
    service_dispatcher,
    service_manager::{ServiceManager, ServiceManagerAccess},
};

const NAME: &str = "NolaWorker";
const RUN: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
fn manager(access: ServiceManagerAccess) -> Result<ServiceManager, String> {
    ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT | access)
        .map_err(err)
}
fn open(access: ServiceAccess) -> Result<Service, String> {
    let service = manager(ServiceManagerAccess::empty())?
        .open_service(
            NAME,
            access | ServiceAccess::QUERY_CONFIG | ServiceAccess::QUERY_STATUS,
        )
        .map_err(err)?;
    let config = service.query_config().map_err(err)?;
    if !config
        .executable_path
        .to_string_lossy()
        .ends_with("worker scm")
    {
        return Err("Unrecognized Windows service".into());
    }
    Ok(service)
}
fn reg(args: &[&str]) -> Result<(), String> {
    let bin = PathBuf::from(std::env::var_os("SystemRoot").ok_or("Missing SystemRoot")?)
        .join("System32/reg.exe");
    let output = Command::new(bin)
        .creation_flags(0x08000000)
        .args(args)
        .output()
        .map_err(err)?;
    if output.status.success() {
        Ok(())
    } else {
        Err("Cannot update Windows login item".into())
    }
}
pub(super) fn install(p: &Profile, account: Option<String>) -> Result<(), String> {
    if p.desktop {
        return Ok(());
    }
    // Use the installing user's vault. Never run repository work as LocalSystem.
    let account = account.ok_or("Use --account DOMAIN\\user for the signed-in Windows user")?;
    let user = std::env::var("USERNAME").map_err(err)?;
    if !account
        .rsplit('\\')
        .next()
        .is_some_and(|s| s.eq_ignore_ascii_case(&user))
        || !account.contains('\\')
    {
        return Err("The service must use the installing Windows account".into());
    }
    let manager = manager(ServiceManagerAccess::CREATE_SERVICE)?;
    let password = Zeroizing::new(
        rpassword::prompt_password("Windows service account password: ").map_err(err)?,
    );
    let info = ServiceInfo {
        name: NAME.into(),
        display_name: "Nola Worker".into(),
        service_type: ServiceType::OWN_PROCESS,
        start_type: ServiceStartType::AutoStart,
        error_control: ServiceErrorControl::Normal,
        executable_path: std::env::current_exe().map_err(err)?,
        launch_arguments: vec!["worker".into(), "scm".into()],
        dependencies: vec![],
        account_name: Some(account.into()),
        account_password: Some(OsString::from(password.as_str())),
    };
    manager
        .create_service(&info, ServiceAccess::QUERY_STATUS)
        .map_err(err)?;
    Ok(())
}
pub(super) fn start(p: &Profile) -> Result<(), String> {
    if p.desktop {
        let exe = std::env::current_exe().map_err(err)?;
        let value = format!("\"{}\" worker supervise", exe.display());
        reg(&["add", RUN, "/v", NAME, "/t", "REG_SZ", "/d", &value, "/f"])?;
        Command::new(exe)
            .args(["worker", "supervise"])
            .creation_flags(0x08000000)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(err)?;
    } else {
        let svc = open(ServiceAccess::START)?;
        if svc.query_status().map_err(err)?.current_state == ServiceState::Stopped {
            svc.start::<&str>(&[]).map_err(err)?;
        }
    }
    Ok(())
}
pub(super) fn stop(p: &Profile) -> Result<(), String> {
    if p.desktop {
        if reg(&["query", RUN, "/v", NAME]).is_ok() {
            reg(&["delete", RUN, "/v", NAME, "/f"])?;
        }
    } else {
        let svc = open(ServiceAccess::STOP)?;
        if svc.query_status().map_err(err)?.current_state == ServiceState::Running {
            svc.stop().map_err(err)?;
        }
    }
    Ok(())
}
pub(super) fn uninstall(p: &Profile) -> Result<(), String> {
    if !p.desktop {
        open(ServiceAccess::DELETE)?.delete().map_err(err)?;
    }
    Ok(())
}
define_windows_service!(ffi_main, service_main);
pub(super) fn dispatch() -> Result<u8, String> {
    service_dispatcher::start(NAME, ffi_main).map_err(err)?;
    Ok(0)
}
fn service_main(_: Vec<OsString>) {
    let stop = Arc::new(AtomicBool::new(false));
    let flag = stop.clone();
    let Ok(status) = service_control_handler::register(NAME, move |event| match event {
        ServiceControl::Stop | ServiceControl::Shutdown => {
            flag.store(true, Ordering::Release);
            ServiceControlHandlerResult::NoError
        }
        ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
        _ => ServiceControlHandlerResult::NotImplemented,
    }) else {
        return;
    };
    let mut report = ServiceStatus {
        service_type: ServiceType::OWN_PROCESS,
        current_state: ServiceState::Running,
        controls_accepted: ServiceControlAccept::STOP | ServiceControlAccept::SHUTDOWN,
        exit_code: ServiceExitCode::Win32(0),
        checkpoint: 0,
        wait_hint: Duration::default(),
        process_id: None,
    };
    if status.set_service_status(report.clone()).is_err() {
        return;
    }
    if supervise(stop).is_err() {
        report.exit_code = ServiceExitCode::ServiceSpecific(1);
    }
    report.current_state = ServiceState::Stopped;
    report.controls_accepted = ServiceControlAccept::empty();
    let _ = status.set_service_status(report);
}
