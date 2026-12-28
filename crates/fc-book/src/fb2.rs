//! FictionBook 2, định dạng XML phổ biến trên PocketBook và máy đọc sách ở Đông Âu.

use std::collections::HashMap;

use anyhow::Result;

use crate::blocks::{Block, Kind, Marker, Piece, blocks};
use crate::damaged;
use crate::encoding::{decode_markup, from_base64, now, to_base64};
use crate::epub::{Package, identifier};
use crate::markup::{self, Element, Node, escape, find, parse_xml, squeeze};
use crate::model::{Book, parse_internal, plain_image, split_flow, valid_id};

pub fn read_zip(data: Vec<u8>) -> Result<Book> {
    let mut package = Package::open(data)?;
    let name = package.names().find(|n| n.ends_with(".fb2")).map(str::to_owned).ok_or_else(|| damaged("no FB2"))?;
    read(&package.bytes(&name).ok_or_else(|| damaged(name))?)
}

pub fn read(data: &[u8]) -> Result<Book> {
    let nodes = parse_xml(&decode_markup(data));
    let root = find(&nodes, "FictionBook").ok_or_else(|| damaged("not FictionBook"))?;
    let mut book = Book::default();
    let mut pictures: HashMap<&str, usize> = HashMap::new();
    for binary in root.elements().filter(|e| e.is("binary")) {
        if let (Some(id), Some(index)) = (binary.get("id"), book.add_resource(from_base64(&binary.content()))) {
            pictures.insert(id, index);
        }
    }

    let description = root.child("description");
    if let Some(info) = description.and_then(|d| d.child("title-info")) {
        let field = |name: &str| info.child(name).map(|e| squeeze(&e.content())).unwrap_or_default();
        book.meta.title = field("book-title");
        book.meta.language = field("lang");
        book.meta.date = info.child("date").map(|d| d.get("value").map_or_else(|| d.content(), str::to_owned)).unwrap_or_default();
        book.meta.description = field("annotation");
        for author in info.elements().filter(|e| e.is("author")) {
            let part = |name: &str| author.child(name).map(|e| e.content()).unwrap_or_default();
            let name = squeeze(&format!("{} {} {}", part("first-name"), part("middle-name"), part("last-name")));
            book.meta.authors.push(if name.is_empty() { part("nickname") } else { name });
        }
        let cover = info.child("coverpage").and_then(|c| find(&c.children, "image")).and_then(|i| i.get_local("href"));
        book.cover = cover.and_then(|l| pictures.get(l.trim_start_matches('#')).copied());
    }
    if let Some(info) = description.and_then(|d| d.child("publish-info")) {
        book.meta.publisher = info.child("publisher").map(|e| e.content()).unwrap_or_default();
    }
    if let Some(info) = description.and_then(|d| d.child("document-info")) {
        book.meta.identifier = info.child("id").map(|e| e.content()).unwrap_or_default();
    }

    let mut content = Vec::new();
    for body in root.elements().filter(|e| e.is("body")) {
        content.push(Element::new("pagebreak").into());
        section(body, 0, &pictures, &mut content);
    }
    book.styles.push(
        ".title { text-align: center } .poem { margin: 1em 2em } .poem p { text-indent: 0 } .author { text-align: right; font-style: italic } .epigraph { margin-left: 30%; font-style: italic } p { text-indent: 1.2em; margin: 0 }".into(),
    );
    book.chapters = split_flow(content, vec![0], false);
    if book.chapters.is_empty() {
        return Err(damaged("no text"));
    }
    Ok(book)
}

