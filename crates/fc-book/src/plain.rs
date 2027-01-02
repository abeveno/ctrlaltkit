//! Văn bản thuần và Markdown.

use std::path::Path;

use anyhow::Result;

use crate::blocks::{Block, Kind, Marker, blocks};
use crate::damaged;
use crate::html;
use crate::markup::{Element, Node, escape, parse_html, squeeze};
use crate::model::{Book, split_flow};

// ---------------------------------------------------------------- Văn bản thuần

const NUMBERS: &[&str] = &[
    "một", "hai", "ba", "bốn", "tư", "năm", "sáu", "bảy", "tám", "chín", "mười", "nhất", "nhì", "đầu", "cuối", "thứ", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine",
    "ten", "eleven", "twelve", "the", "first", "last",
];
pub const PARTS: &[&str] = &["chương", "phần", "hồi", "quyển", "tập", "chapter", "part", "book", "volume", "section", "act", "scene", "bab", "capítulo", "chapitre", "kapitel", "глава", "часть"];
const ALONE: &[&str] = &[
    "lời nói đầu", "lời mở đầu", "lời tựa", "lời bạt", "lời kết", "mở đầu", "kết luận", "vĩ thanh", "ngoại truyện", "phụ lục", "tựa", "prologue", "epilogue", "preface", "foreword",
    "introduction", "afterword", "appendix", "contents", "mục lục", "序章", "終章", "序", "后记", "後記",
];

fn is_number(word: &str) -> bool {
    let word = word.trim_matches(|c: char| !c.is_alphanumeric());
    !word.is_empty() && (word.chars().all(|c| c.is_ascii_digit()) || word.chars().all(|c| "IVXLCivxlc".contains(c)) || NUMBERS.contains(&word.to_lowercase().as_str()))
}

/// "Chương 12: Mưa", "CHAPTER IV", "第三章 …", "Lời nói đầu".
fn is_heading(line: &str) -> bool {
    let line = line.trim();
    if line.is_empty() || line.chars().count() > 90 {
        return false;
    }
    let lower = line.to_lowercase();
    if ALONE.contains(&lower.trim_end_matches(['.', ':', ' '])) {
        return true;
    }
    if let Some(rest) = line.strip_prefix(['第', '제']) {
        let end = rest.find(['章', '回', '卷', '部', '話', '话', '장', '화', '節', '节']);
        return end.is_some_and(|e| rest[..e].trim().chars().count() <= 6 && rest[..e].trim().chars().all(|c| c.is_numeric() || "一二三四五六七八九十百千零〇两".contains(c)));
    }
    let mut words = lower.split_whitespace();
    // Câu văn bình thường cũng có thể bắt đầu bằng "Phần một...": câu thì kết thúc bằng dấu chấm và dài.
    PARTS.contains(&words.next().unwrap_or_default()) && words.next().is_some_and(is_number) && !(line.ends_with(['.', ',', ';']) && line.chars().count() > 40)
}

