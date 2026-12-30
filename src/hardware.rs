use anyhow::{Context, Result, ensure};
use nvidia_profile_sys as nv;
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, DXGI_ERROR_NOT_FOUND, IDXGIFactory1,
};

// nvidia-profile-sys links the MIT-licensed NVAPI SDK, but its generated
// bindings only cover DRS. This extra declaration is from NVIDIA's nvapi.h.
unsafe extern "C" {
    fn NvAPI_SYS_GetDriverAndBranchVersion(version: *mut u32, branch: *mut u8) -> nv::NvAPI_Status;
}

#[derive(Clone, Debug)]
pub struct Gpu {
    pub name: String,
    pub memory: usize,
}

impl Gpu {
    pub fn short_name(&self) -> &str {
        self.name.strip_prefix("NVIDIA ").unwrap_or(&self.name)
    }
}

pub fn adapters() -> Result<Vec<Gpu>> {
    // SAFETY: The factory and its adapters are owned COM interfaces. DXGI
    // fills DXGI_ADAPTER_DESC1 and signals the end with DXGI_ERROR_NOT_FOUND.
    let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1()? };
    let mut gpus = Vec::<Gpu>::new();
    for i in 0.. {
        let adapter = match unsafe { factory.EnumAdapters1(i) } {
            Ok(it) => it,
            Err(e) if e.code() == DXGI_ERROR_NOT_FOUND => break,
            Err(e) => return Err(e).context("Could not enumerate graphics adapters"),
        };
        let desc = unsafe { adapter.GetDesc1()? };
        if desc.VendorId != 0x10de || desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 {
            continue;
        }
        let end = desc
            .Description
            .iter()
            .position(|&x| x == 0)
            .unwrap_or(desc.Description.len());
        let name = String::from_utf16_lossy(&desc.Description[..end])
            .trim()
            .to_owned();
        // DXGI can list the same model more than once, including virtual outputs.
        // Driver lookup is per product, not per physical board.
        if !gpus.iter().any(|item| item.name == name) {
            gpus.push(Gpu {
                name,
                memory: desc.DedicatedVideoMemory,
            });
        }
    }
    ensure!(
        !gpus.is_empty(),
        "No NVIDIA GPU detected. Check Device Manager and install the NVIDIA display driver."
    );
    Ok(gpus)
}

pub fn driver_version() -> Result<String> {
    let mut version = 0;
    // SAFETY: NvAPI_ShortString is 64 bytes and the two outputs remain
    // valid for this call. Each successful initialization owns one reference.
    let status = unsafe { nv::NvAPI_Initialize() };
    ensure!(
        status == nv::NVAPI_OK,
        "NVAPI initialization failed ({status})"
    );
    let status = unsafe {
        let mut branch = [0u8; 64];
        let status = NvAPI_SYS_GetDriverAndBranchVersion(&mut version, branch.as_mut_ptr());
        nv::NvAPI_Unload();
        status
    };
    ensure!(
        status == nv::NVAPI_OK && version != 0,
        "Could not read the installed driver ({status})"
    );
    Ok(format!("{}.{:02}", version / 100, version % 100))
}

/// Driver profiles are system-wide. Make controls available if at least one
/// installed GeForce supports the feature, even on hybrid systems.
pub fn rtx_series() -> u32 {
    static SERIES: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *SERIES.get_or_init(|| {
        adapters()
            .unwrap_or_default()
            .iter()
            .filter_map(|gpu| {
                let part = gpu.name.split_once("GeForce RTX ")?.1;
                let series = part.get(..2)?.parse::<u32>().ok()?;
                matches!(series, 20 | 30 | 40 | 50).then_some(series)
            })
            .max()
            .unwrap_or_default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires Windows with an installed NVIDIA display driver"]
    fn detect_hardware() -> Result<()> {
        println!("{:?} on driver {}", adapters()?, driver_version()?);
        Ok(())
    }
}
