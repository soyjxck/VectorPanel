use super::*;
use std::{fs, process::Command};

pub(super) fn temp() -> tempfile::TempDir {
    let target = std::path::absolute("target").unwrap();
    fs::create_dir_all(&target).unwrap();
    tempfile::Builder::new()
        .prefix("gallery tests ")
        .tempdir_in(target)
        .unwrap()
}

pub(super) fn png(folder: &Path) -> PathBuf {
    let path = folder.join("Screenshot 2026-12-31 23-59-58 1234abcd.png");
    let image = image::RgbaImage::from_pixel(640, 180, image::Rgba([22, 47, 99, 255]));
    image.save(&path).unwrap();
    path
}

fn finish_scan(state: &mut State, folder: &Path) {
    let ctx = Context::default();
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while state.dirty || state.job.is_some() {
        state.poll(&ctx, folder);
        assert!(
            std::time::Instant::now() < deadline,
            "Gallery worker stalled"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn rustcap_import_is_a_separate_searchable_copy() {
    let dir = temp();
    let original = dir.path().join("RustCap-12abcdEF3456.png");
    fs::rename(png(dir.path()), &original).unwrap();
    let folder = dir.path().join("library");
    let first = media::import_rustcap(&folder, &original).unwrap();
    let second = media::import_rustcap(&folder, &original).unwrap();
    assert_ne!(first, second);
    assert_eq!(fs::read(&first).unwrap(), fs::read(&original).unwrap());
    let list = media::scan(&folder).unwrap();
    assert_eq!(list.items.len(), 2);
    assert!(list.items[0].search.contains("rustcap"));
    assert!(list.items[0].preview().is_ok());
    assert!(media::import_rustcap(&folder, &first).is_err());
    let invalid = original.with_extension("mp4");
    fs::copy(&original, &invalid).unwrap();
    assert!(media::import_rustcap(&folder, &invalid).is_err());
    assert_eq!(media::scan(&folder).unwrap().items.len(), 2);
}

#[cfg(not(feature = "ui-smoke-test"))]
#[test]
fn first_show_selects_the_requested_photo_and_loads_editor() {
    let dir = temp();
    let photo = png(dir.path());
    let newer = dir
        .path()
        .join("Screenshot 2027-01-01 08-00-00 deadbeef.png");
    fs::copy(&photo, newer).unwrap();
    let mut state = State {
        filter: Filter::Videos,
        ..Default::default()
    };
    state.open_screenshot(photo.clone());
    let ctx = Context::default();
    super::super::theme::install(&ctx);
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while state.editor.source.is_none() {
        let _ = ctx.run(RawInput::default(), |ctx| {
            CentralPanel::default().show(ctx, |ui| state.show(ui, dir.path(), None));
        });
        assert!(std::time::Instant::now() < deadline, "Photo did not open");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(state.tiles[state.selected.unwrap()].item.path, photo);
    assert!(state.filter == Filter::Screenshots);
    assert_eq!(state.editor.source.unwrap().source_size, vec2(640., 180.));
}

#[test]
fn photo_request_survives_an_active_export_and_does_not_open_a_different_file() {
    let dir = temp();
    let photo = png(dir.path());
    let (done, wait) = std::sync::mpsc::channel();
    let mut state = State {
        saving: true,
        ..Default::default()
    };
    state.spawn(move || {
        wait.recv()?;
        Ok(Finished::Export(PathBuf::from("test-clip.mkv")))
    });
    state.open_screenshot(photo.clone());
    state.poll(&Context::default(), dir.path());
    assert!(state.exporting() && state.selected.is_none());
    done.send(()).unwrap();
    finish_scan(&mut state, dir.path());
    assert_eq!(state.tiles[state.selected.unwrap()].item.path, photo);
    assert!(state.pending_photo.is_none() && !state.saving);
    let other = temp();
    let another = png(other.path());
    let missing = dir
        .path()
        .join("Screenshot 2027-01-01 01-02-03 abcdefab.png");
    let movie = dir.path().join("Replay 2027-01-01 01-02-03 abcdefab.mkv");
    fs::write(&movie, b"test").unwrap();
    for unavailable in [another, missing, movie] {
        state.open_screenshot(unavailable);
        finish_scan(&mut state, dir.path());
        assert!(state.pending_photo.is_none() && state.selected.is_none());
        assert!(state.message.is_some());
    }
}

#[test]
fn a_background_highlight_preserves_active_edits_until_back() {
    let mut state = State {
        selected: Some(1),
        start: 4.5,
        end: 7.,
        ..Default::default()
    };
    state.capture_saved();
    assert!(state.refresh_on_return && !state.dirty);
    assert_eq!((state.selected, state.start, state.end), (Some(1), 4.5, 7.));
    state.refresh();
    assert!(state.dirty && !state.refresh_on_return && state.selected.is_none());
}

#[test]
fn only_lists_known_direct_children_newest_first() {
    let dir = temp();
    let screenshot = png(dir.path());
    for name in [
        "Screenshot 2026-02-30 21-00-00 00000000.png",
        "Screenshot 2026-12-31 21-00-00 00000000.png.exe",
        "Screenshot 2026-12-31 21-00-00 00000000.mkv",
        "Recording 2026-12-31 20-00-00 1234567g.mkv",
        "family photo.png",
        "game.mkv",
        "Replay 2027-01-01 10-25-02 abcd9876.mkv",
        "Recording 2027-01-01 10-25-06 abcd9876.mkv",
        "Clip 2027-01-01 10-25-03 abcd9876.mkv",
    ] {
        fs::write(dir.path().join(name), b"synthetic").unwrap();
    }
    let nested = dir.path().join("nested");
    fs::create_dir(&nested).unwrap();
    png(&nested);
    let lib = media::scan(dir.path()).unwrap();
    assert!(!lib.truncated);
    assert_eq!(
        lib.items.iter().map(|i| i.kind).collect::<Vec<_>>(),
        ["Recording", "Clip", "Replay", "Screenshot"]
    );
    let item = lib.items.last().unwrap();
    let preview = item.screenshot().unwrap();
    assert_eq!(preview.size, [320, 90]);
    assert_eq!(preview.pixels[0], Color32::from_rgb(22, 47, 99));
    fs::write(screenshot, b"changed").unwrap();
    assert!(item.open().is_err());
    assert!(media::scan(Path::new("relative")).is_err());
    assert!(
        media::scan(&dir.path().join("absent"))
            .unwrap()
            .items
            .is_empty()
    );
}

#[test]
fn search_includes_older_pages_without_retaining_all_thumbnails() {
    let dir = temp();
    let old = png(dir.path());
    for n in 0..125 {
        fs::write(
            dir.path()
                .join(format!("Clip 2027-01-01 10-25-03 {n:08x}.mkv")),
            b"synthetic",
        )
        .unwrap();
    }
    let library = media::scan(dir.path()).unwrap();
    assert!(!library.truncated);
    assert!(library.items.len() > PAGE_SIZE);
    let mut state = State::default();
    state.refresh();
    finish_scan(&mut state, dir.path());
    state.query = "2026 December".into();
    let matches = state.matches();
    assert_eq!(matches.len(), 1);
    assert_eq!(state.tiles[matches[0]].item.path, old);
    assert!(state.tiles.iter().all(|t| t.texture.is_none()));
}

#[test]
fn pq_png_uses_an_sdr_preview_and_keeps_the_original() {
    let dir = temp();
    let path = dir
        .path()
        .join("Screenshot 2027-01-01 10-00-00 1234abcd.png");
    image::ImageBuffer::from_pixel(640, 120, image::Rgb([33297u16; 3]))
        .save(&path)
        .unwrap();
    let mut original = fs::read(&path).unwrap();
    original.splice(33..33, *b"\0\0\0\x04cICP\x09\x10\0\x01\x4d\x23\x23\xfe");
    fs::write(&path, &original).unwrap();
    let item = media::scan(dir.path()).unwrap().items.pop().unwrap();
    let (preview, hdr) = item.preview().unwrap();
    assert!(hdr);
    assert!((194..=199).contains(&preview.pixels[0].r()));
    let edit = edit::Edit::default().save(&item).unwrap();
    assert!(!hdr::tagged(&fs::read(edit).unwrap()));
    assert_eq!(fs::read(path).unwrap(), original);
}

#[test]
fn game_folder_photos_and_favourites_survive_a_fresh_scan() {
    let dir = temp();
    let game = dir.path().join("Games").join("Mária – Demo");
    let nested = game.join("unrelated folder");
    fs::create_dir_all(&nested).unwrap();
    png(&nested);
    let root = png(dir.path());
    let game_photo = png(&game);
    let mut state = State::default();
    state.open_screenshot(game_photo.clone());
    finish_scan(&mut state, dir.path());
    assert_eq!(state.tiles.len(), 2);
    let photo = &mut state.tiles[state.selected.unwrap()].item;
    assert_eq!(photo.path, game_photo);
    assert_eq!(photo.game.as_deref(), Some("Mária – Demo"));
    photo.toggle_favourite().unwrap();
    state.refresh();
    finish_scan(&mut state, dir.path());
    state.query = "DEMO mária 23:59".into();
    state.filter = Filter::Favourites;
    let ids = state.matches();
    assert_eq!(ids.len(), 1);
    let photo = &mut state.tiles[ids[0]].item;
    assert_eq!(photo.path, game_photo);
    photo.toggle_favourite().unwrap();
    assert!(!photo.favourite);
    assert!(root.exists() && game_photo.exists());
    let path = game_photo.with_added_extension("favourite");
    fs::write(&path, b"belongs to the user").unwrap();
    assert!(photo.toggle_favourite().is_err());
    assert_eq!(fs::read(&path).unwrap(), b"belongs to the user");
}

#[test]
#[ignore = "Set VECTORPANEL_TEST_FFMPEG to a trusted local ffmpeg.exe for a synthetic video test."]
fn preview_and_export_synthetic_video() {
    let ffmpeg = PathBuf::from(std::env::var_os("VECTORPANEL_TEST_FFMPEG").unwrap());
    crate::capture::check_ffmpeg(&ffmpeg).unwrap();
    let dir = temp();
    let source = dir
        .path()
        .join("Recording 2027-01-01 10-00-00 1234abcd.mkv");
    let status = Command::new(&ffmpeg)
        .args([
            "-v",
            "error",
            "-nostdin",
            "-n",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=160x120:rate=30",
            "-f",
            "lavfi",
            "-i",
            "anullsrc=r=48000:cl=stereo",
            "-map",
            "0:v:0",
            "-map",
            "1:a:0",
            "-map",
            "1:a:0",
            "-t",
            "3",
            "-c:v",
            "mpeg4",
            "-g",
            "30",
            "-c:a",
            "pcm_s16le",
        ])
        .arg(&source)
        .status()
        .unwrap();
    assert!(status.success());
    let original = fs::read(&source).unwrap();
    let video = media::scan(dir.path()).unwrap().items.pop().unwrap();
    let (image, info) = video::preview(&ffmpeg, &video).unwrap();
    assert_eq!(image.size, [320, 180]);
    assert!(image.pixels.iter().any(|&c| c != Color32::BLACK));
    assert_eq!(info.length, Some(3.));
    assert_eq!(info.audio_tracks, 2);
    player::check_decode(&ffmpeg, &video);
    for (start, end) in [(-1., 1.), (1., 1.), (1., 4.), (f64::NAN, 1.)] {
        assert!(video::export(&ffmpeg, &video, start, end, info, video::Format::Copy).is_err());
    }
    let clip = video::export(&ffmpeg, &video, 1., 2., info, video::Format::Copy).unwrap();
    assert_eq!(fs::read(&source).unwrap(), original);
    let results = media::scan(dir.path()).unwrap();
    assert_eq!(results.items.len(), 2);
    let export = results.items.iter().find(|i| i.path == clip).unwrap();
    assert_eq!(export.kind, "Clip");
    let (_, output) = video::preview(&ffmpeg, export).unwrap();
    assert!((output.length.unwrap() - 1.).abs() < 0.1);
    assert_eq!(output.audio_tracks, 2);
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
    for format in [
        video::Format::Precise,
        video::Format::Mp4,
        video::Format::Gif,
    ] {
        let clip = video::export(&ffmpeg, &video, 0.4, 1.65, info, format).unwrap();
        let library = media::scan(dir.path()).unwrap();
        let exported = library.items.iter().find(|i| i.path == clip).unwrap();
        let (_, result) = video::preview(&ffmpeg, exported).unwrap();
        assert!(
            (result.length.unwrap() - 1.25).abs() < 0.1,
            "{}: {:?}",
            format.label(),
            result.length
        );
        assert_eq!(
            result.audio_tracks,
            if format == video::Format::Gif { 0 } else { 2 }
        );
        assert_eq!(fs::read(&source).unwrap(), original);
    }
}

#[cfg(not(feature = "ui-smoke-test"))]
#[test]
fn video_and_game_controls_fit_a_compact_overlay() {
    let dir = temp();
    let name = "A game with a long name and a season pass";
    let game = dir.path().join("Games").join(name);
    fs::create_dir_all(&game).unwrap();
    fs::write(
        game.join("Clip 2027-01-01 10-25-03 abcd9876.mp4"),
        b"synthetic",
    )
    .unwrap();
    let ctx = Context::default();
    super::super::theme::install(&ctx);
    let _backdrop = super::super::theme::set_mode(&ctx, false);
    let exe = dir.path().join("ffmpeg.exe");
    let mut gallery = State {
        source: Some((dir.path().into(), Some(exe.clone()))),
        video_previews: true,
        game: Some(name.to_owned()),
        ..Default::default()
    };
    gallery.refresh();
    finish_scan(&mut gallery, dir.path());
    gallery.tiles[0].info = video::Info {
        length: Some(12345.67),
        audio_tracks: 2,
        hdr: false,
    };
    gallery.tiles[0].texture = Some(ctx.load_texture(
        "video",
        ColorImage::filled([3, 2], Color32::BLACK),
        TextureOptions::LINEAR,
    ));
    for width in [284., 390., 900.] {
        for selected in [None, Some(0)] {
            gallery.selected = selected;
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 1120.))),
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                CentralPanel::default().frame(Frame::NONE).show(ctx, |ui| {
                    gallery.show(ui, dir.path(), Some(&exe));
                    assert!(
                        ui.min_rect().width() <= width + 1.,
                        "{width} ({selected:?}) / {:?}",
                        ui.min_rect()
                    );
                });
            });
        }
    }
}

#[cfg(not(feature = "ui-smoke-test"))]
#[test]
fn grid_and_details_fit_overlay_and_app() {
    let dir = temp();
    png(dir.path());
    let ctx = Context::default();
    super::super::theme::install(&ctx);
    let _backdrop = super::super::theme::set_mode(&ctx, false);
    let item = media::scan(dir.path()).unwrap().items.pop().unwrap();
    let texture = ctx.load_texture("test", item.screenshot().unwrap(), TextureOptions::LINEAR);
    for width in [284., 390., 450., 900.] {
        let mut gallery = State {
            source: Some((dir.path().into(), None)),
            tiles: vec![Tile {
                item: item.clone(),
                texture: Some(texture.clone()),
                failure: None,
                info: Default::default(),
            }],
            ..Default::default()
        };
        for selected in [None, Some(0)] {
            gallery.selected = selected;
            gallery.editor.source = Some(item.screenshot().unwrap());
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 620.))),
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                CentralPanel::default().frame(Frame::NONE).show(ctx, |ui| {
                    gallery.show(ui, dir.path(), None);
                    assert!(
                        ui.min_rect().width() <= width + 1.,
                        "{width} ({selected:?}) / {:?}",
                        ui.min_rect()
                    );
                });
            });
        }
    }
}
