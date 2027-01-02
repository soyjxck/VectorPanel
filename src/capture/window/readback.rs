//! Windows Graphics Capture and D3D11 only. A free-threaded frame pool wakes
//! the capture worker. Neither the callback nor the UI thread maps a texture.
use super::{
    Frame, PixelFormat, Size, Target,
    runtime::{Apartment, factory},
};
use anyhow::{Context, Result, bail, ensure};
use std::{
    cell::Cell,
    ops::Deref,
    sync::mpsc::{self, Receiver, RecvTimeoutError},
    time::{Duration, Instant},
};
use windows::{
    Foundation::{IClosable, TimeSpan, TypedEventHandler},
    Graphics::{
        Capture::{
            Direct3D11CaptureFrame, Direct3D11CaptureFramePool, GraphicsCaptureSession,
            IDirect3D11CaptureFramePoolStatics2,
        },
        DirectX::{Direct3D11::IDirect3DDevice, DirectXPixelFormat},
        SizeInt32,
    },
    Win32::{
        Foundation::{E_NOINTERFACE, HMODULE, S_OK},
        Graphics::{
            Direct3D::D3D_DRIVER_TYPE_HARDWARE,
            Direct3D11::*,
            Dxgi::{
                Common::{
                    DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R16G16B16A16_FLOAT,
                    DXGI_SAMPLE_DESC,
                },
                DXGI_ERROR_WAS_STILL_DRAWING, IDXGIDevice,
            },
        },
        System::WinRT::Direct3D11::{
            CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess,
        },
    },
    core::{IInspectable, Interface},
};

const BUFFERS: i32 = 2;
/// A copy that takes longer than this means the graphics device has hung.
const STALLED: Duration = Duration::from_secs(3);

/// Typed, so capture can tell a resize from a failing encoder.
#[derive(Debug)]
pub struct Resized;

impl std::fmt::Display for Resized {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("The selected window changed size. Restart capture at the new size.")
    }
}
impl std::error::Error for Resized {}

impl PixelFormat {
    fn dxgi(self) -> DXGI_FORMAT {
        match self {
            Self::Bgra8 => DXGI_FORMAT_B8G8R8A8_UNORM,
            Self::Rgba16Float => DXGI_FORMAT_R16G16B16A16_FLOAT,
        }
    }
    fn wgc(self) -> DirectXPixelFormat {
        match self {
            Self::Bgra8 => DirectXPixelFormat::B8G8R8A8UIntNormalized,
            Self::Rgba16Float => DirectXPixelFormat::R16G16B16A16Float,
        }
    }
}

pub struct FrameSource {
    capture: Capture,
    readback: Readback,
}

impl FrameSource {
    pub fn new(target: Target, cursor: bool) -> Result<Self> {
        Self::open(target, cursor, PixelFormat::Bgra8)
    }

    pub fn hdr(target: Target, cursor: bool) -> Result<Self> {
        Self::open(target, cursor, PixelFormat::Rgba16Float)
    }

    fn open(target: Target, cursor: bool, format: PixelFormat) -> Result<Self> {
        Ok(Self {
            capture: Capture::new(target, cursor, Destination::Cpu, format)?,
            readback: Readback::default(),
        })
    }

    #[cfg(test)]
    pub fn next(&mut self, timeout: Duration) -> Result<Option<Frame>> {
        self.fetch(timeout, timeout)
    }

    /// Wait up to `arrival` for a new frame and up to `copy` for its pixels. A
    /// copy that is still running is picked up by a later call.
    pub(crate) fn fetch(&mut self, arrival: Duration, copy: Duration) -> Result<Option<Frame>> {
        let wait = if self.readback.pending() {
            arrival
        } else {
            if !self.capture.next(arrival)? {
                return Ok(None);
            }
            self.readback.started();
            copy
        };
        let gpu = &self.capture.gpu;
        let frame = self.readback.finish(&gpu.context, &gpu.texture, wait)?;
        self.capture.check_open()?;
        Ok(frame)
    }
}

/// Selected-window frames for a renderer on this worker's immediate context.
/// The frame pool's surfaces stay private. No staging texture is allocated.
pub(crate) struct GpuSource(Capture);

impl GpuSource {
    pub(crate) fn new(target: Target) -> Result<Self> {
        Self::with_cursor(target, false)
    }

    pub(crate) fn with_cursor(target: Target, cursor: bool) -> Result<Self> {
        Capture::new(target, cursor, Destination::Shader, PixelFormat::Bgra8).map(Self)
    }

    pub(crate) fn hdr(target: Target, cursor: bool) -> Result<Self> {
        Capture::new(
            target,
            cursor,
            Destination::Shader,
            PixelFormat::Rgba16Float,
        )
        .map(Self)
    }

