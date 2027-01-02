//! Blocking VectorPanel release checks. Require a detached project signature
//! over the complete ZIP in addition to the digest supplied by GitHub.
//! Private releases use GitHub CLI's own sign-in. The app never handles credentials.
use anyhow::{Context, Result, bail, ensure};
use reqwest::{
    StatusCode, Url,
    blocking::Client,
    header::{ACCEPT, HeaderMap, RETRY_AFTER},
    redirect::Policy,
};
use semver::Version;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    io::Read,
    os::windows::{fs::MetadataExt, process::CommandExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Security::Cryptography::{
        BCRYPT_ECCPUBLIC_BLOB, BCRYPT_ECDSA_P256_ALG_HANDLE, BCryptDestroyKey, BCryptImportKeyPair,
        BCryptVerifySignature,
    },
    Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT,
    System::Threading::CREATE_NO_WINDOW,
};

const REPO: &str = "soyjxck/vectorpanel";
const WEB_PREFIX: &str = "https://github.com/";
const API_PREFIX: &str = "https://api.github.com/repos/";
const MAX_METADATA: u64 = 1024 * 1024;
const MAX_ZIP: u64 = 64 * 1024 * 1024;
const CURRENT: &str = env!("CARGO_PKG_VERSION");
const PUBLIC_KEY: &[u8; 72] = include_bytes!("../assets/update-key.blob");
const SIGNATURE_LEN: u64 = 64;

#[derive(Clone, Debug)]
pub struct Release {
    pub version: String,
    pub size: u64,
    asset_id: u64,
    signature_id: u64,
    digest: String,
    source: Source,
}

/// Created only after authenticating the archive. Keep its version and bytes
/// together until the installer checks the executable's version resource.
pub struct VerifiedUpdate {
    bytes: Vec<u8>,
    version: String,
}

impl VerifiedUpdate {
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
    pub fn version(&self) -> &str {
        &self.version
    }
}

#[derive(Clone, Copy, Debug)]
enum Source {
    Public,
    GitHubCli,
}

#[derive(Deserialize)]
struct Metadata {
    tag_name: String,
    html_url: String,
    draft: bool,
    prerelease: bool,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    id: u64,
    name: String,
    url: String,
    browser_download_url: String,
    size: u64,
    digest: Option<String>,
    state: String,
}

fn stable(v: &str) -> Result<Version> {
    let parsed = Version::parse(v).context("Invalid VectorPanel release version")?;
    ensure!(
        parsed.pre.is_empty() && parsed.build.is_empty() && parsed.to_string() == v,
        "Expected a stable VectorPanel release"
    );
    Ok(parsed)
}

// GitHub returns the current casing of the owner and repo, even for older
// releases. The origin, tag, asset ID and filename must still match exactly.
fn repo_url_matches(url: &str, prefix: &str, suffix: &str) -> bool {
    url.strip_prefix(prefix)
        .and_then(|rest| rest.strip_suffix(suffix))
        .is_some_and(|repo| repo.eq_ignore_ascii_case(REPO))
}

