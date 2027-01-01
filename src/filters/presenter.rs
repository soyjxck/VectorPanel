//! Flip-model DirectComposition presenter. Its only HWND belongs to this
//! worker. No changes to the game's device, swap chain or input handling.
use super::{
    Look,
    layer::Layer,
    shader::{self, Shader},
};
use crate::capture::window::GpuSource;
use anyhow::{Result, ensure};
use windows::{
    Win32::Graphics::{
        Direct3D11::{ID3D11RenderTargetView, ID3D11Texture2D},
        DirectComposition::*,
        Dxgi::{Common::*, *},
    },
    core::Interface,
};

pub(super) struct Presenter {
    _target: IDCompositionTarget,
    _visual: IDCompositionVisual,
    _composition: IDCompositionDevice,
    view: ID3D11RenderTargetView,
    chain: IDXGISwapChain1,
    shader: Shader,
}

impl Presenter {
    pub(super) fn new(
        layer: &Layer,
        source: &GpuSource,
        first: &ID3D11Texture2D,
        hdr: bool,
    ) -> Result<Self> {
        let device = source.device();
        let shader = Shader::new(device, first, hdr)?;
        let (width, height) = shader.size();
        let dxgi: IDXGIDevice = device.cast()?;
        let desc = DXGI_SWAP_CHAIN_DESC1 {
            Width: width,
            Height: height,
            Format: if hdr {
                DXGI_FORMAT_R16G16B16A16_FLOAT
            } else {
                DXGI_FORMAT_B8G8R8A8_UNORM
            },
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 2,
            Scaling: DXGI_SCALING_STRETCH,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
            AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
            ..Default::default()
        };
        // SAFETY: the factory comes from the WGC device. All visuals and
        // buffers are owned by the current thread and dropped before the HWND.
        unsafe {
            let factory: IDXGIFactory2 = dxgi.GetAdapter()?.GetParent()?;
            let chain = factory.CreateSwapChainForComposition(device, &desc, None)?;
            if hdr {
                let modern: IDXGISwapChain3 = chain.cast()?;
                let scrgb = DXGI_COLOR_SPACE_RGB_FULL_G10_NONE_P709;
                ensure!(
                    modern.CheckColorSpaceSupport(scrgb)?
                        & DXGI_SWAP_CHAIN_COLOR_SPACE_SUPPORT_FLAG_PRESENT.0 as u32
                        != 0,
                    "This display path does not support scRGB presentation."
                );
                modern.SetColorSpace1(scrgb)?;
            }
            let composition: IDCompositionDevice = DCompositionCreateDevice(&dxgi)?;
            let target = composition.CreateTargetForHwnd(layer.hwnd(), true)?;
            let visual = composition.CreateVisual()?;
            visual.SetContent(&chain)?;
            target.SetRoot(&visual)?;
            composition.Commit()?;
            let output: ID3D11Texture2D = chain.GetBuffer(0)?;
            Ok(Self {
                _target: target,
                _visual: visual,
                _composition: composition,
                view: shader::view(device, &output)?,
                chain,
                shader,
            })
        }
    }

    pub(super) fn size(&self) -> (u32, u32) {
        self.shader.size()
    }

    pub(super) fn draw(&self, source: &GpuSource, look: Look) -> Result<()> {
        self.shader.draw(source.context(), &self.view, look)?;
        // SAFETY: the draw unbound the flip buffer. Present queues only
        // this window's swap chain and never requests exclusive fullscreen.
        unsafe { self.chain.Present(1, DXGI_PRESENT(0)).ok()? };
        Ok(())
    }
}
