//! Tải file, tải tiếp phần còn thiếu khi rớt mạng.

use std::fs::OpenOptions;
use std::io::{Seek, SeekFrom, Write};
use std::path::Path;
use std::time::Duration;

use anyhow::{Result, bail, ensure};
use fc_capture::tr;

use crate::Control;
use crate::output::size_of;

#[cfg(not(windows))]
#[path = "download/unix.rs"]
mod system;
#[cfg(windows)]
#[path = "download/win.rs"]
mod system;

use system::send;

/// Tải `url` vào `path` cho đủ `size` byte. File đang có một phần thì tải tiếp. `advance` nhận số byte vừa có thêm.
pub fn download(url: &str, path: &Path, size: u64, control: &Control, mut advance: impl FnMut(u64)) -> Result<()> {
    if size_of(path) > size {
        std::fs::remove_file(path)?;
    }
    advance(size_of(path));
    let mut failures = 0;
    while size_of(path) < size {
        control.check()?;
        let before = size_of(path);
        let result = continue_download(url, path, size, control, &mut advance);
        control.check()?;
        let Err(error) = result else { continue };
        // Còn nhích được thì cứ thử tiếp; chỉ bỏ cuộc khi nhiều lần liền không có gì.
        failures = if size_of(path) > before { 1 } else { failures + 1 };
        if failures >= 4 || error.is::<Refused>() {
            return Err(error.context(format!("{} {url}", tr("Cannot download", "Không tải được"))));
        }
        for _ in 0..failures * 10 {
            control.check()?;
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    Ok(())
}

/// Máy chủ trả lời dứt khoát là không có; thử lại cũng vô ích.
#[derive(Debug)]
struct Refused(u32);

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "HTTP {}", self.0)
    }
}

impl std::error::Error for Refused {}

/// Lấy một nội dung ngắn vào bộ nhớ, nhiều nhất `limit` byte.
pub fn fetch(url: &str, limit: usize) -> Result<Vec<u8>> {
    let mut response = send(url, 0)?;
    if response.status != 200 {
        return Err(Refused(response.status).into());
    }
    let mut content = Vec::new();
    let mut buffer = vec![0u8; 64 << 10];
    loop {
        let count = response.read(&mut buffer)?;
        if count == 0 {
            return Ok(content);
        }
        content.extend(&buffer[..count]);
        ensure!(content.len() <= limit, "the answer is too long");
    }
}

fn continue_download(url: &str, path: &Path, size: u64, control: &Control, advance: &mut impl FnMut(u64)) -> Result<()> {
    let mut file = OpenOptions::new().create(true).append(true).open(path)?;
    let start = file.seek(SeekFrom::End(0))?;
    let mut response = send(url, start)?;
    match response.status {
        206 if start > 0 => {}
        // Máy chủ không tải tiếp được: làm lại từ đầu.
        200 if start > 0 => {
            file.set_len(0)?;
            bail!(tr("The server cannot resume.", "Máy chủ không cho tải tiếp."));
        }
        200 => {}
        status @ 400..=499 if status != 408 && status != 429 => return Err(Refused(status).into()),
        status => bail!("HTTP {status}"),
    }
    let mut done = start;
    let mut buffer = vec![0u8; 256 << 10];
    while done < size {
        control.check()?;
        let count = response.read(&mut buffer)?;
        ensure!(count > 0, tr("The connection was closed early.", "Kết nối bị ngắt giữa chừng."));
        let count = (count as u64).min(size - done);
        file.write_all(&buffer[..count as usize])?;
        done += count;
        advance(count);
    }
    Ok(())
}
