//! Optional local FFmpeg discovery and user-initiated feature listing.
//! Reading a listing never opens an audio device or a display.
use super::theme::*;
use crate::capture::{Codec, Options, check_ffmpeg};
use crate::widgets;
use anyhow::{Context, Result, anyhow, ensure};
use std::{
    collections::HashSet,
    io::Read,
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

#[derive(Default)]
pub(super) struct State {
    worker: Option<(PathBuf, JoinHandle<Result<Support>>)>,
    result: Option<(PathBuf, Result<Support>)>,
}

fn suggested() -> Option<PathBuf> {
    let path = PathBuf::from(std::env::var_os("ProgramFiles")?)
        .join("Virtual Desktop Streamer")
        .join("ffmpeg.exe");
    check_ffmpeg(&path).ok().map(|()| path)
}

impl State {
    pub(super) fn show(&mut self, ui: &mut widgets::Ui, options: &mut Options) -> bool {
        if cfg!(feature = "ui-smoke-test") {
            return false;
        }
        if self
            .worker
            .as_ref()
            .is_some_and(|(_, job)| job.is_finished())
            && let Some((path, job)) = self.worker.take()
        {
            self.result = Some((
                path,
                job.join()
                    .unwrap_or_else(|_| Err(anyhow!("FFmpeg check stopped unexpectedly."))),
            ));
        }
        if self
            .result
            .as_ref()
            .is_some_and(|(path, _)| Some(path) != options.ffmpeg.as_ref())
        {
            self.result = None;
        }
        let Some(path) = &options.ffmpeg else {
            if let Some(candidate) = suggested() {
                ui.label(note("Found FFmpeg with Virtual Desktop Streamer"));
                ui.label(note(candidate.display().to_string()));
                if regular(ui, "Use this FFmpeg").clicked() {
                    options.ffmpeg = Some(candidate);
                    return true;
                }
            }
            return false;
        };

        if self.worker.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(note("Reading FFmpeg support…"));
            });
            ui.ctx().request_repaint_after(Duration::from_millis(100));
        } else if regular(ui, "Check support").clicked() {
            self.result = None;
            let exe = path.clone();
            match thread::Builder::new()
                .name("ffmpeg-features".into())
                .spawn(move || inspect(&exe))
            {
                Ok(job) => self.worker = Some((path.clone(), job)),
                Err(error) => self.result = Some((path.clone(), Err(error.into()))),
            }
            ui.ctx().request_repaint();
        }
        ui.label(note("Checks the selected FFmpeg build. GPU and driver support are checked only when capture starts."));
        if let Some((_, result)) = &self.result {
            match result {
                Err(error) => status(
                    ui,
                    &format!("Could not check FFmpeg. {error:#}"),
                    Tone::Error,
                ),
                Ok(support) => {
                    let (found, missing) = support.selected(options);
                    if !found.is_empty() {
                        ui.label(note(format!(
                            "Available for these settings  ·  {}",
                            found.join("  ·  ")
                        )));
                    }
                    if !missing.is_empty() {
                        status(ui, &missing.join("\n"), Tone::Warning);
                    }
                }
            }
        }
        false
    }
}

