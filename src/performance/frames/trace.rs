//! Each capture owns one ETW name. Never use PresentMon's shared session,
//! --stop_existing_session, or a wildcard stop. A session outlives a crash, so
//! the next capture stops the exact names whose VectorPanel process has ended.

use anyhow::{Result, bail};

use windows_sys::Win32::{
    Foundation::{ERROR_MORE_DATA, ERROR_SUCCESS, ERROR_WMI_INSTANCE_NOT_FOUND},
    System::Diagnostics::Etw::{
        ControlTraceW, EVENT_TRACE_CONTROL_QUERY, EVENT_TRACE_CONTROL_STOP, EVENT_TRACE_PROPERTIES,
        QueryAllTracesW,
    },
};

const NAME_CHARS: usize = 1024;
// The highest number of sessions Windows can be configured for.
const MAX_SESSIONS: usize = 256;

#[repr(C)]
struct Properties {
    props: EVENT_TRACE_PROPERTIES,
    names: [u16; 2 * NAME_CHARS],
}

impl Properties {
    fn new() -> Self {
        let mut props = EVENT_TRACE_PROPERTIES::default();
        props.Wnode.BufferSize = size_of::<Self>() as u32;
        props.LoggerNameOffset = std::mem::offset_of!(Self, names) as u32;
        props.LogFileNameOffset = props.LoggerNameOffset + (NAME_CHARS * size_of::<u16>()) as u32;
        Self {
            props,
            names: [0; 2 * NAME_CHARS],
        }
    }
}

fn control(name: &str, action: u32) -> u32 {
    let wide: Vec<_> = name.encode_utf16().chain([0]).collect();
    let mut block = Properties::new();
    // SAFETY: the block and the NUL-terminated name remain alive for this
    // synchronous API. The two trailing buffers are included in Wnode.BufferSize.
    unsafe {
        ControlTraceW(
            Default::default(),
            wide.as_ptr(),
            std::ptr::from_mut(&mut block).cast(),
            action,
        )
    }
}

fn session_name(pid: u32, nonce: u64) -> String {
    format!("VectorPanel-PM-{pid}-{nonce:016x}")
}

/// The process in a name made by `session_name`, and in no other name.
fn owner(name: &str) -> Option<u32> {
    let (pid, nonce) = name.strip_prefix("VectorPanel-PM-")?.split_once('-')?;
    let pid = pid.parse().ok()?;
    let nonce = u64::from_str_radix(nonce, 16).ok()?;
    (session_name(pid, nonce) == name).then_some(pid)
}

/// Errors are ignored. Leftovers must never block a new capture.
fn stop_leftovers() {
    let mut blocks: Vec<_> = (0..MAX_SESSIONS).map(|_| Properties::new()).collect();
    let mut pointers: Vec<*mut EVENT_TRACE_PROPERTIES> = blocks
        .iter_mut()
        .map(|block| std::ptr::from_mut(block).cast())
        .collect();
    let mut count = 0;
    // SAFETY: each pointer is a live block with its size and name offsets set.
    let status = unsafe { QueryAllTracesW(pointers.as_mut_ptr(), MAX_SESSIONS as u32, &mut count) };
    if !matches!(status, ERROR_SUCCESS | ERROR_MORE_DATA) {
        return;
    }
    for block in blocks.iter().take(count as usize) {
        let name = block.names[..NAME_CHARS]
            .split(|&c| c == 0)
            .next()
            .unwrap_or_default();
        let name = String::from_utf16_lossy(name);
        if owner(&name).is_some_and(super::process::gone) {
            control(&name, EVENT_TRACE_CONTROL_STOP);
        }
    }
}

pub(super) struct Session(String);

impl Session {
    pub(super) fn reserve() -> Result<Self> {
        stop_leftovers();
        let nonce = getrandom::u64()
            .map_err(|e| anyhow::anyhow!("Could not name the PresentMon session. {e}"))?;
        let name = session_name(std::process::id(), nonce);
        // A collision is a refusal, never permission to take over that name.
        match control(&name, EVENT_TRACE_CONTROL_QUERY) {
            ERROR_WMI_INSTANCE_NOT_FOUND => {}
            ERROR_SUCCESS | ERROR_MORE_DATA => {
                bail!("The PresentMon session name is already in use")
            }
            error => bail!(
                "Cannot query ETW (Windows error {error}). Check Performance Log Users permissions."
            ),
        }
        Ok(Self(name))
    }

    pub(super) fn name(&self) -> &str {
        &self.0
    }

    pub(super) fn stop(&self) -> Result<()> {
        match control(&self.0, EVENT_TRACE_CONTROL_STOP) {
            ERROR_SUCCESS | ERROR_MORE_DATA | ERROR_WMI_INSTANCE_NOT_FOUND => Ok(()),
            error => bail!(
                "Could not stop ETW session {} (Windows error {error})",
                self.0
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_exact_names_from_this_app_have_an_owner() {
        assert_eq!(owner(&session_name(42, 0x10)), Some(42));
        assert_eq!(owner("VectorPanel-PM-42-00000000000000ff"), Some(42));
        for other in [
            "PresentMon",
            "VectorPanel-PM-42",
            "VectorPanel-PM-42-ff",
            "VectorPanel-PM-042-00000000000000ff",
            "VectorPanel-PM-+42-00000000000000ff",
            "VectorPanel-PM-42-00000000000000FF",
            "VectorPanel-PM-42-00000000000000ff-1",
            "vectorpanel-pm-42-00000000000000ff",
            "My VectorPanel-PM-42-00000000000000ff",
        ] {
            assert_eq!(owner(other), None, "{other}");
        }
    }
}
