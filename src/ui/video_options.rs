//! The capture page disables these controls while the recorder owns its settings.
use super::theme::*;
use crate::capture::{Codec, Options, displays};
use crate::widgets::*;

fn choices<T: Copy + PartialEq>(
    ui: &mut Ui,
    title: &str,
    value: &mut T,
    choices: &[(T, &str)],
) -> bool {
    let mut changed = false;
    if ui.available_width() < 560. {
        ui.horizontal_wrapped(|ui| {
            ui.add_sized(
                [108., 30.],
                Label::new(heading(title, 15.)).halign(Align::Min),
            );
            let selected = choices
                .iter()
                .find(|(option, _)| option == value)
                .map_or("", |(_, s)| *s);
            ComboBox::from_id_salt(title)
                .width(ui.available_width().clamp(120., 220.))
                .truncate()
                .selected_text(selected)
                .show_ui(ui, |ui| {
                    for &(option, name) in choices {
                        changed |= ui.selectable_value(value, option, name).changed();
                    }
                });
        });
        return changed;
    }
    ui.horizontal_wrapped(|ui| {
        ui.add_sized(
            [126., 34.],
            Label::new(heading(title, 15.)).halign(Align::Min),
        );
        for &(option, name) in choices {
            if segment(ui, name, *value == option).clicked() && *value != option {
                *value = option;
                changed = true;
            }
        }
    });
    changed
}

fn duration(seconds: u32) -> String {
    if seconds < 60 {
        format!("{seconds} s")
    } else {
        format!("{} min", seconds / 60)
    }
}

fn storage(mb: u64) -> String {
    if mb < 1000 {
        format!("{mb} MB")
    } else {
        format!("{:.1} GB", mb as f64 / 1000.)
    }
}

pub(super) fn show(ui: &mut Ui, options: &mut Options) -> bool {
    let margin = if ui.available_width() < 480. { 12 } else { 20 };
    card(ui)
        .inner_margin(Margin::symmetric(margin, if compact(ui) { 12 } else { 16 }))
        .show(ui, |ui| controls(ui, options))
        .inner
}

fn controls(ui: &mut Ui, options: &mut Options) -> bool {
    let mut changed = false;
    ui.set_width(ui.available_width());
    ui.spacing_mut().item_spacing.y = 7.;
    ui.label(heading("Video quality", 17.));
    if choices(
        ui,
        "Encoder",
        &mut options.nvenc,
        &[(true, "NVIDIA NVENC"), (false, "Software (x264)")],
    ) {
        if !options.nvenc {
            options.codec = Codec::H264;
        }
        changed = true;
    }
    if options.nvenc {
        changed |= choices(
            ui,
            "Codec",
            &mut options.codec,
            &[
                (Codec::H264, "H.264"),
                (Codec::Hevc, "HEVC"),
                (Codec::Av1, "AV1"),
            ],
        );
    }
    changed |= super::hdr_options::show(ui, options);
    changed |= choices(
        ui,
        "Frame rate",
        &mut options.fps,
        &[
            (30, "30 FPS"),
            (60, "60 FPS"),
            (120, "120 FPS"),
            (240, "240 FPS"),
        ],
    );
    changed |= choices(
        ui,
        "Maximum size",
        &mut options.max_height,
        &[
            (0, "Native"),
            (720, "720p"),
            (1080, "1080p"),
            (1440, "1440p"),
            (2160, "2160p"),
        ],
    );
    if ui.available_width() < 360. {
        ui.horizontal_wrapped(|ui| {
            ui.label(heading("Bitrate", 15.));
            changed |= ui
                .add(Slider::new(&mut options.bitrate, 5..=250).suffix(" Mb/s"))
                .changed();
        });
    } else {
        changed |= slider(ui, "Bitrate", &mut options.bitrate, 5..=250, " Mb/s");
    }
    ui.label(note(format!("Matroska (.mkv)  ·  About {} per minute. Fits the selected size without upscaling or stretching.", storage(u64::from(options.bitrate) * 60 / 8))));
    if options.fps > 60 || options.codec != Codec::H264 {
        ui.label(note("Your FFmpeg build and GPU must support the selected codec. High frame rates are targets. Slow capture or lower refresh rates can produce repeated frames."));
    }
    rule(ui);
    ui.horizontal_wrapped(|ui| {
        ui.label(heading("Instant replay", 17.));
        ComboBox::from_id_salt("capture-duration")
            .selected_text(duration(options.seconds))
            .show_ui(ui, |ui| {
                for seconds in [15, 30].into_iter().chain((1..=20).map(|n| n * 60)) {
                    changed |= ui
                        .selectable_value(&mut options.seconds, seconds, duration(seconds))
                        .changed();
                }
            });
    });
    let space = options.replay_space_bytes().div_ceil(1_000_000);
    ui.label(note(format!(
            "The rolling buffer uses about {}. Allow {} for the buffer, snapshot and saved clip. Stopping discards unsaved video.",
            storage(options.buffer_mb()), storage(space)
        )));
    changed
}

