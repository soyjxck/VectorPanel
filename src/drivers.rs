//! Read-only NVIDIA website metadata. No GPU serials or local paths are sent.
//! Both endpoints back NVIDIA's web search and can change independently of NVAPI.
use std::{cmp::Ordering, io::Read, time::Duration};

use anyhow::{Context, Result, bail, ensure};
use chrono::NaiveDate;
use reqwest::{blocking::Client, redirect::Policy};
use serde_json::Value;
use windows_sys::Win32::System::{
    Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RRF_SUBKEY_WOW6464KEY, RegGetValueW},
    SystemInformation::{GetNativeSystemInfo, PROCESSOR_ARCHITECTURE_AMD64, SYSTEM_INFO},
};
use windows_sys::w;

const CATALOG: &str = "https://www.nvidia.com/Download/API/lookupValueSearch.aspx?TypeID=3";
const LOOKUP: &str =
    "https://gfwsl.geforce.com/services_toolkit/services/com/nvidia/services/AjaxDriverService.php";
const HISTORY_LIMIT: usize = 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Branch {
    GameReady,
    Studio,
}

#[derive(Debug, Clone)]
pub struct Release {
    pub gpu: String,
    pub version: String,
    pub date: String,
    pub url: String,
    pub details_url: Option<String>,
    pub size: String,
    pub branch: Branch,
}

impl Release {
    pub fn matches_file(&self, path: &std::path::Path) -> bool {
        crate::installer::valid_url(&self.url, &self.version)
            && crate::installer::filename(&self.url).is_ok_and(|name| {
                name.contains("-nsd-") == (self.branch == Branch::Studio)
                    && path.file_name().is_some_and(|n| n == name.as_str())
            })
    }
}

/// Compare the public NVIDIA driver numbers (e.g. 621.47).
pub fn compare(latest: &str, installed: &str) -> Option<Ordering> {
    fn parts(s: &str) -> Option<(u32, u32)> {
        let (major, minor) = s.trim().split_once('.')?;
        if !major
            .bytes()
            .chain(minor.bytes())
            .all(|c| c.is_ascii_digit())
        {
            return None;
        }
        Some((major.parse().ok()?, minor.parse().ok()?))
    }
    Some(parts(latest)?.cmp(&parts(installed)?))
}

fn windows_id() -> Result<u32> {
    let mut info = SYSTEM_INFO::default();
    // SAFETY: GetNativeSystemInfo populates the architecture union in this local buffer.
    let arch = unsafe {
        GetNativeSystemInfo(&mut info);
        info.Anonymous.Anonymous.wProcessorArchitecture
    };
    ensure!(
        arch == PROCESSOR_ARCHITECTURE_AMD64,
        "Only x64 drivers are supported"
    );

    // A non-manifested GetVersionEx can report an older Windows version.
    let mut buf = [0u16; 32];
    let mut bytes = std::mem::size_of_val(&buf) as u32;
    // SAFETY: the input strings are NUL-terminated, and bytes is the writable buffer size.
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion"),
            w!("CurrentBuildNumber"),
            RRF_RT_REG_SZ | RRF_SUBKEY_WOW6464KEY,
            std::ptr::null_mut(),
            buf.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    ensure!(
        status == 0,
        "Cannot determine Windows build (error {status})"
    );
    let build: u32 = String::from_utf16(&buf)?.trim_end_matches('\0').parse()?;
    match build {
        22000.. => Ok(135), // Windows 11
        10240.. => Ok(57),  // Windows 10 x64
        _ => bail!("Driver lookup requires Windows 10 or 11"),
    }
}

fn canonical(name: &str) -> String {
    let name = name
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase();
    name.strip_prefix("nvidia ").unwrap_or(&name).to_owned()
}

fn product_ids(xml: &str, gpu: &str) -> Result<(u32, u32)> {
    let catalog = roxmltree::Document::parse(xml).context("Invalid NVIDIA product catalog")?;
    let wanted = canonical(gpu);
    ensure!(
        wanted.starts_with("geforce "),
        "Driver lookup requires a GeForce GPU"
    );
    let mut matches = catalog.descendants().filter(|item| {
        item.has_tag_name("LookupValue")
            && item
                .children()
                .find(|n| n.has_tag_name("Name"))
                .and_then(|n| n.text())
                .is_some_and(|name| canonical(name) == wanted)
    });
    let item = matches
        .next()
        .with_context(|| format!("No exact NVIDIA product match for {gpu}"))?;
    // Several older cards share their name across desktop and notebook variants.
    ensure!(
        matches.next().is_none(),
        "Multiple products named {gpu}. Select the exact model on NVIDIA's website."
    );
    let series = item
        .attribute("ParentID")
        .context("Missing NVIDIA series ID")?
        .parse()?;
    let product = item
        .children()
        .find(|n| n.has_tag_name("Value"))
        .and_then(|n| n.text())
        .context("Missing NVIDIA product ID")?
        .parse()?;
    Ok((series, product))
}

