//! CoreGraphics, bộ đọc PDF có sẵn trong macOS.

use std::ffi::c_void;
use std::path::Path;
use std::sync::Mutex;

use anyhow::{Context, Result, bail};

use super::DPI;
use crate::image_io::Picture;
use crate::mac::{self, Cf, graphics};

#[repr(C)]
#[derive(Clone, Copy)]
struct Transform([f64; 6]);

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGPDFDocumentCreateWithURL(url: *const c_void) -> *const c_void;
    fn CGPDFDocumentIsUnlocked(document: *const c_void) -> bool;
    fn CGPDFDocumentGetNumberOfPages(document: *const c_void) -> usize;
    fn CGPDFDocumentGetPage(document: *const c_void, number: usize) -> *const c_void;
    fn CGPDFPageGetBoxRect(page: *const c_void, which: i32) -> graphics::Rect;
    fn CGPDFPageGetRotationAngle(page: *const c_void) -> i32;
    fn CGPDFPageGetDrawingTransform(page: *const c_void, which: i32, rect: graphics::Rect, rotate: i32, keep_ratio: bool) -> Transform;
    fn CGContextSetRGBFillColor(context: *const c_void, red: f64, green: f64, blue: f64, alpha: f64);
    fn CGContextFillRect(context: *const c_void, rect: graphics::Rect);
    fn CGContextScaleCTM(context: *const c_void, x: f64, y: f64);
    fn CGContextConcatCTM(context: *const c_void, transform: Transform);
    fn CGContextDrawPDFPage(context: *const c_void, page: *const c_void);
}

/// Phần nhìn thấy của trang (kCGPDFCropBox).
const CROP: i32 = 1;

/// Khoá lại vì CoreGraphics không hứa đọc được một tài liệu từ nhiều luồng cùng lúc.
pub struct Document(Mutex<Cf>);

// SAFETY: tài liệu dùng được từ mọi luồng, miễn là mỗi lúc chỉ một luồng.
unsafe impl Send for Document {}
unsafe impl Sync for Document {}

impl Document {
    pub fn open(path: &Path) -> Result<Self> {
        let url = mac::file_url(&std::path::absolute(path)?).context("invalid path")?;
        let document = unsafe { Cf::new(CGPDFDocumentCreateWithURL(url.as_ptr())) }.filter(|d| unsafe { CGPDFDocumentIsUnlocked(d.as_ptr()) });
        Ok(Document(Mutex::new(document.context("cannot open the PDF (damaged or password protected)")?)))
    }

    pub fn page_count(&self) -> Result<usize> {
        let document = self.0.lock().unwrap_or_else(|e| e.into_inner());
        Ok(unsafe { CGPDFDocumentGetNumberOfPages(document.as_ptr()) })
    }

    pub fn render(&self, index: usize, scale: f32) -> Result<Picture> {
        let document = self.0.lock().unwrap_or_else(|e| e.into_inner());
        // SAFETY: trang thuộc về tài liệu, còn sống trong suốt hàm này.
        unsafe {
            let page = CGPDFDocumentGetPage(document.as_ptr(), index + 1);
            if page.is_null() {
                bail!("the PDF has no page {}", index + 1);
            }
            let size = CGPDFPageGetBoxRect(page, CROP);
            let turned = CGPDFPageGetRotationAngle(page).rem_euclid(180) != 0;
            // Kích thước trang tính theo 1/72 inch.
            let (across, down) = if turned { (size.height, size.width) } else { (size.width, size.height) };
            let scale = if scale > 0.0 { scale as f64 } else { 1.0 };
            let pixels = |length: f64| (length / 72.0 * DPI * scale).round().max(1.0);
            let (width, height) = (pixels(across), pixels(down));
            if !(width <= 30_000.0 && height <= 30_000.0) {
                bail!("PDF page is too large ({width}x{height})");
            }

            let rgba = graphics::paint(width as usize, height as usize, &graphics::srgb()?, |context| {
                CGContextSetRGBFillColor(context, 1.0, 1.0, 1.0, 1.0);
                CGContextFillRect(context, graphics::Rect { x: 0.0, y: 0.0, width, height });
                CGContextScaleCTM(context, width / across, height / down);
                let area = graphics::Rect { x: 0.0, y: 0.0, width: across, height: down };
                CGContextConcatCTM(context, CGPDFPageGetDrawingTransform(page, CROP, area, 0, true));
                CGContextDrawPDFPage(context, page);
            })?;
            let rgb = rgba.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]).collect();
            let image = image::RgbImage::from_raw(width as u32, height as u32, rgb).context("invalid image size")?;
            Ok(Picture::new(image.into()))
        }
    }
}
