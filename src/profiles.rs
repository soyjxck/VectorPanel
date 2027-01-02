//! Driver profile editor with a curated set of reversible NVAPI DWORD settings.
//! Each operation owns one short-lived Driver Settings (DRS) session.
//! No changes are committed until the entire batch passes validation.

use anyhow::{Context, Result, bail, ensure};
use nvidia_profile_sys as nv;
use serde::{Deserialize, Serialize};
use std::{path::Path, ptr::null_mut, sync::Mutex};
use windows_sys::Win32::Storage::FileSystem::GetBinaryTypeW;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snapshot {
    /// For profiles opened directly from NVIDIA's database. Old backups
    /// identify the target by executable (or the global profile) instead.
    #[serde(default)]
    pub named: bool,
    pub exe: Option<String>,
    pub profile: String,
    pub settings: Vec<Setting>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Setting {
    pub id: u32,
    /// Effective value, including any inherited global or NVIDIA preset value.
    pub value: u32,
    /// A user value on this specific profile, never a built-in or inherited one.
    pub overridden: bool,
    /// The driver advertises this setting but has no explicit or inherited
    /// value. The UI starting point is never saved until a user chooses it.
    #[serde(default)]
    pub implicit: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Change {
    pub id: u32,
    /// None removes this single user override, preserving NVIDIA's preset.
    pub value: Option<u32>,
}

mod dlss;
mod extended;
mod graphics;
mod index;
pub use dlss::mode_for;
pub use index::{DriverProfile, driver_profiles};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Group {
    Performance,
    Quality,
    Display,
    Advanced,
    Dlss,
    Dsr,
}

#[derive(Clone, Copy)]
pub struct Spec {
    pub group: Group,
    pub global_only: bool,
    pub program_only: bool,
    pub min_rtx: u32,
    pub numeric: Option<(u32, u32, &'static str)>,
    pub extended: bool,
    pub default: Option<u32>,
    pub hidden: bool,
    /// Older driver branches lack it, and the settings linked to it still work.
    pub optional: bool,
    pub id: u32,
    pub name: &'static str,
    pub description: &'static str,
    pub choices: &'static [(u32, &'static str)],
}

// Match NVIDIA Control Panel's UI range, within NVAPI's 10-bit FPS field.
pub const FPS_MIN: u32 = 20;
pub const FPS_MAX: u32 = 1000;

impl Spec {
    const fn new(
        id: u32,
        group: Group,
        name: &'static str,
        description: &'static str,
        choices: &'static [(u32, &'static str)],
    ) -> Self {
        Self {
            id,
            group,
            name,
            description,
            choices,
            numeric: None,
            global_only: false,
            program_only: false,
            min_rtx: 0,
            extended: false,
            default: None,
            hidden: false,
            optional: false,
        }
    }
    const fn range(mut self, min: u32, max: u32, unit: &'static str) -> Self {
        self.numeric = Some((min, max, unit));
        self
    }
    const fn global(mut self) -> Self {
        self.global_only = true;
        self
    }
    const fn program(mut self) -> Self {
        self.program_only = true;
        self
    }
    const fn since(mut self, series: u32) -> Self {
        self.min_rtx = series;
        self
    }
    const fn extended(mut self) -> Self {
        self.extended = true;
        self
    }
    const fn fallback(mut self, default: u32) -> Self {
        self.extended = true;
        self.default = Some(default);
        self
    }
    const fn internal(mut self) -> Self {
        self.hidden = true;
        self
    }
    const fn optional(mut self) -> Self {
        self.optional = true;
        self
    }
    pub fn allows(&self, value: u32) -> bool {
        self.choices.iter().any(|&(v, _)| v == value)
            || self
                .numeric
                .is_some_and(|(min, max, _)| (min..=max).contains(&value))
    }
    fn available(&self, global: bool) -> bool {
        (!global || !self.program_only)
            && (global || !self.global_only)
            && (self.min_rtx == 0 || crate::hardware::rtx_series() >= self.min_rtx)
    }
}

pub static SPECS: std::sync::LazyLock<Vec<Spec>> =
    std::sync::LazyLock::new(|| [BASIC, graphics::SPECS, dlss::SPECS].concat());

pub fn related(id: u32, value: u32) -> Vec<(u32, u32)> {
    if spec(id).is_some_and(|s| s.group == Group::Dlss) {
        dlss::related(id, value)
    } else {
        graphics::related(id, value)
    }
}

pub fn spec(id: u32) -> Option<&'static Spec> {
    SPECS.iter().find(|s| s.id == id)
}

