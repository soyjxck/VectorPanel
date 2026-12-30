//! Match GDI modes to the *physical* target's preferred pixel grid.
//! Above-native resolutions alone cannot distinguish DSR from DLDSR.
use crate::display::{self, Mode, Rotation, Screen};
use anyhow::{Result, bail, ensure};
use std::{cmp::Reverse, collections::HashMap, ptr::null_mut};
use windows_registry::{LOCAL_MACHINE, Type};
use windows_sys::Win32::{
    Devices::Display::*,
    Foundation::{ERROR_INSUFFICIENT_BUFFER, ERROR_SUCCESS},
};

#[derive(Clone, Debug)]
pub struct Output {
    pub screen: Screen,
    /// The monitor interface path follows a monitor across DISPLAYn renumbering.
    /// A different connector may yield a different path. Never guess a substitute.
    pub key: String,
    /// Exact NVIDIA DisplayDatabase candidate. Callers must verify the key exists.
    /// Absent when EDID data is missing, invalid, inconsistent or ambiguous.
    pub edid: Option<String>,
    /// Preferred pixel dimensions in the current desktop orientation.
    pub native: (u32, u32),
    /// Enumerated above-native modes at the same aspect and rotation.
    pub modes: Vec<Mode>,
}

/// DSR factors measure pixel area, not the width or height multiplier.
pub fn factor(native: (u32, u32), mode: Mode) -> f64 {
    if native.0 == 0 || native.1 == 0 {
        return 0.;
    }
    (f64::from(mode.width) * f64::from(mode.height)) / (f64::from(native.0) * f64::from(native.1))
}

fn above_native(native: (u32, u32), rotation: Option<Rotation>, mode: Mode) -> bool {
    let (w, h) = native;
    if rotation != mode.rotation || w == 0 || h == 0 || mode.width <= w || mode.height <= h {
        return false;
    }
    // Driver alignment can round a scaled dimension by a few pixels. Keep the
    // aspect tolerance narrow to reject unrelated modes such as 4096x2160.
    let x = f64::from(mode.width) / f64::from(w);
    let y = f64::from(mode.height) / f64::from(h);
    (x - y).abs() <= x.max(y) * 0.003
}

fn native_size(
    pixels: (u32, u32),
    rotation: DISPLAYCONFIG_ROTATION,
    gdi: Option<Rotation>,
) -> Option<(u32, u32)> {
    let swap = match rotation {
        DISPLAYCONFIG_ROTATION_IDENTITY | DISPLAYCONFIG_ROTATION_ROTATE180 => false,
        DISPLAYCONFIG_ROTATION_ROTATE90 | DISPLAYCONFIG_ROTATION_ROTATE270 => true,
        _ => return None,
    };
    // A display change happened between the two enumerations, or its
    // orientation is unknown. Never infer it from the desktop aspect ratio.
    if swap != matches!(gdi, Some(Rotation::Left | Rotation::Right))
        || pixels.0 == 0
        || pixels.1 == 0
    {
        return None;
    }
    Some(if swap { (pixels.1, pixels.0) } else { pixels })
}

fn wide_string(value: &[u16]) -> Option<String> {
    let end = value.iter().position(|&v| v == 0)?;
    if end == 0 {
        return None;
    }
    String::from_utf16(&value[..end]).ok()
}

fn active_paths() -> Result<Vec<DISPLAYCONFIG_PATH_INFO>> {
    for _ in 0..4 {
        let (mut paths, mut modes) = (0, 0);
        // SAFETY: both size outputs are writable and queried with the same
        // flags used for the data query. Retry if a hot-plug increased a size.
        let rc =
            unsafe { GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut paths, &mut modes) };
        ensure!(
            rc == ERROR_SUCCESS,
            "Could not query Windows display sizes (code {rc})."
        );
        if paths == 0 {
            return Ok(vec![]);
        }
        let mut p = vec![DISPLAYCONFIG_PATH_INFO::default(); paths as usize];
        let mut m = vec![DISPLAYCONFIG_MODE_INFO::default(); modes as usize];
        // SAFETY: capacities match the input counts; active paths require a
        // null topology pointer. No pointer escapes the call.
        let rc = unsafe {
            QueryDisplayConfig(
                QDC_ONLY_ACTIVE_PATHS,
                &mut paths,
                p.as_mut_ptr(),
                &mut modes,
                m.as_mut_ptr(),
                null_mut(),
            )
        };
        if rc == ERROR_INSUFFICIENT_BUFFER {
            continue;
        }
        ensure!(
            rc == ERROR_SUCCESS,
            "Could not query Windows display paths (code {rc})."
        );
        p.truncate(paths as usize);
        return Ok(p);
    }
    bail!("Display connections changed during detection. Refresh and try again.")
}

