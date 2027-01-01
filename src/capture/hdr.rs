//! Desktop Duplication and WGC supply Windows' linear FP16 scRGB framebuffer.
//! Keep float data until the Vulkan conversion to limited-range BT.2020 PQ.
use super::{Codec, Options, window, window_feed};
use crate::filters::{Capture, Look};
use anyhow::{Context, Result, ensure};
use std::{
    fmt::Write as _,
    io::Write as _,
    path::Path,
    process::Command,
    time::{Duration, Instant},
};
use windows::{
    Win32::Graphics::Dxgi::{
        Common::DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020, IDXGIOutput, IDXGIOutput6,
    },
    core::Interface,
};

#[cfg(test)]
mod tests;

pub(crate) fn supported(options: &Options) -> bool {
    (options.window_only || options.duplication)
        && options.nvenc
        && matches!(options.codec, Codec::Hevc | Codec::Av1)
}

pub(super) fn validate(options: &Options) -> Result<()> {
    ensure!(
        !options.hdr || supported(options),
        "HDR video requires a game window or Desktop Duplication and NVENC HEVC or AV1."
    );
    Ok(())
}

pub(super) fn check_output(screen: &IDXGIOutput, adapter: u32) -> Result<()> {
    // The separate lavfi input creates its own D3D11 hardware device on
    // the default adapter, equivalent to IDXGIFactory1::EnumAdapters(0).
    ensure!(
        adapter == 0,
        "HDR requires a display on the default graphics adapter."
    );
    check_color_space(screen)
}

pub(super) fn check_color_space(screen: &IDXGIOutput) -> Result<()> {
    let output: IDXGIOutput6 = screen
        .cast()
        .context("This display cannot report HDR status.")?;
    // SAFETY: the queried COM interface is owned and the descriptor is returned by value.
    let desc = unsafe { output.GetDesc1()? };
    ensure!(
        desc.ColorSpace == DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020,
        "Enable HDR in Windows for the selected display or turn HDR capture off."
    );
    Ok(())
}

pub(super) fn input(
    cmd: &mut Command,
    options: &Options,
    output: u32,
    size: (u32, u32),
) -> Result<String> {
    validate(options)?;
    ensure!(
        !options.window_only,
        "A game window cannot use desktop capture."
    );
    ensure!(options.hdr, "HDR recording is off.");
    let cursor = u8::from(options.cursor);
    let source = desktop_source(output, options.fps, cursor);
    Ok(convert(cmd, &source, size))
}

fn desktop_source(output: u32, fps: u32, cursor: u8) -> String {
    format!(
        "ddagrab=output_idx={output}:framerate={fps}:draw_mouse={cursor}:output_fmt=rgbaf16:allow_fallback=0,hwdownload,format=rgbaf16le"
    )
}

pub(crate) fn check_window(target: &window::Target, effect: Option<Look>) -> Result<()> {
    if effect.is_some_and(|look| look.expands_hdr()) {
        target.check()
    } else {
        target.check_hdr()
    }
}

pub(super) fn window_source(
    target: window::Target,
    cursor: bool,
    effect: Option<Look>,
) -> Result<Capture> {
    check_window(&target, effect)?;
    Capture::hdr(target, cursor, effect)
}

fn init(cmd: &mut Command) {
    cmd.args(["-init_hw_device", "vulkan=hdr", "-filter_hw_device", "hdr"]);
}

fn convert(cmd: &mut Command, source: &str, size: (u32, u32)) -> String {
    // DDA uses a separate D3D11 input device. Only the filter runs on Vulkan.
    init(cmd);
    cmd.args(["-f", "lavfi", "-i", source]);
    video_filter(size)
}

pub(super) fn window_input(
    cmd: &mut Command,
    path: &str,
    source_size: (u32, u32),
    fps: u32,
    output_size: (u32, u32),
) -> String {
    init(cmd);
    window_feed::raw_input(
        cmd,
        path,
        window::PixelFormat::Rgba16Float,
        source_size,
        fps,
    );
    video_filter(output_size)
}

fn video_filter(size: (u32, u32)) -> String {
    convert_pq(
        size,
        "format=p010le:range=tv:color_primaries=bt2020:colorspace=bt2020nc",
    )
}

fn convert_pq((w, h): (u32, u32), output: &str) -> String {
    // A desktop's unused alpha channel may be zero. Make it opaque before
    // compositing. The shader is a constant, passed inline as FFmpeg hex.
    let mut shader = String::new();
    for byte in
        b"//!HOOK RGB\n//!BIND HOOKED\nvec4 hook(){return vec4(HOOKED_tex(HOOKED_pos).rgb,1.0);}\n"
    {
        write!(shader, "{byte:02x}").unwrap();
    }
    // Windows scRGB 1.0 = 80 cd/m². libplacebo's linear reference is
    // 203 cd/m². The gain 80 / 203 preserves absolute luminance over 1.0.
    // Converting via swscale before this step would clamp highlights.
    format!(
        "setparams=range=full:color_primaries=bt709:color_trc=linear:colorspace=gbr,\
        libplacebo=w={w}:h={h}:{output}:\
        color_trc=smpte2084:peak_detect=0:tonemapping=clip:gamut_mode=clip:contrast_recovery=0:\
        contrast=0.39408867:custom_shader_bin={shader},setsar=1"
    )
}

pub(crate) fn screenshot(
    folder: &Path,
    display: Option<&super::Display>,
    ffmpeg: &Path,
) -> Result<Vec<u8>> {
    super::check_ffmpeg(ffmpeg)?;
    let (target, output, size) = super::video::Target::hdr_output(display)?;
    let temp = tempfile::tempdir_in(folder)?;
    let bytes = encode_still(ffmpeg, temp.path(), &desktop_source(output, 30, 0), size)?;
    ensure!(
        super::video::Target::hdr_output(display)?.0 == target,
        "The HDR display changed during capture."
    );
    Ok(bytes)
}

