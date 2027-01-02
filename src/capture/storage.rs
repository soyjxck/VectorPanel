//! An optional budget for complete recordings and saved replays. Only files
//! enrolled by the recorder can be removed. The gallery may contain imports.
use super::Options;
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::ErrorKind,
    os::windows::{
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::{Component, Path, PathBuf},
};
use windows_sys::Win32::Storage::FileSystem::{
    DELETE, FILE_ATTRIBUTE_REPARSE_POINT, FILE_DISPOSITION_INFO, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_READ_ATTRIBUTES, FileDispositionInfo, SetFileInformationByHandle,
};

pub(crate) fn check_directory(folder: &Path) -> Result<()> {
    directory(folder, false)
}

pub(crate) fn prepare_directory(folder: &Path) -> Result<()> {
    directory(folder, true)
}

fn directory(folder: &Path, create: bool) -> Result<()> {
    super::check_folder(folder)?;
    for component in folder.components() {
        if let Component::Normal(name) = component {
            ensure!(
                !name.to_string_lossy().contains([':', '"', '\0']),
                "Invalid folder name."
            );
        }
    }
    for path in folder.ancestors().collect::<Vec<_>>().into_iter().rev() {
        // Check each parent before creating a subdirectory. A reparse point
        // below a local drive can redirect automatic captures to another volume.
        let meta = match fs::symlink_metadata(path) {
            Err(e) if create && e.kind() == ErrorKind::NotFound => {
                if let Err(e) = fs::create_dir(path)
                    && e.kind() != ErrorKind::AlreadyExists
                {
                    return Err(e).context("Could not create the capture folder");
                }
                fs::symlink_metadata(path)?
            }
            result => result?,
        };
        ensure!(
            meta.is_dir() && meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0,
            "Choose a local folder without links or junctions."
        );
    }
    Ok(())
}

#[derive(Serialize, Deserialize)]
struct Entry {
    file: PathBuf,
    size: u64,
    created: u64,
    modified: u64,
}

impl Entry {
    fn matches(&self, meta: &fs::Metadata) -> bool {
        meta.is_file()
            && meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0
            && self.size == meta.len()
            && self.created == meta.creation_time()
            && self.modified == meta.last_write_time()
    }

    fn existing(&self, base: &Path) -> Option<PathBuf> {
        let name = self.file.file_name()?.to_str()?;
        let parent = self.file.parent()?;
        if !parent.as_os_str().is_empty() {
            let mut parts = parent.components();
            if parts.next()? != Component::Normal("Games".as_ref())
                || !matches!(parts.next()?, Component::Normal(_))
                || parts.next().is_some()
            {
                return None;
            }
        }
        let (kind, rest) = name.split_once(' ')?;
        let (stamp, tail) = rest.rsplit_once(' ')?;
        let id = tail.strip_suffix(".mkv")?;
        if !matches!(kind, "Recording" | "Replay")
            || id.len() != 8
            || !id.bytes().all(|c| c.is_ascii_hexdigit())
            || chrono::NaiveDateTime::parse_from_str(stamp, "%Y-%m-%d %H-%M-%S").is_err()
        {
            return None;
        }
        let path = base.join(&self.file);
        check_directory(path.parent()?).ok()?;
        self.matches(&fs::symlink_metadata(&path).ok()?)
            .then_some(path)
    }

    fn removable(&self, base: &Path) -> Option<File> {
        let path = self.existing(base)?;
        let mut marker = path.as_os_str().to_owned();
        marker.push(".favourite");
        // Verify the opened file again, deny writers and renames, then use this
        // same handle for deletion. Never follow a replaced link.
        let file = OpenOptions::new()
            .access_mode(DELETE | FILE_READ_ATTRIBUTES)
            .share_mode(0)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)
            .ok()?;
        // Gallery also locks the video while updating its favourite marker.
        if !matches!(fs::symlink_metadata(&marker), Err(e) if e.kind() == ErrorKind::NotFound) {
            return None;
        }
        self.matches(&file.metadata().ok()?).then_some(file)
    }
}

