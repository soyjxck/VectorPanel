//! Each capture owns one ETW name. Never use PresentMon's shared session,
//! --stop_existing_session, or a wildcard stop.

use anyhow::{Result, bail};

use windows_sys::Win32::{
    Foundation::{ERROR_MORE_DATA, ERROR_SUCCESS, ERROR_WMI_INSTANCE_NOT_FOUND},
    System::Diagnostics::Etw::{
        ControlTraceW, EVENT_TRACE_CONTROL_QUERY, EVENT_TRACE_CONTROL_STOP, EVENT_TRACE_PROPERTIES,
    },
};

const NAME_CHARS: usize = 1024;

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

pub(super) struct Session(String);

impl Session {
    pub(super) fn reserve() -> Result<Self> {
        let nonce = getrandom::u64()
            .map_err(|e| anyhow::anyhow!("Could not name the PresentMon session. {e}"))?;
        let name = format!("VectorPanel-PM-{}-{nonce:016x}", std::process::id());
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