    pub(crate) fn device(&self) -> &ID3D11Device {
        &self.0.gpu.device
    }

    pub(crate) fn context(&self) -> &ID3D11DeviceContext {
        &self.0.gpu.context
    }

    pub(crate) fn check_open(&self) -> Result<()> {
        self.0.check_open()
    }

    /// The returned COM reference owns the same texture on every call.
    /// Cache its shader view and finish issuing reads before the next update.
    pub(crate) fn next(&mut self, timeout: Duration) -> Result<Option<ID3D11Texture2D>> {
        if !self.0.next(timeout)? {
            return Ok(None);
        }
        self.check_open()?;
        Ok(Some(self.0.gpu.texture.clone()))
    }
}

enum Destination {
    Cpu,
    Shader,
}

struct Capture {
    // Close the session, then its frame pool, before releasing the device and apartment.
    session: Closing<GraphicsCaptureSession>,
    pool: Closing<Direct3D11CaptureFramePool>,
    token: i64,
    arrived: Receiver<()>,
    gpu: Surface,
    target: Target,
    _apartment: Apartment,
}

impl Capture {
    fn new(
        target: Target,
        cursor: bool,
        destination: Destination,
        format: PixelFormat,
    ) -> Result<Self> {
        let apartment = Apartment::worker()?;
        target.before_start()?;
        let size = target.binding.validate()?;
        let gpu = Surface::new(size, destination, format)
            .context("Cannot create a Direct3D capture device.")?;
        let factory = factory::<Direct3D11CaptureFramePool, IDirect3D11CaptureFramePoolStatics2>()?;
        let mut raw = std::ptr::null_mut();
        // SAFETY: the factory and D3D device stay live throughout the call.
        // On success CreateFreeThreaded transfers an owned frame pool reference.
        let pool = unsafe {
            (factory.vtable().CreateFreeThreaded)(
                factory.as_raw(),
                gpu.wrapped.as_raw(),
                format.wgc(),
                BUFFERS,
                SizeInt32 {
                    Width: size.width as i32,
                    Height: size.height as i32,
                },
                &mut raw,
            )
            .ok()
            .context("Windows could not create a capture frame pool in the requested format.")?;
            ensure!(
                !raw.is_null(),
                "Windows did not return a capture frame pool."
            );
            Closing(Direct3D11CaptureFramePool::from_raw(raw))
        };
        let session = Closing(pool.CreateCaptureSession(&target.binding.item)?);
        if let Err(error) = session.SetIsCursorCaptureEnabled(cursor)
            && !(cursor && error.code() == E_NOINTERFACE)
        {
            return Err(error)
                .context("This Windows version cannot set the capture cursor option.");
        }
        // Older sessions do not have this switch and capture a single window.
        if let Err(e) = session.SetIncludeSecondaryWindows(false)
            && e.code() != E_NOINTERFACE
        {
            return Err(e.into());
        }
        // Since Windows 11 24H2 the default interval holds updates to about 60 a
        // second. Zero has no effect on its early builds.
        if let Err(e) = session.SetMinUpdateInterval(TimeSpan { Duration: 10_000 })
            && e.code() != E_NOINTERFACE
        {
            return Err(e.into());
        }
        // Keep the Windows capture border. A notification carries no frame
        // or COM object and a full channel simply coalesces notifications.
        let (tx, arrived) = mpsc::sync_channel(1);
        let token = pool.FrameArrived(&TypedEventHandler::<
            Direct3D11CaptureFramePool,
            IInspectable,
        >::new(move |_, _| {
            let _ = tx.try_send(());
            Ok(())
        }))?;
        let source = Self {
            session,
            pool,
            token,
            arrived,
            gpu,
            target,
            _apartment: apartment,
        };
        source.target.before_start()?;
        source
            .session
            .StartCapture()
            .context("Windows could not start capturing this window.")?;
        Ok(source)
    }

    fn check_open(&self) -> Result<()> {
        ensure!(!self.target.closed(), "The selected window has closed.");
        Ok(())
    }

    /// Wait for the newest frame. A stationary window need not produce any
    /// frames, so check for loss even on a timeout. Never use a desktop source.
    fn next(&mut self, timeout: Duration) -> Result<bool> {
        let start = Instant::now();
        loop {
            self.check_open()?;
            let remaining = timeout.saturating_sub(start.elapsed());
            match self
                .arrived
                .recv_timeout(remaining.min(Duration::from_millis(100)))
            {
                Err(RecvTimeoutError::Timeout) => {
                    ensure!(self.target.binding.validate()? == self.gpu.size, Resized);
                    if start.elapsed() >= timeout {
                        return Ok(false);
                    }
                }
                Err(RecvTimeoutError::Disconnected) => bail!("The capture session ended."),
                Ok(()) => {
                    if self.copy_newest()? {
                        return Ok(true);
                    }
                    // A superseded notification can arrive after we already
                    // drained both slots. A screenshot should still wait for
                    // the remainder of its deadline.
                    if start.elapsed() >= timeout {
                        self.target.check()?;
                        return Ok(false);
                    }
                }
            }
        }
    }

