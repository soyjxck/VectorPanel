use super::*;

fn run(ctx: &Context, size: Vec2, events: Vec<Event>, draw: impl FnOnce(&mut Ui)) {
    let input = RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
        events,
        ..Default::default()
    };
    let _ = ctx.run(input, |ctx| {
        CentralPanel::default().frame(Frame::NONE).show(ctx, draw);
    });
}

#[test]
fn wrapping_scopes_keep_a_single_row_cursor() {
    let ctx = Context::default();
    run(&ctx, vec2(175., 120.), vec![], |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(5., 7.);
            let size = vec2(85., 36.);
            let (first, _) = ui.allocate_exact_size(size, Sense::hover());
            let (second, _) = ui
                .add_enabled_ui(false, |ui| ui.allocate_exact_size(size, Sense::click()))
                .inner;
            let (third, _) = ui
                .push_id("third", |ui| ui.allocate_exact_size(size, Sense::click()))
                .inner;
            assert_eq!(first.min, Pos2::ZERO);
            assert_eq!(second.min, pos2(90., 0.));
            assert_eq!(third.min, pos2(0., 43.));
            assert!(ui.is_enabled());
        });
        assert_eq!(ui.min_rect().size(), vec2(175., 79.));
    });
}

#[test]
fn scrolling_virtual_rows_preserves_their_identity_and_limits_work() {
    let ctx = Context::default();
    let mut before = Id::default();
    for frame in 0..3 {
        let events = if frame == 1 {
            vec![
                Event::PointerMoved(pos2(30., 25.)),
                Event::Scroll(vec2(0., -40.)),
            ]
        } else {
            vec![]
        };
        run(&ctx, vec2(200., 100.), events, |ui| {
            ui.spacing_mut().item_spacing.y = 5.;
            ScrollArea::vertical()
                .id_salt("many")
                .auto_shrink([false, false])
                .show_rows(ui, 35., 50_000, |ui, rows| {
                    assert_eq!(rows, if frame < 2 { 0..3 } else { 1..4 });
                    for row in rows {
                        let (rect, response) =
                            ui.allocate_exact_size(vec2(150., 35.), Sense::click());
                        if row == 1 {
                            if frame == 0 {
                                before = response.id;
                            } else {
                                assert_eq!(before, response.id);
                            }
                            assert_eq!(rect.min.y, if frame < 2 { 40. } else { 0. });
                        }
                    }
                });
            assert_eq!(ui.min_rect().height(), 100.);
        });
    }
}

#[test]
fn offscreen_row_cannot_intercept_footer_clicks() {
    let ctx = Context::default();
    let pos = pos2(30., 50.);
    for pressed in [true, false] {
        let events = vec![Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        }];
        run(&ctx, vec2(200., 150.), events, |ui| {
            ScrollArea::vertical().max_height(35.).show(ui, |ui| {
                ui.allocate_exact_size(vec2(140., 35.), Sense::hover());
                let (_, hidden) = ui.allocate_exact_size(vec2(140., 35.), Sense::click());
                assert!(!hidden.clicked() && !hidden.hovered());
            });
            let (_, footer) = ui.allocate_exact_size(vec2(140., 35.), Sense::click());
            assert_eq!(footer.clicked(), !pressed);
        });
    }
}

#[test]
fn reveal_scrolls_the_nearest_viewport_to_the_selected_rect() {
    let ctx = Context::default();
    for first in [true, false] {
        run(&ctx, vec2(300., 150.), vec![], |ui| {
            ScrollArea::vertical().max_height(90.).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.;
                for row in 0..10 {
                    let (rect, response) = ui.allocate_exact_size(vec2(110., 30.), Sense::hover());
                    if row == 5 {
                        if first {
                            response.scroll_to_me(Some(Align::Center));
                        } else {
                            assert_eq!(rect.center().y, 45.);
                        }
                    }
                }
            });
        });
    }
}

#[test]
fn preferred_dialog_width_is_bounded_by_narrow_overlay() {
    let ctx = Context::default();
    run(&ctx, vec2(320., 480.), vec![], |_| {
        Modal::new(Id::new("small-dialog"))
            .frame(Frame::new().inner_margin(24))
            .show(&ctx, |ui| {
                ui.set_width(475.);
                assert_eq!(ui.available_width(), 248.);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let (rect, _) = ui.allocate_exact_size(vec2(120., 36.), Sense::click());
                    assert_eq!(rect.right(), 284.);
                });
            });
    });
}

#[test]
fn modal_consumes_outside_click_instead_of_activating_the_page() {
    let ctx = Context::default();
    for pressed in [None, Some(true), Some(false)] {
        let events = pressed
            .into_iter()
            .map(|pressed| Event::PointerButton {
                pos: pos2(15., 15.),
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            })
            .collect();
        run(&ctx, vec2(700., 400.), events, |ui| {
            let (_, under) = ui.allocate_exact_size(vec2(100., 35.), Sense::click());
            assert!(!under.clicked());
            let result = Modal::new(Id::new("review")).show(&ctx, |ui| {
                ui.allocate_exact_size(vec2(120., 45.), Sense::click());
            });
            assert_eq!(result.should_close(), pressed == Some(false));
        });
    }
}

