//! GPUI's Windows platform owns D3D11, text layout, input and native windows.
//! Keep the model's wake channel independent of frame delivery so tray and
//! capture events continue to work when the main window is hidden.
mod events;
mod platform;

use crate::widgets as w;
use anyhow::{Context as _, Result};
use gpui::{
    AsyncApp, Bounds, Window, WindowBounds, WindowHandle, WindowOptions, prelude::*, px, size,
};
use raw_window_handle::{HandleError, HasWindowHandle};
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    rc::Rc,
    time::Duration,
};

pub struct CreationContext<'a> {
    pub context: w::Context,
    window: &'a Window,
}
impl HasWindowHandle for CreationContext<'_> {
    fn window_handle(&self) -> Result<raw_window_handle::WindowHandle<'_>, HandleError> {
        HasWindowHandle::window_handle(self.window)
    }
}
pub trait View: 'static {
    fn update(&mut self, ctx: &w::Context);
    fn window_failed(&mut self, _id: w::ViewportId, _message: &str) {}
}
/// Passes without a paint before the text layout cache is replaced. A hidden,
/// minimized or cloaked window never paints, but its model keeps running.
const UNPAINTED: u32 = 300;

struct Surface {
    context: w::Context,
    model: Option<Box<dyn View>>,
    close: Rc<std::cell::Cell<bool>>,
    focus: gpui::FocusHandle,
    unpainted: u32,
}
impl Surface {
    fn new(
        context: w::Context,
        model: Option<Box<dyn View>>,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let close = Rc::new(std::cell::Cell::new(false));
        let signal = close.clone();
        let wake = context.clone();
        window.on_window_should_close(cx, move |_, _| {
            signal.set(true);
            wake.request_repaint();
            false
        });
        cx.observe_window_bounds(window, |s, _, _| s.context.request_repaint())
            .detach();
        cx.observe_window_activation(window, |s, _, _| s.context.request_repaint())
            .detach();
        cx.observe_window_visibility(window, |s, _, _, _| s.context.request_repaint())
            .detach();
        Self {
            context,
            model,
            close,
            focus,
            unpainted: 0,
        }
    }
    fn info(&self, window: &Window) -> w::ViewportInfo {
        let rect = window.bounds();
        let origin = w::pos2(rect.origin.x.into(), rect.origin.y.into());
        let size = window.viewport_size();
        let inner = w::Rect::from_min_size(origin, w::vec2(size.width.into(), size.height.into()));
        w::ViewportInfo {
            inner_rect: Some(inner),
            outer_rect: Some(w::Rect::from_min_size(
                origin,
                w::vec2(rect.size.width.into(), rect.size.height.into()),
            )),
            native_pixels_per_point: Some(window.scale_factor()),
            focused: Some(window.is_window_active()),
            minimized: Some(platform::minimized(window)),
            close_requested: self.close.replace(false),
        }
    }
}
impl Render for Surface {
    fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        self.unpainted = 0;
        let context = self.context.clone();
        let keyboard = context.clone();
        let focus = self.focus.clone();
        gpui::div()
            .size_full()
            .track_focus(&self.focus)
            .on_key_down(move |event, _, cx| events::key(event, cx, &keyboard))
            .child(
                gpui::canvas(
                    |_, _, _| (),
                    move |_, _, window, cx| {
                        events::mouse(window, &context);
                        if let Some(input) = context.text_input() {
                            window.handle_input(&focus, events::Field(context.clone(), input), cx);
                        }
                        w::paint_scene(&context.paint_list(), window, cx);
                    },
                )
                .size_full(),
            )
    }
}

