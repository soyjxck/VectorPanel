//! Independent playback and microphone opt-ins for recording and instant replay.
use super::theme::*;
use crate::capture::{Options, audio};
use crate::widgets::*;

#[derive(Clone)]
enum Inputs {
    Loading,
    Ready(Vec<(String, String)>),
    Failed(String),
}

fn refresh(ctx: &Context, key: Id) {
    ctx.data_mut(|data| data.insert_temp(key, Inputs::Loading));
    let worker = ctx.clone();
    if let Err(error) = std::thread::Builder::new()
        .name("audio-inputs".into())
        .spawn(move || {
            let result = match audio::endpoints() {
                Ok(inputs) => Inputs::Ready(inputs),
                Err(e) => Inputs::Failed(format!("Cannot list Windows inputs. {e:#}")),
            };
            worker.data_mut(|data| data.insert_temp(key, result));
            worker.request_repaint();
        })
    {
        ctx.data_mut(|data| data.insert_temp(key, Inputs::Failed(error.to_string())));
    }
}

fn input_picker(ui: &mut Ui, mic: &mut audio::Mic) -> bool {
    if cfg!(any(test, feature = "ui-smoke-test")) {
        return false;
    }
    let key = ui.make_persistent_id("microphone-inputs");
    let Some(state) = ui.data(|data| data.get_temp::<Inputs>(key)) else {
        refresh(ui.ctx(), key);
        return false;
    };
    let mut changed = false;
    let mut warning = None;
    ui.horizontal_wrapped(|ui| {
        match state {
            Inputs::Loading => {
                ui.spinner();
                ui.label(note("Finding inputs…"));
                return;
            }
            Inputs::Failed(error) => warning = Some(error),
            Inputs::Ready(inputs) => {
                let default = "Windows default";
                let name = mic.endpoint.as_ref().map_or(default, |saved| {
                    inputs
                        .iter()
                        .find(|(id, _)| id == saved)
                        .map_or("Unavailable input", |(_, label)| label.as_str())
                });
                ComboBox::from_id_salt("capture-input")
                    .width((ui.available_width() - 110.).clamp(140., 400.))
                    .truncate()
                    .selected_text(name)
                    .show_ui(ui, |ui| {
                        changed |= ui
                            .selectable_value(&mut mic.endpoint, None, default)
                            .changed();
                        for (id, label) in &inputs {
                            changed |= ui
                                .selectable_value(&mut mic.endpoint, Some(id.clone()), label)
                                .on_hover_text(label)
                                .changed();
                        }
                    });
                if inputs.is_empty() {
                    warning = Some(
                        "No input found. Connect a mic and refresh, or turn off mic capture."
                            .into(),
                    );
                } else if mic
                    .endpoint
                    .as_ref()
                    .is_some_and(|saved| !inputs.iter().any(|(id, _)| id == saved))
                {
                    warning = Some(
                        "Input unavailable. Reconnect it or choose another microphone.".into(),
                    );
                }
            }
        }
        if regular(ui, "Refresh").clicked() {
            refresh(ui.ctx(), key);
        }
    });
    if let Some(message) = warning {
        status(ui, &message, Tone::Warning);
    }
    changed
}

fn gain(ui: &mut Ui, label: &str, level: &mut u16) -> bool {
    if ui.available_width() < 360. {
        ui.vertical(|ui| {
            ui.label(heading(label, 15.));
            ui.spacing_mut().slider_width = (ui.available_width() - 86.).max(80.);
            ui.add(Slider::new(level, 1..=200).suffix("%")).changed()
        })
        .inner
    } else {
        slider(ui, label, level, 1..=200, "%")
    }
}

pub(super) fn show(ui: &mut Ui, options: &mut Options) -> bool {
    ui.label(heading("Sound sources", 17.));
    let mut changed = if options.window_only {
        let changed = toggle(ui, &mut options.game_audio, "Record game audio").changed();
        ui.label(note("Includes the selected app and its child processes. Other windows in the same app can be heard. Requires Windows build 20348 or later."));
        changed
    } else {
        let changed = toggle(ui, &mut options.system_audio, "Record system audio").changed();
        ui.label(note("Includes all sound from the default Windows output, including calls and notifications."));
        changed
    };
    if options.playback() {
        let label = if options.window_only {
            "Game gain"
        } else {
            "System gain"
        };
        changed |= gain(ui, label, &mut options.system_gain);
    }
    rule(ui);
    let mic = &mut options.mic;
    changed |= toggle(ui, &mut mic.enabled, "Record microphone").changed();
    if mic.enabled {
        changed |= input_picker(ui, mic);
        changed |= gain(ui, "Microphone gain", &mut mic.gain);
        ui.horizontal_wrapped(|ui| {
            ui.label(heading("Push to talk", 15.));
            ComboBox::from_id_salt("push-to-talk")
                .width(ui.available_width().clamp(120., 160.))
                .selected_text(mic.activation.label())
                .show_ui(ui, |ui| {
                    for mode in audio::Activation::ALL {
                        changed |= ui
                            .selectable_value(&mut mic.activation, mode, mode.label())
                            .changed();
                    }
                });
        });
        if mic.push_to_talk() {
            ui.label(note("Hold the selected key to talk. Muting overrides the key. Games still receive the key press."));
            let game = options.window.as_ref().filter(|_| options.window_only);
            if audio::keys_hidden(game) {
                status(
                    ui,
                    "The game or the app in front runs as administrator, so Windows hides the key from VectorPanel. Turn push to talk off and use mute instead.",
                    Tone::Warning,
                );
            }
        } else {
            ui.label(note("Each recording and replay starts with the mic live. Mute it from Capture or the overlay."));
        }
    }
    if mic.enabled && options.playback() {
        changed |= toggle(ui, &mut options.separate_mic, "Separate microphone track").changed();
        ui.label(note(if options.separate_mic {
            "Record two stereo tracks. The first plays by default. Use an editor to mix in the microphone."
        } else {
            "Mix both sources into one stereo track."
        }));
    }
    if options.mic.enabled || options.playback() {
        ui.label(note("Audio requires FFmpeg with AAC support."));
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audio_toggles_only_the_selected_playback_source() {
        for (window_only, width) in [(true, 284.), (false, 410.), (true, 800.)] {
            let mut options = Options {
                window_only,
                ..Options::default()
            };
            options.mic.enabled = true;
            let ctx = Context::default();
            install(&ctx);
            let mut changed = false;
            for pressed in [None, Some(true), Some(false)] {
                let pos = pos2(18., 42.);
                let mut input = RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 1300.))),
                    ..Default::default()
                };
                input.events.push(Event::PointerMoved(pos));
                if let Some(pressed) = pressed {
                    input.events.push(Event::PointerButton {
                        pos,
                        button: PointerButton::Primary,
                        pressed,
                        modifiers: Modifiers::NONE,
                    });
                }
                let _ = ctx.run(input, |ctx| {
                    CentralPanel::default().frame(Frame::NONE).show(ctx, |ui| {
                        changed |= show(ui, &mut options);
                        assert!(
                            ui.min_rect().width() <= width + 1.,
                            "Expected {width} points or less, got {}",
                            ui.min_rect().width()
                        );
                    });
                });
            }
            assert!(changed && options.mic.enabled);
            assert_eq!(options.game_audio, window_only);
            assert_eq!(options.system_audio, !window_only);
        }
    }
}
