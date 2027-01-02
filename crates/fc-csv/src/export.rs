//! Ghi bảng ra file và ra các dạng khác.

use std::borrow::Cow;
use std::fs::File;
use std::io::{BufWriter, ErrorKind, Write};
use std::path::Path;

use anyhow::{Context, Result, bail};
use fc_model::lang::tr;

use crate::{Document, letters, split};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Json,
    Markdown,
    Html,
}

fn needs_quotes(text: &str, separator: u8) -> bool {
    text.bytes().any(|b| b == separator || matches!(b, b'"' | b'\n' | b'\r')) || text.starts_with(' ') || text.ends_with(' ')
}

pub(crate) fn join<'a>(out: &mut String, cells: impl Iterator<Item = &'a str>, separator: u8, quote_all: bool) {
    let start = out.len();
    let mut count = 0;
    for cell in cells {
        if count > 0 {
            out.push(separator as char);
        }
        count += 1;
        if quote_all || needs_quotes(cell, separator) {
            out.push('"');
            out.push_str(&cell.replace('"', "\"\""));
            out.push('"');
        } else {
            out.push_str(cell);
        }
    }
    // Một ô trống đứng một mình trông như dòng trống, mà nhiều chương trình bỏ qua dòng trống.
    if count == 1 && out.len() == start {
        out.push_str("\"\"");
    }
}

/// Chữ dán từ Excel hay trang web: cột ngăn bằng tab. Không có tab thì mỗi dòng một ô.
pub fn read_block(text: &str) -> Vec<Vec<String>> {
    let (starts, _) = crate::scan(text, b'\t');
    starts
        .windows(2)
        .map(|w| {
            let line = &text[w[0]..w[1]];
            let line = line.strip_suffix("\r\n").or_else(|| line.strip_suffix(['\n', '\r'])).unwrap_or(line);
            let mut cells = Vec::new();
            split(line, b'\t', |cell| {
                cells.push(cell.into_owned());
                true
            });
            cells
        })
        .collect()
}

/// Vài ổ mạng không biết lệnh ép xuống đĩa; đó không phải là ghi hỏng.
fn sync(file: &File) -> std::io::Result<()> {
    file.sync_all().or_else(|e| if matches!(e.kind(), ErrorKind::Unsupported | ErrorKind::InvalidInput) { Ok(()) } else { Err(e) })
}

/// Ghi đè một file mà lúc nào trên đĩa cũng có một bản đầy đủ. Bản mới nằm trọn cạnh đó trước, rồi mới chép đè lên file
/// cũ; không thay bằng file mới, để giữ quyền truy cập, liên kết và các thuộc tính của nó.
pub fn write_over(path: &Path, write: impl Fn(&mut dyn Write) -> Result<()>) -> Result<()> {
    let name = || format!("{} {}", tr("Cannot write", "Không ghi được"), path.display());
    // Lỗi của nội dung (bảng mã không có chữ này) tự nói đủ rồi.
    let told = |error: anyhow::Error| if error.is::<std::io::Error>() { error.context(name()) } else { error };
    let fill = |file: &mut File| -> Result<()> {
        write(file)?;
        Ok(sync(file)?)
    };
    let real = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
    if !real.exists() {
        let mut file = File::create(&real).with_context(name)?;
        let written = fill(&mut file);
        drop(file);
        return written.map_err(|error| {
            let _ = std::fs::remove_file(&real);
            told(error)
        });
    }
    let short: String = real.file_name().unwrap_or_default().to_string_lossy().chars().take(40).collect();
    let copy = real.with_file_name(format!("{short}.{}.tmp", std::process::id()));
    let _ = std::fs::remove_file(&copy);
    let copied = File::create_new(&copy).map_err(anyhow::Error::from).and_then(|mut file| {
        // File riêng tư thì bản tạm cũng phải riêng tư.
        #[cfg(unix)]
        file.set_permissions(real.metadata()?.permissions())?;
        fill(&mut file)
    });
    if let Err(error) = copied {
        let _ = std::fs::remove_file(&copy);
        // Thư mục không cho tạo file mới thì ghi thẳng; ổ đầy hay chữ không ghi được thì dừng trước khi đụng tới file cũ.
        if error.downcast_ref::<std::io::Error>().is_none_or(|e| matches!(e.kind(), ErrorKind::StorageFull | ErrorKind::QuotaExceeded)) {
            return Err(told(error));
        }
        write(&mut std::io::sink())?;
        let mut file = File::options().write(true).truncate(true).open(&real).with_context(name)?;
        return fill(&mut file).map_err(told);
    }
    let mut old = match File::options().write(true).open(&real) {
        Ok(file) => file,
        Err(error) => {
            let _ = std::fs::remove_file(&copy);
            return Err(error).with_context(name);
        }
    };
    // Ghi chồng rồi mới cắt phần thừa, để bản mới ngắn hơn thì không cần thêm chỗ trên đĩa.
    let written = File::open(&copy).and_then(|mut new| std::io::copy(&mut new, &mut old)).and_then(|size| old.set_len(size)).and_then(|()| sync(&old));
    drop(old);
    if let Err(error) = written {
        // Dở dang thì đưa bản tạm vào thay: mất quyền riêng của file cũ nhưng nội dung còn đủ.
        return std::fs::rename(&copy, &real).map_err(|_| error).with_context(|| format!("{}. {} {}", name(), tr("A full copy of your changes was left in", "Bản đầy đủ của bạn còn nằm ở"), copy.display()));
    }
    let _ = std::fs::remove_file(&copy);
    Ok(())
}

