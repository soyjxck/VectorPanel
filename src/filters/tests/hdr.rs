//! Draw directly from generated textures. No window or screen is captured.
use super::*;
use crate::capture::window::PixelFormat;
use windows::Win32::{
    Foundation::HMODULE,
    Graphics::{
        Direct3D::{D3D_DRIVER_TYPE, D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP},
        Direct3D11::*,
        Dxgi::Common::*,
    },
};

struct Device {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
}

impl Device {
    fn new(driver: D3D_DRIVER_TYPE) -> Result<Self> {
        let (mut device, mut context) = (None, None);
        // SAFETY: fresh immediate context, exclusively owned in this test.
        unsafe {
            D3D11CreateDevice(
                None,
                driver,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )?;
        }
        Ok(Self {
            device: device.context("Missing test D3D11 device")?,
            context: context.context("Missing test D3D11 context")?,
        })
    }

    fn pipeline(
        &self,
        pixels: &[u8],
        width: u32,
        input_hdr: bool,
        output_hdr: bool,
    ) -> Result<shader::Export> {
        let pitch = width * if input_hdr { 8 } else { 4 };
        let height = u32::try_from(pixels.len())? / pitch;
        assert_eq!(pixels.len(), (height * pitch) as usize);
        let data = D3D11_SUBRESOURCE_DATA {
            pSysMem: pixels.as_ptr().cast(),
            SysMemPitch: pitch,
            SysMemSlicePitch: 0,
        };
        let desc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: if input_hdr {
                DXGI_FORMAT_R16G16B16A16_FLOAT
            } else {
                DXGI_FORMAT_B8G8R8A8_UNORM
            },
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_IMMUTABLE,
            BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
            ..Default::default()
        };
        let mut texture = None;
        // SAFETY: one fully initialised, packed subresource as checked above.
        unsafe {
            self.device
                .CreateTexture2D(&desc, Some(&data), Some(&mut texture))?
        };
        shader::Export::new(
            &self.device,
            &texture.context("Missing test texture")?,
            output_hdr,
        )
    }
}

fn rgba16(frame: &Frame, at: usize) -> [u16; 4] {
    assert_eq!(frame.format, PixelFormat::Rgba16Float);
    let p = &frame.pixels[8 * at..8 * (at + 1)];
    std::array::from_fn(|i| u16::from_le_bytes([p[2 * i], p[2 * i + 1]]))
}

fn expand_sdr(device: &Device) -> Result<()> {
    // Linear scRGB 1.0 is 80 nits. Paper white is 2.0 and the selected
    // peak is 12.5. Test a single white point beside a flat white region.
    let mut bars = [[0u8, 0, 0, 255]; 32 * 12];
    let highlight = 32 * 6 + 7;
    bars[highlight] = [255; 4];
    for row in bars.as_chunks_mut::<32>().0 {
        row[16..].fill([255; 4]);
    }
    let export = device.pipeline(bars.as_flattened(), 32, false, true)?;
    let look = Look {
        range: Range::Expand,
        paper_white: 160,
        peak_nits: 1000,
        highlight_boost: 100,
        ..Default::default()
    };
    let output = export.read(&device.context, look)?;
    assert_eq!(rgba16(&output, 0), [0, 0, 0, 0x3c00]);
    assert_eq!(rgba16(&output, highlight), [0x4a40, 0x4a40, 0x4a40, 0x3c00]);
    assert_eq!(
        rgba16(&output, highlight + 17),
        [0x4000, 0x4000, 0x4000, 0x3c00]
    );
    let flat = export.read(
        &device.context,
        Look {
            highlight_boost: 0,
            ..look
        },
    )?;
    assert_eq!(rgba16(&flat, highlight)[0], 0x4000);
    let sdr = device
        .pipeline(bars.as_flattened(), 32, false, false)?
        .read(&device.context, look)?;
    assert_eq!(sdr.format, PixelFormat::Bgra8);
    assert_eq!(sdr.pixels, bars.as_flattened());
    Ok(())
}

fn native_hdr(device: &Device) -> Result<()> {
    // FP16 scRGB black, 20, 80, 160, 320 and 640 nits, then a wide-gamut
    // colour with one negative component. Identity must preserve all bits.
    let mut stops: Vec<[u16; 4]> = [0, 0x3400, 0x3c00, 0x4000, 0x4400, 0x4800]
        .iter()
        .map(|&v| [v, v, v, 0x3c00])
        .collect();
    stops.push([0xb400, 0x4000, 0x4400, 0x3c00]);
    let bytes: Vec<_> = stops
        .as_flattened()
        .iter()
        .flat_map(|x| x.to_le_bytes())
        .collect();
    let look = Look {
        range: Range::NativeHdr,
        paper_white: 160,
        ..Default::default()
    };
    let export = device.pipeline(&bytes, 7, true, true)?;
    let original = export.read(&device.context, look)?;
    assert_eq!(original.pixels, bytes);
    let mono = export.read(
        &device.context,
        Look {
            saturation: -100,
            ..look
        },
    )?;
    let [r, g, b, a] = rgba16(&mono, 6);
    assert!(r > 0x3c00 && r < 0x4400);
    assert_eq!([g, b, a], [r, r, 0x3c00]);
    let sdr = device
        .pipeline(&bytes, 7, true, false)?
        .read(&device.context, look)?;
    assert_eq!(sdr.format, PixelFormat::Bgra8);
    let ramp: Vec<_> = sdr
        .pixels
        .as_chunks::<4>()
        .0
        .iter()
        .take(6)
        .map(|p| p[0])
        .collect();
    assert_eq!(ramp[0], 0);
    assert!(ramp.windows(2).all(|p| p[1] > p[0]), "{ramp:?}");
    assert!(ramp[5] < 255);
    Ok(())
}

fn adaptive_effects(device: &Device) -> Result<()> {
    let mut input = [[115u8, 115, 115, 255]; 32 * 12];
    let middle = 32 * 6 + 17;
    input[middle] = [142, 142, 142, 255];
    input[0] = [120, 150, 175, 255];
    input[1] = [0, 0, 255, 255];
    let export = device.pipeline(input.as_flattened(), 32, false, false)?;
    let boosted = export.read(
        &device.context,
        Look {
            adaptive_colour: 100,
            ..Default::default()
        },
    )?;
    let p = boosted.pixels.as_chunks::<4>().0;
    assert!(p[0][2] > 175 && p[0][0] < 120, "{:?}", p[0]);
    assert_eq!(p[1], input[1]);
    assert_eq!(p[middle], input[middle]);
    let detail = export.read(
        &device.context,
        Look {
            local_contrast: 100,
            ..Default::default()
        },
    )?;
    assert!(detail.pixels[4 * middle] > 142);
    let soft = export.read(
        &device.context,
        Look {
            tone_curve: -100,
            ..Default::default()
        },
    )?;
    assert!(soft.pixels[4 * middle] < 142 && soft.pixels[12] > 115);
    Ok(())
}

fn check(driver: D3D_DRIVER_TYPE) -> Result<()> {
    let device = Device::new(driver)?;
    adaptive_effects(&device)?;
    expand_sdr(&device)?;
    native_hdr(&device)
}

#[test]
fn offscreen_hdr_and_adaptive_colour() -> Result<()> {
    check(D3D_DRIVER_TYPE_WARP)
}

#[test]
#[ignore = "Verifies synthetic D3D11 textures on the default hardware GPU"]
fn hardware_hdr_and_adaptive_colour() -> Result<()> {
    check(D3D_DRIVER_TYPE_HARDWARE)
}
