//! Tài liệu Word (`.docx`), đọc và ghi không cần Office.

use std::collections::HashMap;
use std::io::{Cursor, Write};

use anyhow::Result;
use zip::write::SimpleFileOptions;

use crate::blocks::{Block, Kind, Look, Marker, Piece, blocks};
use crate::css::Align;
use crate::damaged;
use crate::encoding::now;
use crate::epub::Package;
use crate::html::cover_is_shown;
use crate::markup::{Element, Node, escape, find, find_all, parse_xml, squeeze};
use crate::model::{Book, image_size, is_external, parse_internal, plain_image, split_flow, valid_id};

// ---------------------------------------------------------------- Đọc

#[derive(Clone, Default)]
struct ParagraphStyle {
    /// Cấp tiêu đề, từ 1.
    heading: Option<u8>,
    align: Option<String>,
    look: Look,
    number: Option<(String, usize)>,
}

struct Reader {
    styles: HashMap<String, ParagraphStyle>,
    /// `numId` và cấp → có đánh số không.
    ordered: HashMap<(String, usize), bool>,
    links: HashMap<String, String>,
    pictures: HashMap<String, usize>,
    /// Chú thích đã gặp, theo thứ tự.
    notes: Vec<(&'static str, String)>,
    /// Số của từng chú thích.
    numbers: HashMap<(&'static str, String), usize>,
}

/// Thuộc tính `w:val` của phần tử con.
fn value<'a>(element: Option<&'a Element>, name: &str) -> Option<&'a str> {
    element?.child(name)?.get_local("val")
}

fn switched(properties: Option<&Element>, name: &str) -> Option<bool> {
    let element = properties?.child(name)?;
    Some(!matches!(element.get_local("val"), Some("0" | "false" | "none" | "off")))
}

fn apply_look(properties: Option<&Element>, look: &mut Look) {
    look.bold = switched(properties, "b").unwrap_or(look.bold);
    look.italic = switched(properties, "i").unwrap_or(look.italic);
    look.underline = switched(properties, "u").unwrap_or(look.underline);
    look.strike = switched(properties, "strike").unwrap_or(look.strike);
    look.small_caps = switched(properties, "smallCaps").unwrap_or(look.small_caps);
    look.shift = match value(properties, "vertAlign") {
        Some("superscript") => 1,
        Some("subscript") => -1,
        Some(_) => 0,
        None => look.shift,
    };
    if let Some(font) = properties.and_then(|p| p.child("rFonts")).and_then(|f| f.get_local("ascii")) {
        look.monospace = ["Courier New", "Consolas", "Cascadia Mono", "Cascadia Code", "Lucida Console"].contains(&font);
    }
}

fn numbering(properties: Option<&Element>) -> Option<(String, usize)> {
    let number = properties?.child("numPr")?;
    let id = value(Some(number), "numId")?;
    Some((id.to_owned(), value(Some(number), "ilvl").and_then(|l| l.parse().ok()).unwrap_or(0).min(8)))
}

fn read_styles(nodes: &[Node]) -> HashMap<String, ParagraphStyle> {
    let elements: HashMap<&str, &Element> = find_all(nodes, "style").into_iter().filter_map(|s| Some((s.get_local("styleId")?, s))).collect();
    fn resolve(id: &str, elements: &HashMap<&str, &Element>, depth: usize) -> ParagraphStyle {
        let Some(element) = elements.get(id).filter(|_| depth < 12) else { return ParagraphStyle::default() };
        let mut style = value(Some(element), "basedOn").map(|b| resolve(b, elements, depth + 1)).unwrap_or_default();
        let properties = element.child("pPr");
        let name = value(Some(element), "name").unwrap_or_default().to_lowercase();
        let level = name.strip_prefix("heading ").and_then(|l| l.trim().parse::<u8>().ok()).or_else(|| (name == "title").then_some(1));
        let outline = value(properties, "outlineLvl").and_then(|l| l.parse::<u8>().ok()).map(|l| l + 1);
        style.heading = level.or(outline).or(style.heading).filter(|l| (1..=6).contains(l));
        style.align = value(properties, "jc").map(str::to_owned).or(style.align);
        style.number = numbering(properties).or(style.number);
        apply_look(element.child("rPr"), &mut style.look);
        style
    }
    elements.keys().map(|id| (id.to_string(), resolve(id, &elements, 0))).collect()
}

fn read_numbering(nodes: &[Node]) -> HashMap<(String, usize), bool> {
    let mut abstracts: HashMap<&str, Vec<(usize, bool)>> = HashMap::new();
    for definition in find_all(nodes, "abstractNum") {
        let levels = definition.elements().filter(|e| e.is("lvl")).filter_map(|l| {
            let ordered = !matches!(value(Some(l), "numFmt"), Some("bullet" | "none"));
            Some((l.get_local("ilvl")?.parse().ok()?, ordered))
        });
        abstracts.insert(definition.get_local("abstractNumId").unwrap_or_default(), levels.collect());
    }
    let mut ordered = HashMap::new();
    for number in find_all(nodes, "num") {
        let levels = value(Some(number), "abstractNumId").and_then(|a| abstracts.get(a));
        for (level, is_ordered) in levels.into_iter().flatten() {
            ordered.insert((number.get_local("numId").unwrap_or_default().to_owned(), *level), *is_ordered);
        }
    }
    ordered
}

