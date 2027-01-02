//! FFmpeg is run only for requested previews, opened videos and exports.
use super::media::{self, HEIGHT, Item, WIDTH};
use crate::capture::{self, platform::Process};
use crate::widgets::ColorImage;
use anyhow::{Context, Result, ensure};
use std::{
    fs::{self, File},
    io::{Read, Seek},
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};

fn duration(log: &str) -> Option<f64> {
    let stamp = log
        .lines()
        .find_map(|line| line.trim_start().strip_prefix("Duration: "))?;
    let mut parts = stamp.split(',').next()?.split(':');
    let hours: u32 = parts.next()?.parse().ok()?;
    let minutes: u32 = parts.next()?.parse().ok()?;
    let seconds: f64 = parts.next()?.parse().ok()?;
    let length = hours as f64 * 3600. + minutes as f64 * 60. + seconds;
    (minutes < 60 && (0.0..60.0).contains(&seconds) && length > 0. && parts.next().is_none())
        .then_some(length)
}

pub(super) struct Job {
    _source: File,
    pub cmd: Command,
    pub scratch: tempfile::TempDir,
}

impl Job {
    pub fn new(ffmpeg: &Path, item: &Item) -> Result<Self> {
        ensure!(item.video(), "Choose a video.");
        capture::check_ffmpeg(ffmpeg)?;
        media::check_directory(ffmpeg.parent().context("Invalid FFmpeg path.")?)?;
        let source = item.open()?;
        let folder = item.path.parent().context("Invalid capture folder.")?;
        let scratch = tempfile::Builder::new()
            .prefix(".vectorpanel-")
            .rand_bytes(12)
            .tempdir_in(folder)?;
        let demuxer = match item.path.extension().and_then(|ext| ext.to_str()) {
            Some("mkv") => "matroska",
            Some("mp4") => "mov",
            Some("gif") => "gif",
            _ => anyhow::bail!("Unsupported capture format."),
        };
        let mut cmd = Command::new(ffmpeg);
        cmd.args([
            "-nostdin",
            "-hide_banner",
            "-nostats",
            "-abort_on",
            "empty_output",
            "-max_pixels",
            "67108864",
            "-n",
            "-filter_threads",
            "1",
            "-threads",
            "2",
            "-protocol_whitelist",
            "file",
            "-f",
            demuxer,
        ]);
        Ok(Self {
            _source: source,
            cmd,
            scratch,
        })
    }

    fn run(&mut self, timeout: Duration, stop: &AtomicBool) -> Result<String> {
        ensure!(!stop.load(Ordering::Relaxed), "Export cancelled.");
        let mut child = Process::spawn(&mut self.cmd, self.scratch.path())?;
        let started = Instant::now();
        let status = loop {
            if let Some(status) = child.process.try_wait()? {
                break status;
            }
            ensure!(!stop.load(Ordering::Relaxed), "Export cancelled.");
            ensure!(started.elapsed() < timeout, "FFmpeg timed out.");
            thread::sleep(Duration::from_millis(25));
        };
        if !status.success() {
            anyhow::bail!(
                "FFmpeg could not process this capture. {}",
                child.diagnostic()
            );
        }
        child.errors.rewind()?;
        let mut buf = Vec::new();
        child.errors.by_ref().take(16384).read_to_end(&mut buf)?;
        Ok(String::from_utf8_lossy(&buf).into_owned())
    }
}

#[derive(Default, Clone, Copy)]
pub(super) struct Info {
    pub length: Option<f64>,
    pub audio_tracks: usize,
    pub hdr: bool,
}

impl Info {
    fn parse(log: &str) -> Self {
        let input = log.split("Stream mapping:").next().unwrap_or(log);
        let streams = input
            .lines()
            .filter(|line| line.trim().starts_with("Stream #0:"));
        Self {
            length: duration(input),
            audio_tracks: streams
                .clone()
                .filter(|line| line.contains("Audio:"))
                .count(),
            hdr: streams
                .filter(|line| line.contains("Video:"))
                .any(|line| line.contains("smpte2084") || line.contains("arib-std-b67")),
        }
    }
}

