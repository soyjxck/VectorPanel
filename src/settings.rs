//! JSON settings files. One that can't be read is kept as `<name>.bad` before
//! a save replaces it, so a damaged or newer file is never lost silently.
use anyhow::{Context, Result};
use serde::{Serialize, de::DeserializeOwned};
use std::{
    collections::HashSet,
    fs,
    io::{self, ErrorKind},
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex},
    time::Duration,
};

static UNREAD: LazyLock<Mutex<HashSet<PathBuf>>> = LazyLock::new(Default::default);

// Another program can hold a file for a moment, for example a virus scanner.
fn busy(error: &io::Error) -> bool {
    matches!(error.raw_os_error(), Some(32 | 33))
}

fn read(path: &Path) -> io::Result<Vec<u8>> {
    for _ in 0..5 {
        match fs::read(path) {
            Err(error) if busy(&error) => std::thread::sleep(Duration::from_millis(40)),
            result => return result,
        }
    }
    fs::read(path)
}

/// `None` means there is no file yet, so defaults are right. After an error,
/// show it and use defaults. The next `save` keeps the unreadable file.
pub fn load<T: DeserializeOwned>(path: &Path) -> Result<Option<T>> {
    load_with(path, |bytes| Ok(serde_json::from_slice(bytes)?))
}

/// Like `load`, for files that need their own checks. `decode` must reject
/// only what makes the whole file unusable.
pub fn load_with<T>(path: &Path, decode: impl FnOnce(&[u8]) -> Result<T>) -> Result<Option<T>> {
    let result = match read(path) {
        Ok(bytes) => decode(&bytes).map(Some),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    };
    let mut unread = UNREAD.lock().unwrap();
    if result.is_err() {
        unread.insert(path.to_owned());
    } else {
        unread.remove(path);
    }
    drop(unread);
    result.with_context(|| format!("Cannot read {}", path.display()))
}

fn backup(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_owned();
    name.push(".bad");
    path.with_file_name(name)
}

// Keep the old contents even if writing a fresh copy fails midway. Replacing
// the backup also leaves any hard links to its previous contents untouched.
fn preserve(path: &Path, dir: &Path) -> io::Result<()> {
    let mut source = match fs::File::open(path) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        other => other?,
    };
    let mut copy = tempfile::NamedTempFile::new_in(dir)?;
    io::copy(&mut source, &mut copy)?;
    copy.as_file().sync_all()?;
    copy.persist(backup(path))?;
    Ok(())
}

/// Replace the file in one step. Refuses if an unreadable file can't be kept.
pub fn save(path: &Path, value: &impl Serialize) -> Result<()> {
    let dir = path.parent().context("Missing settings folder")?;
    fs::create_dir_all(dir)?;
    if UNREAD.lock().unwrap().contains(path) {
        preserve(path, dir)
            .with_context(|| format!("Cannot keep a copy of the unreadable {}", path.display()))?;
    }
    let file = tempfile::NamedTempFile::new_in(dir)?;
    serde_json::to_writer_pretty(&file, value)?;
    file.as_file().sync_all()?;
    file.persist(path)?;
    UNREAD.lock().unwrap().remove(path);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_backup_blocks_overwrite_until_a_retry_succeeds() -> Result<()> {
        let dir = tempfile::tempdir_in(Path::new(env!("CARGO_MANIFEST_DIR")).join("target"))?;
        let file = dir.path().join("performance.json");
        fs::write(&file, b"broken")?;
        assert!(load::<Vec<u32>>(&file).is_err());
        fs::create_dir(backup(&file))?;
        assert!(save(&file, &vec![1]).is_err());
        assert_eq!(fs::read(&file)?, b"broken");
        fs::remove_dir(backup(&file))?;
        save(&file, &vec![2])?;
        assert_eq!(fs::read(backup(&file))?, b"broken");
        assert_eq!(load::<Vec<u32>>(&file)?, Some(vec![2]));
        Ok(())
    }

    #[test]
    fn an_unreadable_file_is_kept_once_and_loading_never_writes() -> Result<()> {
        let dir = tempfile::tempdir_in(Path::new(env!("CARGO_MANIFEST_DIR")).join("target"))?;
        let path = dir.path().join("settings.json");
        assert!(load::<Vec<u32>>(&path)?.is_none());
        save(&path, &vec![1])?;
        assert_eq!(load::<Vec<u32>>(&path)?, Some(vec![1]));
        assert!(!backup(&path).exists());
        fs::write(&path, b"{ damaged")?;
        assert!(load::<Vec<u32>>(&path).is_err());
        assert_eq!(fs::read(&path)?, b"{ damaged");
        assert!(!backup(&path).exists());
        save(&path, &vec![2])?;
        assert_eq!(fs::read(backup(&path))?, b"{ damaged");
        save(&path, &vec![3])?;
        assert_eq!(fs::read(backup(&path))?, b"{ damaged");
        assert_eq!(load::<Vec<u32>>(&path)?, Some(vec![3]));
        Ok(())
    }
}