const HDR_RESET: &str = "hdr-turned-off";

/// HDR needs differ by source, so a new one starts without it.
fn reset_hdr(ctx: &Context, options: &mut Options) {
    if options.hdr || options.hdr_screenshots {
        ctx.data_mut(|data| data.insert_temp(Id::new(HDR_RESET), true));
    }
    options.hdr = false;
    options.hdr_screenshots = false;
}

pub(super) fn forget_hdr_note(ctx: &Context) {
    ctx.data_mut(|data| data.remove::<bool>(Id::new(HDR_RESET)));
}

fn hdr_note(ui: &mut Ui, options: &Options) {
    if options.hdr || options.hdr_screenshots {
        forget_hdr_note(ui.ctx());
    } else if ui
        .data(|data| data.get_temp::<bool>(Id::new(HDR_RESET)))
        .is_some()
    {
        status(
            ui,
            "HDR was turned off for the new source. Turn it on again in Recording if you need it.",
            Tone::Warning,
        );
    }
}

pub(super) fn source(ui: &mut Ui, options: &mut Options) -> bool {
    let mut changed = choices(
        ui,
        "Capture source",
        &mut options.window_only,
        &[(false, "Display"), (true, "Game window")],
    );
    if changed {
        reset_hdr(ui.ctx(), options);
        options.set_window(None);
        options.follow_games = false;
        // A game profile can hand back the HDR settings it replaced.
        reset_hdr(ui.ctx(), options);
    }
    ui.horizontal_wrapped(|ui| {
        if options.window_only {
            changed |= window_picker(ui, options);
        } else {
            ComboBox::from_id_salt("capture-monitor")
                .width(ui.available_width().clamp(180., 315.))
                .truncate()
                .selected_text(options.display_label())
                .show_ui(ui, |ui| {
                    changed |= ui
                        .selectable_value(&mut options.display, None, "Primary display")
                        .changed();
                    for screen in displays() {
                        let name = screen.label.clone();
                        changed |= ui
                            .selectable_value(&mut options.display, Some(screen), name)
                            .changed();
                    }
                });
        }
        changed |= toggle(ui, &mut options.cursor, "Include cursor").changed();
    });
    if options.window_only {
        if let Some(window) = &options.window
            && let Err(e) = window.check()
        {
            status(ui, &format!("{e:#}"), Tone::Warning);
        }
        changed |= toggle(ui, &mut options.gpu_window, "Prefer GPU window capture").changed();
        ui.label(note(if options.gpu_window && options.nvenc && !options.hdr && options.window_filter.is_none() {
            "FFmpeg gfxcapture can keep SDR frames on the GPU and handle resizing. Turn this off to use the compatibility path."
        } else {
            "Keep the window at its original size. GPU window capture requires NVENC, SDR and no filters applied to media."
        }));
        changed |= game_preferences(ui, options);
        if options.window_filter.is_some() {
            ui.label(note(
                "Game filters are on for screenshots, recordings and replays.",
            ));
        }
    } else {
        changed |= choices(
            ui,
            "Method",
            &mut options.duplication,
            &[(false, "GDI"), (true, "Desktop Duplication")],
        );
        ui.label(note(if options.duplication {
            "Requires ddagrab. For the fastest capture, use native size and NVENC on a display connected to your NVIDIA GPU."
        } else {
            "Requires gdigrab. For high frame rates or fullscreen games, try Desktop Duplication."
        }));
        hdr_note(ui, options);
    }
    changed
}

