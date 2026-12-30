use eframe::egui::*;
use std::path::PathBuf;

mod palette;
pub use palette::*;

/// Switch the entire window without recreating any of the page state.
/// Generate the backdrop only on startup and on an appearance change.
pub fn set_mode(ctx: &Context, light: bool) -> TextureHandle {
    let (theme, chrome) = if light {
        (Theme::Light, SystemTheme::Light)
    } else {
        (Theme::Dark, SystemTheme::Dark)
    };
    ctx.set_theme(theme);
    ctx.send_viewport_cmd(ViewportCommand::SetTheme(chrome));
    ctx.request_repaint();
    let c = colors(!light);
    // A small cached texture lets the soft overhead light follow window resizes.
    let mut background = ColorImage::filled([128, 96], c.bg);
    for (i, pixel) in background.pixels.iter_mut().enumerate() {
        let x = ((i % 128) as f32 - 69.) / 83.;
        let y = ((i / 128) as f32 - 14.) / 60.;
        let t = (1. - x.hypot(y)).max(0.);
        *pixel = c.bg.lerp_to_gamma(c.glow, t * t * (3. - 2. * t));
    }
    ctx.load_texture("Window background", background, TextureOptions::LINEAR)
}

fn family(name: &'static str) -> FontFamily {
    FontFamily::Name(name.into())
}
pub fn bold(size: f32) -> FontId {
    FontId::new(size, family("semibold"))
}
pub fn symbols(size: f32) -> FontId {
    FontId::new(size, family("symbols"))
}
pub fn heading(s: impl Into<String>, size: f32) -> RichText {
    let font = if size >= 16. {
        FontId::new(size, family("display"))
    } else {
        bold(size)
    };
    RichText::new(s).font(font)
}
pub fn note(s: impl Into<String>) -> RichText {
    RichText::new(s).size(13.0).weak()
}
pub fn install(ctx: &Context) {
    let mut fonts = FontDefinitions::default();
    let system =
        PathBuf::from(std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into()))
            .join("Fonts");
    let fallback = fonts.families[&FontFamily::Proportional].clone();
    // Bundle the three static faces so clean Windows installations render
    // identically. Keep system fallbacks for international names and icons.
    for (family, name, bytes, system_font) in [
        (
            FontFamily::Proportional,
            "Host Regular",
            include_bytes!("../../assets/fonts/HostGrotesk_400Regular.ttf").as_slice(),
            "segoeui.ttf",
        ),
        (
            family("semibold"),
            "Host Medium",
            include_bytes!("../../assets/fonts/HostGrotesk_500Medium.ttf").as_slice(),
            "seguisb.ttf",
        ),
        (
            family("display"),
            "Host Semibold",
            include_bytes!("../../assets/fonts/HostGrotesk_600SemiBold.ttf").as_slice(),
            "segoeuib.ttf",
        ),
    ] {
        let mut faces = vec![name.to_owned()];
        fonts
            .font_data
            .insert(name.into(), FontData::from_static(bytes).into());
        if let Ok(data) = std::fs::read(system.join(system_font)) {
            fonts
                .font_data
                .insert(system_font.into(), FontData::from_owned(data).into());
            faces.push(system_font.into());
        }
        faces.extend(fallback.iter().cloned());
        fonts.families.insert(family, faces);
    }
    let mut icons = fallback;
    if let Some(bytes) = ["SegoeIcons.ttf", "segmdl2.ttf"]
        .iter()
        .find_map(|name| std::fs::read(system.join(name)).ok())
    {
        fonts
            .font_data
            .insert("Windows icons".into(), FontData::from_owned(bytes).into());
        icons.insert(0, "Windows icons".into());
    }
    fonts.families.insert(family("symbols"), icons);
    ctx.set_fonts(fonts);
    ctx.all_styles_mut(|s| {
        let c = colors(s.visuals.dark_mode);
        s.text_styles
            .insert(TextStyle::Body, FontId::proportional(14.5));
        s.text_styles.insert(TextStyle::Button, bold(14.));
        s.text_styles
            .insert(TextStyle::Small, FontId::proportional(13.));
        s.text_styles
            .insert(TextStyle::Heading, FontId::new(21., family("display")));
        s.spacing.item_spacing = vec2(8., 6.);
        s.spacing.button_padding = vec2(14., 6.);
        s.spacing.interact_size = vec2(34., 34.);
        s.spacing.combo_width = 160.;
        s.spacing.menu_margin = Margin::same(7);
        s.spacing.slider_rail_height = 6.;
        s.spacing.scroll.floating_width = 5.;
        s.spacing.scroll.floating_allocated_width = 8.;
        s.interaction.tooltip_delay = 0.32;
        let v = &mut s.visuals;
        v.override_text_color = Some(c.text);
        v.weak_text_color = Some(c.muted);
        v.hyperlink_color = c.green;
        v.panel_fill = c.bg;
        v.window_fill = c.surface;
        v.window_corner_radius = 24.into();
        v.menu_corner_radius = 16.into();
        v.interact_cursor = Some(CursorIcon::PointingHand);
        v.window_stroke = Stroke::new(1_f32, c.soft);
        v.slider_trailing_fill = true;
        v.handle_shape = style::HandleShape::Circle;
        v.selection.bg_fill = c.selected;
        v.selection.stroke = Stroke::new(1.6_f32, c.green);
        v.extreme_bg_color = c.well;
        v.text_edit_bg_color = Some(c.well);
        v.faint_bg_color = c.text.gamma_multiply(0.035);
        v.warn_fg_color = c.amber;
        v.error_fg_color = c.error;
        v.disabled_alpha = 0.56;
        v.widgets.noninteractive.corner_radius = 12.into();
        v.widgets.noninteractive.bg_stroke = Stroke::new(1_f32, c.border);
        v.widgets.noninteractive.fg_stroke = Stroke::new(1_f32, c.dim);
        for (state, fill) in [
            (&mut v.widgets.inactive, c.tile),
            (&mut v.widgets.hovered, c.hover),
            (&mut v.widgets.active, c.soft),
            (&mut v.widgets.open, c.hover),
        ] {
            state.weak_bg_fill = fill;
            state.bg_fill = fill;
            state.bg_stroke = Stroke::NONE;
            state.corner_radius = 20.into();
            state.fg_stroke = Stroke::new(1.6_f32, c.text);
            state.expansion = 0.;
        }
        v.widgets.inactive.bg_fill = c.soft;
        v.widgets.open.bg_stroke = Stroke::new(1_f32, ACCENT);
    });
}

