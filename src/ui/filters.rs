//! The selected window is shared with Recording. No preview, target or
//! permission to apply a filter to captures survives an app restart.
use super::{picker::Picker, theme::*};
use crate::widgets::*;
use crate::{
    capture::Options,
    filters::{Look, Preview, Range, lut},
    settings,
};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

const FILE: &str = "game-filters.json";
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Profiles {
    selected: usize,
    slots: [Look; 3],
    /// Only in a game's own file: 'Use game profiles' was switched off.
    /// Left out when false, so older versions can still read the file.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    disabled: bool,
}
impl Default for Profiles {
    fn default() -> Self {
        Self {
            selected: 0,
            slots: [Look::VIVID, Look::CINEMA, Look::MONO],
            disabled: false,
        }
    }
}

impl Profiles {
    fn decode(bytes: &[u8]) -> Result<Self> {
        let profiles: Self = serde_json::from_slice(bytes)?;
        ensure!(
            profiles.selected < 3 && profiles.slots.iter().all(|l| l.valid()),
            "Invalid filter profile."
        );
        Ok(profiles)
    }
    fn load(file: &Path) -> Result<Self> {
        if cfg!(any(test, feature = "ui-smoke-test")) {
            return Ok(Self::default());
        }
        let path = crate::updater::data_dir()?.join(file);
        Ok(settings::load_with(&path, Self::decode)?.unwrap_or_default())
    }
    fn save(&self, name: &Path) -> Result<()> {
        settings::save(&crate::updater::data_dir()?.join(name), self)
    }
    fn stored(file: &Path) -> bool {
        !cfg!(any(test, feature = "ui-smoke-test"))
            && crate::updater::data_dir().is_ok_and(|dir| dir.join(file).is_file())
    }
    fn current(&self) -> Look {
        self.slots[self.selected]
    }
}

/// A chosen LUT, with the file and profile slot it was opened for.
type Import = (PathBuf, usize, Result<lut::Id>);

pub(super) struct State {
    profiles: Profiles,
    saved: Profiles,
    drafts: HashMap<PathBuf, Profiles>,
    selected_image: Option<String>,
    game: Option<(String, PathBuf)>,
    file: PathBuf,
    preview: Option<Preview>,
    import: Picker<Import>,
    message: Option<(String, Tone)>,
}

impl Default for State {
    fn default() -> Self {
        let mut message = None;
        let profiles = Profiles::load(Path::new(FILE)).unwrap_or_else(|e| {
            message = Some((
                format!("Could not load filter profiles. {e:#}"),
                Tone::Warning,
            ));
            Profiles::default()
        });
        Self {
            profiles,
            saved: profiles,
            drafts: Default::default(),
            selected_image: None,
            game: None,
            file: FILE.into(),
            preview: None,
            import: Default::default(),
            message,
        }
    }
}

impl State {
    fn choose(&mut self, file: PathBuf) {
        if file == self.file {
            return;
        }
        if self.profiles != self.saved {
            self.drafts.insert(self.file.clone(), self.profiles);
        }
        self.message = None;
        let saved = Profiles::load(&file).unwrap_or_else(|e| {
            self.message = Some((format!("Could not read profiles. {e:#}"), Tone::Warning));
            Profiles::default()
        });
        self.profiles = self.drafts.remove(&file).unwrap_or(saved);
        self.saved = saved;
        self.file = file;
    }

    fn bind_game(&mut self, options: &Options) {
        let image = options.selected_game();
        if self.selected_image.as_deref() == image {
            return;
        }
        self.selected_image = image.map(str::to_owned);
        self.game = image.and_then(|key| {
            let name = Path::new(&key).file_name()?.to_str()?.to_owned();
            let id = Sha256::digest(key.as_bytes());
            Some((name, PathBuf::from(format!("filters-{id:x}.json"))))
        });
        let file = self
            .game
            .as_ref()
            .map(|(_, f)| f)
            .filter(|f| self.wanted(f))
            .cloned()
            .unwrap_or_else(|| FILE.into());
        self.choose(file);
    }

    /// This game has its own profiles and they are not switched off.
    fn wanted(&self, file: &Path) -> bool {
        match self.drafts.get(file) {
            Some(draft) => !draft.disabled,
            // Choosing an unreadable file shows why it can't be used.
            None => {
                Profiles::stored(file) && Profiles::load(file).map_or(true, |saved| !saved.disabled)
            }
        }
    }

