//! Validated IRIDAS .cube data. Only a content digest goes into a preset.
use anyhow::{Context, Result, bail, ensure};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
};
use windows::Win32::Graphics::{Direct3D11::*, Dxgi::Common::DXGI_FORMAT_R32G32B32A32_FLOAT};
pub type Id = [u8; 32];
const LIMIT: u64 = 20 * 1024 * 1024;

fn path(id: Id) -> Result<PathBuf> {
    let name: String = id.iter().map(|b| format!("{b:02x}")).collect();
    Ok(crate::updater::data_dir()?
        .join("LUTs")
        .join(format!("{name}.cube")))
}
fn bytes(path: &Path) -> Result<Vec<u8>> {
    let file = fs::File::open(path).context("Open the LUT again to restore its local copy.")?;
    ensure!(file.metadata()?.is_file(), "Choose a .cube file.");
    let mut data = Vec::new();
    file.take(LIMIT + 1).read_to_end(&mut data)?;
    ensure!(data.len() as u64 <= LIMIT, "LUT is larger than 20 MiB.");
    Ok(data)
}
pub fn import(file: &Path) -> Result<Id> {
    let raw = bytes(file)?;
    let _ = Cube::parse(&raw)?;
    let id: Id = Sha256::digest(&raw).into();
    let dest = path(id)?;
    let dir = dest.parent().context("Missing LUT directory")?;
    fs::create_dir_all(dir)?;
    let mut temp = tempfile::NamedTempFile::new_in(dir)?;
    temp.write_all(&raw)?;
    temp.as_file().sync_all()?;
    temp.persist(dest)?;
    Ok(id)
}
struct Cube {
    size: u32,
    pixels: Vec<[f32; 4]>,
    min: [f32; 3],
    max: [f32; 3],
}
fn triple(s: &[&str]) -> Result<[f32; 3]> {
    ensure!(s.len() == 3, "Expected three LUT values.");
    let nums: [f32; 3] = [s[0].parse()?, s[1].parse()?, s[2].parse()?];
    ensure!(
        nums.iter().all(|v| v.is_finite() && v.abs() <= 65504.),
        "Invalid LUT value."
    );
    Ok(nums)
}
impl Cube {
    fn parse(raw: &[u8]) -> Result<Self> {
        let mut cube = Self {
            size: 0,
            pixels: vec![],
            min: [0.; 3],
            max: [1.; 3],
        };
        for line in std::str::from_utf8(raw)?
            .trim_start_matches('\u{feff}')
            .lines()
        {
            let line = line.split('#').next().unwrap_or("").trim();
            if line.is_empty() || line.starts_with("TITLE ") {
                continue;
            }
            let cols: Vec<_> = line.split_whitespace().take(5).collect();
            match cols.as_slice() {
                ["LUT_3D_SIZE", n] if cube.size == 0 => {
                    cube.size = n.parse()?;
                    ensure!(
                        (2..=65).contains(&cube.size),
                        "Choose a 3D LUT with 2–65 points per channel."
                    );
                }
                ["DOMAIN_MIN", rest @ ..] => cube.min = triple(rest)?,
                ["DOMAIN_MAX", rest @ ..] => cube.max = triple(rest)?,
                // DaVinci Resolve gives one range for all three channels.
                ["LUT_3D_INPUT_RANGE", lo, hi] => {
                    cube.min = triple(&[*lo; 3])?;
                    cube.max = triple(&[*hi; 3])?;
                }
                [name, ..] if name.parse::<f32>().is_err() => {
                    let name: String = name.chars().take(40).collect();
                    bail!("Unsupported entry in the .cube file: {name}");
                }
                row => {
                    ensure!(
                        cube.pixels.len() < (cube.size as usize).pow(3),
                        "Expected a single 3D .cube table."
                    );
                    let [r, g, b] = triple(row)?;
                    cube.pixels.push([r, g, b, 1.]);
                }
            }
        }
        ensure!(
            cube.size > 0 && cube.pixels.len() == (cube.size as usize).pow(3),
            "Incomplete 3D LUT."
        );
        ensure!(
            (0..3).all(|i| cube.max[i] - cube.min[i] > 1e-7),
            "Invalid LUT input domain."
        );
        Ok(cube)
    }
}

