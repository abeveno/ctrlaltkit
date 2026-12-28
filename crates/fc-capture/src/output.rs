//! Đưa ảnh ra ngoài: file, clipboard, máy in, email, Office và trình sửa ảnh khác.

use std::io::Cursor;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use fc_engine::image_io::{self, Picture};
use fc_engine::office::{self, OfficeApp};
use fc_engine::platform::{self, ComGuard};
use fc_model::{OutputType, Preset, keys, paths};
use image::{DynamicImage, ImageFormat, RgbaImage};
use windows::Win32::Foundation::{HANDLE, HWND};
use windows::Win32::Graphics::Gdi::{
    BI_BITFIELDS, BITMAPV5HEADER, DIB_RGB_COLORS, DeleteDC, GetDeviceCaps, HALFTONE, HORZRES, LCS_GM_IMAGES, LOGPIXELSX, SRCCOPY,
    SetStretchBltMode, StretchDIBits, VERTRES,
};
use windows::Win32::Storage::Xps::{DOCINFOW, EndDoc, EndPage, StartDocW, StartPage};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::System::Mapi::{MAPI_DIALOG, MAPI_LOGON_UI, MapiFileDescW, MapiMessageW};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock};
use windows::Win32::System::Ole::{CF_DIB, CF_DIBV5, CF_HDROP, CF_UNICODETEXT};
use windows::Win32::UI::Controls::Dialogs::{PD_ALLPAGES, PD_NOPAGENUMS, PD_NOSELECTION, PD_RETURNDC, PRINTDLGW, PrintDlgW};
use windows::Win32::UI::Shell::{DragQueryFileW, HDROP};
use windows::core::{HSTRING, PCWSTR, PWSTR, s, w};

use crate::config::Config;

/// Định dạng lưu được, theo phần mở rộng.
pub const FORMATS: [&str; 10] = ["png", "jpg", "webp", "bmp", "gif", "tiff", "tga", "avif", "ico", "pdf"];

/// Cạnh dài nhất của một trang PDF theo tỉ lệ bề ngang (khổ A4 đứng).
const PAGE_RATIO: f32 = std::f32::consts::SQRT_2;

pub fn save(image: &RgbaImage, path: &Path, quality: u8) -> Result<()> {
    let extension = paths::extension_of(path);
    // Bộ mã hoá không ghi đè, nên ghi ra file tạm cùng thư mục rồi mới thay thế.
    let temporary = path.with_file_name(format!(".fc-{}-{}.{extension}", std::process::id(), stamp()));
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).with_context(|| format!("cannot create {}", parent.display()))?;
    }
    let opaque = image.as_raw().chunks_exact(4).all(|p| p[3] == 255);
    let dynamic = if opaque { DynamicImage::from(DynamicImage::ImageRgba8(image.clone()).into_rgb8()) } else { image.clone().into() };
    let result = write(dynamic, &extension, &temporary, quality)
        .and_then(|_| std::fs::rename(&temporary, path).with_context(|| format!("cannot write {}", path.display())));
    if result.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    result
}

fn stamp() -> u128 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos())
}

fn write(image: DynamicImage, extension: &str, path: &Path, quality: u8) -> Result<()> {
    let output = match extension {
        "png" => OutputType::Png,
        "jpg" | "jpeg" => OutputType::Jpg,
        "webp" => OutputType::Webp,
        "gif" => OutputType::Gif,
        "ico" => OutputType::Ico,
        "avif" => OutputType::Avif,
        "bmp" => return Ok(DynamicImage::from(image_io::flatten(&image)).save_with_format(path, ImageFormat::Bmp)?),
        "tif" | "tiff" => return Ok(image.save_with_format(path, ImageFormat::Tiff)?),
        "tga" => return Ok(image.save_with_format(path, ImageFormat::Tga)?),
        "pdf" => return save_pdf(&[image.into_rgba8()], path),
        other => bail!("unsupported image format: {other}"),
    };
    let mut preset = Preset::new("capture", output);
    preset.set(keys::IMAGE_QUALITY, quality.to_string());
    let ffmpeg = fc_engine::ffmpeg::locate();
    image_io::encode(&Picture::new(image), &preset, path, ffmpeg.as_deref(), &|| false)
}