// IDs and enums come from NVIDIA's NvApiDriverSettings.h via nvidia-profile-sys.
// Keep selector and level independent so backups preserve both overrides exactly.
const BASIC: &[Spec] = &[
    Spec::new(
        nv::FRL_FPS_ID as u32,
        Group::Performance,
        "Max frame rate",
        "Limit how many frames the GPU renders each second.",
        &[(0, "Off")],
    )
    .range(FPS_MIN, FPS_MAX, "FPS"),
    Spec::new(
        nv::VSYNCMODE_ID as u32,
        Group::Performance,
        "Vertical sync",
        "Synchronise frames with your display to reduce tearing.",
        &[
            (nv::VSYNCMODE_PASSIVE as u32, "Application controlled"),
            (nv::VSYNCMODE_FORCEOFF as u32, "Off"),
            (nv::VSYNCMODE_FORCEON as u32, "On"),
            (nv::VSYNCMODE_VIRTUAL as u32, "Fast"),
            (nv::VSYNCMODE_FLIPINTERVAL2 as u32, "Half refresh rate"),
            (nv::VSYNCMODE_FLIPINTERVAL3 as u32, "One third refresh rate"),
            (nv::VSYNCMODE_FLIPINTERVAL4 as u32, "Quarter refresh rate"),
        ],
    ),
    Spec::new(
        nv::PREFERRED_PSTATE_ID as u32,
        Group::Performance,
        "Power management",
        "Balance power use against sustained GPU clock speeds.",
        &[
            (nv::PREFERRED_PSTATE_OPTIMAL_POWER as u32, "Normal"),
            (nv::PREFERRED_PSTATE_ADAPTIVE as u32, "Adaptive"),
            (
                nv::PREFERRED_PSTATE_PREFER_MAX as u32,
                "Prefer maximum performance",
            ),
            (
                nv::PREFERRED_PSTATE_DRIVER_CONTROLLED as u32,
                "Driver controlled",
            ),
        ],
    ),
    Spec::new(
        nv::REFRESH_RATE_OVERRIDE_ID as u32,
        Group::Display,
        "Preferred refresh rate",
        "Choose the refresh rate for supported fullscreen games.",
        &[
            (
                nv::REFRESH_RATE_OVERRIDE_APPLICATION_CONTROLLED as u32,
                "Application controlled",
            ),
            (
                nv::REFRESH_RATE_OVERRIDE_HIGHEST_AVAILABLE as u32,
                "Highest available",
            ),
        ],
    ),
    Spec::new(
        nv::VRR_APP_OVERRIDE_ID as u32,
        Group::Display,
        "G-SYNC policy",
        "Allow variable refresh when G-SYNC is enabled for the display.",
        &[
            (nv::VRR_APP_OVERRIDE_ALLOW as u32, "Allow"),
            (nv::VRR_APP_OVERRIDE_FORCE_OFF as u32, "Force off"),
            (nv::VRR_APP_OVERRIDE_FIXED_REFRESH as u32, "Fixed refresh"),
        ],
    ),
    Spec::new(
        nv::QUALITY_ENHANCEMENTS_ID as u32,
        Group::Quality,
        "Texture filtering quality",
        "Balance texture detail and performance in Direct3D games.",
        &[
            (nv::QUALITY_ENHANCEMENTS_HIGHQUALITY as u32, "High quality"),
            (nv::QUALITY_ENHANCEMENTS_QUALITY as u32, "Quality"),
            (nv::QUALITY_ENHANCEMENTS_PERFORMANCE as u32, "Performance"),
            (
                nv::QUALITY_ENHANCEMENTS_HIGHPERFORMANCE as u32,
                "High performance",
            ),
        ],
    ),
    Spec::new(
        nv::ANISO_MODE_SELECTOR_ID as u32,
        Group::Quality,
        "Anisotropic filtering",
        "Select Override to use the filtering level below.",
        &[
            (nv::ANISO_MODE_SELECTOR_APP as u32, "Application controlled"),
            (nv::ANISO_MODE_SELECTOR_USER as u32, "Override"),
        ],
    ),
    Spec::new(
        nv::ANISO_MODE_LEVEL_ID as u32,
        Group::Quality,
        "Anisotropic level",
        "Sharpen angled surfaces when filtering is set to Override.",
        &[(1, "Off"), (2, "2x"), (4, "4x"), (8, "8x"), (16, "16x")],
    ),
    Spec::new(
        nv::PS_TEXFILTER_NO_NEG_LODBIAS_ID as u32,
        Group::Quality,
        "Negative LOD bias",
        "Clamping can reduce shimmering on distant textures.",
        &[(0, "Allow"), (1, "Clamp")],
    ),
    Spec::new(
        nv::PS_TEXFILTER_ANISO_OPTS2_ID as u32,
        Group::Quality,
        "Anisotropic sample optimisation",
        "Allow fewer texture samples to improve performance.",
        &[(0, "Off"), (1, "On")],
    ),
    Spec::new(
        nv::FXAA_ENABLE_ID as u32,
        Group::Quality,
        "Antialiasing - FXAA",
        "Smooth jagged edges at the cost of some sharpness.",
        &[(0, "Off"), (1, "On")],
    ),
    Spec::new(
        nv::OGL_THREAD_CONTROL_ID as u32,
        Group::Advanced,
        "Threaded optimisation",
        "Let the OpenGL driver use multiple CPU threads.",
        &[
            (nv::OGL_THREAD_CONTROL_DEFAULT as u32, "Auto"),
            (nv::OGL_THREAD_CONTROL_ENABLE as u32, "On"),
            (nv::OGL_THREAD_CONTROL_DISABLE as u32, "Off"),
        ],
    ),
    Spec::new(
        nv::OGL_TRIPLE_BUFFER_ID as u32,
        Group::Advanced,
        "Triple buffering",
        "Use a third buffer for OpenGL applications with V-Sync.",
        &[(0, "Off"), (1, "On")],
    ),
];