impl Document {
    /// Cột vẫn đủ và đúng thứ tự như trong file.
    fn intact(&self) -> bool {
        self.layout.columns.len() == self.source_width as usize && self.layout.columns.iter().enumerate().all(|(index, id)| index == *id as usize)
    }

    fn written<'a>(&'a self, id: u32, raw: bool, intact: bool, out: &'a mut String) -> &'a str {
        if raw && id < self.source_rows() {
            return self.line(id);
        }
        out.clear();
        let stored = self.stored(id);
        if intact {
            // Dòng ngắn hơn các dòng khác vẫn ngắn như cũ; dòng trống mới thêm thì đủ cột.
            let blank = [Cow::Borrowed("")];
            let missing = if stored.is_empty() { self.columns() } else { 0 };
            join(out, stored.iter().chain(blank.iter().cycle().take(missing)).map(|c| &**c), self.format.separator, self.format.quote_all);
        } else {
            join(out, self.layout.columns.iter().map(|c| stored.get(*c as usize).map_or("", |c| c)), self.format.separator, self.format.quote_all);
        }
        out
    }

    /// Ghi ra file khác mà không coi là đã lưu.
    pub fn write(&self, path: &Path) -> Result<()> {
        write_over(path, |file| {
            let mut file = BufWriter::with_capacity(1 << 20, file);
            self.write_to(&mut file)?;
            Ok(file.flush()?)
        })
    }

    fn write_to(&self, file: &mut impl Write) -> Result<()> {
        let format = &self.format;
        let intact = self.intact();
        let raw = intact && format.separator == self.original.separator && format.quote_all == self.original.quote_all;
        let newline = format.newline.text();
        file.write_all(format.coding.mark())?;
        let (mut line, mut bytes) = (String::new(), Vec::new());
        if format.sep_line {
            bytes.clear();
            format.coding.encode(&format!("sep={}{newline}", format.separator as char), &mut bytes);
            file.write_all(&bytes)?;
        }
        for (index, id) in self.layout.rows.iter().enumerate() {
            let text = self.written(*id, raw, intact, &mut line);
            bytes.clear();
            if let Some(letter) = format.coding.encode(text, &mut bytes) {
                bail!(
                    "{} {} \"{letter}\", {} {}. {}",
                    format.coding.name(),
                    tr("has no letter", "không có chữ"),
                    tr("in row", "ở dòng"),
                    index + 1,
                    tr("Choose UTF-8 in the format menu and save again.", "Hãy chọn UTF-8 trong menu định dạng rồi lưu lại.")
                );
            }
            if index + 1 < self.rows() || format.final_newline {
                format.coding.encode(newline, &mut bytes);
            }
            file.write_all(&bytes)?;
        }
        Ok(())
    }