pub fn run<V: View>(
    title: &'static str,
    initial: [f32; 2],
    min: [f32; 2],
    at_login: bool,
    make: impl FnOnce(&CreationContext<'_>) -> V + 'static,
) -> Result<()> {
    let result = Rc::new(RefCell::new(None));
    let exit = result.clone();
    let platform = gpui_platform_windows::WindowsPlatform::new(false)?;
    gpui::Application::with_platform(Rc::new(platform)).run(move |cx| {
        w::install_fonts(cx);
        let screen = cx
            .primary_display()
            .map(|d| d.bounds().size)
            .unwrap_or_else(|| size(px(1280.), px(800.)));
        let compact =
            cfg!(feature = "ui-smoke-test") && std::env::var_os("VECTOR_PANEL_COMPACT").is_some();
        let initial = if compact { min } else { initial };
        let size0 = size(
            px(initial[0].min((f32::from(screen.width) - 48.).max(min[0]))),
            px(initial[1].min((f32::from(screen.height) - 94.).max(min[1]))),
        );
        let bounds = Bounds::centered(None, size0, cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_min_size: Some(size(px(min[0]), px(min[1]))),
            titlebar: Some(gpui::TitlebarOptions {
                title: Some(title.into()),
                ..Default::default()
            }),
            app_id: Some("VectorPanel".into()),
            show: !at_login && !cfg!(feature = "ui-smoke-test"),
            focus: !at_login && !cfg!(feature = "ui-smoke-test"),
            ..Default::default()
        };
        let (send, recv) = async_channel::bounded(1);
        let context = w::Context::connected(send);
        let root = context.clone();
        let open = cx.open_window(options, move |window, cx| {
            w::use_text_system(window);
            let model = make(&CreationContext {
                context: root.clone(),
                window,
            });
            cx.new(|cx| Surface::new(root, Some(Box::new(model)), window, cx))
        });
        cx.spawn(async move |cx| {
            let status = async {
                let handle = open.await?;
                #[cfg(feature = "ui-smoke-test")]
                {
                    let (hwnd, scale) = handle.update(cx, |_, window, _| {
                        (platform::hwnd(window), window.scale_factor())
                    })?;
                    platform::show_smoke_window(hwnd, scale, initial)?;
                }
                session(cx, handle, context, recv, at_login).await
            }
            .await;
            exit.replace(Some(status));
            cx.update(|cx| cx.quit());
        })
        .detach();
    });
    result
        .take()
        .context("GPUI exited before completing the session")?
}

type Handle = WindowHandle<Surface>;
async fn session(
    cx: &mut AsyncApp,
    root: Handle,
    context: w::Context,
    recv: async_channel::Receiver<()>,
    at_login: bool,
) -> Result<()> {
    let mut children = HashMap::<w::ViewportId, Handle>::new();
    let mut unavailable = HashSet::new();
    let mut first = true;
    loop {
        context.begin_update();
        let mut raw = w::RawInput::default();
        for (&id, &handle) in &children {
            if let Ok(info) = handle.update(cx, |view, window, _| view.info(window)) {
                raw.viewports.insert(id, info);
            }
        }
        let (mut commands, outputs, hwnd, close) = root.update(cx, |view, window, cx| {
            view.unpainted += 1;
            if view.unpainted < UNPAINTED {
                w::use_text_system(window);
            } else if view.unpainted.is_multiple_of(UNPAINTED) {
                w::use_new_text_system(cx);
            }
            let info = view.info(window);
            raw.screen_rect = info
                .inner_rect
                .map(|r| w::Rect::from_min_size(w::Pos2::ZERO, r.size()));
            let close = info.close_requested;
            raw.viewports.insert(w::ViewportId::ROOT, info);
            let output = context.run(raw, |ctx| view.model.as_mut().unwrap().update(ctx));
            cx.notify();
            (
                context.commands(),
                output.viewport_output,
                platform::hwnd(window),
                close,
            )
        })?;
        if first
            && at_login
            && !commands
                .iter()
                .any(|c| matches!(c, w::ViewportCommand::Visible(false)))
        {
            commands.push(w::ViewportCommand::Visible(true));
        }
        first = false;
        if (close
            && !commands
                .iter()
                .any(|cmd| matches!(cmd, w::ViewportCommand::CancelClose)))
            || commands
                .iter()
                .any(|cmd| matches!(cmd, w::ViewportCommand::Close))
        {
            for child in children.values() {
                let _ = child.update(cx, |_, win, _| win.remove_window());
            }
            root.update(cx, |s, window, _| {
                s.model.take();
                window.remove_window()
            })?;
            return Ok(());
        }
        apply(cx, root, hwnd, commands, &context)?;
        children.retain(|id, handle| {
            if outputs.contains_key(id) {
                return true;
            }
            let _ = handle.update(cx, |_, window, _| window.remove_window());
            false
        });
        // An unavailable HUD or menu must not stop a recording or discard a
        // pending settings edit. Retry once the user reopens that window.
        unavailable.retain(|id| outputs.contains_key(id));
        for (id, output) in outputs {
            if unavailable.contains(&id) {
                output.context.commands();
                continue;
            }
            if let Err(error) = update_child(cx, &mut children, id, output).await {
                if let Some(handle) = children.remove(&id) {
                    let _ = handle.update(cx, |_, win, _| win.remove_window());
                }
                unavailable.insert(id);
                root.update(cx, |view, _, _| {
                    if let Some(model) = view.model.as_mut() {
                        model.window_failed(id, &format!("{error:#}"));
                    }
                })?;
                context.request_repaint();
            }
        }
        loop {
            let delay = context.wait_time();
            if delay.is_zero() {
                break;
            }
            let timer = cx.background_executor().timer(delay);
            futures_lite::future::race(
                async {
                    let _ = recv.recv().await;
                },
                async {
                    timer.await;
                },
            )
            .await;
        }
        // Always yield the UI thread, even when a control needs another frame.
        cx.background_executor()
            .timer(Duration::from_millis(1))
            .await;
    }
}
async fn update_child(
    cx: &mut AsyncApp,
    children: &mut HashMap<w::ViewportId, Handle>,
    id: w::ViewportId,
    output: w::ViewportOutput,
) -> Result<()> {
    let child = output.context;
    let mut b = output.builder;
    let commands = child.commands();
    for command in &commands {
        match *command {
            w::ViewportCommand::OuterPosition(pos) => b.position = Some(pos),
            w::ViewportCommand::InnerSize(size) => b.inner_size = Some(size),
            _ => {}
        }
    }
    let opening = !children.contains_key(&id);
    if opening {
        let view = child.clone();
        let title = b.title.clone();
        let handle = cx
            .open_window(platform::options(&b), move |window, cx| {
                window.set_window_title(&title);
                cx.new(|cx| Surface::new(view, None, window, cx))
            })
            .await?;
        children.insert(id, handle);
        child.request_repaint();
    }
    let handle = children[&id];
    let (hwnd, scale) = handle.update(cx, |_, win, cx| {
        cx.notify();
        (platform::hwnd(win), win.scale_factor())
    })?;
    platform::position(hwnd, &b, scale, opening)?;
    apply(cx, handle, hwnd, commands, &child)
}
fn apply(
    cx: &mut AsyncApp,
    _handle: Handle,
    hwnd: isize,
    commands: Vec<w::ViewportCommand>,
    _context: &w::Context,
) -> Result<()> {
    use w::ViewportCommand::*;
    for command in commands {
        match command {
            Clipboard(text) => cx.update(|cx| {
                cx.write_clipboard(
                    gpui::ClipboardKind::Standard,
                    gpui::ClipboardItem::new_string(text),
                )
            }),
            Url(url) => cx.update(|cx| cx.open_url(&url)),
            #[cfg(feature = "ui-smoke-test")]
            Screenshot => {
                let img =
                    cx.update_window(_handle.into(), |_, win, cx| win.capture_screenshot(cx))??;
                let width = u32::from(img.size().width);
                let height = u32::from(img.size().height);
                let mut bytes = img.into_bytes();
                for pixel in bytes.as_chunks_mut::<4>().0 {
                    pixel.swap(0, 2);
                }
                let rgba =
                    image::RgbaImage::from_raw(width, height, bytes).context("GPUI screenshot")?;
                _context.enqueue(w::Event::Screenshot {
                    image: std::sync::Arc::new(rgba),
                });
            }
            _ => platform::command(hwnd, command),
        }
    }
    Ok(())
}