pub fn read_text(text: &str) -> Result<Book> {
    let text = text.replace("\r\n", "\n").replace('\r', "\n").replace('\u{c}', "\n\n");
    let lines: Vec<&str> = text.lines().map(str::trim_end).collect();
    let filled: Vec<usize> = lines.iter().filter(|l| !l.trim().is_empty()).map(|l| l.chars().count()).collect();
    if filled.is_empty() {
        return Err(damaged("empty"));
    }
    let mut book = Book::default();
    // Sách của Project Gutenberg ghi tên sách và tác giả ở mấy dòng đầu.
    for line in lines.iter().take(60) {
        if let Some(title) = line.strip_prefix("Title: ") {
            book.meta.title = title.to_owned();
        } else if let Some(author) = line.strip_prefix("Author: ") {
            book.meta.authors.push(author.to_owned());
        }
    }

    // File xuống dòng cứng ở một độ rộng cố định: hầu hết dòng dài gần bằng nhau và có dòng trống giữa các đoạn.
    let blank = lines.len() - filled.len();
    let mut sorted = filled.clone();
    sorted.sort_unstable();
    let width = sorted[sorted.len() * 95 / 100];
    let near = filled.iter().filter(|l| **l * 10 >= width * 7).count();
    let wrapped = blank > 0 && (40..=100).contains(&width) && near * 5 > filled.len() * 2;

    let mut nodes: Vec<Node> = Vec::new();
    let mut group: Vec<&str> = Vec::new();
    // Dòng ngắn đứng riêng ở đầu một file có chia chương là tên sách.
    let mut rest = &lines[..];
    let start = lines.iter().position(|l| !l.trim().is_empty()).unwrap_or(0);
    let title = lines[start].trim();
    let alone = lines.get(start + 1).is_some_and(|l| l.trim().is_empty() || is_heading(l));
    if book.meta.title.is_empty() && alone && title.chars().count() <= 80 && !title.ends_with(['.', ',', ':', ';', '!', '?', '…', '”', '"']) && !is_heading(title) && lines.iter().any(|l| is_heading(l)) {
        book.meta.title = title.to_owned();
        nodes.push(Element::new("h1").text(title).into());
        rest = &lines[start + 1..];
    }
    for line in rest.iter().copied().chain([""]) {
        if wrapped {
            if !line.trim().is_empty() {
                group.push(line);
                continue;
            }
            if group.is_empty() {
                continue;
            }
            if is_heading(group[0]) && group.len() <= 3 {
                nodes.push(Element::new("h2").text(squeeze(&group.join(" "))).into());
            } else if group.len() > 1 && group[..group.len() - 1].iter().all(|l| l.chars().count() * 10 < width * 7) {
                // Thơ, địa chỉ, chữ ký: giữ nguyên chỗ xuống dòng.
                let mut children = Vec::new();
                for (index, line) in group.iter().enumerate() {
                    if index > 0 {
                        children.push(Element::new("br").into());
                    }
                    children.push(Node::Text(line.trim().to_owned()));
                }
                nodes.push(Element::new("p").holding(children).into());
            } else {
                nodes.push(Element::new("p").text(squeeze(&group.join(" "))).into());
            }
            group.clear();
        } else if !line.trim().is_empty() {
            nodes.push(Element::new(if is_heading(line) { "h2" } else { "p" }).text(line.trim()).into());
        }
    }
    book.styles.push("p { text-indent: 1.2em; margin: 0 0 .4em 0; } h1, h2 { text-align: center; margin: 1.5em 0; }".into());
    book.chapters = split_flow(nodes, vec![0], true);
    Ok(book)
}

/// Mỗi đoạn cách nhau một dòng trống, để đọc lại không mất chỗ ngắt đoạn.
pub fn write(book: &Book) -> Vec<u8> {
    let mut text = String::new();
    for chapter in &book.chapters {
        if !text.is_empty() {
            text.push('\n');
        }
        for block in blocks(book, chapter) {
            write_block(&block, &mut text);
        }
    }
    text.trim_start_matches('\n').replace('\n', "\r\n").into_bytes()
}

fn write_block(block: &Block, text: &mut String) {
    let line = block.text();
    match &block.kind {
        Kind::Rule => text.push_str("* * *\n\n"),
        Kind::Table(rows) => {
            for row in rows {
                let cells: Vec<String> = row.iter().map(|c| squeeze(&c.blocks.iter().map(Block::text).collect::<Vec<_>>().join(" "))).collect();
                text.push_str(cells.join("\t").trim_end());
                text.push('\n');
            }
            text.push('\n');
        }
        _ if line.trim().is_empty() => {}
        Kind::Heading(_) => text.push_str(&format!("\n{}\n\n", line.trim())),
        Kind::Item { depth, marker } => {
            let mark = match marker {
                Marker::Bullet => "- ".to_owned(),
                Marker::Number(number) => format!("{number}. "),
                Marker::None => "  ".to_owned(),
            };
            text.push_str(&format!("{}{mark}{line}\n\n", "  ".repeat(*depth)));
        }
        Kind::Paragraph | Kind::Preformatted => {
            let mark = "    ".repeat(block.quote.min(4));
            for part in line.split('\n') {
                text.push_str(&format!("{mark}{part}\n"));
            }
            text.push('\n');
        }
    }
}

// ---------------------------------------------------------------- Markdown