fn wide(text: &str) -> Result<nv::NvAPI_UnicodeString> {
    let mut buf = [0; 2048];
    ensure!(
        !text.contains('\0') && text.encode_utf16().count() < buf.len(),
        "Invalid or overly long NVAPI name"
    );
    for (slot, unit) in buf.iter_mut().zip(text.encode_utf16()) {
        *slot = unit;
    }
    Ok(buf)
}

pub(crate) fn program_name(exe: &str) -> Result<&str> {
    let path = Path::new(exe);
    ensure!(
        !exe.contains('\0')
            && path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("exe")),
        "Choose a Windows .exe file"
    );
    path.file_name()
        .and_then(|s| s.to_str())
        .context("Invalid executable name")
}

/// Name for a new profile. Another executable with the same file name can own
/// the plain one. The suffix depends only on the path, so an earlier backup
/// still matches once the profile exists.
fn new_profile_name(exe: &str, taken: impl FnOnce(&str) -> bool) -> Result<String> {
    use sha2::{Digest, Sha256};
    let name = format!("VectorPanel - {}", program_name(exe)?);
    if !taken(&name) {
        return Ok(name);
    }
    let path = crate::running::key(exe).unwrap_or_else(|| exe.to_lowercase());
    let hash = format!("{:x}", Sha256::digest(path));
    Ok(format!("{name} ({})", &hash[..8]))
}

fn validate_executable(exe: &str) -> Result<nv::NvAPI_UnicodeString> {
    program_name(exe)?;
    let path = Path::new(exe);
    ensure!(
        path.is_absolute() && path.is_file(),
        "Select the installed .exe file before creating a new profile"
    );
    let name = wide(exe)?;
    let mut kind = 0;
    // SAFETY: name is NUL terminated and kind is a writable DWORD. No code is run.
    ensure!(
        unsafe { GetBinaryTypeW(name.as_ptr(), &mut kind) } != 0,
        "Windows could not verify the selected executable"
    );
    Ok(name)
}

fn check(status: nv::NvAPI_Status, operation: &str) -> Result<()> {
    match status {
        nv::NVAPI_OK => return Ok(()),
        nv::NVAPI_INVALID_USER_PRIVILEGE | nv::NVAPI_ACCESS_DENIED => {
            bail!(
                "{operation} requires additional permissions. Run VectorPanel as administrator and retry."
            )
        }
        nv::NVAPI_LIBRARY_NOT_FOUND | nv::NVAPI_NVIDIA_DEVICE_NOT_FOUND => {
            bail!("NVIDIA driver unavailable. Install the NVIDIA graphics driver first.")
        }
        _ => (),
    }
    let mut message: nv::NvAPI_ShortString = [0; 64];
    // SAFETY: the SDK requires a 64-byte output buffer.
    unsafe { nv::NvAPI_GetErrorMessage(status, message.as_mut_ptr()) };
    let bytes = message.map(|b| b as u8);
    let end = bytes.iter().position(|&c| c == 0).unwrap_or(bytes.len());
    bail!(
        "{operation} failed (NVAPI {status}) {}",
        String::from_utf8_lossy(&bytes[..end])
    )
}

