//! JPEG through the Windows Imaging Component, which every Windows has.
use super::{jfif, pixels::Bgr, Refused, Result};
use windows::{
    core::{w, PCWSTR, PWSTR},
    Win32::{
        Foundation::{HGLOBAL, RPC_E_CHANGED_MODE},
        Graphics::Imaging::{
            CLSID_WICImagingFactory, GUID_ContainerFormatJpeg, GUID_VendorMicrosoftBuiltIn,
            GUID_WICPixelFormat24bppBGR, IWICBitmapEncoder, IWICBitmapFrameEncode, IWICImagingFactory,
            WICBitmapEncoderNoCache, WICJpegYCrCbSubsampling420,
        },
        System::{
            Com::{
                CoCreateInstance, CoInitializeEx, CoUninitialize, IStream,
                StructuredStorage::{CreateStreamOnHGlobal, IPropertyBag2, PROPBAG2},
                CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, STREAM_SEEK_END, STREAM_SEEK_SET,
            },
            Variant::VARIANT,
        },
    },
};

/// COM for one call, on whatever thread that is.
struct Com {
    entered: bool,
}

impl Com {
    fn enter() -> Result<Self> {
        // SAFETY: no pointers. Drop undoes it on this thread, as Codec cannot leave it.
        let entered = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        if entered.is_err() && entered != RPC_E_CHANGED_MODE {
            return Err(Refused::Codec);
        }
        // A thread with another kind of apartment keeps it, and WIC runs in
        // both kinds. That call entered nothing, so there is nothing to undo.
        Ok(Self {
            entered: entered.is_ok(),
        })
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.entered {
            // SAFETY: balances the one successful call in `enter`.
            unsafe { CoUninitialize() }
        }
    }
}

/// Fields go in this order, so the factory is gone before COM is left. The
/// factory also keeps the value on its thread.
pub(super) struct Codec {
    factory: IWICImagingFactory,
    _com: Com,
}

impl Codec {
    pub(super) fn open() -> Result<Self> {
        let com = Com::enter()?;
        // SAFETY: COM is ready on this thread for as long as `com` lives.
        let factory = unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }
            .map_err(|_| Refused::Codec)?;
        Ok(Self { factory, _com: com })
    }

    /// None if the picture has more than `most` bytes at this quality.
    pub(super) fn jpeg(&self, picture: &Bgr, quality: u8, most: usize) -> Result<Option<Vec<u8>>> {
        let Some(bytes) = self.write(picture, quality, most).map_err(|_| Refused::Codec)? else {
            return Ok(None);
        };
        jfif::plain(&bytes, picture.size).map(Some).ok_or(Refused::Codec)
    }

    fn write(&self, picture: &Bgr, quality: u8, most: usize) -> windows::core::Result<Option<Vec<u8>>> {
        let [width, height] = picture.size;
        // SAFETY: every interface is a local of this call and every pointer
        // is to a live value. WritePixels reads `height` rows of three bytes
        // a pixel, which is the exact length of the data.
        unsafe {
            let stream = CreateStreamOnHGlobal(HGLOBAL::default(), true)?;
            let (encoder, frame, options) = self.begin(&stream, quality)?;
            frame.Initialize(&options)?;
            frame.SetSize(width, height)?;
            frame.SetResolution(96., 96.)?;
            let mut format = GUID_WICPixelFormat24bppBGR;
            frame.SetPixelFormat(&mut format)?;
            if format != GUID_WICPixelFormat24bppBGR {
                return Err(windows::core::Error::empty());
            }
            frame.WritePixels(height, width * 3, &picture.data)?;
            frame.Commit()?;
            encoder.Commit()?;
            read(&stream, most)
        }
    }

    /// An encoder with one empty frame and the options for it.
    fn begin(
        &self,
        stream: &IStream,
        quality: u8,
    ) -> windows::core::Result<(IWICBitmapEncoder, IWICBitmapFrameEncode, IPropertyBag2)> {
        let (mut frame, mut options) = (None, None);
        // SAFETY: the stream is alive, and the encoder keeps its own hold on
        // it. The two locals are empty and take what the encoder makes.
        let encoder = unsafe {
            // Prefers Windows' own encoder to another one that is installed.
            let encoder = self
                .factory
                .CreateEncoder(&GUID_ContainerFormatJpeg, &GUID_VendorMicrosoftBuiltIn)?;
            encoder.Initialize(stream, WICBitmapEncoderNoCache)?;
            encoder.CreateNewFrame(&mut frame, &mut options)?;
            encoder
        };
        let (Some(frame), Some(options)) = (frame, options) else {
            return Err(windows::core::Error::empty());
        };
        choose(&options, quality)?;
        Ok((encoder, frame, options))
    }
}