fn parse(bytes: &[u8], source: Source) -> Result<Option<Release>> {
    let data: Metadata =
        serde_json::from_slice(bytes).context("Invalid GitHub release metadata")?;
    let tag = data.tag_name;
    let version = tag.strip_prefix('v').unwrap_or(&tag);
    let parsed = stable(version)?;
    ensure!(
        !data.draft
            && !data.prerelease
            && repo_url_matches(&data.html_url, WEB_PREFIX, &format!("/releases/tag/{tag}")),
        "Expected an official stable VectorPanel release"
    );
    let name = format!("VectorPanel-{version}-windows-x64.zip");
    let signature_name = format!("{name}.sig");
    // A private repo can still have an older, pre-signing release as latest.
    // Don't show an update error for it or allow it through to the downloader.
    if parsed <= Version::parse(CURRENT)? && !data.assets.iter().any(|a| a.name == signature_name) {
        return Ok(None);
    }
    let checked_asset = |name: &str| -> Result<&Asset> {
        let mut matches = data.assets.iter().filter(|a| a.name == name);
        let asset = matches
            .next()
            .with_context(|| format!("Missing signed update asset {name}"))?;
        ensure!(
            matches.next().is_none()
                && asset.state == "uploaded"
                && asset.id != 0
                && repo_url_matches(
                    &asset.url,
                    API_PREFIX,
                    &format!("/releases/assets/{}", asset.id),
                )
                && repo_url_matches(
                    &asset.browser_download_url,
                    WEB_PREFIX,
                    &format!("/releases/download/{tag}/{name}"),
                ),
            "Invalid or ambiguous VectorPanel asset {name}"
        );
        Ok(asset)
    };
    let asset = checked_asset(&name)?;
    let signature = checked_asset(&signature_name)?;
    ensure!(
        (1..=MAX_ZIP).contains(&asset.size),
        "Invalid VectorPanel package size"
    );
    ensure!(
        signature.id != asset.id && signature.size == SIGNATURE_LEN,
        "Invalid update signature metadata"
    );
    let digest = asset
        .digest
        .as_deref()
        .and_then(|s| s.strip_prefix("sha256:"))
        .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .context("GitHub did not provide a valid SHA-256 for this update")?;
    Ok(Some(Release {
        version: version.to_owned(),
        size: asset.size,
        asset_id: asset.id,
        signature_id: signature.id,
        digest: digest.to_ascii_lowercase(),
        source,
    }))
}

fn newer(release: &Release) -> Result<bool> {
    Ok(stable(&release.version)? > Version::parse(CURRENT)?)
}

fn read_bounded(mut stream: impl Read, limit: u64, progress: impl Fn(u64)) -> Result<Vec<u8>> {
    let mut body = Vec::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let n = stream
            .read(&mut buffer)
            .context("Update response was interrupted")?;
        if n == 0 {
            return Ok(body);
        }
        ensure!(
            body.len() as u64 + n as u64 <= limit,
            "Update response exceeds expected size"
        );
        body.extend_from_slice(&buffer[..n]);
        progress(body.len() as u64);
    }
}

/// Never search PATH or the app directory for a program allowed to access private releases.
fn gh_path() -> Option<PathBuf> {
    let key = windows_registry::LOCAL_MACHINE
        .open(r"SOFTWARE\Microsoft\Windows\CurrentVersion")
        .ok()?;
    let root = PathBuf::from(key.get_string("ProgramFilesDir").ok()?);
    let path = root.join(r"GitHub CLI\gh.exe");
    if !path.is_absolute() || !path.is_file() {
        return None;
    }
    for component in path.ancestors() {
        if component.symlink_metadata().ok()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
        {
            return None;
        }
    }
    Some(path)
}

#[derive(Clone, Copy)]
enum Request {
    Latest,
    List,
    Package(u64),
}

impl Request {
    fn endpoint(self) -> String {
        let suffix = match self {
            Self::Latest => "/latest".to_owned(),
            Self::List => "?per_page=1".to_owned(),
            Self::Package(id) => format!("/assets/{id}"),
        };
        format!("repos/{REPO}/releases{suffix}")
    }

    fn accept(self) -> &'static str {
        match self {
            Self::Package(_) => "application/octet-stream",
            _ => "application/vnd.github+json",
        }
    }

    fn timeout(self) -> Duration {
        Duration::from_secs(if matches!(self, Self::Package(_)) {
            120
        } else {
            15
        })
    }
}

fn trusted_cdn(url: &Url) -> bool {
    url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.port().is_none()
        && url.fragment().is_none()
        && matches!(
            url.host_str(),
            Some(
                "release-assets.githubusercontent.com"
                    | "objects.githubusercontent.com"
                    | "github-releases.githubusercontent.com"
            )
        )
}