pub fn read(data: Vec<u8>) -> Result<Book> {
    let mut package = Package::open(data)?;
    let mut parse = |path: &str| package.text(path).map(|t| parse_xml(&t)).unwrap_or_default();
    let document = parse("word/document.xml");
    let body = find(&document, "body").ok_or_else(|| damaged("no Word document"))?.clone();
    let mut book = Book::default();
    let core = parse("docProps/core.xml");
    let field = |name: &str| find(&core, name).map(Element::content).unwrap_or_default();
    book.meta.title = field("title");
    book.meta.authors = field("creator").split([';', ',']).map(str::to_owned).collect();
    book.meta.description = field("description");
    book.meta.language = field("language");

    let mut reader = Reader { styles: read_styles(&parse("word/styles.xml")), ordered: read_numbering(&parse("word/numbering.xml")), links: HashMap::new(), pictures: HashMap::new(), notes: Vec::new(), numbers: HashMap::new() };
    let mut parts = HashMap::new();
    for (kind, path) in [("footnote", "word/footnotes.xml"), ("endnote", "word/endnotes.xml")] {
        for note in find_all(&parse(path), kind) {
            parts.insert((kind, note.get_local("id").unwrap_or_default().to_owned()), note.children.clone());
        }
    }
    let relations = parse("word/_rels/document.xml.rels");
    for relation in find_all(&relations, "Relationship") {
        let (Some(id), Some(target)) = (relation.get("Id"), relation.get("Target")) else { continue };
        if relation.get("TargetMode") == Some("External") {
            reader.links.insert(id.to_owned(), target.to_owned());
        } else if relation.get("Type").is_some_and(|t| t.ends_with("/image")) {
            let path = target.strip_prefix('/').map_or_else(|| format!("word/{target}"), str::to_owned);
            if let Some(index) = package.bytes(&path).and_then(|data| book.add_resource(data)) {
                reader.pictures.insert(id.to_owned(), index);
            }
        }
    }

    let mut content = Vec::new();
    reader.blocks(&body.children, &mut content);
    // Chú thích có thể nhắc tới chú thích khác, nên danh sách dài thêm trong lúc duyệt.
    let mut index = 0;
    while let Some((kind, id)) = reader.notes.get(index).cloned() {
        if index == 0 {
            content.push(Element::new("pagebreak").into());
        }
        let mut note = Vec::new();
        if let Some(children) = parts.get(&(kind, id.clone())) {
            reader.blocks(children, &mut note);
        }
        let back = Element::new("a").with("href", format!("#{kind}-ref-{id}")).text(format!("[{}] ", index + 1));
        match note.first_mut() {
            Some(Node::Element(first)) => first.children.insert(0, back.into()),
            _ => note.push(back.into()),
        }
        content.push(Element::new("div").with("id", format!("{kind}-{id}")).holding(note).into());
        index += 1;
    }
    book.styles.push("p { margin: 0 0 .5em 0 } td, th { border: 1px solid #999; padding: .2em .4em } table { border-collapse: collapse }".into());
    book.chapters = split_flow(content, vec![0], true);
    if book.chapters.is_empty() {
        return Err(damaged("no text"));
    }
    Ok(book)
}

impl Reader {
    fn blocks(&mut self, nodes: &[Node], target: &mut Vec<Node>) {
        // Danh sách đang mở: có đánh số không, các mục.
        let mut open: Vec<Element> = Vec::new();
        for element in nodes.iter().filter_map(Node::element) {
            match element.local() {
                "p" => self.paragraph(element, &mut open, target),
                other => {
                    close_lists(&mut open, 0, target);
                    match other {
                        "tbl" => target.push(self.table(element).into()),
                        "sdt" => {
                            if let Some(content) = element.child("sdtContent") {
                                self.blocks(&content.children, target);
                            }
                        }
                        "ins" | "customXml" | "smartTag" | "txbxContent" => self.blocks(&element.children, target),
                        _ => {}
                    }
                }
            }
        }
        close_lists(&mut open, 0, target);
    }

    fn paragraph(&mut self, element: &Element, open: &mut Vec<Element>, target: &mut Vec<Node>) {
        let properties = element.child("pPr");
        let style = value(properties, "pStyle").and_then(|id| self.styles.get(id)).cloned().unwrap_or_default();
        let outline = value(properties, "outlineLvl").and_then(|l| l.parse::<u8>().ok()).map(|l| l + 1).filter(|l| *l <= 6);
        let heading = outline.or(style.heading);
        let mut look = style.look;
        // Tiêu đề vốn đã đậm; ghi thêm thẻ đậm là thừa.
        look.bold &= heading.is_none();
        let mut content = Vec::new();
        let mut boxes = Vec::new();
        self.runs(&element.children, look, heading.is_some(), &mut content, &mut boxes);

        if switched(properties, "pageBreakBefore") == Some(true) {
            close_lists(open, 0, target);
            target.push(Element::new("pagebreak").into());
        }
        let number = numbering(properties).or(style.number).filter(|(id, _)| id != "0" && heading.is_none());
        let empty = crate::markup::content(&content).trim().is_empty() && !crate::model::has_picture(&content);
        let align = value(properties, "jc").map(str::to_owned).or(style.align);
        // Ngắt trang nằm trong đoạn: cắt đoạn tại đó.
        for (index, part) in content.split(|n| n.element().is_some_and(|e| e.is("pagebreak"))).enumerate() {
            if index > 0 {
                close_lists(open, 0, target);
                target.push(Element::new("pagebreak").into());
            }
            let has_text = !crate::markup::content(part).trim().is_empty() || crate::model::has_picture(part);
            if !has_text && (!empty || index > 0) && part.iter().all(|n| n.element().is_none()) {
                continue;
            }
            let mut paragraph = Element::new(&heading.map_or("p".into(), |l| format!("h{l}"))).holding(part.to_vec());
            match align.as_deref() {
                Some("center") => paragraph.set("style", "text-align:center"),
                Some("right" | "end") => paragraph.set("style", "text-align:right"),
                _ => {}
            }
            match &number {
                Some((id, level)) if has_text => {
                    let ordered = self.ordered.get(&(id.clone(), *level)).copied().unwrap_or(false);
                    let tag = if ordered { "ol" } else { "ul" };
                    close_lists(open, level + 1, target);
                    if open.len() == level + 1 && open[*level].name != tag {
                        close_lists(open, *level, target);
                    }
                    while open.len() <= *level {
                        open.push(Element::new(tag));
                    }
                    open[*level].children.push(Element::new("li").holding(paragraph.children).into());
                }
                _ => {
                    close_lists(open, 0, target);
                    if has_text {
                        target.push(paragraph.into());
                    } else if heading.is_none() {
                        // Dòng trống giữa hai đoạn, và những neo nằm trên nó.
                        paragraph.children.push(Node::Text("\u{a0}".into()));
                        target.push(paragraph.into());
                    }
                }
            }
        }
        if !boxes.is_empty() {
            close_lists(open, 0, target);
            target.append(&mut boxes);
        }
    }

