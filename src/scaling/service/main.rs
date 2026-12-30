//! Demand-start DSR transaction worker. No CLI, window, IPC listener, plugin
//! loading, profile directories or support for general registry operations.
#![windows_subsystem = "windows"]

#[path = "../change.rs"]
mod change;
#[path = "../format.rs"]
#[allow(dead_code)] // The presentation and editing methods belong to the UI.
mod format;
#[path = "../registry.rs"]
mod registry;

use change::{Change, SERVICE};
use std::{
    ffi::OsString,
    os::windows::io::{FromRawHandle, OwnedHandle},
    ptr::null_mut,
    time::Duration,
};
use windows_service::{
    define_windows_service,
    service::{
        ServiceControl, ServiceControlAccept, ServiceExitCode, ServiceState, ServiceStatus,
        ServiceType,
    },
    service_control_handler::{self, ServiceControlHandlerResult},
    service_dispatcher,
};
use windows_sys::Win32::{
    Security::{
        GetTokenInformation, IsWellKnownSid, TOKEN_QUERY, TOKEN_USER, TokenUser, WinLocalSystemSid,
    },
    System::Threading::{GetCurrentProcess, OpenProcessToken},
};

define_windows_service!(entry, handle_request);

fn main() -> windows_service::Result<()> {
    service_dispatcher::start(SERVICE, entry)
}

fn is_local_system() -> bool {
    // SAFETY: query only our own primary token. The word-aligned buffer
    // holds TOKEN_USER and its embedded SID for the duration of the check.
    unsafe {
        let mut raw = null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut raw) == 0 {
            return false;
        }
        let _token = OwnedHandle::from_raw_handle(raw);
        let mut buffer = [0usize; 64];
        let mut size = 0;
        if GetTokenInformation(
            raw,
            TokenUser,
            buffer.as_mut_ptr().cast(),
            size_of_val(&buffer) as u32,
            &mut size,
        ) == 0
        {
            return false;
        }
        let user = &*buffer.as_ptr().cast::<TOKEN_USER>();
        IsWellKnownSid(user.User.Sid, WinLocalSystemSid) != 0
    }
}

fn decode(args: &[OsString]) -> anyhow::Result<(format::State, format::State)> {
    let [name, parts @ ..] = args else {
        anyhow::bail!("Expected one DSR transaction")
    };
    anyhow::ensure!(name == SERVICE, "Unrecognised service");
    Change::from_service_args(parts)?.states()
}

fn handle_request(args: Vec<OsString>) {
    let Ok(handle) = service_control_handler::register(SERVICE, |event| match event {
        ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
        _ => ServiceControlHandlerResult::NotImplemented,
    }) else {
        return;
    };
    let report = |state, code| {
        handle.set_service_status(ServiceStatus {
            service_type: ServiceType::OWN_PROCESS,
            current_state: state,
            controls_accepted: ServiceControlAccept::empty(),
            exit_code: code,
            checkpoint: 0,
            wait_hint: Duration::ZERO,
            process_id: None,
        })
    };
    if report(ServiceState::Running, ServiceExitCode::NO_ERROR).is_err() {
        return;
    }
    let result = if !is_local_system() {
        ServiceExitCode::ServiceSpecific(1)
    } else if let Ok((before, after)) = decode(&args) {
        match registry::commit(&before, &after) {
            Ok(()) => ServiceExitCode::NO_ERROR,
            Err(_) => ServiceExitCode::ServiceSpecific(3),
        }
    } else {
        ServiceExitCode::ServiceSpecific(2)
    };
    let _ = report(ServiceState::Stopped, result);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reject_wrong_service_or_extra_arguments() {
        for args in [
            vec![],
            vec![SERVICE.into()],
            vec!["Other".into(), "{}".into()],
            vec![SERVICE.into(), "{}".into(), "extra".into()],
        ] {
            assert!(decode(&args).is_err());
        }
    }
}