/// Mỗi ảnh một trang; ảnh cuộn quá dài được chia thành nhiều trang.
pub fn save_pdf(images: &[RgbaImage], path: &Path) -> Result<()> {
    let mut pages = Vec::new();
    for image in images {
        let limit = ((image.width() as f32 * PAGE_RATIO) as u32).max(1);
        if image.height() as f32 <= limit as f32 * 1.5 {
            pages.push(DynamicImage::from(image_io::flatten(&image.clone().into())));
            continue;
        }
        let mut top = 0;
        while top < image.height() {
            let height = limit.min(image.height() - top);
            pages.push(image_io::flatten(&crate::effects::crop(image, 0, top, image.width(), height).into()).into());
            top += height;
        }
    }
    fc_engine::pdf::write_images(&pages, path)
}

pub fn open(path: &Path) -> Result<RgbaImage> {
    let _com = ComGuard::multithreaded();
    let ffmpeg = fc_engine::ffmpeg::locate();
    let (picture, _) = image_io::decode(path, 1.0, ffmpeg.as_deref())?;
    Ok(picture.image.into_rgba8())
}

/// Ảnh động: trình chỉnh sửa chỉ mở khung đầu, lưu đè lên là mất cả đoạn phim.
pub fn is_animated(path: &Path) -> bool {
    use image::AnimationDecoder;
    let Ok(file) = std::fs::File::open(path).map(std::io::BufReader::new) else { return false };
    match paths::extension_of(path).as_str() {
        "gif" => image::codecs::gif::GifDecoder::new(file).is_ok_and(|d| d.into_frames().take(2).filter(Result::is_ok).count() > 1),
        "webp" => image::codecs::webp::WebPDecoder::new(file).is_ok_and(|d| d.has_animation()),
        "png" => image::codecs::png::PngDecoder::new(file).is_ok_and(|d| d.is_apng().unwrap_or(false)),
        _ => false,
    }
}

/// Tên file tự đặt theo mẫu; `(f)` là tiêu đề cửa sổ đã chụp.
pub fn automatic_path(folder: &Path, template: &str, title: &str, extension: &str) -> PathBuf {
    let clean: String = title
        .chars()
        .map(|c| if c < ' ' || "\\/:*?\"<>|".contains(c) { ' ' } else { c })
        .take(60)
        .collect();
    let clean = clean.split_whitespace().collect::<Vec<_>>().join(" ");
    let clean = clean.trim_matches(['.', ' ']);
    let title = if clean.is_empty() { "Screenshot" } else { clean };
    let template = if template.trim().is_empty() { "(f) (d:yyyy-MM-dd HH.mm.ss)" } else { template.trim() };
    // `(f)` lấy phần trước dấu chấm cuối, nên thêm đuôi giả để giữ nguyên tiêu đề có dấu chấm.
    let folder = PathBuf::from(folder.to_string_lossy().replace('/', "\\"));
    let input = folder.join(format!("{title}.x"));
    let template = if template.starts_with("(p") { template.to_owned() } else { format!("(p){template}") };
    let path = paths::expand_template(&template, &input, extension, 1, 1, &platform::template_context());
    let path = if paths::is_valid_path(&path) { path } else { folder.join(format!("{title}.{extension}")).to_string_lossy().into_owned() };
    PathBuf::from(paths::unique_path(&path, |p| Path::new(p).exists()))
}

/// Lưu vào thư mục đã cấu hình và trả về đường dẫn.
pub fn save_automatically(image: &RgbaImage, title: &str, config: &Config) -> Result<PathBuf> {
    let extension = if FORMATS.contains(&config.format.as_str()) { &config.format } else { "png" };
    let path = automatic_path(&config.picture_folder(), &config.template, title, extension);
    save(image, &path, config.quality)?;
    Ok(path)
}

struct Clipboard;

