//! https://learn.microsoft.com/windows/win32/api/winuser/nf-winuser-setdisplayconfig
//! SDC_FORCE_MODE_ENUMERATION gives the driver an opportunity to refresh
//! GDI modes. It is only legal with APPLY and USE_SUPPLIED_DISPLAY_CONFIG.
use anyhow::{Result, ensure};
use std::ptr::null_mut;
use windows_sys::Win32::{
    Devices::Display::*,
    Foundation::{ERROR_INVALID_PARAMETER, ERROR_SUCCESS},
};

const VALIDATE: u32 = SDC_USE_SUPPLIED_DISPLAY_CONFIG | SDC_VIRTUAL_MODE_AWARE | SDC_VALIDATE;
const APPLY: u32 = SDC_USE_SUPPLIED_DISPLAY_CONFIG
    | SDC_VIRTUAL_MODE_AWARE
    | SDC_APPLY
    | SDC_FORCE_MODE_ENUMERATION
    | SDC_NO_OPTIMIZATION;

fn is_monitor(path: &DISPLAYCONFIG_PATH_INFO, key: &str) -> bool {
    let mut name = DISPLAYCONFIG_TARGET_DEVICE_NAME {
        header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
            r#type: DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
            size: size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>() as u32,
            adapterId: path.targetInfo.adapterId,
            id: path.targetInfo.id,
        },
        ..Default::default()
    };
    // SAFETY: The writable name packet starts with a matching sized header.
    if unsafe { DisplayConfigGetDeviceInfo(&raw mut name.header) } != 0 {
        return false;
    }
    let path = &name.monitorDevicePath;
    path.iter()
        .position(|&ch| ch == 0)
        .is_some_and(|end| String::from_utf16_lossy(&path[..end]).eq_ignore_ascii_case(key))
}

fn active(
    key: &str,
) -> Result<(
    Vec<DISPLAYCONFIG_PATH_INFO>,
    Vec<DISPLAYCONFIG_MODE_INFO>,
    u32,
)> {
    // Preserve virtual modes and, on Windows 11, dynamic refresh rates.
    let query = QDC_ONLY_ACTIVE_PATHS | QDC_VIRTUAL_MODE_AWARE;
    let (mut np, mut nm) = (0, 0);
    // SAFETY: Both counts are writable. Windows 10 rejects the newer flag.
    let mut rc = unsafe {
        GetDisplayConfigBufferSizes(query | QDC_VIRTUAL_REFRESH_RATE_AWARE, &mut np, &mut nm)
    };
    let (query, extra) = if rc == ERROR_INVALID_PARAMETER {
        rc = unsafe { GetDisplayConfigBufferSizes(query, &mut np, &mut nm) };
        (query, 0)
    } else {
        (
            query | QDC_VIRTUAL_REFRESH_RATE_AWARE,
            SDC_VIRTUAL_REFRESH_RATE_AWARE,
        )
    };
    ensure!(
        rc == ERROR_SUCCESS && np > 0 && nm > 0,
        "Cannot size the active display configuration ({rc})."
    );
    let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); np as usize];
    let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); nm as usize];
    // SAFETY: Arrays match both capacities. Active queries require a null
    // topology pointer. Abort on hot-plug instead of retrying a live change.
    let rc = unsafe {
        QueryDisplayConfig(
            query,
            &mut np,
            paths.as_mut_ptr(),
            &mut nm,
            modes.as_mut_ptr(),
            null_mut(),
        )
    };
    ensure!(rc == ERROR_SUCCESS, "Cannot read active displays ({rc}).");
    paths.truncate(np as usize);
    modes.truncate(nm as usize);
    ensure!(
        np > 0
            && nm > 0
            && paths
                .iter()
                .all(|path| path.targetInfo.targetAvailable != 0)
            && paths.iter().filter(|path| is_monitor(path, key)).count() == 1,
        "A display connection is changing."
    );
    Ok((paths, modes, extra))
}

/// Resolve the exact live hardware path. Reject hybrid, mirrored or ambiguous routes.
pub(in crate::ui::factors) fn adapter_path(key: &str) -> Result<[u16; 128]> {
    let (paths, _, _) = active(key)?;
    let mut matches = paths.iter().filter(|path| is_monitor(path, key));
    let Some(path) = matches.next() else {
        anyhow::bail!("The monitor was disconnected.");
    };
    let source = path.sourceInfo.adapterId;
    let target = path.targetInfo.adapterId;
    ensure!(
        matches.next().is_none()
            && source.HighPart == target.HighPart
            && source.LowPart == target.LowPart,
        "The display is using an ambiguous GPU route."
    );
    let mut name = DISPLAYCONFIG_ADAPTER_NAME {
        header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
            r#type: DISPLAYCONFIG_DEVICE_INFO_GET_ADAPTER_NAME,
            size: size_of::<DISPLAYCONFIG_ADAPTER_NAME>() as u32,
            adapterId: target,
            id: 0,
        },
        ..Default::default()
    };
    // SAFETY: the header describes a writable adapter-name packet.
    ensure!(
        unsafe { DisplayConfigGetDeviceInfo(&raw mut name.header) } == 0
            && name.adapterDevicePath[0] != 0
            && name.adapterDevicePath.contains(&0),
        "Windows could not identify the display adapter."
    );
    Ok(name.adapterDevicePath)
}

pub(super) fn reapply(key: &str) -> Result<()> {
    let (paths, modes, extra) = active(key)?;
    let (np, nm) = (paths.len() as u32, modes.len() as u32);
    // SAFETY: Pass back exactly the active paths and modes from the same
    // query, including their original order and returned counts. Never let
    // Windows substitute modes or save anything to the display database.
    let set =
        |flags| unsafe { SetDisplayConfig(np, paths.as_ptr(), nm, modes.as_ptr(), flags | extra) };
    let rc = set(VALIDATE);
    ensure!(
        rc == 0,
        "Windows could not validate the current displays ({rc})."
    );
    let rc = set(APPLY);
    ensure!(rc == 0, "Windows rejected the mode refresh ({rc}).");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_nonpersistent_apply_requests_enumeration() {
        for flags in [VALIDATE, APPLY] {
            assert_eq!(flags & (SDC_ALLOW_CHANGES | SDC_SAVE_TO_DATABASE), 0);
            assert_ne!(flags & SDC_USE_SUPPLIED_DISPLAY_CONFIG, 0);
        }
        assert_eq!(
            VALIDATE & (SDC_APPLY | SDC_FORCE_MODE_ENUMERATION | SDC_NO_OPTIMIZATION),
            0
        );
        assert_ne!(VALIDATE & SDC_VALIDATE, 0);
        assert_eq!(APPLY & SDC_VALIDATE, 0);
        assert_ne!(APPLY & SDC_APPLY, 0);
        assert_ne!(APPLY & SDC_FORCE_MODE_ENUMERATION, 0);
    }
}
