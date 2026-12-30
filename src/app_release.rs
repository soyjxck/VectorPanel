//! Blocking VectorPanel release checks. Only the fixed GitHub repository is trusted.
//! Private releases use GitHub CLI's own sign-in. The app never handles credentials.
use anyhow::{Context, Result, bail, ensure};
use reqwest::{StatusCode, Url, blocking::Client, header::ACCEPT, redirect::Policy};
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
    Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT, System::Threading::CREATE_NO_WINDOW,
};

const REPO: &str = "soyjxck/VectorPanel";
const MAX_METADATA: u64 = 1024 * 1024;
const MAX_ZIP: u64 = 64 * 1024 * 1024;
const CURRENT: &str = env!("CARGO_PKG_VERSION");

#[derive(Clone, Debug)]
pub struct Release {
    pub version: String,
    pub size: u64,
    asset_id: u64,
    digest: String,
    source: Source,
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

fn parse(bytes: &[u8], source: Source) -> Result<Release> {
    let data: Metadata =
        serde_json::from_slice(bytes).context("Invalid GitHub release metadata")?;
    let tag = data.tag_name;
    let version = tag.strip_prefix('v').unwrap_or(&tag);
    stable(version)?;
    ensure!(
        !data.draft
            && !data.prerelease
            && data.html_url == format!("https://github.com/{REPO}/releases/tag/{tag}"),
        "Expected an official stable VectorPanel release"
    );
    let name = format!("VectorPanel-{version}-windows-x64.zip");
    let mut matches = data.assets.into_iter().filter(|a| a.name == name);
    let asset = matches
        .next()
        .context("This release has no VectorPanel Windows x64 ZIP")?;
    ensure!(
        matches.next().is_none()
            && asset.state == "uploaded"
            && asset.id != 0
            && (1..=MAX_ZIP).contains(&asset.size)
            && asset.url
                == format!(
                    "https://api.github.com/repos/{REPO}/releases/assets/{}",
                    asset.id
                )
            && asset.browser_download_url
                == format!("https://github.com/{REPO}/releases/download/{tag}/{name}"),
        "Invalid or ambiguous VectorPanel package"
    );
    let digest = asset
        .digest
        .as_deref()
        .and_then(|s| s.strip_prefix("sha256:"))
        .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .context("GitHub did not provide a valid SHA-256 for this update")?;
    Ok(Release {
        version: version.to_owned(),
        size: asset.size,
        asset_id: asset.id,
        digest: digest.to_ascii_lowercase(),
        source,
    })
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
    if matches!(
        status,
        StatusCode::NOT_FOUND | StatusCode::FORBIDDEN | StatusCode::TOO_MANY_REQUESTS
    ) {
        return Ok(None);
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
    if let Some(body) = public(Request::Latest, MAX_METADATA, |_| {})? {
        return parse(&body, Source::Public).map(Some);
    }
    // GitHub also returns 404 when a repository is accessible but has no releases yet.
    let gh = gh_path();
    let error = if let Some(path) = &gh {
        match authenticated(path, Request::Latest, MAX_METADATA, |_| {}) {
            Ok(body) => return parse(&body, Source::GitHubCli).map(Some),
            Err(error) => error,
        }
    } else {
        anyhow::anyhow!(
            "Releases unavailable. For private updates, install GitHub CLI and sign in with access to soyjxck/VectorPanel."
        )
    };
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

fn verify(release: &Release, bytes: &[u8]) -> Result<()> {
    ensure!(
        bytes.len() as u64 == release.size,
        "Incomplete VectorPanel update"
    );
    ensure!(
        format!("{:x}", Sha256::digest(bytes)) == release.digest,
        "VectorPanel update failed SHA-256 verification"
    );
    Ok(())
}

fn fetch(release: &Release, progress: impl Fn(u64, u64)) -> Result<Vec<u8>> {
    ensure!(
        (1..=MAX_ZIP).contains(&release.size),
        "Invalid release size"
    );
    let request = Request::Package(release.asset_id);
    let emit = |done| progress(done, release.size);
    let bytes = match release.source {
        Source::Public => public(request, release.size, emit)?
            .context("GitHub package unavailable. Check for updates again.")?,
        Source::GitHubCli => authenticated(
            &gh_path().context("GitHub CLI is no longer installed")?,
            request,
            release.size,
            emit,
        )?,
    };
    verify(release, &bytes)?;
    progress(release.size, release.size);
    Ok(bytes)
}

pub fn download(release: &Release, progress: impl Fn(u64, u64)) -> Result<Vec<u8>> {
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
            }]
        })
    }
    fn release(value: Value) -> Result<Release> {
        parse(&serde_json::to_vec(&value)?, Source::Public)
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
        verify(&release, PACKAGE)?;
        let mut corrupt = PACKAGE.to_vec();
        corrupt[0] ^= 1;
        assert!(verify(&release, &corrupt).is_err());
        assert!(verify(&release, &PACKAGE[..PACKAGE.len() - 1]).is_err());
        assert!(read_bounded(PACKAGE, release.size - 1, |_| {}).is_err());
        assert_eq!(read_bounded(PACKAGE, release.size, |_| {})?, PACKAGE);
        Ok(())
    }

    #[test]
    #[ignore = "Fetches and verifies the current GitHub release in memory, without installing it"]
    fn verify_published_package() -> Result<()> {
        let release = latest()?.context("No published release yet")?;
        let bytes = fetch(&release, |_, _| {})?;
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
