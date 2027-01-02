//! hayro, bộ vẽ PDF viết bằng Rust: Linux không có bộ vẽ nào chắc chắn có sẵn.

use std::path::Path;
use std::sync::Arc;

use anyhow::{Context, Result, anyhow, bail};
use fc_model::programs;
use hayro::hayro_interpret::InterpreterSettings;
use hayro::hayro_interpret::font::{FontData, FontQuery};
use hayro::hayro_interpret::hayro_cmap::CidFamily;
use hayro::hayro_syntax::Pdf;
use hayro::vello_cpu::color::palette::css::WHITE;
use hayro::{PixmapSettings, RenderCache, RenderSettings, render};

use super::DPI;
use crate::image_io::Picture;

pub struct Document(Pdf);

impl Document {
    pub fn open(path: &Path) -> Result<Self> {
        let data = std::fs::read(path).with_context(|| path.display().to_string())?;
        Ok(Document(guarded(|| Pdf::new(data))?.map_err(|_| anyhow!("cannot open the PDF (damaged or password protected)"))?))
    }

    pub fn page_count(&self) -> Result<usize> {
        Ok(self.0.pages().len())
    }

    pub fn render(&self, index: usize, scale: f32) -> Result<Picture> {
        let page = self.0.pages().get(index).with_context(|| format!("the PDF has no page {}", index + 1))?;
        // Kích thước trang tính theo 1/72 inch.
        let (across, down) = page.render_dimensions();
        let scale = if scale > 0.0 { scale as f64 } else { 1.0 };
        let pixels = |length: f32| (length as f64 / 72.0 * DPI * scale).round().max(1.0);
        let (width, height) = (pixels(across), pixels(down));
        if !(width <= 30_000.0 && height <= 30_000.0) {
            bail!("PDF page is too large ({width}x{height})");
        }
        let settings = InterpreterSettings { font_resolver: Arc::new(font), ..Default::default() };
        // Bộ vẽ bỏ phần lẻ của kích thước, nên thêm một chút cho khỏi hụt một điểm ảnh.
        let size = PixmapSettings { x_scale: (width as f32 + 0.01) / across, y_scale: (height as f32 + 0.01) / down, bg_color: WHITE };
        let pixmap = guarded(|| render(page, &RenderCache::new(), &settings, &RenderSettings::default(), &size))?;
        let (width, height) = (pixmap.width() as u32, pixmap.height() as u32);
        let rgb = pixmap.data_as_u8_slice().chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]).collect();
        Ok(Picture::new(image::RgbImage::from_raw(width, height, rgb).context("invalid image size")?.into()))
    }
}

/// File hỏng có thể làm bộ đọc dừng đột ngột; chỉ file ấy lỗi, ứng dụng vẫn chạy.
fn guarded<T>(work: impl FnOnce() -> T) -> Result<T> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(work)).map_err(|_| anyhow!("cannot read the PDF (damaged)"))
}

/// Font cho chữ mà file không nhúng font: chữ Hán, Nhật, Hàn lấy của máy, còn lại có sẵn trong bộ vẽ.
fn font(query: &FontQuery) -> Option<(FontData, u32)> {
    let wanted = match query {
        FontQuery::Standard(font) => return Some(font.get_font_data()),
        FontQuery::Fallback(wanted) => wanted,
    };
    let language = wanted.character_collection.as_ref().and_then(|c| match c.family {
        CidFamily::AdobeGB1 => Some("zh-cn"),
        CidFamily::AdobeCNS1 => Some("zh-tw"),
        CidFamily::AdobeJapan1 => Some("ja"),
        CidFamily::AdobeKorea1 => Some("ko"),
        _ => None,
    });
    let own = language.and_then(|language| {
        let (file, index) = programs::font(&format!("sans:lang={language}{}", if wanted.is_bold { ":bold" } else { "" }))?;
        Some((Arc::new(std::fs::read(file).ok()?) as FontData, index))
    });
    own.or_else(|| Some(wanted.pick_standard_font().get_font_data()))
}
