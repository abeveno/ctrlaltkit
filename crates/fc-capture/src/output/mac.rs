//! Clipboard, máy in, email của macOS.

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Result, bail};
use fc_engine::platform;
use image::RgbaImage;

use super::{open, png_bytes, save_pdf, temporary_png};

const PNG: &str = "public.png";
const TEXT: &str = "public.utf8-plain-text";

pub fn copy_image(image: &RgbaImage) -> Result<()> {
    platform::put_on_clipboard(PNG, &png_bytes(image)?)
}

pub fn copy_text(text: &str) -> Result<()> {
    platform::put_on_clipboard(TEXT, text.replace("\r\n", "\n").as_bytes())
}

/// Ảnh trong clipboard, kể cả khi đó là file ảnh được chép từ Finder.
pub fn clipboard_image() -> Option<RgbaImage> {
    // Khi chép file, Finder kèm theo cả biểu tượng của nó, nên phải hỏi file trước.
    if let Some(file) = clipboard_files().first() {
        return open(file).ok();
    }
    [PNG, "public.tiff"].iter().find_map(|kind| Some(image::load_from_memory(&platform::take_from_clipboard(kind)?).ok()?.into_rgba8()))
}

/// Chữ trong clipboard.
pub fn clipboard_text() -> Option<String> {
    String::from_utf8(platform::take_from_clipboard(TEXT)?).ok().filter(|t| !t.trim().is_empty())
}

/// Các file đang được chép trong Finder.
pub fn clipboard_files() -> Vec<PathBuf> {
    platform::files_from_clipboard()
}

fn open_with(program: &str, path: &Path) -> Result<()> {
    let result = Command::new("/usr/bin/open").args(["-a", program]).arg(path).output()?;
    if !result.status.success() {
        bail!("cannot start {program}: {}", String::from_utf8_lossy(&result.stderr).trim());
    }
    Ok(())
}

/// Mở bằng Preview để người dùng chọn máy in ở đó. Luôn trả `false`: chưa có gì được in.
pub fn print(_: Option<()>, image: &RgbaImage, _title: &str) -> Result<bool> {
    let path = temporary_png(image)?.with_extension("pdf");
    save_pdf(std::slice::from_ref(image), &path)?;
    open_with("Preview", &path)?;
    Ok(false)
}

/// Soạn email mới có đính kèm trong Mail.
pub fn email(path: &Path) -> Result<()> {
    open_with("Mail", path)
}

pub fn open_external(image: &RgbaImage, program: &str) -> Result<()> {
    open_with(program, &temporary_png(image)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_survive_the_clipboard() {
        let image = RgbaImage::from_fn(20, 10, |x, y| image::Rgba([x as u8 * 9, y as u8 * 9, 7, if x < 10 { 255 } else { 90 }]));
        copy_image(&image).unwrap();
        assert_eq!(clipboard_image().unwrap(), image);
    }
}
