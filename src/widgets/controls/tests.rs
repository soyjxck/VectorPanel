use super::*;

fn frame(ctx: &Context, events: Vec<Event>, mut draw: impl FnMut(&mut Ui)) {
    let input = RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(440., 360.))),
        events,
        ..Default::default()
    };
    let _ = ctx.run(input, |ctx| {
        CentralPanel::default()
            .frame(Frame::NONE)
            .show(ctx, |ui| draw(ui));
    });
}

fn click(ctx: &Context, pos: Pos2, mut draw: impl FnMut(&mut Ui)) {
    for pressed in [true, false] {
        frame(
            ctx,
            vec![
                Event::PointerMoved(pos),
                Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                },
            ],
            &mut draw,
        );
    }
}

fn key(key: Key) -> Event {
    Event::Key {
        key,
        pressed: true,
        modifiers: Modifiers::NONE,
        repeat: false,
    }
}

#[test]
fn glass_controls_preserve_primary_actions_and_flat_rows() {
    for dark in [false, true] {
        let ctx = Context::default();
        frame(&ctx, vec![], |ui| {
            let v = ui.visuals_mut();
            v.liquid_glass = true;
            v.dark_mode = dark;
            v.widgets.inactive.weak_bg_fill = Color32::GREEN;
            ui.button("Secondary");
            ui.add(Button::new("Primary").solid());
            ui.add(Button::new("Custom").fill(Color32::RED));
            ui.add(Button::new("Flat").frame(false));
            ui.selectable_label(false, "Row");
            ComboBox::from_id_salt("normal").show_ui(ui, |_| {});
            ComboBox::from_id_salt("driver")
                .refractive()
                .show_ui(ui, |_| {});
        });
        let shapes = ctx.paint_list().shapes();
        let surfaces: Vec<_> = shapes
            .iter()
            .filter_map(|s| match s.shape {
                Shape::Glass { material, dark, .. } => Some((material, dark)),
                _ => None,
            })
            .collect();
        assert_eq!(
            surfaces,
            [
                (Glass::Button, dark),
                (Glass::Button, dark),
                (Glass::Control, dark),
            ]
        );
        let fills: Vec<_> = shapes
            .iter()
            .filter_map(|s| match s.shape {
                Shape::Quad { fill, .. } => Some(fill),
                _ => None,
            })
            .collect();
        assert_eq!(fills, [Color32::GREEN, Color32::RED]);
    }
}

#[test]
fn classic_mode_keeps_solid_buttons_and_selectors() {
    let ctx = Context::default();
    frame(&ctx, vec![], |ui| {
        ui.visuals_mut().liquid_glass = false;
        ui.visuals_mut().widgets.inactive.weak_bg_fill = Color32::GRAY;
        ui.button("Secondary");
        ComboBox::from_id_salt("driver")
            .refractive()
            .show_ui(ui, |_| {});
    });
    let shapes = ctx.paint_list().shapes();
    assert!(
        !shapes
            .iter()
            .any(|s| matches!(s.shape, Shape::Glass { .. }))
    );
    assert_eq!(
        shapes
            .iter()
            .filter(|s| matches!(s.shape, Shape::Quad { fill, .. } if fill == Color32::GRAY))
            .count(),
        2
    );
}

#[test]
fn fast_click_redraws_once_and_held_enter_does_not_repeat() {
    let (send, _recv) = async_channel::bounded(1);
    let ctx = Context::connected(send);
    let mut clicked = 0;
    let mut draw = |ui: &mut Ui| {
        clicked += usize::from(ui.button("Confirm").clicked());
    };
    let click = [true, false]
        .into_iter()
        .map(|pressed| Event::PointerButton {
            pos: pos2(18., 12.),
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        })
        .collect();
    frame(&ctx, click, &mut draw);
    assert!(ctx.wait_time().is_zero());
    ctx.begin_update();
    frame(&ctx, vec![], &mut draw);
    assert!(!ctx.wait_time().is_zero());
    frame(
        &ctx,
        vec![Event::Key {
            key: Key::Enter,
            pressed: true,
            modifiers: Modifiers::NONE,
            repeat: true,
        }],
        &mut draw,
    );
    assert_eq!(clicked, 1);
}

#[test]
fn only_committed_text_changes_the_filter() {
    let ctx = Context::default();
    let mut text = String::new();
    click(&ctx, pos2(20., 17.), |ui| {
        ui.add(TextEdit::singleline(&mut text));
    });
    frame(&ctx, vec![Event::Composition("候補".into())], |ui| {
        ui.add(TextEdit::singleline(&mut text));
    });
    assert_eq!(ctx.text_input().unwrap().composing, 2);
    assert!(text.is_empty());
    frame(&ctx, vec![Event::Text("水🙂".into())], |ui| {
        ui.add(TextEdit::singleline(&mut text));
    });
    assert_eq!(ctx.text_input().unwrap().selection, 3..3);
    assert_eq!(text, "水🙂");
}

