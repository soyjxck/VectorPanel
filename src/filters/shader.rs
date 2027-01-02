//! D3D11 shared by the desktop composition layer and capture export.
//! The only shader input is built into the executable.
use super::{Look, lut::Texture};
use crate::capture::window::{Frame, Readback};
use anyhow::{Context as _, Result, ensure};
use std::{cell::RefCell, time::Duration};
use windows::{
    Win32::Graphics::{
        Direct3D::{D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST, Fxc::D3DCompile, ID3DBlob},
        Direct3D11::*,
        Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R16G16B16A16_FLOAT},
    },
    core::{PCSTR, s},
};

fn compile(entry: PCSTR, profile: PCSTR) -> Result<Vec<u8>> {
    const SOURCE: &[u8] = include_bytes!("game.hlsl");
    let mut code = None;
    let mut diagnostic = None;
    // SAFETY: the compiler borrows the static source and nul-terminated names
    // only for this call. No include handler, disk path or user code is used.
    let result = unsafe {
        D3DCompile(
            SOURCE.as_ptr().cast(),
            SOURCE.len(),
            PCSTR::null(),
            None,
            None,
            entry,
            profile,
            0,
            0,
            &mut code,
            Some(&mut diagnostic),
        )
    };
    result.with_context(|| {
        diagnostic
            .as_ref()
            .map(|d| {
                String::from_utf8_lossy(blob(d))
                    .trim_end_matches('\0')
                    .to_owned()
            })
            .unwrap_or_else(|| "Cannot compile the built-in game filter.".into())
    })?;
    Ok(blob(&code.context("The shader compiler returned no output.")?).to_vec())
}

fn blob(data: &ID3DBlob) -> &[u8] {
    // SAFETY: ID3DBlob owns the returned storage for this borrow.
    unsafe { std::slice::from_raw_parts(data.GetBufferPointer().cast(), data.GetBufferSize()) }
}

pub(super) struct Shader {
    vertex: ID3D11VertexShader,
    pixel: ID3D11PixelShader,
    params: ID3D11Buffer,
    input: ID3D11ShaderResourceView,
    descriptor: D3D11_TEXTURE2D_DESC,
    hdr_input: bool,
    lut: RefCell<Option<Texture>>,
    device: ID3D11Device,
}

pub(super) fn view(
    device: &ID3D11Device,
    texture: &ID3D11Texture2D,
) -> Result<ID3D11RenderTargetView> {
    let mut view = None;
    // SAFETY: the texture was created on this device with render-target usage.
    unsafe { device.CreateRenderTargetView(texture, None, Some(&mut view))? };
    view.context("Cannot create the filtered output view.")
}

impl Shader {
    pub(super) fn new(
        device: &ID3D11Device,
        frame: &ID3D11Texture2D,
        hdr_output: bool,
    ) -> Result<Self> {
        let (mut vertex, mut pixel, mut params, mut input) = (None, None, None, None);
        let mut descriptor = D3D11_TEXTURE2D_DESC::default();
        let buffer = D3D11_BUFFER_DESC {
            ByteWidth: size_of::<[f32; 32]>() as u32,
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
            ..Default::default()
        };
        let vs = compile(s!("vs_main"), s!("vs_5_0"))?;
        let ps = compile(s!("grade"), s!("ps_5_0"))?;
        // SAFETY: all output slots and bytecode buffers outlive the calls.
        // The frame is the GPU source's reusable shader-readable texture.
        unsafe {
            frame.GetDesc(&mut descriptor);
            ensure!(
                matches!(
                    descriptor.Format,
                    DXGI_FORMAT_B8G8R8A8_UNORM | DXGI_FORMAT_R16G16B16A16_FLOAT
                ),
                "Unsupported game filter source format."
            );
            device.CreateShaderResourceView(frame, None, Some(&mut input))?;
            device.CreateVertexShader(&vs, None, Some(&mut vertex))?;
            device.CreatePixelShader(&ps, None, Some(&mut pixel))?;
            device.CreateBuffer(&buffer, None, Some(&mut params))?;
        }
        let hdr_input = descriptor.Format == DXGI_FORMAT_R16G16B16A16_FLOAT;
        descriptor.Format = if hdr_output {
            DXGI_FORMAT_R16G16B16A16_FLOAT
        } else {
            DXGI_FORMAT_B8G8R8A8_UNORM
        };
        Ok(Self {
            vertex: vertex.context("Missing vertex shader.")?,
            pixel: pixel.context("Missing pixel shader.")?,
            params: params.context("Missing game filter parameters.")?,
            input: input.context("Missing input frame.")?,
            device: device.clone(),
            lut: RefCell::default(),
            descriptor,
            hdr_input,
        })
    }

