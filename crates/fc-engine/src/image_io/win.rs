//! Windows Imaging Component.

use super::*;
use windows::Win32::Foundation::GENERIC_READ;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::StructuredStorage::{PROPVARIANT, PropVariantClear, PropVariantToUInt32};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::core::{HSTRING, w};

pub fn decode(path: &Path, apply_orientation: bool, index: usize) -> Result<Picture> {
    unsafe {
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let decoder = factory.CreateDecoderFromFilename(
            &HSTRING::from(path),
            None,
            GENERIC_READ,
            WICDecodeMetadataCacheOnDemand,
        )?;
        let frame = decoder.GetFrame(index as u32)?;
        let converter = factory.CreateFormatConverter()?;
        converter.Initialize(
            &frame,
            &GUID_WICPixelFormat32bppRGBA,
            WICBitmapDitherTypeNone,
            None,
            0.0,
            WICBitmapPaletteTypeCustom,
        )?;

        let (mut width, mut height) = (0, 0);
        converter.GetSize(&mut width, &mut height)?;
        let stride = width.checked_mul(4).context("image is too large")?;
        let total = stride as u64 * height as u64;
        if total == 0 || total > u32::MAX as u64 {
            bail!("invalid image size");
        }
        let mut pixels = vec![0u8; total as usize];
        converter.CopyPixels(std::ptr::null(), stride, &mut pixels)?;

        let image = image::RgbaImage::from_raw(width, height, pixels).context("invalid image size")?;
        let mut image = DynamicImage::from(image);
        if !has_transparency(&image) {
            image = image.into_rgb8().into();
        }
        if apply_orientation {
            image.apply_orientation(orientation(&frame).unwrap_or(Orientation::NoTransforms));
        }
        Ok(Picture { image, icc: color_profile(&factory, &frame), exif: None, sampling: None })
    }
}

unsafe fn orientation(frame: &IWICBitmapFrameDecode) -> Option<Orientation> {
    unsafe {
        let reader = frame.GetMetadataQueryReader().ok()?;
        let mut value = PROPVARIANT::default();
        reader.GetMetadataByName(w!("System.Photo.Orientation"), &mut value).ok()?;
        let number = PropVariantToUInt32(&value).ok();
        let _ = PropVariantClear(&mut value);
        Orientation::from_exif(number? as u8)
    }
}

unsafe fn color_profile(factory: &IWICImagingFactory, frame: &IWICBitmapFrameDecode) -> Option<Vec<u8>> {
    unsafe {
        let mut count = 0;
        frame.GetColorContexts(&mut [], &mut count).ok()?;
        let mut contexts = Vec::new();
        for _ in 0..count {
            contexts.push(Some(factory.CreateColorContext().ok()?));
        }
        frame.GetColorContexts(&mut contexts, &mut count).ok()?;
        contexts.into_iter().flatten().find_map(|context| {
            if context.GetType().ok()? != WICColorContextProfile {
                return None;
            }
            let mut size = 0;
            context.GetProfileBytes(&mut [], &mut size).ok()?;
            let mut profile = vec![0; size as usize];
            context.GetProfileBytes(&mut profile, &mut size).ok()?;
            (!profile.is_empty()).then_some(profile)
        })
    }
}
