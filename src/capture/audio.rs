//! Opt-in WASAPI streams. A single worker owns COM and feeds the encoder
//! native playback PCM, or a stereo mix with per-source gain.
mod focus;
mod game;
mod mixer;
use super::{Event, Options, Process, Source, window::Target, window_feed::Pipe};
use anyhow::{Context, Result, ensure};
pub(crate) use focus::keys_hidden;
use serde::{Deserialize, Serialize};
use std::{
    io::Write,
    os::windows::io::OwnedHandle,
    process::{ChildStdin, Command},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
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

/// How often to look for a new default device or a reconnected one.
const RECHECK: Duration = Duration::from_secs(1);
const FLOAT: GUID = GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71);
const INTEGER: GUID = GUID::from_u128(0x00000001_0000_0010_8000_00aa00389b71);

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
            (0xfffe, Some(FLOAT)) => 3,
            (0xfffe, Some(INTEGER)) => 1,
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

    /// The same layout for a replacement device, which Windows converts to it.
    fn wave(self) -> WAVEFORMATEXTENSIBLE {
        let bits = (self.frame / usize::from(self.channels) * 8) as u16;
        WAVEFORMATEXTENSIBLE {
            Format: WAVEFORMATEX {
                wFormatTag: 0xfffe,
                nChannels: self.channels,
                nSamplesPerSec: self.rate,
                nAvgBytesPerSec: self.rate * self.frame as u32,
                nBlockAlign: self.frame as u16,
                wBitsPerSample: bits,
                cbSize: 22,
            },
            Samples: WAVEFORMATEXTENSIBLE_0 {
                wValidBitsPerSample: bits,
            },
            dwChannelMask: self.channel_mask,
            SubFormat: if self.name == "f32le" { FLOAT } else { INTEGER },
        }
    }

    fn add_input(self, cmd: &mut Command, first_input: bool, options: &Options, path: &str) {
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
        if self.channels == 4 && self.channel_mask == 0x33 {
            // FFmpeg takes four channels for a layout with centre speakers. This
            // is quadraphonic output, or two stereo pairs sharing one pipe and clock.
            cmd.args(["-channel_layout", "quad"]);
        }
        cmd.args(["-i", path, "-map", source]);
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

/// The endpoint behind an input. Keeps it on the default device and brings it
/// back after a disconnect. A specific microphone is never swapped for another.
struct Route {
    enumerator: IMMDeviceEnumerator,
    mic: Option<Mic>,
    id: String,
    checked: Instant,
    missing: bool,
    _com: Com,
}

impl Route {
    fn open(mic: Option<&Mic>) -> Result<(Self, Device)> {
        let com = Com::init()?;
        // SAFETY: fresh worker. The enumerator is dropped before COM is uninitialized.
        let enumerator = unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)? };
        let mut route = Self {
            enumerator,
            mic: mic.cloned(),
            id: String::new(),
            checked: Instant::now(),
            missing: false,
            _com: com,
        };
        let (endpoint, id) = route.find()?;
        let device = Device::open(&endpoint, mic.is_none(), None)?;
        route.id = id;
        Ok((route, device))
    }

    fn find(&self) -> Result<(IMMDevice, String)> {
        let endpoint = match &self.mic {
            Some(mic) => select_input(&self.enumerator, mic)?,
            // SAFETY: the enumerator belongs to this COM thread.
            None => unsafe {
                self.enumerator
                    .GetDefaultAudioEndpoint(eRender, eMultimedia)?
            },
        };
        let id = endpoint_id(&endpoint)?;
        Ok((endpoint, id))
    }

    fn fixed(&self) -> bool {
        self.mic.as_ref().is_some_and(|mic| mic.endpoint.is_some())
    }

    fn warning(&self) -> &'static str {
        if self.mic.is_some() {
            "The microphone is unavailable. Capture continues without it until it is back."
        } else {
            "The playback device is unavailable. Capture continues without system audio until one is back."
        }
    }
}

