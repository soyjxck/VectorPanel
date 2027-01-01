//! Play the selected track through the default shared endpoint.
use super::{Decoder, Job};
use anyhow::{Result, ensure};
use windows::Win32::{
    Media::Audio::*,
    System::Com::{
        CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
    },
};

const FRAMES: u32 = 480; // 10 ms at 48 kHz
const STRIDE: usize = 4; // stereo signed 16-bit
struct Com;
impl Drop for Com {
    fn drop(&mut self) {
        // SAFETY: created after a successful CoInitializeEx on this worker.
        unsafe { CoUninitialize() }
    }
}

pub(super) struct Output {
    decoder: Option<Decoder>,
    client: IAudioClient,
    sink: IAudioRenderClient,
    limit: u32,
    queued: bool,
    started: bool,
    _com: Com,
}

impl Output {
    pub(super) fn open(job: Job) -> Result<Self> {
        // SAFETY: each playback worker owns its COM apartment, render client
        // and endpoint. Interfaces drop before the apartment guard.
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
            let com = Com;
            let devices: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let device = devices.GetDefaultAudioEndpoint(eRender, eMultimedia)?;
            let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
            let pcm = WAVEFORMATEX {
                wFormatTag: WAVE_FORMAT_PCM as u16,
                nChannels: 2,
                nSamplesPerSec: 48000,
                nAvgBytesPerSec: 48000 * STRIDE as u32,
                nBlockAlign: STRIDE as u16,
                wBitsPerSample: 16,
                cbSize: 0,
            };
            client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
                800_000,
                0,
                &pcm,
                None,
            )?;
            let limit = client.GetBufferSize()?;
            ensure!(
                limit >= FRAMES,
                "The selected sound device buffer is too small."
            );
            let sink = client.GetService::<IAudioRenderClient>()?;
            let decoder = Decoder::start(job, FRAMES as usize * STRIDE)?;
            Ok(Self {
                decoder: Some(decoder),
                client,
                sink,
                limit,
                queued: false,
                started: false,
                _com: com,
            })
        }
    }

    pub(super) fn ready(&self) -> bool {
        self.queued || self.decoder.is_none()
    }

    pub(super) fn start(&mut self) -> Result<()> {
        if !self.started && self.queued {
            // SAFETY: one Start after the initial audio buffer is primed.
            unsafe { self.client.Start()? };
            self.started = true;
        }
        Ok(())
    }

    pub(super) fn fill(&mut self) -> Result<()> {
        let Some(decoder) = &mut self.decoder else {
            return Ok(());
        };
        // SAFETY: the shared endpoint accepts exactly FRAMES * STRIDE bytes
        // per acquired packet. ReleaseBuffer follows the copy on this thread.
        unsafe {
            while self.client.GetCurrentPadding()? + FRAMES <= self.limit {
                let Some(data) = decoder.next()? else { break };
                if data.is_empty() {
                    self.decoder = None;
                    break;
                }
                ensure!(
                    data.len() == FRAMES as usize * STRIDE,
                    "Invalid playback samples."
                );
                let ptr = self.sink.GetBuffer(FRAMES)?;
                std::ptr::copy_nonoverlapping(data.as_ptr(), ptr, data.len());
                self.sink.ReleaseBuffer(FRAMES, 0)?;
                self.queued = true;
            }
        }
        Ok(())
    }
}

impl Drop for Output {
    fn drop(&mut self) {
        if self.started {
            // SAFETY: client belongs to this playback worker.
            let _ = unsafe { self.client.Stop() };
        }
    }
}