pub fn read_markdown(text: &str, path: &Path) -> Result<Book> {
    let text = text.replace("\r\n", "\n").replace('\t', "    ");
    let mut lines: Vec<&str> = text.lines().collect();
    let mut head = String::new();
    // Phần khai báo YAML ở đầu file.
    if lines.first() == Some(&"---") {
        if let Some(end) = lines.iter().skip(1).position(|l| matches!(*l, "---" | "...")) {
            for line in &lines[1..=end] {
                let Some((key, value)) = line.split_once(':') else { continue };
                let value = value.trim().trim_matches(['"', '\'']);
                match key.trim() {
                    "title" => head += &format!("<title>{}</title>", escape(value)),
                    "author" => head += &format!("<meta name=\"author\" content=\"{}\">", escape(value)),
                    _ => {}
                }
            }
            lines.drain(..end + 2);
        }
    }
    let mut body = String::new();
    markdown_blocks(&lines, &mut body, 0);
    html::from_nodes(parse_html(&format!("<html><head>{head}</head><body>{body}</body></html>")), path)
}

/// Ký hiệu đầu mục danh sách: có đánh số không, số bắt đầu, độ rộng phần thụt.
fn list_marker(line: &str) -> Option<(bool, u32, usize)> {
    let indent = line.len() - line.trim_start().len();
    let rest = &line[indent..];
    if let Some(after) = rest.strip_prefix(['-', '*', '+']) {
        return after.starts_with(' ').then_some((false, 1, indent + 2));
    }
    let digits = rest.find(|c: char| !c.is_ascii_digit()).filter(|d| (1..=9).contains(d))?;
    rest[digits..].strip_prefix(['.', ')']).filter(|a| a.starts_with(' '))?;
    Some((true, rest[..digits].parse().ok()?, indent + digits + 2))
}

fn is_rule(line: &str) -> bool {
    let compact: String = line.chars().filter(|c| !c.is_whitespace()).collect();
    compact.len() >= 3 && ["-", "*", "_"].iter().any(|m| compact.replace(m, "").is_empty())
}

fn table_cells(line: &str) -> Vec<String> {
    let line = line.trim();
    let line = line.strip_prefix('|').unwrap_or(line);
    let line = line.strip_suffix('|').unwrap_or(line);
    line.replace("\\|", "\u{1}").split('|').map(|c| c.trim().replace('\u{1}', "|")).collect()
}

