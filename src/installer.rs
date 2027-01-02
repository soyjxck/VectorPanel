//! Explicit download and interactive launch of NVIDIA's Windows packages.
//!
//! Trust comes from the HTTPS origin and Windows Authenticode policy, including
//! revocation checks and the signer's organization. This is not a version hash.
//! Keep the download directory private to the current user. The driver lookup
//! separately matches product, operating system and driver branch.

use anyhow::{Context, Result, ensure};
use reqwest::{StatusCode, Url, blocking::Client, redirect::Policy};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    io::{Read, Write},
    os::windows::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{HANDLE, INVALID_HANDLE_VALUE, RPC_E_CHANGED_MODE},
    Security::{
        Cryptography::{CERT_NAME_ATTR_TYPE, CertGetNameStringW, szOID_ORGANIZATION_NAME},
        WinTrust::*,
    },
    Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, DELETE, FILE_ATTRIBUTE_REPARSE_POINT, FILE_DISPOSITION_INFO,
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_GENERIC_READ, FILE_SHARE_READ, FileDispositionInfo,
        GetFileInformationByHandle, SetFileInformationByHandle,
    },
    System::Com::{
        COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
    },
    UI::{
        Shell::{SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, ShellExecuteExW},
        WindowsAndMessaging::SW_SHOWNORMAL,
    },
};

const MAX_BYTES: u64 = 4 * 1024 * 1024 * 1024;
const RECEIPT: &str = ".vectorpanel-driver.json";
/// Leftovers stay at least this long. Another copy may still be using them.
pub const KEEP_LEFTOVERS: Duration = Duration::from_secs(24 * 60 * 60);

pub fn check_directory(dir: &Path) -> Result<()> {
    use std::path::{Component, Prefix};
    let mut parts = dir.components();
    ensure!(
        dir.is_absolute()
            && matches!(parts.next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)))
            && !parts.any(|part| part == Component::ParentDir),
        "Choose a folder on a local drive."
    );
    let info = fs::symlink_metadata(dir).context("The driver download folder is unavailable.")?;
    ensure!(
        info.is_dir() && info.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0,
        "Choose a regular folder for your drivers."
    );
    Ok(())
}

/// A familiar filename isn't proof of ownership. Record a verified download's
/// file identity, and recheck it through the exact handle used to delete it.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct CachedInstaller {
    pub name: String,
    pub size: u64,
    folder: String,
    identity: [u32; 3],
    created: u64,
    modified: u64,
}

fn open_cache_file(path: &Path, for_removal: bool) -> Result<File> {
    let file = File::options()
        .read(true)
        .access_mode(if for_removal {
            FILE_GENERIC_READ | DELETE
        } else {
            FILE_GENERIC_READ
        })
        .share_mode(if for_removal { 0 } else { FILE_SHARE_READ })
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let info = file.metadata()?;
    ensure!(
        info.is_file() && info.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0,
        "Not a regular driver file"
    );
    Ok(file)
}

fn identify(file: &File, dir: &Path, name: &str) -> Result<CachedInstaller> {
    let meta = file.metadata()?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: file owns a valid handle and info is the expected writable structure.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    ensure!(
        info.nNumberOfLinks == 1 && package_version(name).is_some(),
        "Unexpected driver file"
    );
    Ok(CachedInstaller {
        name: name.to_owned(),
        size: meta.len(),
        folder: dir
            .file_name()
            .and_then(|n| n.to_str())
            .context("Invalid driver directory")?
            .to_owned(),
        identity: [
            info.dwVolumeSerialNumber,
            info.nFileIndexHigh,
            info.nFileIndexLow,
        ],
        created: meta.creation_time(),
        modified: meta.last_write_time(),
    })
}

fn record_download(dir: &Path, name: &str) -> Result<()> {
    let file = open_cache_file(&dir.join(name), false)?;
    let receipt = identify(&file, dir, name)?;
    let mut output = File::create_new(dir.join(RECEIPT))?;
    serde_json::to_writer(&mut output, &receipt)?;
    output.sync_all()?;
    Ok(())
}

