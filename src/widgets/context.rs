use super::*;
use std::{
    any::{Any, TypeId},
    collections::HashMap,
    sync::{Arc, Mutex, MutexGuard},
    time::{Duration, Instant},
};

#[derive(Default)]
pub struct Data(HashMap<(Id, TypeId), Box<dyn Any + Send + Sync>>);
impl Data {
    pub fn get_temp<T: Clone + 'static>(&self, id: Id) -> Option<T> {
        self.0
            .get(&(id, TypeId::of::<T>()))?
            .downcast_ref()
            .cloned()
    }
    pub fn insert_temp<T: Send + Sync + 'static>(&mut self, id: Id, value: T) {
        self.0.insert((id, TypeId::of::<T>()), Box::new(value));
    }
    pub fn remove<T: 'static>(&mut self, id: Id) {
        self.0.remove(&(id, TypeId::of::<T>()));
    }
}
#[derive(Clone, Copy)]
pub struct LayerId(i32);
impl LayerId {
    pub fn background() -> Self {
        Self(-100)
    }
}

#[derive(Default)]
struct InteractionState {
    focus: Option<Id>,
    prev_focus: Option<Id>,
    keyboard_focus: bool,
    focus_rect: Option<Rect>,
    text_input: Option<TextInput>,
    active: Option<(Id, PointerButton, Pos2, bool)>,
    tab_order: Vec<Id>,
    reveal: Option<Id>,
    min_layer: i32,
    next_layer: i32,
    cursor: CursorIcon,
    tip: Option<(Id, Instant)>,
    tip_text: Option<(Id, String)>,
    info: HashMap<Id, WidgetInfo>,
    labels: HashMap<Id, Id>,
}
struct FrameState {
    area: Rect,
    remaining: Rect,
    scale: f32,
    number: u64,
    theme: Theme,
    styles: [Arc<Style>; 2],
    actions: InteractionState,
    commands: Vec<ViewportCommand>,
    children: HashMap<ViewportId, Context>,
    outputs: HashMap<ViewportId, ViewportOutput>,
}
impl Default for FrameState {
    fn default() -> Self {
        let dark = Style::default();
        let mut light = dark.clone();
        light.visuals.dark_mode = false;
        Self {
            area: Rect::NOTHING,
            remaining: Rect::NOTHING,
            scale: 1.,
            number: 0,
            theme: Theme::Dark,
            styles: [Arc::new(dark), Arc::new(light)],
            actions: Default::default(),
            commands: vec![],
            children: HashMap::new(),
            outputs: HashMap::new(),
        }
    }
}
#[derive(Default)]
struct Wake {
    signal: Option<async_channel::Sender<()>>,
    deadline: Mutex<Option<Instant>>,
}
#[derive(Default)]
struct Shared {
    state: Mutex<FrameState>,
    input: Mutex<InputState>,
    events: Mutex<Vec<Event>>,
    data: Mutex<Data>,
    paint: PaintList,
    wake: Arc<Wake>,
}
#[derive(Clone, Default)]
pub struct Context(Arc<Shared>);
impl Context {
    pub(crate) fn connected(sender: async_channel::Sender<()>) -> Self {
        Self(Arc::new(Shared {
            wake: Arc::new(Wake {
                signal: Some(sender),
                ..Default::default()
            }),
            ..Default::default()
        }))
    }
    fn state(&self) -> MutexGuard<'_, FrameState> {
        self.0.state.lock().unwrap()
    }
    pub fn style(&self) -> Arc<Style> {
        let s = self.state();
        s.styles[usize::from(s.theme == Theme::Light)].clone()
    }
    pub fn all_styles_mut(&self, mut f: impl FnMut(&mut Style)) {
        for s in &mut self.state().styles {
            f(Arc::make_mut(s))
        }
    }
    pub fn set_theme(&self, t: Theme) {
        self.state().theme = t
    }
    pub fn theme(&self) -> Theme {
        self.state().theme
    }
    pub fn pixels_per_point(&self) -> f32 {
        self.state().scale
    }
    pub fn zoom_factor(&self) -> f32 {
        1.
    }
    pub fn content_rect(&self) -> Rect {
        self.state().area
    }
    pub fn available_rect(&self) -> Rect {
        self.state().remaining
    }
    pub fn set_available_rect(&self, r: Rect) {
        self.state().remaining = r;
    }
    pub fn paint_list(&self) -> PaintList {
        self.0.paint.clone()
    }
    pub fn painter(&self) -> Painter {
        Painter::new(self.paint_list(), self.content_rect())
    }
    pub fn layer_painter(&self, id: LayerId) -> Painter {
        self.painter().with_layer(id.0)
    }
    pub fn data_mut<R>(&self, f: impl FnOnce(&mut Data) -> R) -> R {
        f(&mut self.0.data.lock().unwrap())
    }
    pub fn data<R>(&self, f: impl FnOnce(&Data) -> R) -> R {
        f(&self.0.data.lock().unwrap())
    }
    pub fn input<R>(&self, f: impl FnOnce(&InputState) -> R) -> R {
        f(&self.0.input.lock().unwrap())
    }
    pub fn input_mut<R>(&self, f: impl FnOnce(&mut InputState) -> R) -> R {
        f(&mut self.0.input.lock().unwrap())
    }
    pub fn frame_nr(&self) -> u64 {
        self.state().number
    }
    pub fn request_repaint(&self) {
        self.request_repaint_after(Duration::ZERO)
    }
    pub fn request_repaint_of(&self, id: ViewportId) {
        if id == ViewportId::ROOT {
            self.request_repaint()
        }
    }
    pub fn request_repaint_after(&self, d: Duration) {
        let wake = &self.0.wake;
        let Some(ref signal) = wake.signal else {
            return;
        };
        let Some(at) = Instant::now().checked_add(d) else {
            return;
        };
        let mut deadline = wake.deadline.lock().unwrap();
        if deadline.is_none_or(|t| at < t) {
            *deadline = Some(at);
            let _ = signal.try_send(());
        }
    }
    pub(crate) fn wait_time(&self) -> Duration {
        self.0
            .wake
            .deadline
            .lock()
            .unwrap()
            .map(|t| t.saturating_duration_since(Instant::now()))
            .unwrap_or(Duration::from_secs(60))
    }
    pub(crate) fn begin_update(&self) {
        *self.0.wake.deadline.lock().unwrap() = None;
    }
    pub fn send_viewport_cmd(&self, c: ViewportCommand) {
        self.state().commands.push(c);
    }
    pub(crate) fn commands(&self) -> Vec<ViewportCommand> {
        std::mem::take(&mut self.state().commands)
    }
    pub fn copy_text(&self, text: String) {
        self.send_viewport_cmd(ViewportCommand::Clipboard(text))
    }
    pub fn open_url(&self, url: &str) {
        if url.starts_with("https://") && !url.contains(['\0', '\r', '\n']) {
            self.send_viewport_cmd(ViewportCommand::Url(url.into()))
        }
    }
    pub fn set_cursor_icon(&self, c: CursorIcon) {
        self.state().actions.cursor = c;
    }
    pub fn cursor(&self) -> CursorIcon {
        self.state().actions.cursor
    }
    pub fn text_input(&self) -> Option<TextInput> {
        self.state().actions.text_input.clone()
    }
    pub(super) fn set_text_input(&self, input: TextInput) {
        self.state().actions.text_input = Some(input);
    }
    pub fn has_focus(&self, id: Id) -> bool {
        self.state().actions.focus == Some(id)
    }
    pub fn lost_focus(&self, id: Id) -> bool {
        let a = &self.state().actions;
        a.prev_focus == Some(id) && a.focus != Some(id)
    }
    pub fn request_focus(&self, id: Id) {
        self.state().actions.focus = Some(id)
    }
    pub fn surrender_focus(&self, id: Id) {
        let a = &mut self.state().actions;
        if a.focus == Some(id) {
            a.focus = None;
        }
    }
    /// Whether Tab has a control to move on from. A click counts as well.
    pub(super) fn any_focus(&self) -> bool {
        self.state().actions.focus.is_some()
    }
    /// A closed menu hands the keyboard back to the control that opened it,
    /// unless its action moved the focus somewhere else.
    pub(super) fn return_focus(&self, id: Id) {
        let a = &mut self.state().actions;
        if a.keyboard_focus && (a.focus.is_none() || a.focus == a.prev_focus) {
            a.focus = Some(id);
        }
    }
    /// Keep a control that is scrolled out of view in the Tab order.
    pub(super) fn tab_stop(&self, id: Id, layer: i32) {
        let a = &mut self.state().actions;
        if layer >= a.min_layer {
            a.tab_order.push(id);
        }
    }
    /// True once for the control that Tab has just moved to.
    pub(super) fn take_reveal(&self, id: Id) -> bool {
        let a = &mut self.state().actions;
        a.reveal.take_if(|r| *r == id).is_some()
    }
    pub fn block_below(&self, layer: i32) {
        let a = &mut self.state().actions;
        a.min_layer = a.min_layer.max(layer);
        a.next_layer = a.next_layer.max(layer);
    }
    pub fn blocked(&self, layer: i32) -> bool {
        self.state().actions.min_layer > layer
    }
    pub(super) fn active(&self, id: Id) -> bool {
        self.state()
            .actions
            .active
            .is_some_and(|(a, _, _, _)| a == id)
    }
    pub(super) fn annotate(&self, id: Id, info: WidgetInfo) {
        self.state().actions.info.insert(id, info);
    }
    pub(super) fn associate(&self, id: Id, label: Id) {
        self.state().actions.labels.insert(id, label);
    }
    pub(super) fn tooltip(&self, id: Id, text: String) {
        self.state().actions.tip_text = Some((id, text))
    }
    pub fn interact(
        &self,
        rect: Rect,
        id: Id,
        sense: Sense,
        enabled: bool,
        layer: i32,
    ) -> Response {
        let mut s = self.state();
        let a = &mut s.actions;
        let enabled = enabled && layer >= a.min_layer;
        let mut out = Response {
            id,
            ctx: self.clone(),
            rect,
            enabled,
            hover: false,
            click: None,
            drag: false,
            start: false,
            stop: false,
            changed: false,
            pointer: None,
        };
        self.input(|i| {
            let pointer = &i.pointer;
            out.hover =
                layer >= a.min_layer && pointer.hover_pos().is_some_and(|p| rect.contains(p));
            if !enabled || !(sense.click || sense.drag) {
                return;
            }
            a.tab_order.push(id);
            if out.hover && sense.click {
                a.cursor = CursorIcon::PointingHand;
            }
            if let Some((button, pos)) = pointer.pressed
                && rect.contains(pos)
                && a.active.is_none()
            {
                a.active = Some((id, button, pos, false));
                a.focus = Some(id);
            }
            if let Some((active, button, start, dragging)) = a.active
                && active == id
            {
                let moved = pointer
                    .interact_pos()
                    .is_some_and(|pos| pos.distance(start) >= 3.);
                let dragging_now = (dragging || moved || !sense.click)
                    && sense.drag
                    && button == PointerButton::Primary;
                out.start = dragging_now && !dragging;
                a.active = Some((active, button, start, dragging_now));
                out.pointer = pointer.interact_pos();
                out.stop = dragging_now && pointer.released == Some(button);
                out.drag = dragging_now && pointer.primary_down();
                if out.hover && sense.click && !dragging_now && pointer.released == Some(button) {
                    out.click = Some(button);
                }
            }
            if a.focus == Some(id) {
                a.focus_rect = Some(rect);
                if sense.click
                    && i.events.iter().any(|e| {
                        matches!(
                            e,
                            Event::Key {
                                key: Key::Enter | Key::Space,
                                pressed: true,
                                repeat: false,
                                ..
                            }
                        )
                    })
                {
                    out.click = Some(PointerButton::Primary)
                }
            }
        });
        out
    }
    pub(crate) fn enqueue(&self, e: Event) {
        let mut events = self.0.events.lock().unwrap();
        if matches!(e, Event::PointerMoved(_))
            && matches!(events.last(), Some(Event::PointerMoved(_)))
        {
            events.pop();
        }
        events.push(e);
        drop(events);
        self.request_repaint();
    }
    pub(super) fn child(
        &self,
        id: ViewportId,
        builder: ViewportBuilder,
        class: ViewportClass,
        draw: impl FnOnce(&Context, ViewportClass),
    ) {
        let mut info = self.input(|i| i.raw.viewports.get(&id).cloned().unwrap_or_default());
        let child = {
            let mut state = self.state();
            let child = state
                .children
                .entry(id)
                .or_insert_with(|| {
                    Self(Arc::new(Shared {
                        wake: self.0.wake.clone(),
                        ..Default::default()
                    }))
                })
                .clone();
            let mut s = child.state();
            s.theme = state.theme;
            s.styles = state.styles.clone();
            info.native_pixels_per_point.get_or_insert(state.scale);
            drop(s);
            child
        };
        let mut raw = RawInput {
            viewport_id: id,
            screen_rect: builder
                .inner_size
                .map(|size| Rect::from_min_size(Pos2::ZERO, size)),
            ..Default::default()
        };
        raw.viewports.insert(id, info);
        child.run(raw, |ctx| draw(ctx, class));
        self.state().outputs.insert(
            id,
            ViewportOutput {
                #[cfg(test)]
                class,
                builder,
                context: child,
            },
        );
    }
    pub fn run(&self, mut raw: RawInput, draw: impl FnOnce(&Context)) -> FrameOutput {
        raw.events.append(&mut *self.0.events.lock().unwrap());
        // A control can change a page or value after it was already painted.
        // Run one clean layout pass after edits, then sleep until the next event.
        if raw
            .events
            .iter()
            .any(|e| !matches!(e, Event::PointerMoved(_) | Event::PointerGone))
        {
            self.request_repaint();
        }
        self.0.paint.clear();
        let blocked = {
            let mut state = self.state();
            state.number += 1;
            state.area = raw
                .screen_rect
                .unwrap_or_else(|| Rect::from_min_size(Pos2::ZERO, vec2(1096., 750.)));
            state.remaining = state.area;
            let a = &mut state.actions;
            a.min_layer = std::mem::take(&mut a.next_layer);
            a.cursor = CursorIcon::Default;
            a.prev_focus = a.focus;
            a.focus_rect = None;
            a.reveal = None;
            a.text_input = None;
            a.info.clear();
            a.labels.clear();
            let blocked = a.min_layer;
            state.scale = self.input_mut(|i| {
                let was_focused = i.focused;
                i.begin(raw);
                if (was_focused && !i.focused) || i.pointer.any_pressed() {
                    a.active = None;
                    a.focus = None;
                    a.keyboard_focus = false;
                }
                if i.key_pressed(Key::Tab) && !a.tab_order.is_empty() {
                    let n = a.tab_order.len();
                    let prev = a.tab_order.iter().position(|&x| a.focus == Some(x));
                    let next = if i.modifiers.shift {
                        (prev.unwrap_or(0) + n - 1) % n
                    } else {
                        prev.map_or(0, |x| (x + 1) % n)
                    };
                    a.focus = Some(a.tab_order[next]);
                    a.reveal = a.focus;
                    a.keyboard_focus = true;
                    self.request_repaint();
                }
                a.tab_order.clear();
                i.viewport().native_pixels_per_point.unwrap_or(1.)
            });
            blocked
        };
        draw(self);
        let (outputs, tip) = {
            let mut state = self.state();
            let outputs = std::mem::take(&mut state.outputs);
            state.children.retain(|id, _| outputs.contains_key(id));
            let a = &mut state.actions;
            // The Tab order is a frame behind when a menu or dialog opens or closes.
            if a.next_layer != blocked {
                self.request_repaint();
            }
            if self.input(|i| i.pointer.any_click()) {
                a.active = None;
            }
            let keyboard = a.focus.filter(|_| a.keyboard_focus).and_then(|id| {
                let info = a.info.get(&id).or_else(|| a.info.get(a.labels.get(&id)?))?;
                Some((id, info.keyboard_hint()?, a.focus_rect?))
            });
            let hovered = a.tip_text.take().and_then(|(id, text)| {
                let pos = self.input(|i| i.pointer.hover_pos())?;
                Some((id, text, Rect::from_min_size(pos, Vec2::ZERO)))
            });
            let tip = keyboard.or(hovered).map(|(id, text, target)| {
                let since = a
                    .tip
                    .filter(|(old, _)| *old == id)
                    .map_or_else(Instant::now, |(_, t)| t);
                a.tip = Some((id, since));
                (text, since.elapsed(), target)
            });
            if tip.is_none() {
                a.tip = None;
            }
            (outputs, tip)
        };
        if let Some((text, elapsed, target)) = tip {
            self.draw_tip(&text, elapsed, target)
        }
        FrameOutput {
            viewport_output: outputs,
            #[cfg(test)]
            shapes: self.0.paint.shapes(),
        }
    }
    /// The target is the pointer, or the whole control for a keyboard hint.
    fn draw_tip(&self, text: &str, elapsed: Duration, target: Rect) {
        let style = self.style();
        let delay = Duration::from_secs_f32(style.interaction.tooltip_delay);
        if elapsed < delay {
            self.request_repaint_after(delay - elapsed);
            return;
        }
        let p = self.painter().with_layer(1000);
        let ink = style.visuals.text_color();
        let font = FontId::proportional(13.);
        let width = (self.content_rect().width() - 40.).clamp(60., 420.);
        let mut g = p.layout(text.to_owned(), font.clone(), ink, width);
        // A driver profile can list hundreds of programs.
        let most = g.line_height() * 12.;
        if g.size().y > most + 0.5 {
            let end = g.closest_index(pos2(width, most - g.line_height() * 0.5));
            let kept = text[..text.floor_char_boundary(end)].trim_end();
            g = p.layout(format!("{kept}…"), font, ink, width);
        }
        let bound = self.content_rect().shrink(4.);
        let size = g.size() + vec2(20., 14.);
        let mut at = target.left_bottom() + vec2(12., 21.);
        let above = target.top() - 8. - size.y;
        if at.y + size.y > bound.bottom() && above >= bound.top() {
            at.y = above;
        }
        let r = Rect::from_min_size(at.min(bound.max - size).max(bound.min), size);
        p.rect_filled(r, 9, style.visuals.window_fill);
        p.rect_stroke(r, 9, style.visuals.window_stroke, StrokeKind::Inside);
        p.galley(r.min + vec2(10., 7.), g, ink);
    }
    pub fn animate_bool(&self, id: Id, value: bool) -> f32 {
        let now = Instant::now();
        let target = f32::from(u8::from(value));
        let offset = self.data_mut(|data| {
            let (prev, last) = data.get_temp::<(f32, Instant)>(id).unwrap_or((target, now));
            let step = now.duration_since(last).as_secs_f32().min(0.02) * 8.;
            let next = prev + (target - prev).clamp(-step, step);
            data.insert_temp(id, (next, now));
            next
        });
        if offset != target {
            self.request_repaint_after(Duration::from_millis(12));
        }
        offset
    }
}