type Profile = nv::NvDRSProfileHandle;
struct Session(nv::NvDRSSessionHandle);

impl Drop for Session {
    fn drop(&mut self) {
        // SAFETY: only open() constructs a session. Never save on drop.
        unsafe {
            if !self.0.is_null() {
                nv::NvAPI_DRS_DestroySession(self.0);
            }
            nv::NvAPI_Unload();
        }
    }
}

impl Session {
    fn open() -> Result<Self> {
        // SAFETY: every successful Initialize is balanced by Drop, including on
        // CreateSession/LoadSettings failure. DRS receives writable out pointers.
        unsafe {
            check(nv::NvAPI_Initialize(), "Initialising NVAPI")?;
            let mut session = Self(null_mut());
            check(
                nv::NvAPI_DRS_CreateSession(&mut session.0),
                "Opening driver profiles",
            )?;
            check(
                nv::NvAPI_DRS_LoadSettings(session.0),
                "Loading driver profiles",
            )?;
            Ok(session)
        }
    }

    fn global(&self) -> Result<Profile> {
        let mut handle = null_mut();
        // SAFETY: self owns the loaded session and handle is an output.
        check(
            unsafe { nv::NvAPI_DRS_GetCurrentGlobalProfile(self.0, &mut handle) },
            "Finding the global profile",
        )?;
        Ok(handle)
    }

    fn find(&self, exe: &str) -> Result<Option<Profile>> {
        let mut handle = null_mut();
        let mut app = nv::NVDRS_APPLICATION {
            version: nv::NVDRS_APPLICATION_VER,
            ..Default::default()
        };
        let mut path = wide(exe)?;
        // SAFETY: the full UTF-16 name and both output buffers live through this call.
        let status = unsafe {
            nv::NvAPI_DRS_FindApplicationByName(self.0, path.as_mut_ptr(), &mut handle, &mut app)
        };
        if status == nv::NVAPI_EXECUTABLE_NOT_FOUND {
            return Ok(None);
        }
        check(status, "Looking up the application profile")?;
        Ok(Some(handle))
    }

    fn has_profile(&self, name: &str) -> bool {
        let mut handle = null_mut();
        wide(name).is_ok_and(|mut text| {
            // SAFETY: the name and output pointer live through this call.
            unsafe {
                nv::NvAPI_DRS_FindProfileByName(self.0, text.as_mut_ptr(), &mut handle)
                    == nv::NVAPI_OK
            }
        })
    }

    fn profile_name(&self, handle: Profile) -> Result<String> {
        let mut info = nv::NVDRS_PROFILE {
            version: nv::NVDRS_PROFILE_VER,
            ..Default::default()
        };
        // SAFETY: handle comes from this session, info is a versioned output.
        check(
            unsafe { nv::NvAPI_DRS_GetProfileInfo(self.0, handle, &mut info) },
            "Reading profile information",
        )?;
        let units = info
            .profileName
            .split(|c| *c == 0)
            .next()
            .unwrap_or_default();
        Ok(String::from_utf16_lossy(units))
    }

    fn create(&self, exe: &str, name: &str) -> Result<Profile> {
        let mut profile = nv::NVDRS_PROFILE {
            version: nv::NVDRS_PROFILE_VER,
            profileName: wide(name)?,
            ..Default::default()
        };
        let mut app = nv::NVDRS_APPLICATION {
            version: nv::NVDRS_APPLICATION_VER,
            appName: validate_executable(exe)?,
            ..Default::default()
        };
        let mut handle = null_mut();
        // SAFETY: structs own their inline UTF-16 buffers. CreateApplication
        // only receives the new handle after CreateProfile succeeds.
        unsafe {
            check(
                nv::NvAPI_DRS_CreateProfile(self.0, &mut profile, &mut handle),
                "Creating a driver profile",
            )?;
            check(
                nv::NvAPI_DRS_CreateApplication(self.0, handle, &mut app),
                "Adding the executable to the profile",
            )?;
        }
        Ok(handle)
    }

