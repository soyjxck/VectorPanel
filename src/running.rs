//! Read-only process observer for explicitly selected game executables.
//! Toolhelp supplies the candidate names. Only an exact image path can activate
//! a rule, and the UI receives its original spelling, in configured order.
use anyhow::{Context, Result, bail};
use std::{
    collections::{HashMap, HashSet},
    io,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    path::{Component, Path, PathBuf},
};
use windows_sys::Win32::{
    Foundation::{ERROR_NO_MORE_FILES, INVALID_HANDLE_VALUE},
    System::{
        Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
            TH32CS_SNAPPROCESS,
        },
        Threading::{
            OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
            QueryFullProcessImageNameW,
        },
    },
};

type Known = HashMap<u32, String>;

/// Owned by the game worker. Scans run off the UI thread even when the
/// window is minimised. Partial enumerations never replace known state.
pub struct Observer {
    rules: Rules,
    known: Known,
    buffer: Vec<u16>,
}

impl Observer {
    pub fn new(paths: &[String]) -> Self {
        Self {
            rules: Rules::new(paths),
            known: Known::new(),
            buffer: vec![0u16; 32768],
        }
    }

    pub fn snapshot(&mut self) -> Result<Vec<String>> {
        self.known = scan(&self.rules, &self.known, &mut self.buffer)?;
        Ok(self.rules.active(&self.known))
    }
}

// Lexical normalisation only. Don't follow links or touch a network path.
pub(crate) fn key(path: &str) -> Option<String> {
    let lower = path.replace('/', "\\").to_lowercase();
    let unc;
    let stripped = if let Some(rest) = lower.strip_prefix(r"\\?\unc\") {
        unc = format!(r"\\{rest}");
        &unc
    } else {
        lower.strip_prefix(r"\\?\").unwrap_or(&lower)
    };
    let path = Path::new(stripped);
    if !path.is_absolute()
        || stripped.contains('\0')
        || !path.extension().is_some_and(|e| e == "exe")
        || path.components().any(|c| c == Component::ParentDir)
    {
        return None;
    }
    Some(path.components().collect::<PathBuf>().to_str()?.to_owned())
}

struct Rules {
    names: HashSet<String>,
    entries: Vec<(String, String)>,
}

impl Rules {
    fn new(paths: &[String]) -> Self {
        let mut unique = HashSet::new();
        let entries: Vec<_> = paths
            .iter()
            .filter_map(|original| {
                let k = key(original)?;
                unique.insert(k.clone()).then(|| (k, original.clone()))
            })
            .collect();
        let names = entries
            .iter()
            .filter_map(|(k, _)| Some(Path::new(k).file_name()?.to_str()?.to_owned()))
            .collect();
        Self { names, entries }
    }

    fn active(&self, known: &Known) -> Vec<String> {
        self.entries
            .iter()
            .filter(|(k, _)| known.values().any(|v| v == k))
            .map(|(_, original)| original.clone())
            .collect()
    }

    fn identify(
        &self,
        pid: u32,
        name: &str,
        known: &Known,
        query: impl FnOnce() -> Option<String>,
    ) -> Option<String> {
        let name = name.to_lowercase();
        if !self.names.contains(&name) {
            return None;
        }
        let image = match query() {
            Some(path) => key(&path)?,
            // A game can restrict process queries after startup. Retain only
            // the same previously confirmed PID and name until it disappears.
            None => known.get(&pid)?.clone(),
        };
        (Path::new(&image).file_name()?.to_str()? == name
            && self.entries.iter().any(|(k, _)| k == &image))
        .then_some(image)
    }
}

fn image_path(pid: u32, buffer: &mut [u16]) -> Option<String> {
    let process = open_process(pid, 0)?;
    query_image(&process, buffer)
}

pub(crate) fn track_image(pid: u32) -> Option<(OwnedHandle, String)> {
    let handle = open_process(pid, PROCESS_SYNCHRONIZE)?;
    let path = query_image(&handle, &mut vec![0; 32768])?;
    Some((handle, key(&path)?))
}

fn open_process(pid: u32, extra_access: u32) -> Option<OwnedHandle> {
    // SAFETY: non-inheritable handle, owned on success.
    unsafe {
        let raw = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | extra_access, 0, pid);
        (!raw.is_null()).then(|| OwnedHandle::from_raw_handle(raw))
    }
}

fn query_image(process: &OwnedHandle, buffer: &mut [u16]) -> Option<String> {
    // SAFETY: the caller owns the handle. Length is in writable UTF-16 units.
    unsafe {
        let mut len = buffer.len() as u32;
        if QueryFullProcessImageNameW(process.as_raw_handle(), 0, buffer.as_mut_ptr(), &mut len)
            == 0
        {
            return None;
        }
        String::from_utf16(buffer.get(..len as usize)?).ok()
    }
}