    fn runs(&mut self, nodes: &[Node], base: Look, heading: bool, target: &mut Vec<Node>, boxes: &mut Vec<Node>) {
        for element in nodes.iter().filter_map(Node::element) {
            match element.local() {
                "r" => {
                    let mut look = base;
                    let properties = element.child("rPr");
                    apply_look(properties, &mut look);
                    look.bold &= !heading;
                    if switched(properties, "vanish") == Some(true) {
                        continue;
                    }
                    let mut content = Vec::new();
                    self.run(&element.children, &mut content, boxes);
                    push_looking(content, look, target);
                }
                "hyperlink" => {
                    let mut content = Vec::new();
                    // Màu và gạch chân của liên kết do máy đọc tự quyết định.
                    self.runs(&element.children, base, heading, &mut content, boxes);
                    let link = element.get_local("id").and_then(|id| self.links.get(id).cloned()).or_else(|| element.get_local("anchor").map(|a| format!("#{a}")));
                    match link {
                        Some(link) => target.push(Element::new("a").with("href", link).holding(content).into()),
                        None => target.append(&mut content),
                    }
                }
                "bookmarkStart" => {
                    if let Some(name) = element.get_local("name").filter(|n| *n != "_GoBack") {
                        target.push(Element::new("a").with("id", name).into());
                    }
                }
                "ins" | "smartTag" | "fldSimple" | "customXml" => self.runs(&element.children, base, heading, target, boxes),
                "sdt" => {
                    if let Some(content) = element.child("sdtContent") {
                        self.runs(&content.children, base, heading, target, boxes);
                    }
                }
                "oMath" | "oMathPara" => target.push(Node::Text(squeeze(&element.content()))),
                _ => {}
            }
        }
    }

    fn run(&mut self, nodes: &[Node], target: &mut Vec<Node>, boxes: &mut Vec<Node>) {
        for element in nodes.iter().filter_map(Node::element) {
            match element.local() {
                "t" => target.push(Node::Text(element.content())),
                "tab" => target.push(Node::Text("\u{2003}".into())),
                "noBreakHyphen" => target.push(Node::Text("\u{2011}".into())),
                "br" | "cr" if element.get_local("type") == Some("page") => target.push(Element::new("pagebreak").into()),
                "br" | "cr" => target.push(Element::new("br").into()),
                "sym" => {
                    let code = element.get_local("char").and_then(|c| u32::from_str_radix(c, 16).ok()).and_then(char::from_u32);
                    // Phông ký hiệu dùng vùng riêng F0xx: không có chữ tương đương chắc chắn.
                    target.extend(code.filter(|c| !('\u{e000}'..='\u{f8ff}').contains(c)).map(|c| Node::Text(c.to_string())));
                }
                kind @ ("footnoteReference" | "endnoteReference") => {
                    let kind = if kind == "footnoteReference" { "footnote" } else { "endnote" };
                    let id = element.get_local("id").unwrap_or_default().to_owned();
                    // Chú thích nhắc tới chính nó, hoặc được nhắc nhiều lần, vẫn chỉ in một lần.
                    let notes = &mut self.notes;
                    let number = *self.numbers.entry((kind, id.clone())).or_insert_with(|| {
                        notes.push((kind, id.clone()));
                        notes.len()
                    });
                    let link = Element::new("a").with("href", format!("#{kind}-{id}")).with("id", format!("{kind}-ref-{id}")).text(number.to_string());
                    target.push(Element::new("sup").holding(vec![link.into()]).into());
                }
                "drawing" | "pict" | "object" => {
                    let mut found = None;
                    crate::markup::walk(&element.children, &mut |e| {
                        let id = match e.local() {
                            "blip" => e.get_local("embed"),
                            "imagedata" => e.get_local("id"),
                            _ => None,
                        };
                        found = found.or(id.and_then(|id| self.pictures.get(id)).copied());
                    });
                    let alt = find(&element.children, "docPr").and_then(|p| p.get("descr")).unwrap_or_default();
                    if let Some(index) = found {
                        target.push(Element::new("img").with("src", format!("res:{index}")).with("alt", alt).into());
                    }
                    // Chữ trong hộp chữ đứng sau đoạn chứa nó.
                    if let Some(content) = find(&element.children, "txbxContent") {
                        self.blocks(&content.children, boxes);
                    }
                }
                // Word ghi mỗi hình hai lần, bản thứ hai dành cho Office cũ.
                "AlternateContent" => {
                    if let Some(chosen) = element.child("Choice").or(element.child("Fallback")) {
                        self.run(&chosen.children, target, boxes);
                    }
                }
                _ => {}
            }
        }
    }