fn checked_download(dir: &Path, remove: bool) -> Result<(CachedInstaller, File, File)> {
    check_directory(dir)?;
    let marker = open_cache_file(&dir.join(RECEIPT), remove)?;
    ensure!(marker.metadata()?.len() <= 1024, "Invalid driver receipt");
    let receipt: CachedInstaller = serde_json::from_reader(&marker)?;
    ensure!(
        package_version(&receipt.name).is_some(),
        "Invalid driver filename"
    );
    let file = open_cache_file(&dir.join(&receipt.name), remove)?;
    ensure!(
        receipt == identify(&file, dir, &receipt.name)?,
        "The driver file changed"
    );
    Ok((receipt, file, marker))
}

fn managed_folder(name: &str) -> bool {
    name.strip_prefix("NVIDIA-")
        .is_some_and(|n| n.len() == 12 && n.bytes().all(|b| b.is_ascii_alphanumeric()))
}

pub fn downloads(root: &Path) -> Result<Vec<CachedInstaller>> {
    if !root.try_exists()? {
        return Ok(Vec::new());
    }
    check_directory(root)?;
    let mut entries = Vec::new();
    for item in fs::read_dir(root)? {
        let item = item?;
        if item.file_name().to_str().is_some_and(managed_folder)
            && let Ok((receipt, _, _)) = checked_download(&item.path(), false)
        {
            entries.push(receipt);
        }
    }
    entries.sort_by_key(|d| std::cmp::Reverse(d.modified));
    Ok(entries)
}

pub fn cached_package(root: &Path, url: &str, allow_legacy: bool) -> Option<PathBuf> {
    let name = filename(url).ok()?;
    if let Some(item) = downloads(root).ok()?.into_iter().find(|d| d.name == name) {
        return Some(root.join(item.folder).join(name));
    }
    // Before receipts, downloads used six random characters under the private
    // default folder. They remain installable after verification, never clearable.
    if !allow_legacy {
        return None;
    }
    fs::read_dir(root)
        .ok()?
        .flatten()
        .filter(|e| {
            e.file_name()
                .to_str()
                .and_then(|n| n.strip_prefix("NVIDIA-"))
                .is_some_and(|n| n.len() == 6 && n.bytes().all(|b| b.is_ascii_alphanumeric()))
                && check_directory(&e.path()).is_ok()
        })
        .map(|e| e.path().join(&name))
        .filter(|path| open_cache_file(path, false).is_ok())
        .max_by_key(|path| path.metadata().and_then(|m| m.modified()).ok())
}

fn remove_checked(file: File) -> Result<()> {
    let flag = FILE_DISPOSITION_INFO { DeleteFile: true };
    // SAFETY: The file was opened exclusively with DELETE access, and the
    // disposition flag lives through this call. Closing the handle removes it.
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
    Ok(())
}

pub fn clear_downloads(root: &Path, reviewed: &[CachedInstaller]) -> Result<()> {
    check_directory(root)?;
    let names = reviewed.iter().map(|d| d.name.as_str()).collect::<Vec<_>>();
    crate::running::ensure_closed(&names)
        .context("Close the NVIDIA installer before clearing downloads.")?;
    // Check the whole reviewed list first. Ignore new downloads, and never
    // remove any other files that were placed alongside a managed installer.
    let mut locked = Vec::new();
    for entry in reviewed {
        ensure!(managed_folder(&entry.folder), "Invalid driver folder");
        let dir = root.join(&entry.folder);
        let (current, file, marker) = checked_download(&dir, true).context(
            "The download list changed or an installer is in use. Refresh and try again.",
        )?;
        ensure!(
            &current == entry,
            "The download list changed. Refresh and try again."
        );
        locked.push((dir, file, marker));
    }
    for (dir, file, marker) in locked {
        remove_checked(file)?;
        remove_checked(marker)?;
        // remove_dir only succeeds if the directory is empty.
        let _ = fs::remove_dir(dir);
    }
    Ok(())
}

/// True for a time in the future as well.
pub fn recent(info: &fs::Metadata, keep: Duration) -> bool {
    !info
        .modified()
        .is_ok_and(|time| time.elapsed().is_ok_and(|age| age >= keep))
}

fn remove_unfinished_download(dir: &Path, keep: Duration) -> Result<()> {
    check_directory(dir)?;
    ensure!(!recent(&fs::symlink_metadata(dir)?, keep), "Still recent");
    let mut parts = Vec::new();
    for item in fs::read_dir(dir)? {
        let name = item?.file_name();
        ensure!(
            name.to_str()
                .is_some_and(|n| n.starts_with(".tmp") && n.ends_with(".part")),
            "Not an unfinished download"
        );
        // Fails while a download still writes to it.
        let file = open_cache_file(&dir.join(name), true)?;
        ensure!(!recent(&file.metadata()?, keep), "Still recent");
        parts.push(file);
    }
    for file in parts {
        remove_checked(file)?;
    }
    fs::remove_dir(dir)?;
    Ok(())
}

