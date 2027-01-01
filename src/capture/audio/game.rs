//! Windows process loopback. Always request INCLUDE_TARGET_PROCESS_TREE on
//! the virtual loopback device. No default render endpoint is opened here.
//! https://learn.microsoft.com/samples/microsoft/windows-classic-samples/applicationloopbackaudio-sample/
use super::*;
use std::mem::ManuallyDrop;
use windows::{
    Win32::System::{
        Com::{BLOB, StructuredStorage::PROPVARIANT},
        Variant::VT_BLOB,
    },
    core::{HRESULT, Interface, Ref, implement},
};

// Windows invokes this agile completion object on a separate MTA thread. Only
// signal completion. The initiating MTA worker owns and releases every client.
#[implement(IActivateAudioInterfaceCompletionHandler)]
struct Completion {
    ready: mpsc::Sender<()>,
    // Retain the activation blob through the callback even if we time out.
    _params: Arc<AUDIOCLIENT_ACTIVATION_PARAMS>,
}

impl IActivateAudioInterfaceCompletionHandler_Impl for Completion_Impl {
    fn ActivateCompleted(
        &self,
        _: Ref<IActivateAudioInterfaceAsyncOperation>,
    ) -> windows::core::Result<()> {
        let _ = self.ready.send(());
        Ok(())
    }
}

fn parameters(pid: u32) -> Result<AUDIOCLIENT_ACTIVATION_PARAMS> {
    ensure!(
        pid != 0 && pid != std::process::id(),
        "Choose a game window first."
    );
    Ok(AUDIOCLIENT_ACTIVATION_PARAMS {
        ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
        Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
            ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
                TargetProcessId: pid,
                ProcessLoopbackMode: PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE,
            },
        },
    })
}

fn activate(pid: u32) -> Result<IAudioClient> {
    let params = Arc::new(parameters(pid)?);
    let (ready, signal) = mpsc::channel();
    let handler: IActivateAudioInterfaceCompletionHandler = Completion {
        ready,
        _params: params.clone(),
    }
    .into();
    // The variant borrows our input blob; PropVariantClear would try to free
    // this borrowed pointer. Its only allocation belongs to the Arc above.
    let mut variant = ManuallyDrop::new(PROPVARIANT::default());
    // SAFETY: set the variant discriminator and matching union field. Windows
    // accepts the variant as input only and holds the callback until completion.
    let operation = unsafe {
        let value = &mut *variant.Anonymous.Anonymous;
        value.vt = VT_BLOB;
        value.Anonymous.blob = BLOB {
            cbSize: size_of::<AUDIOCLIENT_ACTIVATION_PARAMS>() as u32,
            pBlobData: Arc::as_ptr(&params).cast_mut().cast(),
        };
        ActivateAudioInterfaceAsync(
            VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
            &IAudioClient::IID,
            Some(&*variant),
            &handler,
        )?
    };
    signal
        .recv_timeout(Duration::from_secs(5))
        .context("Windows did not finish starting game audio.")?;
    let mut result = HRESULT::default();
    let mut interface = None;
    // SAFETY: the completion handler has been called. Both outputs are live
    // local storage on the worker that initiated the asynchronous operation.
    unsafe { operation.GetActivateResult(&mut result, &mut interface)? };
    result.ok()?;
    Ok(interface
        .context("Windows returned no game audio interface.")?
        .cast()?)
}

// Unlike a physical endpoint, the virtual client need not implement
// GetMixFormat. Request a known stereo layout with Windows PCM conversion.
const PCM: WAVEFORMATEX = WAVEFORMATEX {
    wFormatTag: WAVE_FORMAT_PCM as u16,
    nChannels: 2,
    nSamplesPerSec: 48_000,
    nAvgBytesPerSec: 48_000 * 4,
    nBlockAlign: 4,
    wBitsPerSample: 16,
    cbSize: 0,
};