    fn table(&mut self, element: &Element) -> Element {
        let mut table = Element::new("table");
        for row in element.elements().filter(|e| e.is("tr")) {
            let header = switched(row.child("trPr"), "tblHeader") == Some(true);
            let mut cells = Vec::new();
            for cell in row.elements().filter(|e| e.is("tc")) {
                let properties = cell.child("tcPr");
                let mut content = Vec::new();
                self.blocks(&cell.children, &mut content);
                let mut converted = Element::new(if header { "th" } else { "td" });
                if let Some(span) = value(properties, "gridSpan").filter(|s| *s != "1") {
                    converted.set("colspan", span);
                }
                cells.push(converted.holding(content).into());
            }
            table.children.push(Element::new("tr").holding(cells).into());
        }
        table
    }
}

fn close_lists(open: &mut Vec<Element>, depth: usize, target: &mut Vec<Node>) {
    while open.len() > depth {
        let list = open.pop().expect("còn danh sách");
        match open.last_mut() {
            // Danh sách con nằm trong mục cuối của danh sách cha.
            Some(parent) => {
                if parent.children.is_empty() {
                    parent.children.push(Element::new("li").into());
                }
                if let Some(Node::Element(item)) = parent.children.last_mut() {
                    item.children.push(list.into());
                }
            }
            None => target.push(list.into()),
        }
    }
}

/// Bọc chữ trong các thẻ tương ứng. Hai mẩu liền nhau cùng kiểu thì nối lại: Word hay cắt vụn một câu.
fn push_looking(content: Vec<Node>, look: Look, target: &mut Vec<Node>) {
    let tags: Vec<&str> = [
        (look.bold, "b"), (look.italic, "i"), (look.underline, "u"), (look.strike, "s"), (look.monospace, "code"), (look.shift > 0, "sup"), (look.shift < 0, "sub"),
    ]
    .into_iter()
    .filter_map(|(on, tag)| on.then_some(tag))
    .collect();
    for node in content {
        let breaks = node.element().is_some_and(|e| matches!(e.name.as_str(), "pagebreak" | "sup") || e.name == "img");
        if breaks {
            target.push(node);
            continue;
        }
        append(target, &tags, node);
    }
}

fn append(target: &mut Vec<Node>, tags: &[&str], node: Node) {
    let Some((tag, rest)) = tags.split_first() else {
        match (target.last_mut(), node) {
            (Some(Node::Text(last)), Node::Text(text)) => last.push_str(&text),
            (_, node) => target.push(node),
        }
        return;
    };
    if !matches!(target.last(), Some(Node::Element(e)) if e.name == *tag && e.attributes.is_empty()) {
        target.push(Element::new(tag).into());
    }
    if let Some(Node::Element(element)) = target.last_mut() {
        append(&mut element.children, rest, node);
    }
}

// ---------------------------------------------------------------- Ghi

const NAMESPACES: &str = "xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\" xmlns:wp=\"http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing\" xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" xmlns:pic=\"http://schemas.openxmlformats.org/drawingml/2006/picture\"";
const RELATION: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
/// Bề rộng và cao phần chữ của trang A5, đơn vị EMU (914400 mỗi inch).
const AREA: (f64, f64) = (4_320_000.0, 6_300_000.0);

struct Writer {

    /// Ảnh → mã quan hệ, rộng, cao (EMU).
    pictures: HashMap<usize, (String, u64, u64)>,
    relations: String,
    links: HashMap<String, String>,
    marks: HashMap<(usize, String), String>,
    next: usize,
    /// Danh sách đánh số: số bắt đầu của từng `numId`, tính từ 2.
    numbers: Vec<(usize, i32)>,
    /// Số vừa dùng ở mỗi cấp.
    last: Vec<Option<(usize, i32)>>,
}

