//! Queue only visible library headers. Decoding and file access stay off the UI thread.
use crate::library::shelf;
use crate::widgets::{ColorImage, Context, TextureHandle, TextureOptions};
use std::{
    collections::{HashMap, VecDeque},
    fs::{self, File},
    io::{Cursor, Read},
    path::{Path, PathBuf},
    sync::mpsc,
    thread,
};

const MAX_BYTES: u64 = 12 << 20;
const CAPACITY: usize = 96;
#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) struct Art {
    pub path: Option<PathBuf>,
    pub steam: Option<u32>,
}

#[derive(Default)]
pub(super) struct Covers {
    items: HashMap<Art, Option<TextureHandle>>,
    recent: VecDeque<Art>,
    worker: Option<Worker>,
}

struct Worker {
    send: mpsc::SyncSender<Art>,
    ready: mpsc::Receiver<(Art, Option<ColorImage>)>,
}

impl Worker {
    fn new(ctx: Context) -> Option<Self> {
        let (send, queue) = mpsc::sync_channel::<Art>(14);
        let (results, ready) = mpsc::sync_channel(14);
        thread::Builder::new()
            .name("Game covers".into())
            .spawn(move || {
                let mut caches = None;
                for job in queue {
                    let image = job.path.as_deref().and_then(decode).or_else(|| {
                        let id = job.steam?;
                        caches
                            .get_or_insert_with(shelf::cache_dirs)
                            .iter()
                            .find_map(|root| steam(root, id))
                    });
                    if results.send((job, image)).is_err() {
                        break;
                    }
                    ctx.request_repaint();
                }
            })
            .ok()?;
        Some(Self { send, ready })
    }
}

impl Covers {
    pub(super) fn get(&mut self, ctx: &Context, art: Art) -> Option<&TextureHandle> {
        if art.path.is_none() && art.steam.is_none() {
            return None;
        }
        if self.worker.is_none() {
            self.worker = Worker::new(ctx.clone())
        }
        let worker = self.worker.as_ref()?;
        for (key, image) in worker.ready.try_iter() {
            if let Some(entry) = self.items.get_mut(&key) {
                *entry =
                    image.map(|img| ctx.load_texture("Game cover", img, TextureOptions::LINEAR));
            }
        }
        if !self.items.contains_key(&art) {
            if worker.send.try_send(art.clone()).is_err() {
                return None;
            }
            if self.items.len() >= CAPACITY
                && let Some(old) = self.recent.pop_front()
            {
                self.items.remove(&old);
            }
            self.items.insert(art.clone(), None);
        }
        self.recent.retain(|p| *p != art);
        self.recent.push_back(art.clone());
        self.items.get(&art)?.as_ref()
    }
    /// Look again for covers that weren't there before.
    pub(super) fn retry(&mut self) {
        // A rescan can find new Steam cache folders. Drop pending requests
        // and let the new worker discover them on the next visible tile.
        self.worker = None;
        self.items.retain(|_, image| image.is_some());
        self.recent.retain(|art| self.items.contains_key(art));
    }
}

// Landscape images first. Newer games keep each one in a folder named after
// its hash, and the images of one game can be in different folders.
fn steam(root: &Path, id: u32) -> Option<ColorImage> {
    let folder = root.join(id.to_string());
    let hashed: Vec<_> = fs::read_dir(&folder)
        .into_iter()
        .flatten()
        .flatten()
        .take(256)
        .filter(|e| {
            let name = e.file_name();
            name.len() == 40 && name.as_encoded_bytes().iter().all(u8::is_ascii_hexdigit)
        })
        .map(|e| e.path())
        .take(32)
        .collect();
    [
        "header",
        "library_header",
        "library_hero",
        "library_600x900",
        "library_capsule",
    ]
    .iter()
    .find_map(|stem| {
        let file = format!("{stem}.jpg");
        decode(&folder.join(&file))
            .or_else(|| decode(&root.join(format!("{id}_{file}"))))
            .or_else(|| hashed.iter().find_map(|dir| decode(&dir.join(&file))))
    })
}

fn decode(path: &Path) -> Option<ColorImage> {
    shelf::local_file(path).ok()?;
    let f = File::open(path).ok()?;
    if f.metadata().ok()?.len() > MAX_BYTES {
        return None;
    }
    let mut buf = vec![];
    f.take(MAX_BYTES + 1).read_to_end(&mut buf).ok()?;
    if buf.len() as u64 > MAX_BYTES {
        return None;
    }
    let mut reader = image::ImageReader::new(Cursor::new(buf))
        .with_guessed_format()
        .ok()?;
    if !matches!(
        reader.format(),
        Some(image::ImageFormat::Jpeg | image::ImageFormat::Png)
    ) {
        return None;
    }
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(96 << 20);
    reader.limits(limits);
    let img = reader.decode().ok()?.thumbnail(600, 400).into_rgba8();
    Some(ColorImage::from_rgba_unmultiplied(
        [img.width() as _, img.height() as _],
        &img,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn modern_and_legacy_steam_headers_and_invalid_formats() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("11");
        std::fs::create_dir(&dir).unwrap();
        let header = dir.join("header.jpg");
        std::fs::write(&header, b"broken").unwrap();
        assert!(steam(root.path(), 11).is_none());
        let image = image::RgbImage::new(740, 320);
        image.save(root.path().join("11_header.jpg")).unwrap();
        assert_eq!(steam(root.path(), 11).unwrap().size[0], 600);
        image::RgbImage::new(300, 300).save(&header).unwrap();
        let result = steam(root.path(), 11).unwrap();
        assert_eq!(result.size[0], result.size[1]);
        assert!(steam(root.path(), 17).is_none());
    }

    #[test]
    fn hashed_steam_folders_prefer_landscape_images() {
        let root = tempfile::tempdir().unwrap();
        let save = |folder: &str, file: &str, width, height| {
            let dir = root.path().join("12").join(folder);
            fs::create_dir_all(&dir).unwrap();
            let image = image::RgbImage::new(width, height);
            image.save(dir.join(file)).unwrap();
        };
        let (a, b) = ("0a".repeat(20), "f3".repeat(20));
        save("not a hash", "header.jpg", 50, 50);
        assert!(steam(root.path(), 12).is_none());
        save(&a, "library_capsule.jpg", 30, 40);
        assert_eq!(steam(root.path(), 12).unwrap().size[1], 400);
        save(&b, "library_hero.jpg", 300, 100);
        assert_eq!(steam(root.path(), 12).unwrap().size, [600, 200]);
        save("", "library_header.jpg", 200, 100);
        assert_eq!(steam(root.path(), 12).unwrap().size, [600, 300]);
    }

    #[test]
    fn a_retry_keeps_loaded_covers_only() {
        let ctx = Context::default();
        let mut covers = Covers::default();
        let image = ColorImage::from_rgba_unmultiplied([1, 1], &[0; 4]);
        for (id, image) in [(1, Some(image)), (2, None)] {
            let art = Art {
                path: None,
                steam: Some(id),
            };
            let image = image.map(|v| ctx.load_texture("test", v, TextureOptions::LINEAR));
            covers.items.insert(art.clone(), image);
            covers.recent.push_back(art);
        }
        covers.retry();
        assert_eq!(covers.items.len(), 1);
        assert_eq!(covers.recent.len(), 1);
        assert_eq!(covers.recent[0].steam, Some(1));
    }
}
