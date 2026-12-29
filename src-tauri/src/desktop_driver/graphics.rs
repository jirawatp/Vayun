// Copyright (c) Huawei Technologies Co., Ltd. 2026. All rights reserved.
// Ported to Rust and changed by Vayun from the openJiuwen computer-use Windows driver
// (https://github.com/openJiuwen-ai/computer-use, commit a42ba925ad758566959737faf4af3d5f4f3e957c,
// os_adapter/windows/Workers/Capture/Program.cs). Licensed under the Apache License, Version 2.0. See LICENSE.
//! Windows.Graphics.Capture and the little Direct3D it needs, for pictures of
//! one window and for the region stream. Every type undoes itself when it is
//! dropped. The calls have no time limit of their own.
//!
//! The capture border stays: it tells the person that the screen is being
//! read. Capturing without a border would need another permission, and this
//! program never asks for it.
use super::directory::system::Hwnd;
use std::marker::PhantomData;
use windows::{
    core::{factory, h, Error, Interface, Result},
    Foundation::{Metadata::ApiInformation, TypedEventHandler},
    Graphics::{
        Capture::{Direct3D11CaptureFrame, Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession},
        DirectX::{Direct3D11::IDirect3DDevice, DirectXPixelFormat},
        SizeInt32,
    },
    Win32::{
        Foundation::{E_BOUNDS, E_POINTER, HMODULE, HWND},
        Graphics::{
            Direct3D::{D3D_DRIVER_TYPE, D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP},
            Direct3D11::{
                D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Multithread, ID3D11Texture2D, D3D11_BOX,
                D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAPPED_SUBRESOURCE,
                D3D11_MAP_FLAG_DO_NOT_WAIT, D3D11_MAP_READ, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC,
                D3D11_USAGE_STAGING,
            },
            Dxgi::{
                Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC},
                IDXGIDevice, DXGI_ERROR_WAS_STILL_DRAWING,
            },
            Gdi::HMONITOR,
        },
        System::WinRT::{
            Direct3D11::{CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess},
            Graphics::Capture::IGraphicsCaptureItemInterop,
            RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED,
        },
    },
};

/// The Windows Runtime for one thread. Everything below must be dropped before
/// it, so keep it in the last field.
pub(super) struct Apartment(PhantomData<*const ()>);

impl Apartment {
    /// Fails on a thread that already has another kind of apartment.
    pub(super) fn enter() -> Result<Self> {
        // SAFETY: a plain value. The guard cannot leave this thread, so the
        // matching call runs here too.
        unsafe { RoInitialize(RO_INIT_MULTITHREADED) }?;
        Ok(Self(PhantomData))
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: balances the successful call in `enter`.
        unsafe { RoUninitialize() };
    }
}

fn interop() -> Result<IGraphicsCaptureItemInterop> {
    factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()
}

pub(super) fn window_item(window: Hwnd) -> Result<GraphicsCaptureItem> {
    // SAFETY: Windows checks the window number. The result is owned.
    unsafe { interop()?.CreateForWindow(HWND(window.raw())) }
}

pub(super) fn display_item(display: HMONITOR) -> Result<GraphicsCaptureItem> {
    // SAFETY: Windows checks the display number. The result is owned.
    unsafe { interop()?.CreateForMonitor(display) }
}

/// Width and height. `None` when a side is not positive.
fn sides(size: SizeInt32) -> Option<[u32; 2]> {
    let side = |n: i32| u32::try_from(n).ok().filter(|n| *n > 0);
    Some([side(size.Width)?, side(size.Height)?])
}

pub(super) fn item_size(item: &GraphicsCaptureItem) -> Result<Option<[u32; 2]>> {
    Ok(sides(item.Size()?))
}

/// One Direct3D device. Making one is slow, so it is kept between captures.
pub(super) struct Device {
    context: ID3D11DeviceContext,
    native: ID3D11Device,
}

impl Device {
    /// The graphics card, else Windows' own software renderer.
    pub(super) fn new() -> Result<Self> {
        Self::with(D3D_DRIVER_TYPE_HARDWARE).or_else(|_| Self::with(D3D_DRIVER_TYPE_WARP))
    }