/// GitHub answered, but not for this network. A signed-in CLI may still work.
#[derive(Debug)]
struct Refused(&'static str);

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for Refused {}

fn refused(status: StatusCode, headers: &HeaderMap) -> Option<Refused> {
    let limited = status == StatusCode::TOO_MANY_REQUESTS
        || status == StatusCode::FORBIDDEN
            && (headers.contains_key(RETRY_AFTER)
                || headers
                    .get("x-ratelimit-remaining")
                    .is_some_and(|left| left == "0"));
    if limited {
        Some(Refused(
            "GitHub is limiting requests from this network. Try again later.",
        ))
    } else {
        (status == StatusCode::FORBIDDEN).then_some(Refused(
            "GitHub refused the request from this network. Try again later.",
        ))
    }
}

/// `None` means not found, which is also GitHub's answer for a private repository.
/// Metadata is never redirected. GitHub may return a short-lived CDN link for the package.
fn public(request: Request, limit: u64, progress: impl Fn(u64)) -> Result<Option<Vec<u8>>> {
    let client = Client::builder()
        .user_agent(concat!("VectorPanel/", env!("CARGO_PKG_VERSION")))
        .https_only(true)
        .connect_timeout(Duration::from_secs(8))
        .timeout(request.timeout())
        .redirect(Policy::custom(move |redirect| {
            if matches!(request, Request::Package(_))
                && redirect.previous().len() <= 3
                && trusted_cdn(redirect.url())
            {
                redirect.follow()
            } else {
                redirect.stop()
            }
        }))
        .build()?;
    let response = client
        .get(format!("https://api.github.com/{}", request.endpoint()))
        .header(ACCEPT, request.accept())
        .send()
        .map_err(reqwest::Error::without_url)
        .context("Could not reach GitHub Releases")?;
    let status = response.status();
    if status == StatusCode::NOT_FOUND {
        return Ok(None);
    }
    if let Some(error) = refused(status, response.headers()) {
        return Err(error.into());
    }
    ensure!(status == StatusCode::OK, "GitHub returned HTTP {status}");
    ensure!(
        response.content_length().is_none_or(|n| n <= limit),
        "Release response is too large"
    );
    Ok(Some(read_bounded(response, limit, progress)?))
}

/// Only fixed endpoints or a numeric GitHub asset ID may reach this process. Do not
/// pass through stderr, which can contain signed URLs or account details.
fn authenticated(
    gh: &Path,
    request: Request,
    limit: u64,
    progress: impl Fn(u64),
) -> Result<Vec<u8>> {
    let mut child = Command::new(gh)
        .current_dir(gh.parent().context("Missing GitHub CLI directory")?)
        .args([
            "api",
            "--hostname",
            "github.com",
            "--method",
            "GET",
            "--header",
        ])
        .arg(format!("Accept: {}", request.accept()))
        .arg(request.endpoint())
        .env("GH_PROMPT_DISABLED", "1")
        .env("GH_NO_UPDATE_NOTIFIER", "1")
        .env("GH_NO_EXTENSION_UPDATE_NOTIFIER", "1")
        .env("NO_COLOR", "1")
        .env_remove("GH_FORCE_TTY")
        .env_remove("GH_DEBUG")
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .context("Could not start GitHub CLI")?;
    // Drain the pipe separately so that a stalled CLI is still subject to the deadline.
    let stdout = child.stdout.take().context("Missing GitHub CLI output")?;
    let (tx, rx) = mpsc::sync_channel(1);
    let reader = thread::spawn(move || {
        read_bounded(stdout, limit, |n| {
            let _ = tx.try_send(n);
        })
    });
    let deadline = Instant::now() + request.timeout();
    loop {
        if let Some(n) = rx.try_iter().last() {
            progress(n);
        }
        if let Some(status) = child.try_wait()?
            && reader.is_finished()
        {
            ensure!(
                status.success(),
                "GitHub CLI could not access the release. Check your GitHub sign-in and repository access."
            );
            return reader
                .join()
                .map_err(|_| anyhow::anyhow!("GitHub download interrupted"))?;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            bail!("GitHub CLI timed out. Check your connection and try again.");
        }
        thread::sleep(Duration::from_millis(50));
    }
}

fn latest() -> Result<Option<Release>> {
    let refused = match public(Request::Latest, MAX_METADATA, |_| {}) {
        Ok(Some(body)) => return parse(&body, Source::Public),
        Ok(None) => None,
        Err(error) if error.is::<Refused>() => Some(error),
        Err(error) => return Err(error),
    };
    // GitHub also returns 404 when a repository is accessible but has no releases yet.
    let gh = gh_path();
    let error = if let Some(path) = &gh {
        match authenticated(path, Request::Latest, MAX_METADATA, |_| {}) {
            Ok(body) => return parse(&body, Source::GitHubCli),
            Err(error) => error,
        }
    } else {
        anyhow::anyhow!(
            "Releases unavailable. For private updates, install GitHub CLI and sign in with access to {REPO}."
        )
    };
    if let Some(refused) = refused {
        return Err(refused);
    }
    let list = match gh {
        Some(path) => authenticated(&path, Request::List, MAX_METADATA, |_| {}).ok(),
        None => public(Request::List, MAX_METADATA, |_| {})?,
    };
    if list.is_some_and(|body| {
        serde_json::from_slice::<Vec<serde::de::IgnoredAny>>(&body)
            .is_ok_and(|items| items.is_empty())
    }) {
        Ok(None)
    } else {
        Err(error)
    }
}

pub fn check() -> Result<Option<Release>> {
    match latest()? {
        Some(release) if newer(&release)? => Ok(Some(release)),
        _ => Ok(None),
    }
}

fn verify_signature(public_key: &[u8; 72], digest: &[u8; 32], signature: &[u8]) -> Result<()> {
    use std::ptr::{null, null_mut};
    ensure!(
        signature.len() as u64 == SIGNATURE_LEN,
        "Wrong update signature length"
    );
    let mut key = null_mut();
    // SAFETY: CNG reads the fixed-size public blob, SHA-256 digest and 64-byte
    // P1363 signature within these calls. Only the imported key is owned here.
    let status = unsafe {
        BCryptImportKeyPair(
            BCRYPT_ECDSA_P256_ALG_HANDLE,
            null_mut(),
            BCRYPT_ECCPUBLIC_BLOB,
            &mut key,
            public_key.as_ptr(),
            public_key.len() as u32,
            0,
        )
    };
    ensure!(
        status == 0 && !key.is_null(),
        "Could not load the VectorPanel update key"
    );
    // SAFETY: key is a live imported P-256 key, and no padding is used for ECDSA.
    let status = unsafe {
        let result = BCryptVerifySignature(
            key,
            null(),
            digest.as_ptr(),
            digest.len() as u32,
            signature.as_ptr(),
            signature.len() as u32,
            0,
        );
        BCryptDestroyKey(key);
        result
    };
    ensure!(
        status == 0,
        "Invalid VectorPanel project signature. Update blocked."
    );
    Ok(())
}

fn verify(release: &Release, bytes: Vec<u8>, signature: &[u8]) -> Result<VerifiedUpdate> {
    ensure!(
        bytes.len() as u64 == release.size,
        "Incomplete VectorPanel update"
    );
    let hash = Sha256::digest(&bytes);
    ensure!(
        format!("{hash:x}") == release.digest,
        "VectorPanel update failed SHA-256 verification"
    );
    verify_signature(PUBLIC_KEY, hash.as_ref(), signature)?;
    Ok(VerifiedUpdate {
        bytes,
        version: release.version.clone(),
    })
}

fn fetch_asset(source: Source, id: u64, size: u64, progress: impl Fn(u64)) -> Result<Vec<u8>> {
    let request = Request::Package(id);
    match source {
        Source::Public => public(request, size, progress)?
            .context("GitHub asset unavailable. Check for updates again."),
        Source::GitHubCli => authenticated(
            &gh_path().context("GitHub CLI is no longer installed")?,
            request,
            size,
            progress,
        ),
    }
}

fn fetch(release: &Release, progress: impl Fn(u64, u64)) -> Result<VerifiedUpdate> {
    ensure!(
        (1..=MAX_ZIP).contains(&release.size),
        "Invalid release size"
    );
    let signature = fetch_asset(release.source, release.signature_id, SIGNATURE_LEN, |_| {})?;
    ensure!(
        signature.len() as u64 == SIGNATURE_LEN,
        "Incomplete update signature"
    );
    let emit = |done| progress(done, release.size);
    let bytes = fetch_asset(release.source, release.asset_id, release.size, emit)?;
    let update = verify(release, bytes, &signature)?;
    progress(release.size, release.size);
    Ok(update)
}

pub fn download(release: &Release, progress: impl Fn(u64, u64)) -> Result<VerifiedUpdate> {
    ensure!(
        newer(release)?,
        "Only newer VectorPanel releases can be installed"
    );
    fetch(release, progress)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    const PACKAGE: &[u8] = b"verified bytes";

    fn fixture(v: &str) -> Value {
        let name = format!("VectorPanel-{v}-windows-x64.zip");
        json!({
            "tag_name":format!("v{v}"),
            "html_url":format!("https://github.com/{REPO}/releases/tag/v{v}"),
            "draft":false,"prerelease":false,
            "assets":[{
                "id":345,"name":name,"state":"uploaded","size":PACKAGE.len(),
                "url":format!("https://api.github.com/repos/{REPO}/releases/assets/345"),
                "browser_download_url":format!("https://github.com/{REPO}/releases/download/v{v}/{name}"),
                "digest":format!("sha256:{:x}",Sha256::digest(PACKAGE))
            },{
                "id":346,"name":format!("{name}.sig"),"state":"uploaded","size":64,
                "url":format!("https://api.github.com/repos/{REPO}/releases/assets/346"),
                "browser_download_url":format!("https://github.com/{REPO}/releases/download/v{v}/{name}.sig")
            }]
        })
    }
    fn release(value: Value) -> Result<Release> {
        parse(&serde_json::to_vec(&value)?, Source::Public)?.context("Expected signed release")
    }

    #[test]
    fn only_stable_newer_builds() -> Result<()> {
        let current = release(fixture(CURRENT))?;
        assert!(!newer(&current)?);
        assert!(download(&current, |_, _| {}).is_err());
        assert!(!newer(&release(fixture("0.0.1"))?)?);
        assert!(newer(&release(fixture("999.0.0"))?)?);
        assert!(stable("1.10.0")? > stable("1.9.99")?);
        for v in [
            "",
            "0.11",
            "01.0.0",
            "1.0.0-alpha",
            "2.0.0+build",
            "1.2.3/../../x",
        ] {
            assert!(release(fixture(v)).is_err());
        }
        Ok(())
    }

    #[test]
    fn requires_matching_signature_on_all_new_updates() -> Result<()> {
        for source in [Source::Public, Source::GitHubCli] {
            for (v, required) in [("0.0.1", false), (CURRENT, false), ("999.0.0", true)] {
                let mut data = fixture(v);
                data["assets"].as_array_mut().unwrap().pop();
                let result = parse(&serde_json::to_vec(&data)?, source);
                if required {
                    assert!(result.is_err());
                } else {
                    assert!(result?.is_none());
                }
            }
            let mut valid = fixture("999.0.0");
            valid["assets"].as_array_mut().unwrap().reverse();
            let signed = parse(&serde_json::to_vec(&valid)?, source)?.unwrap();
            assert_eq!((signed.asset_id, signed.signature_id), (345, 346));
            let mut duplicate = valid.clone();
            duplicate["assets"]
                .as_array_mut()
                .unwrap()
                .push(valid["assets"][0].clone());
            assert!(parse(&serde_json::to_vec(&duplicate)?, source).is_err());
            for (field, bad) in [
                ("name", json!("other.zip.sig")),
                ("url", json!("https://example.com/346")),
                (
                    "browser_download_url",
                    fixture("2.3.4")["assets"][1]["browser_download_url"].clone(),
                ),
                ("size", json!(63)),
                ("size", json!(65)),
                ("state", json!("new")),
            ] {
                let mut data = valid.clone();
                data["assets"][0][field] = bad;
                assert!(
                    parse(&serde_json::to_vec(&data)?, source).is_err(),
                    "{field}"
                );
            }
        }
        Ok(())
    }

    #[test]
    fn project_key_and_signed_bytes_must_both_match() -> Result<()> {
        // Disposable Windows ECDsaCng test fixture. Only the public key is retained.
        let key = [
            69, 67, 83, 49, 32, 0, 0, 0, 27, 175, 129, 186, 55, 140, 133, 107, 48, 50, 29, 170,
            170, 78, 47, 169, 186, 201, 161, 41, 109, 145, 149, 211, 164, 89, 21, 184, 61, 224, 65,
            101, 138, 6, 224, 49, 36, 129, 71, 178, 67, 10, 116, 103, 112, 119, 148, 35, 103, 163,
            96, 246, 211, 185, 101, 87, 135, 205, 1, 178, 106, 54, 142, 111,
        ];
        let mut signature = [
            235, 180, 217, 38, 111, 37, 7, 36, 123, 2, 178, 140, 83, 17, 131, 204, 224, 142, 220,
            2, 150, 212, 149, 112, 31, 115, 241, 180, 67, 194, 224, 168, 112, 138, 102, 72, 133,
            78, 184, 159, 72, 141, 220, 255, 140, 116, 68, 121, 87, 199, 115, 87, 105, 148, 104,
            75, 181, 3, 11, 161, 224, 220, 246, 127,
        ];
        let hash = Sha256::digest(PACKAGE);
        verify_signature(&key, hash.as_ref(), &signature)?;
        assert!(verify_signature(PUBLIC_KEY, hash.as_ref(), &signature).is_err());
        assert!(verify_signature(&key, Sha256::digest(b"changed").as_ref(), &signature).is_err());
        assert!(verify_signature(&key, hash.as_ref(), &signature[..63]).is_err());
        signature[15] ^= 1;
        assert!(verify_signature(&key, hash.as_ref(), &signature).is_err());
        Ok(())
    }

    #[test]
    fn accepts_both_repository_spellings_but_preserves_release_path_case() {
        let metadata = fixture("1.2.3").to_string();
        for repo in [
            "soyjxck/VectorPanel",
            "soyjxck/vectorpanel",
            "SOYJXCK/VectorPanel",
        ] {
            let body = metadata.replace(REPO, repo);
            for source in [Source::Public, Source::GitHubCli] {
                assert!(parse(body.as_bytes(), source).unwrap().is_some());
            }
        }
        for (from, to) in [
            (REPO, "soyjxck/vectorpanel-fork"),
            ("/tag/v1.2.3", "/tag/V1.2.3"),
            ("/assets/345", "/Assets/345"),
            ("/VectorPanel-1.2.3-", "/vectorpanel-1.2.3-"),
            (
                "/VectorPanel-1.2.3-windows-x64.zip.sig",
                "/VectorPanel-1.2.3-windows-x64.zip.SIG",
            ),
        ] {
            let changed = metadata.replace(from, to);
            assert_ne!(changed, metadata);
            assert!(parse(changed.as_bytes(), Source::Public).is_err(), "{to}");
        }
    }

    #[test]
    fn metadata_must_match_expected_repository_and_archive() {
        let sample = fixture("1.2.3");
        for (key, bad) in [
            ("/draft", json!(true)),
            ("/prerelease", json!(true)),
            ("/tag_name", json!("v1.2.4")),
            (
                "/html_url",
                json!("https://github.com/other/VectorPanel/releases/tag/v1.2.3"),
            ),
            ("/assets/0/name", json!("VectorPanel-1.2.3-source.zip")),
            ("/assets/0/id", json!(1)),
            (
                "/assets/0/url",
                json!("https://example.com/repos/soyjxck/VectorPanel/releases/assets/345"),
            ),
            (
                "/assets/0/browser_download_url",
                json!(
                    "https://github.com/other/VectorPanel/releases/download/v1.2.3/VectorPanel-1.2.3-windows-x64.zip"
                ),
            ),
            ("/assets/0/size", json!(0)),
            ("/assets/0/size", json!(MAX_ZIP + 1)),
            ("/assets/0/state", json!("new")),
            ("/assets/0/digest", Value::Null),
            ("/assets/0/digest", json!("sha256:1234")),
            (
                "/assets/0/digest",
                json!(format!("sha256:{}", "z".repeat(64))),
            ),
            ("/assets", json!([])),
            ("/assets", json!([sample["assets"][0], sample["assets"][0]])),
        ] {
            let mut changed = sample.clone();
            *changed.pointer_mut(key).unwrap() = bad;
            assert!(release(changed).is_err(), "{key}");
        }
    }

    #[test]
    fn request_limits_are_not_mistaken_for_a_private_repository() {
        let mut headers = HeaderMap::new();
        headers.insert("x-ratelimit-remaining", "12".parse().unwrap());
        let message = |status, headers: &HeaderMap| refused(status, headers).map(|r| r.to_string());
        for status in [StatusCode::OK, StatusCode::NOT_FOUND] {
            assert!(message(status, &headers).is_none());
        }
        let limited = |headers: &HeaderMap| {
            message(StatusCode::FORBIDDEN, headers).is_some_and(|m| m.contains("limiting"))
        };
        assert!(message(StatusCode::FORBIDDEN, &headers).is_some() && !limited(&headers));
        assert!(
            message(StatusCode::TOO_MANY_REQUESTS, &headers)
                .is_some_and(|m| m.contains("limiting"))
        );
        headers.insert("x-ratelimit-remaining", "0".parse().unwrap());
        assert!(limited(&headers));
        headers.remove("x-ratelimit-remaining");
        headers.insert(RETRY_AFTER, "60".parse().unwrap());
        assert!(limited(&headers));
    }

    #[test]
    fn block_untrusted_redirects_and_corrupt_packages() -> Result<()> {
        assert!(trusted_cdn(&Url::parse(
            "https://release-assets.githubusercontent.com/asset?expires=123"
        )?));
        for u in [
            "http://objects.githubusercontent.com/x",
            "https://github.com.invalid/x",
            "https://other@objects.githubusercontent.com/x",
            "https://objects.githubusercontent.com:81/x",
            "https://release-assets.githubusercontent.com.invalid/file",
        ] {
            assert!(!trusted_cdn(&Url::parse(u)?));
        }
        let release = release(fixture("1.2.3"))?;
        let signature = [0u8; 64];
        let error = verify(&release, PACKAGE.to_vec(), &signature)
            .err()
            .unwrap();
        assert!(error.to_string().contains("project signature"));
        let mut corrupt = PACKAGE.to_vec();
        corrupt[0] ^= 1;
        assert!(verify(&release, corrupt, &signature).is_err());
        assert!(verify(&release, PACKAGE[1..].to_vec(), &signature).is_err());
        assert!(read_bounded(PACKAGE, release.size - 1, |_| {}).is_err());
        assert_eq!(read_bounded(PACKAGE, release.size, |_| {})?, PACKAGE);
        Ok(())
    }

    #[test]
    #[ignore = "Requires the locally signed portable ZIP in dist. Never runs or installs it."]
    fn verify_local_package() -> Result<()> {
        let name = format!("VectorPanel-{CURRENT}-windows-x64.zip");
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("dist");
        let bytes = std::fs::read(dir.join(&name))?;
        let signature = std::fs::read(dir.join(format!("{name}.sig")))?;
        let mut release = release(fixture(CURRENT))?;
        release.size = bytes.len() as u64;
        release.digest = format!("{:x}", Sha256::digest(&bytes));
        let update = verify(&release, bytes, &signature)?;
        crate::app_install::validate_local_package(&update)?;
        // Even matching updated metadata cannot authenticate different bytes.
        let mut changed = update.bytes;
        changed[10] ^= 1;
        release.digest = format!("{:x}", Sha256::digest(&changed));
        assert!(verify(&release, changed, &signature).is_err());
        println!("Verified the signed {name} and rejected a modified copy");
        Ok(())
    }

    #[test]
    #[ignore = "Reads the latest GitHub release metadata without downloading or installing anything"]
    fn live_update_check() -> Result<()> {
        match check()? {
            Some(release) => println!("New release with signature available: {}", release.version),
            None => println!("No newer release available for VectorPanel {CURRENT}"),
        }
        Ok(())
    }

    #[test]
    #[ignore = "Fetches and verifies the current GitHub release in memory, without installing it"]
    fn verify_published_package() -> Result<()> {
        let release = latest()?.context("No published release yet")?;
        let update = fetch(&release, |_, _| {})?;
        let bytes = update.bytes();
        ensure!(bytes.starts_with(b"PK\x03\x04"), "Expected a Windows ZIP");
        println!(
            "Verified VectorPanel {} ({} bytes, SHA-256 {})",
            release.version,
            bytes.len(),
            release.digest
        );
        Ok(())
    }
}