impl Clipboard {
    fn open() -> Result<Clipboard> {
        for _ in 0..20 {
            if unsafe { OpenClipboard(None) }.is_ok() {
                return Ok(Clipboard);
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        bail!("the clipboard is busy")
    }

    fn put(&self, format: u32, data: &[u8]) -> Result<()> {
        unsafe {
            let memory = GlobalAlloc(GMEM_MOVEABLE, data.len().max(1))?;
            let pointer = GlobalLock(memory).cast::<u8>();
            if pointer.is_null() {
                bail!("cannot allocate clipboard memory");
            }
            std::ptr::copy_nonoverlapping(data.as_ptr(), pointer, data.len());
            let _ = GlobalUnlock(memory);
            SetClipboardData(format, Some(HANDLE(memory.0)))?;
        }
        Ok(())
    }

    fn get(&self, format: u32) -> Option<Vec<u8>> {
        unsafe {
            let memory = windows::Win32::Foundation::HGLOBAL(GetClipboardData(format).ok()?.0);
            let pointer = GlobalLock(memory).cast::<u8>();
            if pointer.is_null() {
                return None;
            }
            let data = std::slice::from_raw_parts(pointer, GlobalSize(memory)).to_vec();
            let _ = GlobalUnlock(memory);
            Some(data)
        }
    }
}

impl Drop for Clipboard {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseClipboard();
        }
    }
}

fn png_format() -> u32 {
    unsafe { RegisterClipboardFormatW(w!("PNG")) }
}

pub fn png_bytes(image: &RgbaImage) -> Result<Vec<u8>> {
    use image::ImageEncoder;
    use image::codecs::png::{CompressionType, FilterType, PngEncoder};
    let mut data = Vec::new();
    PngEncoder::new_with_quality(Cursor::new(&mut data), CompressionType::Fast, FilterType::Sub).write_image(
        image.as_raw(),
        image.width(),
        image.height(),
        image::ExtendedColorType::Rgba8,
    )?;
    Ok(data)
}

/// Chép cả PNG (giữ trong suốt) lẫn DIB (mọi chương trình đều đọc được).
pub fn copy_image(image: &RgbaImage) -> Result<()> {
    let png = png_bytes(image)?;
    let (width, height) = image.dimensions();
    let header = BITMAPV5HEADER {
        bV5Size: size_of::<BITMAPV5HEADER>() as u32,
        bV5Width: width as i32,
        bV5Height: height as i32,
        bV5Planes: 1,
        bV5BitCount: 32,
        bV5Compression: BI_BITFIELDS,
        bV5SizeImage: width * height * 4,
        bV5RedMask: 0x00ff_0000,
        bV5GreenMask: 0x0000_ff00,
        bV5BlueMask: 0x0000_00ff,
        bV5AlphaMask: 0xff00_0000,
        bV5CSType: 0x7352_4742, // LCS_sRGB
        bV5Intent: LCS_GM_IMAGES as u32,
        ..Default::default()
    };
    let head = unsafe { std::slice::from_raw_parts((&raw const header).cast::<u8>(), size_of_val(&header)) };
    let mut dib = Vec::with_capacity(head.len() + image.as_raw().len());
    dib.extend(head);
    // DIB xếp hàng từ dưới lên.
    for row in image.as_raw().chunks_exact(width as usize * 4).rev() {
        for p in row.chunks_exact(4) {
            dib.extend([p[2], p[1], p[0], p[3]]);
        }
    }
    let clipboard = Clipboard::open()?;
    unsafe { EmptyClipboard()? };
    clipboard.put(png_format(), &png)?;
    clipboard.put(CF_DIBV5.0 as u32, &dib)
}

pub fn copy_text(text: &str) -> Result<()> {
    let wide: Vec<u8> = text.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect();
    let clipboard = Clipboard::open()?;
    unsafe { EmptyClipboard()? };
    clipboard.put(CF_UNICODETEXT.0 as u32, &wide)
}