pub fn write(book: &Book) -> Result<Vec<u8>> {
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default();
    let mut writer = Writer { pictures: HashMap::new(), relations: String::new(), links: HashMap::new(), marks: HashMap::new(), next: 0, numbers: Vec::new(), last: vec![None; 9] };

    let mut used: Vec<usize> = book.used_resources().into_iter().collect();
    used.sort_unstable();
    for index in used {
        let Some((data, media_type)) = book.resources.get(index).filter(|r| r.is_image()).and_then(plain_image) else { continue };
        let Some((width, height)) = image_size(&data).filter(|(w, h)| *w > 0 && *h > 0) else { continue };
        // 96 điểm ảnh mỗi inch, thu nhỏ cho vừa trang.
        let (width, height) = (f64::from(width) * 9525.0, f64::from(height) * 9525.0);
        let scale = (AREA.0 / width).min(AREA.1 / height).min(1.0);
        let name = format!("media/r{index}.{}", if media_type == "image/jpeg" { "jpeg" } else { &media_type[6..] });
        zip.start_file(format!("word/{name}"), options)?;
        zip.write_all(&data)?;
        writer.relations += &format!("<Relationship Id=\"rImage{index}\" Type=\"{RELATION}/image\" Target=\"{name}\"/>");
        writer.pictures.insert(index, (format!("rImage{index}"), (width * scale) as u64, (height * scale) as u64));
    }

    let chapters: Vec<Vec<Block>> = book.chapters.iter().map(|c| blocks(book, c)).collect();
    // Dấu trang (bookmark) chỉ tạo cho những neo có liên kết trỏ tới.
    for chapter in &chapters {
        each_piece(chapter, &mut |piece| {
            if let Piece::Text { link: Some(link), .. } = piece {
                if let Some((chapter, anchor)) = parse_internal(link) {
                    let number = writer.marks.len();
                    let key = (chapter, anchor.unwrap_or_default().to_owned());
                    // Tên dấu trang dài tối đa 40 ký tự.
                    let name: String = valid_id(&key.1).chars().take(24).collect();
                    writer.marks.entry(key).or_insert_with(|| format!("m{number}_{name}"));
                }
            }
        });
    }

    let mut body = String::new();
    if let Some(cover) = book.cover.filter(|c| !cover_is_shown(book, *c) && writer.pictures.contains_key(c)) {
        body += &format!("<w:p><w:pPr><w:jc w:val=\"center\"/></w:pPr>{}</w:p>", writer.picture(cover, ""));
    }
    for (index, chapter) in chapters.iter().enumerate() {
        // Mỗi chương một trang mới, trừ chương đầu.
        let mut fresh = !body.is_empty();
        let start = writer.marks.get(&(index, String::new())).cloned();
        if let Some(name) = start {
            writer.next += 1;
            body += &format!("<w:p><w:pPr>{}<w:spacing w:before=\"0\" w:after=\"0\" w:line=\"20\" w:lineRule=\"exact\"/></w:pPr><w:bookmarkStart w:id=\"{1}\" w:name=\"{name}\"/><w:bookmarkEnd w:id=\"{1}\"/></w:p>", if fresh { "<w:pageBreakBefore/>" } else { "" }, writer.next);
            fresh = false;
        }
        for block in chapter {
            writer.block(block, index, std::mem::take(&mut fresh) || block.page_break, &mut body);
        }
    }

    let part = |zip: &mut zip::ZipWriter<Cursor<Vec<u8>>>, name: &str, text: &str| -> Result<()> {
        zip.start_file(name, options)?;
        zip.write_all(b"<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n")?;
        zip.write_all(text.as_bytes())?;
        Ok(())
    };
    part(&mut zip, "[Content_Types].xml", "<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\"><Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/><Default Extension=\"xml\" ContentType=\"application/xml\"/><Default Extension=\"jpeg\" ContentType=\"image/jpeg\"/><Default Extension=\"png\" ContentType=\"image/png\"/><Default Extension=\"gif\" ContentType=\"image/gif\"/>\
        <Override PartName=\"/word/document.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml\"/><Override PartName=\"/word/styles.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml\"/><Override PartName=\"/word/numbering.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.numbering+xml\"/><Override PartName=\"/docProps/core.xml\" ContentType=\"application/vnd.openxmlformats-package.core-properties+xml\"/></Types>")?;
    part(&mut zip, "_rels/.rels", &format!("<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"r1\" Type=\"{RELATION}/officeDocument\" Target=\"word/document.xml\"/><Relationship Id=\"r2\" Type=\"http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties\" Target=\"docProps/core.xml\"/></Relationships>"))?;
    part(&mut zip, "word/_rels/document.xml.rels", &format!("<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rStyles\" Type=\"{RELATION}/styles\" Target=\"styles.xml\"/><Relationship Id=\"rNumbers\" Type=\"{RELATION}/numbering\" Target=\"numbering.xml\"/>{}</Relationships>", writer.relations))?;
    let meta = &book.meta;
    let time = now();
    part(&mut zip, "docProps/core.xml", &format!("<cp:coreProperties xmlns:cp=\"http://schemas.openxmlformats.org/package/2006/metadata/core-properties\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\" xmlns:dcterms=\"http://purl.org/dc/terms/\" xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\"><dc:title>{}</dc:title><dc:creator>{}</dc:creator><dc:description>{}</dc:description><dc:language>{}</dc:language><dcterms:created xsi:type=\"dcterms:W3CDTF\">{time}</dcterms:created><dcterms:modified xsi:type=\"dcterms:W3CDTF\">{time}</dcterms:modified></cp:coreProperties>", escape(&meta.title), escape(&meta.authors.join("; ")), escape(&meta.description), escape(&meta.language)))?;
    part(&mut zip, "word/styles.xml", &styles(&meta.language))?;
    part(&mut zip, "word/numbering.xml", &writer.numbering())?;
    // Khổ A5: vừa mắt khi đọc trên máy tính bảng và in thành sách.
    part(&mut zip, "word/document.xml", &format!("<w:document {NAMESPACES}><w:body>{body}<w:sectPr><w:pgSz w:w=\"8391\" w:h=\"11906\"/><w:pgMar w:top=\"964\" w:right=\"794\" w:bottom=\"964\" w:left=\"794\" w:header=\"480\" w:footer=\"480\" w:gutter=\"0\"/></w:sectPr></w:body></w:document>"))?;
    Ok(zip.finish()?.into_inner())
}

fn each_piece<'a>(blocks: &'a [Block], visit: &mut dyn FnMut(&'a Piece)) {
    for block in blocks {
        block.pieces.iter().for_each(&mut *visit);
        if let Kind::Table(rows) = &block.kind {
            rows.iter().flatten().for_each(|c| each_piece(&c.blocks, visit));
        }
    }
}