// A device was unplugged, reconfigured or lost with the Windows audio service.
fn device_lost(error: &anyhow::Error) -> bool {
    error
        .downcast_ref::<windows::core::Error>()
        .is_some_and(|e| {
            [
                AUDCLNT_E_DEVICE_INVALIDATED,
                AUDCLNT_E_RESOURCES_INVALIDATED,
                AUDCLNT_E_SERVICE_NOT_RUNNING,
            ]
            .contains(&e.code())
        })
}

struct Device {
    capture: IAudioCaptureClient,
    client: IAudioClient,
    format: Format,
    game: Option<Target>,
    _com: Com,
}

impl Device {
    /// The encoder's input format is fixed once capture starts, so a replacement
    /// device must deliver `format` instead of its own mix format.
    fn open(endpoint: &IMMDevice, loopback: bool, format: Option<Format>) -> Result<Self> {
        let flags = if loopback {
            AUDCLNT_STREAMFLAGS_LOOPBACK
        } else {
            0
        };
        // SAFETY: fresh worker. All WASAPI interfaces are dropped before COM is uninitialized.
        unsafe {
            let com = Com::init()?;
            let client: IAudioClient = endpoint.Activate(CLSCTX_ALL, None)?;
            if let Some(format) = format {
                let wave = format.wave();
                client.Initialize(
                    AUDCLNT_SHAREMODE_SHARED,
                    flags
                        | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
                        | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
                    2_000_000,
                    0,
                    (&raw const wave).cast(),
                    None,
                )?;
                return Ok(Self {
                    capture: client.GetService()?,
                    client,
                    format,
                    game: None,
                    _com: com,
                });
            }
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

// Fill long gaps when Windows emits no packets (e.g. a paused game) and drop
// what a fast device clock sends ahead of time. Keep a small jitter allowance
// so polling delay does not cut off real samples.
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
    let ahead = (written + received).saturating_sub(target + slack);
    (padding.min(rate / 4), ahead.min(received))
}

/// The test source has no native handles, including when a specific mic is set.
struct Input {
    device: Option<Device>,
    route: Option<Route>,
    format: Format,
    data: Vec<u8>,
    live: bool,
    warning: Option<&'static str>,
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
        let (route, device, format) = match source {
            Source::Primary => {
                let followed = |(route, device)| (Some(route), device);
                let (route, device) = match endpoint {
                    Endpoint::Microphone(mic) => Route::open(Some(mic)).map(followed).context(
                        "Cannot open the microphone. Check Windows microphone access or disable it in Capture."
                    )?,
                    Endpoint::System => Route::open(None).map(followed).context(
                        "Cannot open the default Windows playback device. Check the output or turn off system audio."
                    )?,
                    Endpoint::Game(target) => (None, game::open(target.clone()).context(
                        "Cannot capture game audio. Other apps will stay excluded."
                    )?),
                };
                let format = device.format;
                (route, Some(device), format)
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
            route,
            format,
            data: Vec::new(),
            live: false,
            warning: None,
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
            let switched = unsafe {
                if live {
                    device.client.Start()
                } else {
                    device.client.Stop().and_then(|()| device.client.Reset())
                }
            };
            if let Err(error) = switched {
                self.lost(error.into())?;
            }
        }
        self.data.clear();
        self.live = live;
        Ok(())
    }

    /// Carry on in silence after losing a device that follow can bring back.
    fn lost(&mut self, error: anyhow::Error) -> Result<()> {
        match &mut self.route {
            Some(route) if device_lost(&error) => {
                // Give Windows time to choose another default device.
                route.checked = Instant::now();
                self.device = None;
                Ok(())
            }
            _ => Err(error),
        }
    }

    fn follow(&mut self) {
        let Some(route) = &mut self.route else {
            return;
        };
        if route.checked.elapsed() < RECHECK || (self.device.is_some() && route.fixed()) {
            return;
        }
        route.checked = Instant::now();
        let current = self.device.is_some().then_some(&route.id);
        let replacement = route.find().and_then(|(endpoint, id)| {
            if current == Some(&id) {
                return Ok(None);
            }
            let device = Device::open(&endpoint, route.mic.is_none(), Some(self.format))?;
            if self.live {
                // SAFETY: only this worker controls the new stream.
                unsafe { device.client.Start()? };
            }
            Ok(Some((device, id)))
        });
        match replacement {
            Ok(replaced) => {
                route.missing = false;
                if let Some((device, id)) = replaced {
                    route.id = id;
                    self.device = Some(device);
                }
            }
            Err(_) if !route.missing => {
                // The old default may still be connected. Do not keep taking
                // sound from it when Windows selects a different device.
                self.device = None;
                route.missing = true;
                self.warning = Some(route.warning());
            }
            Err(_) => {}
        }
    }

    fn read(&mut self, _target: usize) -> Result<()> {
        self.data.clear();
        self.follow();
        if self.live
            && let Some(device) = &self.device
            && let Err(error) = device.drain(&mut self.data)
        {
            self.lost(error)?;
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
    events: mpsc::Sender<Event>,
}

impl Settings {
    fn report(&self, input: &mut Input) {
        if let Some(warning) = input.warning.take() {
            let _ = self.events.send(Event::AudioWarning(warning.into()));
        }
    }
}

/// How PCM reaches FFmpeg, and when sample zero is.
enum Link {
    /// The encoder's stdin. Silence fills the time since the given start.
    Stdin(ChildStdin, Instant),
    /// Starts when a process in the encoder's job opens the stream.
    Stream(Pipe, OwnedHandle),
}

fn pump(
    source: Source,
    settings: Settings,
    ready: mpsc::SyncSender<Format>,
    link: mpsc::Receiver<Link>,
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
    let Ok(link) = link.recv() else {
        return Ok(());
    };
    let (mut pipe, start): (Box<dyn Write>, _) = match link {
        Link::Stdin(pipe, start) => (Box::new(pipe), start),
        Link::Stream(pipe, encoder) => {
            while !pipe.accept(&encoder)? {
                if stop.load(Ordering::Acquire) {
                    return Ok(());
                }
                thread::sleep(Duration::from_millis(1));
            }
            // The job ends the encoder only once every handle is closed, and a
            // blocked write below waits for that end.
            drop(encoder);
            (Box::new(pipe.into_file()), Instant::now())
        }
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
        mixer::run(
            &mut pipe,
            start,
            system.as_mut(),
            voice.as_mut(),
            &settings,
            &stop,
        )?;
    } else if let Some(input) = &mut system {
        playback(&mut pipe, start, input, &settings, &stop)?;
    }
    // Closing the PCM pipe makes FFmpeg finalize both tracks via -shortest.
    drop(pipe);
    Ok(())
}

// Retain native PCM for playback alone at unity gain. FFmpeg handles all
// resampling and channel conversion on this path.
fn playback(
    pipe: &mut impl Write,
    start: Instant,
    input: &mut Input,
    settings: &Settings,
    stop: &AtomicBool,
) -> Result<()> {
    let format = input.format;
    let mut written = 0;
    let rate = format.rate as usize;
    let zeros = vec![0; rate / 4 * format.frame];
    while !stop.load(Ordering::Acquire) {
        thread::sleep(Duration::from_millis(6));
        let target = (start.elapsed().as_secs_f64() * f64::from(format.rate)) as usize;
        input.read(target)?;
        settings.report(input);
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

// RTCTIME is the clock time in microseconds. Hold the first frame back by the
// time since `origin`, and shift every later frame by the same amount.
fn delay_filter(origin: u128) -> String {
    format!("setpts='PTS+if(eq(N,0),st(0,round((RTCTIME-{origin})/(TB*1000000))),ld(0))'")
}

pub(super) struct Audio {
    format: Format,
    origin: Option<Instant>,
    stream: Option<Pipe>,
    link: Option<mpsc::Sender<Link>>,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<Result<()>>>,
}

impl Audio {
    pub fn prepare(
        source: Source,
        options: &Options,
        muted: Arc<AtomicBool>,
        events: mpsc::Sender<Event>,
    ) -> Result<Self> {
        let settings = Settings {
            playback: Playback::selected(options)?,
            system_gain: options.system_gain,
            mic: options.mic.clone(),
            separate_tracks: options.separate_tracks(),
            muted,
            events,
        };
        let (ready, format) = mpsc::sync_channel(1);
        let (link, input) = mpsc::channel();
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
            origin: None,
            stream: None,
            link: Some(link),
            stop,
            worker: Some(worker),
        })
    }

    /// For a capture graph, which FFmpeg starts only after opening its inputs.
    /// Starts the audio clock now and returns a filter that delays the video by
    /// the time FFmpeg takes to grab its first frame.
    pub fn start_before_video(&mut self) -> Result<String> {
        let origin = SystemTime::now().duration_since(UNIX_EPOCH)?.as_micros();
        self.origin = Some(Instant::now());
        Ok(delay_filter(origin))
    }

    pub fn add_input(
        &mut self,
        cmd: &mut Command,
        first_input: bool,
        options: &Options,
    ) -> Result<()> {
        if first_input || options.window_only {
            self.format.add_input(cmd, first_input, options, "pipe:0");
        } else {
            // FFmpeg starts grabbing the display while opening its first input.
            // A named stream shows when it reaches this one.
            let stream = Pipe::create()?;
            self.format
                .add_input(cmd, first_input, options, &stream.path);
            self.stream = Some(stream);
        }
        Ok(())
    }

    pub fn connect(&mut self, encoder: &mut Process) -> Result<()> {
        let link = match self.stream.take() {
            Some(stream) => Link::Stream(stream, encoder.job.try_clone()?),
            None => Link::Stdin(
                encoder
                    .process
                    .stdin
                    .take()
                    .context("Missing FFmpeg audio input")?,
                self.origin.unwrap_or_else(Instant::now),
            ),
        };
        self.link
            .take()
            .context("Audio input already connected")?
            .send(link)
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
        self.link.take();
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
        assert_eq!(align(10000, 8000, 480, 48000), (0, 480));
        assert_eq!(align(10000, 10000, 2400, 48000), (0, 480));
        // A device clock that is 1% fast must not build up a lead.
        let (mut written, mut target) = (0, 0);
        for _ in 0..10_000 {
            target += 480;
            let (pad, skip) = align(written, target, 485, 48000);
            written += pad + 485 - skip;
            assert!(pad == 0 && written <= target + 1920);
        }
    }

    fn input_args(format: Format, options: &Options) -> Vec<String> {
        let mut cmd = Command::new("test");
        format.add_input(&mut cmd, true, options, "pipe:0");
        cmd.get_args()
            .map(|a| a.to_str().unwrap().to_owned())
            .collect()
    }

    #[test]
    fn four_channels_are_labelled_only_when_they_are_quadraphonic() {
        let quad = ["-channel_layout", "quad"];
        let options = Options::default();
        let has_quad = |format| input_args(format, &options).windows(2).any(|a| a == quad);
        assert!(has_quad(mixer::QUAD));
        assert!(!has_quad(mixer::FORMAT));
        assert!(!has_quad(Format {
            channel_mask: 0x107,
            ..mixer::QUAD
        }));
    }

    #[test]
    fn a_replacement_device_keeps_the_original_format() {
        for format in [
            mixer::FORMAT,
            mixer::QUAD,
            Format {
                name: "s24le",
                rate: 44100,
                channels: 1,
                channel_mask: 4,
                frame: 3,
            },
        ] {
            let wave = format.wave();
            let copy = Format::from_mix(wave.Format, Some(wave.SubFormat)).unwrap();
            assert_eq!(
                (copy.name, copy.rate, copy.channels, copy.frame),
                (format.name, format.rate, format.channels, format.frame)
            );
            assert_eq!({ wave.dwChannelMask }, format.channel_mask);
        }
    }

    #[test]
    fn only_lost_devices_are_reopened() {
        let lost = |code| device_lost(&windows::core::Error::from_hresult(code).into());
        assert!(lost(AUDCLNT_E_DEVICE_INVALIDATED));
        assert!(!lost(AUDCLNT_E_UNSUPPORTED_FORMAT));
        assert!(!device_lost(&anyhow::anyhow!(
            "The selected game window closed."
        )));
        // An input without an endpoint to follow still reports the loss.
        let mut input = Input::open(Source::Pattern, Endpoint::System).unwrap();
        let error = windows::core::Error::from_hresult(AUDCLNT_E_DEVICE_INVALIDATED);
        assert!(input.lost(error.into()).is_err());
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
