//! A short-lived, standalone confirmation. No tray icon, background tasks or
//! shared draft. Only the regular profile editor can save changes to DRS.
use super::presets::Panel;
use super::{
    editor::{Editor, unavailable},
    theme::{self, *},
};
use crate::widgets::*;
use anyhow::Result;
use serde_json::Value;

impl super::App {
    pub(super) fn review_capture(&mut self, ctx: &Context, action: crate::tray::Action) {
        use crate::{capture::Mode, tray::Action::*};
        let opts = &self.capture.options;
        let no_window = matches!(action, ReviewRecord | ReviewReplay)
            && !self.capture_active()
            && opts.window_only
            && opts.window.is_none();
        let (label, available) = match action {
            ReviewRecord => (
                "Start recording",
                !self.capture.mode().is_some_and(Mode::recording)
                    && self.capture.configured()
                    && self.capture.can_toggle(),
            ),
            ReviewReplay => (
                "Start instant replay",
                !self.capture.mode().is_some_and(Mode::replaying)
                    && self.capture.configured()
                    && self.capture.can_toggle(),
            ),
            ReviewSave => ("Save replay", self.capture.ready_to_save()),
            ReviewStop => ("Stop all capture", self.capture_active()),
            _ => {
                self.capture_review = None;
                return;
            }
        };
        let available = available && !no_window;
        let mut accept = false;
        let mut cancel = false;
        let closed = modal(ctx, "capture-review", |ui| {
            ui.label(note("VectorPanel  /  Automation request"));
            ui.label(heading(format!("{label}?"), 21.));
            let opts = &self.capture.options;
            ui.label(opts.source_label());
            ui.label(note(format!(
                "{}  ·  {}  ·  {}",
                self.capture_label().unwrap_or("Idle"),
                if opts.playback() {
                    "Audio enabled"
                } else {
                    "Audio disabled"
                },
                self.capture.mic_status()
            )));
            if !opts.window_only {
                ui.label(note(
                    "Display capture can include private windows and notifications.",
                ));
            }
            if !available {
                status(
                    ui,
                    if no_window {
                        "Choose a game window on the Capture page first."
                    } else {
                        "This action is unavailable. Check your capture mode and encoder."
                    },
                    Tone::Warning,
                );
            }
            ui.horizontal(|ui| {
                cancel = regular(ui, "Cancel").clicked();
                accept = ui
                    .add_enabled_ui(available, |ui| primary(ui, label))
                    .inner
                    .clicked();
            });
        });
        if closed || cancel {
            self.capture_review = None;
        } else if available && accept {
            self.capture_review = None;
            let result = match action {
                ReviewRecord => self.capture.start(Mode::Record),
                ReviewReplay => self.capture.start(Mode::Replay),
                ReviewSave => self.capture.save_replay(),
                ReviewStop => {
                    self.capture.stop();
                    Ok(())
                }
                _ => unreachable!(),
            };
            if let Err(e) = result {
                self.capture.fail(e);
            }
            ctx.request_repaint();
        }
    }
}

struct Review {
    backdrop: Option<TextureHandle>,
    game: Option<Panel>,
    editor: Editor,
    driver: String,
    backup_only: bool,
    finished: bool,
}
impl Review {
    fn new(request: &Value, backdrop: Option<TextureHandle>) -> Self {
        let mut editor = Editor::default();
        let mut game = None;
        let mut backup_only = false;
        if request.get("game").is_some() {
            match game_plan(request) {
                Ok(panel) => game = Some(panel),
                Err(e) => editor.error = Some(format!("Could not review game settings. {e:#}")),
            }
        } else {
            match crate::automation::profile_plan(request) {
                Ok(plan) => {
                    backup_only = plan.backup_only;
                    editor.current = Some(plan.snapshot);
                    editor.changes = plan.changes;
                    editor.draft = plan.draft;
                    editor.skipped = plan.skipped;
                    editor.review = !backup_only && !editor.changes.is_empty();
                    if !backup_only && editor.changes.is_empty() {
                        editor.message = Some(if editor.skipped.is_empty() {
                            "The selected profile already matches this request.".into()
                        } else {
                            format!("Nothing to restore. {}", unavailable(&editor.skipped))
                        });
                    }
                }
                Err(e) => editor.error = Some(format!("Could not prepare this request. {e:#}")),
            }
        }
        Self {
            backdrop,
            game,
            editor,
            driver: crate::hardware::driver_version().unwrap_or_else(|_| "Unknown".into()),
            backup_only,
            finished: false,
        }
    }
}
impl crate::native::View for Review {
    fn update(&mut self, ctx: &Context) {
        self.editor.poll(ctx);
        let frame = if let Some(backdrop) = &self.backdrop {
            theme::paint_backdrop(ctx, backdrop);
            Frame::NONE
        } else {
            Frame::central_panel(&ctx.style())
        };
        CentralPanel::default().frame(frame.inner_margin(26)).show(ctx,|ui|{
            ui.label(heading("VectorPanel  /  Automation",19.));
            ui.add_space(16.);
            if self.editor.review || self.game.as_ref().is_some_and(Panel::reviewing) {return;}
            if let Some((message,tone))=self.game.as_ref().and_then(Panel::review_result) {
                status(ui,message,*tone);
            }else if self.editor.saving() {
                status(ui,"Saving driver settings…",Tone::Info);
            }else if let Some(e)=&self.editor.error {
                status(ui,e,Tone::Error);
            }else if let Some(m)=&self.editor.message {
                status(ui,m,Tone::Success);
            }else if self.backup_only && !self.finished{
                ui.label(heading("Back up this driver profile?",22.));
                if let Some(snap)=&self.editor.current{ui.label(&snap.profile);}
                ui.label(note("This request came from the CLI or an MCP client. The backup stays on this computer."));
                ui.add_space(12.);
                if primary(ui,"Save backup").clicked(){
                    self.finished=true;
                    match self.editor.backup(&self.driver,false){
                        Ok(())=>self.editor.message=Some("Saved to VectorPanel backups.".into()),
                        Err(e)=>self.editor.error=Some(format!("{e:#}")),
                    }
                }
            }
            if regular(ui,"Close").clicked(){ctx.send_viewport_cmd(ViewportCommand::Close);}
        });
        if let Some(game) = self.game.as_mut() {
            game.confirm(ctx);
            if !game.reviewing() && game.review_result().is_none() {
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
        } else if self.editor.review {
            self.editor.confirm(ctx, &self.driver);
            if !self.editor.review && !self.editor.saving() {
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
        }
    }
}

pub(crate) fn game_plan(request: &Value) -> Result<Panel> {
    Panel::proposed(request)
}

pub(crate) fn review(request: &Value) -> Result<()> {
    let request = request.clone();
    crate::native::run(
        "VectorPanel · Automation request",
        [590., 650.],
        [560., 600.],
        false,
        move |cc| {
            let (light, glass) = crate::automation::saved_appearance();
            let backdrop = theme::set_appearance(&cc.context, light, glass);
            Review::new(&request, glass.then_some(backdrop))
        },
    )
}