    fn setting(&self, handle: Profile, spec: &Spec) -> Result<Setting> {
        let mut raw = nv::NVDRS_SETTING {
            version: nv::NVDRS_SETTING_VER,
            ..Default::default()
        };
        // SAFETY: the handle belongs to the session. The setting is a versioned
        // output buffer. Only access the union after checking its type.
        let status = unsafe { extended::get(self.0, handle, spec.id, &mut raw) };
        if status == nv::NVAPI_SETTING_NOT_FOUND {
            // DRS reports a missing value for most unmodified settings. Ask the
            // installed driver for its default instead of assuming zero.
            return Ok(Setting {
                id: spec.id,
                value: if spec.extended {
                    spec.default.unwrap_or_default()
                } else {
                    self.default_value(spec)?
                },
                implicit: spec.extended,
                overridden: false,
            });
        }
        check(status, spec.name)?;
        ensure!(
            raw.settingType == nv::NVDRS_DWORD_TYPE,
            "Unexpected type for {}",
            spec.name
        );
        Ok(Setting {
            id: spec.id,
            value: unsafe { raw.__bindgen_anon_2.u32CurrentValue },
            implicit: false,
            overridden: raw.settingLocation == nv::NVDRS_CURRENT_PROFILE_LOCATION
                && raw.isCurrentPredefined == 0,
        })
    }

    fn default_value(&self, spec: &Spec) -> Result<u32> {
        type Values = nv::NVDRS_SETTING_VALUES;
        // SAFETY: this 400 KiB C structure contains only plain numeric fields
        // and unions, all valid when zeroed. Keep it off the UI thread's stack.
        let mut values = unsafe { Box::<Values>::new_zeroed().assume_init() };
        // NVDRS_SETTING_VALUES_VER in nvapi.h = MAKE_NVAPI_VERSION(..., 1).
        values.version = size_of::<Values>() as u32 | (1 << 16);
        let mut count = values.settingValues.len() as u32;
        // SAFETY: count reflects the actual output array capacity.
        let status =
            unsafe { nv::NvAPI_DRS_EnumAvailableSettingValues(spec.id, &mut count, &mut *values) };
        check(status, spec.name)?;
        ensure!(
            values.settingType == nv::NVDRS_DWORD_TYPE,
            "No numeric default available for {}",
            spec.name
        );
        // SAFETY: DRS returned a DWORD value.
        Ok(unsafe { values.__bindgen_anon_1.u32DefaultValue })
    }

    /// A missing application profile is previewed using the global values.
    /// Keep its handle absent so an application edit can never target global.
    fn snapshot(&self, exe: Option<&str>) -> Result<(Snapshot, Option<Profile>)> {
        self.resolve(exe, None)
    }
    fn resolve(
        &self,
        exe: Option<&str>,
        name: Option<&str>,
    ) -> Result<(Snapshot, Option<Profile>)> {
        let global = self.global()?;
        let (target, profile) = if let Some(name) = name {
            ensure!(exe.is_none() && !name.is_empty(), "Invalid named profile");
            let mut handle = null_mut();
            let mut text = wide(name)?;
            // SAFETY: DRS owns the profile, the name and output pointer live through this call.
            check(
                unsafe { nv::NvAPI_DRS_FindProfileByName(self.0, text.as_mut_ptr(), &mut handle) },
                "Opening named profile",
            )?;
            ensure!(
                handle != global && !handle.is_null(),
                "Use Global to edit the global profile."
            );
            (Some(handle), self.profile_name(handle)?)
        } else {
            match exe {
                None => (Some(global), self.profile_name(global)?),
                Some(path) => {
                    program_name(path)?;
                    match self.find(path)? {
                        Some(handle) => {
                            ensure!(handle != global, "Executable mapped to the global profile");
                            (Some(handle), self.profile_name(handle)?)
                        }
                        None => (None, new_profile_name(path, |name| self.has_profile(name))?),
                    }
                }
            }
        };
        let mut settings = Vec::with_capacity(SPECS.len());
        for spec in SPECS
            .iter()
            .filter(|s| s.available(name.is_none() && exe.is_none()))
        {
            // Older branches do not expose every setting. Omit them instead
            // of inventing values or making the whole profile inaccessible.
            let mut value = match self.setting(target.unwrap_or(global), spec) {
                Ok(v) => v,
                Err(e) if BASIC.iter().any(|s| s.id == spec.id) => return Err(e),
                Err(_) => continue,
            };
            value.overridden &= target.is_some();
            settings.push(value);
        }
        Ok((
            Snapshot {
                named: name.is_some(),
                exe: exe.map(str::to_owned),
                profile,
                settings,
            },
            target,
        ))
    }

