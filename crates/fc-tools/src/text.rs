//! Lấy chữ thuần từ tài liệu và file văn bản.

use std::io::Read;
use std::path::Path;

use anyhow::{Context, Result, bail};
pub use fc_book::decode;
use fc_capture::tr;
use fc_engine::office::{self, OfficeApp};
use fc_engine::platform::{ComGuard, TemporaryFile, temporary_file};
use fc_model::paths::extension_of;

use crate::pdf;

/// Chữ của tài liệu, mỗi đoạn một dòng.
pub fn read(path: &Path) -> Result<String> {
    let text = match extension_of(path).as_str() {
        "pdf" => pdf_text(path)?,
        "docx" => archive_text(path, is_word_part, b'w')?,
        "pptx" => archive_text(path, |name| name.starts_with("ppt/slides/slide") && name.ends_with(".xml"), b'a')?,
        "odt" | "odp" => archive_text(path, |name| name == "content.xml", b't')?,
        "doc" | "rtf" => on_apartment(|| office::word_text(path))?,
        "ppt" => {
            let temporary = TemporaryFile(temporary_file("slides.pdf"));
            on_apartment(|| office::export_pdf(OfficeApp::PowerPoint, path, &temporary.0))?;
            pdf_text(&temporary.0)?
        }
        "azw" | "azw3" | "epub" | "fb2" | "fbz" | "htm" | "html" | "mobi" | "prc" | "xhtml" => book_text(path)?,
        _ => decode(&std::fs::read(path)?),
    };
    Ok(text.replace("\r\n", "\n").replace('\r', "\n"))
}

/// Phần thân, chú thích, đầu trang và chân trang.
fn is_word_part(name: &str) -> bool {
    let part = name.strip_prefix("word/").and_then(|n| n.strip_suffix(".xml")).unwrap_or_default();
    matches!(part, "document" | "footnotes" | "endnotes") || part.starts_with("header") || part.starts_with("footer")
}

/// Office chỉ chạy ổn trên luồng STA.
pub fn on_apartment<R: Send>(work: impl FnOnce() -> Result<R> + Send) -> Result<R> {
    std::thread::scope(|scope| {
        scope
            .spawn(|| {
                let _com = ComGuard::apartment();
                work()
            })
            .join()
            .unwrap_or_else(|_| bail!("Office"))
    })
}

fn book_text(path: &Path) -> Result<String> {
    fc_book::text(path).map_err(|error| match error.downcast_ref() {
        Some(fc_book::BookError::Protected) => anyhow::anyhow!(tr("This book is protected against copying (DRM), so it cannot be opened here.", "Sách này bị khoá bản quyền (DRM) nên không mở được ở đây.")),
        _ => error,
    })
}

fn pdf_text(path: &Path) -> Result<String> {
    let pages = pdf::page_texts(&pdf::open(path)?);
    let text = pages.join("\n");
    if text.chars().filter(|c| c.is_alphanumeric()).count() < 3 {
        bail!(tr("The PDF has no text; it is probably a scan. Use the OCR tool first.", "PDF không có chữ, có lẽ là bản quét. Hãy dùng công cụ OCR trước."));
    }
    Ok(text)
}

fn archive_text(path: &Path, wanted: impl Fn(&str) -> bool, prefix: u8) -> Result<String> {
    let mut archive = zip::ZipArchive::new(std::io::BufReader::new(std::fs::File::open(path)?))
        .with_context(|| format!("{} {}", tr("Cannot read", "Không đọc được"), path.display()))?;
    let mut names: Vec<String> = archive.file_names().filter(|n| wanted(n)).map(str::to_owned).collect();
    // slide10 phải đứng sau slide9.
    names.sort_by_key(|n| (n != "word/document.xml", n.len(), n.clone()));
    let mut text = String::new();
    for name in names {
        let mut xml = String::new();
        archive.by_name(&name)?.take(1 << 30).read_to_string(&mut xml)?;
        text.push_str(&xml_text(&xml, prefix)?);
        text.push('\n');
    }
    Ok(text)
}

fn xml_text(xml: &str, prefix: u8) -> Result<String> {
    let options = roxmltree::ParsingOptions { nodes_limit: u32::MAX, ..Default::default() };
    let document = roxmltree::Document::parse_with_options(xml, options)?;
    let mut text = String::new();
    for node in document.descendants() {
        // Word ghi hộp chữ hai lần, bản thứ hai dành cho Office cũ.
        if prefix == b'w' && node.ancestors().any(|a| a.tag_name().name() == "Fallback") {
            continue;
        }
        if let Some(content) = node.text().filter(|_| node.is_text()) {
            let parent = node.parent().map_or("", |p| p.tag_name().name());
            // OpenDocument để chữ thẳng trong đoạn; Office để trong thẻ `t`.
            let is_text = if prefix == b't' { node.ancestors().any(|a| matches!(a.tag_name().name(), "p" | "h")) } else { parent == "t" };
            if is_text {
                text.push_str(content);
            }
        } else if node.is_element() {
            match node.tag_name().name() {
                "p" | "h" if !text.is_empty() && !text.ends_with('\n') => text.push('\n'),
                "tab" => text.push('\t'),
                "br" | "line-break" => text.push('\n'),
                "s" if prefix == b't' => text.push(' '),
                _ => {}
            }
        }
    }
    Ok(text)
}

/// Phần lớn chữ có dấu là dấu của tiếng Việt.
pub fn is_vietnamese(text: &str) -> bool {
    let marked = text.chars().filter(|c| crate::spelling::is_marked(*c)).take(2000).count();
    let letters = text.chars().filter(|c| c.is_alphabetic()).take(20_000).count();
    marked * 25 > letters && marked > 1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_text() {
        assert_eq!(decode("\u{feff}Chào".as_bytes()), "Chào");
        assert_eq!(decode(&[0xff, 0xfe, 0x43, 0, 0xa1, 0x1e]), "Cạ");
        assert!(is_vietnamese("Hôm nay trời đẹp") && !is_vietnamese("A nice day in a café today, isn't it, everybody?"));
    }

    #[test]
    fn office_xml() {
        let xml = r#"<w:d xmlns:w="w"><w:p><w:r><w:t>Xin </w:t></w:r><w:r><w:t>chào</w:t><w:tab/><w:t>bạn</w:t></w:r></w:p><w:p><w:instrText>PAGE</w:instrText><w:t>Hai</w:t></w:p></w:d>"#;
        assert_eq!(xml_text(xml, b'w').unwrap(), "Xin chào\tbạn\nHai");
        let boxes = r#"<w:d xmlns:w="w" xmlns:m="m"><w:p><m:AlternateContent><m:Choice><w:t>Hộp</w:t></m:Choice><m:Fallback><w:t>Hộp</w:t></m:Fallback></m:AlternateContent></w:p></w:d>"#;
        assert_eq!(xml_text(boxes, b'w').unwrap(), "Hộp");
        assert!(is_word_part("word/footnotes.xml") && is_word_part("word/header2.xml") && !is_word_part("word/styles.xml") && !is_word_part("ppt/header1.xml"));
        let odt = r#"<o:d xmlns:o="o" xmlns:t="t"><t:h>Tựa</t:h><t:p>Một<t:s/><t:span>hai</t:span></t:p></o:d>"#;
        assert_eq!(xml_text(odt, b't').unwrap(), "Tựa\nMột hai");
    }
}
