//! Opt-in WASAPI streams. A single worker owns COM and feeds the encoder
//! native playback PCM, or a stereo mix with per-source gain.
mod game;
mod mixer;
use super::{Options, Source, window::Target};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    io::Write,
    process::{ChildStdin, Command},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use windows::Win32::{
    Devices::FunctionDiscovery::PKEY_Device_FriendlyName,
    Media::Audio::*,
    System::Com::{
        CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
        CoUninitialize, STGM_READ,
    },
};
use windows::core::GUID;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VK_RCONTROL, VK_RSHIFT, VK_XBUTTON1, VK_XBUTTON2,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Activation {
    #[default]
    Always,
    Mouse4,
    Mouse5,
    RightCtrl,
    RightShift,
}

impl Activation {
    pub const ALL: [Self; 5] = [
        Self::Always,
        Self::Mouse4,
        Self::Mouse5,
        Self::RightCtrl,
        Self::RightShift,
    ];

    fn binding(self) -> Option<(u16, &'static str)> {
        match self {
            Self::Always => None,
            Self::Mouse4 => Some((VK_XBUTTON1, "Mouse 4")),
            Self::Mouse5 => Some((VK_XBUTTON2, "Mouse 5")),
            Self::RightCtrl => Some((VK_RCONTROL, "Right Ctrl")),
            Self::RightShift => Some((VK_RSHIFT, "Right Shift")),
        }
    }

    pub fn label(self) -> &'static str {
        self.binding().map_or("Off", |(_, name)| name)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Mic {
    pub enabled: bool,
    pub gain: u16,
    pub endpoint: Option<String>,
    pub activation: Activation,
}

impl Default for Mic {
    fn default() -> Self {
        Self {
            enabled: false,
            gain: 100,
            endpoint: None,
            activation: Activation::Always,
        }
    }
}

impl Mic {
    pub fn hold_key(&self) -> Option<&'static str> {
        self.activation.binding().map(|(_, name)| name)
    }

    pub fn push_to_talk(&self) -> bool {
        self.hold_key().is_some()
    }

    fn live(&self, muted: bool, held: impl FnOnce(u16) -> bool) -> bool {
        self.enabled && !muted && self.activation.binding().is_none_or(|(key, _)| held(key))
    }
}

#[derive(Clone, Copy)]
pub(super) struct Format {
    name: &'static str,
    rate: u32,
    channels: u16,
    channel_mask: u32,
    frame: usize,
}

impl Format {
    fn from_mix(mix: WAVEFORMATEX, subtype: Option<GUID>) -> Result<Self> {
        let encoding = match (mix.wFormatTag, subtype) {
            (0xfffe, Some(id)) if id == GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71) => {
                3
            }
            (0xfffe, Some(id)) if id == GUID::from_u128(0x00000001_0000_0010_8000_00aa00389b71) => {
                1
            }
            (tag, _) => tag,
        };
        let name = match (encoding, mix.wBitsPerSample) {
            (3, 32) => "f32le",
            (1, 16) => "s16le",
            (1, 24) => "s24le",
            (1, 32) => "s32le",
            _ => anyhow::bail!("The Windows audio device uses an unsupported format."),
        };
        let rate = mix.nSamplesPerSec;
        let channels = mix.nChannels;
        let frame = usize::from(mix.nBlockAlign);
        ensure!(
            (8000..=192000).contains(&rate)
                && (1..=8).contains(&channels)
                && frame == usize::from(channels) * usize::from(mix.wBitsPerSample / 8),
            "Unsupported audio channel layout or sample rate."
        );
        Ok(Self {
            name,
            rate,
            channels,
            // Conventional speaker layouts for plain PCM without a channel mask.
            channel_mask: [0, 4, 3, 7, 0x33, 0x37, 0x3f, 0x70f, 0x63f][usize::from(channels)],
            frame,
        })
    }

    pub fn add_input(self, cmd: &mut Command, first_input: bool, options: &Options) {
        cmd.args([
            "-probesize",
            "32",
            "-analyzeduration",
            "1",
            "-f",
            self.name,
            "-ar",
            &self.rate.to_string(),
            "-ac",
            &self.channels.to_string(),
        ]);
        let source = if first_input { "0:a:0" } else { "1:a:0" };
        if options.separate_tracks() {
            // Both stereo pairs share one pipe and clock. Assign channel order
            // explicitly so FFmpeg won't downmix the four channels as surround.
            cmd.args(["-channel_layout", "quad"]);
        }
        cmd.args(["-i", "pipe:0", "-map", source]);
        if options.separate_tracks() {
            cmd.args([
                "-map",
                source,
                "-filter:a:0",
                "pan=stereo|c0=c0|c1=c1",
                "-filter:a:1",
                "pan=stereo|c0=c2|c1=c3",
                "-metadata:s:a:0",
                if options.window_only {
                    "title=Game"
                } else {
                    "title=System"
                },
                "-metadata:s:a:1",
                "title=Microphone",
                "-disposition:a:0",
                "default",
                "-disposition:a:1",
                "0",
            ]);
        }
        cmd.args([
            "-c:a",
            "aac",
            "-b:a",
            "192k",
            "-ar",
            "48000",
            "-ac",
            "2",
            "-shortest",
            "-shortest_buf_duration",
            "0.25",
            "-bf",
            "0",
        ]);
    }
}