fn metadata(client: &Client, url: &str) -> Result<String> {
    const LIMIT: u64 = 2 * 1024 * 1024;
    let response = client.get(url).send()?.error_for_status()?;
    ensure!(
        response.status().is_success(),
        "Unexpected response from NVIDIA"
    );
    let mut body = String::new();
    response.take(LIMIT + 1).read_to_string(&mut body)?;
    ensure!(
        body.len() as u64 <= LIMIT,
        "NVIDIA metadata exceeds size limit"
    );
    Ok(body)
}

/// Recent compatible releases, newest first. Run on a worker thread.
pub fn check(gpu_name: &str, branch: Branch) -> Result<Vec<Release>> {
    let os = windows_id()?;
    let client = Client::builder()
        .user_agent(concat!("VectorPanel/", env!("CARGO_PKG_VERSION")))
        .https_only(true)
        .redirect(Policy::none())
        .connect_timeout(Duration::from_secs(8))
        .timeout(Duration::from_secs(20))
        .build()?;
    let xml = metadata(&client, CATALOG).context("Could not fetch NVIDIA's GPU list")?;
    let (series, product) = product_ids(&xml, gpu_name)?;
    let studio = u8::from(branch == Branch::Studio);
    let url = format!(
        "{LOOKUP}?func=DriverManualLookup&psid={series}&pfid={product}&osID={os}\
         &languageCode=1033&upCRD={studio}&dch=1&qnf=0&numberOfResults={HISTORY_LIMIT}"
    );
    let raw = metadata(&client, &url).context("Could not reach NVIDIA's driver service")?;
    let data: Value = serde_json::from_str(&raw).context("Invalid NVIDIA driver response")?;
    parse_releases(&data, gpu_name, branch, os)
}

fn parse_releases(data: &Value, gpu: &str, branch: Branch, os: u32) -> Result<Vec<Release>> {
    // Top-level Success is the result count. Each entry has its own success flag.
    let entries = data["IDS"].as_array().context("Missing NVIDIA releases")?;
    ensure!(
        !entries.is_empty()
            && entries.len() <= HISTORY_LIMIT
            && data["Success"].as_str().and_then(|s| s.parse().ok()) == Some(entries.len()),
        "NVIDIA returned no matching release for {gpu}"
    );
    let mut releases = Vec::new();
    let mut first_error = None;
    for entry in entries {
        match parse_release(&entry["downloadInfo"], gpu, branch, os) {
            Ok(release) => releases.push(release),
            Err(error) => {
                first_error.get_or_insert(error);
            }
        }
    }
    if releases.is_empty()
        && let Some(error) = first_error
    {
        return Err(error);
    }
    // Only versions validated against the installer filename reach this point.
    releases.sort_by(|a, b| compare(&b.version, &a.version).unwrap());
    releases.dedup_by(|a, b| compare(&a.version, &b.version) == Some(Ordering::Equal));
    Ok(releases)
}