fn styles(language: &str) -> String {
    let mut text = format!("<w:styles {NAMESPACES}><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii=\"Georgia\" w:hAnsi=\"Georgia\" w:eastAsia=\"Yu Mincho\" w:cs=\"Times New Roman\"/><w:sz w:val=\"22\"/><w:lang w:val=\"{}\"/></w:rPr></w:rPrDefault><w:pPrDefault><w:pPr><w:spacing w:after=\"80\" w:line=\"288\" w:lineRule=\"auto\"/></w:pPr></w:pPrDefault></w:docDefaults><w:style w:type=\"paragraph\" w:default=\"1\" w:styleId=\"Normal\"><w:name w:val=\"Normal\"/></w:style>", escape(language));
    for level in 1..=6 {
        let size = [36, 30, 26, 24, 22, 22][level - 1];
        text += &format!("<w:style w:type=\"paragraph\" w:styleId=\"Heading{level}\"><w:name w:val=\"heading {level}\"/><w:basedOn w:val=\"Normal\"/><w:next w:val=\"Normal\"/><w:pPr><w:keepNext/><w:spacing w:before=\"{}\" w:after=\"160\"/><w:outlineLvl w:val=\"{}\"/></w:pPr><w:rPr><w:b/><w:sz w:val=\"{size}\"/></w:rPr></w:style>", if level < 3 { 360 } else { 240 }, level - 1);
    }
    text + "<w:style w:type=\"character\" w:styleId=\"Hyperlink\"><w:name w:val=\"Hyperlink\"/><w:rPr><w:color w:val=\"0563C1\"/><w:u w:val=\"single\"/></w:rPr></w:style></w:styles>"
}

impl Writer {
    fn numbering(&self) -> String {
        let levels = |bullet: bool| -> String {
            (0..9)
                .map(|level| {
                    let (format, text) = if bullet { ("bullet", ["•", "◦", "▪"][level % 3].to_owned()) } else { (["decimal", "lowerLetter", "lowerRoman"][level % 3], format!("%{}.", level + 1)) };
                    format!("<w:lvl w:ilvl=\"{level}\"><w:start w:val=\"1\"/><w:numFmt w:val=\"{format}\"/><w:lvlText w:val=\"{text}\"/><w:lvlJc w:val=\"left\"/><w:pPr><w:ind w:left=\"{}\" w:hanging=\"360\"/></w:pPr></w:lvl>", 500 * (level + 1))
                })
                .collect()
        };
        let mut text = format!("<w:numbering {NAMESPACES}><w:abstractNum w:abstractNumId=\"0\"><w:multiLevelType w:val=\"hybridMultilevel\"/>{}</w:abstractNum><w:abstractNum w:abstractNumId=\"1\"><w:multiLevelType w:val=\"hybridMultilevel\"/>{}</w:abstractNum><w:num w:numId=\"1\"><w:abstractNumId w:val=\"0\"/></w:num>", levels(true), levels(false));
        for (index, (level, start)) in self.numbers.iter().enumerate() {
            text += &format!("<w:num w:numId=\"{}\"><w:abstractNumId w:val=\"1\"/><w:lvlOverride w:ilvl=\"{level}\"><w:startOverride w:val=\"{start}\"/></w:lvlOverride></w:num>", index + 2);
        }
        text + "</w:numbering>"
    }

    fn block(&mut self, block: &Block, chapter: usize, new_page: bool, body: &mut String) {
        if let Kind::Table(rows) = &block.kind {
            if new_page || block.pieces.iter().any(|p| matches!(p, Piece::Anchor(_))) {
                *body += &format!("<w:p>{}{}</w:p>", if new_page { "<w:pPr><w:pageBreakBefore/></w:pPr>" } else { "" }, self.pieces(block, chapter));
            }
            self.table(rows, chapter, body);
            return;
        }
        let mut properties = String::new();
        // Thứ tự các phần tử trong `pPr` do chuẩn quy định.
        if let Kind::Heading(level) = block.kind {
            properties += &format!("<w:pStyle w:val=\"Heading{level}\"/>");
        }
        if new_page {
            properties += "<w:pageBreakBefore/>";
        }
        let mut left = 500 * block.quote;
        match &block.kind {
            Kind::Item { depth, marker } => {
                let depth = (*depth).min(8);
                let id = match marker {
                    Marker::Bullet => Some(1),
                    Marker::Number(number) => {
                        let id = match self.last[depth] {
                            Some((id, last)) if last + 1 == *number => id,
                            _ => {
                                self.numbers.push((depth, *number));
                                self.numbers.len() + 1
                            }
                        };
                        self.last[depth] = Some((id, *number));
                        Some(id)
                    }
                    Marker::None => None,
                };
                self.last[depth + 1..].fill(None);
                match id {
                    Some(id) => properties += &format!("<w:numPr><w:ilvl w:val=\"{depth}\"/><w:numId w:val=\"{id}\"/></w:numPr>"),
                    None => left += 500 * (depth + 1),
                }
            }
            Kind::Rule => properties += "<w:pBdr><w:bottom w:val=\"single\" w:sz=\"6\" w:space=\"1\" w:color=\"999999\"/></w:pBdr>",
            _ => {}
        }
        let first = block.indent.filter(|i| *i > 0.0 && matches!(block.kind, Kind::Paragraph) && !matches!(block.align, Some(Align::Center | Align::Right))).map_or(0, |i| (i.min(6.0) * 220.0) as i32);
        if left > 0 || first > 0 {
            properties += &format!("<w:ind w:left=\"{left}\" w:firstLine=\"{first}\"/>");
        }
        match block.align {
            Some(Align::Center) => properties += "<w:jc w:val=\"center\"/>",
            Some(Align::Right) => properties += "<w:jc w:val=\"right\"/>",
            Some(Align::Justify) => properties += "<w:jc w:val=\"both\"/>",
            _ => {}
        }
        *body += &format!("<w:p><w:pPr>{properties}</w:pPr>{}</w:p>", self.pieces(block, chapter));
    }

