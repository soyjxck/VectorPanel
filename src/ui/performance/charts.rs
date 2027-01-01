use super::*;

#[derive(Clone, Copy)]
pub(super) enum Metric {
    Utilization,
    Temperature,
    Power,
    Memory,
    Clock,
    Fans,
}

impl Metric {
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Utilization => "GPU usage",
            Self::Temperature => "Temperature",
            Self::Power => "Board power",
            Self::Memory => "Video memory",
            Self::Clock => "Graphics clock",
            Self::Fans => "Fan speed",
        }
    }

    pub(super) fn value(self, s: &Sample) -> Option<f32> {
        Some(match self {
            Self::Utilization => s.gpu_percent? as f32,
            Self::Temperature => s.temperature_c? as f32,
            Self::Power => s.power_mw? as f32 / 1000.,
            Self::Memory => s.memory_used_bytes? as f32 / 1_073_741_824.,
            Self::Clock => s.graphics_mhz? as f32,
            Self::Fans => s.fan_percent.iter().flatten().max().copied()? as f32,
        })
    }

    pub(super) fn label(self, board: &Sample) -> String {
        let Some(v) = self.value(board) else {
            return "—".into();
        };
        match self {
            Self::Utilization | Self::Fans => format!("{v:.0}%"),
            Self::Temperature => format!("{v:.0} °C"),
            Self::Power => format!("{v:.0} W"),
            Self::Memory => format!("{v:.1} GiB"),
            Self::Clock => format!("{v:.0} MHz"),
        }
    }

    fn subtitle(self, board: &Sample) -> Option<String> {
        match self {
            Self::Memory => Some(format!(
                "{:.1} GiB total",
                board.memory_total_bytes? as f64 / 1_073_741_824.
            )),
            Self::Clock => Some(format!("Memory  {} MHz", board.memory_mhz?)),
            Self::Fans if board.fan_percent.len() > 1 => Some(
                board
                    .fan_percent
                    .iter()
                    .map(|v| v.map_or_else(|| "—".into(), |v| format!("{v}%")))
                    .collect::<Vec<_>>()
                    .join("  ·  "),
            ),
            _ => None,
        }
    }

    pub(super) fn graph(self, history: &VecDeque<Sample>, board: &Sample) -> Vec<Option<f32>> {
        let scale = match self {
            Self::Power => board.power_limit_mw.unwrap_or(0) as f32 / 1000.,
            Self::Memory => board.memory_total_bytes.unwrap_or(0) as f32 / 1_073_741_824.,
            Self::Clock => 1000.,
            _ => 100.,
        };
        let high = history
            .iter()
            .filter_map(|s| self.value(s))
            .fold(scale.max(1.), f32::max);
        history
            .iter()
            .map(|s| self.value(s).map(|n| n / high))
            .collect()
    }
}

pub(super) fn frame_graph(values: &[f32]) -> (f32, Vec<Option<f32>>) {
    let peak = values.iter().copied().fold(0.0, f32::max);
    (
        peak,
        values.iter().map(|v| Some(v / peak.max(1.))).collect(),
    )
}

pub(super) fn spark(p: &Painter, rect: Rect, values: &[Option<f32>], color: Color32) {
    let step = rect.width() / (HISTORY - 1) as f32;
    let mut previous = None;
    for (i, v) in values.iter().enumerate() {
        let Some(value) = v else {
            previous = None;
            continue;
        };
        let point = pos2(
            rect.right() - (values.len() - i - 1) as f32 * step,
            rect.bottom() - value * rect.height(),
        );
        if let Some(prev) = previous {
            p.line_segment([prev, point], Stroke::new(1.8_f32, color));
        }
        if i == values.len() - 1 {
            p.circle_filled(point, 2.8, color);
        }
        previous = Some(point);
    }
}

impl State {
    pub(super) fn charts(&self, ui: &mut Ui, board: &Sample) {
        use Metric::*;
        for row in [[Utilization, Temperature, Power], [Memory, Clock, Fans]] {
            ui.columns(3, |cols| {
                for (ui, metric) in cols.iter_mut().zip(row) {
                    let text = metric.label(board);
                    let series = metric.graph(&self.history, board);
                    card(ui)
                        .inner_margin(Margin::symmetric(15, 12))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.spacing_mut().item_spacing.y = 3.;
                            ui.label(note(metric.name()));
                            ui.label(heading(text, 23.));
                            if let Some(secondary) = metric.subtitle(board) {
                                ui.add(Label::new(note(secondary)).truncate());
                            }
                            let (graph, _) = ui.allocate_exact_size(
                                vec2(ui.available_width(), if compact(ui) { 26. } else { 35. }),
                                Sense::hover(),
                            );
                            let graph = graph.shrink(3.);
                            let c = palette(ui);
                            for y in [graph.top(), graph.center().y, graph.bottom()] {
                                ui.painter().hline(
                                    graph.x_range(),
                                    y,
                                    Stroke::new(1_f32, c.border),
                                );
                            }
                            spark(ui.painter(), graph, &series, c.green);
                        });
                }
            });
        }
    }
}
