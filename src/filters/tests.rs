use super::*;
mod hdr;
#[test]
fn no_effect_is_identity_and_presets_are_bounded() {
    assert_eq!(&Look::default().constants(false, false)[..14], &[0.; 14]);
    for look in [Look::VIVID, Look::CINEMA, Look::MONO, Look::ADAPTIVE] {
        assert!(look.valid());
    }
    assert!(
        !Look {
            detail: -1,
            ..Look::default()
        }
        .valid()
    );
    assert!(
        !Look {
            brightness: 101,
            ..Look::default()
        }
        .valid()
    );
    for bad in [
        Look {
            adaptive_colour: 101,
            ..Look::default()
        },
        Look {
            local_contrast: -1,
            ..Look::default()
        },
        Look {
            tone_curve: -101,
            ..Look::default()
        },
        Look {
            highlight_boost: 101,
            ..Look::default()
        },
        Look {
            paper_white: 0,
            ..Look::default()
        },
        Look {
            peak_nits: 5000,
            ..Look::default()
        },
    ] {
        assert!(!bad.valid());
    }
}

#[test]
fn the_builtin_shaders_compile_without_a_display() {
    shader::test_compile().unwrap();
}

#[test]
#[ignore = "WGC and DirectComposition only on a test-owned window, with a hidden presentation layer"]
fn filtered_colour_bars() -> Result<()> {
    let (target, _pattern) = crate::capture::window::synthetic_test_target()?;
    let mut source = GpuSource::new(target.clone())?;
    let frame = source
        .next(Duration::from_secs(3))?
        .context("No test frame.")?;
    let out = shader::Export::new(source.device(), &frame, false)?;
    let plain = out.read(source.context(), Look::default())?;
    let mono = out.read(source.context(), Look::MONO)?;
    let cinema = out.read(source.context(), Look::CINEMA)?;
    let (w, h) = (plain.width as usize, plain.height as usize);
    let red = (h / 4 * w + w / 2) * 4;
    let blue = (h * 3 / 4 * w + w / 2) * 4;
    assert!(plain.pixels[red + 2] > 130 && plain.pixels[red] < 100 && plain.pixels[blue] > 130);
    for p in mono.pixels.as_chunks::<4>().0 {
        assert!(p[0] == p[1] && p[1] == p[2] && p[3] == 255);
    }
    assert!(mono.pixels[red] > mono.pixels[blue] && mono.pixels[blue] > 0);
    assert_ne!(cinema.pixels, plain.pixels);
    let film = out.read(
        source.context(),
        Look {
            grain: 60,
            bloom: 40,
            letterbox: 50,
            accessibility: 1,
            tint: 15,
            ..Default::default()
        },
    )?;
    assert_eq!(&film.pixels[..4], &[0, 0, 0, 255]);
    assert_ne!(film.pixels, plain.pixels);
    if let Some(file) = std::env::var_os("VECTORPANEL_TEST_INVERT_CUBE") {
        let id = lut::import(std::path::Path::new(&file))?;
        let negative = out.read(
            source.context(),
            Look {
                lut: Some(id),
                lut_mix: 100,
                ..Default::default()
            },
        )?;
        for (a, b) in negative
            .pixels
            .as_chunks::<4>()
            .0
            .iter()
            .zip(plain.pixels.as_chunks::<4>().0)
        {
            for i in 0..3 {
                assert!((i16::from(a[i]) + i16::from(b[i]) - 255).abs() <= 1);
            }
        }
    }
    let layer = layer::Layer::new()?;
    let display = presenter::Presenter::new(&layer, &source, &frame, false)?;
    assert_eq!(display.size(), (plain.width, plain.height));
    display.draw(&source, Look::MONO)?;
    display.draw(&source, Look::VIVID)?;
    println!(
        "{} × {} GPU output, mono red {} and blue {}, two DComp presents",
        w, h, mono.pixels[red], mono.pixels[blue]
    );
    drop(display);
    // Explicit scRGB presentation on the test's hidden layer. This does not
    // change the monitor mode or require a user application to be visible.
    let hdr = presenter::Presenter::new(&layer, &source, &frame, true)?;
    hdr.draw(
        &source,
        Look {
            range: Range::Expand,
            ..Look::ADAPTIVE
        },
    )?;
    drop(hdr);
    drop(layer);
    drop(source);
    let folder = tempfile::tempdir_in(std::path::absolute("target")?)?;
    let path = crate::screenshot::save(
        folder.path(),
        crate::capture::Snapshot::Window(target, Some(Look::MONO)),
    )?;
    let pixels = image::open(path)?.to_rgb8();
    assert_eq!(pixels.dimensions(), (w as u32, h as u32));
    assert!(pixels.pixels().all(|p| p[0] == p[1] && p[1] == p[2]));
    Ok(())
}

