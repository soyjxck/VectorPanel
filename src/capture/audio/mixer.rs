//! Independent WASAPI clocks can produce different packet sizes and sample
//! rates. Convert both to stereo, then pull equal frame counts by wall time.
use super::*;
use std::collections::VecDeque;

pub(super) const FORMAT: Format = Format {
    name: "f32le",
    rate: 48_000,
    channels: 2,
    channel_mask: 3,
    frame: 8,
};
type Stereo = [f32; 2];
pub(super) const QUAD: Format = Format {
    channels: 4,
    channel_mask: 0x33,
    frame: 16,
    ..FORMAT
};

fn sample(name: &str, bytes: &[u8]) -> f32 {
    match name {
        "s16le" => f32::from(i16::from_le_bytes([bytes[0], bytes[1]])) / 32768.,
        "s24le" => i32::from_le_bytes([0, bytes[0], bytes[1], bytes[2]]) as f32 / 2147483648.,
        "s32le" => i32::from_le_bytes(bytes.try_into().unwrap()) as f32 / 2147483648.,
        "f32le" => {
            let value = f32::from_le_bytes(bytes.try_into().unwrap());
            if value.is_finite() {
                value.clamp(-1., 1.)
            } else {
                0.
            }
        }
        _ => unreachable!("validated WASAPI format"),
    }
}

fn stereo(format: Format, frame: &[u8]) -> Stereo {
    let width = format.frame / usize::from(format.channels);
    let read = |i: usize| sample(format.name, &frame[i * width..(i + 1) * width]);
    if format.channels == 1 {
        return [read(0); 2];
    }
    if format.channel_mask == 3 {
        return [read(0), read(1)];
    }
    // WAVEFORMATEXTENSIBLE interleaves speakers in ascending bit order.
    // Front L/R are direct. Surrounds and center are folded down at -3 dB.
    let mut pair = [0.; 2];
    let mut mask = format.channel_mask;
    for i in 0..usize::from(format.channels) {
        let level = read(i);
        let side = level * std::f32::consts::FRAC_1_SQRT_2;
        match mask.trailing_zeros() {
            0 => pair[0] += level,
            1 => pair[1] += level,
            3 => (), // LFE
            4 | 6 | 9 | 12 | 15 => pair[0] += side,
            5 | 7 | 10 | 14 | 17 => pair[1] += side,
            _ => {
                pair[0] += side;
                pair[1] += side;
            }
        }
        mask &= mask - 1;
    }
    pair
}

#[derive(Default)]
struct Track {
    frames: VecDeque<Stereo>,
    previous: Option<Stereo>,
    sum: Stereo,
    phase: u32,
}

impl Track {
    fn append(&mut self, format: Format, data: &[u8], due: usize) {
        for bytes in data.chunks_exact(format.frame) {
            let current = stereo(format, bytes);
            if format.rate == FORMAT.rate {
                self.frames.push_back(current);
                continue;
            }
            if format.rate > FORMAT.rate {
                // Average over the output interval so high-rate sources are
                // filtered instead of sampling only one frame per interval.
                let weight = FORMAT.rate.min(format.rate - self.phase);
                for (sum, sample) in self.sum.iter_mut().zip(current) {
                    *sum += sample * weight as f32;
                }
                self.phase += weight;
                if self.phase == format.rate {
                    self.frames
                        .push_back(self.sum.map(|x| x / format.rate as f32));
                    self.phase = FORMAT.rate - weight;
                    self.sum = current.map(|x| x * self.phase as f32);
                }
                continue;
            }
            // Keep a rational sample position across packets, including 44.1 kHz.
            let previous = self.previous.replace(current).unwrap_or(current);
            while self.phase < FORMAT.rate {
                let t = self.phase as f32 / FORMAT.rate as f32;
                self.frames.push_back(std::array::from_fn(|i| {
                    previous[i] + (current[i] - previous[i]) * t
                }));
                self.phase += format.rate;
            }
            self.phase -= FORMAT.rate;
        }
        // Retain up to 40 ms of jitter. Drop stale samples after a device stalls
        // rather than allowing either queue to grow over a long replay session.
        let excess = self
            .frames
            .len()
            .saturating_sub(due + FORMAT.rate as usize / 25);
        self.frames.drain(..excess);
    }
}

