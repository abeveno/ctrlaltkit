//! Clipboard, máy in, email của Windows.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use fc_engine::image_io;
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
use windows::Win32::System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};
use windows::Win32::System::Mapi::{MAPI_DIALOG, MAPI_LOGON_UI, MapiFileDescW, MapiMessageW};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock};
use windows::Win32::System::Ole::{CF_DIB, CF_DIBV5, CF_HDROP, CF_UNICODETEXT};
use windows::Win32::UI::Controls::Dialogs::{PD_ALLPAGES, PD_NOPAGENUMS, PD_NOSELECTION, PD_RETURNDC, PRINTDLGW, PrintDlgW};
use windows::Win32::UI::Shell::{DragQueryFileW, HDROP};
use windows::core::{HSTRING, PCWSTR, PWSTR, s, w};

use super::{open, png_bytes, temporary_png};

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

/// Chữ trong clipboard.
pub fn clipboard_text() -> Option<String> {
    let clipboard = Clipboard::open().ok()?;
    let data = clipboard.get(CF_UNICODETEXT.0 as u32)?;
    let wide: Vec<u16> = data.chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).take_while(|c| *c != 0).collect();
    Some(String::from_utf16_lossy(&wide)).filter(|t| !t.trim().is_empty())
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
        let library = LoadLibraryExW(w!("mapi32.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32).context("no email program is installed")?;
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

pub fn open_external(image: &RgbaImage, program: &str) -> Result<()> {
    let path = temporary_png(image)?;
    std::process::Command::new(program).arg(&path).spawn().with_context(|| format!("cannot start {program}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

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