fn source_name(path: &DISPLAYCONFIG_PATH_INFO) -> Option<String> {
    let mut source = DISPLAYCONFIG_SOURCE_DEVICE_NAME {
        header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
            r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
            size: size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32,
            adapterId: path.sourceInfo.adapterId,
            id: path.sourceInfo.id,
        },
        ..Default::default()
    };
    // SAFETY: the repr(C) packet starts with the header and its size and
    // request type match the writable packet behind the passed pointer.
    if unsafe { DisplayConfigGetDeviceInfo(&raw mut source.header) } != 0 {
        return None;
    }
    Some(wide_string(&source.viewGdiDeviceName)?.to_ascii_lowercase())
}

fn target(path: &DISPLAYCONFIG_PATH_INFO) -> Option<(String, (u32, u32))> {
    let info = &path.targetInfo;
    if info.targetAvailable == 0 {
        return None;
    }
    let header = DISPLAYCONFIG_DEVICE_INFO_HEADER {
        r#type: DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
        size: size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>() as u32,
        adapterId: info.adapterId,
        id: info.id,
    };
    let mut name = DISPLAYCONFIG_TARGET_DEVICE_NAME {
        header,
        ..Default::default()
    };
    let mut preferred = DISPLAYCONFIG_TARGET_PREFERRED_MODE {
        header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
            r#type: DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_PREFERRED_MODE,
            size: size_of::<DISPLAYCONFIG_TARGET_PREFERRED_MODE>() as u32,
            ..header
        },
        ..Default::default()
    };
    // SAFETY: each header is the first field of a fully allocated repr(C)
    // packet of the requested type, queried for the same active target.
    if unsafe { DisplayConfigGetDeviceInfo(&raw mut name.header) } != 0
        || unsafe { DisplayConfigGetDeviceInfo(&raw mut preferred.header) } != 0
    {
        return None;
    }
    let key = wide_string(&name.monitorDevicePath)?.to_ascii_lowercase();
    Some((key, (preferred.width, preferred.height)))
}

fn edid_name(model: &str, bytes: &[u8]) -> Option<String> {
    let base = bytes.get(..128)?;
    if base[..8] != [0, 255, 255, 255, 255, 255, 255, 0]
        || base[18] != 1
        || base.iter().copied().fold(0u8, u8::wrapping_add) != 0
    {
        return None;
    }
    let manufacturer = u16::from_be_bytes([base[8], base[9]]);
    let mut id = String::new();
    for shift in [10, 5, 0] {
        let n = ((manufacturer >> shift) & 31) as u8;
        if !(1..=26).contains(&n) {
            return None;
        }
        id.push(char::from(b'A' + n - 1));
    }
    let product = u16::from_le_bytes([base[10], base[11]]);
    let id = format!("{id}{product:04X}");
    if !model.eq_ignore_ascii_case(&id) {
        return None;
    }
    // Observed DisplayDatabase naming: the numeric EDID serial is decimal
    // without leading zeros. Week, year and checksum are uppercase hexadecimal.
    // A driver using another convention must be treated as unavailable.
    let serial = u32::from_le_bytes(base[12..16].try_into().ok()?);
    let suffix = if serial == 0 {
        String::new()
    } else {
        serial.to_string()
    };
    let year = 1990 + u16::from(base[17]);
    Some(format!(
        "{id}{suffix}_{:02X}_{year:04X}_{:02X}",
        base[16], base[127]
    ))
}