    fn use_game_profiles(&mut self, file: &Path, on: bool) {
        let mut failed = None;
        if on {
            let shared = self.profiles;
            let new = !self.drafts.contains_key(file) && !Profiles::stored(file);
            self.choose(file.to_owned());
            if new {
                self.profiles = shared;
            }
            self.profiles.disabled = false;
            if std::mem::take(&mut self.saved.disabled) {
                failed = self.saved.save(file).err();
            }
        } else {
            // Unsaved edits stay in the draft. Only the choice is saved.
            self.profiles.disabled = true;
            if Profiles::stored(file) {
                self.saved.disabled = true;
                failed = self.saved.save(file).err();
            }
            self.choose(FILE.into());
        }
        if let Some(e) = failed {
            self.message = Some((
                format!("Could not remember this choice. {e:#}"),
                Tone::Error,
            ));
        }
    }

    fn imported(&mut self, (file, slot, result): Import, recording: bool) {
        match result {
            Ok(id) if !recording && file == self.file => {
                let look = &mut self.profiles.slots[slot];
                look.lut = Some(id);
                look.lut_mix = 100;
                self.message = None;
            }
            Ok(_) => {
                self.message = Some((
                    "The LUT was not applied because the game changed or capture started. Import it again."
                        .into(),
                    Tone::Warning,
                ));
            }
            Err(e) => self.message = Some((format!("Could not import LUT. {e:#}"), Tone::Error)),
        }
    }

    pub(super) fn active(&self) -> bool {
        self.preview.is_some()
    }

    pub(super) fn tick(&mut self, ctx: &Context, options: &Options, stop: bool) {
        self.bind_game(options);
        let Some(worker) = &mut self.preview else {
            return;
        };
        if stop || !options.window_only || !worker.matches(options.window.as_ref()) {
            worker.stop();
        }
        if let Some(result) = worker.finished() {
            self.preview = None;
            if let Err(e) = result {
                self.message = Some((format!("Preview stopped. {e:#}"), Tone::Warning));
            }
        } else {
            ctx.request_repaint_after(Duration::from_millis(160));
        }
    }

