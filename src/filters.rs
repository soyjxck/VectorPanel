//! SDR and scRGB game filters for one pinned Windows Graphics Capture item.
//! Preview and export are independent opt-ins and share the exact same shader.
mod layer;
pub mod lut;
mod presenter;
mod shader;
#[cfg(test)]
mod tests;

use crate::capture::window::{Frame, FrameSource, GpuSource, Target};
use anyhow::{Context as _, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU8, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Range {
    #[default]
    Sdr,
    NativeHdr,
    Expand,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct Look {
    pub brightness: i16,
    pub contrast: i16,
    pub saturation: i16,
    pub warmth: i16,
    pub detail: i16,
    pub vibrance: i16,
    pub shadows: i16,
    pub vignette: i16,
    pub bloom: i16,
    pub grain: i16,
    pub tint: i16,
    pub letterbox: i16,
    pub accessibility: u8,
    pub lut: Option<lut::Id>,
    pub lut_mix: i16,
    pub adaptive_colour: i16,
    pub local_contrast: i16,
    pub tone_curve: i16,
    pub range: Range,
    pub paper_white: u16,
    pub peak_nits: u16,
    pub highlight_boost: i16,
}

impl Default for Look {
    fn default() -> Self {
        Self::BASE
    }
}

impl Look {
    const BASE: Self = Self {
        brightness: 0,
        contrast: 0,
        saturation: 0,
        warmth: 0,
        detail: 0,
        vibrance: 0,
        shadows: 0,
        vignette: 0,
        bloom: 0,
        grain: 0,
        tint: 0,
        letterbox: 0,
        accessibility: 0,
        lut: None,
        lut_mix: 0,
        adaptive_colour: 0,
        local_contrast: 0,
        tone_curve: 0,
        range: Range::Sdr,
        paper_white: 203,
        peak_nits: 1000,
        highlight_boost: 75,
    };
    pub const ADAPTIVE: Self = Self {
        adaptive_colour: 48,
        local_contrast: 24,
        tone_curve: 12,
        ..Self::BASE
    };
    pub const VIVID: Self = Self {
        brightness: 0,
        contrast: 8,
        saturation: 8,
        warmth: 0,
        detail: 18,
        vibrance: 40,
        shadows: 3,
        vignette: 0,
        ..Self::BASE
    };
    pub const CINEMA: Self = Self {
        brightness: -2,
        contrast: 16,
        saturation: -20,
        warmth: 18,
        detail: 8,
        vibrance: 6,
        shadows: 6,
        vignette: 38,
        ..Self::BASE
    };
    pub const MONO: Self = Self {
        brightness: 0,
        contrast: 0,
        saturation: -100,
        warmth: 0,
        detail: 0,
        vibrance: 0,
        shadows: 0,
        vignette: 0,
        ..Self::BASE
    };

    pub fn valid(self) -> bool {
        [
            self.brightness,
            self.contrast,
            self.saturation,
            self.warmth,
            self.shadows,
            self.tint,
            self.tone_curve,
        ]
        .into_iter()
        .all(|v| (-100..=100).contains(&v))
            && self.accessibility <= 3
            && (80..=300).contains(&self.paper_white)
            && (400..=4000).contains(&self.peak_nits)
            && [
                self.detail,
                self.vibrance,
                self.vignette,
                self.bloom,
                self.grain,
                self.letterbox,
                self.lut_mix,
                self.adaptive_colour,
                self.local_contrast,
                self.highlight_boost,
            ]
            .into_iter()
            .all(|v| (0..=100).contains(&v))
    }

    pub fn expands_hdr(self) -> bool {
        self.range == Range::Expand
    }

    fn constants(self, hdr_input: bool, hdr_output: bool) -> [f32; 32] {
        let f = f32::from;
        let mut params = [
            f(self.brightness) * 0.005,
            f(self.contrast) * 0.01,
            f(self.saturation) * 0.01,
            f(self.warmth) * 0.002,
            f(self.detail) * 0.018,
            f(self.vibrance) * 0.01,
            f(self.shadows) * 0.004,
            f(self.vignette) * 0.01,
            f(self.bloom) * 0.01,
            f(self.grain) * 0.001,
            f(self.tint) * 0.001,
            f(self.letterbox) * 0.002,
            f32::from(self.accessibility),
            if self.lut.is_some() {
                f(self.lut_mix) * 0.01
            } else {
                0.
            },
            f32::from(u8::from(hdr_input)),
            f32::from(u8::from(hdr_output)),
            // LUT domain, populated when a cube is bound.
            0.,
            0.,
            0.,
            0.,
            0.,
            0.,
            0.,
            0.,
            f(self.adaptive_colour) * 0.01,
            f(self.local_contrast) * 0.01,
            f(self.tone_curve) * 0.01,
            f(self.highlight_boost) * 0.01,
            // One scRGB unit is 80 cd/m².
            f32::from(self.paper_white) / 80.,
            f32::from(self.peak_nits) / 80.,
            0.,
            0.,
        ];
        let neutral = params[..14].iter().chain(&params[24..27]).all(|v| *v == 0.);
        params[30] = f32::from(u8::from(neutral));
        params
    }
}

pub enum Capture {
    Raw(FrameSource),
    Filtered(Box<Filtered>),
}

pub struct Filtered {
    look: Look,
    hdr_output: bool,
    render: Option<shader::Export>,
    source: GpuSource,
}

impl Capture {
    pub fn new(target: Target, cursor: bool, effect: Option<Look>) -> Result<Self> {
        Self::build(target, cursor, effect, false)
    }

    pub fn hdr(target: Target, cursor: bool, effect: Option<Look>) -> Result<Self> {
        Self::build(target, cursor, effect, true)
    }

    fn build(target: Target, cursor: bool, effect: Option<Look>, hdr_output: bool) -> Result<Self> {
        Ok(if let Some(look) = effect {
            ensure!(look.valid(), "Invalid game filter settings.");
            let native = look.range == Range::NativeHdr || (hdr_output && !look.expands_hdr());
            if native && !hdr_output {
                target.check_hdr()?;
            }
            Self::Filtered(Box::new(Filtered {
                look,
                hdr_output,
                render: None,
                source: if native {
                    GpuSource::hdr(target, cursor)?
                } else {
                    GpuSource::with_cursor(target, cursor)?
                },
            }))
        } else if hdr_output {
            Self::Raw(FrameSource::hdr(target, cursor)?)
        } else {
            Self::Raw(FrameSource::new(target, cursor)?)
        })
    }

    pub fn next(&mut self, timeout: Duration) -> Result<Option<Frame>> {
        self.fetch(timeout, timeout)
    }

    /// Returns a new frame without waiting for one. `copy` limits the wait for
    /// its pixels. If the GPU needs longer, a later call returns them.
    pub fn poll(&mut self, copy: Duration) -> Result<Option<Frame>> {
        self.fetch(Duration::ZERO, copy)
    }

    fn fetch(&mut self, timeout: Duration, copy: Duration) -> Result<Option<Frame>> {
        let filtered = match self {
            Self::Raw(source) => return source.fetch(timeout, copy),
            Self::Filtered(filtered) => filtered,
        };
        if let Some(render) = filtered.render.as_ref().filter(|r| r.pending()) {
            filtered.source.check_open()?;
            return render.finish(filtered.source.context(), timeout);
        }
        let Some(frame) = filtered.source.next(timeout)? else {
            return Ok(None);
        };
        let render = match &filtered.render {
            Some(render) => render,
            None => filtered.render.insert(shader::Export::new(
                filtered.source.device(),
                &frame,
                filtered.hdr_output,
            )?),
        };
        render.start(filtered.source.context(), filtered.look)?;
        render.finish(filtered.source.context(), copy)
    }
}

struct Control {
    look: Mutex<Look>,
    stop: AtomicBool,
    status: AtomicU8,
}

impl Control {
    fn settings(&self) -> Result<Look> {
        self.look
            .lock()
            .map(|l| *l)
            .map_err(|_| anyhow::anyhow!("Filter controls are unavailable."))
    }
}

pub struct Preview {
    control: Arc<Control>,
    target: Target,
    job: Option<JoinHandle<Result<()>>>,
}

impl Preview {
    pub fn start(target: Target, look: Look) -> Result<Self> {
        ensure!(look.valid(), "Invalid game filter settings.");
        target.before_start()?;
        let control = Arc::new(Control {
            look: Mutex::new(look),
            stop: AtomicBool::new(false),
            status: AtomicU8::new(0),
        });
        let handle = control.clone();
        let chosen = target.clone();
        let job = thread::Builder::new()
            .name("game-filters".into())
            .spawn(move || run(&chosen, &handle))?;
        Ok(Self {
            control,
            target,
            job: Some(job),
        })
    }

    pub fn matches(&self, current: Option<&Target>) -> bool {
        current.is_some_and(|t| t.hwnd() == self.target.hwnd() && t.pid() == self.target.pid())
    }
    pub fn adjust(&self, look: Look) {
        if look.valid()
            && let Ok(mut settings) = self.control.look.lock()
        {
            *settings = look;
        }
    }
    pub fn status(&self) -> &'static str {
        if self.control.stop.load(Ordering::Acquire) {
            return "Stopping";
        }
        match self.control.status.load(Ordering::Acquire) {
            1 => "Live",
            2 => "Waiting for game focus",
            _ => "Starting",
        }
    }
    pub fn stop(&self) {
        self.control.stop.store(true, Ordering::Release);
    }
    pub fn finished(&mut self) -> Option<Result<()>> {
        self.job.take_if(|j| j.is_finished()).map(|j| {
            j.join()
                .unwrap_or_else(|_| Err(anyhow::anyhow!("Game filter worker stopped.")))
        })
    }
}

impl Drop for Preview {
    fn drop(&mut self) {
        self.stop();
    }
}

fn run(target: &Target, control: &Control) -> Result<()> {
    // A mode change needs a different frame pool or swap chain. The prior
    // renderer and window are dropped before starting the next pipeline.
    while !control.stop.load(Ordering::Acquire) {
        control.status.store(0, Ordering::Release);
        render(target, control, control.settings()?)?;
    }
    Ok(())
}

fn render(target: &Target, control: &Control, mut look: Look) -> Result<()> {
    let hdr = look.range != Range::Sdr;
    if hdr {
        target.check_hdr()?;
    }
    let mut source = if look.range == Range::NativeHdr {
        GpuSource::hdr(target.clone(), false)?
    } else {
        GpuSource::new(target.clone())?
    };
    let mut layer = layer::Layer::new().context("Cannot create the game filter layer.")?;
    let mut first = None;
    let limit = std::time::Instant::now() + Duration::from_secs(3);
    while first.is_none() && std::time::Instant::now() < limit {
        if control.stop.load(Ordering::Acquire) {
            return Ok(());
        }
        first = source.next(Duration::from_millis(25))?;
    }
    let frame = first.context("No game frames arrived. Keep the selected window visible.")?;
    let presenter = presenter::Presenter::new(&layer, &source, &frame, hdr)
        .context("DirectComposition filter initialization failed.")?;
    presenter.draw(&source, look)?;
    let mut visible = false;
    let mut checked = Instant::now();
    while !control.stop.load(Ordering::Acquire) {
        let next = control.settings()?;
        if look.range != next.range {
            return Ok(());
        }
        if hdr && checked.elapsed() >= Duration::from_secs(1) {
            target.check_hdr()?;
            checked = Instant::now();
        }
        let shown = layer.update(target, presenter.size())?;
        control
            .status
            .store(if shown { 1 } else { 2 }, Ordering::Release);
        let fresh = source
            .next(Duration::from_millis(if shown { 12 } else { 33 }))?
            .is_some();
        if shown {
            if !visible || fresh || next != look {
                look = next;
                presenter.draw(&source, look)?;
            }
        } else {
            // An unfocused window need not consume frames at display rate.
            thread::sleep(Duration::from_millis(24));
        }
        visible = shown;
    }
    Ok(())
}