    fn with(kind: D3D_DRIVER_TYPE) -> Result<Self> {
        let (mut native, mut context) = (None, None);
        // SAFETY: both results are exclusive, valid and owned. Every optional
        // argument is absent.
        unsafe {
            D3D11CreateDevice(
                None,
                kind,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut native),
                None,
                Some(&mut context),
            )
        }?;
        let (Some(native), Some(context)) = (native, context) else {
            return Err(Error::from(E_POINTER));
        };
        // The compositor hands over frames on its own threads.
        // SAFETY: a plain call on an owned object.
        let _ = unsafe { context.cast::<ID3D11Multithread>()?.SetMultithreadProtected(true) };
        Ok(Self { context, native })
    }

    /// `false` once Windows took the graphics card away. No call on this
    /// device works any more then.
    pub(super) fn alive(&self) -> bool {
        // SAFETY: a plain call on an owned object.
        unsafe { self.native.GetDeviceRemovedReason() }.is_ok()
    }

    /// The same device as the capture API wants to see it.
    fn winrt(&self) -> Result<IDirect3DDevice> {
        let device: IDXGIDevice = self.native.cast()?;
        // SAFETY: an owned object of the right type. The result is owned.
        unsafe { CreateDirect3D11DeviceFromDXGIDevice(&device) }?.cast()
    }
}

/// What a capture calls while it runs, on threads of Windows. Both must return
/// at once and may not panic.
pub(super) struct Events {
    /// There is a new frame.
    pub(super) arrived: Box<dyn Fn() + Send>,
    /// The window or the display is gone. No more frames come.
    pub(super) closed: Box<dyn Fn() + Send>,
}

/// A capture. It reads nothing before `run` and ends when this is dropped, on
/// every path.
pub(super) struct Capture {
    pool: Direct3D11CaptureFramePool,
    session: Option<GraphicsCaptureSession>,
    /// Without it nobody would hear that it closed.
    _item: GraphicsCaptureItem,
}

impl Capture {
    pub(super) fn open(
        device: &Device,
        item: &GraphicsCaptureItem,
        [width, height]: [u32; 2],
        Events { arrived, closed }: Events,
    ) -> Result<Self> {
        let size = SizeInt32 {
            Width: i32::try_from(width).map_err(|_| Error::from(E_BOUNDS))?,
            Height: i32::try_from(height).map_err(|_| Error::from(E_BOUNDS))?,
        };
        let format = DirectXPixelFormat::B8G8R8A8UIntNormalized;
        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(&device.winrt()?, format, 2, size)?;
        // Owned from here, so that an error below closes it.
        let mut capture = Self {
            pool,
            session: None,
            _item: item.clone(),
        };
        let session = &*capture.session.insert(capture.pool.CreateCaptureSession(item)?);
        let class = h!("Windows.Graphics.Capture.GraphicsCaptureSession");
        if ApiInformation::IsPropertyPresent(class, h!("IsCursorCaptureEnabled"))? {
            // A cursor in the picture would make two equal windows differ.
            session.SetIsCursorCaptureEnabled(false)?;
        }
        capture.pool.FrameArrived(&TypedEventHandler::new(move |_, _| {
            arrived();
            Ok(())
        }))?;
        item.Closed(&TypedEventHandler::new(move |_, _| {
            closed();
            Ok(())
        }))?;
        Ok(capture)
    }

    /// From here on frames come, and Windows shows its border.
    pub(super) fn run(&self) -> Result<()> {
        self.session.as_ref().ok_or(Error::from(E_POINTER))?.StartCapture()
    }

    /// The oldest waiting frame, if there is one.
    pub(super) fn next(&self) -> Result<Option<Frame>> {
        match self.pool.TryGetNextFrame() {
            Ok(frame) => Ok(Some(Frame(frame))),
            // The bindings report "no object" as an error without a code.
            Err(error) if error.code().is_ok() => Ok(None),
            Err(error) => Err(error),
        }
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        if let Some(session) = self.session.take() {
            let _ = session.Close();
        }
        // Also ends the arrival calls.
        let _ = self.pool.Close();
    }
}

