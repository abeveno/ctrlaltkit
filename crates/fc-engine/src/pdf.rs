//! PDF: vẽ trang bằng Windows.Data.Pdf (có sẵn trong Windows) và ghi PDF từ ảnh.

use std::io::Write;
use std::path::Path;

use anyhow::{Context, Result, bail};
use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::{DynamicImage, GenericImageView, ImageEncoder};
use windows::Data::Pdf::{PdfDocument, PdfPageRenderOptions};
use windows::Graphics::Imaging::BitmapEncoder;
use windows::Storage::StorageFile;
use windows::Storage::Streams::{DataReader, InMemoryRandomAccessStream};
use windows::core::HSTRING;

use crate::image_io::{Picture, flatten, is_gray};
use crate::jpeg;

/// Độ phân giải mặc định, giống bản gốc.
const DPI: f64 = 200.0;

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

struct Embedded {
    width: u32,
    height: u32,
    gray: bool,
    filter: &'static str,
    data: Vec<u8>,
}

/// Ghi một trang PDF chứa ảnh. JPEG được nhúng nguyên vẹn, ảnh khác được nén không mất dữ liệu.
pub fn write_image(source: Option<&Path>, picture: &Picture, output: &Path) -> Result<()> {
    let embedded = match source.and_then(|path| jpeg_passthrough(path, &picture.image)) {
        Some(embedded) => embedded,
        None => deflate(&picture.image)?,
    };
    write_pages(&[embedded], output)
}

/// Mỗi ảnh thành một trang.
pub fn write_images<'a>(images: impl IntoIterator<Item = &'a DynamicImage>, output: &Path) -> Result<()> {
    let pages = images.into_iter().map(deflate).collect::<Result<Vec<_>>>()?;
    write_pages(&pages, output)
}

fn write_pages(pages: &[Embedded], output: &Path) -> Result<()> {
    let mut pdf: Vec<u8> = Vec::with_capacity(pages.iter().map(|p| p.data.len()).sum::<usize>() + 4096);
    let mut offsets = Vec::new();
    pdf.extend(b"%PDF-1.5\n%\xE2\xE3\xCF\xD3\n");
    let mut object = |head: String, stream: Option<&[u8]>| {
        offsets.push(pdf.len());
        pdf.extend(format!("{} 0 obj\n{head}\n", offsets.len()).as_bytes());
        if let Some(stream) = stream {
            pdf.extend(b"stream\n");
            pdf.extend(stream);
            pdf.extend(b"\nendstream\n");
        }
        pdf.extend(b"endobj\n");
    };
    // Đối tượng 1 là danh mục, 2 là danh sách trang; mỗi trang chiếm ba đối tượng tiếp theo.
    let kids: String = (0..pages.len()).map(|i| format!("{} 0 R ", 3 + i * 3)).collect();
    object("<< /Type /Catalog /Pages 2 0 R >>".into(), None);
    object(format!("<< /Type /Pages /Kids [{}] /Count {} >>", kids.trim_end(), pages.len()), None);
    for (index, embedded) in pages.iter().enumerate() {
        let first = 3 + index * 3;
        let page_width = embedded.width as f64 * 72.0 / DPI;
        let page_height = embedded.height as f64 * 72.0 / DPI;
        let color_space = if embedded.gray { "/DeviceGray" } else { "/DeviceRGB" };
        let colors = if embedded.gray { 1 } else { 3 };
        let parameters = if embedded.filter == "/FlateDecode" {
            format!(
                " /DecodeParms << /Predictor 15 /Colors {colors} /BitsPerComponent 8 /Columns {} >>",
                embedded.width
            )
        } else {
            String::new()
        };
        let content = format!("q {page_width:.3} 0 0 {page_height:.3} 0 0 cm /Im0 Do Q");
        object(
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {page_width:.3} {page_height:.3}] \
                 /Resources << /XObject << /Im0 {} 0 R >> >> /Contents {} 0 R >>",
                first + 1,
                first + 2
            ),
            None,
        );
        object(
            format!(
                "<< /Type /XObject /Subtype /Image /Width {} /Height {} /ColorSpace {color_space} \
                 /BitsPerComponent 8 /Filter {}{parameters} /Length {} >>",
                embedded.width,
                embedded.height,
                embedded.filter,
                embedded.data.len()
            ),
            Some(&embedded.data),
        );
        object(format!("<< /Length {} >>", content.len()), Some(content.as_bytes()));
    }

    let xref = pdf.len();
    pdf.extend(format!("xref\n0 {}\n0000000000 65535 f \n", offsets.len() + 1).as_bytes());
    for offset in &offsets {
        pdf.extend(format!("{offset:010} 00000 n \n").as_bytes());
    }
    pdf.extend(
        format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", offsets.len() + 1).as_bytes(),
    );

    let mut file = std::fs::File::options().write(true).create_new(true).open(output)?;
    file.write_all(&pdf)?;
    Ok(())
}