/// Delete partial downloads left by a crash or shutdown. Folders with a
/// receipt, an installer or any other file stay. Call from a worker thread.
pub fn remove_unfinished(root: &Path) -> Result<()> {
    remove_unfinished_after(root, KEEP_LEFTOVERS)
}

fn remove_unfinished_after(root: &Path, keep: Duration) -> Result<()> {
    check_directory(root)?;
    for item in fs::read_dir(root)?.flatten() {
        if item.file_name().to_str().is_some_and(managed_folder) {
            let _ = remove_unfinished_download(&item.path(), keep);
        }
    }
    Ok(())
}

fn package_version(name: &str) -> Option<&str> {
    let (version, rest) = name.split_once('-')?;
    let (major, minor) = version.split_once('.')?;
    let (kind, rest) = rest.split_once('-')?;
    let suffix = rest
        .strip_prefix("win10-win11-")
        .or_else(|| rest.strip_prefix("win11-"))
        .or_else(|| rest.strip_prefix("win10-"))?;
    ((3..=4).contains(&major.len())
        && minor.len() == 2
        && major
            .bytes()
            .chain(minor.bytes())
            .all(|b| b.is_ascii_digit())
        && matches!(kind, "desktop" | "notebook")
        && matches!(
            suffix,
            "64bit-international-dch-whql.exe" | "64bit-international-nsd-dch-whql.exe"
        ))
    .then_some(version)
}

fn package(url: &Url) -> Option<(&str, &str)> {
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
        || url.port().is_some()
        || !matches!(
            url.host_str()?,
            "us.download.nvidia.com" | "international.download.nvidia.com" | "download.nvidia.com"
        )
    {
        return None;
    }
    let (version, name) = url.path().strip_prefix("/Windows/")?.split_once('/')?;
    (package_version(name)? == version).then_some((version, name))
}

pub(crate) fn valid_url(url: &str, version: &str) -> bool {
    Url::parse(url)
        .is_ok_and(|url| url.query().is_none() && package(&url).is_some_and(|(v, _)| v == version))
}

pub fn filename(url: &str) -> Result<String> {
    let parsed = Url::parse(url)?;
    let (_, name) = package(&parsed).context("Unsupported NVIDIA driver URL or filename")?;
    Ok(name.to_owned())
}

fn check_cancel(cancel: &AtomicBool) -> Result<()> {
    ensure!(!cancel.load(Ordering::Relaxed), "Download cancelled");
    Ok(())
}