    pub(super) fn show(&mut self, ui: &mut Ui, options: &mut Options, recording: bool) -> bool {
        let before = self.profiles;
        if let Some(import) = self.import.take() {
            self.imported(import, recording);
        }
        let count = if ui.available_width() >= 810. { 2 } else { 1 };
        let margin = if ui.available_width() < 480. { 10 } else { 16 };
        let changed = ui.columns(count, |cols| {
            let left = &mut cols[0];
            let changed = card(left)
                .inner_margin(margin)
                .show(left, |ui| self.source(ui, options, recording))
                .inner;
            if let Some((text, tone)) = &self.message {
                status(left, text, *tone);
            }
            let right = &mut cols[count - 1];
            let shown = self.profiles;
            card(right)
                .inner_margin(margin)
                .show(right, |ui| self.controls(ui, recording));
            if self.profiles != shown {
                self.message = None;
            }
            changed
        });
        let profiles = &self.profiles;
        if *profiles != before {
            if let Some(preview) = &self.preview {
                preview.adjust(profiles.current());
            }
            if options.window_filter.is_some() && !recording {
                options.window_filter = Some(profiles.current());
            }
        }
        changed
    }
    fn source(&mut self, ui: &mut Ui, options: &mut Options, recording: bool) -> bool {
        let mut changed = false;
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 6.;
        ui.horizontal_wrapped(|ui| {
            ui.label(heading("Game window", 17.));
            if let Some(worker) = &self.preview {
                badge(ui, worker.status(), Tone::Success);
            }
        });
        if recording || self.active() {
            let label = options.source_label();
            ui.add(Label::new(note(&label)).truncate())
                .on_hover_text(label);
        } else {
            ui.horizontal_wrapped(|ui| {
                changed |= super::video_options::window_picker(ui, options);
            });
            ui.label(note("Choosing a window also sets your capture source. Use a windowed or borderless game."));
        }
        let chosen = options.window.as_ref().filter(|_| options.window_only);
        self.bind_game(options);
        if let Some((game, file)) = self.game.clone() {
            ui.add_enabled_ui(!recording, |ui| {
                let mut per_game = self.file == file;
                if toggle(ui, &mut per_game, "Use game profiles").changed() {
                    self.use_game_profiles(&file, per_game);
                }
                ui.add(Label::new(note(&game)).truncate())
                    .on_hover_text(game);
                // The first click counts for this game only.
                let forget = per_game
                    && ui
                        .push_id(&file, |ui| {
                            flat_twice(
                                ui,
                                "Forget saved game profiles",
                                "Click again to delete these three looks",
                            )
                        })
                        .inner;
                if forget {
                    match crate::updater::data_dir().and_then(|d| {
                        match fs::remove_file(d.join(&file)) {
                            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
                            _ => Ok(()),
                        }
                    }) {
                        Ok(()) => {
                            self.choose(FILE.into());
                            self.drafts.remove(&file);
                        }
                        Err(e) => self.message = Some((e.to_string(), Tone::Error)),
                    }
                }
            });
        }
        ui.horizontal_wrapped(|ui| {
            if let Some(worker) = &self.preview {
                if regular(ui, "Stop preview").clicked() {
                    worker.stop();
                }
            } else if let Some(target) = chosen {
                if primary(ui, "Start live preview").clicked()
                    && !cfg!(any(test, feature = "ui-smoke-test"))
                {
                    self.message = None;
                    match Preview::start(target.clone(), self.profiles.current()) {
                        Ok(worker) => self.preview = Some(worker),
                        Err(e) => self.message = Some((format!("{e:#}"), Tone::Error)),
                    }
                }
            } else {
                ui.add_enabled_ui(false, |ui| primary(ui, "Start live preview"));
            }
        });
        ui.add_enabled_ui(!recording && chosen.is_some(), |ui| {
            let mut apply = options.window_filter.is_some();
            if toggle(ui, &mut apply, "Apply to captures").changed() {
                options.window_filter = apply.then(|| self.profiles.current());
            }
        });
        if self.active() {
            ui.label(note("Windows captures this window for the preview. Focus the game or open the in-game overlay to see it. Preview can add latency."));
        }
        if recording {
            ui.label(note(
                "Stop recording or instant replay to change the filter.",
            ));
        } else {
            ui.label(note("Apply to captures includes screenshots, video and replays for this window. Preview is optional."));
            match self.profiles.current().range {
                Range::Expand => {
                    ui.label(note("Enable HDR video or HDR screenshots in Recording to save expanded highlights. SDR files keep the colour grade only."));
                }
                Range::NativeHdr => {
                    ui.label(note("Enable HDR video or HDR screenshots in Recording to save the full range. SDR files use highlight tone mapping."));
                }
                Range::Sdr => {}
            }
        }

        changed
    }
    fn controls(&mut self, ui: &mut Ui, recording: bool) {
        let profiles = &mut self.profiles;
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 6.;
        ui.add_enabled_ui(!recording, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(heading("Profile", 16.));
                for i in 0..3 {
                    if segment(ui, &(i + 1).to_string(), profiles.selected == i).clicked() {
                        profiles.selected = i;
                    }
                }
            });
            let look = &mut profiles.slots[profiles.selected];
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 4.;
                for (name, style) in [
                    ("Original", Look::default()),
                    ("Adaptive", Look::ADAPTIVE),
                    ("Vivid", Look::VIVID),
                    ("Cinema", Look::CINEMA),
                    ("Mono", Look::MONO),
                ] {
                    // Presets change the grade without switching the input
                    // colour space or resetting the display calibration.
                    let style = Look {
                        range: look.range,
                        paper_white: look.paper_white,
                        peak_nits: look.peak_nits,
                        highlight_boost: look.highlight_boost,
                        ..style
                    };
                    if segment(ui, name, *look == style).clicked() {
                        *look = style;
                    }
                }
            });
            rule(ui);
            dynamic_range(ui, look);
            rule(ui);
            ui.label(heading("Adaptive adjustments", 16.));
            adjust(ui, "Adaptive colour", &mut look.adaptive_colour, 0..=100);
            adjust(ui, "Local contrast", &mut look.local_contrast, 0..=100);
            adjust(ui, "Tone curve", &mut look.tone_curve, -100..=100);
            ui.label(note("Adaptive colour favours muted colours. Local contrast responds to nearby brightness. Lower the tone curve to soften contrast."));
            rule(ui);
            ui.label(heading("Colour and effects", 16.));
            for (name, value, minimum) in [
                ("Vibrance", &mut look.vibrance, 0),
                ("Sharpen", &mut look.detail, 0),
                ("Brightness", &mut look.brightness, -100),
                ("Contrast", &mut look.contrast, -100),
                ("Saturation", &mut look.saturation, -100),
                ("Warmth", &mut look.warmth, -100),
                ("Tint", &mut look.tint, -100),
                ("Shadows", &mut look.shadows, -100),
                ("Vignette", &mut look.vignette, 0),
                ("Bloom", &mut look.bloom, 0),
                ("Film grain", &mut look.grain, 0),
                ("Black bars", &mut look.letterbox, 0),
            ] {
                adjust(ui, name, value, minimum..=100);
            }
            let aids = [
                "Off",
                "Red distinction",
                "Green distinction",
                "Blue distinction",
            ];
            ui.horizontal_wrapped(|ui| {
                ui.label(note("Colour assist"));
                ComboBox::from_id_salt("colour-aid")
                    .selected_text(aids[look.accessibility as usize])
                    .show_ui(ui, |ui| {
                        for (i, label) in aids.iter().enumerate() {
                            ui.selectable_value(&mut look.accessibility, i as u8, *label);
                        }
                    });
            });
            ui.horizontal_wrapped(|ui| {
                let idle = !self.import.busy();
                if ui
                    .add_enabled_ui(idle, |ui| regular(ui, "Import .cube LUT").clicked())
                    .inner
                    && !cfg!(any(test, feature = "ui-smoke-test"))
                {
                    let (file, slot) = (self.file.clone(), profiles.selected);
                    self.import.open(ui.ctx(), move || {
                        let chosen = rfd::FileDialog::new()
                            .add_filter("3D colour lookup table", &["cube"])
                            .pick_file()?;
                        Some((file, slot, lut::import(&chosen)))
                    });
                }
                if look.lut.is_some() && flat(ui, "Remove LUT").clicked() {
                    look.lut = None;
                    look.lut_mix = 0;
                }
            });
            if look.lut.is_some() {
                ui.label(note("LUT intensity"));
                ui.add(Slider::new(&mut look.lut_mix, 0..=100).suffix("%"));
            }
        });
        ui.horizontal_wrapped(|ui| {
            if regular(ui, "Save profiles").clicked() && !cfg!(any(test, feature = "ui-smoke-test"))
            {
                self.message = Some(match profiles.save(&self.file) {
                    Ok(()) => {
                        self.saved = *profiles;
                        ("Filter profiles saved.".into(), Tone::Success)
                    }
                    Err(e) => (format!("Could not save profiles. {e:#}"), Tone::Error),
                });
            }
            if !recording && *profiles != self.saved && flat(ui, "Undo edits").clicked() {
                *profiles = self.saved;
            }
        });
        ui.label(note(if self.file==Path::new(FILE) {"Save to reuse these three profiles globally."} else {"Saved profiles load when you select this game. Preview and capture permissions are separate."}));
    }
}