/// One frame. It takes up one of two buffers until it is dropped.
pub(super) struct Frame(Direct3D11CaptureFrame);

impl Frame {
    pub(super) fn size(&self) -> Result<Option<[u32; 2]>> {
        Ok(sides(self.0.ContentSize()?))
    }

    /// When the compositor made it, in nanoseconds of the performance counter.
    pub(super) fn time_ns(&self) -> Result<u64> {
        let ticks = u64::try_from(self.0.SystemRelativeTime()?.Duration).unwrap_or(0);
        Ok(ticks.saturating_mul(100))
    }
}

impl Drop for Frame {
    fn drop(&mut self) {
        let _ = self.0.Close();
    }
}

/// Memory both the graphics card and we can read, for one size.
pub(super) struct Readback {
    texture: ID3D11Texture2D,
    size: [u32; 2],
}

impl Readback {
    pub(super) fn new(device: &Device, size: [u32; 2]) -> Result<Self> {
        let shape = D3D11_TEXTURE2D_DESC {
            Width: size[0],
            Height: size[1],
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_STAGING,
            BindFlags: 0,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            MiscFlags: 0,
        };
        let mut texture = None;
        // SAFETY: a complete description and one exclusive, valid result.
        unsafe { device.native.CreateTexture2D(&shape, None, Some(&mut texture)) }?;
        let texture = texture.ok_or(Error::from(E_POINTER))?;
        Ok(Self { texture, size })
    }

    /// Starts copying the part of the frame whose upper left pixel is `corner`.
    pub(super) fn copy(&mut self, device: &Device, frame: &Frame, corner: [u32; 2]) -> Result<()> {
        let access: IDirect3DDxgiInterfaceAccess = frame.0.Surface()?.cast()?;
        // SAFETY: an owned object. The result is owned and of the type asked for.
        let source: ID3D11Texture2D = unsafe { access.GetInterface() }?;
        self.copy_texture(device, &source, corner)
    }

    fn copy_texture(&mut self, device: &Device, source: &ID3D11Texture2D, [left, top]: [u32; 2]) -> Result<()> {
        let mut shape = D3D11_TEXTURE2D_DESC::default();
        // SAFETY: one exclusive, valid buffer.
        unsafe { source.GetDesc(&mut shape) };
        let end = |start: u32, length: u32, limit: u32| start.checked_add(length).filter(|end| *end <= limit);
        let area = (
            end(left, self.size[0], shape.Width),
            end(top, self.size[1], shape.Height),
        );
        // Direct3D ignores a wrong copy without a word, which would leave an
        // old or black picture.
        let ((Some(right), Some(bottom)), DXGI_FORMAT_B8G8R8A8_UNORM) = (area, shape.Format) else {
            return Err(Error::from(E_BOUNDS));
        };
        let part = D3D11_BOX {
            left,
            top,
            front: 0,
            right,
            bottom,
            back: 1,
        };
        // SAFETY: two textures of this device with the same format. The box
        // lies inside the first and fits the second.
        unsafe {
            device
                .context
                .CopySubresourceRegion(&self.texture, 0, 0, 0, 0, source, 0, Some(&part));
            device.context.Flush();
        }
        Ok(())
    }

    /// The copied pixels. `None` while the graphics card is still copying.
    pub(super) fn map<'a>(&'a mut self, device: &'a Device) -> Result<Option<Mapped<'a>>> {
        let mut data = D3D11_MAPPED_SUBRESOURCE::default();
        let flags = D3D11_MAP_FLAG_DO_NOT_WAIT.0 as u32;
        // SAFETY: a readable texture of this device that is not mapped, since
        // `Mapped` borrows it, and one exclusive, valid result.
        match unsafe {
            device
                .context
                .Map(&self.texture, 0, D3D11_MAP_READ, flags, Some(&mut data))
        } {
            Ok(()) => {}
            Err(error) if error.code() == DXGI_ERROR_WAS_STILL_DRAWING => return Ok(None),
            Err(error) => return Err(error),
        }
        let mapped = Mapped {
            texture: &self.texture,
            context: &device.context,
            size: self.size,
            data,
        };
        // Checked once here, so that a row is always inside the memory.
        if mapped.data.pData.is_null() || (mapped.data.RowPitch as usize) < mapped.width() {
            return Err(Error::from(E_POINTER));
        }
        Ok(Some(mapped))
    }
}

