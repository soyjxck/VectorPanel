use super::*;
use ngx::{Feedback, Phase, Status};

impl Panel {
    pub(in crate::ui::performance) fn tick(
        &mut self,
        ctx: &Context,
        game: &game::Panel,
        visible: bool,
    ) {
        // A benchmark remains pinned through Alt+Tab. Never mix the frame
        // measurements of one process with override feedback from another.
        let target = if !visible || cfg!(any(test, feature = "ui-smoke-test")) {
            None
        } else if !game.monitoring() && (self.follow || game.following()) {
            self.foreground.as_ref()
        } else {
            game.selected_game()
        };
        let Some(target) = target else {
            self.monitor = None;
            self.start_error = None;
            return;
        };
        if self.monitor.as_ref().is_none_or(|m| m.game != *target) && self.start_error.is_none() {
            self.monitor = match ngx::Monitor::start(target.clone()) {
                Ok(monitor) => Some(monitor),
                Err(e) => {
                    self.start_error = Some(format!("Could not start DLSS monitoring. {e}"));
                    None
                }
            };
        }
        if let Some(monitor) = &self.monitor {
            ctx.request_repaint_after(if monitor.status() == Status::Reading {
                Duration::from_millis(100)
            } else {
                Duration::from_secs(1)
            });
        }
    }

    pub(in crate::ui::performance) fn reading(&self) -> Option<(&Game, Feedback)> {
        let monitor = self.monitor.as_ref()?;
        match monitor.status() {
            Status::Report(info) => Some((&monitor.game, info)),
            _ => None,
        }
    }

    pub(super) fn live(&mut self, ui: &mut Ui, game: &game::Panel) {
        ui.label(heading("DLSS activity", 17.));
        if game.monitoring() {
            ui.label(note("Following the frame monitor’s process."));
        } else if game.following() {
            ui.label(note("Following the foreground game."));
        } else {
            ui.checkbox(&mut self.follow, "Follow foreground games for DLSS")
                .on_hover_text("Track a recognised game without starting PresentMon. A running benchmark takes priority.");
        }
        self.tick(ui.ctx(), game, true);
        if let Some(error) = &self.start_error {
            status(ui, error, Tone::Error);
            if flat(ui, "Retry DLSS").clicked() {
                self.start_error = None;
            }
            return;
        }
        let Some(monitor) = &self.monitor else {
            ui.label(note(if game.following() || self.follow {
                "Waiting for a recognised game."
            } else {
                "Choose a running game above or enable foreground tracking."
            }));
            return;
        };
        let target = format!("{}  ·  PID {}", monitor.game.name, monitor.game.pid);
        ui.add(Label::new(note(&target)).truncate())
            .on_hover_text(&target);
        let state = monitor.status();
        match state {
            Status::Report(feedback) => details(ui, feedback),
            Status::Reading => {
                ui.label(note("Reading NVIDIA driver feedback…"));
            }
            Status::NoFeedback => {
                ui.label(note("NVIDIA has no override feedback for this process. In-game DLSS activity is unknown."));
            }
            Status::GameUnavailable => {
                ui.label(note(
                    "The selected game closed or is inaccessible. Select a running game.",
                ));
            }
            Status::Unavailable => {
                ui.label(note("The NVIDIA driver does not expose NGX feedback. Requires a compatible R570 or newer driver."));
            }
            Status::Stale => {
                ui.label(note("Waiting for fresh DLSS feedback."));
            }
            Status::Failed(code) => {
                ui.label(note(format!(
                    "Could not read DLSS feedback (NVAPI {code})."
                )));
            }
        }
        if matches!(
            state,
            Status::Unavailable | Status::Failed(_) | Status::GameUnavailable
        ) && flat(ui, "Retry DLSS").clicked()
        {
            self.monitor = None;
        }
    }
}

fn phase(value: Phase) -> &'static str {
    match value {
        Phase::Unknown => "Unknown",
        Phase::Available => "Library found",
        Phase::Initialized => "Initialised",
        Phase::Enabled => "Enabled",
        Phase::Loaded => "DLL loaded",
        Phase::Selected => "DLL selected",
        Phase::Created => "Created",
        Phase::Evaluated => "Evaluated",
        Phase::Error(error) => error,
    }
}

fn preset(id: u32) -> String {
    match id {
        0 | 0x00fffffe => "Default".into(),
        0x00ffffff => "Latest".into(),
        1..=26 => char::from(b'A' + id as u8 - 1).to_string(),
        _ => format!("#{id}"),
    }
}

// Runtime values use NVSDK_NGX_PerfQuality_Value and sl::DLSSGMode.
// These differ from the profile DWORDs in NvApiDriverSettings.h.
fn quality(id: u32) -> &'static str {
    match id {
        0 => "Performance",
        1 => "Balanced",
        2 => "Quality",
        3 => "Ultra Performance",
        4 => "Ultra Quality",
        5 => "DLAA",
        _ => "Unknown",
    }
}
fn fg_mode(id: u32) -> &'static str {
    match id {
        0 => "Off",
        1 => "Fixed",
        2 => "Auto",
        3 => "Dynamic",
        _ => "Unknown",
    }
}

