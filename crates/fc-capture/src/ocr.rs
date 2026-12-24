//! Đọc chữ trong ảnh bằng bộ OCR có sẵn của Windows 10/11.

use anyhow::{Context, Result, bail};
use image::RgbaImage;
use windows::Globalization::Language;
use windows::Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap};
use windows::Media::Ocr::OcrEngine;
use windows::Storage::Streams::DataWriter;
use windows::core::HSTRING;

/// Mã các ngôn ngữ mà máy đã cài gói OCR, vd. "en-US", "vi".
pub fn languages() -> Vec<String> {
    OcrEngine::AvailableRecognizerLanguages()
        .map(|list| list.into_iter().filter_map(|l| Some(l.LanguageTag().ok()?.to_string())).collect())
        .unwrap_or_default()
}

/// Một từ và khung của nó trên ảnh, tính bằng điểm ảnh.
#[derive(Clone, Debug, PartialEq)]
pub struct Word {
    pub text: String,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

type Reader = fn(&RgbaImage) -> Option<Result<Vec<Vec<Word>>>>;
static READER: std::sync::OnceLock<Reader> = std::sync::OnceLock::new();

/// Bộ đọc khác dùng thay bộ của Windows khi không chỉ định ngôn ngữ. Trả về None nếu nó chưa sẵn sàng.
pub fn set_reader(reader: Reader) {
    let _ = READER.set(reader);
}

pub fn recognize(image: &RgbaImage, language: &str) -> Result<String> {
    let other = READER.get().filter(|_| language.is_empty()).and_then(|read| read(image));
    let lines = other.unwrap_or_else(|| lines(image, language))?;
    Ok(lines.iter().map(|line| line.iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ")).collect::<Vec<_>>().join("\r\n"))
}

/// Các dòng chữ kèm vị trí từng từ. `language` rỗng thì theo ngôn ngữ của người dùng. Gọi trên luồng đã khởi tạo COM.
pub fn lines(image: &RgbaImage, language: &str) -> Result<Vec<Vec<Word>>> {
    let engine = if language.is_empty() {
        OcrEngine::TryCreateFromUserProfileLanguages()
    } else {
        OcrEngine::TryCreateFromLanguage(&Language::CreateLanguage(&HSTRING::from(language))?)
    };
    let engine = engine.context("Windows has no OCR language pack installed (Settings > Time & language > Language)")?;
    let limit = OcrEngine::MaxImageDimension()?.max(1000);

    // Chữ nhỏ trên màn hình nhận dạng tốt hơn nhiều khi phóng to.
    let zoom = if image.width().max(image.height()) * 2 <= limit { 2 } else { 1 };
    let image = if zoom == 2 { crate::effects::resize(image, image.width() * 2, image.height() * 2) } else { image.clone() };
    if image.width() > limit {
        bail!("the image is too wide for text recognition ({} px, maximum {limit})", image.width());
    }

    let mut lines = Vec::new();
    // Ảnh cuộn rất dài thì chia thành từng đoạn, cắt ở hàng trống để không đứt chữ.
    let mut top = 0;
    while top < image.height() {
        let mut bottom = (top + limit).min(image.height());
        if bottom < image.height() {
            let flat = |y: u32| image.rows().nth(y as usize).is_some_and(|row| {
                let mut pixels = row.map(|p| p.0);
                pixels.next().is_none_or(|first| pixels.all(|p| p == first))
            });
            bottom = (top + limit * 3 / 4..bottom).rev().find(|y| flat(*y)).unwrap_or(bottom);
        }
        let part = crate::effects::crop(&image, 0, top, image.width(), bottom - top);
        for line in engine.RecognizeAsync(&software_bitmap(&part)?)?.get()?.Lines()? {
            let word = |w: windows::Media::Ocr::OcrWord| {
                let (area, zoom) = (w.BoundingRect().ok()?, zoom as f32);
                let y = (area.Y + top as f32) / zoom;
                Some(Word { text: w.Text().ok()?.to_string(), x: area.X / zoom, y, width: area.Width / zoom, height: area.Height / zoom })
            };
            lines.push(line.Words()?.into_iter().filter_map(word).collect());
        }
        top = bottom;
    }
    Ok(lines)
}

fn software_bitmap(image: &RgbaImage) -> Result<SoftwareBitmap> {
    let mut bgra = image.as_raw().clone();
    bgra.chunks_exact_mut(4).for_each(|p| p.swap(0, 2));
    let writer = DataWriter::new()?;
    writer.WriteBytes(&bgra)?;
    let buffer = writer.DetachBuffer()?;
    Ok(SoftwareBitmap::CreateCopyFromBuffer(&buffer, BitmapPixelFormat::Bgra8, image.width() as i32, image.height() as i32)?)
}