/// `depth` là 0 với `<body>`, 1 với phần ngay dưới nó.
fn section(element: &Element, depth: usize, pictures: &HashMap<&str, usize>, target: &mut Vec<Node>) {
    if let Some(id) = element.get("id") {
        target.push(Element::new("a").with("id", id).into());
    }
    for child in element.elements() {
        match child.local() {
            "section" => {
                // Chương trong phần cũng sang trang mới; tầng sâu hơn thì nối liền.
                if depth < 2 {
                    target.push(Element::new("pagebreak").into());
                }
                section(child, depth + 1, pictures, target);
            }
            "title" => {
                let level = format!("h{}", depth.clamp(1, 6));
                let mut parts: Vec<Node> = Vec::new();
                for line in child.elements().filter(|e| e.is("p")) {
                    if !parts.is_empty() {
                        parts.push(Element::new("br").into());
                    }
                    parts.extend(inline(&line.children, pictures));
                }
                target.push(Element::new(&level).with("class", "title").holding(parts).into());
            }
            _ => block(child, pictures, target),
        }
    }
}

fn block(element: &Element, pictures: &HashMap<&str, usize>, target: &mut Vec<Node>) {
    let inner = |class: &str, name: &str| {
        let mut children = Vec::new();
        element.elements().for_each(|e| block(e, pictures, &mut children));
        let mut wrapper = Element::new(name).holding(children);
        if !class.is_empty() {
            wrapper.set("class", class);
        }
        if let Some(id) = element.get("id") {
            wrapper.set("id", id);
        }
        Node::Element(wrapper)
    };
    let paragraph = |name: &str, class: &str| {
        let mut paragraph = Element::new(name).holding(inline(&element.children, pictures));
        if !class.is_empty() {
            paragraph.set("class", class);
        }
        if let Some(id) = element.get("id") {
            paragraph.set("id", id);
        }
        Node::Element(paragraph)
    };
    match element.local() {
        "p" | "v" => target.push(paragraph("p", "")),
        "subtitle" => target.push(paragraph("h4", "title")),
        "text-author" | "date" => target.push(paragraph("p", "author")),
        "empty-line" => target.push(Element::new("p").text("\u{a0}").into()),
        "image" => target.push(Element::new("p").with("class", "title").holding(inline(&[Node::Element(element.clone())], pictures)).into()),
        "epigraph" => target.push(inner("epigraph", "div")),
        "annotation" => target.push(inner("", "div")),
        "cite" => target.push(inner("", "blockquote")),
        "poem" => target.push(inner("poem", "div")),
        "stanza" => target.push(inner("", "div")),
        "title" => target.push(inner("title", "div")),
        "table" => {
            let mut table = element.clone();
            table.name = "table".into();
            markup::walk_mut(&mut table.children, &mut |e| e.name = markup::local(&e.name).to_owned());
            for row in &mut table.children {
                if let Node::Element(row) = row {
                    for cell in &mut row.children {
                        if let Node::Element(cell) = cell {
                            cell.children = inline(&cell.children, pictures);
                        }
                    }
                }
            }
            target.push(table.into());
        }
        _ => target.extend(inline(&element.children, pictures)),
    }
}

fn inline(nodes: &[Node], pictures: &HashMap<&str, usize>) -> Vec<Node> {
    let mut result = Vec::new();
    for node in nodes {
        let element = match node {
            Node::Text(text) => {
                result.push(Node::Text(text.clone()));
                continue;
            }
            Node::Element(element) => element,
        };
        let name = match element.local() {
            "strong" => "b",
            "emphasis" => "i",
            "strikethrough" => "s",
            "sub" => "sub",
            "sup" => "sup",
            "code" => "code",
            "a" => "a",
            "image" => {
                if let Some(index) = element.get_local("href").and_then(|l| pictures.get(l.trim_start_matches('#'))) {
                    result.push(Element::new("img").with("src", format!("res:{index}")).with("alt", element.get("alt").unwrap_or_default()).into());
                }
                continue;
            }
            _ => {
                result.extend(inline(&element.children, pictures));
                continue;
            }
        };
        let mut converted = Element::new(name).holding(inline(&element.children, pictures));
        if name == "a" {
            if let Some(link) = element.get_local("href") {
                converted.set("href", link);
            }
            if element.get("type") == Some("note") {
                converted = Element::new("sup").holding(vec![converted.into()]);
            }
        }
        result.push(converted.into());
    }
    result
}

// ---------------------------------------------------------------- Ghi