    fn copy_newest(&self) -> Result<bool> {
        let mut newest = None;
        for _ in 0..BUFFERS {
            match self.pool.TryGetNextFrame() {
                Ok(frame) => newest = Some(Closing(frame)),
                // A successful WinRT call with a null frame means the pool is
                // empty. A coalesced notification can legitimately arrive late.
                Err(e) if e.code() == S_OK => break,
                Err(e) => return Err(e.into()),
            }
        }
        let Some(frame) = newest else {
            return Ok(false);
        };
        self.target.check()?;
        self.gpu.copy(&frame)?;
        drop(frame);
        Ok(true)
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        let _ = self.pool.RemoveFrameArrived(self.token);
    }
}

struct Closing<T: Interface>(T);

impl<T: Interface> Deref for Closing<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.0
    }
}

impl<T: Interface> Drop for Closing<T> {
    fn drop(&mut self) {
        let _ = self.0.cast::<IClosable>().and_then(|obj| obj.Close());
    }
}

struct Surface {
    size: Size,
    format: PixelFormat,
    texture: ID3D11Texture2D,
    context: ID3D11DeviceContext,
    wrapped: Closing<IDirect3DDevice>,
    device: ID3D11Device,
}

impl Surface {
    fn new(size: Size, destination: Destination, format: PixelFormat) -> Result<Self> {
        let mut device = None;
        let mut context = None;
        let mut texture = None;
        let (usage, bind, cpu) = match destination {
            Destination::Cpu => (D3D11_USAGE_STAGING, 0, D3D11_CPU_ACCESS_READ.0 as u32),
            Destination::Shader => (D3D11_USAGE_DEFAULT, D3D11_BIND_SHADER_RESOURCE.0 as u32, 0),
        };
        let desc = D3D11_TEXTURE2D_DESC {
            Width: size.width as u32,
            Height: size.height as u32,
            MipLevels: 1,
            ArraySize: 1,
            Format: format.dxgi(),
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: usage,
            BindFlags: bind,
            CPUAccessFlags: cpu,
            ..Default::default()
        };
        // SAFETY: validated dimensions, one non-MSAA destination texture, and
        // writable output slots. This worker owns its immediate context.
        let (device, wrapped) = unsafe {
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
            let device = device.context("Missing D3D11 device.")?;
            device.CreateTexture2D(&desc, None, Some(&mut texture))?;
            let dxgi = device.cast::<IDXGIDevice>()?;
            let wrapped = CreateDirect3D11DeviceFromDXGIDevice(&dxgi)?.cast::<IDirect3DDevice>()?;
            (device, wrapped)
        };
        Ok(Self {
            size,
            format,
            texture: texture.context("Missing D3D11 texture.")?,
            context: context.context("Missing D3D11 context.")?,
            wrapped: Closing(wrapped),
            device,
        })
    }

    fn copy(&self, frame: &Direct3D11CaptureFrame) -> Result<()> {
        let content = frame.ContentSize()?;
        ensure!(
            Size::checked(content.Width, content.Height)? == self.size,
            Resized
        );
        let access = frame.Surface()?.cast::<IDirect3DDxgiInterfaceAccess>()?;
        let area = D3D11_BOX {
            right: self.size.width as u32,
            bottom: self.size.height as u32,
            back: 1,
            ..Default::default()
        };
        // SAFETY: both textures are owned by the capture device. The copy is
        // restricted to the valid content, never the unused part of the surface.
        unsafe {
            let source: ID3D11Texture2D = access.GetInterface()?;
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            source.GetDesc(&mut desc);
            ensure!(
                desc.Width >= area.right
                    && desc.Height >= area.bottom
                    && desc.Format == self.format.dxgi()
                    && desc.SampleDesc.Count == 1,
                "Unexpected Windows capture texture."
            );
            self.context
                .CopySubresourceRegion(&self.texture, 0, 0, 0, 0, &source, 0, Some(&area));
            self.context.Flush();
        }
        Ok(())
    }
}

/// One copy into a staging texture. A busy GPU can take a while to finish it,
/// so the same copy is polled again instead of queueing another.
#[derive(Default)]
pub(crate) struct Readback(Cell<Option<Instant>>);

impl Readback {
    pub(crate) fn started(&self) {
        self.0.set(Some(Instant::now()));
    }

    pub(crate) fn pending(&self) -> bool {
        self.0.get().is_some()
    }