struct Com;
impl Com {
    fn init() -> Result<Self> {
        // SAFETY: called on our worker threads, paired with Drop even for S_FALSE.
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok()? };
        Ok(Self)
    }
}
impl Drop for Com {
    fn drop(&mut self) {
        // SAFETY: exactly one successful CoInitializeEx on this thread.
        unsafe {
            CoUninitialize();
        }
    }
}

fn endpoint_id(device: &IMMDevice) -> Result<String> {
    // SAFETY: GetId returns a NUL-terminated string allocated by COM.
    unsafe {
        let id = device.GetId()?;
        let result = id.to_string();
        CoTaskMemFree(Some(id.0.cast()));
        Ok(result?)
    }
}

/// Reads device metadata only. No audio client is activated by the chooser.
pub(crate) fn endpoints() -> Result<Vec<(String, String)>> {
    let _com = Com::init()?;
    // SAFETY: property variants and interfaces are dropped on this worker before COM.
    unsafe {
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let devices = enumerator.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE)?;
        let mut inputs = Vec::new();
        for index in 0..devices.GetCount()? {
            let device = devices.Item(index)?;
            let id = endpoint_id(&device)?;
            let name = device
                .OpenPropertyStore(STGM_READ)
                .and_then(|store| store.GetValue(&PKEY_Device_FriendlyName))
                .map(|value| value.to_string())
                .unwrap_or_default();
            let label = if name.is_empty() {
                format!("Input {}", index + 1)
            } else {
                name
            };
            inputs.push((id, label));
        }
        Ok(inputs)
    }
}

fn select_input(enumerator: &IMMDeviceEnumerator, mic: &Mic) -> Result<IMMDevice> {
    ensure!(mic.enabled, "Microphone is disabled.");
    // SAFETY: the enumerator belongs to this COM thread. Only a current, active
    // capture endpoint may be selected, even if the saved JSON was edited.
    unsafe {
        let Some(saved) = &mic.endpoint else {
            return Ok(enumerator.GetDefaultAudioEndpoint(eCapture, eMultimedia)?);
        };
        let devices = enumerator.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE)?;
        for index in 0..devices.GetCount()? {
            let device = devices.Item(index)?;
            if endpoint_id(&device)? == *saved {
                return Ok(device);
            }
        }
    }
    anyhow::bail!("Selected microphone unavailable. Reconnect it or choose another input.")
}

struct Device {
    capture: IAudioCaptureClient,
    client: IAudioClient,
    format: Format,
    game: Option<Target>,
    _com: Com,
}

