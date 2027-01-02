//! Only the selected thumbnail is retained for live editing. A confirmed
//! export applies the same transform to a fresh full-resolution decode.
use super::{Item, media};
use crate::capture;
use crate::ui::theme::*;
use crate::widgets::*;
use anyhow::{Context as _, Result, ensure};
use image::{
    ImageEncoder,
    codecs::png::{CompressionType, FilterType, PngEncoder},
};
use std::path::PathBuf;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Aspect {
    #[default]
    Original,
    Wide,
    Square,
    Portrait,
}

impl Aspect {
    fn label(self) -> &'static str {
        match self {
            Self::Original => "Original",
            Self::Wide => "16:9",
            Self::Square => "Square",
            Self::Portrait => "9:16",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Crop {
    aspect: Aspect,
    x: u32,
    y: u32,
}

impl Default for Crop {
    fn default() -> Self {
        Self {
            aspect: Aspect::Original,
            x: 50,
            y: 50,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Region {
    left: u32,
    top: u32,
    width: u32,
    height: u32,
}

impl Crop {
    // Use the largest exact whole-pixel crop. All dimensions are bounded by
    // the source decoder. Percentages span the available travel on each axis.
    fn region(self, w: u32, h: u32) -> Option<Region> {
        let (a, b) = match self.aspect {
            Aspect::Original => (w, h),
            Aspect::Wide => (16, 9),
            Aspect::Square => (1, 1),
            Aspect::Portrait => (9, 16),
        };
        let unit = w.checked_div(a)?.min(h.checked_div(b)?);
        if unit == 0 || self.x > 100 || self.y > 100 {
            return None;
        }
        let (width, height) = (unit * a, unit * b);
        Some(Region {
            left: ((w - width) * self.x + 50) / 100,
            top: ((h - height) * self.y + 50) / 100,
            width,
            height,
        })
    }
}

#[derive(Clone, Copy, Default, PartialEq)]
struct Adjustments {
    brightness: i32,
    contrast: i32,
    saturation: i32,
}

impl Adjustments {
    const MONO: Self = Self {
        brightness: 0,
        contrast: 0,
        saturation: -100,
    };
    const VIVID: Self = Self {
        brightness: 2,
        contrast: 12,
        saturation: 26,
    };

    fn apply(self, [r, g, b, a]: [u8; 4]) -> [u8; 4] {
        let [r, g, b] = [r, g, b].map(i32::from);
        // Rec. 709 luma, rounded to whole bytes. Keep alpha unchanged.
        let gray = (54 * r + 183 * g + 19 * b + 128) / 256;
        let channel = |x: i32| {
            let color = 100 * (x - 128) + (x - gray) * self.saturation;
            let scaled = color * (100 + self.contrast) + 1280000 + 12750 * self.brightness;
            ((scaled + 5000) / 10000).clamp(0, 255) as u8
        };
        [channel(r), channel(g), channel(b), a]
    }
}

#[derive(Clone, Copy, Default, PartialEq)]
pub(super) struct Edit {
    color: Adjustments,
    crop: Crop,
    upscale: bool,
}

fn can_double(w: u32, h: u32) -> bool {
    w <= 4096 && h <= 4096 && w * h <= 3840 * 2160
}

impl Edit {
    pub(super) fn save(self, item: &Item) -> Result<PathBuf> {
        ensure!(
            [
                self.color.brightness,
                self.color.contrast,
                self.color.saturation
            ]
            .into_iter()
            .all(|v| (-100..=100).contains(&v)),
            "Invalid screenshot adjustments."
        );
        let (source, _, _) = item.decode(false)?;
        let area = self
            .crop
            .region(source.width(), source.height())
            .context("Invalid screenshot crop.")?;
        let stride = source.width() as usize * 4;
        let row_bytes = area.width as usize * 4;
        let mut pixels = source.into_raw();
        // Compact rows toward the start of the source allocation. No second
        // full-size image or interpolation is needed, including on 8K photos.
        for row in 0..area.height as usize {
            let offset = (row + area.top as usize) * stride + area.left as usize * 4;
            pixels.copy_within(offset..offset + row_bytes, row * row_bytes);
        }
        pixels.truncate(area.height as usize * row_bytes);
        if self.color != Adjustments::default() {
            for pixel in pixels.as_chunks_mut::<4>().0 {
                *pixel = self.color.apply(*pixel);
            }
        }
        let (width, height) = if self.upscale {
            ensure!(
                can_double(area.width, area.height),
                "Crop the image before upscaling."
            );
            let source = image::RgbaImage::from_raw(area.width, area.height, pixels)
                .context("Invalid cropped pixels.")?;
            let resized = image::imageops::resize(
                &source,
                area.width * 2,
                area.height * 2,
                image::imageops::FilterType::Lanczos3,
            );
            pixels = resized.into_raw();
            (area.width * 2, area.height * 2)
        } else {
            (area.width, area.height)
        };
        let folder = item.path.parent().context("Invalid screenshot path.")?;
        media::check_directory(folder)?;
        let target = capture::output(folder, "Screenshot")?.with_extension("png");
        let mut part = tempfile::Builder::new()
            .prefix(".vectorpanel-")
            .rand_bytes(12)
            .suffix(".part")
            .tempfile_in(folder)?;
        PngEncoder::new_with_quality(
            part.as_file_mut(),
            CompressionType::Fast,
            FilterType::Adaptive,
        )
        .write_image(&pixels, width, height, image::ExtendedColorType::Rgba8)?;
        ensure!(
            (1..=media::MAX_PNG_BYTES).contains(&part.as_file().metadata()?.len()),
            "Edited screenshot is too large to save."
        );
        part.as_file().sync_all()?;
        part.persist_noclobber(&target)
            .context("Could not save the screenshot without replacing a file.")?;
        Ok(target)
    }
}

#[derive(Default)]
pub(super) struct Editor {
    pub source: Option<ColorImage>,
    edit: Edit,
    rendered: Adjustments,
    texture: Option<TextureHandle>,
}

impl Editor {
    // Use full-resolution coordinates to sample the bounded thumbnail.
    // Moving a crop never uploads another texture.
    pub fn preview_crop(&self) -> Option<(Rect, Vec2)> {
        let size = self.source.as_ref()?.source_size;
        let area = self.edit.crop.region(size.x as u32, size.y as u32)?;
        let min = pos2(area.left as f32 / size.x, area.top as f32 / size.y);
        let max = pos2(
            (area.left + area.width) as f32 / size.x,
            (area.top + area.height) as f32 / size.y,
        );
        // Keep the requested aspect ratio even when the thumbnail's
        // dimensions were rounded to the nearest pixel.
        Some((
            Rect::from_min_max(min, max),
            vec2(area.width as f32, area.height as f32),
        ))
    }

    pub fn preview(&mut self, ctx: &Context) -> Option<&TextureHandle> {
        if self.edit.color == Adjustments::default() {
            return None;
        }
        if self.rendered != self.edit.color {
            let mut pixels = self.source.clone()?;
            for c in &mut pixels.pixels {
                let [r, g, b, a] = self.edit.color.apply(c.to_srgba_unmultiplied());
                *c = Color32::from_rgba_unmultiplied(r, g, b, a);
            }
            if let Some(handle) = &mut self.texture {
                handle.set(pixels, TextureOptions::LINEAR);
            } else {
                self.texture =
                    Some(ctx.load_texture("adjusted-preview", pixels, TextureOptions::LINEAR));
            }
            self.rendered = self.edit.color;
        }
        self.texture.as_ref()
    }

    pub fn controls(&mut self, ui: &mut Ui, can_save: bool) -> Option<Edit> {
        let size = self.source.as_ref()?.source_size;
        let (w, h) = (size.x as u32, size.y as u32);
        let old = self.edit;
        rule(ui);
        ui.spacing_mut().slider_width = (ui.available_width() - 190.).clamp(60., 420.);
        let crop = &mut self.edit.crop;
        ui.horizontal_wrapped(|ui| {
            ui.label(heading("Crop", 16.));
            ComboBox::from_id_salt("crop-aspect")
                .width(112.)
                .selected_text(crop.aspect.label())
                .show_ui(ui, |ui| {
                    for aspect in [
                        Aspect::Original,
                        Aspect::Wide,
                        Aspect::Square,
                        Aspect::Portrait,
                    ] {
                        let preset = Crop {
                            aspect,
                            ..Crop::default()
                        };
                        if preset.region(w, h).is_some()
                            && ui
                                .selectable_label(crop.aspect == aspect, aspect.label())
                                .clicked()
                        {
                            *crop = preset;
                        }
                    }
                });
            if let Some(area) = crop.region(w, h) {
                ui.label(note(format!("{} × {}", area.width, area.height)));
            }
        });
        let area = crop.region(w, h)?;
        for (label, offset, travel) in [
            ("Horizontal", &mut crop.x, w - area.width),
            ("Vertical", &mut crop.y, h - area.height),
        ] {
            if travel > 0 {
                ui.horizontal(|ui| {
                    let text = ui.add_sized([88., 24.], Label::new(heading(label, 13.5)));
                    ui.add(Slider::new(offset, 0..=100).suffix("%"))
                        .labelled_by(text.id);
                });
            }
        }
        ui.horizontal_wrapped(|ui| {
            ui.label(heading("Adjust", 16.));
            if regular(ui, "Vivid").clicked() {
                self.edit.color = Adjustments::VIVID;
            }
            if regular(ui, "Mono").clicked() {
                self.edit.color = Adjustments::MONO;
            }
            if flat(ui, "Reset").clicked() {
                self.edit = Edit::default();
            }
        });
        let settings = &mut self.edit.color;
        for (label, v) in [
            ("Brightness", &mut settings.brightness),
            ("Contrast", &mut settings.contrast),
            ("Saturation", &mut settings.saturation),
        ] {
            ui.horizontal(|ui| {
                let text = ui.add_sized([88., 24.], Label::new(heading(label, 13.5)));
                ui.add(Slider::new(v, -100..=100).suffix("%"))
                    .labelled_by(text.id);
            });
        }
        let allowed = can_double(area.width, area.height);
        if !allowed {
            self.edit.upscale = false;
        }
        ui.add_enabled_ui(allowed, |ui| {
            ui.checkbox(&mut self.edit.upscale, "2× Lanczos interpolation");
        });
        if self.edit.upscale {
            ui.label(note(format!(
                "PNG output   {} × {}",
                area.width * 2,
                area.height * 2
            )));
        } else if !allowed {
            ui.label(note(
                "To upscale, crop to 8.3 MP or less with both sides at most 4096 px.",
            ));
        }
        if old != self.edit {
            ui.ctx().request_repaint();
        }
        let cropped = self
            .edit
            .crop
            .region(w, h)
            .is_some_and(|r| r.width != w || r.height != h);
        ui.add_enabled_ui(
            can_save && (self.edit.upscale || cropped || self.edit.color != Adjustments::default()),
            |ui| primary(ui, "Save PNG copy").clicked(),
        )
        .inner
        .then_some(self.edit)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lanczos_export_doubles_the_crop_and_rejects_oversized_requests() {
        let dir = super::super::tests::temp();
        let path = super::super::tests::png(dir.path());
        let item = media::scan(dir.path()).unwrap().items.pop().unwrap();
        let copy = Edit {
            upscale: true,
            ..Default::default()
        }
        .save(&item)
        .unwrap();
        assert_eq!(image::image_dimensions(copy).unwrap(), (1280, 360));
        assert_eq!(image::image_dimensions(path).unwrap(), (640, 180));
        assert!(can_double(3840, 2160));
        assert!(!can_double(3840, 2161));
        assert!(!can_double(u32::MAX, 1));
    }
    #[test]
    fn crop_uses_largest_exact_pixel_ratio_and_rejects_too_small_inputs() {
        for (aspect, expected) in [
            (Aspect::Original, (1921, 1081)),
            (Aspect::Wide, (1920, 1080)),
            (Aspect::Square, (1081, 1081)),
            (Aspect::Portrait, (603, 1072)),
        ] {
            let crop = Crop {
                aspect,
                x: 100,
                y: 100,
            };
            let area = crop.region(1921, 1081).unwrap();
            assert_eq!((area.width, area.height), expected);
            assert_eq!(area.left + area.width, 1921);
            assert_eq!(area.top + area.height, 1081);
        }
        let portrait = Crop {
            aspect: Aspect::Portrait,
            ..Crop::default()
        };
        assert_eq!(
            portrait.region(640, 180),
            Some(Region {
                left: 271,
                top: 2,
                width: 99,
                height: 176
            })
        );
        assert!(portrait.region(8, 16).is_none());
        assert!(Crop::default().region(0, 0).is_none());
    }

    #[test]
    fn crop_preview_and_saved_pixels_use_the_same_position_and_preserve_original() {
        let dir = super::super::tests::temp();
        let path = dir
            .path()
            .join("Screenshot 2027-01-01 08-00-00 01020304.png");
        let pattern =
            image::RgbaImage::from_fn(640, 181, |x, y| image::Rgba([x as u8, y as u8, 57, 255]));
        pattern.save(&path).unwrap();
        let original = std::fs::read(&path).unwrap();
        let item = media::scan(dir.path()).unwrap().items.pop().unwrap();
        let mut editor = Editor {
            source: Some(item.screenshot().unwrap()),
            ..Default::default()
        };
        editor.edit.crop = Crop {
            aspect: Aspect::Wide,
            x: 100,
            y: 100,
        };
        editor.edit.color = Adjustments::MONO;
        let (uv, dimensions) = editor.preview_crop().unwrap();
        assert_eq!(dimensions, vec2(320., 180.));
        assert_eq!(uv.min, pos2(0.5, 1. / 181.));
        assert_eq!(uv.max, pos2(1., 1.));
        let copy = editor.edit.save(&item).unwrap();
        let result = image::open(copy).unwrap().into_rgba8();
        assert_eq!(result.dimensions(), (320, 180));
        for (x, y, pixel) in result.enumerate_pixels() {
            assert_eq!(
                pixel.0,
                Adjustments::MONO.apply(pattern.get_pixel(x + 320, y + 1).0)
            );
        }
        assert_eq!(std::fs::read(path).unwrap(), original);
    }

    #[test]
    fn crop_controls_fit_the_compact_overlay() {
        let ctx = Context::default();
        crate::ui::theme::install(&ctx);
        let mut image = ColorImage::filled([320, 180], Color32::GREEN);
        image.source_size = vec2(3840., 2160.);
        let mut editor = Editor {
            source: Some(image),
            ..Default::default()
        };
        editor.edit.crop.aspect = Aspect::Portrait;
        for width in [260., 284., 390., 900.] {
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 620.))),
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                CentralPanel::default().frame(Frame::NONE).show(ctx, |ui| {
                    assert!(editor.controls(ui, true).is_none());
                    assert!(
                        ui.min_rect().width() <= width + 1.,
                        "{width} / {:?}",
                        ui.min_rect()
                    );
                });
            });
        }
    }

    #[test]
    fn transforms_preserve_alpha_and_reset_is_identity() {
        let rgba = [23, 127, 239, 67];
        assert_eq!(Adjustments::default().apply(rgba), rgba);
        let [r, g, b, a] = Adjustments::MONO.apply(rgba);
        assert_eq!([r, g, b], [r, r, r]);
        assert_eq!(a, 67);
        assert_ne!(Adjustments::VIVID.apply(rgba), rgba);
    }

    #[test]
    fn saves_original_size_and_preserves_original_pixels() {
        let folder = super::super::tests::temp();
        let path = super::super::tests::png(folder.path());
        let item = media::scan(folder.path()).unwrap().items.pop().unwrap();
        let original = std::fs::read(&path).unwrap();
        let copy = Edit {
            color: Adjustments::MONO,
            ..Edit::default()
        }
        .save(&item)
        .unwrap();
        assert_ne!(copy, path);
        assert_eq!(std::fs::read(&path).unwrap(), original);
        let edited = image::open(copy).unwrap().into_rgba8();
        assert_eq!(edited.dimensions(), (640, 180));
        assert_eq!(
            edited.get_pixel(450, 100).0,
            Adjustments::MONO.apply([22, 47, 99, 255])
        );
        assert_eq!(media::scan(folder.path()).unwrap().items.len(), 2);
    }
}
