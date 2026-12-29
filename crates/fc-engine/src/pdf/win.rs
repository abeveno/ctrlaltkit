//! Windows.Data.Pdf.

use std::path::Path;

use anyhow::{Context, Result, bail};
use windows::Data::Pdf::{PdfDocument, PdfPageRenderOptions};
use windows::Graphics::Imaging::BitmapEncoder;
use windows::Storage::StorageFile;
use windows::Storage::Streams::{DataReader, InMemoryRandomAccessStream};
use windows::core::HSTRING;

use super::DPI;
use crate::image_io::Picture;

pub struct Document(PdfDocument);

impl Document {
    /// COM phải được khởi tạo trên luồng gọi.
    pub fn open(path: &Path) -> Result<Self> {
        // WinRT không nhận đường dẫn tương đối hoặc có dấu "/".
        let path = std::path::absolute(path)?;
        let file = StorageFile::GetFileFromPathAsync(&HSTRING::from(path.as_path()))?.get()?;
        let document = PdfDocument::LoadFromFileAsync(&file)?
            .get()
            .context("cannot open the PDF (damaged or password protected)")?;
        Ok(Document(document))
    }

    pub fn page_count(&self) -> Result<usize> {
        Ok(self.0.PageCount()? as usize)
    }

    pub fn render(&self, index: usize, scale: f32) -> Result<Picture> {
        let page = self.0.GetPage(index as u32)?;
        // Kích thước trang tính theo 1/96 inch.
        let size = page.Size()?;
        let scale = if scale > 0.0 { scale as f64 } else { 1.0 };
        let pixels = |length: f32| (length as f64 / 96.0 * DPI * scale).round().max(1.0);
        let (width, height) = (pixels(size.Width), pixels(size.Height));
        if width > 30_000.0 || height > 30_000.0 {
            bail!("PDF page is too large ({width}x{height})");
        }

        let options = PdfPageRenderOptions::new()?;
        options.SetDestinationWidth(width as u32)?;
        options.SetDestinationHeight(height as u32)?;
        // BMP không nén nên nhanh hơn PNG khi chỉ dùng tạm trong bộ nhớ.
        options.SetBitmapEncoderId(BitmapEncoder::BmpEncoderId()?)?;

        let stream = InMemoryRandomAccessStream::new()?;
        page.RenderWithOptionsToStreamAsync(&stream, &options)?.get()?;
        let length = u32::try_from(stream.Size()?).context("PDF page is too large")?;
        let reader = DataReader::CreateDataReader(&stream.GetInputStreamAt(0)?)?;
        reader.LoadAsync(length)?.get()?;
        let mut bytes = vec![0; length as usize];
        reader.ReadBytes(&mut bytes)?;

        let image = image::load_from_memory_with_format(&bytes, image::ImageFormat::Bmp)?;
        Ok(Picture::new(image.into_rgb8().into()))
    }
}