impl Device {
    fn open(mic: Option<&Mic>) -> Result<Self> {
        // SAFETY: fresh worker. All WASAPI interfaces are dropped before COM is uninitialized.
        unsafe {
            let com = Com::init()?;
            let enumerator: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let (endpoint, flags) = match mic {
                Some(mic) => (select_input(&enumerator, mic)?, 0),
                None => (
                    enumerator.GetDefaultAudioEndpoint(eRender, eMultimedia)?,
                    AUDCLNT_STREAMFLAGS_LOOPBACK,
                ),
            };
            let client: IAudioClient = endpoint.Activate(CLSCTX_ALL, None)?;
            let mix = client.GetMixFormat()?;
            ensure!(!mix.is_null(), "No shared mix format available.");
            let wave = *mix;
            let (subtype, mask) = if wave.wFormatTag == 0xfffe && wave.cbSize >= 22 {
                let extended = *mix.cast::<WAVEFORMATEXTENSIBLE>();
                (Some(extended.SubFormat), extended.dwChannelMask)
            } else {
                (None, 0)
            };
            let opened =
                client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 2_000_000, 0, mix, None);
            CoTaskMemFree(Some(mix.cast()));
            opened?;
            let mut format = Format::from_mix(wave, subtype)?;
            if mask.count_ones() == u32::from(format.channels) {
                format.channel_mask = mask;
            }
            let capture = client.GetService::<IAudioCaptureClient>()?;
            Ok(Self {
                capture,
                client,
                format,
                game: None,
                _com: com,
            })
        }
    }

    fn drain(&self, output: &mut Vec<u8>) -> Result<()> {
        if let Some(target) = &self.game {
            ensure!(!target.closed(), "The selected game window closed.");
        }
        // SAFETY: the buffer belongs to this shared stream until ReleaseBuffer.
        // Copy it before any potentially blocking pipe write.
        unsafe {
            while self.capture.GetNextPacketSize()? != 0 {
                let (mut data, mut frames, mut flags) = (std::ptr::null_mut(), 0, 0);
                self.capture
                    .GetBuffer(&mut data, &mut frames, &mut flags, None, None)?;
                if frames == 0 {
                    break;
                }
                let bytes = frames as usize * self.format.frame;
                if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || data.is_null() {
                    output.resize(output.len() + bytes, 0);
                } else {
                    output.extend_from_slice(std::slice::from_raw_parts(data, bytes));
                }
                self.capture.ReleaseBuffer(frames)?;
            }
        }
        Ok(())
    }
}

// Fill long gaps when Windows emits no packets (e.g. a paused game). Keep a
// small jitter allowance so polling delay does not cut off real samples.
fn align(written: usize, target: usize, received: usize, rate: usize) -> (usize, usize) {
    let due = target.saturating_sub(written);
    let slack = rate / 25;
    let padding = if received == 0 {
        due.saturating_sub(slack)
    } else if due > received + slack {
        due - received
    } else {
        0
    };
    let skip = received.saturating_sub(due + slack);
    (padding.min(rate / 4), skip)
}

/// The test source has no native handles, including when a specific mic is set.
struct Input {
    device: Option<Device>,
    format: Format,
    data: Vec<u8>,
    live: bool,
    #[cfg(test)]
    generated: usize,
}

impl Input {
    fn mic_live(&self, settings: &Settings) -> bool {
        settings
            .mic
            .live(settings.muted.load(Ordering::SeqCst), |key| {
                // SAFETY: only the opted-in hold key is queried while capturing.
                // Ignore the latched low bit. No hooks, key history or global shortcut.
                self.device.is_some() && unsafe { GetAsyncKeyState(i32::from(key)) < 0 }
            })
    }

