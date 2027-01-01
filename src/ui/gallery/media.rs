//! Inspect the capture root and Games/<name> without following links.
pub(super) use crate::capture::storage::check_directory;
use crate::widgets::ColorImage;
use anyhow::{Context, Result, ensure};
use chrono::NaiveDateTime;
use image::ImageDecoder;
use std::{
    fs::{self, File},
    io::{BufRead, BufReader, ErrorKind, Read, Write},
    os::windows::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::{Path, PathBuf},
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Storage::FileSystem::{
        DELETE, FILE_ATTRIBUTE_REPARSE_POINT, FILE_DISPOSITION_INFO, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_GENERIC_READ, FILE_SHARE_READ, FileDispositionInfo, SetFileInformationByHandle,
    },
    System::SystemInformation::GetWindowsDirectoryW,
    UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL},
};

const MAX_ENTRIES: usize = 4096;
const MARKER: &[u8] = b"VectorPanel favourite v1\n";
pub(super) const MAX_PNG_BYTES: u64 = 128 << 20;
pub(super) const WIDTH: u32 = 320;
pub(super) const HEIGHT: u32 = 180;

#[derive(Clone, Debug)]
pub(super) struct Item {
    pub path: PathBuf,
    pub kind: &'static str,
    pub date: NaiveDateTime,
    pub bytes: u64,
    pub game: Option<String>,
    pub favourite: bool,
    pub search: String,
    modified: u64,
    created: u64,
}

fn parse(name: &str) -> Option<(&'static str, NaiveDateTime)> {
    let (kind, rest) = name.split_once(' ')?;
    let (stamp, tail) = rest.rsplit_once(' ')?;
    let (suffix, ext) = tail.split_once('.')?;
    let kind = match (kind, ext) {
        ("Screenshot", "png") => "Screenshot",
        ("Recording", "mkv") => "Recording",
        ("Replay", "mkv") => "Replay",
        ("Clip", "mkv" | "mp4" | "gif") => "Clip",
        _ => return None,
    };
    if suffix.len() != 8 || !suffix.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let format = "%Y-%m-%d %H-%M-%S";
    let date = NaiveDateTime::parse_from_str(stamp, format).ok()?;
    (date.format(format).to_string() == stamp).then_some((kind, date))
}

#[derive(Default)]
pub(super) struct Library {
    pub items: Vec<Item>,
    pub truncated: bool,
}

#[cfg(test)]
pub(super) fn scan(folder: &Path) -> Result<Library> {
    scan_for(folder, None)
}

pub(super) fn scan_for(folder: &Path, requested: Option<&Path>) -> Result<Library> {
    if let Err(err) = check_directory(folder) {
        if err
            .downcast_ref::<std::io::Error>()
            .is_some_and(|e| e.kind() == ErrorKind::NotFound)
        {
            return Ok(Library::default());
        }
        return Err(err);
    }
    let mut list = Library::default();
    let mut remaining = MAX_ENTRIES;
    list.add_folder(folder, None, &mut remaining)?;
    let games = folder.join("Games");
    if check_directory(&games).is_ok() {
        for entry in fs::read_dir(&games)? {
            if remaining == 0 {
                list.truncated = true;
                break;
            }
            remaining -= 1;
            let entry = entry?;
            if entry.file_type()?.is_dir() && check_directory(&entry.path()).is_ok() {
                let game = entry.file_name().to_string_lossy().into_owned();
                if list
                    .add_folder(&entry.path(), Some(&game), &mut remaining)
                    .is_err()
                {
                    // One inaccessible game should not hide the rest of the library.
                    list.truncated = true;
                }
            }
        }
    }
    list.items
        .sort_unstable_by_key(|i| std::cmp::Reverse((i.date, i.created)));
    // A new photo may fall outside the scan budget. Validate the full
    // parent path before opening a photo from a shortcut.
    if let Some(path) = requested
        && let Some(parent) = path.parent()
        && (parent == folder || parent.parent() == Some(games.as_path()))
        && check_directory(parent).is_ok()
        && !list.items.iter().any(|i| i.path == path)
        && let Some(item) = Item::inspect(
            path.to_owned(),
            (parent != folder)
                .then(|| parent.file_name()?.to_str())
                .flatten(),
            || fs::symlink_metadata(path),
        )
        && !item.video()
    {
        list.items.insert(0, item);
    }
    Ok(list)
}

