use super::*;
use crate::capture::{Event, check_ffmpeg, replay::Buffer};
use std::{fs, path::PathBuf, sync::mpsc};

fn settings() -> Options {
    Options {
        hdr: true,
        codec: Codec::Hevc,
        duplication: true,
        ..Options::default()
    }
}

#[test]
fn reject_incompatible_paths_instead_of_tagging_them_as_hdr() {
    assert!(!Options::default().hdr);
    assert!(validate(&settings()).is_ok());
    assert!(
        validate(&Options {
            codec: Codec::Av1,
            ..settings()
        })
        .is_ok()
    );
    for opts in [
        Options {
            duplication: false,
            ..settings()
        },
        Options {
            window_only: true,
            ..settings()
        },
        Options {
            codec: Codec::H264,
            ..settings()
        },
        Options {
            nvenc: false,
            ..settings()
        },
    ] {
        let mut cmd = Command::new("ffmpeg");
        assert!(input(&mut cmd, &opts, 0, (1280, 720)).is_err());
        assert_eq!(cmd.get_args().count(), 0);
    }
}

#[test]
fn requires_float_capture_and_ten_bit_encode() -> Result<()> {
    for codec in [Codec::Hevc, Codec::Av1] {
        let mut cmd = Command::new("ffmpeg");
        let opts = Options {
            fps: 60,
            cursor: false,
            codec,
            ..settings()
        };
        let filter = input(&mut cmd, &opts, 2, (1280, 720))?;
        encode(&mut cmd, codec);
        let args = cmd
            .get_args()
            .map(|arg| arg.to_str().unwrap())
            .collect::<Vec<_>>();
        assert!(args.contains(&"ddagrab=output_idx=2:framerate=60:draw_mouse=0:output_fmt=rgbaf16:allow_fallback=0,hwdownload,format=rgbaf16le"));
        assert!(filter.contains("libplacebo=w=1280:h=720:format=p010le"));
        assert!(args.contains(&"+p010le"));
        assert!(args.contains(&"smpte2084"));
        assert!(args.contains(&"bt2020nc"));
        assert_eq!(args.contains(&"main10"), codec == Codec::Hevc);
    }
    Ok(())
}

#[test]
fn a_window_has_only_a_bound_raw_input_and_never_falls_back_to_a_display() -> Result<()> {
    for codec in [Codec::Hevc, Codec::Av1] {
        let opts = Options {
            window_only: true,
            duplication: false,
            max_height: 720,
            codec,
            fps: 60,
            ..settings()
        };
        let mut cmd = Command::new("ffmpeg");
        let filter =
            super::super::video::window_input(&mut cmd, "bound-pipe", &opts, (2560, 1440))?;
        let args: Vec<_> = cmd.get_args().map(|a| a.to_str().unwrap()).collect();
        assert!(args.windows(2).any(|p| p == ["-pixel_format", "rgbaf16le"]));
        assert!(args.windows(2).any(|p| p == ["-video_size", "2560x1440"]));
        assert!(args.windows(2).any(|p| p == ["-framerate", "60"]));
        assert!(args.windows(2).any(|p| p == ["-i", "bound-pipe"]));
        assert!(
            !args
                .iter()
                .any(|a| a.contains("grab") || a.contains("desktop"))
        );
        assert!(filter.contains("libplacebo=w=1280:h=720:format=p010le"));
        assert!(filter.contains("color_trc=smpte2084"));
        let mut bad = Command::new("ffmpeg");
        let incompatible = Options {
            codec: Codec::H264,
            ..opts
        };
        assert!(
            super::super::video::window_input(&mut bad, "pipe", &incompatible, (512, 512)).is_err()
        );
        assert_eq!(bad.get_args().count(), 0);
    }
    Ok(())
}

/// A 320 x 192 scRGB ramp with unused alpha. The upper half contains
/// 0, 20, 80, 160, 320, 800, 4000 and 10000 nits. The lower half checks
/// primaries, highlights and a green outside the sRGB gamut.
fn ramp() -> Vec<u8> {
    let mut pixels = Vec::new();
    let grays = [0u16, 0x3400, 0x3c00, 0x4000, 0x4400, 0x4900, 0x5240, 0x57d0];
    let colors = [
        [0x3c00, 0, 0],
        [0, 0x3c00, 0],
        [0, 0, 0x3c00],
        [0x4400, 0, 0],
        [0xb266, 0x3c66, 0],
        [0; 3],
        [0; 3],
        [0; 3],
    ];
    for bars in [grays.map(|v| [v; 3]), colors] {
        let mut row = Vec::new();
        for [r, g, b] in bars {
            for _ in 0..40 {
                for channel in [r, g, b, 0] {
                    row.extend_from_slice(&channel.to_le_bytes());
                }
            }
        }
        pixels.extend(row.repeat(96));
    }
    pixels
}