#[test]
fn popup_selects_once_and_shields_background_buttons() {
    let ctx = Context::default();
    let mut selected = 1;
    let mut behind = 0;
    let mut changed = 0;
    let mut target = None;
    let mut draw = |ui: &mut Ui| {
        ComboBox::from_id_salt("mode")
            .width(170.)
            .selected_text("Modes")
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut selected, 1, "Window");
                let click = ui.selectable_value(&mut selected, 2, "Display");
                target = Some(click.rect.center());
                changed += usize::from(click.changed());
            });
        for _ in 0..4 {
            behind += usize::from(ui.add_sized([200., 38.], Button::new("Behind")).clicked());
        }
    };
    click(&ctx, pos2(24., 16.), &mut draw);
    let mut pos = None;
    frame(&ctx, vec![], |ui| {
        ComboBox::from_id_salt("mode")
            .width(170.)
            .selected_text("Modes")
            .show_ui(ui, |ui| {
                ui.selectable_label(true, "Window");
                pos = Some(ui.selectable_label(false, "Display").rect.center());
            });
    });
    click(&ctx, pos.expect("menu is open"), &mut draw);
    frame(&ctx, vec![], draw);
    assert!(target.is_some());
    assert_eq!((selected, changed, behind), (2, 1, 0));
}

#[test]
fn text_edit_handles_utf8_selection_paste_and_limits() {
    let ctx = Context::default();
    let mut value = "Current".to_owned();
    let mut draw = |ui: &mut Ui| {
        ui.add(TextEdit::singleline(&mut value).char_limit(5));
    };
    click(&ctx, pos2(20., 17.), &mut draw);
    let select = Event::Key {
        key: Key::A,
        pressed: true,
        modifiers: Modifiers {
            ctrl: true,
            ..Default::default()
        },
        repeat: false,
    };
    frame(
        &ctx,
        vec![select, Event::Paste("水é🙂a\nbcd".into())],
        &mut draw,
    );
    frame(
        &ctx,
        vec![
            key(Key::ArrowLeft),
            key(Key::Backspace),
            Event::Text("ð".into()),
        ],
        draw,
    );
    assert_eq!(value, "水é🙂ðb");
}

#[test]
fn altgr_letter_is_typed_without_selecting_the_field() {
    let ctx = Context::default();
    let mut value = "ksi".to_owned();
    let mut draw = |ui: &mut Ui| {
        ui.add(TextEdit::singleline(&mut value));
    };
    click(&ctx, pos2(200., 17.), &mut draw);
    let altgr = Event::Key {
        key: Key::A,
        pressed: true,
        modifiers: Modifiers {
            ctrl: true,
            alt: true,
            command: true,
            ..Default::default()
        },
        repeat: false,
    };
    frame(&ctx, vec![altgr], &mut draw);
    frame(&ctx, vec![Event::Text("ą".into())], draw);
    assert_eq!(value, "ksią");
}

#[test]
fn numeric_typing_requires_commit_and_escape_cancels() {
    let ctx = Context::default();
    let mut value = 5_i32;
    let mut changes = 0;
    let mut draw = |ui: &mut Ui| {
        let resp = ui.add(DragValue::new(&mut value).range(-32..=32).suffix(" px"));
        changes += usize::from(resp.changed());
    };
    for (draft, action) in [("-42", Key::Enter), ("4", Key::Escape)] {
        click(&ctx, pos2(33., 16.), &mut draw);
        frame(&ctx, vec![Event::Text(draft.into())], &mut draw);
        frame(&ctx, vec![key(action)], &mut draw);
    }
    assert_eq!((value, changes), (-32, 1));
}

#[test]
fn read_only_slider_keeps_out_of_range_input() {
    let ctx = Context::default();
    let mut value = 360.;
    frame(&ctx, vec![], |ui| {
        assert!(
            !ui.add(Slider::new(&mut value, 1.0..=179.0).clamping(SliderClamping::Edits))
                .changed()
        );
    });
    assert_eq!(value, 360.);
}

#[test]
fn only_the_primary_button_moves_a_slider() {
    for (button, moved) in [
        (PointerButton::Secondary, false),
        (PointerButton::Primary, true),
    ] {
        let ctx = Context::default();
        let mut value = 0_i32;
        let mut stopped = false;
        for (x, pressed) in [(60., Some(true)), (90., None), (90., Some(false))] {
            let pos = pos2(x, 15.);
            let mut events = vec![Event::PointerMoved(pos)];
            events.extend(pressed.map(|pressed| Event::PointerButton {
                pos,
                button,
                pressed,
                modifiers: Modifiers::NONE,
            }));
            frame(&ctx, events, |ui| {
                stopped |= ui.add(Slider::new(&mut value, 0..=100)).drag_stopped();
            });
        }
        assert_eq!((value != 0, stopped), (moved, moved));
    }
}

