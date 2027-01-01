use super::*;

fn decode(packet: Packet) -> Feedback {
    let Status::Report(info) = packet.decode() else {
        panic!("missing feedback")
    };
    info
}

#[test]
fn v1_fallback_starts_zeroed_and_keeps_the_same_process() {
    let mut version = V2;
    let mut calls = 0;
    let result = query(42, &mut version, |input| {
        calls += 1;
        assert_eq!(input.pid, 42);
        assert_eq!(input.sr, 0);
        assert_eq!(input.reserved, [0; 5]);
        if calls == 1 {
            assert_eq!(input.version, V2);
            input.sr = EVALUATE;
            input.reserved[0] = 42;
            -9
        } else {
            assert_eq!(input.version, V1);
            -121
        }
    });
    assert_eq!(calls, 2);
    assert_eq!(version, V1);
    assert_eq!(result, Status::NoFeedback);
    assert_eq!(query(42, &mut version, |_| -9), Status::Failed(-9));
}

#[test]
fn missing_or_wrong_feedback_stays_unknown() {
    let mut version = V2;
    assert_eq!(
        query(0, &mut version, |_| panic!("invalid target")),
        Status::GameUnavailable
    );
    assert_eq!(query(42, &mut version, |_| 0), Status::NoFeedback);
    assert_eq!(query(42, &mut version, |_| -104), Status::Unavailable);
    assert_eq!(query(42, &mut version, |_| -175), Status::Failed(-175));
    assert_eq!(
        query(42, &mut version, |p| {
            p.pid = 17;
            p.fg = EVALUATE;
            0
        }),
        Status::NoFeedback
    );
    let data = decode(Packet {
        sr: LOADED,
        rr: CREATED,
        fg: INITIALIZED,
        mode: 5,
        preset: 13,
        scale: 0.67,
        fg_count: 4,
        fg_preset: 2,
        fg_mode: 1,
        ..Packet::default()
    });
    assert_eq!(data.sr, Phase::Loaded);
    assert_eq!(data.rr, Phase::Created);
    assert_eq!(data.fg, Phase::Initialized);
    assert_eq!(data.sr.evaluated(), None);
    assert_eq!((data.mode, data.preset, data.scale), (None, None, None));
    assert_eq!(
        (data.fg_count_target, data.fg_preset, data.fg_mode),
        (None, None, None)
    );
}

#[test]
fn valid_zero_mode_and_independent_feature_errors_are_preserved() {
    let data = decode(Packet {
        sr: LOADED | CREATED | EVALUATE | PRESET | PERF_MODE | SCALING_RATIO,
        rr: PRESET | EVALUATE | DENIED,
        fg: FG_MODE | PRESET | MULTI_FRAME | EVALUATE,
        preset: 13,
        mode: 0,
        scale: 0.5,
        fg_count: 3,
        fg_preset: 2,
        fg_mode: 0,
        ..Packet::default()
    });
    assert_eq!(data.sr.evaluated(), Some(1));
    assert_eq!(data.fg.evaluated(), Some(1));
    assert!(matches!(data.rr, Phase::Error(_)));
    assert_eq!(data.rr.evaluated(), None);
    assert_eq!(
        (data.preset, data.mode, data.scale),
        (Some(13), Some(0), Some(0.5))
    );
    assert_eq!(
        (data.fg_count_target, data.fg_preset, data.fg_mode),
        (Some(3), Some(2), Some(0))
    );
    let partial = decode(Packet {
        sr: PRESET | SCALING_RATIO | DENIED,
        rr: SCALING_RATIO | DLAA | CREATED,
        fg: FG_MODE | FAILED,
        scale: f32::NAN,
        preset: 9,
        fg_mode: 1,
        ..Packet::default()
    });
    assert!(partial.dlaa && partial.scale.is_none());
    assert!(partial.fg_mode.is_none() && partial.preset.is_none());
}

#[test]
fn live_data_expires_if_the_worker_stalls() {
    let now = Instant::now();
    let last = Latest {
        at: now,
        state: Packet {
            fg: CREATED | EVALUATE,
            ..Packet::default()
        }
        .decode(),
    };
    assert!(matches!(
        last.current(now + Duration::from_secs(1)),
        Status::Report(_)
    ));
    assert_eq!(last.current(now + Duration::from_secs(3)), Status::Stale);
}