pub(super) fn preview(ffmpeg: &Path, item: &Item) -> Result<(ColorImage, Info)> {
    let mut job = Job::new(ffmpeg, item)?;
    let path = job.scratch.path().join("frame.rgb");
    let filter = format!(
        "scale={WIDTH}:{HEIGHT}:force_original_aspect_ratio=decrease,pad={WIDTH}:{HEIGHT}:(ow-iw)/2:(oh-ih)/2"
    );
    job.cmd
        .arg("-i")
        .arg(&item.path)
        .args([
            "-map",
            "0:v:0",
            "-frames:v",
            "1",
            "-vf",
            &filter,
            "-pix_fmt",
            "rgb24",
            "-threads",
            "1",
            "-f",
            "rawvideo",
        ])
        .arg(&path);
    let info = Info::parse(&job.run(Duration::from_secs(12), &AtomicBool::new(false))?);
    let mut bytes = vec![0; (WIDTH * HEIGHT * 3) as usize];
    File::open(path)?.read_exact(&mut bytes)?;
    Ok((
        ColorImage::from_rgb([WIDTH as usize, HEIGHT as usize], &bytes),
        info,
    ))
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub(super) enum Format {
    #[default]
    Copy,
    Precise,
    Mp4,
    Gif,
}

impl Format {
    pub fn label(self) -> &'static str {
        match self {
            Self::Copy => "MKV · Quick copy",
            Self::Precise => "MKV · Precise trim",
            Self::Mp4 => "MP4 · Precise trim",
            Self::Gif => "Animated GIF",
        }
    }

    pub fn valid(self, item: &Item, info: Info) -> bool {
        match self {
            Self::Copy => !item.path.extension().is_some_and(|e| e == "gif"),
            _ => !info.hdr,
        }
    }

    pub fn note(self) -> &'static str {
        match self {
            Self::Copy => "Keeps every track. Start may align to an earlier keyframe.",
            Self::Precise | Self::Mp4 => {
                "Re-encodes at the selected cut points and keeps each audio track."
            }
            Self::Gif => "Silent loop at 15 FPS, up to 640 px and 30 seconds.",
        }
    }
}

// Only a safety net for a stuck FFmpeg. Slow disks and long 4K selections
// must fit, and the user can cancel. The output size can't show a stall: MP4
// rewrites the finished file in place.
fn time_limit(format: Format, bytes: u64, seconds: f64) -> Duration {
    match format {
        Format::Copy => Duration::from_secs(180 + bytes / 10_000_000),
        _ => Duration::from_secs_f64((seconds * 20.).max(3600.)),
    }
}

pub(super) fn export(
    ffmpeg: &Path,
    item: &Item,
    start: f64,
    end: f64,
    info: Info,
    format: Format,
    stop: &AtomicBool,
) -> Result<PathBuf> {
    let length = info.length.context("Missing duration.")?;
    ensure!(
        start >= 0.
            && start < end
            && end <= length
            && length.is_finite()
            && format.valid(item, info),
        "Choose a valid time range."
    );
    ensure!(
        format != Format::Gif || end - start <= 30.,
        "Select up to 30 seconds for a GIF."
    );
    // Some non-GPL FFmpeg builds omit x264. Fall back only when the
    // encoder itself is unavailable, keeping other input errors visible.
    match encode(ffmpeg, item, start, end, format, true, stop) {
        Err(err) if err.to_string().contains("Unknown encoder 'libx264'") => {
            encode(ffmpeg, item, start, end, format, false, stop)
        }
        result => result,
    }
}