/// Pixels of a `Readback`, given back when dropped.
pub(super) struct Mapped<'a> {
    texture: &'a ID3D11Texture2D,
    context: &'a ID3D11DeviceContext,
    size: [u32; 2],
    data: D3D11_MAPPED_SUBRESOURCE,
}

impl Mapped<'_> {
    fn width(&self) -> usize {
        self.size[0] as usize * 4
    }

    /// Rows from top to bottom, four bytes for each pixel, without padding.
    pub(super) fn rows(&self) -> impl Iterator<Item = &[u8]> {
        let start = self.data.pData.cast::<u8>().cast_const();
        (0..self.size[1] as usize).map(move |row| {
            // SAFETY: Windows mapped as many rows as the texture has, each
            // `RowPitch` bytes after the last and at least `width` long. The
            // memory stays mapped and unchanged while `self` is borrowed.
            unsafe { std::slice::from_raw_parts(start.add(row * self.data.RowPitch as usize), self.width()) }
        })
    }
}

impl Drop for Mapped<'_> {
    fn drop(&mut self) {
        // SAFETY: mapped by `Readback::map` and given back once.
        unsafe { self.context.Unmap(self.texture, 0) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Direct3D11::{D3D11_SUBRESOURCE_DATA, D3D11_USAGE_DEFAULT};

    /// Pixel (x, y) holds x, y, 7 and 255.
    fn texture(device: &Device, [width, height]: [u32; 2]) -> ID3D11Texture2D {
        let pixels: Vec<u8> = (0..height)
            .flat_map(|y| (0..width).flat_map(move |x| [x as u8, y as u8, 7, 255]))
            .collect();
        let shape = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            ..Default::default()
        };
        let data = D3D11_SUBRESOURCE_DATA {
            pSysMem: pixels.as_ptr().cast(),
            SysMemPitch: width * 4,
            SysMemSlicePitch: 0,
        };
        let mut made = None;
        // SAFETY: the pixels outlive the call and are as long as described.
        unsafe { device.native.CreateTexture2D(&shape, Some(&data), Some(&mut made)) }.unwrap();
        made.unwrap()
    }

    /// The only graphics test that needs no compositor. Direct3D itself must
    /// work: a machine without it cannot say anything about this code.
    #[test]
    fn a_part_of_a_texture_is_read_back_row_by_row() {
        let _apartment = Apartment::enter().unwrap();
        let device = Device::new().unwrap();
        assert!(device.alive());
        let source = texture(&device, [70, 50]);
        // An odd width gives rows with padding at the end.
        let mut readback = Readback::new(&device, [13, 9]).unwrap();
        for corner in [[0, 0], [57, 41], [5, 3]] {
            readback.copy_texture(&device, &source, corner).unwrap();
            let end = std::time::Instant::now() + std::time::Duration::from_secs(10);
            loop {
                if let Some(mapped) = readback.map(&device).unwrap() {
                    let rows: Vec<_> = mapped.rows().collect();
                    assert_eq!(rows.len(), 9);
                    for (y, row) in rows.into_iter().enumerate() {
                        assert_eq!(row.len(), 52);
                        for (x, pixel) in row.as_chunks::<4>().0.iter().enumerate() {
                            let [left, top] = corner;
                            assert_eq!(*pixel, [(left as usize + x) as u8, (top as usize + y) as u8, 7, 255]);
                        }
                    }
                    break;
                }
                assert!(std::time::Instant::now() < end);
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
        }
        for outside in [[58, 0], [0, 42], [u32::MAX, 0]] {
            assert!(readback.copy_texture(&device, &source, outside).is_err());
        }
    }
}