/// Ảnh trong clipboard, kể cả khi đó là file ảnh được chép từ Explorer.
pub fn clipboard_image() -> Option<RgbaImage> {
    let files;
    {
        let clipboard = Clipboard::open().ok()?;
        let available = |format: u32| unsafe { IsClipboardFormatAvailable(format) }.is_ok();
        if available(png_format()) {
            if let Some(image) = clipboard.get(png_format()).and_then(|d| image::load_from_memory(&d).ok()) {
                return Some(image.into_rgba8());
            }
        }
        for format in [CF_DIBV5, CF_DIB].map(|f| f.0 as u32) {
            if available(format) {
                if let Some(image) = clipboard.get(format).and_then(|d| read_dib(&d)) {
                    return Some(image);
                }
            }
        }
        if !available(CF_HDROP.0 as u32) {
            return None;
        }
        files = unsafe {
            let drop = HDROP(GetClipboardData(CF_HDROP.0 as u32).ok()?.0);
            dropped_files(drop)
        };
    }
    files.first().and_then(|f| open(f).ok())
}

/// Các file đang được chép trong Explorer.
pub fn clipboard_files() -> Vec<PathBuf> {
    let Ok(_clipboard) = Clipboard::open() else { return Vec::new() };
    unsafe { GetClipboardData(CF_HDROP.0 as u32).map(|data| dropped_files(HDROP(data.0))).unwrap_or_default() }
}

pub fn dropped_files(drop: HDROP) -> Vec<PathBuf> {
    unsafe {
        (0..DragQueryFileW(drop, u32::MAX, None))
            .map(|index| {
                let mut buffer = vec![0u16; DragQueryFileW(drop, index, None) as usize + 1];
                let length = DragQueryFileW(drop, index, Some(&mut buffer)) as usize;
                PathBuf::from(String::from_utf16_lossy(&buffer[..length]))
            })
            .collect()
    }
}

/// DIB trong clipboard là file BMP thiếu 14 byte đầu.
fn read_dib(data: &[u8]) -> Option<RgbaImage> {
    let u32_at = |i: usize| Some(u32::from_le_bytes(data.get(i..i + 4)?.try_into().ok()?));
    let u16_at = |i: usize| Some(u16::from_le_bytes(data.get(i..i + 2)?.try_into().ok()?));
    let (size, bits, compression, colors) = (u32_at(0)?, u16_at(14)?, u32_at(16)?, u32_at(32)?);
    let palette = if bits <= 8 { if colors == 0 { 1 << bits } else { colors } } else { colors };
    let masks = if size == 40 && compression == 3 { 12 } else { 0 };
    let offset = 14 + size + masks + palette * 4;
    let mut file = Vec::with_capacity(data.len() + 14);
    file.extend(b"BM");
    file.extend((data.len() as u32 + 14).to_le_bytes());
    file.extend([0; 4]);
    file.extend(offset.to_le_bytes());
    file.extend(data);
    let mut image = image::load_from_memory_with_format(&file, ImageFormat::Bmp).ok()?.into_rgba8();
    // Nhiều chương trình để trống kênh alpha: coi như ảnh đặc.
    if image.as_raw().chunks_exact(4).all(|p| p[3] == 0) {
        image.pixels_mut().for_each(|p| p[3] = 255);
    }
    Some(image)
}

/// Mở hộp thoại in của Windows và in vừa trang. Trả `false` nếu người dùng huỷ.
pub fn print(owner: Option<HWND>, image: &RgbaImage, title: &str) -> Result<bool> {
    unsafe {
        let mut dialog = PRINTDLGW {
            lStructSize: size_of::<PRINTDLGW>() as u32,
            hwndOwner: owner.unwrap_or_default(),
            Flags: PD_RETURNDC | PD_ALLPAGES | PD_NOPAGENUMS | PD_NOSELECTION,
            nCopies: 1,
            ..Default::default()
        };
        if !PrintDlgW(&mut dialog).as_bool() {
            return Ok(false);
        }
        let dc = dialog.hDC;
        let result = print_on(dc, image, title);
        let _ = DeleteDC(dc);
        result.map(|_| true)
    }
}