impl Library {
    fn add_folder(
        &mut self,
        folder: &Path,
        game: Option<&str>,
        remaining: &mut usize,
    ) -> Result<()> {
        for entry in fs::read_dir(folder)? {
            if *remaining == 0 {
                self.truncated = true;
                break;
            }
            *remaining -= 1;
            let entry = entry?;
            if let Some(item) = Item::inspect(entry.path(), game, || entry.metadata()) {
                self.items.push(item);
            }
        }
        Ok(())
    }
}

fn marker(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".favourite");
    name.into()
}

/// RustCap's desktop recorder writes RustCap-<12 random characters>.png
/// or .mp4. Only copy the selected file, outside managed recording storage.
pub(super) fn import_rustcap(root: &Path, from: &Path) -> Result<PathBuf> {
    use crate::capture::{output, storage};
    use std::io::Seek;
    check_directory(from.parent().context("Choose a local RustCap capture.")?)?;
    ensure!(
        from.file_stem()
            .and_then(|s| s.to_str())
            .and_then(|s| s.strip_prefix("RustCap-"))
            .is_some_and(|s| s.len() == 12 && s.bytes().all(|b| b.is_ascii_alphanumeric())),
        "Choose an original RustCap screenshot or clip."
    );
    let mut input = File::options()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(from)?;
    let info = input.metadata()?;
    ensure!(
        info.is_file()
            && info.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0
            && (12..=80 * 1024 * 1024).contains(&info.len()),
        "Choose a regular RustCap file up to 80 MiB."
    );
    let mut signature = [0u8; 12];
    input.read_exact(&mut signature)?;
    let (label, extension) = match from.extension().and_then(|s| s.to_str()) {
        Some("png") if signature.starts_with(b"\x89PNG\r\n\x1a\n") => ("Screenshot", "png"),
        Some("mp4") if &signature[4..8] == b"ftyp" => ("Clip", "mp4"),
        _ => anyhow::bail!("Expected a RustCap PNG or MP4."),
    };
    input.rewind()?;
    let dir = root.join("Games").join("RustCap");
    storage::prepare_directory(&dir)?;
    let path = output(&dir, label)?.with_extension(extension);
    let mut temp = tempfile::NamedTempFile::new_in(&dir)?;
    ensure!(
        std::io::copy(&mut input, &mut temp)? == info.len(),
        "Incomplete media copy."
    );
    temp.as_file().sync_all()?;
    temp.persist_noclobber(&path)?;
    Ok(path)
}

fn read_marker(path: &Path, delete: bool) -> Result<File> {
    let mut file = File::options()
        .read(true)
        .access_mode(FILE_GENERIC_READ | if delete { DELETE } else { 0 })
        .share_mode(if delete { 0 } else { FILE_SHARE_READ })
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let meta = file.metadata()?;
    ensure!(
        meta.is_file()
            && meta.len() == MARKER.len() as u64
            && meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0,
        "Invalid favourite marker."
    );
    let mut magic = [0; MARKER.len()];
    file.read_exact(&mut magic)?;
    ensure!(magic == MARKER, "Unrecognised favourite marker.");
    Ok(file)
}

impl Item {
    fn inspect(
        path: PathBuf,
        game: Option<&str>,
        metadata: impl FnOnce() -> std::io::Result<fs::Metadata>,
    ) -> Option<Self> {
        let (kind, date) = parse(path.file_name()?.to_str()?)?;
        let meta = metadata().ok()?;
        if !meta.is_file()
            || meta.len() == 0
            || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
        {
            return None;
        }
        let search = format!(
            "{} {} {}",
            game.unwrap_or_default(),
            path.file_name()?.to_str()?,
            date.format("%d %B %Y %H:%M:%S")
        )
        .to_lowercase();
        Some(Self {
            game: game.map(str::to_owned),
            favourite: read_marker(&marker(&path), false).is_ok(),
            search,
            path,
            kind,
            date,
            bytes: meta.len(),
            modified: meta.last_write_time(),
            created: meta.creation_time(),
        })
    }

    pub fn video(&self) -> bool {
        self.kind != "Screenshot"
    }

