//! Lời để đọc thành tiếng: từng chương theo mục lục, đã bỏ những thứ chỉ để nhìn.

use std::collections::HashMap;

use crate::blocks::{Block, Kind, Marker, Piece, blocks};
use crate::markup::squeeze;
use crate::model::{Book, parse_internal, plain_image};
use crate::plain::PARTS;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Section {
    /// Trống nếu sách không đặt tên cho phần này.
    pub title: String,
    /// Tên chương cũng là một đoạn, trừ khi sách không ghi tên chương ở đâu cả.
    pub paragraphs: Vec<Paragraph>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Paragraph {
    pub text: String,
    pub heading: bool,
}

impl Section {
    fn length(&self) -> usize {
        self.paragraphs.iter().filter(|p| !p.heading).map(|p| p.text.len()).sum()
    }
}

impl Book {
    /// Sách nói chỉ chia chương tới cấp thứ hai của mục lục.
    pub fn sections(&self) -> Vec<Section> {
        let mut starts: HashMap<(usize, Option<&str>), &str> = HashMap::new();
        for entry in self.toc.iter().filter(|e| e.level < 2) {
            starts.entry((entry.chapter, entry.anchor.as_deref())).or_insert(&entry.title);
        }
        let mut sections: Vec<Section> = Vec::new();
        for (index, chapter) in self.chapters.iter().enumerate() {
            let blocks = blocks(self, chapter);
            // Trang mục lục: nhiều dòng chỉ gồm một liên kết trong sách.
            let is_contents = blocks.iter().filter(|b| is_link(b)).count() >= 5;
            let start = starts.get(&(index, None)).copied();
            if start.is_some() || sections.is_empty() || starts.is_empty() {
                sections.push(Section { title: start.unwrap_or_default().to_owned(), ..Section::default() });
            }
            for block in &blocks {
                let anchors = block.pieces.iter().filter_map(|p| if let Piece::Anchor(a) = p { Some(a.as_str()) } else { None });
                for title in anchors.filter_map(|a| starts.get(&(index, Some(a)))) {
                    sections.push(Section { title: (*title).to_owned(), ..Section::default() });
                }
                if !(is_contents && is_link(block)) {
                    add(block, &mut sections.last_mut().expect("đã thêm").paragraphs);
                }
            }
        }
        join_empty(sections)
    }

    /// Ảnh bìa ở dạng JPEG, PNG hoặc GIF.
    pub fn cover_picture(&self) -> Option<Vec<u8>> {
        plain_image(self.resources.get(self.cover?)?).map(|(data, _)| data)
    }
}

/// Phần chỉ có tên ("Phần một") nhập vào chương đứng ngay sau nó.
fn join_empty(sections: Vec<Section>) -> Vec<Section> {
    let mut joined: Vec<Section> = Vec::new();
    let mut waiting: Option<Section> = None;
    for mut section in sections.into_iter().filter(|s| !s.paragraphs.is_empty()) {
        announce(&mut section);
        if let Some(mut before) = waiting.take() {
            before.paragraphs.append(&mut section.paragraphs);
            section.paragraphs = before.paragraphs;
            section.title = [before.title, section.title].into_iter().filter(|t| !t.is_empty()).collect::<Vec<_>>().join(" - ");
        }
        if section.length() == 0 {
            waiting = Some(section);
        } else {
            joined.push(section);
        }
    }
    joined.extend(waiting);
    joined
}

/// Tên chương có trong mục lục mà không có trong bài (hay là ảnh): đọc nó trước.
fn announce(section: &mut Section) {
    let letters = |text: &str| text.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect::<String>();
    let start: String = section.paragraphs.iter().take(6).map(|p| letters(&p.text)).collect();
    let title = tidy(&number_section(section.title.trim(), true));
    // Trong bài, số mục La Mã có thể còn nguyên hoặc đã thành số.
    let written = [letters(&title), letters(&tidy(&section.title))];
    if !written[0].is_empty() && !written.iter().any(|w| start.contains(w)) {
        section.paragraphs.insert(0, Paragraph { text: title, heading: true });
    }
}

/// Dòng chỉ gồm liên kết tới chỗ khác trong sách, có thể kèm số trang.
fn is_link(block: &Block) -> bool {
    let mut linked = 0;
    for piece in &block.pieces {
        if let Piece::Text { text, link, .. } = piece {
            let letters = text.chars().filter(|c| c.is_alphabetic()).count();
            match link.as_deref().and_then(parse_internal) {
                Some(_) => linked += text.trim().len(),
                None if letters > 0 => return false,
                None => {}
            }
        }
    }
    linked > 0
}

fn add(block: &Block, paragraphs: &mut Vec<Paragraph>) {
    if let Kind::Table(rows) = &block.kind {
        for row in rows {
            let cells: Vec<String> = row.iter().map(|c| tidy(&c.blocks.iter().map(words).collect::<Vec<_>>().join(" "))).filter(|c| !c.is_empty()).collect();
            push(cells.join(", "), false, paragraphs);
        }
        return;
    }
    let heading = matches!(block.kind, Kind::Heading(_));
    let mut text = String::new();
    // Xuống dòng giữa đoạn (thơ, tên chương hai dòng) thành một chỗ nghỉ.
    for line in words(block).split('\n').map(|l| tidy(&number_section(l.trim(), heading))).filter(|l| !l.is_empty()) {
        if text.ends_with(char::is_alphanumeric) {
            text.push(if heading { '.' } else { ',' });
        }
        if !text.is_empty() {
            text.push(' ');
        }
        text.push_str(&line);
    }
    if let Kind::Item { marker: Marker::Number(number), .. } = block.kind {
        text = format!("{number}. {text}");
    }
    push(text, heading, paragraphs);
}

fn push(text: String, heading: bool, paragraphs: &mut Vec<Paragraph>) {
    if text.chars().any(char::is_alphanumeric) {
        paragraphs.push(Paragraph { text, heading });
    }
}

/// Chữ của một đoạn, không có số chú thích.
fn words(block: &Block) -> String {
    let mut text = String::new();
    for piece in &block.pieces {
        match piece {
            Piece::Text { text: part, look, link } => {
                let internal = link.as_deref().and_then(parse_internal).is_some();
                let raised = look.shift == 1 && !is_power(&text);
                if !((internal || raised) && is_note_mark(part)) {
                    text.push_str(part);
                }
            }
            Piece::Break => text.push('\n'),
            _ => {}
        }
    }
    text
}

/// "12", "[3]", "(4)", "*", "†".
fn is_note_mark(text: &str) -> bool {
    let inside = text.trim().trim_matches(|c| "[](){}".contains(c));
    !inside.is_empty() && (inside.len() <= 4 && inside.bytes().all(|b| b.is_ascii_digit()) || inside.chars().all(|c| "*†‡§".contains(c)) || (inside.len() == 1 && inside.len() < text.trim().len()))
}

/// Số nhỏ phía trên ngay sau một con số hoặc đơn vị ("10²", "m²") là số mũ, không phải chú thích.
fn is_power(before: &str) -> bool {
    let word = before.rsplit(|c: char| !c.is_alphanumeric()).next().unwrap_or_default();
    word.ends_with(|c: char| c.is_ascii_digit()) || matches!(word, "m" | "cm" | "km" | "mm" | "dm" | "x" | "y" | "n" | "a" | "b" | "c" | "r")
}

fn tidy(text: &str) -> String {
    let text = shorten_links(&squeeze(&text.replace('\u{a0}', " ")));
    let text = squeeze(&drop_brackets(&text).replace(['*', '†', '‡'], ""));
    let text = [".", ",", ";", ":", "!", "?"].iter().fold(text, |text, mark| text.replace(&format!(" {mark}"), mark));
    let text = if is_shouted(&text) { quiet(&text) } else { text };
    number_chapters(&text)
}

/// Địa chỉ web chỉ đọc tên miền.
fn shorten_links(text: &str) -> String {
    if !text.contains("://") {
        return text.to_owned();
    }
    let short = |word: &str| -> String {
        let Some(at) = ["https://", "http://"].iter().find_map(|s| word.find(s)) else { return word.to_owned() };
        let (before, rest) = word.split_at(at);
        let host = rest.split("://").nth(1).unwrap_or_default().split(['/', '?', '#']).next().unwrap_or_default();
        let end: String = rest.chars().rev().take_while(|c| ".,;:!?)]”\"".contains(*c)).collect::<Vec<_>>().into_iter().rev().collect();
        let host = host.trim_start_matches("www.").trim_end_matches(|c: char| !c.is_alphanumeric());
        format!("{before}{host}{end}")
    };
    text.split(' ').map(short).collect::<Vec<_>>().join(" ")
}

/// Bỏ số chú thích viết liền trong chữ: "điều đó[12]".
fn drop_brackets(text: &str) -> String {
    let mut output = String::new();
    let mut rest = text;
    while let Some(open) = rest.find('[') {
        let after = &rest[open + 1..];
        let close = after.find(']').filter(|c| (1..=3).contains(c) && after[..*c].bytes().all(|b| b.is_ascii_digit()));
        let end = close.map_or(open + 1, |c| open + c + 2);
        output.push_str(&rest[..if close.is_some() { open } else { end }]);
        rest = &rest[end..];
    }
    output + rest
}

/// Cả dòng viết hoa: bộ đọc sẽ đánh vần từng chữ cái.
fn is_shouted(text: &str) -> bool {
    text.chars().filter(|c| c.is_uppercase()).count() > 4 && !text.chars().any(char::is_lowercase)
}

fn quiet(text: &str) -> String {
    let mut output = String::new();
    let mut start = true;
    for word in text.split(' ') {
        if !output.is_empty() {
            output.push(' ');
        }
        if roman(word.trim_matches(|c: char| !c.is_alphanumeric())).is_some() {
            output.push_str(word);
        } else {
            for c in word.chars() {
                if start && c.is_alphabetic() {
                    output.push(c);
                    start = false;
                } else {
                    output.extend(c.to_lowercase());
                }
            }
        }
        start |= word.ends_with(['.', ':', '!', '?']);
    }
    output
}

/// "Chương IV" thành "Chương 4".
fn number_chapters(text: &str) -> String {
    let Some((first, rest)) = text.split_once(' ') else { return text.to_owned() };
    let end = rest.find(|c: char| !c.is_ascii_uppercase()).unwrap_or(rest.len());
    match roman(&rest[..end]) {
        Some(number) if PARTS.contains(&first.to_lowercase().as_str()) && !rest[end..].starts_with(char::is_alphanumeric) => format!("{first} {number}{}", &rest[end..]),
        _ => text.to_owned(),
    }
}

/// Số mục La Mã đứng riêng một dòng ("I.") hoặc đầu tiêu đề ("IV. Kết luận") đọc là số.
fn number_section(text: &str, heading: bool) -> String {
    let end = text.find(|c: char| !matches!(c, 'I' | 'V' | 'X')).unwrap_or(text.len());
    let (number, rest) = text.split_at(end);
    let alone = matches!(rest, "" | "." | ":" | ")");
    match roman(number) {
        Some(value) if alone || heading && [". ", ": ", ") "].iter().any(|m| rest.starts_with(m)) => format!("{value}{rest}"),
        _ => text.to_owned(),
    }
}

fn roman(text: &str) -> Option<u32> {
    let values = text.chars().map(|c| Some(match c {
        'I' => 1,
        'V' => 5,
        'X' => 10,
        'L' => 50,
        'C' => 100,
        _ => return None,
    }));
    let values: Vec<u32> = values.collect::<Option<_>>()?;
    let mut total = 0;
    for (index, value) in values.iter().enumerate() {
        if values.get(index + 1).is_some_and(|n| n > value) { total -= *value as i64 } else { total += *value as i64 }
    }
    u32::try_from(total).ok().filter(|t| *t > 0 && !text.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::markup::{Element, parse_html};
    use crate::model::{Chapter, Entry};

    fn book(chapters: &[&str], toc: &[(usize, &str, usize, Option<&str>)]) -> Book {
        Book {
            chapters: chapters.iter().map(|c| Chapter { body: Element::new("body").holding(parse_html(c)), styles: vec![] }).collect(),
            toc: toc.iter().map(|(level, title, chapter, anchor)| Entry { level: *level, title: (*title).into(), chapter: *chapter, anchor: anchor.map(str::to_owned) }).collect(),
            ..Default::default()
        }
    }

    fn shown(book: &Book) -> Vec<String> {
        book.sections().iter().map(|s| format!("{} | {}", s.title, s.paragraphs.iter().map(|p| if p.heading { format!("#{}", p.text) } else { p.text.clone() }).collect::<Vec<_>>().join(" / "))).collect()
    }

    #[test]
    fn sections_follow_the_contents() {
        let links: String = (0..6).map(|i| format!("<p><a href=\"book:1#c{i}\">Chương {i}</a> 12</p>")).collect();
        let book = book(
            &[&format!("<p>Lời tựa</p>{links}"), "<h1 id=\"p\">Phần một</h1><h2 id=\"a\">CHƯƠNG IV<br/>MƯA RÀO</h2><p>Trời mưa<a href=\"book:2#n\"><sup>1</sup></a> to.</p><p id=\"b\">Tiếp.</p>", "<p>Dài 5 m<sup>2</sup>, xem<sup>7</sup> * [3].</p><p>***</p>"],
            &[(0, "Phần một", 1, Some("p")), (1, "Chương IV: Mưa rào", 1, Some("a")), (2, "Mục nhỏ", 1, Some("b")), (0, "Hình", 2, None)],
        );
        assert_eq!(shown(&book), [" | Lời tựa", "Phần một - Chương IV: Mưa rào | #Phần một / #Chương 4. Mưa rào / Trời mưa to. / Tiếp.", "Hình | #Hình / Dài 5 m2, xem."]);
    }

    #[test]
    fn numbered_titles_are_read_once() {
        let book = book(&["<h2>II. THE STORM</h2><p>Rain.</p>", "<p>III. The end</p><p>Sun.</p>"], &[(0, "II. The Storm", 0, None), (0, "III. The end", 1, None)]);
        assert_eq!(shown(&book), ["II. The Storm | #2. The storm / Rain.", "III. The end | III. The end / Sun."]);
    }

    #[test]
    fn without_contents_every_chapter_counts() {
        let book = book(&["<p>a</p>", "<table><tr><td>Tên</td><td>Giá</td></tr><tr><td>Bút</td><td>5</td></tr></table><ol start=\"3\"><li>x</li></ol>"], &[]);
        assert_eq!(shown(&book), [" | a", " | Tên, Giá / Bút, 5 / 3. x"]);
    }

    #[test]
    fn text_is_made_speakable() {
        assert_eq!(tidy("Xem https://www.example.com/a/b?c=1. Hết[12] [abc]"), "Xem example.com. Hết [abc]");
        assert_eq!(tidy("CHAPTER XIV THE STORM"), "Chapter 14 the storm");
        assert_eq!(tidy("Chương mới"), "Chương mới");
        assert_eq!(tidy("Civil"), "Civil");
        assert_eq!(["I.", "XIV", "VI. Kết luận", "C. Phụ lục", "Vi khuẩn", "Xi măng"].map(|t| tidy(&number_section(t, true))), ["1.", "14", "6. Kết luận", "C. Phụ lục", "Vi khuẩn", "Xi măng"]);
        assert_eq!(tidy(&number_section("II. THE STORM", true)), "2. The storm");
        assert_eq!(number_section("V. Hugo viết.", false), "V. Hugo viết.");
        assert_eq!((roman("XCIV"), roman("ABC"), roman("")), (Some(94), None, None));
    }
}