#[derive(Default)]
struct Mixer {
    separate: bool,
    system: Track,
    voice: Track,
    bytes: Vec<u8>,
}

impl Mixer {
    fn render(&mut self, frames: usize, system_gain: u16, mic_gain: u16, muted: bool) -> &[u8] {
        if muted {
            self.voice = Track::default();
        }
        let playback_level = f32::from(system_gain.min(200)) / 100.;
        let mic_level = f32::from(mic_gain.min(200)) / 100.;
        self.bytes.clear();
        for _ in 0..frames {
            let playback = self.system.frames.pop_front().unwrap_or_default();
            let mic = self.voice.frames.pop_front().unwrap_or_default();
            if self.separate {
                for (pair, gain) in [(playback, playback_level), (mic, mic_level)] {
                    for sample in pair {
                        let value = (sample * gain).clamp(-1., 1.);
                        self.bytes.extend_from_slice(&value.to_le_bytes());
                    }
                }
                continue;
            }
            for i in 0..2 {
                let value = (playback[i] * playback_level + mic[i] * mic_level).clamp(-1., 1.);
                self.bytes.extend_from_slice(&value.to_le_bytes());
            }
        }
        &self.bytes
    }
}

pub(super) fn run(
    pipe: &mut impl Write,
    start: Instant,
    mut system: Option<&mut Input>,
    mut voice: Option<&mut Input>,
    settings: &Settings,
    stop: &AtomicBool,
) -> Result<()> {
    let mut mixer = Mixer {
        separate: settings.separate_tracks,
        ..Default::default()
    };
    let mut written = 0;
    while !stop.load(Ordering::Acquire) {
        thread::sleep(Duration::from_millis(6));
        let target = (start.elapsed().as_secs_f64() * f64::from(FORMAT.rate)) as usize;
        // Allow two typical WASAPI packet periods to absorb polling jitter.
        let due = target
            .saturating_sub(written + FORMAT.rate as usize / 50)
            .min(FORMAT.rate as usize / 4);
        if let Some(input) = system.as_deref_mut() {
            input.read(target).context("Playback capture failed")?;
            settings.report(input);
            mixer.system.append(input.format, &input.data, due);
        }
        let mut muted = false;
        if let Some(input) = voice.as_deref_mut() {
            muted = !input.mic_live(settings);
            input
                .set_live(!muted)
                .context("Cannot change microphone mute state")?;
            input.read(target).context("Microphone capture failed")?;
            settings.report(input);
            mixer.voice.append(input.format, &input.data, due);
            // A mute or key release during the read discards this packet.
            if !muted && !input.mic_live(settings) {
                input.set_live(false).context("Cannot mute microphone")?;
                muted = true;
            }
        }
        pipe.write_all(mixer.render(due, settings.system_gain, settings.mic.gain, muted))?;
        written += due;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mono(rate: u32) -> Format {
        Format {
            name: "s16le",
            rate,
            channels: 1,
            channel_mask: 4,
            frame: 2,
        }
    }

    fn frames(bytes: &[u8]) -> Vec<Stereo> {
        bytes
            .as_chunks::<{ FORMAT.frame }>()
            .0
            .iter()
            .map(|frame| stereo(FORMAT, frame))
            .collect()
    }

    #[test]
    fn integer_and_float_samples_are_signed_finite_and_stereo() {
        assert_eq!(stereo(mono(48000), &(-16384i16).to_le_bytes()), [-0.5; 2]);
        assert_eq!(sample("s24le", &[0, 0, 0x80]), -1.);
        assert_eq!(sample("s24le", &[0, 0, 0x40]), 0.5);
        assert_eq!(sample("s32le", &i32::MIN.to_le_bytes()), -1.);
        assert_eq!(sample("f32le", &f32::NAN.to_le_bytes()), 0.);
        assert_eq!(sample("f32le", &3.5f32.to_le_bytes()), 1.);
    }

    #[test]
    fn surround_uses_the_windows_speaker_mask() {
        let mut format = Format {
            channels: 3,
            frame: 12,
            channel_mask: 0x0b,
            ..FORMAT
        };
        let bytes = [0.25f32, 0.5, 0.5].map(f32::to_le_bytes).concat();
        assert_eq!(stereo(format, &bytes), [0.25, 0.5]); // 2.1 omits LFE
        format.channel_mask = 7; // front L, R, center
        let center = 0.5 * std::f32::consts::FRAC_1_SQRT_2;
        assert_eq!(stereo(format, &bytes), [0.25 + center, 0.5 + center]);
    }

    #[test]
    fn downsampling_averages_instead_of_aliasing_alternating_samples() {
        let mut track = Track::default();
        let bytes = [8192i16, -8192].map(i16::to_le_bytes).concat();
        track.append(mono(96000), &bytes[..2], 1);
        track.append(mono(96000), &bytes[2..], 1);
        assert_eq!(track.frames, [[0.; 2]]);
    }

    #[test]
    fn different_native_rates_share_one_clock_across_packets() {
        for rate in [16000, 44100, 48000, 96000] {
            let mut track = Track::default();
            let bytes = 8192i16.to_le_bytes().repeat(rate as usize / 10);
            for chunk in bytes.chunks(226) {
                track.append(mono(rate), chunk, 4800);
            }
            assert_eq!(track.frames.len(), 4800);
            assert!(track.frames.iter().all(|frame| *frame == [0.25; 2]));
        }
    }

    #[test]
    fn handles_independent_sources_gain_and_overload() {
        let mut mixer = Mixer::default();
        mixer.system.frames.extend([[0.25, -0.25], [-0.5, 0.75]]);
        mixer.voice.frames.extend([[0.25; 2], [0.5; 2], [0.125; 2]]);
        assert_eq!(
            frames(mixer.render(4, 100, 200, false)),
            [[0.75, 0.25], [0.5, 1.], [0.25; 2], [0.; 2]]
        );
        mixer.voice.frames.push_back([0.5; 2]);
        mixer.system.frames.push_back([0.5, -0.5]);
        assert_eq!(frames(mixer.render(1, 25, 50, false)), [[0.375, 0.125]]);
    }

    #[test]
    fn separate_tracks_keep_their_own_gain_and_mute() {
        let mut mixer = Mixer {
            separate: true,
            ..Default::default()
        };
        mixer.system.frames.extend([[0.5, -0.25], [0.5, -0.25]]);
        mixer.voice.frames.extend([[-0.25, 0.75], [0.25, 0.5]]);
        assert_eq!(
            frames(mixer.render(1, 50, 200, false)),
            [[0.25, -0.125], [-0.5, 1.]]
        );
        assert_eq!(
            frames(mixer.render(1, 100, 100, true)),
            [[0.5, -0.25], [0.; 2]]
        );
    }

    #[test]
    fn mute_clears_queued_and_resampled_mic_audio_only() {
        let mut mixer = Mixer::default();
        mixer.system.frames.extend([[0.5; 2], [0.25; 2]]);
        mixer.voice.append(mono(16000), &16384i16.to_le_bytes(), 1);
        assert_eq!(frames(mixer.render(1, 100, 100, true)), [[0.5; 2]]);
        assert!(mixer.voice.frames.is_empty());
        assert!(mixer.voice.previous.is_none());
        mixer
            .voice
            .append(mono(16000), &(-8192i16).to_le_bytes(), 1);
        assert_eq!(frames(mixer.render(1, 100, 100, false)), [[0.; 2]]);
    }

    #[test]
    fn stale_packets_cannot_accumulate() {
        let mut track = Track::default();
        track.append(mono(48000), &vec![0; 96000], 480);
        assert_eq!(track.frames.len(), 480 + 1920);
    }
}