fn markdown_blocks(lines: &[&str], html: &mut String, depth: usize) {
    let mut index = 0;
    let mut paragraph: Vec<&str> = Vec::new();
    macro_rules! flush {
        () => {
            if !paragraph.is_empty() {
                html.push_str(&format!("<p>{}</p>\n", inline(&paragraph.join("\n"))));
                paragraph.clear();
            }
        };
    }
    while index < lines.len() {
        let line = lines[index];
        let trimmed = line.trim();
        if trimmed.is_empty() {
            flush!();
            index += 1;
            continue;
        }
        // Khối mã.
        if let Some(fence) = ["```", "~~~"].into_iter().find(|f| trimmed.starts_with(f)) {
            flush!();
            let end = lines[index + 1..].iter().position(|l| l.trim().starts_with(fence)).map_or(lines.len(), |e| index + 1 + e);
            html.push_str(&format!("<pre><code>{}</code></pre>\n", escape(&lines[index + 1..end].join("\n"))));
            index = end + 1;
            continue;
        }
        if paragraph.is_empty() && line.starts_with("    ") {
            let end = lines[index..].iter().position(|l| !l.starts_with("    ") && !l.trim().is_empty()).map_or(lines.len(), |e| index + e);
            let code: Vec<&str> = lines[index..end].iter().map(|l| l.get(4..).unwrap_or("")).collect();
            html.push_str(&format!("<pre><code>{}</code></pre>\n", escape(code.join("\n").trim_end())));
            index = end;
            continue;
        }
        let hashes = trimmed.len() - trimmed.trim_start_matches('#').len();
        if (1..=6).contains(&hashes) && trimmed[hashes..].starts_with(' ') {
            flush!();
            html.push_str(&format!("<h{hashes}>{}</h{hashes}>\n", inline(trimmed[hashes..].trim().trim_end_matches('#').trim_end())));
            index += 1;
            continue;
        }
        // Tiêu đề gạch chân bằng === hoặc ---.
        if !paragraph.is_empty() && trimmed.len() >= 2 && (trimmed.chars().all(|c| c == '=') || trimmed.chars().all(|c| c == '-')) {
            let level = if trimmed.starts_with('=') { 1 } else { 2 };
            html.push_str(&format!("<h{level}>{}</h{level}>\n", inline(&paragraph.join(" "))));
            paragraph.clear();
            index += 1;
            continue;
        }
        if is_rule(trimmed) {
            flush!();
            html.push_str("<hr>\n");
            index += 1;
            continue;
        }
        if trimmed.starts_with('>') && depth < 20 {
            flush!();
            let end = lines[index..].iter().position(|l| l.trim().is_empty()).map_or(lines.len(), |e| index + e);
            let inner: Vec<&str> = lines[index..end]
                .iter()
                .map(|l| {
                    let l = l.trim_start();
                    l.strip_prefix('>').map_or(l, |r| r.strip_prefix(' ').unwrap_or(r))
                })
                .collect();
            html.push_str("<blockquote>");
            markdown_blocks(&inner, html, depth + 1);
            html.push_str("</blockquote>\n");
            index = end;
            continue;
        }
        if let Some((ordered, start, _)) = list_marker(line).filter(|m| depth < 20 && (paragraph.is_empty() || !m.0)) {
            flush!();
            let tag = if ordered { "ol" } else { "ul" };
            html.push_str(&if ordered && start != 1 { format!("<ol start=\"{start}\">") } else { format!("<{tag}>") });
            let base = line.len() - line.trim_start().len();
            while index < lines.len() {
                let Some((kind, _, width)) = list_marker(lines[index]).filter(|_| lines[index].len() - lines[index].trim_start().len() <= base + 1) else { break };
                if kind != ordered {
                    break;
                }
                let mut item = vec![lines[index].get(width..).unwrap_or("")];
                index += 1;
                let mut loose = false;
                while index < lines.len() {
                    let next = lines[index];
                    let indent = next.len() - next.trim_start().len();
                    if next.trim().is_empty() {
                        // Dòng trống: mục còn tiếp nếu dòng sau đó vẫn thụt vào.
                        let follows = lines[index + 1..].iter().find(|l| !l.trim().is_empty());
                        if follows.is_none_or(|f| f.len() - f.trim_start().len() < width.min(base + 2)) {
                            break;
                        }
                        loose = true;
                        item.push("");
                    } else if indent >= width.min(base + 2) {
                        item.push(next.get(width.min(indent)..).unwrap_or(""));
                    } else if list_marker(next).is_some() || loose {
                        break;
                    } else {
                        item.push(next.trim_start());
                    }
                    index += 1;
                }
                let mut inner = String::new();
                markdown_blocks(&item, &mut inner, depth + 1);
                // Mục chỉ có một đoạn thì không cần thẻ <p>.
                let inner = inner.trim();
                let single = inner.strip_prefix("<p>").filter(|_| inner.matches("<p>").count() == 1).and_then(|r| r.split_once("</p>"));
                html.push_str("<li>");
                match single {
                    Some((first, rest)) => html.push_str(&format!("{first}{rest}")),
                    None => html.push_str(inner),
                }
                html.push_str("</li>\n");
                // Dòng trống giữa hai mục.
                let next = lines[index..].iter().position(|l| !l.trim().is_empty()).map(|p| index + p);
                match next {
                    Some(next) if list_marker(lines[next]).is_some_and(|m| m.0 == ordered) => index = next,
                    _ => break,
                }
            }
            html.push_str(&format!("</{tag}>\n"));
            continue;
        }
        // Bảng: dòng thứ hai chỉ gồm dấu gạch và dấu hai chấm.
        let is_divider = |l: &str| l.contains('-') && l.contains('|') && l.chars().all(|c| matches!(c, '-' | '|' | ':' | ' '));
        if paragraph.is_empty() && line.contains('|') && lines.get(index + 1).is_some_and(|l| is_divider(l)) {
            let row = |cells: Vec<String>, tag: &str| format!("<tr>{}</tr>", cells.iter().map(|c| format!("<{tag}>{}</{tag}>", inline(c))).collect::<String>());
            html.push_str(&format!("<table>{}", row(table_cells(line), "th")));
            index += 2;
            while index < lines.len() && lines[index].contains('|') {
                html.push_str(&row(table_cells(lines[index]), "td"));
                index += 1;
            }
            html.push_str("</table>\n");
            continue;
        }
        // Khối HTML viết thẳng.
        if paragraph.is_empty() && trimmed.starts_with('<') && trimmed[1..].starts_with(|c: char| c.is_ascii_alphabetic() || matches!(c, '/' | '!')) && !trimmed.starts_with("<http") {
            let end = lines[index..].iter().position(|l| l.trim().is_empty()).map_or(lines.len(), |e| index + e);
            html.push_str(&lines[index..end].join("\n"));
            html.push('\n');
            index = end;
            continue;
        }
        paragraph.push(line.trim_start());
        index += 1;
    }
    flush!();
}