fn edid_key(key: &str) -> Option<String> {
    let mut parts = key.strip_prefix(r"\\?\display#")?.split('#');
    let (model, instance) = (parts.next()?, parts.next()?);
    if model.len() != 7
        || !model.bytes().all(|x| x.is_ascii_alphanumeric())
        || instance.is_empty()
        || !instance
            .bytes()
            .all(|x| x.is_ascii_alphanumeric() || b"&_-".contains(&x))
    {
        return None;
    }
    let path =
        format!(r"SYSTEM\CurrentControlSet\Enum\DISPLAY\{model}\{instance}\Device Parameters");
    let key = LOCAL_MACHINE.open(path).ok()?;
    let base = key.get_value("EDID").ok()?;
    if base.ty() != Type::Bytes {
        return None;
    }
    let id = edid_name(model, &base)?;
    // Windows can replace individual EDID blocks. A custom base block is
    // acceptable only when it independently confirms the same identifier.
    match key
        .open("EDID_OVERRIDE")
        .and_then(|override_key| override_key.get_value("0"))
    {
        Ok(data)
            if data.ty() == Type::Bytes
                && data.len() == 128
                && edid_name(model, &data).as_ref() == Some(&id) =>
        {
            Some(id)
        }
        Err(e)
            if e.code()
                == windows::core::HRESULT::from_win32(
                    windows_sys::Win32::Foundation::ERROR_FILE_NOT_FOUND,
                ) =>
        {
            Some(id)
        }
        _ => None,
    }
}

// IDs are local to each adapter. Check them before the name lookup can
// drop an unplugging target from a clone group.
fn is_clone(path: &DISPLAYCONFIG_PATH_INFO, paths: &[DISPLAYCONFIG_PATH_INFO]) -> bool {
    let source = |p: &DISPLAYCONFIG_PATH_INFO| {
        let id = p.sourceInfo.adapterId;
        (id.LowPart, id.HighPart, p.sourceInfo.id)
    };
    paths.iter().filter(|p| source(p) == source(path)).count() > 1
}

