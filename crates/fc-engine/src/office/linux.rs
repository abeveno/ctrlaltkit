//! Tài liệu Office trên Linux: nhờ LibreOffice, cài theo bản phân phối hoặc Flatpak.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use fc_model::lang::tr;
use fc_model::{paths, programs};

use super::OfficeApp;
use crate::platform::temporary_file;

/// Tài liệu hỏng có thể làm LibreOffice chạy mãi.
const LONGEST: Duration = Duration::from_secs(300);

/// Thư mục tạm, tự xoá khi xong.
struct Folder(PathBuf);

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn office(folder: &Path) -> Result<Command> {
    if let Some(program) = programs::find(&["soffice", "libreoffice"]) {
        return Ok(Command::new(program));
    }
    programs::flatpak("org.libreoffice.LibreOffice", folder).context(tr("LibreOffice is needed for this. Install it from your software store (Flatpak is fine), then try again.", "Việc này cần LibreOffice. Hãy cài từ kho ứng dụng của máy (bản Flatpak cũng được) rồi thử lại."))
}

/// Đổi `input` sang định dạng `kind` của LibreOffice rồi giao file kết quả cho `take`.
pub fn convert<T>(input: &Path, kind: &str, take: impl FnOnce(&Path) -> Result<T>) -> Result<T> {
    let folder = Folder(temporary_file("office"));
    {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new().mode(0o700).create(&folder.0)?;
    }
    // Bản Flatpak không thấy thư mục của file gốc, nên đưa cho nó một bản chép.
    let copy = folder.0.join(format!("document.{}", paths::extension_of(input)));
    std::fs::copy(input, &copy).with_context(|| input.display().to_string())?;
    let mut child = office(&folder.0)?
        // Hồ sơ riêng: chạy được cả khi LibreOffice đang mở, và macro không có chữ ký luôn bị chặn.
        .arg(format!("-env:UserInstallation={}", programs::file_uri(&folder.0.join("profile"))))
        .args(["--headless", "--norestore", "--nolockcheck", "--nodefault", "--nofirststartwizard", "--convert-to", kind, "--outdir"])
        .arg(folder.0.join("out"))
        .arg(&copy)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .context("cannot start LibreOffice")?;
    let started = Instant::now();
    while child.try_wait()?.is_none() {
        if started.elapsed() > LONGEST {
            let _ = child.kill();
            let _ = child.wait();
            bail!("LibreOffice took too long");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let extension = kind.split(':').next().unwrap_or(kind);
    let made = folder.0.join("out").join(format!("document.{extension}"));
    if !made.is_file() {
        bail!(tr("LibreOffice could not read this file.", "LibreOffice không đọc được file này."));
    }
    take(&made)
}

/// Toàn bộ chữ trong một tài liệu Word.
pub fn word_text(input: &Path) -> Result<String> {
    convert(input, "txt:Text (encoded):UTF8", |made| {
        let text = String::from_utf8_lossy(&std::fs::read(made)?).replace("\r\n", "\n").replace(['\u{2028}', '\u{2029}', '\u{c}'], "\n");
        Ok(text.trim_start_matches('\u{feff}').to_owned())
    })
}

pub fn export_pdf(_: OfficeApp, input: &Path, output: &Path) -> Result<()> {
    convert(input, "pdf", |made| std::fs::copy(made, output).map(drop).with_context(|| output.display().to_string()))
}

pub fn insert_picture(app: OfficeApp, _: &Path) -> Result<()> {
    bail!("Microsoft {} cannot be controlled on Linux", app.name());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn documents_are_converted() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("a.rtf");
        std::fs::write(&path, r"{\rtf1\ansi Xin ch\u224?o\par D\u242?ng hai}").unwrap();
        if office(folder.path()).is_err() {
            return;
        }
        assert_eq!(word_text(&path).unwrap().trim(), "Xin chào\nDòng hai");
        let pdf = folder.path().join("a.pdf");
        export_pdf(OfficeApp::Word, &path, &pdf).unwrap();
        assert!(std::fs::read(&pdf).unwrap().starts_with(b"%PDF"));
        assert!(export_pdf(OfficeApp::Word, &folder.path().join("không có.docx"), &pdf).is_err());
    }
}
