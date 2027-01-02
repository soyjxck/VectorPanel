//! Decode only the selected video. Bounded queues prevent a large clip from
//! running ahead of playback, and dropping a session releases both decoders.
use super::{
    Item,
    video::{Info, Job},
};
use crate::widgets::*;
use crate::{capture::platform::Process, ui::theme::*};
use anyhow::{Context as _, Result, ensure};
use std::{
    io::Read,
    path::Path,
    process::Stdio,
    sync::mpsc::{self, Receiver, SyncSender, TryRecvError},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
mod audio;

const WIDTH: usize = 640;
const HEIGHT: usize = 360;
const FPS: f64 = 24.;
const RGB_BYTES: usize = WIDTH * HEIGHT * 3;

struct Decoder {
    packets: Receiver<Vec<u8>>,
    process: Process,
    _job: Job,
}

impl Decoder {
    fn start(mut job: Job, packet_size: usize) -> Result<Self> {
        let mut process =
            Process::spawn_with_output(&mut job.cmd, job.scratch.path(), Stdio::piped())?;
        let mut pipe = process
            .process
            .stdout
            .take()
            .context("Missing FFmpeg output.")?;
        let (tx, packets) = mpsc::sync_channel(3);
        thread::Builder::new()
            .name("gallery decoder".into())
            .spawn(move || {
                loop {
                    let mut data = vec![0; packet_size];
                    if pipe.read_exact(&mut data).is_err() || tx.send(data).is_err() {
                        break;
                    }
                }
            })?;
        Ok(Self {
            packets,
            process,
            _job: job,
        })
    }

    fn next(&mut self) -> Result<Option<Vec<u8>>> {
        match self.packets.try_recv() {
            Ok(packet) => Ok(Some(packet)),
            Err(TryRecvError::Empty) => Ok(None),
            Err(TryRecvError::Disconnected) => {
                if let Some(code) = self.process.process.try_wait()? {
                    ensure!(
                        code.success(),
                        "Playback failed. {}",
                        self.process.diagnostic()
                    );
                    Ok(Some(Vec::new()))
                } else {
                    Ok(None)
                }
            }
        }
    }
}

struct Frame {
    position: f64,
    rgb: Vec<u8>,
}

#[derive(Clone, Copy)]
struct Request {
    position: f64,
    length: f64,
    playing: bool,
    track: Option<usize>,
}

impl Request {
    /// True when playback reached the end of the video, false when it stopped
    /// early or showed a single frame.
    fn run(
        self,
        ffmpeg: &Path,
        item: &Item,
        frames: SyncSender<Frame>,
        heartbeat: Receiver<()>,
    ) -> Result<bool> {
        // For an end-of-file scrub, request the last visible frame.
        let offset = self.position.min((self.length - 1. / FPS).max(0.));
        let input = || -> Result<Job> {
            let mut job = Job::new(ffmpeg, item)?;
            job.cmd
                .args(["-loglevel", "error", "-ss", &format!("{offset:.4}"), "-i"])
                .arg(&item.path);
            Ok(job)
        };
        let mut movie = input()?;
        let filter = format!(
            "scale={WIDTH}:{HEIGHT}:force_original_aspect_ratio=decrease:flags=bilinear,pad={WIDTH}:{HEIGHT}:(ow-iw)/2:(oh-ih)/2"
        );
        if self.playing {
            movie.cmd.args(["-vf", &format!("fps={FPS},{filter}")]);
        } else {
            movie.cmd.args(["-vf", &filter, "-frames:v", "1"]);
        }
        movie.cmd.args([
            "-map", "0:v:0", "-an", "-pix_fmt", "rgb24", "-threads", "1", "-f", "rawvideo",
            "pipe:1",
        ]);
        let mut video = Decoder::start(movie, RGB_BYTES)?;
        let mut audio = if let Some(track) = self.track.filter(|_| self.playing) {
            let mut sound = input()?;
            sound.cmd.args([
                "-map",
                &format!("0:a:{track}"),
                "-vn",
                "-ac",
                "2",
                "-ar",
                "48000",
                "-f",
                "s16le",
                "pipe:1",
            ]);
            Some(audio::Output::open(sound).context("Could not play audio. Try muted playback.")?)
        } else {
            None
        };
        let mut last_ui = Instant::now();
        let mut last_decode = last_ui;
        let mut origin = None;
        let mut index = 0u64;
        let mut pending = None;
        loop {
            match heartbeat.try_recv() {
                Ok(()) => last_ui = Instant::now(),
                Err(TryRecvError::Empty) if last_ui.elapsed() < Duration::from_secs(1) => {}
                _ => return Ok(false),
            }
            ensure!(
                last_decode.elapsed() < Duration::from_secs(12),
                "The video decoder stopped responding."
            );
            if pending.is_none() {
                pending = video.next()?;
            }
            if let Some(rgb) = &pending
                && rgb.is_empty()
            {
                ensure!(
                    index > 0,
                    "No frame at this position. Seek earlier in the video."
                );
                return Ok(true);
            }
            // Prime the output before starting the shared playback clock.
            if let Some(output) = &mut audio {
                output.fill()?;
            }
            if pending.is_some() && audio.as_ref().is_none_or(|out| out.ready()) {
                let started = *origin.get_or_insert_with(Instant::now);
                if let Some(output) = &mut audio {
                    output.start()?;
                }
                let due = index as f64 / FPS;
                if started.elapsed().as_secs_f64() >= due {
                    last_decode = Instant::now();
                    let rgb = pending.take().unwrap();
                    let frame = Frame {
                        position: offset + due,
                        rgb,
                    };
                    // The UI can fall behind while resizing. Discard stale
                    // frames instead of blocking audio or growing a queue.
                    if let Err(mpsc::TrySendError::Disconnected(_)) = frames.try_send(frame) {
                        return Ok(false);
                    }
                    if !self.playing {
                        return Ok(false);
                    }
                    index += 1;
                    continue;
                }
            }
            thread::sleep(Duration::from_millis(3));
        }
    }
}

struct Session {
    heartbeat: SyncSender<()>,
    frames: Receiver<Frame>,
    worker: JoinHandle<Result<bool>>,
}

impl Session {
    fn start(ffmpeg: &Path, item: &Item, request: Request) -> Result<Self> {
        let (heartbeat, pulse) = mpsc::sync_channel(1);
        let (tx, frames) = mpsc::sync_channel(2);
        let exe = ffmpeg.to_owned();
        let item = item.clone();
        let worker = thread::Builder::new()
            .name("gallery playback".into())
            .spawn(move || request.run(&exe, &item, tx, pulse))?;
        Ok(Self {
            heartbeat,
            frames,
            worker,
        })
    }
}

#[derive(Default)]
pub(super) struct Player {
    session: Option<Session>,
    playing: bool,
    muted: bool,
    track: usize,
    position: f64,
    frame: Option<TextureHandle>,
    scrub: Option<Instant>,
    error: Option<String>,
}

impl Player {
    pub fn seek(&mut self, position: f64) {
        self.pause();
        self.position = position;
        self.scrub = Some(Instant::now());
    }

    pub fn pause(&mut self) {
        self.playing = false;
        self.session = None;
        self.scrub = None;
    }

    fn start(&mut self, ffmpeg: &Path, item: &Item, info: Info, playing: bool) {
        let Some(length) = info.length else { return };
        self.pause();
        self.error = None;
        if playing && self.position >= length {
            self.position = 0.;
        }
        let request = Request {
            position: self.position,
            length,
            playing,
            track: (!self.muted && self.track < info.audio_tracks).then_some(self.track),
        };
        match Session::start(ffmpeg, item, request) {
            Ok(session) => {
                self.session = Some(session);
                self.playing = playing;
            }
            Err(e) => self.error = Some(format!("{e:#}")),
        }
    }

    pub fn poll(&mut self, ctx: &Context, length: f64) -> Option<&TextureHandle> {
        if let Some(session) = &self.session {
            let _ = session.heartbeat.try_send(());
            let done = session.worker.is_finished();
            if let Some(frame) = session.frames.try_iter().last() {
                if self.playing {
                    self.position = frame.position.min(length);
                }
                let image = ColorImage::from_rgb([WIDTH, HEIGHT], &frame.rgb);
                if let Some(texture) = &mut self.frame {
                    texture.set(image, TextureOptions::LINEAR);
                } else {
                    self.frame =
                        Some(ctx.load_texture("gallery playback", image, TextureOptions::LINEAR));
                }
            }
            if done {
                let result = self
                    .session
                    .take()
                    .unwrap()
                    .worker
                    .join()
                    .unwrap_or_else(|_| Err(anyhow::anyhow!("Playback worker stopped.")));
                match result {
                    Ok(true) if self.playing => self.position = length,
                    Ok(_) => {}
                    Err(e) => self.error = Some(format!("{e:#}")),
                }
                self.playing = false;
            } else {
                ctx.request_repaint_after(Duration::from_millis(16));
            }
        }
        self.frame.as_ref()
    }

    pub fn controls(
        &mut self,
        ui: &mut Ui,
        ffmpeg: &Path,
        item: &Item,
        info: Info,
        start: &mut f64,
        end: &mut f64,
    ) {
        let Some(length) = info.length else { return };
        let audio = |ui: &mut Ui, controls: &mut Self| {
            if info.audio_tracks == 0 {
                return;
            }
            let previous = (controls.track, controls.muted);
            if flat(ui, if controls.muted { "Unmute" } else { "Mute" }).clicked() {
                controls.muted = !controls.muted;
            }
            if info.audio_tracks > 1 {
                ComboBox::from_id_salt("gallery-track")
                    .width(96.)
                    .selected_text(format!("Track {}", controls.track + 1))
                    .show_ui(ui, |ui| {
                        for n in 0..info.audio_tracks {
                            ui.selectable_value(&mut controls.track, n, format!("Track {}", n + 1));
                        }
                    });
            }
            if previous != (controls.track, controls.muted) && controls.playing {
                controls.start(ffmpeg, item, info, true);
            }
        };
        let narrow = ui.available_width() < 390.;
        ui.horizontal_wrapped(|ui| {
            if regular(ui, if self.playing { "Pause" } else { "Play" }).clicked() {
                if self.playing {
                    self.pause();
                } else {
                    self.start(ffmpeg, item, info, true);
                }
            }
            ui.label(heading(
                format!("{} / {}", clock(self.position), clock(length)),
                14.,
            ));
            if !narrow {
                audio(ui, self);
            }
        });
        if narrow && info.audio_tracks > 0 {
            ui.horizontal(|ui| audio(ui, self));
        }
        ui.spacing_mut().slider_width = ui.available_width();
        let timeline = ui.add(
            Slider::new(&mut self.position, 0.0..=length)
                .show_value(false)
                .smart_aim(false),
        );
        if timeline.changed() {
            self.seek(self.position);
        }
        if let Some(last) = self.scrub {
            if timeline.drag_stopped() || last.elapsed() >= Duration::from_millis(90) {
                self.start(ffmpeg, item, info, false);
            } else {
                ui.ctx().request_repaint_after(Duration::from_millis(90));
            }
        }
        ui.horizontal_wrapped(|ui| {
            if flat(ui, "Set start").clicked() {
                *start = self.position;
            }
            if flat(ui, "Set end").clicked() {
                *end = self.position;
            }
            if flat(ui, "Reset trim").clicked() {
                *start = 0.;
                *end = length;
            }
        });
        if let Some(error) = &self.error {
            status(ui, error, Tone::Warning);
        }
    }
}

fn clock(seconds: f64) -> String {
    let hundredths = (seconds * 100.).round() as u64;
    format!(
        "{}:{:02}.{:02}",
        hundredths / 6000,
        hundredths / 100 % 60,
        hundredths % 100
    )
}

#[cfg(test)]
pub(super) fn check_decode(ffmpeg: &Path, item: &Item) {
    for playing in [true, false] {
        let session = Session::start(
            ffmpeg,
            item,
            Request {
                position: 0.73,
                length: 3.,
                playing,
                // The fixture's second stream is generated silence. Most
                // build machines have no playback device.
                track: std::env::var_os("VECTORPANEL_TEST_SILENT_OUTPUT").map(|_| 1),
            },
        )
        .unwrap();
        let start = Instant::now();
        let mut frames = Vec::new();
        while !session.worker.is_finished() {
            let _ = session.heartbeat.try_send(());
            if let Ok(frame) = session.frames.recv_timeout(Duration::from_millis(50)) {
                frames.push(frame);
            }
            assert!(start.elapsed() < Duration::from_secs(10));
        }
        frames.extend(session.frames.try_iter());
        session.worker.join().unwrap().unwrap();
        assert_eq!(frames[0].rgb.len(), RGB_BYTES);
        assert_eq!(frames[0].position, 0.73);
        if playing {
            assert!(frames.len() > 20);
            assert_ne!(frames[0].rgb, frames[20].rgb);
        } else {
            assert_eq!(frames.len(), 1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_real_end_moves_the_position_to_the_end() {
        for (ended, expected) in [(false, 20.), (true, 180.)] {
            let (heartbeat, _pulse) = mpsc::sync_channel(1);
            let (tx, frames) = mpsc::sync_channel(2);
            tx.send(Frame {
                position: 20.,
                rgb: vec![0; RGB_BYTES],
            })
            .unwrap();
            let mut player = Player {
                session: Some(Session {
                    heartbeat,
                    frames,
                    worker: thread::spawn(move || Ok(ended)),
                }),
                playing: true,
                ..Default::default()
            };
            let ctx = Context::default();
            let deadline = Instant::now() + Duration::from_secs(5);
            while player.session.is_some() {
                player.poll(&ctx, 180.);
                assert!(Instant::now() < deadline);
                thread::sleep(Duration::from_millis(1));
            }
            assert!(!player.playing && player.error.is_none());
            assert_eq!(player.position, expected);
        }
    }
}