pub(super) struct Texture {
    pub id: Id,
    pub view: ID3D11ShaderResourceView,
    pub sampler: ID3D11SamplerState,
    pub min: [f32; 3],
    pub max: [f32; 3],
}
impl Texture {
    pub fn load(device: &ID3D11Device, id: Id) -> Result<Self> {
        let raw = bytes(&path(id)?)?;
        ensure!(
            Id::from(Sha256::digest(&raw)) == id,
            "The saved LUT has changed. Import it again."
        );
        let cube = Cube::parse(&raw)?;
        let size = cube.size;
        let desc = D3D11_TEXTURE3D_DESC {
            Width: size,
            Height: size,
            Depth: size,
            MipLevels: 1,
            Format: DXGI_FORMAT_R32G32B32A32_FLOAT,
            Usage: D3D11_USAGE_IMMUTABLE,
            BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
            ..Default::default()
        };
        let data = D3D11_SUBRESOURCE_DATA {
            pSysMem: cube.pixels.as_ptr().cast(),
            SysMemPitch: size * 16,
            SysMemSlicePitch: size * size * 16,
        };
        let sampling = D3D11_SAMPLER_DESC {
            Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR,
            AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
            AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
            AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
            ComparisonFunc: D3D11_COMPARISON_NEVER,
            MaxAnisotropy: 1,
            ..Default::default()
        };
        let (mut tex, mut view, mut sampler) = (None, None, None);
        // SAFETY: one immutable mip, fully populated red-fastest float4 cube.
        // CreateTexture3D copies these samples before the vector is dropped.
        unsafe {
            device.CreateTexture3D(&desc, Some(&data), Some(&mut tex))?;
            device.CreateShaderResourceView(
                &tex.context("Missing lookup texture")?,
                None,
                Some(&mut view),
            )?;
            device.CreateSamplerState(&sampling, Some(&mut sampler))?;
        }
        Ok(Self {
            id,
            view: view.context("Missing lookup view")?,
            sampler: sampler.context("Missing sampler")?,
            min: cube.min,
            max: cube.max,
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cube_rejects_bad_extents_and_nonfinite_samples() {
        let data =
            "TITLE \"demo\"\nLUT_3D_SIZE 2\n0 0 0\n1 0 0\n0 1 0\n1 1 0\n0 0 1\n1 0 1\n0 1 1\n1 1 1";
        assert_eq!(
            Cube::parse(data.as_bytes()).unwrap().pixels[1],
            [1., 0., 0., 1.]
        );
        for invalid in [
            data.replace("SIZE 2", "SIZE 3"),
            data.replace("0 0 0", "NaN 0 0"),
            format!("{data}\nDOMAIN_MAX 1 1 0"),
            format!("{data}\n1 1 1"),
        ] {
            assert!(Cube::parse(invalid.as_bytes()).is_err());
        }
    }

    #[test]
    fn resolve_input_range_sets_every_channel() {
        let data = "LUT_3D_SIZE 2\nLUT_3D_INPUT_RANGE -0.5 2.0\n\n0 0 0\n1 0 0\n0 1 0\n1 1 0\n0 0 1\n1 0 1\n0 1 1\n1 1 1";
        let cube = Cube::parse(data.as_bytes()).unwrap();
        assert_eq!((cube.min, cube.max), ([-0.5; 3], [2.; 3]));
        for invalid in [
            data.replace("2.0", "-0.5"),
            data.replace("2.0", "inf"),
            data.replace("2.0", ""),
        ] {
            assert!(Cube::parse(invalid.as_bytes()).is_err());
        }
        let other = data.replace("LUT_3D_INPUT_RANGE", "LUT_1D_SIZE");
        let error = Cube::parse(other.as_bytes()).err().unwrap();
        assert!(error.to_string().contains("LUT_1D_SIZE"));
    }
}