/// Query this when opening settings or validating a switch, not on every frame.
/// Mirrored sources cannot be switched independently. Exclude them even when
/// one of their physical targets has no preferred-mode data.
pub fn detect() -> Result<Vec<Output>> {
    let paths = active_paths()?;
    let mut sources = HashMap::new();
    let mut ids = HashMap::new();
    let mut keys = HashMap::new();
    for path in &paths {
        let source = source_name(path);
        let cloned = is_clone(path, &paths);
        let monitor = target(path).map(|(key, pixels)| {
            let edid = edid_key(&key);
            if let Some(id) = &edid {
                *ids.entry(id.clone()).or_insert(0usize) += 1;
            }
            *keys.entry(key.clone()).or_insert(0usize) += 1;
            (key, pixels, edid)
        });
        if let Some(source) = source.filter(|_| !cloned) {
            let entry = sources.entry(source);
            entry
                .and_modify(|info| *info = None)
                .or_insert(monitor.map(|data| (path.targetInfo.rotation, data)));
        }
    }
    let mut outputs = Vec::new();
    for screen in display::screens() {
        if !screen.adapter.to_ascii_uppercase().contains("NVIDIA") {
            continue;
        }
        let device = screen.device_name().to_ascii_lowercase();
        let Some(Some((rotation, (key, pixels, edid)))) = sources.remove(&device) else {
            continue;
        };
        if keys.get(&key) != Some(&1) {
            continue;
        }
        let Some(native) = native_size(pixels, rotation, screen.current.rotation) else {
            continue;
        };
        let edid = edid.filter(|id| ids.get(id) == Some(&1));
        let mut modes: Vec<_> = screen
            .modes
            .iter()
            .copied()
            .filter(|mode| above_native(native, screen.current.rotation, *mode))
            .collect();
        modes.sort_unstable_by_key(|m| (m.width, m.height, Reverse(m.hz)));
        modes.dedup();
        outputs.push(Output {
            screen,
            key,
            edid,
            native,
            modes,
        });
    }
    Ok(outputs)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mode(width: u32, height: u32) -> Mode {
        Mode {
            width,
            height,
            hz: 120,
            rotation: Some(Rotation::Normal),
        }
    }

    #[test]
    fn clone_detection_respects_adapter_and_disconnecting_target() {
        let mut first = DISPLAYCONFIG_PATH_INFO::default();
        first.targetInfo.targetAvailable = 1;
        let mut second = first;
        second.targetInfo.id = 1;
        second.targetInfo.targetAvailable = 0;
        assert!(is_clone(&first, &[first, second]));
        assert!(target(&second).is_none());
        second.sourceInfo.adapterId.LowPart = 1;
        assert!(!is_clone(&first, &[first, second]));
        second.sourceInfo.adapterId.LowPart = 0;
        second.sourceInfo.id = 1;
        assert!(!is_clone(&first, &[first, second]));
    }

    #[test]
    fn factors_use_area_and_allow_pixel_rounding() {
        let base = (3840, 2160);
        for (w, h, expected) in [
            (5120, 2880, 1.78),
            (5760, 3240, 2.25),
            (7680, 4320, 4.0),
            (4206, 2366, 1.2),
        ] {
            let m = mode(w, h);
            assert!(above_native(base, m.rotation, m));
            assert!((factor(base, m) - expected).abs() < 0.005);
        }
        for m in [
            mode(3840, 2160),
            mode(2560, 1440),
            mode(4096, 2160),
            mode(5120, 3000),
        ] {
            assert!(!above_native(base, m.rotation, m));
        }
    }

    #[test]
    fn rotated_output_keeps_current_orientation() {
        let mut m = mode(2880, 5120);
        m.rotation = Some(Rotation::Left);
        let base = native_size((3840, 2160), DISPLAYCONFIG_ROTATION_ROTATE90, m.rotation).unwrap();
        assert_eq!(base, (2160, 3840));
        assert!(above_native(base, m.rotation, m));
        assert!(!above_native(base, Some(Rotation::Right), m));
        assert_eq!(
            native_size((3840, 2160), DISPLAYCONFIG_ROTATION_IDENTITY, m.rotation),
            None
        );
        assert_eq!(
            native_size((0, 2160), DISPLAYCONFIG_ROTATION_IDENTITY, None),
            None
        );
    }

    #[test]
    fn edid_must_match_the_target_and_have_a_valid_checksum() {
        let mut data = [0u8; 128];
        data[..8].copy_from_slice(&[0, 255, 255, 255, 255, 255, 255, 0]);
        data[8..12].copy_from_slice(&[0x04, 0x43, 0xCD, 0xAB]); // ABC / ABCD
        data[16..19].copy_from_slice(&[0x13, 34, 1]);
        data[127] = data.iter().copied().fold(0u8, u8::wrapping_sub);
        let expected = format!("ABCABCD_13_07E8_{:02X}", data[127]);
        assert_eq!(edid_name("abcabcd", &data), Some(expected));
        data[12..16].copy_from_slice(&8035u32.to_le_bytes());
        data[127] = data[..127].iter().copied().fold(0u8, u8::wrapping_sub);
        let expected = format!("ABCABCD8035_13_07E8_{:02X}", data[127]);
        assert_eq!(edid_name("abcabcd", &data), Some(expected));
        assert_eq!(edid_name("ABCABCF", &data), None);
        assert_eq!(edid_name("ABCABCD", &data[..127]), None);
        data[50] ^= 1;
        assert_eq!(edid_name("ABCABCD", &data), None);
    }

    #[test]
    #[ignore = "reads physical monitor metadata and available Windows modes"]
    fn current_displays() -> Result<()> {
        let outputs = detect()?;
        assert!(!outputs.is_empty(), "No single-target NVIDIA output");
        for output in &outputs {
            println!(
                "Preferred {:?}, {} above-native modes, EDID resolved: {}",
                output.native,
                output.modes.len(),
                output.edid.is_some()
            );
            assert!(!output.key.is_empty());
            assert!(
                output
                    .modes
                    .iter()
                    .all(|m| output.screen.modes.contains(m) && factor(output.native, *m) > 1.0)
            );
        }
        Ok(())
    }
}