fn panel(fill: Color32) -> Frame {
    Frame::new().fill(fill).inner_margin(20).corner_radius(24)
}

pub fn card(ui: &Ui) -> Frame {
    panel(palette(ui).surface)
}

/// The header is laid out from the right so the two buttons read Light, Dark.
pub fn appearance(ui: &mut Ui) -> Option<bool> {
    let c = palette(ui);
    let dark = ui.visuals().dark_mode;
    let mut change = None;
    Frame::new()
        .fill(c.surface)
        .inner_margin(3)
        .corner_radius(19)
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 2.;
            for (light, name, glyph) in [(false, "Dark", '\u{e708}'), (true, "Light", '\u{e706}')] {
                let selected = light != dark;
                let (rect, response) = ui.allocate_exact_size(vec2(76., 28.), Sense::click());
                response.widget_info(|| {
                    WidgetInfo::selected(
                        WidgetType::SelectableLabel,
                        ui.is_enabled(),
                        selected,
                        format!("{name} mode"),
                    )
                });
                let p = ui.painter();
                let hot = response.hovered() || response.has_focus();
                let ink = if selected { ON_ACCENT } else { c.dim };
                if selected || hot {
                    p.rect_filled(rect, 15, if selected { ACCENT } else { c.hover });
                }
                p.text(
                    rect.left_center() + vec2(18., 0.),
                    Align2::CENTER_CENTER,
                    glyph,
                    symbols(14.),
                    ink,
                );
                p.text(
                    rect.center() + vec2(9., 0.),
                    Align2::CENTER_CENTER,
                    name,
                    bold(13.),
                    ink,
                );
                if response.on_hover_cursor(CursorIcon::PointingHand).clicked() && !selected {
                    change = Some(light);
                }
            }
        });
    change
}

pub fn primary(ui: &mut Ui, text: &str) -> Response {
    ui.scope(|ui| {
        let mut label = heading(text, 14.);
        if ui.is_enabled() {
            let w = &mut ui.visuals_mut().widgets;
            w.inactive.weak_bg_fill = ACCENT;
            w.hovered.weak_bg_fill = ACCENT_HOVER;
            w.active.weak_bg_fill = ACCENT_PRESSED;
            label = label.color(ON_ACCENT);
        }
        ui.add(
            Button::new(label)
                .stroke(Stroke::NONE)
                .min_size(vec2(106., 35.))
                .corner_radius(20),
        )
    })
    .inner
}