#[test]
#[ignore = "Requires NVIDIA R570+ with NGX feedback. Queries only this test process."]
fn real_driver_reads_own_non_game_process() {
    let driver = Driver::open().expect("NVIDIA driver");
    let get = driver.reader().expect("NGX override state interface");
    let mut version = V2;
    let status = query(std::process::id(), &mut version, get);
    eprintln!("Own process, structure {version:#x}, driver result {status:?}");
    assert_eq!(status, Status::NoFeedback);
}

/// Exercise the same monitor as the HUD against an explicitly selected
/// windowed NVIDIA demo. Never launch it or fall back to another process.
/// Fixture from https://github.com/NVIDIA/DLSS/releases/tag/v310.9.16
#[test]
#[ignore = "Opt in with VECTORPANEL_NGX_SAMPLE_PID for the verified 310.9.16 demo."]
fn windowed_dlss_sample() -> anyhow::Result<()> {
    use anyhow::{Context, ensure};
    use sha2::{Digest, Sha256};
    use std::{fs, path::Path};
    let Ok(pid) = std::env::var("VECTORPANEL_NGX_SAMPLE_PID") else {
        eprintln!("Skipping the optional NVIDIA sample.");
        return Ok(());
    };
    let pid: u32 = pid.parse()?;
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/ngx-sample/310.9.16");
    let bin = dir.join("DLSS_Sample_App/bin/ngx_dlss_demo");
    let exe = bin.join("ngx_dlss_demo.exe");
    let game = Game::known(pid, &exe).context("Expected the windowed NVIDIA fixture")?;
    for (path, expected) in [
        (
            &exe,
            "6715046c96b2c7d7a2437eb0d1e85a699f275e0000d7773029a2f7f5bc1da676",
        ),
        (
            &bin.join("nvngx_dlss.dll"),
            "d00b5b0ab29c3ca101b70c3a5ecb3a01b7ef33766a3383a28a18623083e6123e",
        ),
    ] {
        ensure!(
            format!("{:x}", Sha256::digest(fs::read(path)?)) == expected,
            "Unexpected fixture file"
        );
    }
    let monitored = game.open()?;
    let worker = Monitor::start(game)?;
    for tick in 1..=5 {
        thread::sleep(Duration::from_secs(1));
        let status = worker.status();
        eprintln!("{tick}s NVIDIA DLSS sample · {status:?}");
        ensure!(
            alive(&monitored) && matches!(status, Status::Report(_) | Status::NoFeedback),
            "No current NVAPI result for the demo"
        );
    }
    // Optional comparison against the sample's own on-screen AA selector.
    // Scope WGC to this exact process and title. No desktop or audio access.
    if let Ok(hwnd) = std::env::var("VECTORPANEL_NGX_SAMPLE_HWND") {
        use crate::capture::window::{Choice, FrameSource};
        let key = worker.game.image_path().context("Demo closed")?;
        let window = Choice::for_game(&key, pid, hwnd.parse()?)?;
        ensure!(
            window.label().starts_with("NVIDIA NGX DLSS Sample"),
            "Unexpected window"
        );
        let mut source = FrameSource::new(window.select()?, false)?;
        let mut frame = source
            .next(Duration::from_secs(1))?
            .context("No demo frame")?;
        ensure!(alive(&monitored), "Demo closed");
        for pixel in frame.pixels.as_chunks_mut::<4>().0 {
            pixel.swap(0, 2);
            pixel[3] = 255;
        }
        let path = dir.join(format!("sample-{pid}.png"));
        image::write_buffer_with_format(
            &mut std::io::BufWriter::new(fs::File::create_new(&path)?),
            &frame.pixels,
            frame.width,
            frame.height,
            image::ExtendedColorType::Rgba8,
            image::ImageFormat::Png,
        )?;
        eprintln!("Verified demo window, {} × {}", frame.width, frame.height);
    }
    Ok(())
}
