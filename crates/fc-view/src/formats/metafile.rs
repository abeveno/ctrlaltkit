//! WMF và EMF (cả EMF+), vẽ bằng GDI+.

use std::io::Read;
use std::path::Path;
use std::sync::OnceLock;

use anyhow::{Context, Result, bail};
use fc_engine::platform::{TemporaryFile, temporary_file};
use image::RgbaImage;
use windows::Win32::Graphics::Gdi::{DeleteEnhMetaFile, GetEnhMetaFileBits, HENHMETAFILE};
use windows::Win32::Graphics::GdiPlus::{
    FlushIntentionSync, GdipCreateBitmapFromScan0, GdipDeleteGraphics, GdipDisposeImage, GdipDrawImageRectI, GdipFlush, GdipGetImageGraphicsContext, GdipGetImageHeight, GdipGetImageWidth, GdipGraphicsClear,
    GdipLoadImageFromFile, GdipSetSmoothingMode, GdiplusStartup, GdiplusStartupInput, GpBitmap, GpGraphics, GpImage, SmoothingModeAntiAlias, Status,
};
use windows::core::HSTRING;

use super::Bytes;
use crate::Pages;

// Crate `windows` thiếu hàm này.
#[link(name = "gdi32")]
unsafe extern "system" {
    fn SetWinMetaFileBits(size: u32, data: *const u8, context: *const std::ffi::c_void, picture: *const std::ffi::c_void) -> HENHMETAFILE;
}

/// 32 bit: xanh lam, lục, đỏ, độ đục.
const ARGB: i32 = 0x26200a;

fn start() -> Result<()> {
    static STATE: OnceLock<i32> = OnceLock::new();
    let state = *STATE.get_or_init(|| {
        let input = GdiplusStartupInput { GdiplusVersion: 1, ..Default::default() };
        let mut token = 0;
        unsafe { GdiplusStartup(&mut token, &input, std::ptr::null_mut()) }.0
    });
    check(Status(state))
}

fn check(status: Status) -> Result<()> {
    if status.0 == 0 { Ok(()) } else { bail!("GDI+ {}", status.0) }
}

struct Metafile {
    image: *mut GpImage,
    size: (f32, f32),
    _file: Option<TemporaryFile>,
}

impl Drop for Metafile {
    fn drop(&mut self) {
        unsafe { GdipDisposeImage(self.image) };
    }
}

impl Pages for Metafile {
    fn count(&self) -> usize {
        1
    }

    fn render(&mut self, _index: usize, scale: f32) -> Result<RgbaImage> {
        let side = |length: f32| (length * scale).round().clamp(1.0, 16_000.0) as u32;
        let (width, height) = (side(self.size.0), side(self.size.1));
        let mut pixels = super::canvas(width, height)?.into_raw();
        unsafe {
            let mut bitmap: *mut GpBitmap = std::ptr::null_mut();
            check(GdipCreateBitmapFromScan0(width as i32, height as i32, width as i32 * 4, ARGB, Some(pixels.as_ptr()), &mut bitmap))?;
            let mut graphics: *mut GpGraphics = std::ptr::null_mut();
            let drawn = (|| {
                check(GdipGetImageGraphicsContext(bitmap.cast(), &mut graphics))?;
                check(GdipGraphicsClear(graphics, 0xffff_ffff))?;
                check(GdipSetSmoothingMode(graphics, SmoothingModeAntiAlias))?;
                check(GdipDrawImageRectI(graphics, self.image, 0, 0, width as i32, height as i32))
            })();
            if !graphics.is_null() {
                GdipFlush(graphics, FlushIntentionSync);
                GdipDeleteGraphics(graphics);
            }
            GdipDisposeImage(bitmap.cast());
            drawn?;
        }
        pixels.chunks_exact_mut(4).for_each(|p| p.swap(0, 2));
        RgbaImage::from_raw(width, height, pixels).context("metafile")
    }

    fn is_vector(&self) -> bool {
        true
    }
}

pub fn open(path: &Path) -> Result<Box<dyn Pages>> {
    start()?;
    let mut data = std::fs::read(path)?;
    let mut file = None;
    let mut keep = |data: &[u8], name: &str| -> Result<std::path::PathBuf> {
        let temporary = TemporaryFile(temporary_file(name));
        std::fs::write(&temporary.0, data)?;
        let place = temporary.0.clone();
        file = Some(temporary);
        Ok(place)
    };
    let mut source = path.to_owned();
    if data.starts_with(&[0x1f, 0x8b]) {
        let mut plain = Vec::new();
        flate2::read::GzDecoder::new(&data[..]).take(1 << 30).read_to_end(&mut plain)?;
        data = plain;
        source = keep(&data, "view.emf")?;
    }
    // WMF không có đầu Aldus thì không ghi kích thước, GDI+ không nhận: đổi sang EMF.
    if !data.starts_with(&[0xd7, 0xcd, 0xc6, 0x9a]) && matches!(Bytes(&data).le16(0)?, 1 | 2) && Bytes(&data).le16(2)? == 9 {
        let converted = unsafe {
            let handle = SetWinMetaFileBits(data.len() as u32, data.as_ptr(), std::ptr::null(), std::ptr::null());
            if handle.is_invalid() {
                bail!("WMF");
            }
            let mut converted = vec![0; GetEnhMetaFileBits(handle, None) as usize];
            GetEnhMetaFileBits(handle, Some(&mut converted));
            let _ = DeleteEnhMetaFile(Some(handle));
            converted
        };
        source = keep(&converted, "view.emf")?;
    }
    unsafe {
        let mut image: *mut GpImage = std::ptr::null_mut();
        check(GdipLoadImageFromFile(&HSTRING::from(source.as_path()), &mut image))?;
        let mut metafile = Metafile { image, size: (0.0, 0.0), _file: file };
        let (mut width, mut height) = (0, 0);
        check(GdipGetImageWidth(image, &mut width))?;
        check(GdipGetImageHeight(image, &mut height))?;
        if width == 0 || height == 0 {
            bail!("metafile: no size");
        }
        // Đơn vị bên trong tuỳ file, nên chỉ giữ tỉ lệ khi kích thước quá khác màn hình.
        let (width, height) = (width as f32, height as f32);
        let longest = width.max(height);
        let factor = if longest > 1600.0 { 1600.0 / longest } else if longest < 200.0 { 200.0 / longest } else { 1.0 };
        metafile.size = (width * factor, height * factor);
        Ok(Box::new(metafile))
    }
}