#[test]
fn keyboard_reaches_every_menu_option_and_returns_to_the_menu_button() {
    let ctx = Context::default();
    let mut selected = 0;
    let mut combo = Id::default();
    let mut after = Id::default();
    let mut press = |k| {
        // The app draws again after each key until nothing changes.
        for events in [vec![key(k)], vec![], vec![]] {
            frame(&ctx, events, |ui| {
                ui.button("Before");
                combo = ComboBox::from_id_salt("long")
                    .selected_text("Long menu")
                    .show_ui(ui, |ui| {
                        for option in 1..=30 {
                            ui.selectable_value(&mut selected, option, format!("Option {option}"));
                        }
                    })
                    .response
                    .id;
                after = ui.button("After").id;
            });
        }
        (selected, ctx.has_focus(combo), ctx.has_focus(after))
    };
    press(Key::Escape);
    press(Key::Tab);
    assert_eq!(press(Key::Tab), (0, true, false));
    press(Key::Enter);
    for _ in 0..30 {
        assert_eq!(press(Key::Tab), (0, false, false));
    }
    assert_eq!(press(Key::Enter), (30, true, false));
    press(Key::Enter);
    assert_eq!(press(Key::Tab), (30, false, false));
    assert_eq!(press(Key::Escape), (30, true, false));
    assert_eq!(press(Key::Tab), (30, false, true));
}

#[test]
fn unticked_box_has_an_outline_in_the_style_of_its_widget() {
    for (own, expected) in [
        (Stroke::NONE, Color32::GRAY),
        (Stroke::new(1., Color32::RED), Color32::RED),
    ] {
        let ctx = Context::default();
        let mut value = false;
        frame(&ctx, vec![], |ui| {
            let widgets = &mut ui.visuals_mut().widgets;
            widgets.noninteractive.fg_stroke = Stroke::new(1., Color32::GRAY);
            widgets.inactive.corner_radius = 4.into();
            widgets.inactive.bg_stroke = own;
            ui.checkbox(&mut value, "Approve");
        });
        assert!(ctx.paint_list().shapes().iter().any(|s| matches!(
            s.shape,
            Shape::Quad { radius, stroke, .. }
                if radius == 4.into() && stroke.width > 0. && stroke.color == expected
        )));
    }
}

#[test]
fn long_tooltips_wrap_and_stay_in_the_window() {
    let tip = |text: &str| {
        let ctx = Context::default();
        ctx.all_styles_mut(|s| s.interaction.tooltip_delay = 0.);
        frame(&ctx, vec![Event::PointerMoved(pos2(20., 12.))], |ui| {
            ui.button("Help").on_hover_text(text);
        });
        let shapes = ctx.paint_list().shapes();
        match &shapes.last().unwrap().shape {
            Shape::Text(t) => (
                t.galley.text().to_owned(),
                t.galley.size().y / t.galley.line_height(),
                t.visual_bounding_rect(),
            ),
            _ => panic!("no tooltip"),
        }
    };
    let (text, rows, _) = tip("First line\nSecond line");
    assert_eq!((text.as_str(), rows), ("First line\nSecond line", 2.));
    let long = "A reason that needs more than one line to explain. ".repeat(3);
    let (text, rows, _) = tip(&long);
    assert!(text == long && rows >= 2.);
    let (text, rows, rect) = tip(&"program.exe, ".repeat(400));
    assert!(text.ends_with('…') && rows <= 13.);
    assert!(Rect::from_min_size(Pos2::ZERO, vec2(440., 360.)).contains_rect(rect));
}

#[test]
fn focus_ring_of_a_tick_box_is_not_clipped_by_a_scroll_area() {
    for mut value in [false, true] {
        let ctx = Context::default();
        let mut area = Rect::NOTHING;
        let mut draw = |ui: &mut Ui| {
            ui.spacing_mut().interact_size.y = 20.;
            ScrollArea::vertical().show(ui, |ui| {
                area = ui.checkbox(&mut value, "Approve").rect;
            });
        };
        frame(&ctx, vec![], &mut draw);
        frame(&ctx, vec![key(Key::Tab)], &mut draw);
        let quads: Vec<_> = ctx
            .paint_list()
            .shapes()
            .iter()
            .filter_map(|s| match s.shape {
                Shape::Quad { rect, .. } => Some(rect),
                _ => None,
            })
            .collect();
        let (mark, ring) = (quads[quads.len() - 2], quads[quads.len() - 1]);
        assert!(area.contains_rect(ring), "{ring:?} in {area:?}");
        // A gap keeps the ring apart from the fill of a ticked box.
        assert!(ring.contains_rect(mark.expand(2.)));
    }
}

#[test]
fn keyboard_hint_does_not_cover_its_control() {
    for space in (0..=330).step_by(10) {
        let ctx = Context::default();
        ctx.all_styles_mut(|s| s.interaction.tooltip_delay = 0.);
        let mut control = Rect::NOTHING;
        let mut draw = |ui: &mut Ui| {
            ui.add_space(space as f32);
            control = ui.button("Save").rect;
        };
        frame(&ctx, vec![], &mut draw);
        frame(&ctx, vec![key(Key::Tab)], &mut draw);
        let shapes = ctx.paint_list().shapes();
        let Shape::Quad { rect: hint, .. } = shapes[shapes.len() - 2].shape else {
            panic!("no hint");
        };
        assert!(
            hint.top() >= control.bottom() || hint.bottom() <= control.top(),
            "{hint:?} over {control:?}"
        );
        assert!(Rect::from_min_size(Pos2::ZERO, vec2(440., 360.)).contains_rect(hint));
    }
}
