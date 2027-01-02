use super::*;
use std::{os::windows::process::CommandExt, process::Command};

fn decoder(ffmpeg: &std::path::Path) -> Command {
    // Match the recorder's console isolation so launcher control events cannot stop a decode.
    let mut command = Command::new(ffmpeg);
    command.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
    command
}

fn read(bytes: &[u8]) -> Result<(Options, Option<String>)> {
    let dir = tempfile::tempdir_in(std::path::absolute("target")?)?;
    let path = dir.path().join("capture.json");
    fs::write(&path, bytes)?;
    Ok(Options::read(Ok(path)))
}

#[test]
fn settings_survive_a_missing_drive_and_unreadable_ones_are_kept() -> Result<()> {
    // SAFETY: no arguments.
    let drives = unsafe { windows_sys::Win32::Storage::FileSystem::GetLogicalDrives() };
    let letter = (0..26u8)
        .rev()
        .find(|n| drives & (1 << n) == 0)
        .context("Every drive letter is in use")?;
    let letter = char::from(b'A' + letter);
    let dir = tempfile::tempdir_in(std::path::absolute("target")?)?;
    let path = dir.path().join("capture.json");
    let away = PathBuf::from(format!(r"{letter}:\Captures"));
    let encoder = PathBuf::from(format!(r"{letter}:\Tools\ffmpeg.exe"));
    let mut options = Options {
        folder: away.clone(),
        ffmpeg: Some(encoder.clone()),
        bitrate: 55,
        ..Default::default()
    };
    options.remember_quality(r"c:\games\test.exe".into());
    options.write(&path)?;
    let (mut loaded, error) = Options::read(Ok(path.clone()));
    assert!(error.is_none() && !loaded.window_only);
    assert_eq!(loaded.folder, away);
    assert_eq!((loaded.bitrate, loaded.profiles.len()), (55, 1));
    assert!(!encoder_gone(&encoder));
    assert!(encoder_gone(&dir.path().join("ffmpeg.exe")));
    assert!(encoder_gone(Path::new(r"\\nas\tools\ffmpeg.exe")));
    let Err(error) = Session::launch(loaded.clone(), Mode::Record, Source::Pattern, false) else {
        panic!("A capture started without its drive")
    };
    assert!(error.to_string().contains("not connected"));
    loaded.bitrate = 60;
    loaded.write(&path)?;
    assert_eq!(Options::read(Ok(path.clone())).0.folder, away);

    fs::write(&path, b"{broken")?;
    let (loaded, error) = Options::read(Ok(path.clone()));
    assert!(loaded.window_only && error.is_some());
    loaded.write(&path)?;
    assert_eq!(fs::read(dir.path().join("capture.json.bad"))?, b"{broken");
    assert!(Options::read(Ok(path)).1.is_none());
    Ok(())
}

#[test]
fn every_listed_bundle_hash_is_complete() {
    let hash = "a".repeat(64);
    let list = format!("# heading\r\n\r\n{hash}  # 0.15.0\r\n{hash}");
    assert_eq!(bundled_hashes(&list).collect::<Vec<_>>(), [&hash, &hash]);
    let shipped = include_str!("../../assets/bundled-ffmpeg.txt");
    // The five-file app update leaves this encoder in older installations.
    assert!(bundled_hashes(shipped).any(|hash| {
        hash.eq_ignore_ascii_case(
            "a033e0a0a503660e23991ad66623c7d0eefd295839eae864da4522863b27ffef",
        )
    }));
    for hash in bundled_hashes(shipped) {
        assert!(
            hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()),
            "{hash}"
        );
    }
}