    fn table(&mut self, rows: &[Vec<crate::blocks::Cell>], chapter: usize, body: &mut String) {
        let columns = rows.iter().map(|r| r.iter().map(|c| c.columns).sum::<usize>()).max().unwrap_or(1);
        *body += "<w:tbl><w:tblPr><w:tblW w:w=\"5000\" w:type=\"pct\"/><w:tblBorders>";
        for side in ["top", "left", "bottom", "right", "insideH", "insideV"] {
            *body += &format!("<w:{side} w:val=\"single\" w:sz=\"4\" w:space=\"0\" w:color=\"999999\"/>");
        }
        *body += "</w:tblBorders></w:tblPr><w:tblGrid>";
        *body += &format!("<w:gridCol w:w=\"{}\"/>", 6800 / columns).repeat(columns);
        *body += "</w:tblGrid>";
        for row in rows {
            *body += "<w:tr>";
            if row.iter().all(|c| c.header) {
                *body += "<w:trPr><w:tblHeader/></w:trPr>";
            }
            let mut width = 0;
            for cell in row {
                width += cell.columns;
                *body += &format!("<w:tc><w:tcPr><w:tcW w:w=\"{}\" w:type=\"dxa\"/><w:gridSpan w:val=\"{}\"/></w:tcPr>", 6800 / columns * cell.columns, cell.columns);
                for block in &cell.blocks {
                    self.block(block, chapter, false, body);
                }
                // Ô nào cũng phải kết thúc bằng một đoạn văn.
                if cell.blocks.last().is_none_or(|b| matches!(b.kind, Kind::Table(_))) {
                    *body += "<w:p/>";
                }
                *body += "</w:tc>";
            }
            // Hàng thiếu ô (ô của hàng trên kéo xuống): bù ô trống cho đủ cột.
            for _ in width..columns {
                *body += &format!("<w:tc><w:tcPr><w:tcW w:w=\"{}\" w:type=\"dxa\"/></w:tcPr><w:p/></w:tc>", 6800 / columns);
            }
            *body += "</w:tr>";
        }
        *body += "</w:tbl><w:p/>";
    }

    fn picture(&mut self, resource: usize, alt: &str) -> String {
        let Some((id, width, height)) = self.pictures.get(&resource).cloned() else { return String::new() };
        self.next += 1;
        let (number, alt) = (self.next, escape(alt));
        format!(
            "<w:r><w:drawing><wp:inline distT=\"0\" distB=\"0\" distL=\"0\" distR=\"0\"><wp:extent cx=\"{width}\" cy=\"{height}\"/><wp:docPr id=\"{number}\" name=\"Picture {number}\" descr=\"{alt}\"/><a:graphic><a:graphicData uri=\"http://schemas.openxmlformats.org/drawingml/2006/picture\"><pic:pic><pic:nvPicPr><pic:cNvPr id=\"{number}\" name=\"Picture {number}\"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed=\"{id}\"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"{width}\" cy=\"{height}\"/></a:xfrm><a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>"
        )
    }