#[derive(Default)]
struct Support(HashSet<&'static str>);

impl Support {
    fn parse(&mut self, listing: &str, text: &str) {
        for line in text.lines() {
            if listing == "-hwaccels" && line.trim() == "vulkan" {
                self.0.insert("vulkan");
                continue;
            }
            let mut fields = line.split_ascii_whitespace();
            let (Some(flags), Some(name)) = (fields.next(), fields.next()) else {
                continue;
            };
            let feature = match (listing, name) {
                ("-filters", "ddagrab") if fields.next() == Some("|->V") => "ddagrab",
                ("-filters", "libplacebo") => "libplacebo",
                ("-filters", "pan") => "pan",
                ("-pix_fmts", "rgbaf16le") => "rgbaf16le",
                ("-pix_fmts", "p010le") => "p010le",
                ("-pix_fmts", "rgb48be") => "rgb48be",
                ("-devices", "gdigrab") if flags.starts_with('D') => "gdigrab",
                ("-encoders", "aac") if flags.starts_with('A') => "aac",
                ("-encoders", name) if flags.starts_with('V') => match name {
                    "png" => "png",
                    "h264_nvenc" => "h264_nvenc",
                    "hevc_nvenc" => "hevc_nvenc",
                    "av1_nvenc" => "av1_nvenc",
                    "libx264" => "libx264",
                    _ => continue,
                },
                _ => continue,
            };
            self.0.insert(feature);
        }
    }

    fn selected(&self, options: &Options) -> (Vec<&'static str>, Vec<String>) {
        let capture = if options.duplication {
            "ddagrab"
        } else {
            "gdigrab"
        };
        let encoder = match (options.nvenc, options.codec) {
            (false, _) => "libx264",
            (_, Codec::H264) => "h264_nvenc",
            (_, Codec::Hevc) => "hevc_nvenc",
            (_, Codec::Av1) => "av1_nvenc",
        };
        let mut found = Vec::new();
        let mut missing = Vec::new();
        let hdr_photos = options.hdr_screenshots;
        let hdr = options.hdr || hdr_photos;
        for name in [
            (!options.window_only).then_some(capture),
            (hdr_photos && !options.window_only && capture != "ddagrab").then_some("ddagrab"),
            hdr_photos.then_some("png"),
            Some(encoder),
            hdr.then_some("libplacebo"),
            hdr.then_some("vulkan"),
            hdr.then_some("rgbaf16le"),
            options.hdr.then_some("p010le"),
            hdr_photos.then_some("rgb48be"),
            options.separate_tracks().then_some("pan"),
        ]
        .into_iter()
        .flatten()
        .chain((options.playback() || options.mic.enabled).then_some("aac"))
        {
            if self.0.contains(name) {
                found.push(name);
                continue;
            }
            let fix = match name {
                "png" => "Use FFmpeg with a 16-bit PNG encoder for HDR screenshots.",
                "pan" => "Use one audio track or choose FFmpeg with the pan filter.",
                "libplacebo" | "vulkan" => {
                    "For HDR choose FFmpeg with libplacebo and Vulkan support."
                }
                "rgbaf16le" | "p010le" | "rgb48be" => {
                    "Choose a recent FFmpeg build with HDR pixel formats."
                }
                "ddagrab" if options.hdr || hdr_photos => "HDR requires Desktop Duplication.",
                "aac" => "Turn off both audio sources or choose a build with AAC.",
                "ddagrab" if self.0.contains("gdigrab") => "Switch to GDI.",
                "gdigrab" if self.0.contains("ddagrab") => "Switch to Desktop Duplication.",
                "gdigrab" | "ddagrab" => "Choose a Windows build with desktop capture.",
                _ if self.0.contains("h264_nvenc") => "Try NVENC with H.264.",
                _ if self.0.contains("libx264") => "Switch to Software (x264).",
                _ => "Choose an FFmpeg build with the selected encoder.",
            };
            missing.push(format!("Missing {name}. {fix}"));
        }
        (found, missing)
    }
}

fn inspect(exe: &Path) -> Result<Support> {
    check_ffmpeg(exe)?;
    let mut support = Support::default();
    let deadline = Instant::now() + Duration::from_secs(8);
    for flag in [
        "-filters",
        "-devices",
        "-encoders",
        "-hwaccels",
        "-pix_fmts",
    ] {
        let output = listing(exe, flag, deadline).with_context(|| format!("FFmpeg {flag}"))?;
        support.parse(flag, &output);
    }
    Ok(support)
}

fn listing(exe: &Path, flag: &str, deadline: Instant) -> Result<String> {
    const LIMIT: u64 = 512 * 1024;
    let mut child = Command::new(exe)
        .args(["-hide_banner", flag])
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let result = (|| {
        // Drain while waiting. Even normal filter listings exceed a pipe buffer.
        let pipe = child.stdout.take().context("Missing FFmpeg output")?;
        let reader = thread::Builder::new().spawn(move || -> Result<String> {
            let mut text = String::new();
            pipe.take(LIMIT + 1).read_to_string(&mut text)?;
            ensure!(text.len() as u64 <= LIMIT, "FFmpeg listing too large.");
            ensure!(!text.trim().is_empty(), "Empty FFmpeg listing.");
            Ok(text)
        })?;
        loop {
            ensure!(Instant::now() < deadline, "FFmpeg did not respond in time.");
            if let Some(exit) = child.try_wait()?
                && reader.is_finished()
            {
                ensure!(exit.success(), "FFmpeg exited with {exit}.");
                return reader
                    .join()
                    .map_err(|_| anyhow!("Could not read FFmpeg output."))?;
            }
            thread::sleep(Duration::from_millis(25));
        }
    })();
    if result.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_capture_skips_desktop_inputs_and_checks_game_audio() {
        let mut support = Support::default();
        support.parse("-encoders", " V....D h264_nvenc H.264");
        let mut opts = Options {
            window_only: true,
            system_audio: true,
            ..Default::default()
        };
        assert_eq!(support.selected(&opts), (vec!["h264_nvenc"], vec![]));
        opts.game_audio = true;
        assert!(support.selected(&opts).1[0].contains("aac"));
        opts.window_only = false;
        opts.hdr = true;
        opts.duplication = true;
        opts.codec = Codec::Hevc;
        assert!(
            support
                .selected(&opts)
                .1
                .iter()
                .any(|m| m.contains("libplacebo"))
        );
    }

    #[test]
    fn hdr_window_needs_hdr_processing_without_desktop_capture() {
        let mut support = Support::default();
        support.parse("-encoders", " V....D hevc_nvenc HEVC\n V..... png PNG");
        support.parse("-filters", " ... libplacebo V->V HDR");
        let opts = Options {
            hdr: true,
            hdr_screenshots: true,
            codec: Codec::Hevc,
            window_only: true,
            ..Options::default()
        };
        assert!(
            support
                .selected(&opts)
                .1
                .iter()
                .any(|e| e.contains("rgbaf16le"))
        );
        support.parse(
            "-hwaccels",
            "Hardware acceleration methods:\n d3d11va\n vulkan\n",
        );
        support.parse(
            "-pix_fmts",
            "IO... rgb48be 3 48\n IO... p010le 3 15\n I.... rgbaf16le 4 64",
        );
        let (found, missing) = support.selected(&opts);
        assert!(missing.is_empty());
        assert_eq!(
            found,
            [
                "png",
                "hevc_nvenc",
                "libplacebo",
                "vulkan",
                "rgbaf16le",
                "p010le",
                "rgb48be"
            ]
        );
    }

    #[test]
    #[ignore = "Checks pixel formats and encoders reported by the selected local FFmpeg"]
    fn hdr_window_encoder_capabilities() -> Result<()> {
        let path =
            PathBuf::from(std::env::var_os("VECTORPANEL_TEST_FFMPEG").context("Supply FFmpeg")?);
        let support = inspect(&path)?;
        for codec in [Codec::Av1, Codec::Hevc] {
            let opts = Options {
                window_only: true,
                hdr: true,
                hdr_screenshots: true,
                codec,
                ..Default::default()
            };
            let (found, missing) = support.selected(&opts);
            println!("{found:?}");
            assert!(missing.is_empty(), "{missing:?}");
        }
        Ok(())
    }

    #[test]
    fn matching_uses_exact_names_device_direction_and_enabled_sources() {
        let mut support = Support::default();
        support.parse("-filters", " ... ddagrab |->V Grab Windows desktop");
        support.parse("-devices", " E gdigrab output\n D dshow mentions gdigrab");
        support.parse(
            "-encoders",
            " V....D av1_nvenc AV1\n V..... libx264rgb x264\n A....D aac_mf aac",
        );
        let mut options = Options {
            duplication: true,
            codec: Codec::Av1,
            ..Default::default()
        };
        let (found, missing) = support.selected(&options);
        assert_eq!(found, ["ddagrab", "av1_nvenc"]);
        assert!(missing.is_empty());
        options.duplication = false;
        options.nvenc = false;
        options.mic.enabled = true;
        let (found, missing) = support.selected(&options);
        assert!(found.is_empty());
        assert_eq!(missing.len(), 3);
        assert!(missing[0].contains("Switch to Desktop Duplication"));
        support.parse("-devices", " D gdigrab Windows");
        support.parse("-encoders", " V....D libx264 H.264\n A....D aac AAC");
        assert_eq!(support.selected(&options).0, ["gdigrab", "libx264", "aac"]);
    }
}