fn encode_still(ffmpeg: &Path, work: &Path, source: &str, size: (u32, u32)) -> Result<Vec<u8>> {
    let mut cmd = still_command(ffmpeg, work);
    cmd.args(["-f", "lavfi", "-i", source]);
    finish_still(cmd, work, size, None)
}

pub(crate) fn window_screenshot(
    folder: &Path,
    target: window::Target,
    effect: Option<Look>,
    ffmpeg: &Path,
) -> Result<Vec<u8>> {
    super::check_ffmpeg(ffmpeg)?;
    let mut source = window_source(target.clone(), false, effect)?;
    let frame = source
        .next(Duration::from_secs(3))?
        .context("The selected window did not produce an HDR frame.")?;
    drop(source);
    check_window(&target, effect)?;
    let work = tempfile::tempdir_in(folder)?;
    encode_window_still(ffmpeg, work.path(), frame)
}

fn encode_window_still(ffmpeg: &Path, work: &Path, frame: window::Frame) -> Result<Vec<u8>> {
    frame.validate(true)?;
    let size = (frame.width, frame.height);
    let mut cmd = still_command(ffmpeg, work);
    window_feed::raw_input(&mut cmd, "pipe:0", frame.format, size, 1);
    finish_still(cmd, work, size, Some(frame.pixels))
}

fn still_command(ffmpeg: &Path, work: &Path) -> Command {
    let mut cmd = Command::new(ffmpeg);
    cmd.current_dir(work)
        .args(["-nostdin", "-hide_banner", "-loglevel", "error"]);
    init(&mut cmd);
    cmd
}

fn finish_still(
    mut cmd: Command,
    work: &Path,
    size: (u32, u32),
    pixels: Option<Vec<u8>>,
) -> Result<Vec<u8>> {
    // Keep full-range RGB throughout, including the final planar-to-packed step.
    let filter = convert_pq(
        size,
        "format=gbrp16le:range=pc:color_primaries=bt2020:colorspace=gbr",
    );
    cmd.args([
        "-map",
        "0:v:0",
        "-vf",
        &format!("{filter},format=rgb48be"),
        "-frames:v",
        "1",
        "-c:v",
        "png",
        "-pix_fmt",
        "rgb48be",
        "-color_range",
        "pc",
        "-color_primaries",
        "bt2020",
        "-color_trc",
        "smpte2084",
        "-colorspace",
        "rgb",
        "-n",
        "-f",
        "image2pipe",
        "frame.png",
    ]);
    let mut encoder = super::Process::spawn(&mut cmd, work)?;
    // Keep the raw window on a private pipe. The independent writer lets a
    // stalled encoder time out even if its input buffer fills.
    let writer = if let Some(pixels) = pixels {
        let mut stdin = encoder
            .process
            .stdin
            .take()
            .context("Missing HDR input pipe.")?;
        Some(
            std::thread::Builder::new()
                .name("hdr-still".into())
                .spawn(move || stdin.write_all(&pixels))?,
        )
    } else {
        None
    };
    let started = Instant::now();
    loop {
        if let Some(exit) = encoder.process.try_wait()? {
            ensure!(
                exit.success(),
                "HDR screenshot failed. {}",
                encoder.diagnostic()
            );
            break;
        }
        ensure!(
            started.elapsed() < Duration::from_secs(15),
            "Timed out waiting for HDR screenshot."
        );
        std::thread::sleep(Duration::from_millis(15));
    }
    if let Some(writer) = writer {
        writer
            .join()
            .map_err(|_| anyhow::anyhow!("HDR input worker stopped."))??;
    }
    let output = work.join("frame.png");
    ensure!(
        std::fs::metadata(&output)?.len() <= 220 << 20,
        "HDR screenshot exceeds the size limit."
    );
    let bytes = std::fs::read(output)?;
    ensure!(
        valid_hdr_png(&bytes, size),
        "FFmpeg did not produce a 16-bit BT.2020 PQ PNG. Choose a recent FFmpeg build."
    );
    Ok(bytes)
}

fn valid_hdr_png(png: &[u8], (width, height): (u32, u32)) -> bool {
    if png.len() < 61
        || !png.starts_with(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR")
        || png.get(16..20) != Some(width.to_be_bytes().as_slice())
        || png.get(20..24) != Some(height.to_be_bytes().as_slice())
        || png.get(24..26) != Some(&[16, 2])
        || !png.ends_with(b"\0\0\0\0IEND\xaeB\x60\x82")
    {
        return false;
    }
    let mut chunks = &png[33..];
    while chunks.len() >= 12 {
        let len = u32::from_be_bytes(chunks[..4].try_into().unwrap()) as usize;
        if len > chunks.len() - 12 || &chunks[4..8] == b"IDAT" {
            return false;
        }
        if &chunks[4..8] == b"cICP" {
            return len == 4 && chunks[8..12] == [9, 16, 0, 1];
        }
        chunks = &chunks[len + 12..];
    }
    false
}

pub(super) fn encode(cmd: &mut Command, codec: Codec) {
    if codec == Codec::Hevc {
        cmd.args(["-profile:v", "main10"]);
    }
    // '+' forbids implicit format negotiation down to 8 bits.
    cmd.args([
        "-pix_fmt",
        "+p010le",
        "-color_range",
        "tv",
        "-color_primaries",
        "bt2020",
        "-color_trc",
        "smpte2084",
        "-colorspace",
        "bt2020nc",
    ]);
}