fn details(ui: &mut Ui, reading: Feedback) {
    let Feedback { sr, rr, fg, .. } = reading;
    for (name, state) in [
        ("Super Resolution", sr),
        ("Ray Reconstruction", rr),
        ("Frame Generation", fg),
    ] {
        ui.horizontal_wrapped(|ui| {
            ui.label(name);
            let tone = match state {
                Phase::Evaluated => Tone::Success,
                Phase::Error(_) => Tone::Warning,
                _ => Tone::Muted,
            };
            badge(ui, phase(state), tone);
        });
    }
    ui.horizontal_wrapped(|ui| {
        if let Some(id) = reading.preset {
            ui.label(format!("SR/RR preset {}", preset(id)));
        }
        if let Some(id) = reading.mode {
            ui.label(format!("Mode {} ({id})", quality(id)));
        }
        if reading.dlaa && reading.mode != Some(5) {
            ui.label("DLAA override");
        }
        if let Some(scale) = reading.scale {
            ui.label(format!("Scale ratio {scale:.3}"));
        }
    });
    ui.horizontal_wrapped(|ui| {
        if let Some(id) = reading.fg_preset {
            ui.label(format!("FG preset {}", preset(id)));
        }
        if let Some(id) = reading.fg_mode {
            ui.label(format!("FG mode {} ({id})", fg_mode(id)));
        }
        if let Some(count) = reading.fg_count_target {
            ui.label(format!("FG target count {count}"));
        }
    });
    ui.label(note("NVIDIA can select a DLL before the game uses it. Evaluated means the driver reported running the feature. Feedback can persist between frames."));
    if reading.fg_count_target.is_some() {
        ui.label(note(
            "The FG target count does not measure delivered frames.",
        ));
    }
}

pub(in crate::ui::performance) fn hud(reading: Feedback) -> Vec<(&'static str, String)> {
    let mut fields = Vec::new();
    for (key, state) in [
        ("DLSS SR", reading.sr),
        ("DLSS RR", reading.rr),
        ("DLSS FG", reading.fg),
    ] {
        if state != Phase::Unknown {
            fields.push((
                key,
                if matches!(state, Phase::Error(_)) {
                    "Error"
                } else {
                    phase(state)
                }
                .into(),
            ));
        }
    }
    if let Some(id) = reading.preset {
        fields.push(("SR/RR preset", preset(id)));
    }
    if let Some(id) = reading.mode {
        let mode = match id {
            3 => "Ultra Perf.",
            4 => "Ultra Qual.",
            _ => quality(id),
        };
        fields.push(("DLSS mode", mode.into()));
    } else if reading.dlaa {
        fields.push(("DLSS mode", "DLAA".into()));
    }
    if let Some(id) = reading.fg_mode {
        fields.push(("FG mode", fg_mode(id).into()));
    }
    if let Some(count) = reading.fg_count_target {
        fields.push(("FG target", count.to_string()));
    }
    fields
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nvidia_sample_only_evaluated_super_resolution() {
        // Observed on the 310.9.16 DX12 sample. Performance and Optimal
        // were the sample's own settings, with no driver overrides for them.
        let data = Feedback {
            sr: Phase::Evaluated,
            rr: Phase::Selected,
            fg: Phase::Selected,
            preset: Some(13),
            mode: None,
            dlaa: false,
            scale: None,
            fg_preset: None,
            fg_mode: None,
            fg_count_target: None,
        };
        assert_eq!(
            hud(data),
            [
                ("DLSS SR", "Evaluated".into()),
                ("DLSS RR", "DLL selected".into()),
                ("DLSS FG", "DLL selected".into()),
                ("SR/RR preset", "M".into()),
            ]
        );
        assert_eq!(data.fg.evaluated(), None);
        assert_eq!(data.rr.evaluated(), None);
    }

    #[test]
    fn runtime_labels_and_counts_are_separate_from_profile_encodings() {
        assert_eq!(quality(3), "Ultra Performance");
        assert_eq!(quality(5), "DLAA");
        assert_eq!(fg_mode(0), "Off");
        assert_eq!(fg_mode(3), "Dynamic");
        assert_eq!(fg_mode(999), "Unknown");
        assert_eq!(preset(13), "M");
        let data = Feedback {
            sr: Phase::Evaluated,
            rr: Phase::Unknown,
            fg: Phase::Created,
            preset: Some(11),
            mode: Some(2),
            dlaa: false,
            scale: Some(0.66),
            fg_preset: Some(1),
            fg_mode: Some(1),
            fg_count_target: Some(3),
        };
        let fields = hud(data);
        assert!(fields.contains(&("FG target", "3".to_owned())));
        assert!(fields.contains(&("SR/RR preset", "K".to_owned())));
        assert!(!fields.iter().any(|(k, _)| *k == "DLSS RR"));
        assert!(fields.contains(&("DLSS FG", "Created".to_owned())));
    }
}
