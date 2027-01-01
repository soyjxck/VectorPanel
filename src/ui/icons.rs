//! The shell can block on a cold disk. Only queue icons for visible rows and
//! keep all shell/GDI resources on the worker that created them.
use crate::widgets::{ColorImage, Context, TextureHandle, TextureId, TextureOptions};
use std::{
    collections::HashMap,
    path::{Component, Path, Prefix},
    ptr::{null, null_mut},
    sync::mpsc::{self, Receiver, SyncSender},
    thread,
};
use windows_sys::Win32::{
    Graphics::Gdi::{
        BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS,
        DeleteDC, DeleteObject, GdiFlush, SelectObject,
    },
    Storage::FileSystem::GetDriveTypeW,
    System::Com::{
        COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
    },
    UI::{
        Shell::{SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON, SHGetFileInfoW},
        WindowsAndMessaging::{DI_NORMAL, DestroyIcon, DrawIconEx, HICON},
    },
};

#[derive(Default)]
pub struct Icons {
    // None means pending or unavailable. Don't retry broken paths every frame.
    cache: HashMap<String, Option<TextureHandle>>,
    worker: Option<Worker>,
}

impl Icons {
    pub fn get(&mut self, ctx: &Context, exe: &str) -> Option<TextureId> {
        if !Path::new(exe).is_absolute() {
            return None;
        }
        if self.worker.is_none() {
            self.worker = Worker::start(ctx.clone());
        }
        let worker = self.worker.as_ref()?;
        for (path, image) in worker.ready.try_iter() {
            let handle =
                image.map(|value| ctx.load_texture("Program icon", value, TextureOptions::LINEAR));
            self.cache.insert(path, handle);
        }
        if let Some(item) = self.cache.get(exe) {
            return item.as_ref().map(TextureHandle::id);
        }
        // Scrolling rapidly should neither block rendering nor leave a large
        // backlog. Retry any visible row skipped here on the next repaint.
        if worker.jobs.try_send(exe.to_owned()).is_ok() {
            self.cache.insert(exe.to_owned(), None);
        }
        None
    }
}

struct Worker {
    jobs: SyncSender<String>,
    ready: Receiver<(String, Option<ColorImage>)>,
}

impl Worker {
    fn start(ctx: Context) -> Option<Self> {
        let (jobs, queue) = mpsc::sync_channel::<String>(48);
        let (results, ready) = mpsc::channel();
        thread::Builder::new()
            .name("program icons".into())
            .spawn(move || {
                // SAFETY: Initialize COM once on this thread. Dropping the owner
                // disconnects the queue so the worker can release its apartment.
                let flags = (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32;
                if unsafe { CoInitializeEx(null(), flags) } < 0 {
                    return;
                }
                for exe in queue {
                    let image = load(&exe);
                    if results.send((exe, image)).is_err() {
                        break;
                    }
                    ctx.request_repaint();
                }
                unsafe { CoUninitialize() };
            })
            .ok()?;
        Some(Self { jobs, ready })
    }
}

fn load(exe: &str) -> Option<ColorImage> {
    let path = Path::new(exe);
    let Component::Prefix(prefix) = path.components().next()? else {
        return None;
    };
    let Prefix::Disk(letter) = prefix.kind() else {
        return None;
    };
    let drive = [letter as u16, b':' as u16, b'\\' as u16, 0];
    // SAFETY: A NUL-terminated drive root. Avoid mapped network drives.
    if !matches!(unsafe { GetDriveTypeW(drive.as_ptr()) }, 2 | 3)
        || !path.is_absolute()
        || !path
            .extension()
            .is_some_and(|s| s.eq_ignore_ascii_case("exe"))
        || exe.contains('\0')
        || !path.is_file()
    {
        return None;
    }
    let wide: Vec<_> = exe.encode_utf16().chain([0]).collect();
    let mut info = SHFILEINFOW::default();
    // SAFETY: The shell writes a fresh owned HICON into our output structure.
    // Copy the pixels and release the icon, including on drawing failure.
    unsafe {
        if SHGetFileInfoW(
            wide.as_ptr(),
            0,
            &mut info,
            size_of::<SHFILEINFOW>() as u32,
            SHGFI_ICON | SHGFI_LARGEICON,
        ) == 0
            || info.hIcon.is_null()
        {
            return None;
        }
        let image = draw(info.hIcon);
        DestroyIcon(info.hIcon);
        image
    }
}

unsafe fn draw(icon: HICON) -> Option<ColorImage> {
    const N: usize = 32;
    const BYTES: usize = N * N * 4;
    let bitmap = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: N as i32,
            biHeight: -((N * 2) as i32), // top-down, two backgrounds
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        },
        ..Default::default()
    };
    // SAFETY: A 32-bit DIB has no row padding. The bitmap stays selected while
    // drawing. GdiFlush completes pending writes before we read its pixels.
    unsafe {
        let dc = CreateCompatibleDC(null_mut());
        if dc.is_null() {
            return None;
        }
        let mut pixels = null_mut();
        let dib = CreateDIBSection(dc, &bitmap, DIB_RGB_COLORS, &mut pixels, null_mut(), 0);
        if dib.is_null() {
            DeleteDC(dc);
            return None;
        }
        let previous = SelectObject(dc, dib);
        let mut result = None;
        if !previous.is_null() && !pixels.is_null() {
            let ptr = pixels.cast::<u8>();
            ptr.write_bytes(0, BYTES);
            ptr.add(BYTES).write_bytes(255, BYTES);
            let paint =
                |y| DrawIconEx(dc, 0, y, icon, N as i32, N as i32, 0, null_mut(), DI_NORMAL);
            if paint(0) != 0 && paint(N as i32) != 0 && GdiFlush() != 0 {
                // DrawIconEx may leave the alpha byte undefined for mask-based
                // icons. The difference between white and black gives coverage
                // for both legacy masks and modern alpha-blended icons.
                let data = std::slice::from_raw_parts_mut(ptr, BYTES * 2);
                let (dark, light) = data.split_at_mut(BYTES);
                for (pixel, white) in dark
                    .as_chunks_mut::<4>()
                    .0
                    .iter_mut()
                    .zip(light.as_chunks::<4>().0)
                {
                    pixel[3] = 255 - white[0].saturating_sub(pixel[0]);
                    pixel.swap(0, 2);
                }
                result = Some(ColorImage::from_rgba_premultiplied([N, N], dark));
            }
        }
        if !previous.is_null() {
            SelectObject(dc, previous);
        }
        DeleteObject(dib);
        DeleteDC(dc);
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn rejects_nonlocal_or_relative_paths() {
        assert!(load("game.exe").is_none());
        assert!(load(r"\\server\share\game.exe").is_none());
        assert!(load(r"\\?\C:\game.exe").is_none());
    }

    #[test]
    fn async_icon_is_cached() {
        let ctx = Context::default();
        let mut icons = Icons::default();
        let path = std::env::current_exe()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        assert!(icons.get(&ctx, &path).is_none());
        let start = Instant::now();
        let id = loop {
            if let Some(id) = icons.get(&ctx, &path) {
                break id;
            }
            assert!(start.elapsed() < Duration::from_secs(5), "No icon returned");
            thread::sleep(Duration::from_millis(10));
        };
        assert_eq!(icons.get(&ctx, &path), Some(id));
        assert_eq!(icons.cache.len(), 1);
        assert_eq!(icons.cache[&path].as_ref().unwrap().size(), [32, 32]);
    }
}