unsafe fn print_on(dc: windows::Win32::Graphics::Gdi::HDC, image: &RgbaImage, title: &str) -> Result<()> {
    unsafe {
        let (page_width, page_height) = (GetDeviceCaps(Some(dc), HORZRES) as f32, GetDeviceCaps(Some(dc), VERTRES) as f32);
        // Cỡ thật ở 96 dpi, thu lại nếu bề ngang không vừa trang.
        let dpi = GetDeviceCaps(Some(dc), LOGPIXELSX) as f32;
        let scale = (dpi / 96.0).min(page_width / image.width() as f32);
        let rows = ((page_height / scale) as u32).max(1);
        let name = HSTRING::from(if title.is_empty() { "Ctrl-Alt-Kit" } else { title });
        let document = DOCINFOW { cbSize: size_of::<DOCINFOW>() as i32, lpszDocName: PCWSTR(name.as_ptr()), ..Default::default() };
        if StartDocW(dc, &document) <= 0 {
            bail!("the printer did not accept the document");
        }
        SetStretchBltMode(dc, HALFTONE);
        let mut top = 0;
        while top < image.height() {
            let height = rows.min(image.height() - top);
            let part = image_io::flatten(&crate::effects::crop(image, 0, top, image.width(), height).into());
            let part = crate::screen::Bitmap::from_image(&DynamicImage::from(part).into_rgba8())?;
            StartPage(dc);
            let info = windows::Win32::Graphics::Gdi::BITMAPINFO {
                bmiHeader: windows::Win32::Graphics::Gdi::BITMAPINFOHEADER {
                    biSize: size_of::<windows::Win32::Graphics::Gdi::BITMAPINFOHEADER>() as u32,
                    biWidth: part.width,
                    biHeight: -part.height,
                    biPlanes: 1,
                    biBitCount: 32,
                    ..Default::default()
                },
                ..Default::default()
            };
            StretchDIBits(
                dc,
                0,
                0,
                (part.width as f32 * scale) as i32,
                (part.height as f32 * scale) as i32,
                0,
                0,
                part.width,
                part.height,
                Some(part.data().as_ptr().cast()),
                &info,
                DIB_RGB_COLORS,
                SRCCOPY,
            );
            EndPage(dc);
            top += height;
        }
        EndDoc(dc);
        Ok(())
    }
}

/// Soạn email mới có đính kèm, bằng chương trình email mặc định.
pub fn email(path: &Path) -> Result<()> {
    type SendMail = unsafe extern "system" fn(usize, usize, *const MapiMessageW, u32, u32) -> u32;
    let mut file = HSTRING::from(path).to_vec();
    file.push(0);
    let mut attachment = MapiFileDescW { nPosition: u32::MAX, lpszPathName: PWSTR(file.as_mut_ptr()), ..Default::default() };
    let message = MapiMessageW { nFileCount: 1, lpFiles: &mut attachment, ..Default::default() };
    let code = unsafe {
        let library = LoadLibraryW(w!("mapi32.dll")).context("no email program is installed")?;
        let address = GetProcAddress(library, s!("MAPISendMailW")).context("the email program is too old")?;
        let send: SendMail = std::mem::transmute(address);
        send(0, 0, &message, MAPI_DIALOG | MAPI_LOGON_UI, 0)
    };
    match code {
        // 0 thành công, 1 người dùng huỷ
        0 | 1 => Ok(()),
        code => bail!("the default email program cannot attach files this way (MAPI error {code})"),
    }
}

/// File PNG tạm có tên không dấu, để đưa cho chương trình khác.
pub fn temporary_png(image: &RgbaImage) -> Result<PathBuf> {
    let folder = std::env::temp_dir().join("FileConverter");
    std::fs::create_dir_all(&folder)?;
    clean_temporary(&folder);
    let path = folder.join(format!("capture-{}.png", stamp()));
    std::fs::write(&path, png_bytes(image)?)?;
    Ok(path)
}

/// Xoá ảnh do `temporary_png` tạo. Đường dẫn đến từ dòng lệnh, nên file khác thì không đụng tới.
pub fn remove_temporary(path: &Path) {
    let ours = path.parent() == Some(&std::env::temp_dir().join("FileConverter"));
    if ours && path.file_name().is_some_and(|n| n.to_string_lossy().starts_with("capture-")) {
        let _ = std::fs::remove_file(path);
    }
}