pub fn toggle(ui: &mut Ui, checked: &mut bool, label: &str) -> Response {
    let c = palette(ui);
    let text = ui
        .painter()
        .layout_no_wrap(label.to_owned(), bold(14.), c.text);
    let (rect, mut response) =
        ui.allocate_exact_size(vec2(51. + text.size().x, 34.), Sense::click());
    if response.clicked() {
        *checked = !*checked;
        response.mark_changed();
    }
    response.widget_info(|| {
        WidgetInfo::selected(WidgetType::Checkbox, ui.is_enabled(), *checked, label)
    });
    let hot = response.hovered() || response.has_focus();
    let track = Rect::from_center_size(rect.left_center() + vec2(20., 0.), vec2(40., 22.));
    let p = ui.painter();
    p.rect_filled(track, 12, if *checked { ACCENT } else { c.soft });
    if hot {
        p.rect_stroke(
            track.expand(2.),
            14,
            Stroke::new(1_f32, c.green),
            StrokeKind::Outside,
        );
    }
    let offset = ui.ctx().animate_bool(response.id, *checked) * 18.;
    p.circle_filled(
        track.left_center() + vec2(11. + offset, 0.),
        8.,
        if *checked { ON_ACCENT } else { Color32::WHITE },
    );
    p.galley(
        rect.left_center() + vec2(51., -text.size().y / 2.),
        text,
        c.text,
    );
    response.on_hover_cursor(CursorIcon::PointingHand)
}

/// Native keyboard, drag and numeric editing with a separate, high-contrast
/// track. The circular egui handle travels between 0.4-height end insets.
pub fn slider<T: emath::Numeric>(
    ui: &mut Ui,
    name: &str,
    value: &mut T,
    range: std::ops::RangeInclusive<T>,
    suffix: &str,
) -> bool {
    ui.horizontal(|ui| {
        let label = ui
            .allocate_ui_with_layout(
                vec2(136., 32.),
                Layout::left_to_right(Align::Center),
                |ui| {
                    ui.set_width(136.);
                    ui.label(heading(name, 15.))
                },
            )
            .inner;
        let width = (ui.available_width() - 68. - ui.spacing().item_spacing.x).max(120.);
        let track = ui
            .scope(|ui| {
                ui.set_opacity(0.);
                ui.spacing_mut().slider_width = width;
                ui.spacing_mut().interact_size.y = 22.;
                ui.add(Slider::new(value, range.clone()).show_value(false))
            })
            .inner
            .labelled_by(label.id);
        let field = ui
            .add_sized(
                [68., 32.],
                DragValue::new(value).range(range.clone()).suffix(suffix),
            )
            .labelled_by(label.id);
        let rect = track.rect;
        let travel = rect.x_range().shrink(rect.height() * 0.4);
        let x = emath::remap_clamp(
            value.to_f64() as f32,
            range.start().to_f64() as f32..=range.end().to_f64() as f32,
            travel.min..=travel.max,
        );
        let c = palette(ui);
        let rail = Rect::from_center_size(rect.center(), vec2(rect.width(), 6.));
        let p = ui.painter();
        p.rect_filled(rail, 3, c.soft);
        p.rect_filled(Rect::from_min_max(rail.min, pos2(x, rail.max.y)), 3, ACCENT);
        let center = pos2(x, rail.center().y);
        let hot = track.hovered() || track.dragged() || track.has_focus();
        p.circle(
            center,
            if hot { 10. } else { 9. },
            ACCENT,
            Stroke::new(2_f32, c.surface),
        );
        track.changed() || field.changed()
    })
    .inner
}

