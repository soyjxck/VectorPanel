//! NVIDIA's profile database includes applications that are not installed.
//! Keep those results separate from local executable discovery.
use super::{DRS, Session, check, nv};
use anyhow::{Result, ensure};
use std::ptr::null_mut;

#[derive(Debug, Clone)]
pub struct DriverProfile {
    pub name: String,
    pub executables: Vec<String>,
    pub custom: bool,
}

fn decode(value: &[u16]) -> String {
    let end = value.iter().position(|v| *v == 0).unwrap_or(value.len());
    String::from_utf16_lossy(&value[..end])
}

pub fn driver_profiles() -> Result<Vec<DriverProfile>> {
    let _guard = DRS
        .lock()
        .map_err(|_| anyhow::anyhow!("Driver profile access unavailable"))?;
    let session = Session::open()?;
    let global = session.global()?;
    let mut list = Vec::new();
    let mut batch = vec![nv::NVDRS_APPLICATION::default(); 8];
    for index in 0.. {
        let mut handle = null_mut();
        // SAFETY: profile handles stay inside this session. Each call is given
        // a versioned structure or an array with a matching element count.
        let code = unsafe { nv::NvAPI_DRS_EnumProfiles(session.0, index, &mut handle) };
        if code == nv::NVAPI_END_ENUMERATION {
            break;
        }
        check(code, "Listing NVIDIA profiles")?;
        if handle == global || handle.is_null() {
            continue;
        }
        let mut info = nv::NVDRS_PROFILE {
            version: nv::NVDRS_PROFILE_VER,
            ..Default::default()
        };
        check(
            unsafe { nv::NvAPI_DRS_GetProfileInfo(session.0, handle, &mut info) },
            "Reading profile details",
        )?;
        let name = decode(&info.profileName);
        if info.numOfApps == 0 || name.trim().is_empty() {
            continue;
        }
        let mut executables = Vec::new();
        let mut start = 0;
        while start < info.numOfApps {
            let mut n = (batch.len() as u32).min(info.numOfApps - start);
            for app in &mut batch {
                app.version = nv::NVDRS_APPLICATION_VER;
            }
            let rc = unsafe {
                nv::NvAPI_DRS_EnumApplications(session.0, handle, start, &mut n, batch.as_mut_ptr())
            };
            if rc == nv::NVAPI_END_ENUMERATION {
                break;
            }
            check(rc, "Reading NVIDIA profile applications")?;
            ensure!(
                n > 0 && n as usize <= batch.len(),
                "Invalid NVAPI application count"
            );
            for app in &batch[..n as usize] {
                let exe = decode(&app.appName);
                if !exe.is_empty() && !executables.contains(&exe) {
                    executables.push(exe);
                }
            }
            start += n;
        }
        if !executables.is_empty() {
            list.push(DriverProfile {
                name,
                executables,
                custom: info.isPredefined == 0,
            });
        }
    }
    list.sort_by_cached_key(|p| p.name.to_lowercase());
    Ok(list)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "reads installed NVIDIA driver profiles"]
    fn enumerate_and_resolve() -> Result<()> {
        let list = driver_profiles()?;
        println!(
            "{} profiles, {} executables",
            list.len(),
            list.iter().map(|p| p.executables.len()).sum::<usize>()
        );
        assert!(!list.is_empty());
        let profile = list
            .iter()
            .find(|p| {
                p.executables
                    .iter()
                    .any(|e| e.eq_ignore_ascii_case("chrome.exe"))
            })
            .unwrap_or(&list[0]);
        let by_name = super::super::named(&profile.name)?;
        assert!(by_name.named && by_name.exe.is_none());
        assert_eq!(by_name.profile, profile.name);
        assert_eq!(super::super::reload(&by_name)?, by_name);
        Ok(())
    }
}