#[test]
#[ignore = "Converts a synthetic FP16 ramp using FFmpeg and Vulkan. No display capture."]
fn synthetic_hdr_screenshot() -> Result<()> {
    let ffmpeg =
        PathBuf::from(std::env::var_os("VECTORPANEL_TEST_FFMPEG").context("Choose FFmpeg")?);
    check_ffmpeg(&ffmpeg)?;
    let dir = tempfile::tempdir_in(std::path::absolute("target")?)?;
    fs::write(dir.path().join("ramp.fp16"), ramp())?;
    let source = r"movie=ramp.fp16:f=rawvideo:format_opts='pixel_format=rgbaf16le\:video_size=320x192\:framerate=30'";
    let bytes = encode_still(&ffmpeg, dir.path(), source, (320, 192))?;
    let window_dir = tempfile::tempdir_in(dir.path())?;
    let window = window::Frame {
        width: 320,
        height: 192,
        format: window::PixelFormat::Rgba16Float,
        pixels: ramp(),
    };
    let from_window = encode_window_still(&ffmpeg, window_dir.path(), window)?;
    assert_eq!(
        image::load_from_memory(&from_window)?.into_rgb16(),
        image::load_from_memory(&bytes)?.into_rgb16()
    );
    let rgb = image::load_from_memory_with_format(&bytes, image::ImageFormat::Png)?.into_rgb16();
    // ST 2084 for the 0–10000 nit ramp. Highlights above SDR white must survive.
    for (i, expected) in [0., 0.357, 0.486, 0.556, 0.628, 0.727, 0.902, 1.0]
        .iter()
        .enumerate()
    {
        let value = f32::from(rgb.get_pixel(20 + 40 * i as u32, 20)[0]) / 65535.;
        ensure!(
            (value - expected).abs() < 0.005,
            "Wrong PQ value for bar {i}: {value}"
        );
    }
    Ok(())
}

#[test]
#[ignore = "Only an isolated synthetic window, Windows FP16 readback and Vulkan. No display capture."]
fn native_window_fp16_readback_and_png() -> Result<()> {
    let ffmpeg =
        PathBuf::from(std::env::var_os("VECTORPANEL_TEST_FFMPEG").context("Choose FFmpeg")?);
    check_ffmpeg(&ffmpeg)?;
    let dir = tempfile::tempdir_in(std::path::absolute("target")?)?;
    let (target, _pattern) = window::synthetic_test_target()?;
    // An SDR desktop still supports exercising the FP16 pool and encoder
    // with the owned colour bars. Normal capture requires Windows HDR.
    let mut source = window::FrameSource::hdr(target.clone(), false)?;
    let frame = source
        .next(Duration::from_secs(3))?
        .context("No test window frame.")?;
    frame.validate(true)?;
    let (w, h) = (frame.width, frame.height);
    drop(source);
    let png = encode_window_still(&ffmpeg, dir.path(), frame)?;
    let image = image::load_from_memory(&png)?.into_rgb16();
    let red = image.get_pixel(w / 2, h / 4);
    let blue = image.get_pixel(w / 2, 3 * h / 4);
    assert!(red[0] > red[2] && blue[2] > blue[0]);
    let result = window_screenshot(dir.path(), target.clone(), None, &ffmpeg);
    if target.check_hdr().is_ok() {
        assert!(valid_hdr_png(&result?, (w, h)));
        println!("Native HDR monitor and FP16 window screenshot validated.");
    } else {
        assert!(result.is_err());
        println!(
            "FP16 window readback and RGB16 PQ screenshot validated, native HDR correctly rejected for this display."
        );
    }
    Ok(())
}