/// Chữ đậm, nghiêng, mã, liên kết và ảnh trong một đoạn.
fn inline(text: &str) -> String {
    inline_at(text, 0)
}

/// `depth` là số liên kết đang bao quanh: liên kết trong nhãn của liên kết, lồng mãi, làm tràn ngăn xếp.
fn inline_at(text: &str, depth: usize) -> String {
    let mut html = String::new();
    // Ký hiệu nhấn mạnh đang mở và vị trí thẻ của nó trong `html`.
    let mut open: Vec<(&str, usize)> = Vec::new();
    let mut rest = text;
    let mut previous = ' ';
    // Đoạn toàn dấu `[` không đóng: thôi tìm liên kết, không thì mỗi dấu lại dò thêm hàng nghìn chữ.
    let mut misses = 0;
    while let Some(c) = rest.chars().next() {
        let after = &rest[c.len_utf8()..];
        match c {
            '\\' if after.starts_with(|n: char| n.is_ascii_punctuation()) => {
                html.push_str(&escape(&after[..1]));
                previous = '\\';
                rest = &after[1..];
                continue;
            }
            '`' => {
                let ticks = rest.len() - rest.trim_start_matches('`').len();
                if let Some(end) = rest[ticks..].find(&rest[..ticks]) {
                    html.push_str(&format!("<code>{}</code>", escape(rest[ticks..ticks + end].trim())));
                    rest = &rest[ticks + end + ticks..];
                    previous = '`';
                    continue;
                }
            }
            '!' | '[' if misses < 5000 => {
                let is_image = c == '!';
                let body = if is_image { after.strip_prefix('[') } else { Some(after) };
                if let Some((label, address, length)) = body.and_then(link) {
                    let label_html = if is_image || depth >= 4 { escape(label) } else { inline_at(label, depth + 1) };
                    if is_image {
                        html.push_str(&format!("<img src=\"{}\" alt=\"{label_html}\">", escape(address)));
                    } else {
                        html.push_str(&format!("<a href=\"{}\">{label_html}</a>", escape(address)));
                    }
                    rest = &body.unwrap_or_default()[length..];
                    previous = ')';
                    continue;
                }
                misses += usize::from(body.is_some());
            }
            '<' => {
                let end = after.find('>');
                if let Some(end) = end {
                    let inside = &after[..end];
                    if crate::model::is_external(inside) {
                        html.push_str(&format!("<a href=\"{0}\">{0}</a>", escape(inside)));
                        rest = &after[end + 1..];
                        previous = '>';
                        continue;
                    }
                    if inside.starts_with(|c: char| c.is_ascii_alphabetic() || c == '/') {
                        html.push_str(&rest[..end + 2]);
                        rest = &after[end + 1..];
                        previous = '>';
                        continue;
                    }
                }
            }
            '*' | '_' | '~' => {
                let mark = ["***", "**", "__", "~~", "*", "_"].into_iter().find(|m| rest.starts_with(m));
                if let Some(mark) = mark {
                    let following = rest[mark.len()..].chars().next().unwrap_or(' ');
                    let opened = open.iter().rposition(|(m, _)| *m == mark);
                    // `ten_file_dai` không phải chữ nghiêng.
                    let inside_word = mark.starts_with('_') && previous.is_alphanumeric() && following.is_alphanumeric();
                    let (start, end) = match mark {
                        "***" => ("<b><i>", "</i></b>"),
                        "**" | "__" => ("<b>", "</b>"),
                        "~~" => ("<s>", "</s>"),
                        _ => ("<i>", "</i>"),
                    };
                    if let Some(position) = opened.filter(|_| !previous.is_whitespace() && !inside_word) {
                        open.truncate(position);
                        html.push_str(end);
                    } else if !following.is_whitespace() && !inside_word {
                        open.push((mark, html.len()));
                        html.push_str(start);
                    } else {
                        html.push_str(mark);
                    }
                    previous = mark.chars().next().unwrap_or(' ');
                    rest = &rest[mark.len()..];
                    continue;
                }
            }
            '\n' => {
                if html.ends_with("  ") || html.ends_with('\\') {
                    html.truncate(html.trim_end_matches(['\\', ' ']).len());
                    html.push_str("<br>");
                }
                html.push('\n');
                previous = ' ';
                rest = after;
                continue;
            }
            // `&nbsp;` và các thực thể khác giữ nguyên.
            '&' if after.find(';').is_some_and(|e| e > 1 && e < 10 && after[..e].chars().all(|c| c.is_ascii_alphanumeric() || c == '#')) => {
                html.push('&');
                previous = '&';
                rest = after;
                continue;
            }
            _ => {}
        }
        html.push_str(&escape(c.encode_utf8(&mut [0; 4])));
        previous = c;
        rest = after;
    }
    // Ký hiệu mở mà không đóng: trả lại nguyên văn.
    for (mark, position) in open.into_iter().rev() {
        let length = match mark {
            "***" => 6,
            _ => 3,
        };
        html.replace_range(position..position + length, mark);
    }
    html
}