fn game_preferences(ui: &mut Ui, options: &mut Options) -> bool {
    let mut changed = toggle(ui, &mut options.follow_games, "Follow the active game").changed();
    if options.follow_games {
        ui.label(note("Selects recognised game windows and saved profiles. Choosing a window manually turns this off."));
    } else {
        ui.label(note(
            "Select the game window again after restarting. Minimising or closing it stops capture.",
        ));
    }
    let selected = options.selected_game().map(str::to_owned);
    if let Some(key) = &selected {
        let label = std::path::Path::new(key)
            .file_name()
            .unwrap_or_default()
            .to_string_lossy();
        let mut saved = options.profiles.contains_key(key);
        ui.add(Label::new(note(label.as_ref())).truncate())
            .on_hover_text(key);
        if toggle(ui, &mut saved, "Remember quality for this game").changed() {
            if saved {
                options.remember_quality(key.clone());
            } else {
                options.profiles.remove(key);
                options.restore_quality();
            }
            changed = true;
        }
        if let Some(profile) = options.profiles.get_mut(key) {
            ui.label(note("Saves encoder, HDR settings, frame rate, size, bitrate, cursor and replay length for this executable."));
            if toggle(ui, &mut profile.replay, "Auto-start instant replay").changed() {
                if profile.replay {
                    options.follow_games = true;
                } else {
                    profile.replay_mic = false;
                }
                changed = true;
            }
            if profile.replay {
                if !options.follow_games {
                    ui.label(note(
                        "Automatic replay is paused. Turn on Follow the active game to resume.",
                    ));
                }
                ui.label(note("Starts a rolling buffer on focus using the game audio settings. Switching games discards unsaved video. A manual stop lasts until the game is restarted."));
                if options.mic.enabled {
                    changed |=
                        toggle(ui, &mut profile.replay_mic, "Include mic in auto replay").changed();
                }
            }
        }
    }
    if !options.profiles.is_empty() {
        ui.collapsing("Saved game profiles", |ui| {
            let mut remove = None;
            for (path, profile) in &options.profiles {
                ui.label(note(path));
                ui.horizontal_wrapped(|ui| {
                    if profile.replay {
                        ui.label(note(if profile.replay_mic {
                            "Auto replay + mic"
                        } else {
                            "Auto replay"
                        }));
                    }
                    if flat(ui, "Remove profile").clicked() {
                        remove = Some(path.clone());
                    }
                });
            }
            if let Some(path) = remove {
                options.profiles.remove(&path);
                if Some(&path) == selected.as_ref() {
                    options.restore_quality();
                }
                changed = true;
            }
        });
    }
    changed
}

pub(super) fn window_picker(ui: &mut Ui, options: &mut Options) -> bool {
    use crate::capture::window::Choice;
    use std::sync::Arc;
    type Candidates = Result<Arc<Vec<Choice>>, String>;
    let key = ui.make_persistent_id("window-choices");
    let error_key = key.with("error");
    let mut changed = false;
    let popup = ComboBox::from_id_salt("record-window")
        .width((ui.available_width() - 100.).clamp(190., 410.))
        .truncate()
        .selected_text(
            options
                .window
                .as_ref()
                .map_or_else(|| "Choose a window".to_owned(), |t| t.label()),
        )
        .show_ui(ui, |ui| {
            // Freeze order for this opening only. A newly visible window must
            // never replace the row under the pointer between press and release.
            let available = ui
                .data(|data| data.get_temp::<Candidates>(key))
                .unwrap_or_else(|| {
                    let result = if cfg!(feature = "ui-smoke-test") {
                        Ok(Arc::new(vec![]))
                    } else {
                        Choice::available()
                            .map(Arc::new)
                            .map_err(|e| format!("{e:#}"))
                    };
                    ui.data_mut(|data| data.insert_temp(key, result.clone()));
                    result
                });
            match available {
                Err(e) => {
                    ui.label(note(e));
                }
                Ok(rows) if rows.is_empty() => {
                    ui.label(note(
                        "No visible windows. Reopen this list after starting a game.",
                    ));
                }
                Ok(rows) => {
                    for choice in rows.iter() {
                        let label = choice.label();
                        if ui
                            .add(Button::selectable(false, &label).truncate())
                            .on_hover_text(&label)
                            .clicked()
                        {
                            // Clear an old selection even if the new one closed.
                            options.set_window(None);
                            options.follow_games = false;
                            if !options.window_only {
                                reset_hdr(ui.ctx(), options);
                            }
                            options.window_only = true;
                            ui.data_mut(|data| data.remove::<String>(error_key));
                            match choice.clone().select() {
                                Ok(target) => {
                                    options.set_window(Some(target));
                                }
                                Err(e) => ui
                                    .data_mut(|data| data.insert_temp(error_key, format!("{e:#}"))),
                            }
                            changed = true;
                            ui.close();
                        }
                    }
                }
            }
        });
    if popup.inner.is_none() {
        ui.data_mut(|data| data.remove::<Candidates>(key));
    }
    if options.window.is_some() && flat(ui, "Clear").clicked() {
        options.set_window(None);
        options.follow_games = false;
        changed = true;
    }
    if options.window.is_none()
        && let Some(error) = ui.data(|data| data.get_temp::<String>(error_key))
    {
        status(ui, &error, Tone::Error);
    }
    hdr_note(ui, options);
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_source_says_that_hdr_was_turned_off() {
        let ctx = Context::default();
        let flagged = || {
            ctx.data(|d| d.get_temp::<bool>(Id::new(HDR_RESET)))
                .is_some()
        };
        let mut options = Options::default();
        reset_hdr(&ctx, &mut options);
        assert!(!flagged());
        options.hdr_screenshots = true;
        reset_hdr(&ctx, &mut options);
        assert!(flagged() && !options.hdr && !options.hdr_screenshots);
    }
}