    /// Các ô để dán sang Excel: ngăn bằng tab.
    pub fn copy(&self, rows: &[usize], columns: &[usize]) -> String {
        let mut out = String::new();
        for (index, row) in rows.iter().enumerate() {
            if index > 0 {
                out.push_str("\r\n");
            }
            let cells = self.row(*row);
            for (index, column) in columns.iter().enumerate() {
                if index > 0 {
                    out.push('\t');
                }
                let cell = &cells[*column];
                if cell.contains(['\t', '\n', '\r', '"']) {
                    out.push_str(&format!("\"{}\"", cell.replace('"', "\"\"")));
                } else {
                    out.push_str(cell);
                }
            }
        }
        out
    }

    /// Cả bảng, hoặc các dòng và cột này, thành JSON, Markdown hay HTML.
    pub fn export(&self, kind: Kind, rows: &[usize], columns: &[usize]) -> String {
        let names: Vec<String> = columns.iter().map(|c| self.column_name(*c)).collect();
        let shapes: Vec<_> = columns.iter().map(|c| self.shape(*c)).collect();
        let rows = rows.iter().filter(|r| **r >= self.first_row());
        let mut out = String::new();
        match kind {
            Kind::Json => {
                // Hai cột trùng tên thì cột sau kèm chữ cái của nó, không thì mất dữ liệu.
                let keys: Vec<String> = names.iter().enumerate().map(|(i, n)| json(&if names[..i].contains(n) { format!("{n} ({})", letters(columns[i])) } else { n.clone() })).collect();
                out.push('[');
                for (index, row) in rows.enumerate() {
                    out.push_str(if index > 0 { ",\n  {" } else { "\n  {" });
                    let cells = self.row(*row);
                    for (index, column) in columns.iter().enumerate() {
                        let text = &*cells[*column];
                        // Chỉ thành số khi viết lại ra đúng như cũ, để mã và số điện thoại không hỏng.
                        let number = shapes[index].number(text).filter(|v| shapes[index].meaning == crate::Meaning::Number && v.to_string() == text);
                        let value = if text.is_empty() { "null".to_owned() } else { number.map_or_else(|| json(text), |v| v.to_string()) };
                        out.push_str(&format!("{}{}: {value}", if index > 0 { ", " } else { "" }, keys[index]));
                    }
                    out.push('}');
                }
                out.push_str("\n]\n");
            }
            Kind::Markdown => {
                let clean = |text: &str| text.replace('|', "\\|").replace("\r\n", "<br>").replace(['\n', '\r'], "<br>");
                out.push_str(&format!("| {} |\n", names.iter().map(|n| clean(n)).collect::<Vec<_>>().join(" | ")));
                out.push_str(&format!("|{}\n", shapes.iter().map(|s| if s.meaning == crate::Meaning::Number { " ---: |" } else { " --- |" }).collect::<String>()));
                for row in rows {
                    let cells = self.row(*row);
                    out.push_str(&format!("| {} |\n", columns.iter().map(|c| clean(&cells[*c])).collect::<Vec<_>>().join(" | ")));
                }
            }
            Kind::Html => {
                let clean = |text: &str| text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('\n', "<br>");
                out.push_str("<!DOCTYPE html>\n<meta charset=\"utf-8\">\n<style>table{border-collapse:collapse;font:14px sans-serif}td,th{border:1px solid #bbb;padding:4px 8px;text-align:left}th{background:#eee}</style>\n<table>\n<tr>");
                names.iter().for_each(|n| out.push_str(&format!("<th>{}</th>", clean(n))));
                out.push_str("</tr>\n");
                for row in rows {
                    let cells = self.row(*row);
                    out.push_str("<tr>");
                    columns.iter().for_each(|c| out.push_str(&format!("<td>{}</td>", clean(&cells[*c]))));
                    out.push_str("</tr>\n");
                }
                out.push_str("</table>\n");
            }
        }
        out
    }
}

fn json(text: &str) -> String {
    let mut out = String::from("\"");
    for letter in text.chars() {
        match letter {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c < ' ' => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}