pub fn regular(ui: &mut Ui, text: &str) -> Response {
    ui.add(Button::new(heading(text, 13.5)).min_size(vec2(40., 35.)))
}
pub fn flat(ui: &mut Ui, text: &str) -> Response {
    ui.add(Button::new(heading(text, 13.5).color(palette(ui).muted)).frame(false))
}
pub fn badge(ui: &mut Ui, text: &str, tone: Tone) {
    let color = tone.color(ui);
    let label = ui
        .painter()
        .layout_no_wrap(text.to_owned(), bold(12.5), color);
    let (rect, _) = ui.allocate_exact_size(vec2(label.size().x + 34., 26.), Sense::hover());
    ui.painter()
        .rect_filled(rect, 14, color.gamma_multiply(0.10));
    ui.painter()
        .circle_filled(rect.left_center() + vec2(12., 0.), 3., color);
    ui.painter().galley(
        rect.left_center() + vec2(21., -label.size().y * 0.5),
        label,
        color,
    );
}
pub fn dot(ui: &mut Ui, tone: Tone) {
    let color = tone.color(ui);
    let (rect, _) = ui.allocate_exact_size(vec2(7., 7.), Sense::hover());
    ui.painter().circle_filled(rect.center(), 3.4, color);
}
pub fn right<R>(ui: &mut Ui, f: impl FnOnce(&mut Ui) -> R) -> R {
    ui.with_layout(Layout::right_to_left(Align::Center), f)
        .inner
}
pub fn compact(ui: &Ui) -> bool {
    ui.ctx().content_rect().height() < 690.
}
pub fn title(ui: &mut Ui, text: &str, subtitle: &str, actions: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        ui.label(heading(text, if compact(ui) { 23. } else { 26. }));
        right(ui, actions);
    });
    if !subtitle.is_empty() {
        ui.add_space(-4.);
        ui.label(note(subtitle).size(13.5));
    }
    ui.add_space(if compact(ui) { 5. } else { 12. });
}
pub fn rule(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.), Sense::hover());
    ui.painter().hline(
        rect.x_range(),
        rect.center().y,
        Stroke::new(1_f32, palette(ui).border),
    );
}
pub fn status(ui: &mut Ui, text: &str, tone: Tone) {
    let color = tone.color(ui);
    Frame::new()
        .fill(color.gamma_multiply(0.08))
        .inner_margin(Margin::symmetric(13, 9))
        .corner_radius(14)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(note(text).color(color));
        });
}
pub fn modal(ctx: &Context, id: &str, content: impl FnOnce(&mut Ui)) -> bool {
    let id = Id::new(id);
    Modal::new(id)
        .area(Modal::default_area(id).fade_in(false))
        .backdrop_color(Color32::from_black_alpha(168))
        .frame(panel(colors(ctx.theme() == Theme::Dark).surface).inner_margin(24))
        .show(ctx, |ui| {
            ui.set_width(475.);
            content(ui)
        })
        .should_close()
}
pub fn segment(ui: &mut Ui, label: &str, selected: bool) -> Response {
    let c = palette(ui);
    let color = if selected { ON_ACCENT } else { c.text };
    let text = ui.painter().layout_no_wrap(label.into(), bold(13.5), color);
    let size = vec2((text.size().x + 26.).max(54.), 34.);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| {
        WidgetInfo::selected(
            WidgetType::SelectableLabel,
            ui.is_enabled(),
            selected,
            label,
        )
    });
    let hot = response.hovered() || response.has_focus();
    let p = ui.painter();
    p.rect_filled(
        rect,
        18,
        if selected {
            if hot { ACCENT_HOVER } else { ACCENT }
        } else if hot {
            c.hover
        } else {
            c.tile
        },
    );
    p.galley(rect.center() - text.size() * 0.5, text, color);
    response.on_hover_cursor(CursorIcon::PointingHand)
}
pub fn scroll(ui: &mut Ui, id: &str, content: impl FnOnce(&mut Ui)) {
    ScrollArea::vertical()
        .id_salt(id)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            content(ui)
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    // Exercise the custom controls in a standalone egui context. No native
    // window, driver or settings store is involved.
    fn click(light: bool, pos: Pos2, mut widget: impl FnMut(&mut Ui) -> bool) -> bool {
        let ctx = Context::default();
        install(&ctx);
        let _backdrop = set_mode(&ctx, light);
        let mut changed = false;
        for pressed in [None, Some(true), Some(false)] {
            let mut input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(640., 80.))),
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
                    changed |= widget(ui);
                });
            });
        }
        changed
    }

    #[test]
    fn header_requests_only_the_other_mode() {
        for light in [false, true] {
            // The right-aligned header presents Light on the left and Dark on the right.
            for (x, target) in [(521., true), (599., false)] {
                let changed = click(light, pos2(x, 17.), |ui| {
                    assert_eq!(palette(ui).surface, colors(!light).surface);
                    assert_eq!(ui.visuals().window_fill, palette(ui).surface);
                    let requested = ui.horizontal(|ui| right(ui, appearance)).inner;
                    if let Some(next) = requested {
                        assert_eq!(next, target);
                    }
                    requested.is_some()
                });
                assert_eq!(changed, light != target);
            }
        }
    }

    #[test]
    fn factor_switch_respects_disabled_state_and_reports_edits() {
        let mut selected = false;
        for enabled in [false, true] {
            let changed = click(false, pos2(20., 17.), |ui| {
                if !enabled {
                    ui.disable();
                }
                toggle(ui, &mut selected, "1.78×").changed()
            });
            assert_eq!((selected, changed), (enabled, enabled));
        }
    }

    #[test]
    fn smoothness_track_maps_clicks_to_the_correct_value() {
        let mut value = 0u32;
        // 640 pt row, with 144 pt for the label and 76 pt for the input.
        assert!(click(false, pos2(354., 17.), |ui| {
            slider(ui, "Smoothness", &mut value, 0..=100, "%")
        }));
        assert_eq!(value, 50);
    }
}