    fn open(source: Source, endpoint: Endpoint<'_>) -> Result<Self> {
        let (device, format) = match source {
            Source::Primary => {
                let device = match endpoint {
                    Endpoint::Microphone(mic) => Device::open(Some(mic)).context(
                        "Cannot open the microphone. Check Windows microphone access or disable it in Capture."
                    )?,
                    Endpoint::System => Device::open(None).context(
                        "Cannot open the default Windows playback device. Check the output or turn off system audio."
                    )?,
                    Endpoint::Game(target) => game::open(target.clone()).context(
                        "Cannot capture game audio. Other apps will stay excluded."
                    )?,
                };
                let format = device.format;
                (Some(device), format)
            }
            #[cfg(test)]
            Source::Pattern => {
                let channels = if matches!(endpoint, Endpoint::Microphone(_)) {
                    1
                } else {
                    2
                };
                (
                    None,
                    Format {
                        name: "s16le",
                        rate: 48000,
                        channels,
                        channel_mask: if channels == 1 { 4 } else { 3 },
                        frame: usize::from(channels) * 2,
                    },
                )
            }
        };
        Ok(Self {
            device,
            format,
            data: Vec::new(),
            live: false,
            #[cfg(test)]
            generated: 0,
        })
    }

    fn set_live(&mut self, live: bool) -> Result<()> {
        if self.live == live {
            return Ok(());
        }
        if let Some(device) = &self.device {
            if live && let Some(target) = &device.game {
                target.check()?;
            }
            // SAFETY: only this worker controls the stream, and drain has released
            // every packet. Reset discards unread samples before a later unmute.
            unsafe {
                if live {
                    device.client.Start()?;
                } else {
                    device.client.Stop()?;
                    device.client.Reset()?;
                }
            }
        }
        self.data.clear();
        self.live = live;
        Ok(())
    }

    fn read(&mut self, _target: usize) -> Result<()> {
        self.data.clear();
        if self.live
            && let Some(device) = &self.device
        {
            device.drain(&mut self.data)?;
        }
        #[cfg(test)]
        if self.device.is_none() {
            if self.live {
                let half_period = if self.format.channels == 1 { 32 } else { 48 };
                for i in self.generated.._target {
                    let sample = if (i / half_period).is_multiple_of(2) {
                        4096i16
                    } else {
                        -4096i16
                    };
                    for _ in 0..self.format.channels {
                        self.data.extend_from_slice(&sample.to_le_bytes());
                    }
                }
            }
            self.generated = _target;
        }
        Ok(())
    }
}