fn encode(
    ffmpeg: &Path,
    item: &Item,
    start: f64,
    end: f64,
    format: Format,
    x264: bool,
    stop: &AtomicBool,
) -> Result<PathBuf> {
    let mut job = Job::new(ffmpeg, item)?;
    let path = job.scratch.path().join("export.part");
    job.cmd
        .args(["-ss", &format!("{start:.3}"), "-i"])
        .arg(&item.path)
        .args([
            "-t",
            &format!("{:.3}", end - start),
            "-map",
            "0:v:0",
            "-map_metadata",
            "-1",
            "-map_chapters",
            "-1",
        ]);
    if format != Format::Gif {
        job.cmd.args(["-map", "0:a?"]);
    }
    let ext = match format {
        Format::Copy => {
            job.cmd.args([
                "-c",
                "copy",
                "-avoid_negative_ts",
                "make_zero",
                "-f",
                "matroska",
            ]);
            "mkv"
        }
        Format::Precise | Format::Mp4 => {
            if x264 {
                job.cmd
                    .args(["-c:v", "libx264", "-preset", "veryfast", "-crf", "18"]);
            } else {
                job.cmd.args(["-c:v", "mpeg4", "-q:v", "2"]);
            }
            job.cmd.args([
                "-threads",
                "4",
                "-vf",
                "pad=ceil(iw/2)*2:ceil(ih/2)*2",
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "aac",
                "-b:a",
                "192k",
            ]);
            if format == Format::Mp4 {
                job.cmd.args(["-movflags", "+faststart", "-f", "mp4"]);
                "mp4"
            } else {
                job.cmd.args(["-f", "matroska"]);
                "mkv"
            }
        }
        Format::Gif => {
            job.cmd.args([
                "-an", "-vf",
                "fps=15,scale=w='min(640,iw)':h='min(640,ih)':force_original_aspect_ratio=decrease:flags=lanczos,split[v][pal];[pal]palettegen=stats_mode=single[p];[v][p]paletteuse=new=1",
                "-loop", "0", "-f", "gif",
            ]);
            "gif"
        }
    };
    job.cmd.arg(&path);
    job.run(time_limit(format, item.bytes, end - start), stop)?;
    let folder = item.path.parent().context("Invalid capture folder.")?;
    media::check_directory(folder)?;
    let target = capture::output(folder, "Clip")?.with_extension(ext);
    ensure!(!stop.load(Ordering::Relaxed), "Export cancelled.");
    publish(path, &target)?;
    Ok(target)
}

// Adapted from RustCap rust/src/game_media/output.rs (MIT). FFmpeg writes
// into a private directory on the same volume. Never replace an existing file.
fn publish(path: PathBuf, target: &Path) -> Result<()> {
    let part = tempfile::TempPath::try_from_path(path)?;
    {
        let file = fs::OpenOptions::new().read(true).write(true).open(&part)?;
        ensure!(file.metadata()?.len() > 0, "No video was written.");
        file.sync_all()?;
    }
    part.persist_noclobber(target)
        .context("Cannot save this clip. Existing files were left intact.")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_only_valid_durations() {
        assert_eq!(
            duration("header\n  Duration: 01:02:03.75, bitrate: 3"),
            Some(3723.75)
        );
        for text in ["N/A", "00:00:00", "1:2:NaN", "01:65:01", "00:00:01:02"] {
            assert!(duration(&format!("Duration: {text}")).is_none());
        }
    }

    #[test]
    fn export_time_grows_with_the_work() {
        let seconds = |format, bytes, length| time_limit(format, bytes, length).as_secs();
        assert_eq!(seconds(Format::Copy, 5_000_000, 3.), 180);
        assert_eq!(seconds(Format::Copy, 34_000_000_000, 5400.), 3580);
        assert_eq!(seconds(Format::Mp4, 34_000_000_000, 60.), 3600);
        assert_eq!(seconds(Format::Precise, 1, 5400.), 108_000);
    }

    #[test]
    fn existing_clips_are_never_replaced() {
        let tmp = tempfile::tempdir_in("target").unwrap();
        let part = tmp.path().join("export.part");
        let target = tmp.path().join("existing.mkv");
        fs::write(&part, b"new").unwrap();
        fs::write(&target, b"original").unwrap();
        assert!(publish(part, &target).is_err());
        assert_eq!(fs::read(target).unwrap(), b"original");
    }
}