fn scan(rules: &Rules, known: &Known, buffer: &mut [u16]) -> Result<Known> {
    let mut found = Known::new();
    processes(|pid, name| {
        if let Some(image) = rules.identify(pid, name, known, || image_path(pid, buffer)) {
            found.insert(pid, image);
        }
        Ok(())
    })?;
    Ok(found)
}

pub fn ensure_closed(names: &[&str]) -> Result<()> {
    processes(|_, current| {
        if names.iter().any(|n| n.eq_ignore_ascii_case(current)) {
            bail!("Close {current} before changing its settings.");
        }
        Ok(())
    })
}

fn processes(mut visit: impl FnMut(u32, &str) -> Result<()>) -> Result<()> {
    // SAFETY: a successful Toolhelp snapshot is an owned kernel handle.
    let raw = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if raw == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error()).context("Could not list running games");
    }
    let handle = unsafe { OwnedHandle::from_raw_handle(raw) };
    let mut row = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    // SAFETY: row is sized and writable. No data is borrowed from the snapshot.
    let mut ok = unsafe { Process32FirstW(handle.as_raw_handle(), &mut row) };
    if ok == 0 {
        return Err(io::Error::last_os_error()).context("Cannot read the process list");
    }
    while ok != 0 {
        let end = row
            .szExeFile
            .iter()
            .position(|&ch| ch == 0)
            .unwrap_or(row.szExeFile.len());
        let name = String::from_utf16_lossy(&row.szExeFile[..end]);
        visit(row.th32ProcessID, &name)?;
        // SAFETY: same live snapshot and sized writable structure as above.
        ok = unsafe { Process32NextW(handle.as_raw_handle(), &mut row) };
    }
    let err = io::Error::last_os_error();
    if err.raw_os_error() != Some(ERROR_NO_MORE_FILES as i32) {
        bail!("Process enumeration was incomplete. {err}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_full_path_and_preserves_rule_order() {
        let a = r"D:\Games\A\Play.exe";
        let b = r"C:\Games\B\Play.exe";
        let rules = Rules::new(&[b.into(), a.into(), a.to_lowercase(), "Play.exe".into()]);
        let mut found = Known::new();
        for (pid, exe) in [
            (15, r"\\?\D:\games\a\play.exe"),
            (20, "c:/games/./b/play.exe"),
            (28, a),
        ] {
            let path = rules
                .identify(pid, "PLAY.EXE", &found, || Some(exe.into()))
                .unwrap();
            found.insert(pid, path);
        }
        assert_eq!(rules.active(&found), [b, a]);
        found.remove(&15);
        assert_eq!(rules.active(&found), [b, a]);
        found.remove(&28);
        assert_eq!(rules.active(&found), [b]);
        assert!(
            rules
                .identify(21, "other.exe", &found, || panic!("queried unrelated name"))
                .is_none()
        );
        assert!(
            rules
                .identify(20, "play.exe", &found, || Some(r"D:\Other\play.exe".into()))
                .is_none()
        );
        assert!(key("play.exe").is_none());
        assert!(key(r"D:\games\..\play.exe").is_none());
        assert_eq!(
            key(r"\\?\UNC\Share\game\Exe.exe"),
            key(r"\\Share\game\Exe.exe")
        );
    }

    #[test]
    fn inaccessible_images_need_a_previously_confirmed_match() {
        let exe = r"D:\Game\Game.exe";
        let rules = Rules::new(&[exe.into(), r"D:\Game\Other.exe".into()]);
        let known = Known::from([(12, key(exe).unwrap())]);
        assert_eq!(rules.identify(12, "Game.exe", &known, || None), key(exe));
        assert!(rules.identify(13, "Game.exe", &known, || None).is_none());
        assert!(rules.identify(12, "Other.exe", &known, || None).is_none());
        assert!(rules.active(&Known::new()).is_empty());
    }

    #[test]
    #[ignore = "read-only observation of this test process"]
    fn observes_only_current_executable() -> Result<()> {
        let exe = std::env::current_exe()
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned();
        let wrong = format!(
            r"Z:\unrelated\{}",
            Path::new(&exe).file_name().unwrap().to_str().unwrap()
        );
        let mut wrong_only = Observer::new(std::slice::from_ref(&wrong));
        assert!(wrong_only.snapshot()?.is_empty());
        let mut both = Observer::new(&[exe.clone(), wrong]);
        assert_eq!(both.snapshot()?, std::slice::from_ref(&exe));
        assert_eq!(both.snapshot()?, std::slice::from_ref(&exe));
        Ok(())
    }
}