/// Dọn ảnh tạm đã cũ hơn hai ngày.
fn clean_temporary(folder: &Path) {
    let Ok(entries) = std::fs::read_dir(folder) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let old = entry.metadata().and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().is_ok_and(|e| e.as_secs() > 2 * 86400));
        if old && name.starts_with("capture-") {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

pub fn send_to_office(image: &RgbaImage, app: OfficeApp) -> Result<()> {
    let path = temporary_png(image)?;
    std::thread::spawn(move || {
        let _com = ComGuard::apartment();
        office::insert_picture(app, &path)
    })
    .join()
    .unwrap_or_else(|_| bail!("Office stopped unexpectedly"))
}

pub fn open_external(image: &RgbaImage, program: &str) -> Result<()> {
    let path = temporary_png(image)?;
    std::process::Command::new(program).arg(&path).spawn().with_context(|| format!("cannot start {program}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_our_temporary_pictures_are_removed() {
        let other = std::env::temp_dir().join(format!("capture-{}.png", std::process::id()));
        std::fs::write(&other, "x").unwrap();
        super::remove_temporary(&other);
        assert!(other.exists());
        std::fs::remove_file(&other).unwrap();
        let ours = super::temporary_png(&image::RgbaImage::new(2, 2)).unwrap();
        super::remove_temporary(&ours);
        assert!(!ours.exists());
    }

    use super::*;

    fn picture() -> RgbaImage {
        RgbaImage::from_fn(40, 30, |x, y| image::Rgba([x as u8 * 6, y as u8 * 8, 90, if x < 20 { 255 } else { 120 }]))
    }

    #[test]
    fn every_format_can_be_read_back() {
        let folder = tempfile::tempdir().unwrap();
        let has_ffmpeg = fc_engine::ffmpeg::locate().is_some();
        for format in FORMATS {
            if format == "avif" && !has_ffmpeg {
                continue;
            }
            let path = folder.path().join(format!("ảnh.{format}"));
            for _ in 0..2 {
                save(&picture(), &path, 90).unwrap_or_else(|e| panic!("{format}: {e:#}"));
            }
            if format != "pdf" {
                let size = open(&path).unwrap_or_else(|e| panic!("{format}: {e:#}")).dimensions();
                assert!(size == (40, 30) || format == "ico", "{format} {size:?}");
            }
        }
        let leftovers = std::fs::read_dir(folder.path()).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().starts_with(".fc-")).count();
        assert_eq!(leftovers, 0);
    }

    #[test]
    fn long_images_become_several_pages() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("a.pdf");
        save_pdf(&[RgbaImage::from_pixel(100, 1000, image::Rgba([5, 5, 5, 255])), picture()], &path).unwrap();
        let _com = ComGuard::multithreaded();
        assert_eq!(fc_engine::pdf::Document::open(&path).unwrap().page_count().unwrap(), 9);
    }

    #[test]
    fn automatic_names() {
        let folder = Path::new(r"C:\Ảnh");
        let name = |title: &str, template: &str| automatic_path(folder, template, title, "png").to_string_lossy().into_owned();
        assert_eq!(name("a/b: c.txt - Notepad", "(f)"), r"C:\Ảnh\a b c.txt - Notepad.png");
        assert_eq!(name("", "x (f)"), r"C:\Ảnh\x Screenshot.png");
        assert!(name("..", "").starts_with(r"C:\Ảnh\Screenshot 2"));
        assert_eq!(name("t", "a|b"), r"C:\Ảnh\t.png");
    }

    #[test]
    fn clipboard_bitmap_without_alpha_is_opaque() {
        let mut dib = Vec::new();
        for v in [40u32, 1, 1] {
            dib.extend(v.to_le_bytes());
        }
        dib.extend([1, 0, 32, 0]);
        dib.extend([0; 24]);
        dib.extend([10, 20, 30, 0]);
        assert_eq!(read_dib(&dib).unwrap().get_pixel(0, 0).0, [30, 20, 10, 255]);
    }
}