    fn pieces(&mut self, block: &Block, chapter: usize) -> String {
        let mut text = String::new();
        for piece in &block.pieces {
            match piece {
                Piece::Break => text += "<w:r><w:br/></w:r>",
                Piece::Image { resource, alt } => text += &self.picture(*resource, alt),
                Piece::Anchor(anchor) => {
                    if let Some(name) = self.marks.get(&(chapter, anchor.clone())) {
                        self.next += 1;
                        text += &format!("<w:bookmarkStart w:id=\"{0}\" w:name=\"{name}\"/><w:bookmarkEnd w:id=\"{0}\"/>", self.next);
                    }
                }
                Piece::Text { text: words, look, link } => {
                    let mut properties = String::new();
                    if link.is_some() {
                        properties += "<w:rStyle w:val=\"Hyperlink\"/>";
                    }
                    if look.monospace {
                        properties += "<w:rFonts w:ascii=\"Consolas\" w:hAnsi=\"Consolas\"/>";
                    }
                    for (on, tag) in [(look.bold, "<w:b/>"), (look.italic, "<w:i/>"), (look.small_caps, "<w:smallCaps/>"), (look.strike, "<w:strike/>"), (look.underline, "<w:u w:val=\"single\"/>"), (look.shift > 0, "<w:vertAlign w:val=\"superscript\"/>"), (look.shift < 0, "<w:vertAlign w:val=\"subscript\"/>")] {
                        if on {
                            properties += tag;
                        }
                    }
                    let run = format!("<w:r><w:rPr>{properties}</w:rPr><w:t xml:space=\"preserve\">{}</w:t></w:r>", escape(words));
                    text += &match link.as_deref().map(|l| (l, parse_internal(l))) {
                        Some((_, Some((chapter, anchor)))) => match self.marks.get(&(chapter, anchor.unwrap_or_default().to_owned())) {
                            Some(name) => format!("<w:hyperlink w:anchor=\"{name}\">{run}</w:hyperlink>"),
                            None => run,
                        },
                        Some((link, None)) if is_external(link) => {
                            let count = self.links.len();
                            let id = self.links.entry(link.to_owned()).or_insert_with(|| {
                                self.relations += &format!("<Relationship Id=\"rLink{count}\" Type=\"{RELATION}/hyperlink\" Target=\"{}\" TargetMode=\"External\"/>", escape(link));
                                format!("rLink{count}")
                            });
                            format!("<w:hyperlink r:id=\"{id}\">{run}</w:hyperlink>")
                        }
                        _ => run,
                    };
                }
            }
        }

        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::epub::tests::{reread, same_text, sample};
    use crate::markup::to_xhtml;

    #[test]
    fn round_trip() {
        let book = sample();
        let again = reread(read(write(&book).unwrap()).unwrap());
        same_text(&book, &again);
        assert_eq!((&again.meta.title, &again.meta.authors), (&book.meta.title, &book.meta.authors));
        assert_eq!(again.toc.iter().map(|e| (e.level, e.title.as_str())).collect::<Vec<_>>(), book.toc.iter().map(|e| (e.level, e.title.as_str())).collect::<Vec<_>>());
        let html: String = again.chapters.iter().map(|c| to_xhtml(&c.body.children)).collect();
        for part in ["<b>chào</b>", "<i>bạn</i>", "H<sub>2</sub>O", "<ul><li>Một</li><li>Hai</li></ul>", "<img src=\"res:0\" alt=\"Hình\"", "text-align:center", "<th>", "😀", "href=\"https://example.com/?a=1&amp;b=2\""] {
            assert!(html.contains(part), "{part}: {html}");
        }
        let link = find_all(&again.chapters[0].body.children, "a").into_iter().find(|a| a.content() == "mục hai").and_then(|a| a.get("href")).unwrap().to_owned();
        assert_eq!(parse_internal(&link).unwrap().0, 2, "{link}");
    }

    #[test]
    fn notes_about_themselves_end() {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let note = |id: u32| format!("<w:p><w:r><w:t>n{id}</w:t><w:footnoteReference w:id=\"1\"/><w:footnoteReference w:id=\"2\"/></w:r></w:p>");
        for (name, text) in [
            ("word/document.xml", format!("<w:document><w:body>{}</w:body></w:document>", note(0))),
            ("word/footnotes.xml", format!("<w:footnotes><w:footnote w:id=\"1\">{}</w:footnote><w:footnote w:id=\"2\">{}</w:footnote></w:footnotes>", note(1), note(2))),
        ] {
            zip.start_file(name, SimpleFileOptions::default()).unwrap();
            zip.write_all(text.as_bytes()).unwrap();
        }
        let book = reread(read(zip.finish().unwrap().into_inner()).unwrap());
        let text: String = book.chapters.iter().map(|c| c.body.content()).collect();
        assert_eq!(text.replace(char::is_whitespace, ""), "n012[1]n112[2]n212");
    }

    #[test]
    fn word_specialities() {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, text) in [
            ("word/document.xml", "<w:document><w:body>\
                <w:p><w:pPr><w:pStyle w:val=\"H\"/></w:pPr><w:r><w:rPr><w:b/></w:rPr><w:t>Tựa</w:t></w:r></w:p>\
                <w:p><w:r><w:rPr><w:b/></w:rPr><w:t>đậ</w:t></w:r><w:r><w:rPr><w:b/></w:rPr><w:t>m</w:t></w:r><w:r><w:rPr><w:b w:val=\"0\"/></w:rPr><w:t xml:space=\"preserve\"> thường</w:t><w:footnoteReference w:id=\"2\"/></w:r><w:del><w:r><w:delText>xoá</w:delText></w:r></w:del><w:ins><w:r><w:t> thêm</w:t></w:r></w:ins></w:p>\
                <w:p><w:pPr><w:numPr><w:ilvl w:val=\"0\"/><w:numId w:val=\"5\"/></w:numPr></w:pPr><w:r><w:t>a</w:t></w:r></w:p><w:p><w:pPr><w:numPr><w:ilvl w:val=\"1\"/><w:numId w:val=\"5\"/></w:numPr></w:pPr><w:r><w:t>b</w:t></w:r></w:p>\
                <w:p><w:r><w:t>trước</w:t><w:br w:type=\"page\"/><w:t>sau</w:t></w:r></w:p></w:body></w:document>"),
            ("word/styles.xml", "<w:styles><w:style w:styleId=\"H\"><w:name w:val=\"Heading 1\"/></w:style></w:styles>"),
            ("word/numbering.xml", "<w:numbering><w:abstractNum w:abstractNumId=\"0\"><w:lvl w:ilvl=\"0\"><w:numFmt w:val=\"decimal\"/></w:lvl><w:lvl w:ilvl=\"1\"><w:numFmt w:val=\"bullet\"/></w:lvl></w:abstractNum><w:num w:numId=\"5\"><w:abstractNumId w:val=\"0\"/></w:num></w:numbering>"),
            ("word/footnotes.xml", "<w:footnotes><w:footnote w:id=\"2\"><w:p><w:r><w:t>Ghi chú</w:t></w:r></w:p></w:footnote></w:footnotes>"),
        ] {
            zip.start_file(name, SimpleFileOptions::default()).unwrap();
            zip.write_all(text.as_bytes()).unwrap();
        }
        let book = reread(read(zip.finish().unwrap().into_inner()).unwrap());
        let html: Vec<String> = book.chapters.iter().map(|c| to_xhtml(&c.body.children)).collect();
        assert_eq!(html[0], "<h1 id=\"toc_1\">Tựa</h1><p><b>đậm</b> thường<sup><a href=\"book:2#footnote-2\" id=\"footnote-ref-2\">1</a></sup> thêm</p><ol><li>a<ul><li>b</li></ul></li></ol><p>trước</p>");
        assert_eq!(html[1], "<p>sau</p>");
        assert_eq!(html[2], "<div id=\"footnote-2\"><p><a href=\"book:0#footnote-ref-2\">[1] </a>Ghi chú</p></div>");
    }
}