#[test]
#[ignore = "Shows only our own non-activating test layer behind the desktop apps and reads that layer via WGC"]
fn read_back_own_layer() -> Result<()> {
    use windows::Win32::UI::WindowsAndMessaging::*;
    let (target, _pattern) = crate::capture::window::synthetic_test_target()?;
    let mut source = GpuSource::new(target)?;
    let frame = source
        .next(Duration::from_secs(3))?
        .context("No test frame.")?;
    let layer = layer::Layer::new()?;
    let display = presenter::Presenter::new(&layer, &source, &frame, false)?;
    let (w, h) = display.size();
    // SAFETY: this is the worker-owned non-activating filter popup. Put it
    // below other windows without changing the user's focus.
    unsafe {
        SetWindowPos(
            layer.hwnd(),
            Some(HWND_BOTTOM),
            8,
            8,
            w as i32,
            h as i32,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        )?
    }
    display.draw(&source, Look::MONO)?;
    let output = crate::capture::window::Choice::test_filter_layer(layer.hwnd())?.select()?;
    let mut composed = FrameSource::new(output, false)?;
    for (look, mono) in [(Look::MONO, true), (Look::default(), false)] {
        let end = std::time::Instant::now() + Duration::from_secs(4);
        let mut sample = [0u8; 6];
        loop {
            ensure!(
                std::time::Instant::now() < end,
                "Could not verify composed layer pixels {sample:?}, mono {mono}."
            );
            display.draw(&source, look)?;
            let Some(probe) = composed.next(Duration::from_millis(40))? else {
                continue;
            };
            let (w, h) = (probe.width as usize, probe.height as usize);
            let red = (w * (h / 4) + w / 2) * 4;
            let blue = (w * (3 * h / 4) + w / 2) * 4;
            sample[..3].copy_from_slice(&probe.pixels[red..red + 3]);
            sample[3..].copy_from_slice(&probe.pixels[blue..blue + 3]);
            if if mono {
                sample[0] > sample[3]
                    && sample[3] > 0
                    && sample[0].abs_diff(sample[2]) < 3
                    && sample[3].abs_diff(sample[5]) < 3
            } else {
                sample[2] > 130 && sample[3] > 130 && sample[0] < 80 && sample[5] < 80
            } {
                println!("Composed filter layer, mono {mono}, BGRA colour channels {sample:?}");
                break;
            }
        }
    }
    Ok(())
}

#[test]
#[ignore = "Checks preview lifecycle on this test's non-activating synthetic window"]
fn preview_follows_only_its_target() -> Result<()> {
    use std::time::Instant;
    let (target, pattern) = crate::capture::window::synthetic_test_target()?;
    let mut job = Preview::start(target.clone(), Look::VIVID)?;
    assert!(job.matches(Some(&target)));
    assert!(!job.matches(None));
    let limit = Instant::now() + Duration::from_secs(6);
    while job.status() == "Starting" {
        if let Some(result) = job.finished() {
            result?;
            anyhow::bail!("Ended too soon");
        }
        ensure!(Instant::now() < limit, "The filter did not start.");
        thread::sleep(Duration::from_millis(25));
    }
    job.adjust(Look::CINEMA);
    job.stop();
    loop {
        if let Some(result) = job.finished() {
            result?;
            break;
        }
        ensure!(Instant::now() < limit, "Preview failed to stop.");
        thread::sleep(Duration::from_millis(25));
    }
    drop(pattern);
    assert!(Preview::start(target, Look::VIVID).is_err());
    Ok(())
}