enum Endpoint<'a> {
    Microphone(&'a Mic),
    System,
    Game(&'a Target),
}

// The two playback switches are independent preferences. A stale desktop
// switch must never route whole-system sound into a window capture.
enum Playback {
    Off,
    System,
    Game(Target),
}

impl Playback {
    fn selected(options: &Options) -> Result<Self> {
        if !options.playback() {
            Ok(Self::Off)
        } else if options.window_only {
            let target = options
                .window
                .as_ref()
                .context("Choose a window for game audio.")?;
            target.check()?;
            Ok(Self::Game(target.clone()))
        } else {
            Ok(Self::System)
        }
    }

    fn open(&self, source: Source) -> Result<Option<Input>> {
        let endpoint = match self {
            Self::Off => return Ok(None),
            Self::System => Endpoint::System,
            Self::Game(target) => Endpoint::Game(target),
        };
        Input::open(source, endpoint).map(Some)
    }
}

struct Settings {
    playback: Playback,
    system_gain: u16,
    mic: Mic,
    separate_tracks: bool,
    muted: Arc<AtomicBool>,
}

fn pump(
    source: Source,
    settings: Settings,
    ready: mpsc::SyncSender<Format>,
    pipe: mpsc::Receiver<ChildStdin>,
    stop: Arc<AtomicBool>,
) -> Result<()> {
    let mut system = settings.playback.open(source)?;
    let mut voice = settings
        .mic
        .enabled
        .then(|| Input::open(source, Endpoint::Microphone(&settings.mic)))
        .transpose()?;
    let mix = voice.is_some() || settings.system_gain != 100;
    let format = if settings.separate_tracks {
        mixer::QUAD
    } else if mix {
        mixer::FORMAT
    } else {
        system.as_ref().context("No audio source selected")?.format
    };
    if ready.send(format).is_err() {
        return Ok(());
    }
    let Ok(mut pipe) = pipe.recv() else {
        return Ok(());
    };
    if let Some(input) = &mut system {
        input
            .set_live(true)
            .context("Cannot start Windows playback capture")?;
    }
    if let Some(input) = &mut voice {
        input
            .set_live(input.mic_live(&settings))
            .context("Cannot start microphone capture")?;
    }
    if mix {
        mixer::run(&mut pipe, system.as_mut(), voice.as_mut(), &settings, &stop)?;
    } else if let Some(input) = &mut system {
        playback(&mut pipe, input, &stop)?;
    }
    // Closing the PCM pipe makes FFmpeg finalize both tracks via -shortest.
    drop(pipe);
    Ok(())
}

// Retain native PCM for playback alone at unity gain. FFmpeg handles all
// resampling and channel conversion on this path.
fn playback(pipe: &mut ChildStdin, input: &mut Input, stop: &AtomicBool) -> Result<()> {
    let format = input.format;
    let start = Instant::now();
    let mut written = 0;
    let rate = format.rate as usize;
    let zeros = vec![0; rate / 4 * format.frame];
    while !stop.load(Ordering::Acquire) {
        thread::sleep(Duration::from_millis(6));
        let target = (start.elapsed().as_secs_f64() * f64::from(format.rate)) as usize;
        input.read(target)?;
        let received = input.data.len() / format.frame;
        let (pad, skip) = align(written, target, received, rate);
        pipe.write_all(&zeros[..pad * format.frame])?;
        pipe.write_all(&input.data[skip * format.frame..])?;
        written += pad + received - skip;
    }
    Ok(())
}

impl Drop for Input {
    fn drop(&mut self) {
        if self.live
            && let Some(device) = &self.device
        {
            // SAFETY: paired with Start on this worker, including on pipe failure.
            unsafe {
                let _ = device.client.Stop();
            }
        }
    }
}

pub(super) struct Audio {
    pub format: Format,
    pipe: Option<mpsc::Sender<ChildStdin>>,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<Result<()>>>,
}

impl Audio {
    pub fn prepare(source: Source, options: &Options, muted: Arc<AtomicBool>) -> Result<Self> {
        let settings = Settings {
            playback: Playback::selected(options)?,
            system_gain: options.system_gain,
            mic: options.mic.clone(),
            separate_tracks: options.separate_tracks(),
            muted,
        };
        let (ready, format) = mpsc::sync_channel(1);
        let (pipe, input) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let worker = thread::Builder::new()
            .name("capture-audio".into())
            .spawn(move || pump(source, settings, ready, input, flag))?;
        let Ok(format) = format.recv() else {
            worker
                .join()
                .map_err(|_| anyhow::anyhow!("Audio initialization failed."))??;
            anyhow::bail!("Audio initialization failed.");
        };
        Ok(Self {
            format,
            pipe: Some(pipe),
            stop,
            worker: Some(worker),
        })
    }

    pub fn connect(&mut self, input: ChildStdin) -> Result<()> {
        self.pipe
            .take()
            .context("Audio input already connected")?
            .send(input)
            .map_err(|_| anyhow::anyhow!("Cannot start the audio stream."))
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::Release);
    }

    pub fn failure(&mut self) -> Option<String> {
        if !self.worker.as_ref()?.is_finished() {
            return None;
        }
        let message = match self.worker.take()?.join() {
            Ok(Err(e)) => format!("{e:#}"),
            _ => "Audio stream ended unexpectedly.".into(),
        };
        Some(format!("Audio stopped. {message}"))
    }
}