/// Call from a worker thread. Cancellation takes effect between network reads,
/// and immediately before and after the blocking Windows signature check.
pub fn download(
    url: &str,
    dest_dir: &Path,
    cancel: &AtomicBool,
    progress: impl FnMut(u64, Option<u64>),
) -> Result<PathBuf> {
    let name = filename(url)?;
    check_cancel(cancel)?;
    let expected = name.clone();
    let redirects = Policy::custom(move |attempt| {
        if attempt.previous().len() > 5
            || !package(attempt.url()).is_some_and(|(_, n)| n == expected)
        {
            attempt.error("Blocked an unexpected NVIDIA driver redirect")
        } else {
            attempt.follow()
        }
    });
    let client = Client::builder()
        .user_agent(concat!("VectorPanel/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(30))
        .redirect(redirects)
        .https_only(true)
        .build()?;
    let response = client
        .get(url)
        .send()
        .context("Unable to reach NVIDIA downloads")?;
    ensure!(
        response.status() == StatusCode::OK,
        "NVIDIA download returned HTTP {}",
        response.status()
    );
    let total = response.content_length();
    save(response, total, dest_dir, &name, cancel, progress)
}

fn save(
    input: impl Read,
    total: Option<u64>,
    dest_dir: &Path,
    name: &str,
    cancel: &AtomicBool,
    progress: impl FnMut(u64, Option<u64>),
) -> Result<PathBuf> {
    check_cancel(cancel)?;
    let dest_dir = std::path::absolute(dest_dir)?;
    fs::create_dir_all(&dest_dir).context("Cannot create the download folder")?;
    check_directory(&dest_dir)?;
    let dir = tempfile::Builder::new()
        .prefix("NVIDIA-")
        .rand_bytes(12)
        .tempdir_in(dest_dir)?;
    let mut part = tempfile::Builder::new()
        .suffix(".part")
        .tempfile_in(dir.path())?;
    copy_package(input, &mut part, total, cancel, progress)?;
    part.as_file().sync_all()?;
    check_cancel(cancel)?;
    // Never expose an executable filename until Authenticode succeeds.
    let part = part.into_temp_path();
    verify(&part)?;
    check_cancel(cancel)?;
    part.persist_noclobber(dir.path().join(name))?;
    record_download(dir.path(), name).context("Could not record the verified driver download")?;
    Ok(dir.keep().join(name))
}

fn copy_package(
    mut input: impl Read,
    mut output: impl Write,
    total: Option<u64>,
    cancel: &AtomicBool,
    mut progress: impl FnMut(u64, Option<u64>),
) -> Result<()> {
    ensure!(
        total.is_none_or(|n| (1..=MAX_BYTES).contains(&n)),
        "Invalid NVIDIA download size"
    );
    let mut buffer = vec![0; 128 * 1024];
    let mut done = 0_u64;
    let mut last_update = Instant::now();
    progress(0, total);
    loop {
        check_cancel(cancel)?;
        let n = input
            .read(&mut buffer)
            .context("Connection interrupted during download")?;
        if n == 0 {
            break;
        }
        done += n as u64;
        ensure!(
            done <= total.unwrap_or(MAX_BYTES),
            "NVIDIA download exceeds its expected size"
        );
        output
            .write_all(&buffer[..n])
            .context("Could not write the driver package")?;
        if last_update.elapsed() >= Duration::from_millis(100) {
            progress(done, total);
            last_update = Instant::now();
        }
    }
    ensure!(
        done > 0 && total.is_none_or(|n| n == done),
        "Incomplete NVIDIA driver download"
    );
    progress(done, Some(done));
    Ok(())
}

fn wide(path: &Path) -> Result<Vec<u16>> {
    let mut encoded: Vec<_> = path.as_os_str().encode_wide().collect();
    ensure!(!encoded.contains(&0), "Invalid Windows file path");
    encoded.push(0);
    Ok(encoded)
}

/// Validate an existing NVIDIA-signed executable without launching it.
pub fn verify(path: &Path) -> Result<()> {
    verified_file(path).map(drop)
}

fn verified_file(path: &Path) -> Result<File> {
    let encoded = wide(path)?;
    let file = File::options()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(path)
        .context("Could not lock the installer for signature verification")?;
    let mut info = WINTRUST_FILE_INFO {
        cbStruct: size_of::<WINTRUST_FILE_INFO>() as u32,
        pcwszFilePath: encoded.as_ptr(),
        hFile: file.as_raw_handle(),
        ..Default::default()
    };
    let mut trust = WINTRUST_DATA {
        cbStruct: size_of::<WINTRUST_DATA>() as u32,
        dwUIChoice: WTD_UI_NONE,
        fdwRevocationChecks: WTD_REVOKE_WHOLECHAIN,
        dwUnionChoice: WTD_CHOICE_FILE,
        Anonymous: WINTRUST_DATA_0 { pFile: &mut info },
        dwStateAction: WTD_STATEACTION_VERIFY,
        dwProvFlags: WTD_REVOCATION_CHECK_CHAIN_EXCLUDE_ROOT | WTD_DISABLE_MD2_MD4 | WTD_MOTW,
        ..Default::default()
    };
    let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
    // SAFETY: File, UTF-16 path and the backing structs outlive both calls.
    // Pair every VERIFY with CLOSE, including failed verifications.
    let (status, nvidia) = unsafe {
        let data = (&raw mut trust).cast();
        let status = WinVerifyTrust(INVALID_HANDLE_VALUE, &mut action, data);
        let nvidia = status == 0 && nvidia_signer(trust.hWVTStateData);
        trust.dwStateAction = WTD_STATEACTION_CLOSE;
        WinVerifyTrust(INVALID_HANDLE_VALUE, &mut action, (&raw mut trust).cast());
        (status, nvidia)
    };
    ensure!(
        status == 0,
        "Windows could not validate the installer signature (0x{status:08X})"
    );
    ensure!(nvidia, "The installer was not signed by NVIDIA Corporation");
    Ok(file)
}

/// Requires a live provider state from a successful WinVerifyTrust call.
unsafe fn nvidia_signer(state: HANDLE) -> bool {
    if state.is_null() {
        return false;
    }
    // SAFETY: Inspect the leaf certificate of the verified signer while the
    // provider owns the chain. Never select a timestamp countersigner.
    unsafe {
        let provider = WTHelperProvDataFromStateData(state);
        if provider.is_null() {
            return false;
        }
        let signer = WTHelperGetProvSignerFromChain(provider, 0, 0, 0);
        if signer.is_null() {
            return false;
        }
        let cert = WTHelperGetProvCertFromChain(signer, 0);
        if cert.is_null() || (*cert).pCert.is_null() {
            return false;
        }
        let mut org = [0_u16; 256];
        let len = CertGetNameStringW(
            (*cert).pCert,
            CERT_NAME_ATTR_TYPE,
            0,
            szOID_ORGANIZATION_NAME.cast(),
            org.as_mut_ptr(),
            org.len() as u32,
        ) as usize;
        len > 1
            && len <= org.len()
            && org[..len - 1]
                .iter()
                .copied()
                .eq("NVIDIA Corporation".encode_utf16())
    }
}

/// Open the regular installer only after an explicit user action. Windows
/// handles the UAC prompt. Success means the shell accepted the launch.
pub fn launch(path: &Path) -> Result<()> {
    ensure!(
        path.is_absolute()
            && path
                .file_name()
                .and_then(|n| n.to_str())
                .and_then(package_version)
                .is_some(),
        "Invalid NVIDIA installer path"
    );
    let _lock = verified_file(path)?;
    let exe = wide(path)?;
    let dir = wide(path.parent().context("Missing installer directory")?)?;
    let mut params = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOASYNC,
        lpVerb: windows_sys::core::w!("open"),
        lpFile: exe.as_ptr(),
        lpDirectory: dir.as_ptr(),
        nShow: SW_SHOWNORMAL,
        ..Default::default()
    };
    // SAFETY: Balance COM initialization on this thread, leaving any existing
    // apartment intact. Buffers and the file lock outlive the shell call.
    unsafe {
        let hr = CoInitializeEx(
            std::ptr::null(),
            (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32,
        );
        ensure!(
            hr >= 0 || hr == RPC_E_CHANGED_MODE,
            "Cannot initialise Windows shell (0x{hr:08X})"
        );
        let result = if ShellExecuteExW(&mut params) == 0 {
            Err(std::io::Error::last_os_error())
        } else {
            Ok(())
        };
        if hr >= 0 {
            CoUninitialize();
        }
        result.context("Windows did not start the installer")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const URL: &str = "https://us.download.nvidia.com/Windows/621.47/621.47-desktop-win10-win11-64bit-international-dch-whql.exe";

    fn download_fixture(root: &Path, folder: &str) -> Result<PathBuf> {
        let dir = root.join(folder);
        fs::create_dir(&dir)?;
        let name = filename(URL)?;
        let path = dir.join(&name);
        fs::write(&path, b"installer fixture")?;
        record_download(&dir, &name)?;
        Ok(path)
    }

    #[test]
    fn clearing_only_touches_reviewed_managed_files() -> Result<()> {
        let holder = tempfile::tempdir_in(Path::new(env!("CARGO_MANIFEST_DIR")).join("target"))?;
        let dir = holder.path();
        let name = filename(URL)?;
        let original = download_fixture(dir, "NVIDIA-abc123456789")?;
        let personal = original.with_file_name("notes.txt");
        fs::write(&personal, b"keep me")?;
        fs::write(dir.join(&name), b"manual installer")?;
        let old_dir = dir.join("NVIDIA-ab12cd");
        fs::create_dir(&old_dir)?;
        fs::write(old_dir.join(&name), b"legacy installer")?;
        let reviewed = downloads(dir)?;
        assert_eq!(reviewed.len(), 1);
        assert_eq!(reviewed[0].size, 17);
        assert_eq!(cached_package(dir, URL, false), Some(original.clone()));
        let later = download_fixture(dir, "NVIDIA-abc123456788")?;
        clear_downloads(dir, &reviewed)?;
        assert!(!original.exists() && !original.with_file_name(RECEIPT).exists());
        assert!(personal.is_file() && later.is_file() && dir.join(&name).is_file());
        clear_downloads(dir, &downloads(dir)?)?;
        assert!(!later.parent().unwrap().exists());
        assert_eq!(cached_package(dir, URL, true), Some(old_dir.join(&name)));
        assert!(cached_package(dir, URL, false).is_none());
        assert!(downloads(dir)?.is_empty());
        Ok(())
    }

    #[test]
    fn only_old_partial_downloads_are_removed_at_startup() -> Result<()> {
        let holder = tempfile::tempdir_in(Path::new(env!("CARGO_MANIFEST_DIR")).join("target"))?;
        let dir = holder.path();
        let folder = |name: &str, files: &[&str]| -> Result<PathBuf> {
            let path = dir.join(name);
            fs::create_dir(&path)?;
            for file in files {
                fs::write(path.join(file), b"partial")?;
            }
            Ok(path)
        };
        let partial = folder("NVIDIA-abc123456781", &[".tmpAb12Cd.part"])?;
        let locked = folder("NVIDIA-abc123456782", &[".tmpAb12Cd.part"])?;
        let kept = [
            download_fixture(dir, "NVIDIA-abc123456783")?,
            folder("NVIDIA-abc123456784", &[".tmpAb12Cd.part", "notes.txt"])?,
            folder("NVIDIA-abc123456785", &[".tmpAb12Cd.part", RECEIPT])?,
            folder("NVIDIA-abc123", &[".tmpAb12Cd.part"])?,
            folder("Other", &[".tmpAb12Cd.part"])?,
        ];
        let nested = folder("NVIDIA-abc123456786", &[])?;
        fs::create_dir(nested.join(".tmpAb12Cd.part"))?;
        remove_unfinished(dir)?;
        assert!(partial.exists());
        let writer = File::options()
            .write(true)
            .open(locked.join(".tmpAb12Cd.part"))?;
        remove_unfinished_after(dir, Duration::ZERO)?;
        assert!(!partial.exists() && locked.exists() && nested.exists());
        assert!(kept.iter().all(|path| path.exists()));
        for folder in &kept[1..] {
            assert!(folder.join(".tmpAb12Cd.part").is_file());
        }
        drop(writer);
        Ok(())
    }

    #[test]
    fn no_deletion_on_changed_locked_or_untracked_files() -> Result<()> {
        let holder = tempfile::tempdir_in(Path::new(env!("CARGO_MANIFEST_DIR")).join("target"))?;
        let dir = holder.path();
        let kept = download_fixture(dir, "NVIDIA-abc123456789")?;
        let path = download_fixture(dir, "NVIDIA-abc123456788")?;
        let reviewed = downloads(dir)?;
        let lock = File::options()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(&path)?;
        assert!(clear_downloads(dir, &reviewed).is_err());
        drop(lock);
        let linked = dir.join("second-link.exe");
        fs::hard_link(&path, &linked)?;
        assert!(clear_downloads(dir, &reviewed).is_err());
        fs::remove_file(linked)?;
        fs::rename(&path, path.with_file_name("saved.exe"))?;
        fs::write(&path, b"installer fixture")?;
        assert!(clear_downloads(dir, &reviewed).is_err());
        assert_eq!(downloads(dir)?.len(), 1);
        fs::remove_file(kept.with_file_name(RECEIPT))?;
        assert!(downloads(dir)?.is_empty());
        assert!(kept.is_file() && path.is_file());
        Ok(())
    }

    #[test]
    fn tampered_receipt_cannot_redirect_cleanup() -> Result<()> {
        let holder = tempfile::tempdir_in(Path::new(env!("CARGO_MANIFEST_DIR")).join("target"))?;
        let dir = holder.path();
        let path = download_fixture(dir, "NVIDIA-abc123456789")?;
        let mut reviewed = downloads(dir)?;
        let victim = dir.join(filename(URL)?);
        fs::write(&victim, b"unrelated")?;
        reviewed[0].name = format!(r"..\{}", filename(URL)?);
        fs::write(
            path.with_file_name(RECEIPT),
            serde_json::to_vec(&reviewed[0])?,
        )?;
        assert!(downloads(dir)?.is_empty());
        assert!(clear_downloads(dir, &reviewed).is_err());
        assert_eq!(fs::read(&victim)?, b"unrelated");
        assert!(path.is_file());
        Ok(())
    }

    #[test]
    fn expected_package_metadata() {
        assert!(valid_url(URL, "621.47"));
        let studio = URL
            .replace("desktop-", "notebook-")
            .replace("-dch-", "-nsd-dch-");
        assert!(valid_url(&studio, "621.47"));
        let name = filename(&studio).unwrap();
        assert_eq!(name, studio.rsplit_once('/').unwrap().1);
        assert_eq!(Path::new(&name).components().count(), 1);
    }

    #[test]
    fn untrusted_package_metadata() {
        assert!(!valid_url(URL, "620.00"));
        assert!(!valid_url(&format!("{URL}?extra=-nsd-"), "621.47"));
        for (original, replacement) in [
            ("https:", "http:"),
            ("nvidia.com", "nvidia.com.example.org"),
            ("us.download.", "foo."),
            ("nvidia.com", "nvidia.com:8123"),
            ("us.download.", "somebody@us.download."),
            ("/621.47/", "/620.00/"),
            ("desktop-", "../"),
            ("desktop-", "%2F"),
            ("desktop-", "installer-"),
            ("whql.exe", "whql.exe.ps1"),
            ("whql.exe", "whql.exe:stream"),
            ("whql.exe", "whql.exe#frag"),
            ("64bit-", "32bit-"),
        ] {
            let input = URL.replace(original, replacement);
            assert!(!valid_url(&input, "621.47"), "{input}");
            assert!(filename(&input).is_err(), "{input}");
        }
    }

    #[test]
    fn stream_checks_and_cancellation() {
        let cancel = AtomicBool::new(false);
        let mut output = Vec::new();
        let mut events = vec![];
        copy_package(&b"packet"[..], &mut output, None, &cancel, |n, len| {
            events.push((n, len))
        })
        .unwrap();
        assert_eq!(output, b"packet");
        assert_eq!(events.first(), Some(&(0, None)));
        assert_eq!(events.last(), Some(&(6, Some(6))));
        for len in [0, 5, 7, MAX_BYTES + 1] {
            assert!(
                copy_package(&b"packet"[..], Vec::new(), Some(len), &cancel, |_, _| {}).is_err()
            );
        }
        let mut empty = Vec::new();
        let result = copy_package(&b"packet"[..], &mut empty, Some(6), &cancel, |_, _| {
            cancel.store(true, Ordering::Relaxed)
        });
        assert!(result.is_err());
        assert!(empty.is_empty());
    }

    #[test]
    fn reject_unsigned_executable_and_invalid_paths() {
        let test_exe = std::env::current_exe().unwrap();
        assert!(verify(&test_exe).is_err());
        let holder = tempfile::Builder::new()
            .tempdir_in(test_exe.parent().unwrap())
            .unwrap();
        assert!(
            save(
                &b"unsigned"[..],
                Some(8),
                holder.path(),
                &filename(URL).unwrap(),
                &AtomicBool::new(false),
                |_, _| {}
            )
            .is_err()
        );
        assert_eq!(fs::read_dir(holder.path()).unwrap().count(), 0);
        assert!(wide(Path::new("bad\0path")).is_err());
    }

    #[test]
    #[ignore = "read-only signature check of installed NVIDIA and Microsoft binaries"]
    fn installed_authenticode_publishers() -> Result<()> {
        let nvidia = PathBuf::from(std::env::var_os("ProgramFiles").unwrap())
            .join(r"NVIDIA Corporation\Installer2\InstallerCore\SETUP.EXE");
        let microsoft = PathBuf::from(std::env::var_os("ProgramFiles(x86)").unwrap())
            .join(r"Microsoft\Edge\Application\msedge.exe");
        verify(&nvidia)?;
        let test_exe = std::env::current_exe()?;
        let holder = tempfile::Builder::new().tempdir_in(test_exe.parent().unwrap())?;
        let path = save(
            File::open(nvidia)?,
            None,
            holder.path(),
            &filename(URL)?,
            &AtomicBool::new(false),
            |_, _| {},
        )?;
        verify(&path)?;
        let err = verify(&microsoft).unwrap_err();
        ensure!(err.to_string().contains("not signed by NVIDIA"), "{err}");
        Ok(())
    }
}