#[test]
fn capture_automation_and_hdr_photos_require_explicit_source_choices() {
    let (defaults, error) = read(b"{}").unwrap();
    assert!(error.is_none());
    assert!(!defaults.follow_games && !defaults.cleanup && !defaults.hdr_screenshots);
    assert!(defaults.profiles.is_empty() && defaults.limit_gib == 0);
    let (invalid, error) = read(br#"{"follow_games":true,"window_only":false}"#).unwrap();
    assert!(error.is_some() && invalid.window_only && invalid.snapshot().is_err());
    let mut opts = Options {
        hdr_screenshots: true,
        ..Default::default()
    };
    assert!(opts.snapshot().is_err());
    opts.ffmpeg = Some(PathBuf::from("ffmpeg.exe"));
    assert!(matches!(opts.snapshot(), Ok(Snapshot::Hdr(_, _))));
    opts.window_only = true;
    assert!(opts.snapshot().is_err());
}

#[test]
fn a_lost_source_is_told_apart_from_a_stop_or_a_failed_save() {
    let end = |finished, warning: Option<&str>, end| {
        End::of(&end_result(finished, warning.map(str::to_owned), end).unwrap_err())
    };
    for lost in [End::Display, End::Window] {
        assert_eq!(end(Ok(()), Some("Lost."), Some(lost)), Some(lost));
        let unsaved = Err(anyhow::anyhow!("Disk full."));
        assert_eq!(end(unsaved, Some("Lost."), Some(lost)), Some(End::Failed));
    }
    let unsaved = Err(anyhow::anyhow!("Disk full."));
    assert_eq!(end(unsaved, None, Some(End::Stopped)), Some(End::Stopped));
    assert_eq!(end(Ok(()), Some("No encoder."), None), None);
    assert!(end_result(Ok(()), None, Some(End::Stopped)).is_ok());
}

#[test]
fn a_resize_before_the_first_frame_counts_as_a_lost_window() {
    let end = |error| End::of(&window_lost(&Options::default(), error));
    assert_eq!(end(window::Resized.into()), Some(End::Window));
    let started = Err::<(), _>(anyhow::Error::from(window::Resized)).context("Cannot start.");
    assert_eq!(end(started.unwrap_err()), Some(End::Window));
    assert_eq!(end(anyhow::anyhow!("No encoder.")), None);
}

#[test]
fn private_window_mode_never_recovers_as_desktop_capture() {
    for bytes in [
        br#"{"window_only":true,"system_audio":true}"#.as_slice(),
        b"{broken",
        br#"{"fps":0}"#,
    ] {
        let (opts, _) = read(bytes).unwrap();
        assert!(opts.window_only && opts.window.is_none());
        assert!(!opts.playback());
        assert!(opts.snapshot().is_err());
        assert!(Session::launch(opts, Mode::Record, Source::Pattern, false).is_err());
    }
}

#[test]
#[ignore = "Only this test's own moving colour bars, generated audio and the specified local FFmpeg"]
fn selected_window_record_replay_and_png() -> Result<()> {
    window_round_trip(None, false)
}

#[test]
#[ignore = "GPU-filtered test colour bars and generated audio through the specified local FFmpeg"]
fn filtered_window_record_replay_and_png() -> Result<()> {
    window_round_trip(Some(crate::filters::Look::MONO), false)
}

#[test]
#[ignore = "Own test window, SDR expansion, Vulkan, HEVC/AV1 NVENC and generated audio only"]
fn expanded_hdr_window_record_replay_and_png() -> Result<()> {
    window_round_trip(
        Some(crate::filters::Look {
            range: crate::filters::Range::Expand,
            ..Default::default()
        }),
        true,
    )
}

#[test]
#[ignore = "Own FP16 test window on an HDR display, HEVC/AV1 NVENC and generated audio only"]
fn native_hdr_window_record_replay_and_png() -> Result<()> {
    window_round_trip(None, true)
}

fn window_round_trip(look: Option<crate::filters::Look>, hdr: bool) -> Result<()> {
    let filtered = look == Some(crate::filters::Look::MONO);
    let native_hdr = hdr && look.is_none();
    let ffmpeg =
        PathBuf::from(std::env::var_os("VECTORPANEL_TEST_FFMPEG").context("Supply ffmpeg.exe")?);
    check_ffmpeg(&ffmpeg)?;
    let dir = tempfile::tempdir_in(std::path::absolute("target")?)?;
    let (target, pattern) = if native_hdr {
        window::synthetic_hdr_target()?
    } else {
        window::synthetic_test_target()?
    };
    let mut opts = Options {
        window_only: true,
        window: Some(target),
        window_filter: look,
        hdr,
        hdr_screenshots: hdr,
        codec: if hdr { Codec::Hevc } else { Codec::H264 },
        cursor: false,
        bitrate: 5,
        ffmpeg: Some(ffmpeg.clone()),
        folder: dir.path().to_owned(),
        seconds: 15,
        ..Default::default()
    };
    let saved = serde_json::to_string(&opts)?;
    assert!(!saved.contains("Synthetic colour bars"));
    assert!(Options::decode(saved.as_bytes())?.snapshot().is_err());
    let png = crate::screenshot::save(dir.path(), opts.snapshot()?)?;
    let decoded = image::open(png)?;
    if hdr {
        assert_eq!(decoded.color(), image::ColorType::Rgb16);
    }
    if native_hdr {
        let image = decoded.as_rgb16().unwrap();
        for (x, expected) in [(image.width() / 8, 0.727), (image.width() * 7 / 8, 0.486)] {
            let sample = f32::from(image.get_pixel(x, image.height() / 2)[0]) / 65535.;
            println!("Native scRGB to PQ sample {sample:.3}, expected {expected:.3}");
            ensure!(
                (sample - expected).abs() < 0.008,
                "Incorrect PQ luminance at x={x}."
            );
        }
    }
    let shot = decoded.into_rgb8();
    let (w, h) = shot.dimensions();
    assert!(w >= 320 && h >= 192 && (w * 3).abs_diff(h * 5) <= 5);
    if filtered {
        assert!(shot.pixels().all(|p| p[0] == p[1] && p[1] == p[2]));
        assert!(shot.get_pixel(w / 2, h / 4)[0] > shot.get_pixel(w / 2, h * 3 / 4)[0]);
    } else if hdr {
        let r = shot.get_pixel(w / 2, h / 4);
        let b = shot.get_pixel(w / 2, 3 * h / 4);
        assert!(r[0] > r[2] && b[2] > b[0]);
    } else {
        assert!(shot.get_pixel(w / 2, h / 4)[0] > 130 && shot.get_pixel(w / 2, 3 * h / 4)[2] > 130);
    }
    println!("Window PNG {w} x {h}, monochrome {filtered}, HDR {hdr}");
    for mode in [Mode::Record, Mode::Replay] {
        if hdr && mode == Mode::Replay {
            opts.codec = Codec::Av1;
        }
        // Pattern supplies synthetic sound, while the selected window supplies pixels.
        opts.mic.enabled = mode == Mode::Replay;
        let mut session = Session::launch(opts.clone(), mode, Source::Pattern, false)?;
        wait(&mut session, if mode == Mode::Replay { 4 } else { 2 })?;
        if mode == Mode::Replay {
            session.save();
            wait(&mut session, 3)?;
        }
        session.stop();
        let limit = Instant::now() + Duration::from_secs(12);
        loop {
            if let Some(result) = session.finished() {
                result?;
                break;
            }
            ensure!(Instant::now() < limit, "Window capture did not stop.");
            thread::sleep(Duration::from_millis(30));
        }
        let mut output = None;
        for event in session.events.try_iter() {
            match event {
                Event::Saved { path, .. } => output = Some(path),
                Event::SaveFailed(err) => bail!("{err}"),
                _ => {}
            }
        }
        let file = output.context("No video was saved.")?;
        let mut decode = decoder(&ffmpeg);
        decode
            .args([
                "-hide_banner",
                "-nostdin",
                "-loglevel",
                if hdr { "info" } else { "error" },
                "-xerror",
                "-i",
            ])
            .arg(&file)
            .args([
                "-map",
                "0:v:0",
                "-vf",
                "scale=10:6",
                "-pix_fmt",
                "rgb24",
                "-f",
                "rawvideo",
                "pipe:1",
            ]);
        if opts.mic.enabled {
            decode.args(["-map", "0:a:0", "-f", "null", "-"]);
        }
        let frame = decode.output()?;
        ensure!(
            frame.status.success(),
            "{}",
            String::from_utf8_lossy(&frame.stderr)
        );
        let (frames, remainder) = frame.stdout.as_chunks::<180>();
        if hdr {
            let info = String::from_utf8_lossy(&frame.stderr);
            let stream = info
                .lines()
                .find(|l| l.contains("Video:"))
                .context("No window video in clip")?;
            ensure!(
                stream.contains("yuv420p10le(tv, bt2020nc/bt2020/smpte2084"),
                "Incorrect HDR metadata {stream}"
            );
            println!("{stream}");
        }
        if native_hdr {
            // Verify the decoded limited-range 10-bit luma, including
            // highlights well beyond SDR white on both capture paths.
            let sample = decoder(&ffmpeg)
                .args(["-nostdin", "-loglevel", "error", "-i"])
                .arg(&file)
                .args([
                    "-map",
                    "0:v:0",
                    "-frames:v",
                    "1",
                    "-pix_fmt",
                    "yuv420p10le",
                    "-f",
                    "rawvideo",
                    "pipe:1",
                ])
                .output()?;
            ensure!(sample.status.success(), "Native HDR verification failed.");
            for (x, expected) in [(w / 8, 701u16), (w * 7 / 8, 490)] {
                let at = (2 * ((h / 2) * w + x)) as usize;
                let level = u16::from_le_bytes(
                    sample
                        .stdout
                        .get(at..at + 2)
                        .context("Short native HDR frame")?
                        .try_into()?,
                );
                println!("Native {mode:?} luma {level}, expected {expected}");
                ensure!(
                    level.abs_diff(expected) <= 10,
                    "Incorrect native HDR luma {level}."
                );
            }
        }
        assert!(remainder.is_empty());
        println!("{mode:?} decoded {} window frames", frames.len());
        assert!(frames.len() >= 20);
        assert!(
            frames
                .iter()
                .filter(|rgb| if filtered {
                    rgb[45] > rgb[135].saturating_add(12)
                        && rgb[135] > 3
                        && rgb
                            .as_chunks::<3>()
                            .0
                            .iter()
                            .all(|p| p[0].abs_diff(p[1]) <= 4 && p[1].abs_diff(p[2]) <= 4)
                } else if hdr {
                    rgb[45] > rgb[47] && rgb[137] > rgb[135]
                } else {
                    rgb[45] > 120 && rgb[137] > 120
                })
                .count()
                >= 20
        );
    }
    let mut closing = Session::launch(opts.clone(), Mode::Record, Source::Pattern, false)?;
    wait(&mut closing, 2)?;
    drop(pattern);
    let deadline = Instant::now() + Duration::from_secs(12);
    loop {
        if let Some(result) = closing.finished() {
            let reason = result.unwrap_err().to_string();
            ensure!(
                reason.contains("Window capture stopped"),
                "Unexpected shutdown reason. {reason}"
            );
            break;
        }
        ensure!(
            Instant::now() < deadline,
            "Recording continued after the target closed"
        );
        thread::sleep(Duration::from_millis(50));
    }
    ensure!(
        closing
            .events
            .try_iter()
            .any(|e| matches!(e,Event::Saved { ref path, .. } if path.is_file())),
        "The window closed before FFmpeg could finalise the existing recording."
    );
    assert!(opts.snapshot().is_err());
    assert!(Session::launch(opts, Mode::Record, Source::Pattern, false).is_err());
    Ok(())
}

#[test]
fn legacy_preferences_and_extended_quality_round_trip() {
    let mut options: Options =
        serde_json::from_str(r#"{"nvenc":false,"seconds":120,"fps":60}"#).unwrap();
    assert_eq!(options.codec, Codec::H264);
    assert!(!options.duplication && !options.mic.enabled && options.display.is_none());
    assert_eq!(options.system_gain, 100);
    assert_eq!(options.max_height, 0);
    options.folder = std::env::current_dir().unwrap();
    options.fps = 240;
    options.seconds = 1200;
    options.max_height = 2160;
    options.bitrate = 250;
    options.codec = Codec::Av1;
    assert!(options.validate_values().is_err());
    options.nvenc = true;
    assert!(options.validate_values().is_ok());
    assert_eq!(options.buffer_mb(), 37750);
    options.mic.enabled = true;
    assert!(options.buffer_mb() > 37750);
    let saved: Options = serde_json::from_slice(&serde_json::to_vec(&options).unwrap()).unwrap();
    assert_eq!(saved.codec, Codec::Av1);
    assert_eq!(saved.seconds, 1200);
    options.seconds = 1260;
    assert!(options.validate_values().is_err());
}

#[test]
fn invalid_quality_and_insecure_paths_do_not_start_a_capture() {
    let mut options = Options {
        folder: std::env::current_dir().unwrap(),
        ..Default::default()
    };
    assert!(options.validate_values().is_ok());
    options.seconds = u32::MAX;
    assert!(options.validate_values().is_err());
    options.seconds = 60;
    options.fps = 0;
    assert!(options.validate_values().is_err());
    for path in [
        r"..\ffmpeg.exe",
        r"\\nas\videos\ffmpeg.exe",
        r"C:\folder\..\ffmpeg.exe",
        r"D:\fake.cmd",
    ] {
        assert!(check_ffmpeg(Path::new(path)).is_err());
    }
}

#[test]
fn segment_window_and_recording_names_are_bounded() {
    let options = Options::default();
    assert_eq!(options.buffer_mb(), 95);
    let dir = std::env::current_dir().unwrap();
    let clip = output(&dir, "Recording").unwrap();
    assert_eq!(clip.parent(), Some(dir.as_path()));
    assert_eq!(clip.extension().unwrap(), "mkv");
    assert_ne!(clip, output(&dir, "Recording").unwrap());
}

fn wait(session: &mut Session, seconds: u64) -> Result<()> {
    let limit = Instant::now() + Duration::from_secs(seconds);
    while Instant::now() < limit {
        if let Some(result) = session.finished() {
            result?;
            bail!("Capture ended too soon.");
        }
        thread::sleep(Duration::from_millis(80));
    }
    Ok(())
}

#[test]
#[ignore = "Uses an explicitly provided local FFmpeg and synthetic video only"]
fn synthetic_record_and_replay() -> Result<()> {
    synthetic(false)
}

#[test]
#[ignore = "Uses only a local FFmpeg and generated video and audio"]
fn synthetic_audio_and_replay() -> Result<()> {
    synthetic(true)
}

fn synthetic(audio: bool) -> Result<()> {
    let ffmpeg = PathBuf::from(
        std::env::var_os("VECTORPANEL_TEST_FFMPEG").context("Supply a full path to ffmpeg.exe")?,
    );
    let base = std::env::current_dir()?.join("target");
    let dir = tempfile::Builder::new()
        .prefix("synthetic capture ")
        .tempdir_in(base)?;
    let mut options = Options {
        ffmpeg: Some(ffmpeg.clone()),
        folder: dir.path().to_owned(),
        seconds: 15,
        nvenc: std::env::var_os("VECTORPANEL_TEST_NVENC").is_some(),
        duplication: std::env::var_os("VECTORPANEL_TEST_GRAPH").is_some(),
        bitrate: 5,
        system_audio: audio,
        ..Default::default()
    };
    options.mic.enabled = std::env::var_os("VECTORPANEL_TEST_MIC").is_some();
    options.separate_mic = std::env::var_os("VECTORPANEL_TEST_SPLIT").is_some();
    if let Ok(fps) = std::env::var("VECTORPANEL_TEST_FPS") {
        options.fps = fps.parse()?;
    }
    options.codec = match std::env::var("VECTORPANEL_TEST_CODEC").as_deref() {
        Ok("av1") => Codec::Av1,
        Ok("hevc") => Codec::Hevc,
        Ok("h264") | Err(_) => Codec::H264,
        Ok(name) => bail!("Unknown test codec {name}"),
    };
    println!(
        "Synthetic {:?} at {} FPS, playback {audio}, mic {}",
        options.codec, options.fps, options.mic.enabled
    );
    for mode in [Mode::Record, Mode::Replay] {
        let mut session = Session::launch(options.clone(), mode, Source::Pattern, false)?;
        if mode == Mode::Replay {
            wait(&mut session, u64::from(options.seconds + replay::SPARE + 2))?;
            session.save();
            wait(&mut session, 3)?;
        } else {
            wait(&mut session, 2)?;
        }
        session.stop();
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(result) = session.finished() {
                result?;
                break;
            }
            ensure!(Instant::now() < deadline, "Timed out waiting for stop.");
            thread::sleep(Duration::from_millis(50));
        }
        let mut saved = None;
        for event in session.events.try_iter() {
            match event {
                Event::SaveFailed(e) => bail!("{e}"),
                Event::Saved { path, .. } => saved = Some(path),
                _ => (),
            }
        }
        let file = saved.context("No clip saved")?;
        let decode = decoder(&ffmpeg)
            .args(["-hide_banner", "-nostdin", "-v", "warning", "-xerror", "-i"])
            .arg(&file)
            .args(["-progress", "pipe:1", "-f", "null", "-"])
            .output()?;
        ensure!(
            decode.status.success(),
            "Decoding failed ({}). {}",
            decode.status,
            String::from_utf8_lossy(&decode.stderr)
        );
        let progress = String::from_utf8_lossy(&decode.stdout);
        let frames = progress
            .lines()
            .filter_map(|l| l.strip_prefix("frame=")?.trim().parse::<u32>().ok())
            .next_back()
            .context("No video frames")?;
        println!("{mode:?} decoded {frames} synthetic frames");
        if options.separate_tracks() {
            let decoded = decoder(&ffmpeg)
                .args(["-hide_banner", "-nostdin", "-v", "warning", "-xerror", "-i"])
                .arg(&file)
                .args([
                    "-map", "0:a:1", "-f", "s16le", "-ac", "2", "-ar", "48000", "pipe:1",
                ])
                .output()?;
            ensure!(
                decoded.status.success(),
                "Decoding failed ({}). {}",
                decoded.status,
                String::from_utf8_lossy(&decoded.stderr)
            );
            ensure!(
                decoded.stdout.iter().any(|b| *b != 0),
                "No microphone signal on track two."
            );
            let mic_frames = decoded.stdout.len() / 4;
            ensure!(
                (mic_frames as f64 / 48000. - f64::from(frames) / f64::from(options.fps)).abs()
                    < 0.15
            );
            println!("{mode:?} decoded second microphone track of {mic_frames} stereo frames");
        }
        if audio || options.mic.enabled {
            let decoded = decoder(&ffmpeg)
                .args(["-hide_banner", "-nostdin", "-v", "warning", "-xerror", "-i"])
                .arg(&file)
                .args([
                    "-map", "0:a:0", "-f", "s16le", "-ac", "2", "-ar", "48000", "pipe:1",
                ])
                .output()?;
            ensure!(
                decoded.status.success(),
                "Decoding failed ({}). {}",
                decoded.status,
                String::from_utf8_lossy(&decoded.stderr)
            );
            let audio_frames = decoded.stdout.len() / 4;
            ensure!(
                decoded.stdout.iter().any(|b| *b != 0),
                "No generated tone was decoded."
            );
            let drift =
                (audio_frames as f64 / 48000. - f64::from(frames) / f64::from(options.fps)).abs();
            println!(
                "{mode:?} decoded {audio_frames} stereo frames, {drift:.3}s duration difference"
            );
            ensure!(drift < 0.15, "Video/audio duration mismatch.");
        }
        match mode {
            Mode::Record | Mode::Both => ensure!(frames >= options.fps, "Too few frames"),
            Mode::Replay => ensure!(
                frames.abs_diff(options.seconds * options.fps) <= 1,
                "Expected 15 seconds of replay"
            ),
        }
        ensure!(
            fs::read_dir(dir.path())?.all(|e| e.is_ok_and(|f| f.path().is_file())),
            "A buffer remains after stop"
        );
    }
    Ok(())
}

#[test]
fn each_output_can_be_toggled_without_stopping_the_other() {
    use Mode::*;
    assert_eq!(Record.toggled(Replay), Some(Both));
    assert_eq!(Replay.toggled(Record), Some(Both));
    assert_eq!(Both.toggled(Replay), Some(Record));
    assert_eq!(Both.toggled(Record), Some(Replay));
    assert_eq!(Record.toggled(Record), None);
    assert_eq!(Replay.toggled(Replay), None);
}

#[test]
#[ignore = "Synthetic frames and two generated audio tracks. No desktop or live audio."]
fn synthetic_shared_recording_and_replay() -> Result<()> {
    let ffmpeg =
        PathBuf::from(std::env::var_os("VECTORPANEL_TEST_FFMPEG").context("Supply ffmpeg.exe")?);
    let dir = tempfile::tempdir_in(std::path::absolute("target")?)?;
    let mut options = Options {
        ffmpeg: Some(ffmpeg.clone()),
        folder: dir.path().into(),
        seconds: 15,
        nvenc: std::env::var_os("VECTORPANEL_TEST_NVENC").is_some(),
        bitrate: 5,
        system_audio: true,
        separate_mic: true,
        ..Default::default()
    };
    options.mic.enabled = true;
    let mut s = Session::launch(options, Mode::Replay, Source::Pattern, false)?;
    wait(&mut s, 2)?;
    s.change(Mode::Both)?;
    wait(&mut s, 3)?;
    s.save();
    wait(&mut s, 2)?;
    s.change(Mode::Record)?;
    wait(&mut s, 1)?;
    s.change(Mode::Both)?;
    wait(&mut s, 2)?;
    s.save();
    wait(&mut s, 2)?;
    s.change(Mode::Replay)?;
    wait(&mut s, 1)?;
    s.stop();
    let start = Instant::now();
    loop {
        if let Some(result) = s.finished() {
            result?;
            break;
        }
        ensure!(
            start.elapsed() < Duration::from_secs(12),
            "Capture did not stop."
        );
        thread::sleep(Duration::from_millis(20));
    }
    let mut events = vec![];
    let mut clips = vec![];
    for event in s.events.try_iter() {
        match event {
            Event::SaveFailed(error) | Event::ChangeFailed(error) => bail!("{error}"),
            Event::Changed { mode, .. } => events.push(mode),
            Event::Saved { path, replay } => {
                let result = decoder(&ffmpeg)
                    .args(["-nostdin", "-loglevel", "warning", "-xerror", "-i"])
                    .arg(path)
                    .args([
                        "-map",
                        "0:v:0",
                        "-map",
                        "0:a:0",
                        "-map",
                        "0:a:1",
                        "-progress",
                        "pipe:1",
                        "-f",
                        "null",
                        "-",
                    ])
                    .output()?;
                ensure!(
                    result.status.success(),
                    "Decoding failed ({}). {}",
                    result.status,
                    String::from_utf8_lossy(&result.stderr)
                );
                let frames = String::from_utf8_lossy(&result.stdout)
                    .lines()
                    .filter_map(|line| line.strip_prefix("frame=")?.trim().parse::<usize>().ok())
                    .next_back()
                    .context("Missing frames")?;
                println!(
                    "Shared capture replay={replay}, {frames} frames including two audio tracks"
                );
                clips.push((replay, frames));
            }
            _ => (),
        }
    }
    assert_eq!(events, [Mode::Both, Mode::Record, Mode::Both, Mode::Replay]);
    assert_eq!(clips.len(), 3);
    assert!(matches!(clips[0], (true, 120..=210)));
    // The second replay must exclude the previous ring and the intervening recording-only gap.
    assert!(matches!(clips[1], (true, 30..=100)));
    assert!(matches!(clips[2], (false, 210..=330)));
    ensure!(
        fs::read_dir(dir.path())?.all(|e| e.is_ok_and(|f| f.path().is_file())),
        "Staging folders left behind"
    );
    Ok(())
}

#[test]
#[ignore = "Resizes only the test's own synthetic window. Requires gfxcapture and NVENC."]
fn gpu_window_resize_during_shared_capture() -> Result<()> {
    use windows::Win32::UI::WindowsAndMessaging::{
        SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOZORDER, SetWindowPos,
    };
    let ffmpeg =
        PathBuf::from(std::env::var_os("VECTORPANEL_TEST_FFMPEG").context("Supply ffmpeg.exe")?);
    let dir = tempfile::tempdir_in(std::path::absolute("target")?)?;
    let (window, _pattern) = window::synthetic_test_target()?;
    let opts = Options {
        nvenc: true,
        gpu_window: true,
        window_only: true,
        window: Some(window.clone()),
        ffmpeg: Some(ffmpeg.clone()),
        folder: dir.path().into(),
        bitrate: 5,
        cursor: false,
        ..Default::default()
    };
    let (w, h) = video::gpu_window(&opts, &ffmpeg)?.context("gfxcapture support required")?;
    let mut s = Session::launch(opts, Mode::Both, Source::Pattern, false)?;
    wait(&mut s, 2)?;
    window.check()?;
    // SAFETY: this is the isolated synthetic colour-bars window owned by this test.
    unsafe {
        SetWindowPos(
            window.hwnd(),
            None,
            0,
            0,
            480,
            256,
            SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOZORDER,
        )?;
    }
    wait(&mut s, 2)?;
    s.save();
    wait(&mut s, 2)?;
    s.stop();
    let start = Instant::now();
    loop {
        if let Some(result) = s.finished() {
            result?;
            break;
        }
        ensure!(
            start.elapsed() < Duration::from_secs(12),
            "Window capture did not stop."
        );
        thread::sleep(Duration::from_millis(25));
    }
    let mut saved = 0;
    let mut gpu = false;
    for event in s.events.try_iter() {
        match event {
            Event::Running { gpu_window, .. } => gpu = gpu_window,
            Event::Saved { path, replay } => {
                let result = decoder(&ffmpeg)
                    .args(["-nostdin", "-hide_banner", "-xerror", "-i"])
                    .arg(path)
                    .args(["-map", "0:v:0", "-progress", "pipe:1", "-f", "null", "-"])
                    .output()?;
                let info = String::from_utf8_lossy(&result.stderr);
                ensure!(
                    result.status.success() && info.contains(&format!("{w}x{h}")),
                    "{info}"
                );
                let frames = String::from_utf8_lossy(&result.stdout)
                    .lines()
                    .filter_map(|l| l.strip_prefix("frame=")?.trim().parse::<usize>().ok())
                    .next_back()
                    .context("No frames")?;
                println!(
                    "Resized GPU window output {w}x{h} replay={replay} decoded {frames} frames"
                );
                ensure!(frames >= 90, "Missing video after window resize");
                saved += 1;
            }
            Event::ChangeFailed(error) | Event::SaveFailed(error) => bail!("{error}"),
            _ => (),
        }
    }
    assert!(gpu);
    assert_eq!(saved, 2);
    Ok(())
}