    fn stage(&self, handle: Profile, change: &Change) -> Result<()> {
        let mut raw = nv::NVDRS_SETTING {
            version: nv::NVDRS_SETTING_VER,
            settingId: change.id,
            settingType: nv::NVDRS_DWORD_TYPE,
            ..Default::default()
        };
        let spec = spec(change.id).context("Unknown setting")?;
        // SAFETY: change was validated against our allowlist and fresh snapshot.
        // All operations target a single local override in the same DRS session.
        unsafe {
            if let Some(value) = change.value {
                raw.__bindgen_anon_2.u32CurrentValue = value;
                check(extended::set(self.0, handle, &mut raw), spec.name)
                    .context("Writing the new value")?;
            } else {
                check(
                    extended::get(self.0, handle, change.id, &mut raw),
                    spec.name,
                )?;
                ensure!(
                    raw.settingLocation == nv::NVDRS_CURRENT_PROFILE_LOCATION
                        && raw.isCurrentPredefined == 0,
                    "{} is no longer overridden. Reload the profile.",
                    spec.name
                );
                let status = if raw.isPredefinedValid != 0 {
                    extended::restore(self.0, handle, change.id)
                } else {
                    extended::delete(self.0, handle, change.id)
                };
                check(status, spec.name).context("Resetting the override")?;
            }
        }
        verify(&self.setting(handle, spec)?, change)
    }
}

fn verify(current: &Setting, change: &Change) -> Result<()> {
    let matches = current.overridden.then_some(current.value) == change.value;
    ensure!(
        matches,
        "Driver did not accept the requested value for {}",
        spec(change.id).context("Unknown setting")?.name
    );
    Ok(())
}

pub(crate) fn validate(expected: &Snapshot, changes: &[Change]) -> Result<Vec<Change>> {
    let mut pending = Vec::new();
    for (i, change) in changes.iter().enumerate() {
        let spec = spec(change.id).context("Unknown driver setting")?;
        ensure!(
            !changes[..i].iter().any(|c| c.id == change.id),
            "Duplicate change for {}",
            spec.name
        );
        let current = expected
            .settings
            .iter()
            .find(|s| s.id == change.id)
            .context("Profile is missing a requested setting")?;
        if current.overridden.then_some(current.value) == change.value {
            continue;
        }
        ensure!(
            change.value.is_none_or(|value| spec.allows(value)),
            "Invalid value for {}",
            spec.name
        );
        ensure!(
            !current.overridden || spec.allows(current.value),
            "{} has a custom value that this editor cannot restore",
            spec.name
        );
        pending.push(change.clone());
    }
    Ok(pending)
}

// Serialize check / edit / save in this process, including concurrent UI reads.
static DRS: Mutex<()> = Mutex::new(());

pub fn read(exe: Option<&str>) -> Result<Snapshot> {
    let _guard = DRS
        .lock()
        .map_err(|_| anyhow::anyhow!("Restart VectorPanel to reopen driver profiles"))?;
    Ok(Session::open()?.snapshot(exe)?.0)
}

pub fn named(name: &str) -> Result<Snapshot> {
    let _guard = DRS
        .lock()
        .map_err(|_| anyhow::anyhow!("Restart VectorPanel to reopen driver profiles"))?;
    Ok(Session::open()?.resolve(None, Some(name))?.0)
}

pub fn reload(snap: &Snapshot) -> Result<Snapshot> {
    if snap.named {
        named(&snap.profile)
    } else {
        read(snap.exe.as_deref())
    }
}

