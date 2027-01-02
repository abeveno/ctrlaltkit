//! Công cụ theo loại file: mỗi công cụ có các ô nhập (`fields`) và một hàm chạy (`run`).

pub mod archive;
pub mod audiobook;
pub mod captions;
pub mod components;
pub mod document;
pub mod dub;
pub mod download;
pub mod folder;
pub mod form;
mod iso;
pub mod narrate;
mod neural;
#[cfg_attr(target_os = "macos", path = "reading/mac.rs")]
#[cfg_attr(not(any(windows, target_os = "macos")), path = "reading/linux.rs")]
pub mod reading;
pub mod recipe;
pub mod retouch;
mod listen;
mod vocals;
pub mod media;
pub mod metadata;
pub mod output;
pub mod pdf;
pub mod picture;
pub mod share;
pub mod spelling;
#[cfg_attr(not(windows), path = "speech/mac.rs")]
pub mod speech;
pub mod system;
pub mod table;
pub mod text;
pub mod update;

use std::path::PathBuf;

use anyhow::{Result, bail};
use fc_capture::tr;
/// Tên một thứ tiếng theo mã dùng trong các công cụ (`vi`, `en-us`).
pub fn language_name(code: &str) -> String {
    dub::languages::find(code).map_or_else(|| code.to_owned(), |l| l.label())
}

pub use fc_cut::Control;

pub use form::{Field, Input, Values};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Report {
    /// File hoặc thư mục đã tạo.
    pub files: Vec<PathBuf>,
    /// Nội dung để đọc hoặc chép.
    pub text: String,
    pub notes: Vec<String>,
    /// Các mục không làm được, kèm lý do.
    pub errors: Vec<String>,
    /// File đưa vào mà không làm được. File không nằm đây và cũng không có kết quả là file vốn đã đúng yêu cầu.
    pub failed: Vec<PathBuf>,
}

impl Report {
    pub fn text(text: impl Into<String>) -> Report {
        Report { text: text.into(), ..Report::default() }
    }

    /// Gom kết quả làm từng file.
    fn collect(files: &[PathBuf], results: Vec<Result<Report>>) -> Report {
        let mut report = Report::default();
        for (file, result) in files.iter().zip(results) {
            match result {
                Ok(one) => {
                    report.files.extend(one.files);
                    if !one.text.is_empty() {
                        if !report.text.is_empty() {
                            report.text.push_str("\n\n");
                        }
                        report.text.push_str(&one.text);
                    }
                    report.notes.extend(one.notes.into_iter().filter(|n| !report.notes.contains(n)).collect::<Vec<_>>());
                    report.errors.extend(one.errors);
                }
                Err(error) => {
                    report.errors.push(format!("{}: {error:#}", output::name(file)));
                    report.failed.push(file.clone());
                }
            }
        }
        report
    }
}

/// Các ô nhập của một công cụ. Có công cụ phải mở file để biết có những cột hay ngôn ngữ nào.
pub fn fields(id: &str, files: &[PathBuf]) -> Result<Vec<Field>> {
    Ok(match id {
        "crop-ratio" | "add-logo" | "compress-image" | "ocr" | "strip-metadata" => picture::fields(id, files),
        "extract-audio" | "cut-silence" | "vertical" | "loudness" | "thumbnails" | "proxy" | "compress-video" | "telegram-video" | "denoise" => media::fields(id),
        "pdf-merge" | "pdf-split" | "pdf-compress" | "spelling" | "read-aloud" => document::fields(id),
        // Có cửa sổ riêng, không có ô nhập nào.
        "table-edit" | "text-edit" => Vec::new(),
        "table-merge" | "table-dedupe" | "table-split" | "table-chart" => table::fields(id, files)?,
        "duplicates" | "disk-usage" | "organize" | "project-tree" | "list-files" => folder::fields(id),
        "drive-link" | "send-zalo" | "send-whatsapp" | "send-line" | "send-kakaotalk" | "send-wechat" | "send-telegram" | "lock" | "compare" | "qr" => share::fields(id, files),
        "unpack" | "extract" | "archive-test" | "compress" => archive::fields(id, files),
        "remove-background" | "upscale" | "erase-object" => retouch::fields(id),
        "subtitles" | "transcribe" => listen::fields(id),
        "burn-subtitles" => captions::fields(files),
        "translate" | "dub" => dub::fields(id, files),
        "vocals" => vocals::fields(),
        "audiobook" => audiobook::fields(files),
        _ => bail!("{} \"{id}\"", tr("Unknown tool", "Không có công cụ")),
    })
}

/// Chạy trên luồng riêng. Mỗi file làm được hay hỏng đều ghi trong báo cáo.
pub fn run(id: &str, files: &[PathBuf], values: &Values, control: &Control) -> Result<Report> {
    let files = files.iter().map(std::path::absolute).collect::<std::io::Result<Vec<_>>>()?;
    if let Some(missing) = files.iter().find(|f| !f.exists()) {
        bail!("{} {}", tr("Not found:", "Không tìm thấy:"), missing.display());
    }
    let tool = fc_model::tools::find(id);
    let selection = fc_model::tools::Selection::of(&files);
    if tool.is_some_and(|t| !t.accepts(&selection)) {
        bail!(tr("This tool does not work with these files.", "Công cụ này không dùng được với các file đã chọn."));
    }
    let report = output::guarded(|| match id {
        "crop-ratio" | "add-logo" | "compress-image" | "ocr" | "strip-metadata" => picture::run(id, &files, values, control),
        "extract-audio" | "cut-silence" | "vertical" | "loudness" | "thumbnails" | "proxy" | "compress-video" | "telegram-video" | "denoise" => media::run(id, &files, values, control),
        "pdf-merge" | "pdf-split" | "pdf-compress" | "spelling" | "read-aloud" => document::run(id, &files, values, control),
        "table-merge" | "table-dedupe" | "table-split" | "table-chart" => table::run(id, &files, values, control),
        "duplicates" | "disk-usage" | "organize" | "project-tree" | "list-files" => folder::run(id, &files, values, control),
        "drive-link" | "send-zalo" | "send-whatsapp" | "send-line" | "send-kakaotalk" | "send-wechat" | "send-telegram" | "lock" | "compare" | "qr" => share::run(id, &files, values, control),
        "unpack" | "extract" | "archive-test" | "compress" => archive::run(id, &files, values, control),
        "remove-background" | "upscale" | "erase-object" => retouch::run(id, &files, values, control),
        "subtitles" | "transcribe" => listen::run(id, &files, values, control),
        "burn-subtitles" => captions::run(&files, values, control),
        "translate" | "dub" => dub::run(id, &files, values, control),
        "vocals" => vocals::run(&files, values, control),
        "audiobook" => audiobook::run(&files, values, control),
        _ => bail!("{} \"{id}\"", tr("Unknown tool", "Không có công cụ")),
    })?;
    control.set_progress(1.0);
    Ok(report)
}

#[cfg(test)]
mod tests {
    #[test]
    fn every_listed_tool_exists() {
        for tool in fc_model::tools::available() {
            if tool.id.starts_with("table-") {
                continue;
            }
            let fields = super::fields(tool.id, &[]).unwrap();
            for field in &fields {
                assert_eq!(fields.iter().filter(|f| f.key == field.key).count(), 1, "{} {}", tool.id, field.key);
                let mut values = super::Values::default();
                values.set(&fields, field.key, &field.default).unwrap_or_else(|e| panic!("{}: {e}", tool.id));
            }
        }
    }
}