fn parse_release(info: &Value, gpu: &str, branch: Branch, os: u32) -> Result<Release> {
    ensure!(
        info["Success"] == "1",
        "NVIDIA returned no matching release for {gpu}"
    );
    // NVIDIA currently reports IsWHQL=0 even on signed, stable Studio packages.
    let studio = branch == Branch::Studio;
    ensure!(
        info["IsCRD"] == if studio { "1" } else { "0" }
            && info["Name"]
                == if studio {
                    "NVIDIA%20Studio%20Driver"
                } else {
                    "GeForce%20Game%20Ready%20Driver"
                }
            && info["IsBeta"] == "0"
            && info["IsFeaturePreview"] == "0"
            && info["IsActive"] == "1"
            && info["IsDC"] == "1"
            && info["Is64Bit"] == "1",
        "No stable driver for this branch. Check NVIDIA's driver page for other options."
    );
    let os_name = if os == 135 {
        "Windows%2011"
    } else {
        "Windows%2010%2064-bit"
    };
    ensure!(
        info["OSList"]
            .as_array()
            .is_some_and(|list| list.iter().any(|o| o["OSName"] == os_name)),
        "NVIDIA's package does not list this Windows version"
    );

    // The service sometimes substitutes a different product or branch. Verify
    // actual package coverage as well as matching the search request.
    let wanted = canonical(gpu);
    let series = info["series"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|s| {
            s["products"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|p| p["productName"].as_str())
                .any(|name| canonical(&name.replace("%20", " ")) == wanted)
        })
        .with_context(|| format!("NVIDIA's package does not list {gpu}"))?;
    let notebook = wanted.ends_with(" laptop gpu")
        || series["seriesname"]
            .as_str()
            .is_some_and(|name| name.contains("(Notebooks)"));
    let version = info["Version"].as_str().context("Missing NVIDIA version")?;
    let url = info["DownloadURL"]
        .as_str()
        .context("Missing NVIDIA download URL")?;
    let filename = crate::installer::filename(url)?;
    ensure!(
        crate::installer::valid_url(url, version) && filename.contains("-nsd-") == studio,
        "Unexpected NVIDIA installer URL or driver branch"
    );
    let target = if os == 135 { "-win11-" } else { "-win10-" };
    ensure!(
        filename.contains("-notebook-") == notebook && filename.contains(target),
        "NVIDIA's installer does not match the GPU type or Windows version"
    );
    let details_url = info["ID"]
        .as_str()
        .and_then(|s| s.parse::<u32>().ok())
        .map(|id| format!("https://www.nvidia.com/en-us/drivers/details/{id}/"));
    let date = info["ReleaseDateTime"]
        .as_str()
        .and_then(|s| NaiveDate::parse_from_str(s, "%a %b %d, %Y").ok())
        .map(|date| date.format("%-d %b %Y").to_string())
        .unwrap_or_else(|| "Unknown".into());
    Ok(Release {
        gpu: gpu.to_owned(),
        version: version.into(),
        date,
        url: url.into(),
        details_url,
        size: info["DownloadURLFileSize"]
            .as_str()
            .unwrap_or("Unknown")
            .into(),
        branch,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const GPU: &str = "NVIDIA GeForce RTX 4090";
    const CATALOG_XML: &str = r#"<LookupValueSearch><LookupValues>
        <LookupValue ParentID="127"><Name>NVIDIA GeForce RTX 4090 D</Name><Value>1036</Value></LookupValue>
        <LookupValue ParentID="127"><Name>NVIDIA GeForce RTX 4090</Name><Value>995</Value></LookupValue>
        <LookupValue ParentID="129"><Name>GeForce RTX 4090 Laptop GPU</Name><Value>1004</Value></LookupValue>
        <LookupValue ParentID="107"><Name>GeForce RTX 2080</Name><Value>879</Value></LookupValue>
        <LookupValue ParentID="111"><Name>GeForce RTX 2080</Name><Value>890</Value></LookupValue>
    </LookupValues></LookupValueSearch>"#;

    #[test]
    fn exact_catalog_match_requires_an_unambiguous_model() {
        assert_eq!(
            product_ids(CATALOG_XML, "  geforce   RTX 4090 ").unwrap(),
            (127, 995)
        );
        assert_eq!(
            product_ids(CATALOG_XML, "NVIDIA GeForce RTX 4090 Laptop GPU").unwrap(),
            (129, 1004)
        );
        assert!(product_ids(CATALOG_XML, "GeForce RTX 4090 Ti").is_err());
        assert!(product_ids(CATALOG_XML, "GeForce RTX 2080").is_err());
        assert!(product_ids("bad XML", GPU).is_err());
    }

    #[test]
    fn public_versions_compared_numerically() {
        assert_eq!(compare("1000.01", "999.99"), Some(Ordering::Greater));
        assert_eq!(compare("621.47", "621.47"), Some(Ordering::Equal));
        assert_eq!(compare("621.09", "621.10"), Some(Ordering::Less));
        for bad in ["", "621.", ".47", "unknown", "32.0.15.7742", "+621.47"] {
            assert_eq!(compare("621.47", bad), None);
        }
    }

    fn example() -> Value {
        json!({"Success":"1", "IDS":[{"downloadInfo":{
            "Success":"1", "ID":"288950", "Name":"GeForce%20Game%20Ready%20Driver",
            "Version":"621.47", "ReleaseDateTime":"Tue Dec 01, 2026", "DownloadURLFileSize":"1.04 GB",
            "DownloadURL":"https://us.download.nvidia.com/Windows/621.47/621.47-desktop-win10-win11-64bit-international-dch-whql.exe",
            "IsCRD":"0", "IsBeta":"0", "IsFeaturePreview":"0", "IsActive":"1", "IsDC":"1", "Is64Bit":"1",
            "OSList":[{"OSName":"Windows%2011"}],
            "series":[{"products":[{"productName":"NVIDIA%20GeForce%20RTX%204090"}]}]
        }}]})
    }

    #[test]
    fn only_matching_official_package_is_accepted() {
        let data = example();
        let releases = parse_releases(&data, GPU, Branch::GameReady, 135).unwrap();
        assert_eq!(releases.len(), 1);
        let result = &releases[0];
        assert_eq!(result.date, "1 Dec 2026");
        assert_eq!(
            result.details_url.as_deref(),
            Some("https://www.nvidia.com/en-us/drivers/details/288950/")
        );
        assert!(parse_releases(&data, GPU, Branch::Studio, 135).is_err());
        assert!(parse_releases(&data, GPU, Branch::GameReady, 57).is_err());
        assert!(parse_releases(&data, "GeForce RTX 4090 D", Branch::GameReady, 135).is_err());
        assert!(parse_releases(&Value::Null, GPU, Branch::GameReady, 135).is_err());
        for (key, value) in [
            ("Success", "0"),
            ("IsBeta", "1"),
            ("IsFeaturePreview", "1"),
            ("IsActive", "0"),
            ("Version", "999.99"),
            ("DownloadURL", "https://example.org/setup.exe"),
        ] {
            let mut invalid = example();
            invalid["IDS"][0]["downloadInfo"][key] = json!(value);
            assert!(
                parse_releases(&invalid, GPU, Branch::GameReady, 135).is_err(),
                "{key}"
            );
        }
    }

    #[test]
    fn history_validates_every_row_before_sorting_and_deduplicating() {
        let entry = |version: &str| {
            let mut row = example()["IDS"][0].clone();
            let info = &mut row["downloadInfo"];
            info["Version"] = json!(version);
            info["DownloadURL"] = json!(
                info["DownloadURL"]
                    .as_str()
                    .unwrap()
                    .replace("621.47", version)
            );
            row
        };
        let mut rows = vec![
            entry("621.09"),
            entry("621.10"),
            entry("621.09"),
            entry("1000.01"),
        ];
        for (key, value) in [
            ("series", json!([])),
            ("IsCRD", json!("1")),
            ("OSList", json!([])),
            ("Version", json!("629.00")),
            ("IsActive", json!("0")),
            ("Success", json!("0")),
        ] {
            let mut invalid = entry("622.99");
            invalid["downloadInfo"][key] = value;
            rows.insert(0, invalid);
        }
        let mut data = json!({"Success": rows.len().to_string(), "IDS": rows});
        let releases = parse_releases(&data, GPU, Branch::GameReady, 135).unwrap();
        assert_eq!(
            releases
                .iter()
                .map(|r| r.version.as_str())
                .collect::<Vec<_>>(),
            ["1000.01", "621.10", "621.09"]
        );
        data["Success"] = json!("0");
        assert!(parse_releases(&data, GPU, Branch::GameReady, 135).is_err());
        assert!(
            parse_releases(
                &json!({"Success":"0","IDS":[]}),
                GPU,
                Branch::GameReady,
                135
            )
            .is_err()
        );
    }

    #[test]
    fn package_filename_must_match_model_and_branch() {
        let mut data = example();
        let name = "NVIDIA GeForce RTX 4090 Laptop GPU";
        data["IDS"][0]["downloadInfo"]["series"][0]["products"][0]["productName"] = json!(name);
        assert!(parse_releases(&data, name, Branch::GameReady, 135).is_err());
        let info = &mut data["IDS"][0]["downloadInfo"];
        info["Name"] = json!("NVIDIA%20Studio%20Driver");
        info["IsCRD"] = json!("1");
        let url = info["DownloadURL"]
            .as_str()
            .unwrap()
            .replace("desktop", "notebook");
        info["DownloadURL"] = json!(url);
        assert!(parse_releases(&data, name, Branch::Studio, 135).is_err());
        data["IDS"][0]["downloadInfo"]["DownloadURL"] = json!(url.replace("-dch-", "-nsd-dch-"));
        assert!(parse_releases(&data, name, Branch::Studio, 135).is_ok());
    }

    #[test]
    #[ignore = "live NVIDIA metadata only, requires internet access"]
    fn live_driver_metadata() -> Result<()> {
        for (name, branch) in [
            (GPU, Branch::GameReady),
            (GPU, Branch::Studio),
            ("NVIDIA GeForce RTX 4090 Laptop GPU", Branch::GameReady),
        ] {
            let releases = check(name, branch)?;
            assert!(!releases.is_empty());
            for release in &releases {
                assert_eq!(release.gpu, name);
                assert_eq!(release.branch, branch);
                assert!(compare(&release.version, "0.00").is_some());
                assert!(release.details_url.is_some());
            }
            assert!(
                releases
                    .windows(2)
                    .all(|pair| compare(&pair[0].version, &pair[1].version)
                        == Some(Ordering::Greater))
            );
            println!("{name} {branch:?} returned {} releases", releases.len());
        }
        Ok(())
    }
}