const QUALITY: PCWSTR = w!("ImageQuality");
const COLOR: PCWSTR = w!("JpegYCrCbSubsampling");

/// The quality, and color at half the size, as Pillow writes it at any quality.
fn choose(options: &IPropertyBag2, quality: u8) -> windows::core::Result<()> {
    let quality = VARIANT::from(f32::from(quality.min(100)) / 100.);
    let color = VARIANT::from(WICJpegYCrCbSubsampling420.0 as u8);
    for (name, value) in [(QUALITY, quality), (COLOR, color)] {
        // SAFETY: one option and one value, both alive for the call.
        unsafe { options.Write(1, &option(name), &value) }?;
    }
    Ok(())
}

// The name is only read, though its type allows more.
fn option(name: PCWSTR) -> PROPBAG2 {
    PROPBAG2 {
        pstrName: PWSTR(name.0.cast_mut()),
        ..Default::default()
    }
}

/// Looks at the length first, so that a picture over the limit is never copied.
fn read(stream: &IStream, most: usize) -> windows::core::Result<Option<Vec<u8>>> {
    let mut length = 0u64;
    // SAFETY: the stream is alive and writes one number through the pointer.
    unsafe { stream.Seek(0, STREAM_SEEK_END, Some(&mut length)) }?;
    let Some(length) = usize::try_from(length).ok().filter(|length| *length <= most) else {
        return Ok(None);
    };
    let wanted = u32::try_from(length)?;
    let mut bytes = vec![0; length];
    let mut got = 0;
    // SAFETY: the buffer has room for the `wanted` bytes that are asked for.
    unsafe {
        stream.Seek(0, STREAM_SEEK_SET, None)?;
        stream.Read(bytes.as_mut_ptr().cast(), wanted, Some(&mut got)).ok()?;
    }
    if got != wanted {
        return Err(windows::core::Error::empty());
    }
    Ok(Some(bytes))
}

#[cfg(test)]
impl Codec {
    /// The quality and the color choice as the encoder has stored them.
    pub(super) fn chosen(&self, quality: u8) -> windows::core::Result<(f32, u8)> {
        use windows::Win32::System::Variant::{VT_R4, VT_UI1};
        // SAFETY: as in `write`. Read gets one value and one result to fill.
        unsafe {
            let stream = CreateStreamOnHGlobal(HGLOBAL::default(), true)?;
            let (_encoder, _frame, options) = self.begin(&stream, quality)?;
            let stored = |name| {
                let (mut value, mut result) = (VARIANT::default(), Default::default());
                options.Read(1, &option(name), None, &mut value, &mut result)?;
                result.ok().map(|()| value)
            };
            let [quality, color] = [stored(QUALITY)?, stored(COLOR)?];
            // The types that Windows documents for these two options.
            assert_eq!((quality.vt(), color.vt()), (VT_R4, VT_UI1));
            let [quality, color] = [quality, color].map(|v| v.Anonymous.Anonymous.Anonymous.clone());
            Ok((quality.fltVal, color.bVal))
        }
    }

    /// What a reader of the JPEG sees, through Windows' own decoder.
    pub(super) fn decode(&self, jpeg: &[u8]) -> windows::core::Result<Bgr> {
        use windows::Win32::Graphics::Imaging::{
            WICBitmapDitherTypeNone, WICBitmapPaletteTypeCustom, WICDecodeMetadataCacheOnDemand,
        };
        // SAFETY: as in `write`. CopyPixels gets a buffer for every row.
        unsafe {
            let stream = CreateStreamOnHGlobal(HGLOBAL::default(), true)?;
            stream
                .Write(jpeg.as_ptr().cast(), u32::try_from(jpeg.len())?, None)
                .ok()?;
            stream.Seek(0, STREAM_SEEK_SET, None)?;
            let decoder =
                self.factory
                    .CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)?;
            assert_eq!(decoder.GetFrameCount()?, 1);
            let converter = self.factory.CreateFormatConverter()?;
            converter.Initialize(
                &decoder.GetFrame(0)?,
                &GUID_WICPixelFormat24bppBGR,
                WICBitmapDitherTypeNone,
                None,
                0.,
                WICBitmapPaletteTypeCustom,
            )?;
            let mut size = [0; 2];
            let [width, height] = &mut size;
            converter.GetSize(width, height)?;
            let mut data = vec![0; size[0] as usize * size[1] as usize * 3];
            converter.CopyPixels(std::ptr::null(), size[0] * 3, &mut data)?;
            Ok(Bgr { data, size })
        }
    }
}