/// `chữ](địa-chỉ "tựa")`, trả về cả độ dài đã đọc.
fn link(text: &str) -> Option<(&str, &str, usize)> {
    // Nhãn và địa chỉ dài quá thì thôi: một triệu dấu `[` mà dấu nào cũng dò tới cuối thì không bao giờ xong.
    let text = &text[..text.char_indices().nth(8000).map_or(text.len(), |(position, _)| position)];
    let mut depth = 0;
    let end = text.char_indices().find_map(|(position, c)| match c {
        '[' => {
            depth += 1;
            None
        }
        ']' if depth == 0 => Some(position),
        ']' => {
            depth -= 1;
            None
        }
        _ => None,
    })?;
    let rest = text[end + 1..].strip_prefix('(')?;
    let mut depth = 0;
    let close = rest.char_indices().find_map(|(position, c)| match c {
        '(' => {
            depth += 1;
            None
        }
        ')' if depth == 0 => Some(position),
        ')' => {
            depth -= 1;
            None
        }
        _ => None,
    })?;
    let address = rest[..close].trim();
    let address = address.split_once(" \"").map_or(address, |(a, _)| a.trim());
    Some((&text[..end], address.trim_matches(['<', '>']), end + 2 + close + 1))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::markup::to_xhtml;

    #[test]
    fn nested_links_do_not_overflow() {
        assert_eq!(inline("[a [b](c)](d)"), "<a href=\"d\">a <a href=\"c\">b</a></a>");
        assert!(!inline(&format!("{}x{}", "[".repeat(3000), "](a)".repeat(3000))).is_empty());
        assert!(!inline(&"[".repeat(300_000)).is_empty());
    }

    fn html_of(book: &Book) -> Vec<String> {
        book.chapters.iter().map(|c| to_xhtml(&c.body.children)).collect()
    }

    #[test]
    fn first_line_is_the_title_only_when_there_are_chapters() {
        let read = |text: &str| read_text(text).unwrap().meta.title;
        assert_eq!(read("\nTruyện Kiều\n\nChương 1: Mở đầu\n\nTrăm năm trong cõi người ta."), "Truyện Kiều");
        assert_eq!(read("Đi chợ\n\nTrứng, sữa"), "");
        assert_eq!(read("Chương 1\n\nTrăm năm."), "");
    }

    #[test]
    fn headings_in_plain_text() {
        for line in ["Chương 1", "CHƯƠNG MỘT: MƯA", "Chapter IV. The Rabbit", "Phần thứ hai", "第三章 風", "제 2 장", "Lời nói đầu", "Hồi 12", "EPILOGUE"] {
            assert!(is_heading(line), "{line}");
        }
        for line in ["Chương trình học của em rất dài", "Phần lớn mọi người đều ngủ", "The book is on the table", "第一次世界大戦は長い", "Part of the problem", "", "Tập trung vào!"] {
            assert!(!is_heading(line), "{line}");
        }
    }

    #[test]
    fn one_paragraph_per_line() {
        let book = read_text("Chương 1\r\nMột đoạn <dài>.\r\n\r\nĐoạn nữa.\r\nChương 2\r\nHết").unwrap();
        assert_eq!(html_of(&book), ["<h2>Chương 1</h2><p>Một đoạn &lt;dài&gt;.</p><p>Đoạn nữa.</p>", "<h2>Chương 2</h2><p>Hết</p>"]);
    }

    #[test]
    fn hard_wrapped_lines_are_joined() {
        let line = "It was the best of times, it was the worst of times, it was the age of";
        let text = format!("Title: Two Cities\nAuthor: C. D.\n\n{line}\n{line}\nwisdom.\n\nA short\npoem here\n\nCHAPTER I\nThe Period\n\n{line}\n{line}\n{line}\n{line}\nend.\n");
        let book = read_text(&text).unwrap();
        assert_eq!((book.meta.title.as_str(), book.meta.authors[0].as_str()), ("Two Cities", "C. D."));
        assert!(html_of(&book)[0].contains(&format!("<p>{line} {line} wisdom.</p><p>A short<br/>poem here</p>")));
        assert!(html_of(&book)[1].starts_with("<h2>CHAPTER I The Period</h2><p>It was"));
    }

    #[test]
    fn markdown() {
        let text = "---\ntitle: \"Sổ tay\"\nauthor: An\n---\n# Một *hai*\n\nĐoạn **đậm** và _nghiêng_ ten_file_dai 2 * 3 `a<b` [nhãn](http://x.vn/a_(b) \"t\")  \nxuống dòng\n\nHai\n===\n\n1. a\n2. b\n   - c\n   - d\n\n> trích\n> tiếp\n\n```\nif a < b\n```\n\n| A | B |\n|---|---|\n| 1 | **2** |\n\n* * *\n\\*sao\\* **hở";
        let mut book = read_markdown(text, Path::new("C:/x.md")).unwrap();
        book.finish("x");
        assert_eq!((book.meta.title.as_str(), book.meta.authors[0].as_str(), book.toc.len()), ("Sổ tay", "An", 2));
        let html = html_of(&book).concat().replace('\n', "");
        for part in [
            "<h1 id=\"toc_1\">Một <i>hai</i></h1><p>Đoạn <b>đậm</b> và <i>nghiêng</i> ten_file_dai 2 * 3 <code>a&lt;b</code> <a href=\"http://x.vn/a_(b)\">nhãn</a><br/>xuống dòng</p>",
            "<ol><li>a</li><li>b<ul><li>c</li><li>d</li></ul></li></ol>",
            "<blockquote><p>tríchtiếp</p></blockquote>",
            "<pre><code>if a &lt; b</code></pre>",
            "<table><tr><th>A</th><th>B</th></tr><tr><td>1</td><td><b>2</b></td></tr></table><hr/>",
            "<p>*sao* **hở</p>",
        ] {
            assert!(html.contains(part), "{part}\n{html}");
        }
    }

    #[test]
    fn text_output() {
        let mut book = crate::epub::tests::sample();
        let text = String::from_utf8(write(&book)).unwrap();
        assert!(text.starts_with("Phần mở đầu\r\n\r\nXin chào các bạn.\r\n\r\n"), "{text}");
        assert!(text.contains("- Một\r\n\r\n- Hai\r\n") && text.contains("Tên\tGiá\r\nBút\t5\r\n") && text.contains("dòng 1\r\n  dòng 2"));
        book.chapters.truncate(1);
        assert!(!String::from_utf8(write(&book)).unwrap().contains("Chương một"));
    }
}
