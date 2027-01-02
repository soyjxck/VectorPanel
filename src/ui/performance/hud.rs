//! The desktop HUD has no focus or input. Its size follows the selected,
//! currently available measurements, including when NVML is unavailable.
use super::screens::{Geometry, Screens};
use super::{
    charts::{Metric, spark},
    *,
};
use crate::performance::frames::Stats;
use serde::{Deserialize, Serialize};

const METRICS: [Metric; 6] = [
    Metric::Utilization,
    Metric::Temperature,
    Metric::Power,
    Metric::Memory,
    Metric::Clock,
    Metric::Fans,
];
const FRAME_FIELDS: [&str; 3] = ["FPS", "Frame time", "1% low"];
const EXTRA_FIELDS: [&str; 3] = ["0.1% low", "To render", "To display"];
const SYSTEM_FIELDS: [&str; 5] = [
    "CPU usage",
    "CPU clock",
    "RAM used",
    "CPU temp",
    "CPU power",
];

impl Readings {
    pub(super) fn labels(&self) -> impl Iterator<Item = (&'static str, Option<String>)> {
        SYSTEM_FIELDS.into_iter().zip([
            self.load.map(|v| format!("{v:.0}%")),
            self.mhz.map(|v| format!("{v:.0} MHz")),
            self.ram_gib.map(|v| format!("{v:.1} GiB")),
            self.temperature.map(|v| format!("{v:.0} °C")),
            self.power.map(|v| format!("{v:.0} W")),
        ])
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct Appearance {
    font: u8,
    opacity: u8,
    inset: [u8; 2],
    accent: [u8; 3],
    text: [u8; 3],
}

impl Default for Appearance {
    fn default() -> Self {
        Self {
            font: 15,
            opacity: 100,
            inset: [18, 18],
            accent: [ACCENT.r(), ACCENT.g(), ACCENT.b()],
            text: [242, 245, 240],
        }
    }
}

impl Appearance {
    fn scale(self) -> f32 {
        f32::from(self.font.clamp(11, 24)) / 15.
    }

    fn controls(&mut self, ui: &mut Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.label("Text size");
            ui.add(DragValue::new(&mut self.font).range(11..=24).suffix(" pt"));
            ui.label("Background");
            ui.add(DragValue::new(&mut self.opacity).range(0..=100).suffix("%"));
        });
        ui.horizontal_wrapped(|ui| {
            ui.label("Accent");
            ui.color_edit_button_srgb(&mut self.accent);
            ui.label("Text");
            ui.color_edit_button_srgb(&mut self.text);
        });
        ui.horizontal_wrapped(|ui| {
            ui.label("Edge spacing");
            ui.add(
                DragValue::new(&mut self.inset[0])
                    .range(0..=160)
                    .prefix("X "),
            );
            ui.add(
                DragValue::new(&mut self.inset[1])
                    .range(0..=160)
                    .prefix("Y "),
            );
        });
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Corner {
    #[default]
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

impl Corner {
    const ALL: [Self; 4] = [
        Self::TopLeft,
        Self::TopRight,
        Self::BottomLeft,
        Self::BottomRight,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::TopLeft => "Top left",
            Self::TopRight => "Top right",
            Self::BottomLeft => "Bottom left",
            Self::BottomRight => "Bottom right",
        }
    }

    fn position(self, screen: Vec2, size: Vec2, inset: [u8; 2]) -> Pos2 {
        let space = (screen - size).max(Vec2::ZERO);
        let near = vec2(f32::from(inset[0]), f32::from(inset[1])).min(space);
        let far = space - near;
        pos2(
            if matches!(self, Self::TopRight | Self::BottomRight) {
                far.x
            } else {
                near.x
            },
            if matches!(self, Self::BottomLeft | Self::BottomRight) {
                far.y
            } else {
                near.y
            },
        )
    }

    fn pixels(self, screen: Geometry, size: Vec2, zoom: f32, inset: [u8; 2]) -> Pos2 {
        let scale = screen.scale * zoom;
        let local = self.position(screen.pixels.size() / scale, size, inset);
        (screen.pixels.min + local.to_vec2() * scale).round()
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Layout {
    pub(super) display: Option<String>,
    corner: Corner,
    frames: [bool; 3],
    extra: [bool; 3],
    generation: bool,
    dlss: bool,
    system: [bool; 5],
    appearance: Appearance,
    sensors: [bool; 6],
    graph: bool,
}

impl Default for Layout {
    fn default() -> Self {
        Self {
            display: None,
            corner: Corner::default(),
            frames: [true; 3],
            extra: [false; 3],
            generation: true,
            dlss: false,
            system: [false; 5],
            appearance: Appearance::default(),
            sensors: [true, true, true, true, false, false],
            graph: true,
        }
    }
}

impl Layout {
    /// Only sizes, spacing or colours differ. These change at every step of a
    /// drag.
    pub(super) fn restyled(&self, before: &Self) -> bool {
        *self != *before
            && *before
                == Self {
                    appearance: before.appearance,
                    ..self.clone()
                }
    }

    pub(super) fn controls(&mut self, ui: &mut Ui, screens: &Screens, cpu_sensors: bool) {
        card(ui)
            .inner_margin(Margin::symmetric(18, 10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 6.;
                ui.horizontal_wrapped(|ui| {
                    ui.label(heading("Overlay", 17.));
                    ComboBox::from_id_salt("performance-corner")
                        .selected_text(self.corner.label())
                        .show_ui(ui, |ui| {
                            for corner in Corner::ALL {
                                ui.selectable_value(&mut self.corner, corner, corner.label());
                            }
                        });
                    ui.checkbox(&mut self.graph, "History graph").on_hover_text(
                        "Shows frame time if selected and live, otherwise GPU usage when enabled.",
                    );
                    if flat_twice(ui, "Reset overlay", "Reset all overlay options?") {
                        *self = Self::default();
                    }
                });
                screens.picker(ui, &mut self.display);
                ui.horizontal_wrapped(|ui| {
                    for (show, name) in self.frames.iter_mut().zip(FRAME_FIELDS) {
                        ui.checkbox(show, name);
                    }
                    for (show, name) in self.extra.iter_mut().zip(EXTRA_FIELDS) {
                        ui.checkbox(show, name);
                    }
                    ui.checkbox(&mut self.generation, "Frame generation")
                        .on_hover_text("Shows Intel XeSS-FG and AMD AFMF labels from PresentMon.");
                    ui.checkbox(&mut self.dlss, "DLSS activity")
                        .on_hover_text("Shows NVIDIA driver feedback for the selected or followed game, including available presets and frame generation targets.");
                });
                ui.horizontal_wrapped(|ui| {
                    for (show, metric) in self.sensors.iter_mut().zip(METRICS) {
                        ui.checkbox(show, metric.name());
                    }
                });
                ui.horizontal_wrapped(|ui| {
                    for (show, name) in self.system.iter_mut().zip(SYSTEM_FIELDS) {
                        ui.checkbox(show, name);
                    }
                });
                let [.., temperature, power] = self.system;
                if (temperature || power) && !cpu_sensors {
                    ui.label(note(
                        "CPU temperature and power need Read RustBurner CPU sensors below.",
                    ));
                }
                self.appearance.controls(ui);
                ui.label(note("Native integrations show the first eight readings."));
            });
    }

    // The menu opens on the left. Leave one gutter on each side of the HUD.
    pub(super) fn menu_margins(&self, contents: Option<&Contents>) -> (f32, f32) {
        let Some(data) = contents else {
            return (18., 18.);
        };
        let occupied = 18. + f32::from(self.appearance.inset[1]) + data.size().y;
        match self.corner {
            Corner::TopLeft => (occupied, 18.),
            Corner::BottomLeft => (18., occupied),
            Corner::TopRight | Corner::BottomRight => (18., 18.),
        }
    }

    fn contents(
        &self,
        game: Option<(&str, &Stats)>,
        board: Option<&Sample>,
        history: &VecDeque<Sample>,
        system: Option<&Readings>,
        ngx: Option<(
            &crate::performance::frames::Game,
            crate::performance::ngx::Feedback,
        )>,
    ) -> Option<Contents> {
        let mut fields = Vec::new();
        let mut graph = Vec::new();
        let mut title = None;
        if let Some((name, stats)) = game {
            let values = [
                Some(format!("{:.1}", stats.fps)),
                Some(format!("{:.2} ms", stats.mean_ms)),
                stats.low.map(|n| format!("{n:.1} FPS")),
            ];
            for ((show, key), value) in self.frames.iter().zip(FRAME_FIELDS).zip(values) {
                if *show && let Some(value) = value {
                    fields.push((key, value));
                }
            }
            for ((show, key), value) in self.extra.iter().zip(EXTRA_FIELDS).zip([
                stats.point_one_low.map(|v| format!("{v:.1} FPS")),
                stats.render_ms.map(|v| format!("{v:.2} ms")),
                stats.display_ms.map(|v| format!("{v:.2} ms")),
            ]) {
                if *show && let Some(value) = value {
                    fields.push((key, value));
                }
            }
            if self.generation
                && let Some(kind) = stats.reported_generation()
            {
                fields.push(("Frame gen", kind.label().to_owned()));
            }
            if !fields.is_empty() {
                title = Some(name);
            }
            if self.graph && self.frames[1] {
                graph = charts::frame_graph(&stats.recent_ms).1;
            }
        }
        if self.dlss
            && let Some((target, reading)) = ngx
        {
            let values = dlss::live::hud(reading);
            if !values.is_empty() {
                title.get_or_insert(target.name.as_str());
                fields.extend(values);
            }
        }
        if let Some(board) = board {
            for (show, metric) in self.sensors.iter().zip(METRICS) {
                if *show && metric.value(board).is_some() {
                    fields.push((metric.name(), metric.label(board)));
                    title.get_or_insert(board.name.strip_prefix("NVIDIA ").unwrap_or(&board.name));
                }
            }
            if self.graph && graph.is_empty() && self.sensors[0] && board.gpu_percent.is_some() {
                graph = Metric::Utilization.graph(history, board);
            }
        }
        if let Some(system) = system {
            for (show, (key, value)) in self.system.iter().zip(system.labels()) {
                if *show && let Some(value) = value {
                    fields.push((key, value));
                    title.get_or_insert("System");
                }
            }
        }
        Some(Contents {
            appearance: self.appearance,
            title: title?.to_owned(),
            fields,
            graph,
        })
    }
}

pub(super) struct Contents {
    appearance: Appearance,
    title: String,
    fields: Vec<(&'static str, String)>,
    graph: Vec<Option<f32>>,
}

impl Contents {
    fn size(&self) -> Vec2 {
        vec2(
            22. + self.fields.len().min(3) as f32 * 106.,
            35. + self.fields.len().div_ceil(3) as f32 * 39.,
        ) * self.appearance.scale()
    }

    fn draw(&self, ui: &mut Ui) {
        let scale = self.appearance.scale();
        let [r, g, b] = self.appearance.accent;
        let accent = Color32::from_rgb(r, g, b);
        let [r, g, b] = self.appearance.text;
        let text = Color32::from_rgb(r, g, b);
        let p = ui.painter();
        let rect = ui.max_rect();
        let origin = rect.left_top();
        p.vline(
            rect.left() + 2. * scale,
            rect.y_range(),
            Stroke::new(4_f32 * scale, accent),
        );
        let graph_width = if self.graph.is_empty() {
            0.
        } else {
            (rect.width() * 0.35).min(104. * scale)
        };
        let clip = Rect::from_min_size(
            origin,
            vec2(rect.width() - graph_width - 14. * scale, 29. * scale),
        );
        p.with_clip_rect(clip).text(
            origin + vec2(13., 16.) * scale,
            Align2::LEFT_CENTER,
            &self.title,
            bold(13. * scale),
            accent,
        );
        if !self.graph.is_empty() {
            spark(
                p,
                Rect::from_min_max(
                    rect.right_top() + vec2(-graph_width - 10. * scale, 9. * scale),
                    rect.right_top() + vec2(-11., 23.) * scale,
                ),
                &self.graph,
                accent,
            );
        }
        for (i, (key, value)) in self.fields.iter().enumerate() {
            let pos =
                origin + vec2(13. + (i % 3) as f32 * 106., 37. + (i / 3) as f32 * 39.) * scale;
            p.text(
                pos,
                Align2::LEFT_CENTER,
                key,
                bold(11. * scale),
                text.gamma_multiply(0.78),
            );
            p.text(
                pos + vec2(0., 17. * scale),
                Align2::LEFT_CENTER,
                value,
                bold(15. * scale),
                text,
            );
        }
    }
}

impl State {
    pub(in crate::ui) fn write_game_stats(&self, pid: u32, out: &mut crate::game_overlay::Frame) {
        use crate::game_overlay as wire;
        if !self.overlay || self.beside_game {
            return;
        }
        // A monitor may be attached to another process. Never label that
        // process's FPS as the game being played.
        let game = self.game.readings_for(pid);
        let hud = self.active_hud();
        if game.is_none() && hud.frames[0] {
            out.flags |= wire::HUD | wire::LOCAL_FPS;
        }
        let fields = hud.contents(
            game,
            self.current().filter(|_| self.live()),
            &self.history,
            self.system_readings(),
            self.dlss.reading().filter(|(target, _)| target.pid == pid),
        );
        if let Some(data) = fields {
            out.flags |= wire::HUD;
            for (line, (name, value)) in out.hud.iter_mut().zip(&data.fields) {
                wire::put(line, &format!("{name}  {value}"));
            }
        }
        if out.flags & wire::HUD != 0 {
            if matches!(hud.corner, Corner::TopRight | Corner::BottomRight) {
                out.flags |= wire::RIGHT;
            }
            if matches!(hud.corner, Corner::BottomLeft | Corner::BottomRight) {
                out.flags |= wire::BOTTOM;
            }
        }
    }

    pub(super) fn overlay_contents(&self) -> Option<Contents> {
        self.active_hud().contents(
            self.game.readings(),
            self.current().filter(|_| self.live()),
            &self.history,
            self.system_readings(),
            self.dlss.reading(),
        )
    }

    pub(super) fn viewport(&mut self, ctx: &Context, hide: bool) {
        let Some(contents) = self.overlay_contents() else {
            return;
        };
        let id = ViewportId::from_hash_of("vectorpanel-performance-overlay");
        self.screens.refresh();
        let hud = self.active_hud();
        let screen = self.screens.geometry(hud.display.as_deref());
        let size = contents.size();
        let origin = hud
            .corner
            .pixels(screen, size, ctx.zoom_factor(), hud.appearance.inset);
        // The window manager multiplies position commands by the receiving window's
        // current scale. The main app can be on a third, differently scaled screen.
        let current = ctx
            .input(|i| {
                i.raw
                    .viewports
                    .get(&id)
                    .and_then(|v| v.native_pixels_per_point)
            })
            .unwrap_or_else(|| self.screens.geometry(None).scale);
        let builder = ViewportBuilder::default()
            .with_title("VectorPanel performance overlay")
            .with_transparent(true)
            .with_position(origin / (current * ctx.zoom_factor()))
            .with_inner_size(size)
            .with_capture_excluded(hide)
            .with_always_on_top()
            .with_active(false)
            .with_taskbar(false)
            .with_mouse_passthrough(true);
        ctx.show_viewport_deferred(id, builder, move |ctx, _| {
            // Windows can adjust both position and size when the viewport
            // crosses a DPI boundary. Reconcile from the HUD's own measurements
            // after the move, allowing a pixel for native rounding.
            let ppp = ctx.pixels_per_point();
            let (outer, inner) = ctx.input(|i| (i.viewport().outer_rect, i.viewport().inner_rect));
            if outer.is_some_and(|r| (r.min * ppp - origin).abs().max_elem() > 1.) {
                ctx.send_viewport_cmd(ViewportCommand::OuterPosition(origin / ppp));
            }
            if inner.is_some_and(|r| (r.size() - size).abs().max_elem() * ppp > 1.) {
                ctx.send_viewport_cmd(ViewportCommand::InnerSize(size));
            }
            // HUD opacity and contrast are independent of the desktop style.
            let bg = colors(true, false).well;
            let alpha = (u16::from(contents.appearance.opacity.min(100)) * 255 / 100) as u8;
            CentralPanel::default()
                .frame(Frame::NONE.fill(Color32::from_rgba_unmultiplied(
                    bg.r(),
                    bg.g(),
                    bg.b(),
                    alpha,
                )))
                .show(ctx, |ui| contents.draw(ui));
        });
        ctx.request_repaint_of(id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn in_game_fps_is_opt_in_and_uses_the_selected_corner() {
        use crate::game_overlay as wire;
        let mut s = State::default();
        let mut frame = wire::Frame::default();
        s.write_game_stats(42, &mut frame);
        assert_eq!(frame.flags, 0);
        s.toggle_overlay();
        s.hud.corner = Corner::BottomRight;
        s.write_game_stats(42, &mut frame);
        assert_eq!(
            frame.flags,
            wire::HUD | wire::LOCAL_FPS | wire::RIGHT | wire::BOTTOM
        );
        s.beside_game = true;
        let mut frame = wire::Frame::default();
        s.write_game_stats(42, &mut frame);
        assert_eq!(frame.flags, 0);
        s.beside_game = false;
        s.hud.frames[0] = false;
        s.write_game_stats(42, &mut frame);
        assert_eq!(frame.flags, 0);
    }

    #[test]
    fn only_style_changes_wait_for_the_end_of_a_drag() {
        let before = Layout::default();
        let mut after = before.clone();
        assert!(!after.restyled(&before));
        after.appearance.accent[0] ^= 1;
        assert!(after.restyled(&before));
        after.graph = !after.graph;
        assert!(!after.restyled(&before));
    }

    #[test]
    fn settings_wrap_inside_narrow_menu_and_desktop_page() {
        let ctx = Context::default();
        install(&ctx);
        let mut state = State::default();
        let widths = [285., 300., 410., 800.];
        // Following hides the PresentMon path, the game picker and its buttons.
        for (width, follow) in widths.into_iter().flat_map(|w| [(w, true), (w, false)]) {
            state.game.automatic = follow;
            state.hud.system = [follow; 5];
            state.hud.display = (width == 300.).then(|| "missing".to_owned());
            state.game.path = Some(std::path::PathBuf::from(
                r"F:\Games\PresentMon\A folder with a very long name\PresentMon-2.5.1-x64.exe",
            ));
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 900.))),
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                CentralPanel::default().show(ctx, |ui| {
                    let width = ui.available_width();
                    state.game_controls(ui);
                    state.overlay_controls(ui);
                    assert!(!state.overlay && !state.game.monitoring());
                    assert!(
                        ui.min_rect().width() <= width + 1.,
                        "controls used {} of {width} points",
                        ui.min_rect().width()
                    );
                });
            });
        }
    }

    #[test]
    fn all_corners_preserve_margin_as_fields_change() {
        let screen = vec2(1920., 1080.);
        let size = vec2(300., 100.);
        assert_eq!(
            Corner::ALL.map(|c| c.position(screen, size, Appearance::default().inset)),
            [
                pos2(18., 18.),
                pos2(1602., 18.),
                pos2(18., 962.),
                pos2(1602., 962.)
            ]
        );
    }

    #[test]
    fn destination_scale_applies_to_insets_and_size_but_never_the_monitor_origin() {
        let screen = Geometry {
            pixels: Rect::from_min_size(pos2(1920., -1440.), vec2(2560., 1440.)),
            scale: 1.5,
        };
        let size = vec2(300., 100.);
        assert_eq!(
            Corner::ALL.map(|c| c.pixels(screen, size, 1., Appearance::default().inset)),
            [
                pos2(1947., -1413.),
                pos2(4003., -1413.),
                pos2(1947., -177.),
                pos2(4003., -177.)
            ]
        );
        assert_eq!(
            Corner::BottomRight.pixels(screen, size, 2., Appearance::default().inset),
            pos2(3526., -354.)
        );
    }

    #[test]
    fn menu_avoids_only_visible_left_hand_stats() {
        let mut hud = Layout::default();
        let data = Contents {
            appearance: Default::default(),
            title: "Game".into(),
            fields: vec![("FPS", "60".into()); 9],
            graph: vec![],
        };
        assert_eq!(hud.menu_margins(None), (18., 18.));
        assert_eq!(hud.menu_margins(Some(&data)), (188., 18.));
        hud.appearance.inset[1] = 30;
        assert_eq!(hud.menu_margins(Some(&data)), (200., 18.));
        hud.appearance.inset[1] = 18;
        hud.corner = Corner::BottomLeft;
        assert_eq!(hud.menu_margins(Some(&data)), (18., 188.));
        hud.corner = Corner::TopRight;
        assert_eq!(hud.menu_margins(Some(&data)), (18., 18.));
    }

    #[test]
    fn skips_absent_fields_and_can_show_game_data_without_nvml() {
        let mut hud = Layout::default();
        let empty = VecDeque::new();
        let board = Sample {
            gpu_percent: Some(0),
            ..Default::default()
        };
        let data = hud
            .contents(None, Some(&board), &empty, None, None)
            .unwrap();
        assert_eq!(data.fields, [("GPU usage", "0%".into())]);
        hud.sensors[0] = false;
        assert!(
            hud.contents(None, Some(&board), &empty, None, None)
                .is_none()
        );
        let stats = Stats {
            generation: None,
            point_one_low: None,
            render_ms: None,
            display_ms: None,
            fps: 100.,
            mean_ms: 10.,
            low: None,
            samples: 20,
            recent_ms: vec![10., 10.],
            received: Instant::now(),
        };
        let game = Some(("game.exe", &stats));
        let data = hud.contents(game, None, &empty, None, None).unwrap();
        assert_eq!(
            data.fields,
            [("FPS", "100.0".into()), ("Frame time", "10.00 ms".into())]
        );
        assert_eq!(data.graph.len(), 2);
        hud.frames = [false, false, true];
        assert!(hud.contents(game, None, &empty, None, None).is_none());
        let mut stats = stats;
        stats.generation = Some((
            crate::performance::frames::Generation::IntelXeSS,
            Instant::now(),
        ));
        let game = Some(("game.exe", &stats));
        let data = hud.contents(game, None, &empty, None, None).unwrap();
        assert_eq!(data.fields, [("Frame gen", "Intel XeSS-FG".into())]);
        hud.generation = false;
        assert!(hud.contents(game, None, &empty, None, None).is_none());
    }
}