#[test]
fn card_background_does_not_cover_content_and_keeps_rtl_alignment() {
    let ctx = Context::default();
    run(&ctx, vec2(320., 120.), vec![], |ui| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let frame = Frame::new()
                .inner_margin(3)
                .fill(Color32::WHITE)
                .show(ui, |ui| {
                    let (rect, _) = ui.allocate_exact_size(vec2(40., 36.), Sense::hover());
                    ui.painter().rect_filled(rect, 0, Color32::BLACK);
                    rect
                });
            assert_eq!(frame.response.rect.max.x, 320.);
            assert_eq!(frame.response.rect.shrink(3.), frame.inner);
        });
        let shapes = ctx.paint_list().shapes();
        assert!(matches!(shapes[0].shape,Shape::Quad{fill,..} if fill==Color32::WHITE));
        assert!(matches!(shapes[1].shape,Shape::Quad{fill,..} if fill==Color32::BLACK));
    });
}

#[test]
fn glass_underlays_stay_behind_children_as_a_single_clipped_command() {
    let ctx = Context::default();
    run(&ctx, vec2(320., 120.), vec![], |ui| {
        let frame = Frame::new()
            .fill(Color32::WHITE)
            .glass(Glass::Dock, true)
            .inner_margin(6)
            .corner_radius(24)
            .show(ui, |ui| {
                Frame::new().glass(Glass::Control, true).show(ui, |ui| {
                    let (rect, _) = ui.allocate_exact_size(vec2(80., 36.), Sense::hover());
                    ui.painter().rect_filled(rect, 0, Color32::BLACK);
                });
            });
        let shapes = ctx.paint_list().shapes();
        assert_eq!(shapes.len(), 3);
        assert_eq!(shapes[0].clip_rect, ui.clip_rect());
        assert!(
            matches!(shapes[0].shape, Shape::Glass { material: Glass::Dock, rect, dark: true, .. } if rect == frame.response.rect)
        );
        assert!(matches!(
            shapes[1].shape,
            Shape::Glass {
                material: Glass::Control,
                ..
            }
        ));
        assert!(matches!(shapes[2].shape, Shape::Quad { fill, .. } if fill == Color32::BLACK));
    });
}

fn tab(shift: bool) -> Vec<Event> {
    vec![Event::Key {
        key: Key::Tab,
        pressed: true,
        modifiers: Modifiers {
            shift,
            ..Default::default()
        },
        repeat: false,
    }]
}

#[test]
fn tab_scrolls_hidden_controls_into_view_through_nested_areas() {
    let ctx = Context::default();
    let frame = |events| {
        let mut focused = None;
        run(&ctx, vec2(200., 100.), events, |ui| {
            ScrollArea::vertical().id_salt("page").show(ui, |ui| {
                ui.allocate_exact_size(vec2(100., 30.), Sense::click());
                ui.allocate_exact_size(vec2(100., 300.), Sense::hover());
                ScrollArea::vertical()
                    .id_salt("list")
                    .max_height(60.)
                    .show(ui, |ui| {
                        for row in 0..6 {
                            let (rect, response) =
                                ui.allocate_exact_size(vec2(100., 30.), Sense::click());
                            if response.has_focus() {
                                focused = Some((row, ui.clip_rect().contains_rect(rect)));
                            }
                        }
                    });
            });
        });
        focused
    };
    frame(vec![]);
    frame(tab(false));
    for (row, back) in (0..6)
        .map(|r| (r, false))
        .chain((0..5).rev().map(|r| (r, true)))
    {
        frame(tab(back));
        assert_eq!(frame(vec![]), Some((row, true)));
    }
}

#[test]
fn tab_moves_through_virtual_rows() {
    let ctx = Context::default();
    let frame = |events| {
        let mut focused = None;
        run(&ctx, vec2(200., 100.), events, |ui| {
            ui.spacing_mut().item_spacing.y = 5.;
            ScrollArea::vertical()
                .id_salt("many")
                .show_rows(ui, 35., 500, |ui, rows| {
                    assert!(rows.len() <= 6);
                    for row in rows {
                        let (rect, response) =
                            ui.allocate_exact_size(vec2(150., 35.), Sense::click());
                        if response.has_focus() {
                            focused = Some((row, ui.clip_rect().contains_rect(rect)));
                        }
                    }
                });
        });
        focused
    };
    frame(vec![]);
    for (row, back) in (0..20)
        .map(|r| (r, false))
        .chain((0..19).rev().map(|r| (r, true)))
    {
        frame(tab(back));
        assert_eq!(frame(vec![]), Some((row, true)));
    }
    // Rows 0 to 2 are in view, then 1 to 3. Tab also continues from a click.
    for (y, clicked, back, next) in [(90., 2, false, 3), (10., 1, true, 0)] {
        for pressed in [true, false] {
            frame(vec![Event::PointerButton {
                pos: pos2(20., y),
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            }]);
        }
        assert_eq!(frame(vec![]).map(|(row, _)| row), Some(clicked));
        frame(tab(back));
        assert_eq!(frame(vec![]), Some((next, true)));
    }
}