/// Chỉ dùng được khi ảnh không bị xoay hay đổi kích thước, và là JPEG xám hoặc YCbCr 8 bit.
fn jpeg_passthrough(path: &Path, image: &DynamicImage) -> Option<Embedded> {
    let data = std::fs::read(path).ok()?;
    let header = jpeg::parse_header(&data)?;
    let gray = match header.components {
        1 => true,
        3 => false,
        _ => return None,
    };
    if header.bits != 8 || header.rotated || (header.width, header.height) != image.dimensions() {
        return None;
    }
    Some(Embedded { width: header.width, height: header.height, gray, filter: "/DCTDecode", data })
}

/// Dữ liệu IDAT của PNG chính là luồng FlateDecode với bộ dự đoán PNG mà PDF hỗ trợ.
fn deflate(image: &DynamicImage) -> Result<Embedded> {
    let (width, height) = image.dimensions();
    let gray = is_gray(image);
    let mut png = Vec::new();
    let encoder = PngEncoder::new_with_quality(&mut png, CompressionType::Default, FilterType::Adaptive);
    if gray {
        encoder.write_image(image.to_luma8().as_raw(), width, height, image::ExtendedColorType::L8)?;
    } else {
        encoder.write_image(flatten(image).as_raw(), width, height, image::ExtendedColorType::Rgb8)?;
    }

    let mut data = Vec::with_capacity(png.len());
    let mut position = 8;
    while position + 8 <= png.len() {
        let length = u32::from_be_bytes(png[position..position + 4].try_into()?) as usize;
        if &png[position + 4..position + 8] == b"IDAT" {
            data.extend(&png[position + 8..position + 8 + length]);
        }
        position += 12 + length;
    }
    Ok(Embedded { width, height, gray, filter: "/FlateDecode", data })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::ComGuard;
    use image::{Rgb, RgbImage};

    /// Ghi PDF rồi để Windows vẽ lại: kiểm tra cả bộ ghi lẫn bộ đọc.
    #[test]
    fn image_to_pdf_and_back() {
        let _com = ComGuard::multithreaded();
        let folder = tempfile::tempdir().unwrap();
        let image: DynamicImage = RgbImage::from_fn(200, 100, |x, _| {
            if x < 100 { Rgb([255, 0, 0]) } else { Rgb([0, 0, 255]) }
        })
        .into();
        let jpeg = folder.path().join("ảnh.jpg");
        image.save(&jpeg).unwrap();

        for (name, source) in [("lossless.pdf", None), ("nhúng.pdf", Some(jpeg.as_path()))] {
            let path = folder.path().join(name);
            write_image(source, &Picture::new(image.clone()), &path).unwrap();
            let raw = std::fs::read(&path).unwrap();
            let expected: &[u8] = if source.is_some() { b"/DCTDecode" } else { b"/FlateDecode" };
            assert!(raw.windows(expected.len()).any(|w| w == expected), "{name}");

            let document = Document::open(&path).unwrap();
            assert_eq!(document.page_count().unwrap(), 1);
            let page = document.render(0, 1.0).unwrap().image.to_rgb8();
            assert_eq!(page.dimensions(), (200, 100), "{name}");
            let (left, right) = (page.get_pixel(20, 50).0, page.get_pixel(180, 50).0);
            assert!(left[0] > 240 && left[2] < 15, "{name}: {left:?}");
            assert!(right[2] > 240 && right[0] < 15, "{name}: {right:?}");
        }
    }
}