    /// Returns nothing if the copy is still running after `wait`.
    pub(crate) fn finish(
        &self,
        context: &ID3D11DeviceContext,
        texture: &ID3D11Texture2D,
        wait: Duration,
    ) -> Result<Option<Frame>> {
        let Some(started) = self.0.get() else {
            return Ok(None);
        };
        let frame = read_staging(context, texture, started, wait)?;
        if frame.is_some() {
            self.0.set(None);
        }
        Ok(frame)
    }
}

fn copied(
    started: Instant,
    wait: Duration,
    mut map: impl FnMut() -> windows::core::Result<()>,
) -> Result<bool> {
    let asked = Instant::now();
    loop {
        match map() {
            Ok(()) => return Ok(true),
            Err(e) if e.code() == DXGI_ERROR_WAS_STILL_DRAWING => {
                ensure!(
                    started.elapsed() < STALLED,
                    "The graphics device did not return a frame in time."
                );
                if asked.elapsed() >= wait {
                    return Ok(false);
                }
                std::thread::sleep(Duration::from_millis(1));
            }
            Err(e) => return Err(e.into()),
        }
    }
}

/// Read a whole staging texture. Derive bounds from the resource so
/// both raw and filtered captures have identical row and timeout checks.
fn read_staging(
    context: &ID3D11DeviceContext,
    texture: &ID3D11Texture2D,
    started: Instant,
    wait: Duration,
) -> Result<Option<Frame>> {
    let mut desc = D3D11_TEXTURE2D_DESC::default();
    // SAFETY: the resource is live and the descriptor is writable.
    unsafe { texture.GetDesc(&mut desc) };
    ensure!(
        desc.Usage == D3D11_USAGE_STAGING,
        "Expected a staging texture."
    );
    let format = match desc.Format {
        DXGI_FORMAT_B8G8R8A8_UNORM => PixelFormat::Bgra8,
        DXGI_FORMAT_R16G16B16A16_FLOAT => PixelFormat::Rgba16Float,
        _ => bail!("Expected a BGRA8 or RGBA16F staging texture."),
    };
    let size = Size::checked(desc.Width.try_into()?, desc.Height.try_into()?)?;
    let mut map = D3D11_MAPPED_SUBRESOURCE::default();
    // SAFETY: only this worker maps the staging resource, always read-only.
    let ready = copied(started, wait, || unsafe {
        context.Map(
            texture,
            0,
            D3D11_MAP_READ,
            D3D11_MAP_FLAG_DO_NOT_WAIT.0 as u32,
            Some(&mut map),
        )
    })?;
    if !ready {
        return Ok(None);
    }
    let _guard = Mapped(context, texture);
    let pitch = map.RowPitch as usize;
    let bytes = size.width * format.bytes_per_pixel();
    ensure!(
        !map.pData.is_null()
            && pitch >= bytes
            && pitch
                .checked_mul(size.height)
                .is_some_and(|n| n <= isize::MAX as usize),
        "Invalid row layout from the graphics device."
    );
    let mut pixels = Vec::new();
    pixels.try_reserve_exact(bytes * size.height)?;
    for y in 0..size.height {
        // SAFETY: y is a validated source row. Only initialized content bytes
        // are borrowed and all reads end before the guard unmaps the resource.
        let row =
            unsafe { std::slice::from_raw_parts(map.pData.cast::<u8>().add(y * pitch), bytes) };
        pixels.extend_from_slice(row);
    }
    Ok(Some(Frame {
        width: size.width as u32,
        height: size.height as u32,
        format,
        pixels,
    }))
}

struct Mapped<'a>(&'a ID3D11DeviceContext, &'a ID3D11Texture2D);

impl Drop for Mapped<'_> {
    fn drop(&mut self) {
        // SAFETY: constructed only after a successful Map of this subresource.
        unsafe { self.0.Unmap(self.1, 0) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_slow_copy_is_retried_and_only_a_hang_fails() {
        let busy = || Err(DXGI_ERROR_WAS_STILL_DRAWING.into());
        let mut polls = 0;
        let pending = copied(Instant::now(), Duration::ZERO, || {
            polls += 1;
            busy()
        });
        assert!(!pending.unwrap());
        assert_eq!(polls, 1);
        let hung = Instant::now().checked_sub(STALLED).unwrap();
        assert!(copied(hung, Duration::ZERO, busy).is_err());
        assert!(copied(hung, Duration::ZERO, || Ok(())).unwrap());
        assert!(copied(Instant::now(), Duration::ZERO, || Err(E_NOINTERFACE.into())).is_err());
        let mut left = 3;
        let waited = copied(Instant::now(), STALLED, || {
            left -= 1;
            if left == 0 { Ok(()) } else { busy() }
        });
        assert!(waited.unwrap());
    }
}
