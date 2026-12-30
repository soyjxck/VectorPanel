//! Explicit download and interactive launch of NVIDIA's Windows packages.
//!
//! Trust comes from the HTTPS origin and Windows Authenticode policy, including
//! revocation checks and the signer's organization. This is not a version hash.
//! Keep the download directory private to the current user. The driver lookup
//! separately matches product, operating system and driver branch.

use anyhow::{Context, Result, ensure};
use reqwest::{StatusCode, Url, blocking::Client, redirect::Policy};
use std::{
    fs::{self, File},
    io::{Read, Write},
    os::windows::{ffi::OsStrExt, fs::OpenOptionsExt, io::AsRawHandle},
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
    Storage::FileSystem::FILE_SHARE_READ,
    System::Com::{
        COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
    },
    UI::{
        Shell::{SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, ShellExecuteExW},
        WindowsAndMessaging::SW_SHOWNORMAL,
    },
};

const MAX_BYTES: u64 = 4 * 1024 * 1024 * 1024;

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
    let dir = tempfile::Builder::new()
        .prefix("NVIDIA-")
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
            "Cannot initialize Windows shell (0x{hr:08X})"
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