/// The saved profile, and whether it had to be created.
pub fn apply(expected: &Snapshot, changes: &[Change]) -> Result<(Snapshot, bool)> {
    let pending = validate(expected, changes)?;
    let _guard = DRS
        .lock()
        .map_err(|_| anyhow::anyhow!("Restart VectorPanel to reopen driver profiles"))?;
    let session = Session::open()?;
    let exe = expected.exe.as_deref();
    let name = expected.named.then_some(expected.profile.as_str());
    let (current, handle) = session.resolve(exe, name)?;
    ensure!(
        &current == expected,
        "Driver settings changed elsewhere. Reload the profile before applying edits."
    );
    if pending.is_empty() {
        return Ok((current, false));
    }
    let created = handle.is_none();
    let handle = match handle {
        Some(handle) => handle,
        None => session.create(exe.context("Missing executable")?, &current.profile)?,
    };
    for change in &pending {
        session.stage(handle, change)?;
    }
    // SAFETY: all staged writes affect only this live session until this call.
    check(
        unsafe { nv::NvAPI_DRS_SaveSettings(session.0) },
        "Saving driver settings",
    )?;
    drop(session);
    let result = Session::open()
        .and_then(|s| s.resolve(exe, name))
        .context("Driver settings were saved but could not be reloaded. Refresh to verify.")?
        .0;
    for change in &pending {
        let setting = result
            .settings
            .iter()
            .find(|s| s.id == change.id)
            .context("Saved driver setting was not found")?;
        verify(setting, change)
            .context("Driver settings were saved but verification failed. Refresh to verify.")?;
    }
    Ok((result, created))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fps(value: Option<u32>) -> Change {
        Change {
            id: nv::FRL_FPS_ID as u32,
            value,
        }
    }

    fn snapshot(overridden: bool, value: u32) -> Snapshot {
        Snapshot {
            named: false,
            exe: None,
            profile: "Global".into(),
            settings: vec![Setting {
                id: nv::FRL_FPS_ID as u32,
                value,
                overridden,
                implicit: false,
            }],
        }
    }

    #[test]
    fn editor_bounds_and_unique_setting_ids() {
        for (i, control) in SPECS.iter().enumerate() {
            assert!(!SPECS[..i].iter().any(|s| s.id == control.id));
            assert!(control.numeric.is_some() || !control.choices.is_empty());
            for &(v, _) in control.choices {
                assert!(control.allows(v));
            }
        }
        let before = snapshot(false, 0);
        for value in [0, 20, 144, 1000] {
            assert!(validate(&before, &[fps(Some(value))]).is_ok());
        }
        for value in [1, 19, 1001, u32::MAX] {
            assert!(validate(&before, &[fps(Some(value))]).is_err());
        }
        assert!(!spec(nv::VSYNCMODE_ID as u32).unwrap().allows(1));
    }

    #[test]
    fn ignore_redundant_changes_and_preserve_inheritance() {
        let inherited = snapshot(false, 60);
        let explicit = snapshot(true, 60);
        assert!(validate(&inherited, &[fps(None)]).unwrap().is_empty());
        assert!(!validate(&explicit, &[fps(None)]).unwrap().is_empty());
        assert!(!validate(&inherited, &[fps(Some(60))]).unwrap().is_empty());
        assert!(validate(&explicit, &[fps(Some(60))]).unwrap().is_empty());
    }

    #[test]
    fn reject_unsupported_or_lossy_edits() {
        let before = snapshot(true, 60);
        assert!(validate(&before, &[fps(None), fps(Some(120))]).is_err());
        assert!(
            validate(
                &before,
                &[Change {
                    id: u32::MAX,
                    value: None
                }]
            )
            .is_err()
        );
        assert!(
            validate(
                &before,
                &[Change {
                    id: nv::FXAA_ENABLE_ID as u32,
                    value: None
                }]
            )
            .is_err()
        );
        assert!(validate(&snapshot(true, 1023), &[fps(None)]).is_err());
    }

    #[test]
    fn same_file_name_in_another_folder_gets_its_own_profile_name() {
        let plain = "VectorPanel - Game.exe";
        let name = |exe, used: &[&str]| new_profile_name(exe, |n| used.contains(&n)).unwrap();
        assert_eq!(name(r"C:\Games\A\Game.exe", &[]), plain);
        let moved = name(r"D:\Games\A\Game.exe", &[plain]);
        assert!(moved.starts_with("VectorPanel - Game.exe ("));
        assert_eq!(moved, name(r"d:\games\a\Game.exe", &[plain]));
        assert_ne!(moved, name(r"E:\Games\A\Game.exe", &[plain]));
        assert!(new_profile_name("notes.txt", |_| false).is_err());
    }

    #[test]
    fn program_names_and_nvapi_buffers() {
        assert_eq!(program_name(r"C:\Games\App.EXE").unwrap(), "App.EXE");
        assert!(program_name("test.exe.txt").is_err());
        assert!(validate_executable("relative.exe").is_err());
        assert!(validate_executable(std::env::current_exe().unwrap().to_str().unwrap()).is_ok());
        assert!(wide("a\0b").is_err());
        assert!(wide(&"A".repeat(2047)).is_ok());
        assert!(wide(&"A".repeat(2048)).is_err());
    }

    #[test]
    #[ignore = "Exercises choices and numeric bounds inside an unsaved NVIDIA session"]
    fn unsaved_choice_matrix() -> Result<()> {
        let _guard = DRS.lock().unwrap();
        let exe = std::env::current_exe()?;
        let path = exe.to_str().unwrap();
        let session = Session::open()?;
        let (global_before, global) = session.snapshot(None)?;
        let (preview, mapped) = session.snapshot(Some(path))?;
        ensure!(mapped.is_none(), "Test executable already has a profile");
        let handle = session.create(path, &preview.profile)?;
        let mut count = 0;
        for item in &*SPECS {
            let (h, snap) = if item.global_only {
                (global.unwrap(), &global_before)
            } else {
                (handle, &preview)
            };
            if !snap.settings.iter().any(|s| s.id == item.id) {
                continue;
            }
            for value in item.choices.iter().map(|c| c.0).chain(
                item.numeric
                    .into_iter()
                    .flat_map(|(min, max, _)| [min, max]),
            ) {
                session
                    .stage(
                        h,
                        &Change {
                            id: item.id,
                            value: Some(value),
                        },
                    )
                    .with_context(|| format!("Testing {} with {value:#x}", item.name))?;
                count += 1;
            }
        }
        println!("{count} choices and endpoints verified in memory");
        drop(session);
        // Confirm both the temporary application and all global edits vanished.
        let clean = Session::open()?;
        assert!(clean.find(path)?.is_none());
        assert_eq!(global_before, clean.snapshot(None)?.0);
        Ok(())
    }
    #[test]
    #[ignore = "stages changes ONLY in an unsaved NVAPI session for the test executable"]
    fn unsaved_round_trip() -> Result<()> {
        let _guard = DRS.lock().unwrap();
        let exe = std::env::current_exe()?;
        let path = exe.to_str().unwrap();
        let before = {
            let session = Session::open()?;
            let (before, existing) = session.snapshot(Some(path))?;
            ensure!(
                existing.is_none(),
                "Test executable already has a driver profile"
            );
            let handle = session.create(path, &before.profile)?;
            let (snap, mapped) = session.snapshot(Some(path))?;
            assert_eq!(mapped, Some(handle));
            assert_eq!(snap.profile, before.profile);
            // Exercise both edit paths, then destroy this session without
            // calling NvAPI_DRS_SaveSettings or affecting other applications.
            for spec in SPECS
                .iter()
                .filter(|s| snap.settings.iter().any(|v| v.id == s.id))
            {
                let initial = session.setting(handle, spec)?;
                let Some(value) = spec
                    .choices
                    .iter()
                    .map(|c| c.0)
                    .chain(
                        spec.numeric
                            .into_iter()
                            .flat_map(|(min, max, _)| [min, max]),
                    )
                    .find(|v| *v != initial.value)
                else {
                    continue;
                };
                println!("Testing {}", spec.name);
                session.stage(
                    handle,
                    &Change {
                        id: spec.id,
                        value: Some(value),
                    },
                )?;
                session.stage(
                    handle,
                    &Change {
                        id: spec.id,
                        value: None,
                    },
                )?;
                assert_eq!(session.setting(handle, spec)?, initial);
            }
            before
        };
        let (after, mapped) = Session::open()?.snapshot(Some(path))?;
        assert!(mapped.is_none());
        assert_eq!(before, after);
        Ok(())
    }

    #[test]
    #[ignore = "Requires an installed NVIDIA graphics driver"]
    fn live_read_only() -> Result<()> {
        let global = read(None)?;
        assert!(global.settings.len() >= BASIC.len());
        println!("{} ({})", global.profile, global.settings.len());
        for value in &global.settings {
            println!(
                "{} = {} (override {})",
                spec(value.id).unwrap().name,
                value.value,
                value.overridden
            );
        }
        let current_exe = std::env::current_exe()?;
        let preview = read(Some(current_exe.to_str().unwrap()))?;
        assert!(preview.settings.len() >= BASIC.len());
        for snap in [&global, &preview] {
            let visible: Vec<_> = snap
                .settings
                .iter()
                .filter_map(|s| spec(s.id).filter(|m| !m.hidden))
                .collect();
            println!(
                "{} visible, {} DLSS, {} optional with no value",
                visible.len(),
                visible.iter().filter(|s| s.group == Group::Dlss).count(),
                snap.settings.iter().filter(|s| s.implicit).count()
            );
            for setting in &snap.settings {
                let m = spec(setting.id).unwrap();
                if !setting.implicit && !m.allows(setting.value) {
                    println!("Unmapped value {} {}", m.name, setting.value);
                }
                assert!(!(setting.implicit && setting.overridden));
                assert!(if snap.exe.is_some() {
                    !m.global_only
                } else {
                    !m.program_only
                });
            }
        }
        assert_ne!(preview.profile, global.profile);
        let known = read(Some("chrome.exe"))?;
        assert_ne!(known.profile, global.profile);
        println!(
            "Application profiles: {}, {}",
            preview.profile, known.profile
        );
        Ok(())
    }
}