fn adjust<T: emath::Numeric>(
    ui: &mut Ui,
    name: &str,
    value: &mut T,
    range: std::ops::RangeInclusive<T>,
) {
    if ui.available_width() >= 355. {
        slider(ui, name, value, range, "");
    } else {
        ui.horizontal(|ui| {
            let label = ui.add_sized(
                [106., 24.],
                Label::new(heading(name, 13.)).halign(Align::Min),
            );
            // Leave room for four-digit nit values and their edit button.
            ui.spacing_mut().slider_width = (ui.available_width() - 80.).clamp(36., 170.);
            ui.add(Slider::new(value, range)).labelled_by(label.id);
        });
    }
}

fn dynamic_range(ui: &mut Ui, look: &mut Look) {
    ui.label(heading("Dynamic range", 16.));
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 4.;
        for (label, kind) in [
            ("SDR", Range::Sdr),
            ("Native HDR", Range::NativeHdr),
            ("SDR → HDR", Range::Expand),
        ] {
            if segment(ui, label, look.range == kind).clicked() {
                look.range = kind;
            }
        }
    });
    match look.range {
        Range::Sdr => return,
        Range::NativeHdr => {
            ui.label(note("Use an HDR game with Windows HDR enabled. The preview preserves linear HDR highlights. Set paper white in nits for grading and SDR output."));
        }
        Range::Expand => {
            ui.label(note("Use an SDR game. VectorPanel brightens isolated highlights, including bright UI elements. Preview needs Windows HDR. Set white levels in nits to match your display."));
        }
    }
    adjust(ui, "Paper white", &mut look.paper_white, 80..=300);
    if look.expands_hdr() {
        adjust(ui, "Peak white", &mut look.peak_nits, 400..=4000);
        adjust(ui, "Highlights", &mut look.highlight_boost, 0..=100);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn profiles_cannot_carry_capture_permissions_or_bad_values() {
        let mut slots = Profiles::default();
        assert!(Profiles::decode(&serde_json::to_vec(&slots).unwrap()).is_ok());
        slots.selected = 3;
        assert!(Profiles::decode(&serde_json::to_vec(&slots).unwrap()).is_err());
        slots.selected = 0;
        slots.slots[2].vibrance = -1;
        assert!(Profiles::decode(&serde_json::to_vec(&slots).unwrap()).is_err());
        let mut value = serde_json::to_value(Profiles::default()).unwrap();
        value["window"] = serde_json::json!(12);
        assert!(Profiles::decode(&serde_json::to_vec(&value).unwrap()).is_err());
        let opts = Options {
            window_only: true,
            window_filter: Some(Look::VIVID),
            ..Default::default()
        };
        let saved = serde_json::to_vec(&opts).unwrap();
        let loaded: Options = serde_json::from_slice(&saved).unwrap();
        assert!(loaded.window_filter.is_none() && loaded.window.is_none());
    }
    #[test]
    fn old_looks_use_sdr_and_new_profiles_round_trip_hdr_controls() {
        let old = Profiles::decode(br#"{"selected":1,"slots":[{},{"vibrance":16},{}]}"#).unwrap();
        assert_eq!(old.current().range, Range::Sdr);
        assert_eq!(old.current().paper_white, 203);
        assert_eq!(old.current().adaptive_colour, 0);
        let mut profile = old;
        profile.slots[1] = Look {
            range: Range::Expand,
            peak_nits: 650,
            paper_white: 170,
            highlight_boost: 48,
            ..Look::ADAPTIVE
        };
        let updated = Profiles::decode(&serde_json::to_vec(&profile).unwrap()).unwrap();
        assert_eq!(profile.current(), updated.current());
        profile.slots[2].peak_nits = 399;
        assert!(Profiles::decode(&serde_json::to_vec(&profile).unwrap()).is_err());
    }
    #[test]
    fn switched_off_game_profiles_stay_off() {
        let on = serde_json::to_vec(&Profiles::default()).unwrap();
        assert!(!String::from_utf8_lossy(&on).contains("disabled"));
        let off = Profiles {
            disabled: true,
            ..Default::default()
        };
        let bytes = serde_json::to_vec(&off).unwrap();
        assert!(Profiles::decode(&bytes).unwrap().disabled);

        let mut state = State::default();
        let game = Path::new("filters-test.json");
        assert!(!state.wanted(game));
        state.use_game_profiles(game, true);
        state.profiles.slots[0].vibrance = 7;
        state.choose(FILE.into());
        assert!(state.wanted(game));
        state.choose(game.into());
        state.use_game_profiles(game, false);
        assert!(state.file == Path::new(FILE) && !state.wanted(game));
        assert!(!state.profiles.disabled);
        state.use_game_profiles(game, true);
        assert_eq!(state.profiles.slots[0].vibrance, 7);
        assert!(!state.profiles.disabled);
    }
    #[test]
    fn a_lut_goes_to_the_slot_it_was_opened_for() {
        let mut state = State::default();
        state.profiles.selected = 2;
        state.imported((FILE.into(), 1, Ok([3; 32])), false);
        assert_eq!(state.profiles.slots[1].lut, Some([3; 32]));
        assert!(state.profiles.slots[2].lut.is_none() && state.message.is_none());
        for (file, recording) in [("filters-other.json", false), (FILE, true)] {
            state.message = None;
            state.imported((file.into(), 0, Ok([3; 32])), recording);
            assert!(state.profiles.slots[0].lut.is_none() && state.message.is_some());
        }
    }
    #[test]
    fn controls_fit_on_small_displays_and_start_nothing() {
        let ctx = Context::default();
        install(&ctx);
        let mut state = State::default();
        let mut opts = Options::default();
        for (width, range) in [276., 310., 405., 620., 810., 1000.]
            .into_iter()
            .flat_map(|width| {
                [Range::Sdr, Range::Expand, Range::NativeHdr].map(|range| (width, range))
            })
        {
            state.profiles.slots[0].range = range;
            let _ = ctx.run(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 1200.))),
                    ..Default::default()
                },
                |ctx| {
                    CentralPanel::default().frame(Frame::NONE).show(ctx, |ui| {
                        assert!(!state.show(ui, &mut opts, false));
                        assert!(
                            ui.min_rect().width() <= width + 1.,
                            "Filter controls overflow at {width} in {range:?} ({})",
                            ui.min_rect().width()
                        );
                    });
                },
            );
        }
        assert!(
            opts.window.is_none()
                && !opts.window_only
                && opts.window_filter.is_none()
                && !state.active()
        );
    }
}
