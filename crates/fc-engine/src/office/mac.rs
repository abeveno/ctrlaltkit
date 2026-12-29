//! Bản macOS chưa điều khiển Microsoft Office; chỉ đọc được chữ trong file Word đời cũ và RTF.

use std::path::Path;
use std::process::Command;

use anyhow::{Context, Result, bail};
use fc_model::lang::tr;

use super::OfficeApp;

/// Toàn bộ chữ trong một tài liệu Word, nhờ `textutil` có sẵn trong macOS.
pub fn word_text(input: &Path) -> Result<String> {
    let result = Command::new("/usr/bin/textutil").args(["-convert", "txt", "-encoding", "UTF-8", "-stdout"]).arg(std::path::absolute(input)?).output().context("cannot start textutil")?;
    if !result.status.success() {
        bail!("{}", String::from_utf8_lossy(&result.stderr).trim());
    }
    Ok(String::from_utf8_lossy(&result.stdout).replace(['\u{2028}', '\u{2029}', '\u{c}'], "\n"))
}

pub fn export_pdf(app: OfficeApp, _: &Path, _: &Path) -> Result<()> {
    bail!("{} ({})", tr("This cannot be done on macOS yet; open the file in its own program and choose Print > PDF.", "Bản macOS chưa làm được việc này; hãy mở file bằng chương trình của nó rồi chọn In > PDF."), app.name());
}

pub fn insert_picture(app: OfficeApp, _: &Path) -> Result<()> {
    bail!("Microsoft {} cannot be controlled on macOS", app.name());
}

#[cfg(test)]
mod tests {
    #[test]
    fn rich_text_is_read() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("a.rtf");
        std::fs::write(&path, r"{\rtf1\ansi Xin ch\u224?o\par D\u242?ng hai}").unwrap();
        assert_eq!(super::word_text(&path).unwrap().trim(), "Xin chào\nDòng hai");
    }
}