struct Writer {
    /// Neo trong sách → `id` thật trong file: FB2 chỉ cho mỗi đoạn một `id`.
    ids: HashMap<(usize, String), String>,
    pictures: HashMap<usize, String>,
}

pub fn write(book: &Book) -> Result<Vec<u8>> {
    let mut writer = Writer { ids: HashMap::new(), pictures: HashMap::new() };
    let mut binaries = String::new();
    let mut used: Vec<usize> = book.used_resources().into_iter().collect();
    used.sort_unstable();
    for index in used {
        let Some((data, media_type)) = book.resources.get(index).filter(|r| r.is_image()).and_then(plain_image) else { continue };
        let name = format!("r{index}.{}", if media_type == "image/jpeg" { "jpg" } else { &media_type[6..] });
        let encoded = to_base64(&data);
        binaries += &format!("<binary id=\"{name}\" content-type=\"{media_type}\">");
        for line in encoded.as_bytes().chunks(76) {
            binaries.push('\n');
            binaries.push_str(std::str::from_utf8(line)?);
        }
        binaries += "\n</binary>\n";
        writer.pictures.insert(index, name);
    }

    // Mỗi phần: tiêu đề và các đoạn. Tiêu đề h1–h3 mở phần mới, trừ khi ngay trước nó cũng là tiêu đề.
    struct Part {
        chapter: Option<usize>,
        titles: Vec<Block>,
        content: Vec<Block>,
    }
    let mut parts: Vec<Part> = Vec::new();
    for (index, chapter) in book.chapters.iter().enumerate() {
        parts.push(Part { chapter: Some(index), titles: Vec::new(), content: Vec::new() });
        for block in blocks(book, chapter) {
            let is_title = matches!(block.kind, Kind::Heading(1..=3));
            let part = parts.last_mut().expect("vừa thêm");
            if is_title && part.content.is_empty() {
                part.titles.push(block);
            } else if is_title {
                parts.push(Part { chapter: None, titles: vec![block], content: Vec::new() });
            } else {
                part.content.push(block);
            }
        }
    }
    let mut chapter = 0;
    for (number, part) in parts.iter().enumerate() {
        chapter = part.chapter.unwrap_or(chapter);
        // Neo trên tiêu đề đi theo cả phần.
        for anchor in part.titles.iter().flat_map(anchors) {
            writer.ids.insert((chapter, anchor.to_owned()), format!("s{number}"));
        }
        if part.chapter.is_some() {
            writer.ids.insert((chapter, String::new()), format!("s{number}"));
        }
        for block in &part.content {
            let mut all = anchors(block);
            if let Some(first) = all.next() {
                let id = format!("c{chapter}_{}", valid_id(first));
                writer.ids.insert((chapter, first.to_owned()), id.clone());
                all.for_each(|other| drop(writer.ids.insert((chapter, other.to_owned()), id.clone())));
            }
        }
    }

    let mut body = String::new();
    chapter = 0;
    for (number, part) in parts.iter().enumerate() {
        chapter = part.chapter.unwrap_or(chapter);
        body += &format!("<section id=\"s{number}\">\n");
        if !part.titles.is_empty() {
            let lines: String = part.titles.iter().map(|b| format!("<p>{}</p>", writer.pieces(b, true))).collect();
            body += &format!("<title>{lines}</title>\n");
        }
        let mut quote = false;
        for block in &part.content {
            if (block.quote > 0) != quote && !matches!(block.kind, Kind::Table(_)) {
                body += if quote { "</cite>\n" } else { "<cite>\n" };
                quote = !quote;
            }
            writer.block(block, chapter, &mut body);
        }
        if quote {
            body += "</cite>\n";
        }
        if part.content.is_empty() {
            body += "<empty-line/>\n";
        }
        body += "</section>\n";
    }

    let meta = &book.meta;
    let mut info = String::from("<genre>unrecognised</genre>\n");
    for author in &meta.authors {
        let (first, last) = author.rsplit_once(' ').unwrap_or(("", author));
        info += &format!("<author><first-name>{}</first-name><last-name>{}</last-name></author>\n", escape(first), escape(last));
    }
    if meta.authors.is_empty() {
        info += "<author><nickname>?</nickname></author>\n";
    }
    info += &format!("<book-title>{}</book-title>\n", escape(&meta.title));
    if !meta.description.is_empty() {
        info += &format!("<annotation><p>{}</p></annotation>\n", escape(&meta.description));
    }
    if !meta.date.is_empty() {
        info += &format!("<date>{}</date>\n", escape(&meta.date));
    }
    if let Some(name) = book.cover.and_then(|c| writer.pictures.get(&c)) {
        info += &format!("<coverpage><image l:href=\"#{name}\"/></coverpage>\n");
    }
    info += &format!("<lang>{}</lang>\n", escape(&meta.language));
    let today = &now()[..10];
    let publisher = if meta.publisher.is_empty() { String::new() } else { format!("<publish-info><publisher>{}</publisher></publish-info>\n", escape(&meta.publisher)) };
    Ok(format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<FictionBook xmlns=\"http://www.gribuser.ru/xml/fictionbook/2.0\" xmlns:l=\"http://www.w3.org/1999/xlink\">\n<description>\n<title-info>\n{info}</title-info>\n\
         <document-info><author><nickname>Ctrl-Alt-Kit</nickname></author><program-used>Ctrl-Alt-Kit</program-used><date value=\"{today}\">{today}</date><id>{}</id><version>1.0</version></document-info>\n{publisher}</description>\n<body>\n<title><p>{}</p></title>\n{body}</body>\n{binaries}</FictionBook>\n",
        escape(&identifier(book)),
        escape(&meta.title),
    )
    .into_bytes())
}