pub(super) fn open(target: Target) -> Result<Device> {
    target.check()?;
    let com = Com::init()?;
    let client = activate(target.pid()).context(
        "Game audio needs Windows build 20348 or later. Turn off game audio to continue without it."
    )?;
    target.check()?;
    // SAFETY: this worker owns the client. Use a timer-driven shared stream
    // with the same 200 ms buffer request as regular playback and microphone.
    let capture = unsafe {
        client.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            AUDCLNT_STREAMFLAGS_LOOPBACK | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
            2_000_000,
            0,
            &PCM,
            None,
        )?;
        client.GetService::<IAudioCaptureClient>()?
    };
    Ok(Device {
        capture,
        client,
        format: Format::from_mix(PCM, None)?,
        game: Some(target),
        _com: com,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "Activates Windows process loopback only for a dedicated silent test child"]
    fn dedicated_silent_child() -> Result<()> {
        let (target, mut child) = Target::silent_test_child()?;
        assert_eq!(target.pid(), child.id());
        assert_ne!(target.pid(), std::process::id());
        // The Game endpoint goes straight to game::open. No synthetic audio,
        // microphone, playback endpoint, encoder or video stream is involved.
        let mut input = Input::open(Source::Primary, Endpoint::Game(&target))?;
        let bound = input
            .device
            .as_ref()
            .and_then(|device| device.game.as_ref());
        assert_eq!(bound.map(Target::pid), Some(child.id()));
        assert_eq!(input.format.name, "s16le");
        input.set_live(true).context("Start process loopback")?;
        let mut bytes = 0;
        let mut peak = 0;
        for _ in 0..20 {
            thread::sleep(Duration::from_millis(10));
            target.check()?;
            input.read(0).context("Read process loopback")?;
            // Windows can also deliver no packets while a process is silent.
            assert!(input.data.len().is_multiple_of(input.format.frame));
            for &sample in input.data.as_chunks::<2>().0 {
                peak = peak.max(i16::from_le_bytes(sample).unsigned_abs());
            }
            bytes += input.data.len();
        }
        input
            .set_live(false)
            .context("Stop and reset process loopback")?;
        assert!(child.try_wait()?.is_none());
        assert!(child.wait()?.success());
        assert!(target.check().is_err());
        assert!(input.set_live(true).is_err());
        eprintln!(
            "Read {bytes} PCM bytes across 20 polls, peak {peak}/32768. Closed child rejected."
        );
        // Windows PCM conversion can dither digital silence by one 16-bit step.
        assert!(peak <= 1, "Expected silence within one quantization step.");
        Ok(())
    }

    #[test]
    fn virtual_playback_always_includes_only_the_selected_process_tree() -> Result<()> {
        assert!(parameters(0).is_err());
        assert!(parameters(std::process::id()).is_err());
        let params = parameters(13579)?;
        assert_eq!(
            params.ActivationType,
            AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK
        );
        // SAFETY: parameters constructs exactly this union variant.
        let playback = unsafe { params.Anonymous.ProcessLoopbackParams };
        assert_eq!(playback.TargetProcessId, 13579);
        assert_eq!(
            playback.ProcessLoopbackMode,
            PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE
        );
        let format = Format::from_mix(PCM, None)?;
        assert_eq!(
            (format.name, format.rate, format.channels, format.frame),
            ("s16le", 48000, 2, 4)
        );
        Ok(())
    }

    #[test]
    fn completion_is_safe_after_worker_timeout() -> Result<()> {
        let (ready, receiver) = mpsc::channel();
        let params = Arc::new(parameters(13579)?);
        let handler: IActivateAudioInterfaceCompletionHandler = Completion {
            ready,
            _params: params.clone(),
        }
        .into();
        // SAFETY: this is our in-process mock. The callback ignores the
        // operation and returns success even after the receiver goes away.
        unsafe { handler.ActivateCompleted(None)? };
        receiver.try_recv()?;
        drop(receiver);
        // SAFETY: same no-device callback.
        unsafe { handler.ActivateCompleted(None)? };
        assert_eq!(Arc::strong_count(&params), 2);
        drop(handler);
        assert_eq!(Arc::strong_count(&params), 1);
        Ok(())
    }
}
