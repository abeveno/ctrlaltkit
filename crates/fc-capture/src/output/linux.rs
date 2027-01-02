//! Clipboard, máy in, email của Linux.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context, Result};
use fc_engine::platform::{self, Content};
use fc_model::programs;
use image::RgbaImage;

use super::{open, png_bytes, save_pdf, temporary_png};

pub fn copy_image(image: &RgbaImage) -> Result<()> {
    platform::put_on_clipboard(&Content::Picture(png_bytes(image)?))
}

pub fn copy_text(text: &str) -> Result<()> {
    platform::put_on_clipboard(&Content::Text(text.replace("\r\n", "\n")))
}

/// Ảnh trong clipboard, kể cả khi đó là file ảnh được chép từ trình quản lý file.
pub fn clipboard_image() -> Option<RgbaImage> {
    if let Some(file) = clipboard_files().first() {
        return open(file).ok();
    }
    platform::picture_from_clipboard()
}

/// Chữ trong clipboard.
pub fn clipboard_text() -> Option<String> {
    platform::text_from_clipboard().filter(|t| !t.trim().is_empty())
}

/// Các file đang được chép trong trình quản lý file.
pub fn clipboard_files() -> Vec<PathBuf> {
    platform::files_from_clipboard()
}

fn start(mut command: Command) -> Result<()> {
    let mut child = command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().with_context(|| command.get_program().to_string_lossy().into_owned())?;
    std::thread::spawn(move || child.wait());
    Ok(())
}

/// Mở bằng trình xem PDF của máy để người dùng chọn máy in ở đó. Luôn trả `false`: chưa có gì được in.
pub fn print(_: Option<()>, image: &RgbaImage, _title: &str) -> Result<bool> {
    let path = temporary_png(image)?.with_extension("pdf");
    save_pdf(std::slice::from_ref(image), &path)?;
    platform::open(&path)?;
    Ok(false)
}

/// Soạn email mới có đính kèm.
pub fn email(path: &Path) -> Result<()> {
    let mut command = Command::new(programs::find(&["xdg-email"]).context("xdg-email is not installed")?);
    command.arg("--attach").arg(path);
    start(command)
}

pub fn open_external(image: &RgbaImage, program: &str) -> Result<()> {
    let mut command = Command::new(program);
    command.arg(temporary_png(image)?);
    start(command)
}