fn anchors(block: &Block) -> impl Iterator<Item = &str> {
    block.pieces.iter().filter_map(|p| if let Piece::Anchor(a) = p { Some(a.as_str()) } else { None })
}

impl Writer {
    fn block(&self, block: &Block, chapter: usize, body: &mut String) {
        let id = anchors(block).next().and_then(|a| self.ids.get(&(chapter, a.to_owned()))).map(|id| format!(" id=\"{id}\"")).unwrap_or_default();
        match &block.kind {
            Kind::Rule => *body += "<empty-line/>\n",
            Kind::Table(rows) => {
                *body += "<table>\n";
                for row in rows {
                    *body += "<tr>";
                    for cell in row {
                        let tag = if cell.header { "th" } else { "td" };
                        let text = cell.blocks.iter().map(|b| self.pieces(b, cell.header)).collect::<Vec<_>>().join(" ");
                        let span = if cell.columns > 1 { format!(" colspan=\"{}\"", cell.columns) } else { String::new() };
                        *body += &format!("<{tag}{span}>{text}</{tag}>");
                    }
                    *body += "</tr>\n";
                }
                *body += "</table>\n";
            }
            Kind::Heading(_) => *body += &format!("<subtitle{id}>{}</subtitle>\n", self.pieces(block, true)),
            Kind::Preformatted => {
                for (index, line) in self.pieces(block, false).split("</p><p>").enumerate() {
                    *body += &format!("<p{}>{line}</p>\n", if index == 0 { &id } else { "" });
                }
            }
            kind => {
                let mark = match kind {
                    Kind::Item { depth, marker } => {
                        let mark = match marker {
                            Marker::Bullet => "• ".to_owned(),
                            Marker::Number(number) => format!("{number}. "),
                            Marker::None => String::new(),
                        };
                        format!("{}{mark}", "\u{2003}".repeat(*depth))
                    }
                    _ => String::new(),
                };
                *body += &format!("<p{id}>{mark}{}</p>\n", self.pieces(block, false));
            }
        }
    }