    pub(super) fn size(&self) -> (u32, u32) {
        (self.descriptor.Width, self.descriptor.Height)
    }

    pub(super) fn draw(
        &self,
        context: &ID3D11DeviceContext,
        out: &ID3D11RenderTargetView,
        look: Look,
    ) -> Result<()> {
        let mut params = look.constants(
            self.hdr_input,
            self.descriptor.Format == DXGI_FORMAT_R16G16B16A16_FLOAT,
        );
        let mut lookup = self.lut.borrow_mut();
        if look.lut != lookup.as_ref().map(|tex| tex.id) {
            *lookup = look
                .lut
                .map(|id| Texture::load(&self.device, id))
                .transpose()?;
        }
        if let Some(tex) = lookup.as_ref() {
            params[16..19].copy_from_slice(&tex.min);
            params[20..23].copy_from_slice(&tex.max);
        }
        let (w, h) = self.size();
        let viewport = D3D11_VIEWPORT {
            Width: w as f32,
            Height: h as f32,
            MaxDepth: 1.,
            ..Default::default()
        };
        // SAFETY: this worker owns the immediate context. The parameter array
        // populates eight HLSL vectors. The vertex shader uses SV_VertexID.
        unsafe {
            context.UpdateSubresource(&self.params, 0, None, params.as_ptr().cast(), 0, 0);
            context.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            context.RSSetViewports(Some(&[viewport]));
            context.OMSetRenderTargets(Some(&[Some(out.clone())]), None);
            context.VSSetShader(&self.vertex, None);
            context.PSSetShader(&self.pixel, None);
            context.PSSetConstantBuffers(0, Some(&[Some(self.params.clone())]));
            context.PSSetShaderResources(
                0,
                Some(&[
                    Some(self.input.clone()),
                    lookup.as_ref().map(|t| t.view.clone()),
                ]),
            );
            context.PSSetSamplers(0, Some(&[lookup.as_ref().map(|t| t.sampler.clone())]));
            context.Draw(3, 0);
            context.PSSetShaderResources(0, Some(&[None, None]));
            context.OMSetRenderTargets(None, None);
        }
        Ok(())
    }
}

/// An explicit screenshot or window recording needs CPU pixels. The live
/// display layer uses a swap chain directly and never allocates this buffer.
pub(super) struct Export {
    shader: Shader,
    pixels: ID3D11Texture2D,
    render: ID3D11RenderTargetView,
    staging: ID3D11Texture2D,
    readback: Readback,
}

impl Export {
    pub(super) fn new(
        device: &ID3D11Device,
        frame: &ID3D11Texture2D,
        hdr_output: bool,
    ) -> Result<Self> {
        let shader = Shader::new(device, frame, hdr_output)?;
        let mut desc = shader.descriptor;
        desc.BindFlags = D3D11_BIND_RENDER_TARGET.0 as u32;
        desc.Usage = D3D11_USAGE_DEFAULT;
        desc.MiscFlags = 0;
        let (mut pixels, mut staging) = (None, None);
        // SAFETY: both textures inherit the validated 1:1 dimensions and format.
        unsafe {
            device.CreateTexture2D(&desc, None, Some(&mut pixels))?;
            desc.BindFlags = 0;
            desc.Usage = D3D11_USAGE_STAGING;
            desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
            device.CreateTexture2D(&desc, None, Some(&mut staging))?;
        }
        let pixels = pixels.context("Missing filter target.")?;
        Ok(Self {
            render: view(device, &pixels)?,
            pixels,
            shader,
            staging: staging.context("Missing staging texture.")?,
            readback: Readback::default(),
        })
    }

    pub(super) fn start(&self, context: &ID3D11DeviceContext, look: Look) -> Result<()> {
        self.shader.draw(context, &self.render, look)?;
        // SAFETY: source and destination have matching size, format and samples.
        unsafe {
            context.CopyResource(&self.staging, &self.pixels);
            context.Flush();
        }
        self.readback.started();
        Ok(())
    }

    pub(super) fn pending(&self) -> bool {
        self.readback.pending()
    }

    pub(super) fn finish(
        &self,
        context: &ID3D11DeviceContext,
        wait: Duration,
    ) -> Result<Option<Frame>> {
        self.readback.finish(context, &self.staging, wait)
    }

    #[cfg(test)]
    pub(super) fn read(&self, context: &ID3D11DeviceContext, look: Look) -> Result<Frame> {
        self.start(context, look)?;
        self.finish(context, Duration::MAX)?
            .context("The test frame is still being copied.")
    }
}

#[cfg(test)]
pub(super) fn test_compile() -> Result<()> {
    compile(s!("vs_main"), s!("vs_5_0"))?;
    compile(s!("grade"), s!("ps_5_0"))?;
    Ok(())
}