#[test]
#[ignore = "Requires VECTORPANEL_TEST_FFMPEG with Vulkan, libplacebo and HEVC/AV1 NVENC. Synthetic pixels only."]
fn synthetic_hdr_replay() -> Result<()> {
    let ffmpeg =
        PathBuf::from(std::env::var_os("VECTORPANEL_TEST_FFMPEG").context("Choose FFmpeg")?);
    check_ffmpeg(&ffmpeg)?;
    let dir = tempfile::tempdir_in(std::path::absolute("target")?)?;
    for (codec, encoder) in [(Codec::Hevc, "hevc_nvenc"), (Codec::Av1, "av1_nvenc")] {
        let mut cmd = Command::new(&ffmpeg);
        cmd.args(["-nostdin", "-hide_banner", "-loglevel", "error"]);
        let opts = Options {
            ffmpeg: Some(ffmpeg.clone()),
            folder: dir.path().to_owned(),
            codec,
            ..settings()
        };
        // Only the source inside the lavfi device differs from production.
        let source = r"movie=ramp.fp16:f=rawvideo:format_opts='pixel_format=rgbaf16le\:video_size=320x192\:framerate=30',loop=loop=65:size=1:start=0";
        let filter = convert(&mut cmd, source, (320, 192));
        cmd.args([
            "-map",
            "0:v:0",
            "-vf",
            &filter,
            "-frames:v",
            "66",
            "-c:v",
            encoder,
            "-b:v",
            "5M",
        ]);
        encode(&mut cmd, codec);
        let mut buffer = Buffer::configure(&mut cmd, &opts, None, crate::capture::Mode::Replay)?;
        fs::write(cmd.get_current_dir().unwrap().join("ramp.fp16"), ramp())?;
        let (events, rx) = mpsc::channel();
        buffer.poll(&opts, true, &events)?;
        let output = cmd.output()?;
        ensure!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        buffer.finish(&opts, &events, &mpsc::channel().1)?;
        let clip = rx
            .try_iter()
            .find_map(|event| match event {
                Event::Saved { path, .. } => Some(Ok(path)),
                Event::SaveFailed(error) => Some(Err(anyhow::anyhow!(error))),
                _ => None,
            })
            .context("No replay saved")??;
        let decoded = Command::new(&ffmpeg)
            .args(["-nostdin", "-hide_banner", "-i"])
            .arg(clip)
            .args([
                "-frames:v",
                "1",
                "-c:v",
                "rawvideo",
                "-pix_fmt",
                "yuv420p10le",
                "-f",
                "rawvideo",
                "pipe:1",
            ])
            .output()?;
        let info = String::from_utf8_lossy(&decoded.stderr);
        ensure!(decoded.status.success(), "{info}");
        let stream = info
            .lines()
            .find(|line| line.contains("Video:"))
            .context("Missing video")?;
        ensure!(
            stream.contains("yuv420p10le(tv, bt2020nc/bt2020/smpte2084"),
            "Incorrect metadata {stream}"
        );
        let sample = |i: usize| -> Result<u16> {
            let bytes = decoded
                .stdout
                .get(2 * i..2 * i + 2)
                .context("Short HDR decode")?;
            Ok(u16::from_le_bytes(bytes.try_into()?))
        };
        // ST 2084 reference luma codes at 10-bit limited range. A clipped
        // SDR path would collapse the last six bars to a single value.
        for (i, expected) in [64u16, 377, 490, 551, 615, 701, 855, 940]
            .into_iter()
            .enumerate()
        {
            let level = sample(320 * 48 + i * 40 + 20)?;
            ensure!(
                level.abs_diff(expected) <= 5,
                "{codec:?} bar {i} was {level}, expected {expected}"
            );
        }
        // BT.709 linear to BT.2020, PQ transfer, nonconstant-luminance Y'CbCr.
        for (i, reference) in [
            [325u16, 448, 598],
            [450, 432, 476],
            [226, 650, 535],
            [428, 434, 612],
            [448, 435, 460],
        ]
        .into_iter()
        .enumerate()
        {
            let x = 40 * i + 20;
            let chroma = 320 * 192 + 160 * 72 + x / 2;
            let actual = [
                sample(320 * 144 + x)?,
                sample(chroma)?,
                sample(chroma + 160 * 96)?,
            ];
            ensure!(
                actual
                    .into_iter()
                    .zip(reference)
                    .all(|(a, b)| a.abs_diff(b) <= 5),
                "{codec:?} bar {i} was {actual:?}, expected {reference:?}"
            );
        }
        println!("{stream}");
    }
    Ok(())
}