    /// Nội dung một đoạn. FB2 không có thẻ xuống dòng, nên chỗ xuống dòng thành đoạn mới.
    fn pieces(&self, block: &Block, heading: bool) -> String {
        let mut text = String::new();
        for piece in &block.pieces {
            match piece {
                Piece::Anchor(_) => {}
                Piece::Break if heading => text.push(' '),
                Piece::Break => text.push_str("</p><p>"),
                Piece::Image { resource, .. } => {
                    if let Some(name) = self.pictures.get(resource) {
                        text.push_str(&format!("<image l:href=\"#{name}\"/>"));
                    }
                }
                Piece::Text { text: words, look, link } => {
                    let mut part = escape(words);
                    if words.trim().is_empty() {
                        text.push_str(&part);
                        continue;
                    }
                    for (on, tag) in [(look.monospace, "code"), (look.shift > 0, "sup"), (look.shift < 0, "sub"), (look.strike, "strikethrough"), (look.italic, "emphasis"), (look.bold && !heading, "strong")] {
                        if on {
                            part = format!("<{tag}>{part}</{tag}>");
                        }
                    }
                    if let Some(link) = link {
                        let target = match parse_internal(link) {
                            Some((chapter, anchor)) => self.ids.get(&(chapter, anchor.unwrap_or_default().to_owned())).or_else(|| self.ids.get(&(chapter, String::new()))).map(|id| format!("#{id}")),
                            None => Some(escape(link)),
                        };
                        if let Some(target) = target {
                            part = format!("<a l:href=\"{target}\">{part}</a>");
                        }
                    }
                    text.push_str(&part);
                }
            }
        }
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::epub::tests::{reread, sample};
    use crate::markup::{find_all, to_xhtml};

    #[test]
    fn round_trip() {
        let book = sample();
        let data = write(&book).unwrap();
        let again = reread(read(&data).unwrap());
        assert_eq!((&again.meta.title, &again.meta.authors, &again.meta.language), (&book.meta.title, &book.meta.authors, &book.meta.language));
        let titles: Vec<_> = again.toc.iter().map(|e| e.title.as_str()).collect();
        assert_eq!(titles, ["Truyện <Thử> & Nghiệm", "Phần mở đầu", "Chương một", "Mục hai", "Chương hai"]);
        let html: String = again.chapters.iter().map(|c| to_xhtml(&c.body.children)).collect();
        for part in ["<b>chào</b>", "<i>bạn</i>", "H<sub>2</sub>O", "<img src=\"res:0\"", "• Một", "<blockquote>", "<th>Tên</th>", "😀", "https://example.com/?a=1&amp;b=2"] {
            assert!(html.contains(part), "{part}: {html}");
        }
        // Liên kết "mục hai" trỏ đúng chương chứa mục đó.
        let link = find_all(&again.chapters[1].body.children, "a").into_iter().find(|a| a.content() == "mục hai").and_then(|a| a.get("href")).unwrap().to_owned();
        let (chapter, _) = parse_internal(&link).unwrap();
        assert!(again.chapters[chapter].body.content().starts_with("Mục hai"), "{link}");
    }

    #[test]
    fn russian_book_with_notes() {
        let text = "<?xml version=\"1.0\" encoding=\"windows-1251\"?><FictionBook xmlns:l=\"x\"><description><title-info><author><first-name>Лев</first-name><last-name>Толстой</last-name></author><book-title>Мир</book-title><lang>ru</lang></title-info></description>\
            <body><section><title><p>Часть</p><p>первая</p></title><section><title><p>I</p></title><p>Текст<a l:href=\"#n1\" type=\"note\">1</a></p><poem><stanza><v>стих</v></stanza></poem></section></section></body><body name=\"notes\"><section id=\"n1\"><p>Сноска</p></section></body></FictionBook>";
        let (bytes, _, _) = encoding_rs::WINDOWS_1251.encode(text);
        let book = reread(read(&bytes).unwrap());
        assert_eq!((book.meta.title.as_str(), book.meta.authors[0].as_str()), ("Мир", "Лев Толстой"));
        assert_eq!(book.toc.iter().map(|e| (e.level, e.title.as_str())).collect::<Vec<_>>(), [(0, "Часть первая"), (1, "I")]);
        let html: Vec<String> = book.chapters.iter().map(|c| to_xhtml(&c.body.children)).collect();
        assert!(html[1].contains("<sup><a href=\"book:2#n1\">1</a></sup>") && html[2].contains("Сноска"), "{html:?}");
    }
}