pub(super) struct Budget {
    base: PathBuf,
    index: PathBuf,
    _lock: File,
    entries: Vec<Entry>,
    limit: u64,
    cleanup: bool,
}

impl Budget {
    pub fn open(opts: &Options) -> Result<Option<Self>> {
        let budget = Self::attach(opts)?;
        ensure!(
            budget
                .as_ref()
                .is_none_or(|b| b.cleanup || b.used() < b.limit),
            "Video storage limit reached. Move old videos or raise the limit in Capture."
        );
        Ok(budget)
    }

    /// Like `open`, for a finished recording that is kept even at the limit.
    pub fn attach(opts: &Options) -> Result<Option<Self>> {
        if opts.limit_gib == 0 {
            return Ok(None);
        }
        let folder = crate::updater::data_dir()?.join("capture-storage");
        let limit = u64::from(opts.limit_gib) << 30;
        Self::load(&opts.folder, &folder, limit, opts.cleanup).map(Some)
    }

    fn load(base: &Path, folder: &Path, limit: u64, cleanup: bool) -> Result<Self> {
        check_directory(base)?;
        fs::create_dir_all(folder)?;
        let key = format!(
            "{:x}",
            Sha256::digest(base.to_string_lossy().to_lowercase().as_bytes())
        );
        let index = folder.join(&key).with_extension("json");
        let lock = File::options()
            .write(true)
            .create(true)
            .truncate(false)
            .open(index.with_extension("lock"))?;
        // Saving a recovered recording holds the index only for a moment.
        let mut attempts = 0;
        while let Err(error) = lock.try_lock() {
            attempts += 1;
            if attempts == 10 {
                return Err(error).context("Another session is managing this folder.");
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        let mut entries: Vec<Entry> = match fs::read(&index) {
            Ok(data) => {
                serde_json::from_slice(&data).context("Unreadable capture storage index.")?
            }
            Err(e) if e.kind() == ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(e.into()),
        };
        entries.retain(|entry| entry.existing(base).is_some());
        entries.sort_by_key(|entry| entry.created);
        Ok(Self {
            base: base.to_owned(),
            index,
            _lock: lock,
            entries,
            limit,
            cleanup,
        })
    }

    fn used(&self) -> u64 {
        self.entries.iter().map(|entry| entry.size).sum()
    }

    fn persist(&self) -> Result<()> {
        let file =
            tempfile::NamedTempFile::new_in(self.index.parent().context("No storage directory.")?)?;
        serde_json::to_writer(&file, &self.entries)?;
        file.as_file().sync_all()?;
        file.persist(&self.index)?;
        Ok(())
    }

    pub fn track(&mut self, path: &Path) -> Result<()> {
        let meta = fs::symlink_metadata(path)?;
        self.entries.push(Entry {
            file: path.strip_prefix(&self.base)?.to_owned(),
            size: meta.len(),
            created: meta.creation_time(),
            modified: meta.last_write_time(),
        });
        self.persist()
    }

    pub fn reserve(&mut self, incoming: u64) -> Result<()> {
        if incoming == 0 || self.used().saturating_add(incoming) <= self.limit {
            return Ok(());
        }
        // The user may have moved or edited videos while replay was running.
        // Recalculate before removing anything or refusing the save.
        self.entries
            .retain(|entry| entry.existing(&self.base).is_some());
        let mut needed = self
            .used()
            .saturating_add(incoming)
            .saturating_sub(self.limit);
        if needed == 0 {
            return Ok(());
        }
        let message = "Video storage limit reached. Move old videos or raise the limit in Capture.";
        ensure!(self.cleanup && incoming <= self.limit, message);
        let mut remove = Vec::new();
        for (i, entry) in self.entries.iter().enumerate() {
            if let Some(file) = entry.removable(&self.base) {
                remove.push((i, file));
                needed = needed.saturating_sub(entry.size);
                if needed == 0 {
                    break;
                }
            }
        }
        ensure!(
            needed == 0,
            "Storage limit reached. Favourites, modified files and busy videos are protected."
        );
        // Mark only after confirming the complete set can make enough space.
        let disposition = FILE_DISPOSITION_INFO { DeleteFile: true };
        for (_, file) in &remove {
            // SAFETY: this is a live, verified, exclusively open file handle.
            let success = unsafe {
                SetFileInformationByHandle(
                    file.as_raw_handle(),
                    FileDispositionInfo,
                    (&raw const disposition).cast(),
                    size_of_val(&disposition) as u32,
                )
            };
            if success == 0 {
                return Err(std::io::Error::last_os_error().into());
            }
        }
        for (i, _) in remove.into_iter().rev() {
            self.entries.remove(i);
        }
        self.persist()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn budget_keeps_completed_recording_but_rejects_additional_replay() -> Result<()> {
        use crate::capture::{Event, replay::persist_video};
        let tmp = tempfile::tempdir_in(std::path::absolute("target")?)?;
        let base = tmp.path();
        let index = base.join("index");
        let mut budget = Some(Budget::load(base, &index, 64, false)?);
        let pending = base.join("video.mkv");
        fs::write(&pending, [1; 65])?;
        let (tx, rx) = std::sync::mpsc::channel();
        let replay = base.join("replay.mkv");
        assert!(persist_video(&pending, replay.clone(), false, 65, &mut budget, &tx).is_err());
        assert!(pending.exists() && !replay.exists() && rx.try_recv().is_err());
        let saved = crate::capture::output(base, "Recording")?;
        persist_video(&pending, saved.clone(), true, 65, &mut budget, &tx)?;
        assert!(matches!(
            rx.try_recv(),
            Ok(Event::Saved { replay: false, .. })
        ));
        assert!(matches!(rx.try_recv(), Ok(Event::StorageWarning(_))));
        assert_eq!(fs::read(&saved)?, [1; 65]);
        drop(budget);
        let reloaded = Budget::load(base, &index, 64, false)?;
        assert_eq!(reloaded.used(), 65);
        Ok(())
    }

    #[test]
    fn encoder_failure_preserves_the_recovery_path() {
        let err = crate::capture::finish_result(
            Err(anyhow::anyhow!("Segments kept in capture-folder.")),
            Some("FFmpeg stopped.".into()),
        )
        .unwrap_err();
        let message = format!("{err:#}");
        assert!(message.contains("FFmpeg stopped") && message.contains("capture-folder"));
    }

    #[test]
    fn cleanup_protects_unmanaged_favourites_and_replacements() -> Result<()> {
        let tmp = tempfile::tempdir_in(std::path::absolute("target")?)?;
        let base = tmp.path();
        let index = base.join("index");
        let mut budget = Budget::load(base, &index, 40, true)?;
        let mut paths = Vec::new();
        for n in 0..4 {
            let path = super::super::output(base, "Replay")?;
            fs::write(&path, [0; 10])?;
            if n != 3 {
                budget.track(&path)?;
            }
            paths.push(path);
        }
        fs::write(
            paths[0].with_extension("mkv.favourite"),
            "VectorPanel favourite v1\n",
        )?;
        fs::write(&paths[1], [0; 8])?;
        assert!(budget.reserve(31).is_err());
        assert!(paths.iter().all(|path| path.exists()));
        budget.reserve(30)?;
        assert!(paths[0].exists() && paths[1].exists() && !paths[2].exists() && paths[3].exists());
        drop(budget);
        let mut reloaded = Budget::load(base, &index, 10, false)?;
        assert_eq!(reloaded.used(), 10);
        assert!(reloaded.reserve(5).is_err());
        Ok(())
    }
}
