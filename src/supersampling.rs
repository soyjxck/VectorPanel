//! Match GDI modes to the *physical* target's preferred pixel grid.
//! Above-native resolutions alone cannot distinguish DSR from DLDSR.
use crate::display::{self, Mode, Rotation, Screen};
use anyhow::{Result, bail, ensure};
use std::{cmp::Reverse, collections::HashMap, ptr::null_mut};
use windows_registry::{Key, LOCAL_MACHINE, Type};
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

fn device_parameters(key: &str) -> Option<(&str, Key)> {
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
    Some((model, LOCAL_MACHINE.open(path).ok()?))
}

fn edid_key(key: &str) -> Option<String> {
    let (model, key) = device_parameters(key)?;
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

/// Sizes the monitor itself accepts according to its EDID, including blocks that
/// Windows was told to replace. Empty when it can't be read.
pub fn advertised(key: &str) -> Vec<(u32, u32)> {
    let Some((_, key)) = device_parameters(key) else {
        return vec![];
    };
    let mut edid = key
        .get_value("EDID")
        .map(|data| data.to_vec())
        .unwrap_or_default();
    if let Ok(replaced) = key.open("EDID_OVERRIDE") {
        for index in 0..8 {
            if let Ok(data) = replaced.get_value(index.to_string())
                && data.len() == 128
            {
                let end = (index + 1) * 128;
                edid.resize(edid.len().max(end), 0);
                edid[end - 128..end].copy_from_slice(&data);
            }
        }
    }
    edid_sizes(&edid)
}

// Only progressive modes, like the Windows list. CTA-861 numbers the common TV
// formats, and only those above the lowest native size matter here.
fn vic_size(code: u8) -> Option<(u32, u32)> {
    // Codes up to 64 use the top bit to mark a native format.
    let code = if (129..=192).contains(&code) {
        code & 127
    } else {
        code
    };
    Some(match code {
        16 | 31..=34 | 63 | 64 | 72..=78 | 111 | 112 => (1920, 1080),
        93..=97 | 103..=107 | 114 | 116..=120 => (3840, 2160),
        121..=127 | 193 => (5120, 2160),
        194..=209 => (7680, 4320),
        _ => return None,
    })
}

fn detailed_size(timing: &[u8]) -> Option<(u32, u32)> {
    let side =
        |low: usize, high: usize| u32::from(timing[low]) | (u32::from(timing[high]) & 0xF0) << 4;
    let clock = timing[0] != 0 || timing[1] != 0;
    let interlaced = timing[17] & 0x80 != 0;
    (clock && !interlaced).then(|| (side(2, 4), side(5, 7)))
}

fn edid_sizes(edid: &[u8]) -> Vec<(u32, u32)> {
    let mut sizes = vec![];
    for (index, block) in edid.as_chunks::<128>().0.iter().enumerate() {
        let timings = match (index, block[0]) {
            (0, _) => 54,
            (_, 0x02) => {
                let end = usize::from(block[2]).min(127);
                cta_sizes(block.get(4..end).unwrap_or_default(), &mut sizes);
                if end < 4 { 127 } else { end }
            }
            (_, 0x70) => {
                let end = (5 + usize::from(block[2])).min(127);
                display_id_sizes(&block[5..end], &mut sizes);
                continue;
            }
            _ => continue,
        };
        let end = if index == 0 { 126 } else { 127 };
        sizes.extend(
            block[timings..end]
                .as_chunks::<18>()
                .0
                .iter()
                .filter_map(|timing| detailed_size(timing)),
        );
    }
    sizes.sort_unstable();
    sizes.dedup();
    sizes
}

fn cta_sizes(mut data: &[u8], sizes: &mut Vec<(u32, u32)>) {
    while let [head, rest @ ..] = data {
        let Some((payload, next)) = rest.split_at_checked(usize::from(head & 31)) else {
            return;
        };
        data = next;
        match (head >> 5, payload) {
            (2, codes) | (7, [14, codes @ ..]) => {
                sizes.extend(codes.iter().copied().filter_map(vic_size));
            }
            // HDMI 1.4 lists its first 4K formats separately, after optional
            // latency fields.
            (3, [0x03, 0x0C, 0x00, _, _, _, _, flags, rest @ ..]) if flags & 0x20 != 0 => {
                let skip = 2 * usize::from(flags >> 7) + 2 * usize::from(flags >> 6 & 1);
                if let Some([_, lengths, codes @ ..]) = rest.get(skip..)
                    && codes
                        .iter()
                        .take(usize::from(lengths >> 5))
                        .any(|code| (1..=3).contains(code))
                {
                    sizes.push((3840, 2160));
                }
            }
            _ => {}
        }
    }
}

fn display_id_sizes(mut data: &[u8], sizes: &mut Vec<(u32, u32)>) {
    while let [tag, revision, len, rest @ ..] = data {
        let Some((payload, next)) = rest.split_at_checked(usize::from(*len)) else {
            return;
        };
        data = next;
        // Detailed timings of version 1 and 2. The latter can be longer.
        let width = match tag {
            0x03 => 20,
            0x22 => 20 + usize::from(revision >> 4 & 7),
            _ => continue,
        };
        for timing in payload.chunks_exact(width) {
            let side = |i: usize| u32::from(u16::from_le_bytes([timing[i], timing[i + 1]])) + 1;
            if timing[3] & 0x10 == 0 {
                sizes.push((side(4), side(12)));
            }
        }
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
    fn monitor_sizes_come_from_every_kind_of_edid_block() {
        fn timing(w: u32, h: u32, interlaced: bool) -> [u8; 18] {
            let mut t = [0; 18];
            t[0] = 1;
            (t[2], t[4]) = (w as u8, (w >> 4) as u8 & 0xF0);
            (t[5], t[7]) = (h as u8, (h >> 4) as u8 & 0xF0);
            t[17] = u8::from(interlaced) << 7;
            t
        }
        let mut base = vec![0u8; 128];
        base[54..72].copy_from_slice(&timing(2560, 1440, false));
        base[72..90].copy_from_slice(&timing(1920, 540, true));
        // A monitor name has no pixel clock.
        base[90..108].copy_from_slice(b"\0\0\0\xFC\0MONITOR NAME\n");
        assert_eq!(edid_sizes(&base), [(2560, 1440)]);
        assert_eq!(edid_sizes(&base[..100]), []);

        let extension = |bytes: &[u8]| {
            let mut edid = base.clone();
            edid.extend_from_slice(bytes);
            edid.resize(256, 0);
            edid_sizes(&edid)
        };
        let native = (2560, 1440);
        let uhd = (3840, 2160);
        // Native 1080p60 and 4K60 as CTA codes, then a detailed timing.
        let mut cta = vec![2, 3, 7, 0, 0x42, 0x90, 97];
        cta.extend(timing(3440, 1440, false));
        assert_eq!(extension(&cta), [(1920, 1080), native, (3440, 1440), uhd]);
        // 4K only with reduced chroma.
        assert_eq!(extension(&[2, 3, 7, 0, 0xE2, 14, 96]), [native, uhd]);
        // HDMI 1.4 with one pair of latency fields.
        let hdmi = [
            2, 3, 17, 0, 0x6C, 3, 12, 0, 0x10, 0, 0, 60, 0xA0, 1, 1, 0, 0x20,
        ];
        assert_eq!(extension(&hdmi), [native]);
        let hdmi = [
            2, 3, 18, 0, 0x6D, 3, 12, 0, 0x10, 0, 0, 60, 0xA0, 1, 1, 0, 0x20, 1,
        ];
        assert_eq!(extension(&hdmi), [native, uhd]);
        // A DisplayID detailed timing holds each side minus one.
        let mut id = vec![0x70, 0x12, 23, 0, 0, 3, 0, 20];
        let mut detail = [0u8; 20];
        detail[4..6].copy_from_slice(&5119u16.to_le_bytes());
        detail[12..14].copy_from_slice(&2879u16.to_le_bytes());
        id.extend(detail);
        assert_eq!(extension(&id), [native, (5120, 2880)]);
        // Lengths that run past the block are ignored.
        for bad in [
            vec![2, 3, 255, 0, 0x5F],
            vec![2, 3, 1],
            vec![0x70, 0x12, 255, 0, 0, 3, 0, 255],
        ] {
            assert_eq!(extension(&bad), [native]);
        }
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
