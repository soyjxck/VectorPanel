//! Share GPUI's window-specific DirectWrite layout cache between measuring a
//! control and painting it. A layout can move or be clipped without reshaping.
use super::{Painter, ink, origin};
use ecolor::Color32;
use emath::{Pos2, Vec2, vec2};
use gpui::{
    App, FontWeight, TextAlign, TextRun, TextSystem, Window, WindowTextSystem, WrappedLine, font,
    px,
};
use std::{borrow::Cow, cell::RefCell, rc::Rc, sync::Arc};

#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub enum FontFamily {
    #[default]
    Proportional,
    Monospace,
    Name(Arc<str>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct FontId {
    pub family: FontFamily,
    pub size: f32,
}

impl Default for FontId {
    fn default() -> Self {
        Self::proportional(14.5)
    }
}

impl FontId {
    pub fn new(size: f32, family: FontFamily) -> Self {
        Self { family, size }
    }
    pub fn proportional(size: f32) -> Self {
        Self::new(size, FontFamily::Proportional)
    }
    pub fn monospace(size: f32) -> Self {
        Self::new(size, FontFamily::Monospace)
    }

    fn run(&self, len: usize, color: Color32) -> TextRun {
        let mut f = match &self.family {
            FontFamily::Monospace => font("Consolas"),
            FontFamily::Name(name) if &**name == "symbols" => font("Segoe MDL2 Assets"),
            _ => font("Host Grotesk"),
        };
        if let FontFamily::Name(name) = &self.family {
            f.weight = match &**name {
                "display" => FontWeight::SEMIBOLD,
                "semibold" => FontWeight::MEDIUM,
                _ => FontWeight::NORMAL,
            }
        }
        TextRun {
            font: f,
            color: ink(color, 1.),
            len,
            ..Default::default()
        }
    }
}

thread_local! {
    static SYSTEM: RefCell<Option<Rc<WindowTextSystem>>> = const { RefCell::new(None) };
}

fn register(system: &TextSystem) {
    let _ = system.add_fonts(vec![
        Cow::Borrowed(include_bytes!(
            "../../../assets/fonts/HostGrotesk_400Regular.ttf"
        )),
        Cow::Borrowed(include_bytes!(
            "../../../assets/fonts/HostGrotesk_500Medium.ttf"
        )),
        Cow::Borrowed(include_bytes!(
            "../../../assets/fonts/HostGrotesk_600SemiBold.ttf"
        )),
    ]);
}

pub fn install_fonts(cx: &App) {
    register(cx.text_system())
}

pub fn use_text_system(window: &Window) {
    SYSTEM.with(|s| *s.borrow_mut() = Some(window.text_system().clone()));
}

/// A window clears its layout cache only when it paints. Use a separate cache,
/// and replace it now and then, while the window doesn't paint.
pub fn use_new_text_system(cx: &App) {
    let system = WindowTextSystem::new(cx.text_system().clone());
    SYSTEM.with(|s| *s.borrow_mut() = Some(Rc::new(system)));
}

/// For headless input and layout tests outside a window, measure through the
/// same DirectWrite backend without opening a native window.
fn system() -> Rc<WindowTextSystem> {
    SYSTEM.with(|s| {
        s.borrow_mut()
            .get_or_insert_with(|| {
                let platform =
                    gpui_platform_windows::text_system().expect("DirectWrite initialization");
                let text = Arc::new(TextSystem::new(platform));
                register(&text);
                Rc::new(WindowTextSystem::new(text))
            })
            .clone()
    })
}

#[derive(Debug)]
pub struct Galley {
    lines: Vec<WrappedLine>,
    size: Vec2,
    height: f32,
    text: String,
    font: FontId,
    color: Color32,
    width: f32,
}

impl Galley {
    fn shape(text: String, font: FontId, color: Color32, width: f32) -> Arc<Self> {
        let run = font.run(text.len(), color);
        let height = (font.size * 1.25).round().max(1.);
        let limit = width.is_finite().then(|| px(width.max(1.)));
        let lines = system()
            .shape_text(text.clone().into(), px(font.size), &[run], limit, None)
            .unwrap_or_default()
            .into_vec();
        let size = lines.iter().fold(Vec2::ZERO, |size, line| {
            let dims = line.size(px(height));
            vec2(
                size.x.max(dims.width.into()),
                size.y + f32::from(dims.height),
            )
        });
        Arc::new(Self {
            lines,
            size: vec2(size.x, size.y.max(height)),
            height,
            text,
            font,
            color,
            width,
        })
    }

    pub fn size(&self) -> Vec2 {
        self.size
    }
    pub fn text(&self) -> &str {
        &self.text
    }
    pub fn line_height(&self) -> f32 {
        self.height
    }

    pub fn cursor_pos(&self, byte_index: usize) -> Pos2 {
        let mut offset = 0;
        let mut y = 0.;
        let target = byte_index.min(self.text.len());
        for line in &self.lines {
            if target <= offset + line.len() {
                let pos = line
                    .position_for_index(target - offset, px(self.height))
                    .unwrap_or_default();
                return emath::pos2(f32::from(pos.x), y + f32::from(pos.y));
            }
            offset += line.len() + 1;
            y += f32::from(line.size(px(self.height)).height);
        }
        emath::pos2(0., y)
    }

    pub fn closest_index(&self, mut position: Pos2) -> usize {
        let mut offset = 0;
        position.y = position.y.max(0.);
        for line in &self.lines {
            let height = f32::from(line.size(px(self.height)).height);
            if position.y < height {
                let byte = line
                    .closest_index_for_position(origin(position), px(self.height))
                    .unwrap_or_else(|boundary| boundary);
                return offset + byte.min(line.len());
            }
            offset += line.len() + 1;
            position.y -= height;
        }
        self.text.len()
    }

    pub fn x_for_index(&self, byte: usize) -> f32 {
        self.lines.first().map_or(0., |line| {
            f32::from(line.unwrapped_layout.x_for_index(byte.min(line.len())))
        })
    }

    pub fn closest_index_for_x(&self, x: f32) -> usize {
        self.lines
            .first()
            .map_or(0, |line| line.unwrapped_layout.closest_index_for_x(px(x)))
    }

    pub(super) fn with_fallback(self: Arc<Self>, fallback: Color32, opacity: f32) -> Arc<Self> {
        let mut color = if self.color == Color32::PLACEHOLDER {
            fallback
        } else {
            self.color
        };
        if opacity < 1. {
            color = color.gamma_multiply(opacity);
        }
        if self.color == color {
            return self;
        }
        Self::shape(self.text.clone(), self.font.clone(), color, self.width)
    }

    pub(super) fn paint(&self, at: Pos2, window: &mut Window, cx: &mut App) {
        let mut p = origin(at);
        for line in &self.lines {
            let _ = line.paint(p, px(self.height), TextAlign::Left, None, window, cx);
            p.y += line.size(px(self.height)).height;
        }
    }
}

pub struct Wrap {
    pub max_width: f32,
    pub max_rows: usize,
    pub break_anywhere: bool,
}

pub struct LayoutJob {
    text: String,
    font: FontId,
    color: Color32,
    pub wrap: Wrap,
}

impl LayoutJob {
    pub fn simple_singleline(text: String, font: FontId, color: Color32) -> Self {
        Self {
            text,
            font,
            color,
            wrap: Wrap {
                max_width: f32::INFINITY,
                max_rows: 1,
                break_anywhere: false,
            },
        }
    }
}

impl Painter {
    pub fn layout(&self, text: String, font: FontId, color: Color32, width: f32) -> Arc<Galley> {
        Galley::shape(text, font, color, width)
    }
    pub fn layout_no_wrap(&self, text: String, font: FontId, color: Color32) -> Arc<Galley> {
        self.layout(text, font, color, f32::INFINITY)
    }
    pub fn layout_job(&self, job: LayoutJob) -> Arc<Galley> {
        let LayoutJob {
            mut text,
            font,
            color,
            wrap,
        } = job;
        if wrap.max_rows != 1 {
            return self.layout(text, font, color, wrap.max_width);
        }
        text = text.replace(['\n', '\r'], " ");
        let full = self.layout_no_wrap(text.clone(), font.clone(), color);
        if full.size().x <= wrap.max_width {
            return full;
        }
        let dots = self.layout_no_wrap("…".to_owned(), font.clone(), color);
        if dots.size().x > wrap.max_width {
            return self.layout_no_wrap(String::new(), font, color);
        }
        let available = wrap.max_width - dots.size().x;
        let mut end = full.closest_index_for_x(available);
        while end > 0 && (!text.is_char_boundary(end) || full.x_for_index(end) > available) {
            end -= 1;
        }
        if !wrap.break_anywhere
            && let Some(space) = text[..end].rfind(char::is_whitespace)
            && space > 0
        {
            end = space
        }
        text.truncate(end);
        text.push('…');
        self.layout_no_wrap(text, font, color)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::widgets::{PaintList, Rect};

    #[test]
    fn wrap_and_hit_test_keep_utf8_byte_indices() {
        let painter = Painter::new(PaintList::default(), Rect::EVERYTHING);
        let text = "héllo\nvolume level long enough to wrap";
        let galley = painter.layout(
            text.to_string(),
            FontId::proportional(15.),
            Color32::WHITE,
            84.,
        );
        let start = text.find("volume").unwrap();
        assert!(galley.size().y >= 3. * galley.line_height());
        assert_eq!(galley.cursor_pos(start).y, galley.line_height());
        for index in [0, 1, 3, start, start + 2] {
            let point = galley.cursor_pos(index) + vec2(0.1, 0.5 * galley.line_height());
            assert_eq!(galley.closest_index(point), index);
        }
    }

    #[test]
    fn labels_elide_at_a_valid_cluster_boundary() {
        let painter = Painter::new(PaintList::default(), Rect::EVERYTHING);
        let mut job = LayoutJob::simple_singleline(
            "Résumé × Пример".to_string(),
            FontId::proportional(14.),
            Color32::WHITE,
        );
        job.wrap.max_width = 55.;
        job.wrap.break_anywhere = true;
        let galley = painter.layout_job(job);
        assert!(galley.text().ends_with('…'));
        assert!(galley.size().x <= 55.);
        assert_eq!(galley.size().y, galley.line_height());
    }
}