impl Drop for Audio {
    fn drop(&mut self) {
        self.stop();
        self.pipe.take();
        // The capture process is scoped inside this worker's lifetime. On any
        // error its pipe is closed first, unblocking a pending PCM write.
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn push_to_talk_only_queries_the_chosen_key_while_enabled_and_unmuted() {
        let mut mic = Mic {
            activation: Activation::Mouse4,
            ..Mic::default()
        };
        assert!(!mic.live(false, |_| panic!("disabled mic queried a key")));
        mic.enabled = true;
        for (choice, expected, name) in [
            (Activation::Mouse4, VK_XBUTTON1, "Mouse 4"),
            (Activation::Mouse5, VK_XBUTTON2, "Mouse 5"),
            (Activation::RightCtrl, VK_RCONTROL, "Right Ctrl"),
            (Activation::RightShift, VK_RSHIFT, "Right Shift"),
        ] {
            mic.activation = choice;
            assert_eq!(mic.hold_key(), Some(name));
            assert!(mic.push_to_talk());
            assert!(!mic.live(false, |_| false));
            assert!(mic.live(false, |key| key == expected));
            assert!(!mic.live(true, |_| panic!("muted mic queried a key")));
        }
        mic.activation = Activation::Always;
        assert!(!mic.push_to_talk());
        assert!(mic.live(false, |_| panic!("always-on mic queried a key")));
        assert!(!mic.live(true, |_| true));
    }

    #[test]
    fn old_capture_settings_never_opt_into_the_microphone() {
        let options: Options = serde_json::from_str(r#"{"system_audio":true}"#).unwrap();
        assert!(!options.game_audio);
        assert!(!options.mic.enabled);
        assert_eq!(options.system_gain, 100);
        assert_eq!(options.mic.gain, 100);
        assert_eq!(options.mic.endpoint, None);
        assert!(!options.mic.push_to_talk());
        let mic: Mic = serde_json::from_str(r#"{"gain":150,"endpoint":"abc"}"#).unwrap();
        assert!(!mic.enabled);
    }

    #[test]
    fn playback_consent_never_carries_between_window_and_desktop() -> Result<()> {
        for system_audio in [true, false] {
            for game_audio in [true, false] {
                let mut options = Options {
                    system_audio,
                    game_audio,
                    ..Options::default()
                };
                let route = Playback::selected(&options)?;
                assert_eq!(matches!(route, Playback::System), system_audio);
                assert_eq!(matches!(route, Playback::Off), !system_audio);
                options.window_only = true;
                let route = Playback::selected(&options);
                if game_audio {
                    // Without a pinned window the game route must fail, even
                    // if a default system endpoint is enabled and available.
                    assert!(route.is_err());
                } else {
                    assert!(matches!(route?, Playback::Off));
                }
            }
        }
        Ok(())
    }

    #[test]
    fn synthetic_mic_never_opens_a_device_and_discards_muted_time() -> Result<()> {
        let mic = Mic {
            enabled: true,
            endpoint: Some("no-such-device".into()),
            ..Default::default()
        };
        let mut input = Input::open(Source::Pattern, Endpoint::Microphone(&mic))?;
        assert!(input.device.is_none());
        input.set_live(true)?;
        input.read(100)?;
        assert_eq!(input.data.len(), 200);
        input.set_live(false)?;
        input.read(400)?;
        assert!(input.data.is_empty());
        input.set_live(true)?;
        input.read(405)?;
        assert_eq!(input.data.len(), 10);
        Ok(())
    }

    #[test]
    fn silence_and_drift_are_bounded() {
        assert_eq!(align(0, 48000, 0, 48000), (12000, 0));
        assert_eq!(align(0, 480, 480, 48000), (0, 0));
        assert_eq!(align(0, 4800, 480, 48000), (4320, 0));
        assert_eq!(align(10000, 8000, 480, 48000), (0, 0));
        assert_eq!(align(10000, 10000, 2400, 48000), (0, 480));
    }
    #[test]
    fn default_windows_mix_and_unsupported_formats() {
        let mix = WAVEFORMATEX {
            wFormatTag: 0xfffe,
            nChannels: 2,
            nSamplesPerSec: 48000,
            nBlockAlign: 8,
            wBitsPerSample: 32,
            cbSize: 22,
            ..Default::default()
        };
        assert_eq!(
            Format::from_mix(
                mix,
                Some(GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71))
            )
            .unwrap()
            .name,
            "f32le"
        );
        assert!(Format::from_mix(mix, None).is_err());
    }
}
