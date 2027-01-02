//! FFmpeg input and encoder selection. A saved monitor is bound to its Windows
//! interface as well as the display number, which can change after a hotplug.
use super::{Options, Source, audio};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{path::Path, process::Command, ptr::null};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_ERROR_NOT_FOUND, DXGI_OUTPUT_DESC, IDXGIFactory1, IDXGIOutput,
};
use windows_sys::Win32::{
    Graphics::Gdi::*, UI::WindowsAndMessaging::EDD_GET_DEVICE_INTERFACE_NAME,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Codec {
    H264,
    Hevc,
    Av1,
}

impl Codec {
    pub fn label(self) -> &'static str {
        match self {
            Self::H264 => "H.264",
            Self::Hevc => "HEVC",
            Self::Av1 => "AV1",
        }
    }

    fn encoder(self) -> &'static str {
        match self {
            Self::H264 => "h264_nvenc",
            Self::Hevc => "hevc_nvenc",
            Self::Av1 => "av1_nvenc",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Display {
    pub label: String,
    device: String,
    interface: String,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Target {
    display: Display,
    primary: bool,
    size: (u32, u32),
    position: (i32, i32),
    rotation: u32,
    dxgi: Option<Duplication>,
}

#[derive(Debug, PartialEq, Eq)]
struct Duplication {
    adapter: u32,
    output: u32,
    nvidia: bool,
}

fn label(s: &[u16]) -> String {
    String::from_utf16_lossy(s.split(|x| *x == 0).next().unwrap_or_default())
}

fn targets() -> Vec<Target> {
    let mut targets = Vec::new();
    for i in 0.. {
        let mut gpu = DISPLAY_DEVICEW {
            cb: size_of::<DISPLAY_DEVICEW>() as u32,
            ..Default::default()
        };
        // SAFETY: both DISPLAY_DEVICE buffers set cb, and device names
        // returned by EnumDisplayDevices are NUL-terminated.
        if unsafe { EnumDisplayDevicesW(null(), i, &mut gpu, 0) } == 0 {
            break;
        }
        if gpu.StateFlags & DISPLAY_DEVICE_ATTACHED_TO_DESKTOP == 0 {
            continue;
        }
        let mut mode = DEVMODEW {
            dmSize: size_of::<DEVMODEW>() as u16,
            ..Default::default()
        };
        // SAFETY: the display name and writable DEVMODE belong to this iteration.
        if unsafe {
            EnumDisplaySettingsW(gpu.DeviceName.as_ptr(), ENUM_CURRENT_SETTINGS, &mut mode)
        } == 0
        {
            continue;
        }
        let mut screen = DISPLAY_DEVICEW {
            cb: size_of::<DISPLAY_DEVICEW>() as u32,
            ..Default::default()
        };
        // SAFETY: as above. Virtual displays may have no persistent interface.
        unsafe {
            EnumDisplayDevicesW(
                gpu.DeviceName.as_ptr(),
                0,
                &mut screen,
                EDD_GET_DEVICE_INTERFACE_NAME,
            )
        };
        let device = label(&gpu.DeviceName);
        let number = device.trim_start_matches(r"\\.\DISPLAY");
        let name = label(&screen.DeviceString);
        // SAFETY: EnumDisplaySettingsW fills the display variant of the union.
        let placement = unsafe { mode.Anonymous1.Anonymous2 };
        targets.push(Target {
            display: Display {
                label: if name.is_empty() {
                    format!("Display {number}")
                } else {
                    format!("Display {number} · {name}")
                },
                device,
                interface: label(&screen.DeviceID),
            },
            primary: gpu.StateFlags & DISPLAY_DEVICE_PRIMARY_DEVICE != 0,
            size: (mode.dmPelsWidth, mode.dmPelsHeight),
            position: (placement.dmPosition.x, placement.dmPosition.y),
            rotation: placement.dmDisplayOrientation,
            dxgi: None,
        });
    }
    targets
}

pub fn displays() -> Vec<Display> {
    targets()
        .into_iter()
        .map(|t| t.display)
        .filter(|d| !d.interface.is_empty())
        .collect()
}

pub(crate) fn screenshot_rect(display: Option<&Display>) -> Result<(i32, i32, u32, u32)> {
    let target = Target::selected(display)?;
    Ok((
        target.position.0,
        target.position.1,
        target.size.0,
        target.size.1,
    ))
}

impl Target {
    pub(super) fn hdr_output(display: Option<&Display>) -> Result<(Self, u32, (u32, u32))> {
        let mut target = Self::selected(display)?;
        ensure!(
            target.rotation == DMDO_DEFAULT,
            "HDR screenshots require an unrotated display."
        );
        let dxgi = target.duplication(true)?;
        let output = dxgi.output;
        let size = target.size;
        target.dxgi = Some(dxgi);
        Ok((target, output, size))
    }

    fn matches(&self, display: Option<&Display>) -> bool {
        match display {
            Some(d) => !d.interface.is_empty() && d == &self.display,
            None => self.primary,
        }
    }

    fn selected(display: Option<&Display>) -> Result<Self> {
        targets()
            .into_iter()
            .find(|t| t.matches(display))
            .context("The selected display is unavailable. Choose a connected display.")
    }

    fn resolve(opts: &Options) -> Result<Self> {
        let mut selection = Self::selected(opts.display.as_ref())?;
        if opts.duplication {
            ensure!(
                selection.rotation == DMDO_DEFAULT,
                "Use GDI capture for a rotated display."
            );
            selection.dxgi = Some(selection.duplication(opts.hdr)?);
        }
        Ok(selection)
    }

    pub(super) fn unchanged(&self, opts: &Options) -> bool {
        Self::resolve(opts).is_ok_and(|other| self == &other)
    }

    /// The same display is still there, even if its mode changed.
    pub(super) fn connected(&self, opts: &Options) -> bool {
        Self::selected(opts.display.as_ref()).is_ok_and(|other| other.display == self.display)
    }

    fn duplication(&self, hdr: bool) -> Result<Duplication> {
        let (screen, selection) = find_output(|d| label(&d.DeviceName) == self.display.device)?
            .context("Desktop Duplication cannot find the selected display. Choose GDI or another display.")?;
        if hdr {
            super::hdr::check_output(&screen, selection.adapter)?;
        }
        Ok(selection)
    }
}

/// WGC follows the window through DWM. Unlike a ddagrab input, the output
/// used to check HDR eligibility need not be on adapter zero.
pub(super) fn check_window_hdr(target: &super::window::Target) -> Result<()> {
    target.check()?;
    // SAFETY: target owns a live binding and the OS revalidates the HWND.
    let monitor = unsafe { MonitorFromWindow(target.hwnd().0, MONITOR_DEFAULTTONULL) };
    ensure!(
        !monitor.is_null(),
        "Move the game to an active HDR display."
    );
    let (screen, _) = find_output(|d| d.Monitor.0 == monitor)?
        .context("Cannot determine HDR status for the game's display.")?;
    super::hdr::check_color_space(&screen)
}

fn find_output(
    matches: impl Fn(&DXGI_OUTPUT_DESC) -> bool,
) -> Result<Option<(IDXGIOutput, Duplication)>> {
    // DXGI output indices are per adapter. Explicitly bind both, since a
    // Windows display number is unrelated to the output enumeration order.
    // SAFETY: owned COM interfaces, queried synchronously on this worker.
    let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1()? };
    for adapter in 0.. {
        let gpu = match unsafe { factory.EnumAdapters1(adapter) } {
            Ok(gpu) => gpu,
            Err(e) if e.code() == DXGI_ERROR_NOT_FOUND => break,
            Err(e) => return Err(e.into()),
        };
        for output in 0.. {
            let screen = match unsafe { gpu.EnumOutputs(output) } {
                Ok(screen) => screen,
                Err(e) if e.code() == DXGI_ERROR_NOT_FOUND => break,
                Err(e) => return Err(e.into()),
            };
            let desc = unsafe { screen.GetDesc()? };
            if desc.AttachedToDesktop.as_bool() && matches(&desc) {
                return Ok(Some((
                    screen,
                    Duplication {
                        adapter,
                        output,
                        nvidia: unsafe { gpu.GetDesc1()? }.VendorId == 0x10de,
                    },
                )));
            }
        }
    }
    Ok(None)
}

// Adapted from RustCap rust/src/game_media/frames.rs, Size::video (MIT,
// DevTechProfile 2018–2026). Fit inside the selected box without upscaling.
// NVENC and 4:2:0 require even dimensions.
fn dimensions((w, h): (u32, u32), cap: u32) -> Result<(u32, u32)> {
    ensure!(
        (64..=32768).contains(&w) && (64..=32768).contains(&h),
        "Unsupported capture size."
    );
    let (mut width, mut height) = (w, h);
    if cap != 0 {
        let max_width = cap * 16 / 9;
        if width > max_width {
            height = height * max_width / width;
            width = max_width;
        }
        if height > cap {
            width = w * cap / h;
            height = cap;
        }
    }
    width &= !1;
    height &= !1;
    ensure!(
        width >= 64 && height >= 64,
        "The selected video size is too small."
    );
    Ok((width, height))
}

// Converting from RGB defaults to BT.601, which players do not expect of HD.
const MATRIX: &str = "out_color_matrix=bt709:out_range=tv";

// FFmpeg only says that no capable device was found.
fn check_encoder_size(opts: &Options, (w, h): (u32, u32)) -> Result<()> {
    ensure!(
        !opts.nvenc || opts.codec != Codec::H264 || (w <= 4096 && h <= 4096),
        "H.264 with NVENC supports up to 4096 pixels per side and this video would be {w} × {h}. Choose HEVC, AV1 or a maximum size."
    );
    Ok(())
}

fn filters(opts: &Options, size: (u32, u32), dda: Option<&Duplication>) -> Result<String> {
    let (w, h) = dimensions(size, opts.max_height)?;
    check_encoder_size(opts, (w, h))?;
    if dda.is_some_and(|capture| capture.nvidia) && opts.nvenc && size == (w, h) {
        // Feed D3D11 frames directly to NVENC at native size.
        return Ok(String::new());
    }
    let mut filter = String::new();
    if dda.is_some() {
        filter.push_str("hwdownload,format=bgra,");
    }
    if (size.0 & !1, size.1 & !1) != size {
        filter.push_str("crop=trunc(iw/2)*2:trunc(ih/2)*2,");
    }
    if (size.0 & !1, size.1 & !1) != (w, h) {
        filter.push_str(&format!("scale={w}:{h}:flags=bicubic:{MATRIX},setsar=1,"));
    } else {
        filter.push_str(&format!("scale={MATRIX},"));
    }
    filter.push_str("format=yuv420p");
    Ok(filter)
}

fn chain(filters: &[&str]) -> String {
    let used: Vec<_> = filters.iter().copied().filter(|f| !f.is_empty()).collect();
    used.join(",")
}

fn desktop(cmd: &mut Command, opts: &Options, t: &Target, filter: &str) {
    let cursor = u8::from(opts.cursor);
    if let Some(dda) = &t.dxgi {
        let mut graph = format!(
            "ddagrab=output_idx={}:framerate={}:draw_mouse={cursor}",
            dda.output, opts.fps
        );
        if !filter.is_empty() {
            graph.push(',');
            graph.push_str(filter);
        }
        graph.push_str("[video]");
        cmd.args([
            "-init_hw_device",
            &format!("d3d11va=desktop:{}", dda.adapter),
            "-filter_hw_device",
            "desktop",
            "-filter_complex",
            &graph,
        ]);
    } else {
        cmd.args([
            "-f",
            "gdigrab",
            "-framerate",
            &opts.fps.to_string(),
            "-draw_mouse",
            &cursor.to_string(),
            "-offset_x",
            &t.position.0.to_string(),
            "-offset_y",
            &t.position.1.to_string(),
            "-video_size",
            &format!("{}x{}", t.size.0, t.size.1),
            "-i",
            "desktop",
        ]);
    }
}

pub(super) fn window_input(
    cmd: &mut Command,
    path: &str,
    opts: &Options,
    size: (u32, u32),
) -> Result<String> {
    ensure!(opts.window_only, "Select game window capture first.");
    super::hdr::validate(opts)?;
    if opts.hdr {
        Ok(super::hdr::window_input(
            cmd,
            path,
            size,
            opts.fps,
            dimensions(size, opts.max_height)?,
        ))
    } else {
        super::window_feed::raw_input(cmd, path, super::window::PixelFormat::Bgra8, size, opts.fps);
        filters(opts, size, None)
    }
}

// Older FFmpeg releases only offered regex-based window selection. Require
// explicit HWND and resize support. Never search by title or switch to a display.
pub(super) fn gpu_window(opts: &Options, ffmpeg: &Path) -> Result<Option<(u32, u32)>> {
    let Some(target) = opts.window.as_ref().filter(|_| {
        opts.window_only
            && opts.gpu_window
            && opts.nvenc
            && !opts.hdr
            && opts.window_filter.is_none()
    }) else {
        return Ok(None);
    };
    use std::{
        io::{Read, Seek},
        process::Stdio,
        time::{Duration, Instant},
    };
    let mut help = tempfile::tempfile_in(&opts.folder)?;
    let mut cmd = Command::new(ffmpeg);
    cmd.args(["-hide_banner", "-nostdin", "-h", "filter=gfxcapture"]);
    let mut process =
        super::Process::spawn_with_output(&mut cmd, &opts.folder, Stdio::from(help.try_clone()?))?;
    let start = Instant::now();
    loop {
        if let Some(exit) = process.process.try_wait()? {
            if !exit.success() {
                return Ok(None);
            }
            break;
        }
        if start.elapsed() > Duration::from_secs(2) {
            return Ok(None);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    help.rewind()?;
    let mut text = String::new();
    help.take(32768).read_to_string(&mut text)?;
    if ![
        "hwnd",
        "capture_cursor",
        "resize_mode",
        "scale_aspect",
        "scale_mode",
        "dup_frames",
    ]
    .iter()
    .all(|s| text.contains(s))
    {
        return Ok(None);
    }
    Ok(Some(dimensions(target.client_size()?, opts.max_height)?))
}

pub(super) fn input(
    opts: &Options,
    ffmpeg: &Path,
    source: Source,
    mut audio: Option<&mut audio::Audio>,
    window: Option<&super::window_feed::Feed>,
    gpu_window: Option<(u32, u32)>,
) -> Result<(Command, Option<Target>)> {
    let mut cmd = Command::new(ffmpeg);
    cmd.args([
        "-hide_banner",
        "-loglevel",
        "error",
        "-nostats",
        if audio.is_some() || window.is_some() {
            "-nostdin"
        } else {
            "-stdin"
        },
    ]);
    ensure!(
        opts.window_only == (window.is_some() || gpu_window.is_some())
            && !(window.is_some() && gpu_window.is_some()),
        "Choose a game window before starting capture."
    );
    let graph = gpu_window.is_some() || (opts.duplication && !opts.hdr && !opts.window_only);
    let delay = match &mut audio {
        Some(audio) if graph => audio.start_before_video()?,
        _ => String::new(),
    };
    let (target, filter) = match source {
        _ if let Some((width, height)) = gpu_window => {
            let target = opts.window.as_ref().context("Missing game window.")?;
            target.before_start()?;
            check_encoder_size(opts, (width, height))?;
            let handle = target.hwnd().0 as usize;
            ensure!(handle != 0, "Missing game window.");
            let capture = format!(
                "gfxcapture=hwnd={handle}:capture_cursor={}:max_framerate={}:width={width}:height={height}:resize_mode=scale_aspect:scale_mode=bicubic:dup_frames=1",
                u8::from(opts.cursor),
                opts.fps
            );
            cmd.args(["-filter_complex", &(chain(&[&capture, &delay]) + "[video]")]);
            (None, String::new())
        }
        _ if opts.window_only => {
            let filter = window
                .context("Missing game window.")?
                .input(&mut cmd, opts)?;
            (None, filter)
        }
        Source::Primary => {
            let t = Target::resolve(opts)?;
            let filter = if opts.hdr {
                let d = t
                    .dxgi
                    .as_ref()
                    .context("HDR requires Desktop Duplication.")?;
                super::hdr::input(
                    &mut cmd,
                    opts,
                    d.output,
                    dimensions(t.size, opts.max_height)?,
                )?
            } else {
                let filter = filters(opts, t.size, t.dxgi.as_ref())?;
                desktop(&mut cmd, opts, &t, &chain(&[&delay, &filter]));
                filter
            };
            (Some(t), filter)
        }
        #[cfg(test)]
        Source::Pattern => {
            let pattern = format!("testsrc2=size=320x180:rate={},realtime", opts.fps);
            let filter = filters(opts, (320, 180), None)?;
            if opts.duplication {
                // Exercise the filter-source graph and first-input PCM mapping
                // without initializing DXGI or accessing any real display.
                let graph = chain(&[&pattern, &delay, &filter]) + "[video]";
                cmd.args(["-filter_complex", &graph]);
            } else {
                cmd.args(["-f", "lavfi", "-i", &pattern]);
            }
            (None, filter)
        }
    };
    if let Some(audio) = audio {
        audio.add_input(&mut cmd, graph, opts)?;
    } else {
        cmd.arg("-an");
    }
    if graph {
        cmd.args(["-map", "[video]"]);
    } else {
        cmd.args(["-map", "0:v:0", "-vf", &filter]);
    }
    cmd.args(["-r", &opts.fps.to_string(), "-c:v"]);
    match source {
        #[cfg(test)]
        Source::Pattern if !opts.nvenc => {
            cmd.arg("mpeg4");
        }
        _ if opts.nvenc => {
            let preset = if opts.fps >= 120 { "p2" } else { "p4" };
            cmd.args([opts.codec.encoder(), "-preset", preset]);
        }
        _ => {
            cmd.args(["libx264", "-preset", "veryfast"]);
        }
    }
    if opts.hdr {
        super::hdr::encode(&mut cmd, opts.codec);
    } else if !filter.is_empty() {
        cmd.args([
            "-colorspace",
            "bt709",
            "-color_primaries",
            "bt709",
            "-color_trc",
            "bt709",
            "-color_range",
            "tv",
        ]);
    }
    let rate = format!("{}M", opts.bitrate);
    cmd.args([
        "-b:v",
        &rate,
        "-maxrate",
        &rate,
        "-bufsize",
        &format!("{}M", opts.bitrate * 2),
    ]);
    Ok((cmd, target))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fit_preserves_aspect_even_edges_and_native_limit() {
        assert_eq!(dimensions((3840, 2160), 1080).unwrap(), (1920, 1080));
        assert_eq!(dimensions((1920, 1200), 1080).unwrap(), (1728, 1080));
        assert_eq!(dimensions((3440, 1440), 1080).unwrap(), (1920, 802));
        assert_eq!(dimensions((1080, 1920), 720).unwrap(), (404, 720));
        assert_eq!(dimensions((1199, 701), 2160).unwrap(), (1198, 700));
        assert_eq!(dimensions((4096, 2160), 0).unwrap(), (4096, 2160));
        assert!(dimensions((0, 0), 720).is_err());
    }

    #[test]
    fn a_display_too_large_for_h264_names_the_settings_that_work() {
        let mut options = Options::default();
        let error = filters(&options, (5120, 1440), None).unwrap_err();
        assert!(error.to_string().contains("HEVC, AV1 or a maximum size"));
        assert!(filters(&options, (4096, 2160), None).is_ok());
        options.max_height = 1440;
        assert!(filters(&options, (5120, 2880), None).is_ok());
        options.max_height = 0;
        options.codec = Codec::Hevc;
        assert!(filters(&options, (5120, 1440), None).is_ok());
        options.codec = Codec::H264;
        options.nvenc = false;
        assert!(filters(&options, (5120, 1440), None).is_ok());
    }

    #[test]
    fn converted_sdr_video_is_tagged_as_bt709() -> Result<()> {
        let tagged = |opts: &Options| -> Result<bool> {
            let (cmd, _) = input(opts, Path::new("ffmpeg"), Source::Pattern, None, None, None)?;
            let args: Vec<_> = cmd.get_args().collect();
            Ok(args.windows(2).any(|a| a == ["-colorspace", "bt709"]))
        };
        assert!(tagged(&Options::default())?);
        Ok(())
    }

    fn target() -> Target {
        Target {
            display: Display {
                label: "Test".into(),
                device: "Test".into(),
                interface: "test-monitor".into(),
            },
            primary: false,
            size: (3840, 2160),
            position: (-3840, 0),
            rotation: 0,
            dxgi: Some(Duplication {
                adapter: 2,
                output: 3,
                nvidia: true,
            }),
        }
    }

    #[test]
    fn a_replacement_monitor_never_matches_a_fixed_selection() {
        let mut monitor = target();
        let selected = monitor.display.clone();
        assert!(monitor.matches(Some(&selected)));
        assert!(!monitor.matches(None));
        monitor.primary = true;
        monitor.display.interface = "different-physical-device".into();
        assert!(monitor.matches(None));
        assert!(!monitor.matches(Some(&selected)));
        monitor.display.interface.clear();
        assert!(!monitor.matches(Some(&monitor.display)));
    }

    #[test]
    fn explicit_adapter_and_output_keep_d3d11_frames_on_nvidia() {
        let mut options = Options {
            fps: 240,
            cursor: false,
            duplication: true,
            ..Default::default()
        };
        let mut monitor = target();
        let chain = filters(&options, monitor.size, monitor.dxgi.as_ref()).unwrap();
        assert!(chain.is_empty());
        let mut cmd = Command::new("test");
        desktop(&mut cmd, &options, &monitor, &chain);
        let args: Vec<_> = cmd.get_args().map(|a| a.to_str().unwrap()).collect();
        assert!(args.contains(&"d3d11va=desktop:2"));
        assert!(args.contains(&"ddagrab=output_idx=3:framerate=240:draw_mouse=0[video]"));
        assert!(!args.contains(&"gdigrab"));
        options.max_height = 1080;
        assert_eq!(
            filters(&options, monitor.size, monitor.dxgi.as_ref()).unwrap(),
            "hwdownload,format=bgra,scale=1920:1080:flags=bicubic:out_color_matrix=bt709:out_range=tv,setsar=1,format=yuv420p"
        );
        options.max_height = 0;
        monitor.dxgi.as_mut().unwrap().nvidia = false;
        assert_eq!(
            filters(&options, monitor.size, monitor.dxgi.as_ref()).unwrap(),
            "hwdownload,format=bgra,scale=out_color_matrix=bt709:out_range=tv,format=yuv420p"
        );
    }

    #[test]
    fn empty_filters_leave_no_gap_in_a_graph() {
        assert_eq!(chain(&["capture", "", "scale"]), "capture,scale");
        assert_eq!(chain(&["", ""]), "");
    }

    #[test]
    fn gdi_scopes_to_explicit_monitor_even_left_of_primary() {
        let mut monitor = target();
        monitor.dxgi = None;
        let mut cmd = Command::new("test");
        desktop(&mut cmd, &Options::default(), &monitor, "");
        let args: Vec<_> = cmd.get_args().map(|a| a.to_str().unwrap()).collect();
        assert!(args.windows(2).any(|a| a == ["-offset_x", "-3840"]));
        assert!(args.windows(2).any(|a| a == ["-video_size", "3840x2160"]));
        assert!(args.windows(2).any(|a| a == ["-draw_mouse", "1"]));
    }
}