    pub fn toggle_favourite(&mut self) -> Result<()> {
        let _source = self.open()?;
        let path = marker(&self.path);
        if self.favourite {
            let file = read_marker(&path, true)?;
            let flag = FILE_DISPOSITION_INFO { DeleteFile: true };
            // SAFETY: the exclusively opened handle is the same marker we
            // just verified. An unrelated file cannot replace it during removal.
            if unsafe {
                SetFileInformationByHandle(
                    file.as_raw_handle(),
                    FileDispositionInfo,
                    (&raw const flag).cast(),
                    size_of::<FILE_DISPOSITION_INFO>() as u32,
                )
            } == 0
            {
                return Err(std::io::Error::last_os_error().into());
            }
        } else {
            let mut part =
                tempfile::NamedTempFile::new_in(path.parent().context("Missing folder.")?)?;
            part.write_all(MARKER)?;
            part.as_file().sync_all()?;
            part.persist_noclobber(&path)
                .context("Could not save favourite. Refresh the gallery.")?;
        }
        self.favourite = !self.favourite;
        Ok(())
    }

    // Keep this read handle alive through FFmpeg or ShellExecute. Excluding
    // write/delete sharing also rejects recordings still being written.
    pub fn open(&self) -> Result<File> {
        check_directory(self.path.parent().context("Invalid media path.")?)?;
        let file = File::options()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(&self.path)
            .context("The file is unavailable or still being recorded.")?;
        let meta = file.metadata()?;
        ensure!(
            meta.is_file()
                && meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0
                && self.bytes == meta.len()
                && self.modified == meta.last_write_time()
                && self.created == meta.creation_time(),
            "The file changed. Refresh the gallery."
        );
        Ok(file)
    }

    pub fn decode(
        &self,
        thumbnail: bool,
    ) -> Result<(image::RgbaImage, bool, crate::widgets::Vec2)> {
        ensure!(
            !self.video() && self.bytes <= MAX_PNG_BYTES,
            "Preview unavailable."
        );
        let mut reader = BufReader::new(self.open()?);
        let hdr = super::hdr::tagged(reader.fill_buf()?);
        let mut decoder = image::ImageReader::with_format(reader, image::ImageFormat::Png);
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(16384);
        limits.max_image_height = Some(16384);
        limits.max_alloc = Some(320 << 20);
        decoder.limits(limits);
        let decoder = decoder.into_decoder()?;
        let (w, h) = decoder.dimensions();
        ensure!(
            u64::from(w) * u64::from(h) <= 8192 * 4320,
            "This screenshot is too large to preview."
        );
        let image = image::DynamicImage::from_decoder(decoder)?;
        let image = if thumbnail && (w > WIDTH || h > HEIGHT) {
            image.thumbnail(WIDTH, HEIGHT)
        } else {
            image
        };
        let pixels = if hdr {
            super::hdr::sdr(
                image
                    .as_rgb16()
                    .context("Unexpected HDR screenshot format.")?,
            )
        } else {
            image.into_rgba8()
        };
        Ok((pixels, hdr, crate::widgets::vec2(w as f32, h as f32)))
    }

    pub fn preview(&self) -> Result<(ColorImage, bool)> {
        let (pixels, hdr, size) = self.decode(true)?;
        // Adapted from RustBurner rust/desktop/src/screenshot.rs (MIT).
        // PNG pixels are unpremultiplied. Keep the original aspect ratio.
        let mut image = ColorImage::from_rgba_unmultiplied(
            [pixels.width() as usize, pixels.height() as usize],
            pixels.as_raw(),
        );
        image.source_size = size;
        Ok((image, hdr))
    }

    #[cfg(test)]
    pub fn screenshot(&self) -> Result<ColorImage> {
        self.preview().map(|(image, _)| image)
    }

    pub fn launch(&self, reveal: bool) -> Result<()> {
        let _file = self.open()?;
        let path: Vec<_> = self.path.as_os_str().encode_wide().chain([0]).collect();
        if reveal {
            let mut dir = [0u16; 32768];
            // SAFETY: dir is a writable buffer sized in UTF-16 characters.
            let len = unsafe { GetWindowsDirectoryW(dir.as_mut_ptr(), dir.len() as u32) } as usize;
            ensure!((1..dir.len()).contains(&len), "Cannot locate Explorer.");
            let explorer = PathBuf::from(String::from_utf16(&dir[..len])?).join("explorer.exe");
            std::process::Command::new(explorer)
                .arg("/select,")
                .arg(&self.path)
                .spawn()?;
        } else {
            // SAFETY: only checked media paths are passed as a file name,
            // NUL terminated for the duration of this call. No parameters.
            let rc = unsafe {
                ShellExecuteW(
                    null_mut(),
                    windows_sys::w!("open"),
                    path.as_ptr(),
                    null(),
                    null(),
                    SW_SHOWNORMAL,
                )
            };
            ensure!(
                rc as isize > 32,
                "Choose a default Windows app for this file type."
            );
        }
        Ok(())
    }
}
