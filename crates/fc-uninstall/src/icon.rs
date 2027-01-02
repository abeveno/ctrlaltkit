//! Biểu tượng của ứng dụng, lấy từ file .exe, .dll hay .ico.

use std::path::Path;

use windows::Win32::Graphics::Gdi::{BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDIBits, HBITMAP};
use windows::Win32::UI::Shell::SHDefExtractIconW;
use windows::Win32::UI::WindowsAndMessaging::{DestroyIcon, GetIconInfo, HICON, ICONINFO};
use windows::core::HSTRING;

/// Ảnh vuông, 4 byte RGBA mỗi điểm.
pub struct Icon {
    pub side: usize,
    pub pixels: Vec<u8>,
}

fn bits(bitmap: HBITMAP, side: usize) -> Option<Vec<u8>> {
    let header = BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: side as i32, biHeight: -(side as i32), biPlanes: 1, biBitCount: 32, biCompression: BI_RGB.0, ..Default::default() };
    let mut info = BITMAPINFO { bmiHeader: header, ..Default::default() };
    let mut pixels = vec![0u8; side * side * 4];
    unsafe {
        let context = CreateCompatibleDC(None);
        let lines = GetDIBits(context, bitmap, 0, side as u32, Some(pixels.as_mut_ptr().cast()), &mut info, DIB_RGB_COLORS);
        let _ = DeleteDC(context);
        (lines == side as i32).then_some(pixels)
    }
}

fn convert(icon: HICON, side: usize) -> Option<Icon> {
    let mut info = ICONINFO::default();
    unsafe { GetIconInfo(icon, &mut info) }.ok()?;
    let colors = bits(info.hbmColor, side);
    let mask = bits(info.hbmMask, side);
    unsafe {
        let _ = DeleteObject(info.hbmColor.into());
        let _ = DeleteObject(info.hbmMask.into());
    }
    let mut pixels = colors?;
    // Biểu tượng kiểu cũ không có độ trong, chỉ có mặt nạ.
    let old = pixels.chunks_exact(4).all(|p| p[3] == 0);
    for (index, pixel) in pixels.chunks_exact_mut(4).enumerate() {
        pixel.swap(0, 2);
        if old {
            pixel[3] = if mask.as_ref().is_some_and(|m| m[index * 4] != 0) { 0 } else { 255 };
        }
    }
    Some(Icon { side, pixels })
}

pub fn icon(path: &Path, index: i32, side: usize) -> Option<Icon> {
    if !path.is_file() {
        return None;
    }
    let mut icon = HICON::default();
    unsafe { SHDefExtractIconW(&HSTRING::from(path), index, 0, Some(&mut icon), None, side as u32) }.ok().ok()?;
    if icon.is_invalid() {
        return None;
    }
    let result = convert(icon, side);
    let _ = unsafe { DestroyIcon(icon) };
    result
}

#[cfg(test)]
mod tests {
    #[test]
    fn explorer_has_a_picture() {
        let path = std::path::Path::new(&std::env::var("SystemRoot").unwrap()).join("explorer.exe");
        let icon = super::icon(&path, 0, 48).unwrap();
        assert_eq!(icon.pixels.len(), 48 * 48 * 4);
        let solid = icon.pixels.chunks_exact(4).filter(|p| p[3] > 200).count();
        assert!(solid > 400 && solid < 48 * 48, "{solid}");
        assert!(super::icon(std::path::Path::new(r"C:\không có.exe"), 0, 48).is_none());
    }
}
