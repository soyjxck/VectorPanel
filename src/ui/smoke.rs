//! Optional read-only smoke run. Capture only this app's framebuffer and exit.
use super::*;
use eframe::icon_data::IconDataExt;

#[derive(Default)]
pub(super) struct Smoke {
    frame: u32,
    waiting: bool,
    global_dsr: bool,
}

impl App {
    pub(super) fn capture(&mut self, ctx: &Context) {
        ctx.request_repaint_after(Duration::from_millis(40));
        if self.driver.task().is_some() || self.page == Page::Programs && !self.programs.ready() {
            return;
        }
        self.smoke.frame += 1;
        if self.smoke.frame < if self.page == Page::Programs { 22 } else { 5 } {
            return;
        }
        if !self.smoke.waiting {
            ctx.send_viewport_cmd(ViewportCommand::Screenshot(Default::default()));
            self.smoke.waiting = true;
        }
        let screen = ctx.input(|input| {
            input.events.iter().find_map(|evt| match evt {
                Event::Screenshot { image, .. } => Some(image.clone()),
                _ => None,
            })
        });
        if let Some(img) = screen {
            let icon = IconData {
                width: img.width() as u32,
                height: img.height() as u32,
                rgba: img.as_raw().to_vec(),
            };
            let mut dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target/ui-smoke");
            let light = ctx.theme() == Theme::Light;
            if light {
                dir.push("light");
            }
            if std::env::var_os("VECTOR_PANEL_COMPACT").is_some() {
                dir.push("compact");
            }
            let name = if self.editor.review {
                "Review".to_owned()
            } else if self.page == Page::Preferences {
                self.preferences.smoke_name()
            } else if self.page == Page::Capture {
                self.overlay.smoke_name().unwrap_or_else(|| {
                    if self.capture_tab == capture::Tab::Video && self.capture.options.window_only {
                        "CaptureWindow".into()
                    } else {
                        format!("Capture{:?}", self.capture_tab)
                    }
                })
            } else if self.page == Page::Presets {
                self.presets.smoke_name().into()
            } else if self.page == Page::Layout {
                self.layout.smoke_name()
            } else if self.page == Page::Settings
                && self.editor.group == Some(crate::profiles::Group::Dsr)
            {
                if self.smoke.global_dsr {
                    "GlobalDSR".into()
                } else {
                    "GameDSR".into()
                }
            } else if self.page == Page::Settings && self.editor.group.is_some() {
                "DLSS".into()
            } else if self.page == Page::Displays && self.displays.tab == 1 {
                "Colour".into()
            } else if self.page == Page::Displays && self.displays.tab == 2 {
                "Desktop".into()
            } else if self.page == Page::Displays && self.displays.tab == 3 {
                self.dsr.smoke_name().into()
            } else if self.page == Page::Displays && self.displays.tab == 4 {
                "More".into()
            } else {
                format!("{:?}", self.page)
            };
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(
                dir.join(format!("{name}.png")),
                icon.to_png_bytes().unwrap(),
            )
            .unwrap();
            // Switch the current screen in place, without persisting a preference.
            self.backdrop = theme::set_mode(ctx, !light);
            if !light {
                self.smoke.frame = 0;
                self.smoke.waiting = false;
                return;
            }
            let global_dsr = self.smoke.global_dsr;
            self.smoke = Smoke::default();
            match self.page {
                Page::Drivers => self.go(Page::Settings),
                Page::Settings if self.editor.group.is_none() && !self.editor.review => {
                    self.editor.group = Some(crate::profiles::Group::Dsr);
                    self.smoke.global_dsr = true;
                }
                Page::Settings if global_dsr => {
                    self.editor.group = None;
                    self.go(Page::Programs);
                }
                Page::Programs => {
                    if let Some((name, snap)) = self.programs.sample() {
                        self.editor.open(name, snap);
                    }
                    self.editor.group = Some(crate::profiles::Group::Dlss);
                    if self.editor.current.as_ref().is_some_and(|s| {
                        s.settings
                            .iter()
                            .any(|v| v.id == nvidia_profile_sys::NGX_DLSS_SR_MODE_ID as u32)
                    }) {
                        self.page = Page::Settings;
                    } else {
                        self.page = Page::Settings;
                        self.editor.group = Some(crate::profiles::Group::Dsr);
                    }
                }
                Page::Settings if self.editor.group == Some(crate::profiles::Group::Dsr) => {
                    self.editor = Default::default();
                    self.go(Page::Displays);
                }
                Page::Settings if !self.editor.review => {
                    // Exercise linked edits only in the UI. Never call apply.
                    let snap = self.editor.current.as_ref().unwrap();
                    let id =
                        nvidia_profile_sys::NGX_DLSS_SR_OVERRIDE_RENDER_PRESET_SELECTION_ID as u32;
                    let val = if snap.settings.iter().any(|s| s.id == id && s.value == 11) {
                        13
                    } else {
                        11
                    };
                    self.editor
                        .draft
                        .stage(
                            snap,
                            &mut self.editor.changes,
                            &[(id, draft::Action::Set(val))],
                        )
                        .unwrap();
                    self.editor.review = true;
                }
                Page::Settings => {
                    self.editor.changes.clear();
                    self.editor.draft = Default::default();
                    self.editor.review = false;
                    self.editor.group = Some(crate::profiles::Group::Dsr);
                }
                Page::Displays if self.displays.tab == 3 && self.dsr.next_smoke_tab() => {}
                Page::Displays if self.displays.tab < 4 => self.displays.tab += 1,
                Page::Displays => self.go(Page::Layout),
                Page::Layout if self.layout.next_smoke_tab() => {}
                Page::Layout => self.go(Page::Video),
                Page::Video => self.go(Page::Performance),
                Page::Performance => {
                    self.capture.options.window_only = false;
                    self.go(Page::Capture);
                }
                Page::Capture
                    if self.capture_tab == capture::Tab::Video
                        && !self.capture.options.window_only =>
                {
                    // Exercise the unbound window mode without enumerating windows.
                    self.capture.options.window_only = true;
                }
                Page::Capture if self.capture_tab.next() => {}
                Page::Capture if self.overlay.next_smoke_view() => {}
                Page::Capture => {
                    self.programs.preset = crate::catalog::by_name("Cyberpunk 2077");
                    self.go(Page::Presets);
                }
                Page::Presets if self.presets.next_smoke_view() => {}
                Page::Presets => self.go(Page::Backups),
                Page::Backups => self.go(Page::Preferences),
                Page::Preferences if self.preferences.next_smoke_tab() => {}
                Page::Preferences => self.go(Page::Updates),
                Page::Updates => ctx.send_viewport_cmd(ViewportCommand::Close),
            }
        }
    }
}
