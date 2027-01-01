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
