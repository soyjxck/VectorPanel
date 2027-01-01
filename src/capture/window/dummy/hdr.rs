//! A non-activating, test-owned scRGB swap chain on the existing pattern
//! window. Red/blue bars are flanked by neutral 800- and 80-nit references.
use anyhow::{Context, Result};
use windows::{
    Win32::{
        Foundation::{HMODULE, HWND},
        Graphics::{
            Direct3D::D3D_DRIVER_TYPE_HARDWARE,
            Direct3D11::*,
            Dxgi::{Common::*, *},
        },
    },
    core::Interface,
};

const WIDTH: u32 = 320;
const HEIGHT: u32 = 192;
pub(super) struct Bars {
    context: ID3D11DeviceContext,
    chain: IDXGISwapChain1,
    pixels: Vec<[u16; 4]>,
}

impl Bars {
    pub(super) fn new(hwnd: HWND) -> Result<Self> {
        let (mut device, mut context) = (None, None);
        let desc = DXGI_SWAP_CHAIN_DESC1 {
            Width: WIDTH,
            Height: HEIGHT,
            Format: DXGI_FORMAT_R16G16B16A16_FLOAT,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 2,
            Scaling: DXGI_SCALING_STRETCH,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
            AlphaMode: DXGI_ALPHA_MODE_IGNORE,
            ..Default::default()
        };
        // SAFETY: only the test-owned HWND is used, on its window thread.
        // The swap chain is always windowed and drops before the window.
        let chain = unsafe {
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )?;
            let device = device.context("Missing test device.")?;
            let dxgi: IDXGIDevice = device.cast()?;
            let factory: IDXGIFactory2 = dxgi.GetAdapter()?.GetParent()?;
            let chain = factory.CreateSwapChainForHwnd(&device, hwnd, &desc, None, None)?;
            chain
                .cast::<IDXGISwapChain3>()?
                .SetColorSpace1(DXGI_COLOR_SPACE_RGB_FULL_G10_NONE_P709)?;
            chain
        };
        // IEEE binary16 values 1 and 10, which represent 80 and 800 nits.
        const WHITE: u16 = 0x3c00;
        const HIGH: u16 = 0x4900;
        let mut pixels = Vec::with_capacity((WIDTH * HEIGHT) as usize);
        for y in 0..HEIGHT {
            for x in 0..WIDTH {
                pixels.push(if x < WIDTH / 4 {
                    [HIGH, HIGH, HIGH, WHITE]
                } else if x >= WIDTH * 3 / 4 {
                    [WHITE; 4]
                } else if y < HEIGHT / 2 {
                    [HIGH, 0, 0, WHITE]
                } else {
                    [0, 0, HIGH, WHITE]
                });
            }
        }
        let bars = Self {
            context: context.context("Missing test context.")?,
            chain,
            pixels,
        };
        bars.present()?;
        Ok(bars)
    }

    pub(super) fn present(&self) -> Result<()> {
        // SAFETY: the source owns exactly WIDTH × HEIGHT RGBA16F pixels.
        // UpdateSubresource copies the bytes during this call.
        unsafe {
            let buffer: ID3D11Texture2D = self.chain.GetBuffer(0)?;
            self.context.UpdateSubresource(
                &buffer,
                0,
                None,
                self.pixels.as_ptr().cast(),
                WIDTH * 8,
                0,
            );
            self.chain.Present(1, DXGI_PRESENT(0)).ok()?;
        }
        Ok(())
    }
}
