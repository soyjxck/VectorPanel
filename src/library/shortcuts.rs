use super::{Index, expanded};
use std::{
    collections::BTreeSet,
    fs,
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
    ptr::null_mut,
};
use windows::{
    Win32::{
        System::Com::{
            CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
            CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, IPersistFile,
            STGM_READ,
        },
        UI::Shell::{
            FOLDERID_CommonPrograms, FOLDERID_Programs, IShellLinkW, KF_FLAG_DONT_VERIFY,
            SHGetKnownFolderPath, SLGP_RAWPATH, ShellLink,
        },
    },
    core::{GUID, HSTRING, Interface},
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HWND, LPARAM},
    Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT,
    System::Threading::{
        OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
    },
    UI::WindowsAndMessaging::{EnumWindows, GetWindowThreadProcessId, IsWindowVisible},
};

fn target(path: &Path) -> Option<PathBuf> {
    let input = HSTRING::from(path.as_os_str());
    let mut output = vec![0u16; 32768];
    // SAFETY: This thread has a COM apartment. Read the stored path only,
    // without Resolve (which may prompt, track a link or update it on disk).
    unsafe {
        let shell: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        let file: IPersistFile = shell.cast().ok()?;
        file.Load(&input, STGM_READ).ok()?;
        shell
            .GetPath(&mut output, null_mut(), SLGP_RAWPATH.0 as u32)
            .ok()?;
    }
    let end = output.iter().position(|v| *v == 0)?;
    Some(expanded(&String::from_utf16(&output[..end]).ok()?))
}

fn folder(id: &GUID) -> Option<PathBuf> {
    // SAFETY: the shell owns allocation, we copy the NUL-terminated string
    // while the pointer is live, then return its allocation to COM.
    unsafe {
        let name = SHGetKnownFolderPath(id, KF_FLAG_DONT_VERIFY, None).ok()?;
        let path = name.to_string().ok().map(PathBuf::from);
        CoTaskMemFree(Some(name.0.cast()));
        path
    }
}

fn visit(index: &mut Index, folder: &Path, depth: usize) {
    let Ok(items) = fs::read_dir(folder) else {
        return;
    };
    for entry in items.flatten() {
        let Ok(meta) = entry.metadata() else { continue };
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            continue;
        }
        let path = entry.path();
        if meta.is_dir() && depth > 0 {
            visit(index, &path, depth - 1);
        } else if path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("lnk"))
            && let Some(exe) = target(&path)
        {
            let title = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or_default();
            index.add(title, &exe, "Start menu", false);
        }
    }
}

pub(super) fn collect(index: &mut Index) {
    // SAFETY: one matching CoUninitialize for S_OK or S_FALSE, on this thread.
    if unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) }.is_err() {
        return;
    }
    for id in [FOLDERID_Programs, FOLDERID_CommonPrograms] {
        if let Some(dir) = folder(&id)
            && index.local(&dir)
        {
            visit(index, &dir, 10);
        }
    }
    unsafe {
        CoUninitialize();
    }
}

unsafe extern "system" fn visible(window: HWND, data: LPARAM) -> i32 {
    // SAFETY: EnumWindows is synchronous and data is the live set below.
    unsafe {
        if IsWindowVisible(window) != 0 {
            let mut id = 0;
            GetWindowThreadProcessId(window, &mut id);
            (*(data as *mut BTreeSet<u32>)).insert(id);
        }
    }
    1
}

pub(super) fn running(index: &mut Index) {
    let mut ids = BTreeSet::<u32>::new();
    let mut buf = vec![0u16; 32768];
    // SAFETY: pass a live set to the synchronous callback, request only
    // limited process query permission and close each successful handle.
    unsafe {
        EnumWindows(Some(visible), (&raw mut ids) as LPARAM);
        for pid in ids {
            if pid == 0 || pid == std::process::id() {
                continue;
            }
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if h.is_null() {
                continue;
            }
            let mut len = buf.len() as u32;
            let ok = QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut len);
            CloseHandle(h);
            if ok != 0
                && let Ok(value) = String::from_utf16(&buf[..len as usize])
            {
                index.add("", Path::new(&value), "Running", false);
            }
        }
    }
}
