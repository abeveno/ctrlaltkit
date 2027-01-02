//! Đọc MOBI, PRC, AZW và AZW3.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use anyhow::Result;

use super::index::Index;
use super::palm::{Database, Huffman, unpack};
use super::{NONE, from_base32, u16_at, u32_at};
use crate::css::declarations;
use crate::html::{Files, Importer};
use crate::markup::{self, Element, Node, find, find_all, parse_html, squeeze};
use crate::model::{Book, Chapter, Entry, chapters_of_ids, internal, split_flow};
use crate::{BookError, damaged};

struct Header<'a> {
    /// Số thứ tự bản ghi của chính nó: 0, hoặc phần KF8 trong file gộp.
    base: usize,
    data: &'a [u8],
    version: u32,
    utf8: bool,
    /// Bản ghi tài nguyên đầu tiên, tính từ đầu file.
    resources: Option<usize>,
    extras: HashMap<u32, Vec<&'a [u8]>>,
}

impl<'a> Header<'a> {
    fn parse(database: &Database<'a>, base: usize) -> Result<Header<'a>> {
        let data = database.get(base);
        if data.len() < 16 {
            return Err(damaged("header"));
        }
        if u16_at(data, 12) != 0 {
            return Err(BookError::Protected.into());
        }
        // Sách PalmDOC đời đầu không có phần MOBI.
        if data.get(16..20) != Some(b"MOBI") {
            return Ok(Header { base, data, version: 1, utf8: false, resources: None, extras: HashMap::new() });
        }
        let length = u32_at(data, 20) as usize;
        let mut extras: HashMap<u32, Vec<&[u8]>> = HashMap::new();
        if u32_at(data, 128) & 0x40 != 0 {
            if let Some(exth) = data.get(16 + length..).filter(|e| e.starts_with(b"EXTH")) {
                let mut position = 12;
                for _ in 0..u32_at(exth, 8) {
                    let (kind, size) = (u32_at(exth, position), u32_at(exth, position + 4) as usize);
                    let Some(value) = exth.get(position + 8..position + size) else { break };
                    extras.entry(kind).or_default().push(value);
                    position += size;
                }
            }
        }
        let resources = Some(u32_at(data, 108)).filter(|r| *r != NONE && *r != 0).map(|r| base + r as usize);
        Ok(Header { base, data, version: u32_at(data, 36), utf8: u32_at(data, 28) == 65001, resources, extras })
    }

    /// Ô 32 bit ở cuối phần đầu; phần đầu ngắn thì coi như không có.
    fn field(&self, position: usize) -> u32 {
        if position + 4 <= 16 + u32_at(self.data, 20) as usize { u32_at(self.data, position) } else { NONE }
    }

    fn number(&self, kind: u32) -> Option<u32> {
        self.extras.get(&kind).and_then(|v| v.first()).filter(|v| v.len() == 4).map(|v| u32_at(v, 0)).filter(|v| *v != NONE)
    }

    fn decode(&self, data: &[u8]) -> String {
        match self.utf8 {
            true => String::from_utf8_lossy(data).into_owned(),
            false => match std::str::from_utf8(data) {
                Ok(text) if !text.is_ascii() => text.to_owned(),
                _ => encoding_rs::WINDOWS_1252.decode_without_bom_handling(data).0.into_owned(),
            },
        }
    }

    fn texts(&self, kind: u32) -> Vec<String> {
        // Phần giới thiệu hay viết bằng HTML; các ô khác nhiều nhất là có `&amp;`.
        let plain = |text: String| if kind == 103 { markup::content(&parse_html(&text)) } else { markup::decode_entities(&text).into_owned() };
        self.extras.get(&kind).into_iter().flatten().map(|v| squeeze(&plain(self.decode(v)))).filter(|t| !t.is_empty()).collect()
    }

    fn text(&self, database: &Database<'a>) -> Result<Vec<u8>> {
        let count = u16_at(self.data, 8);
        let flags = if self.version > 1 { Some(self.field(240)).filter(|f| *f != NONE).unwrap_or(0) } else { 0 };
        let mut huffman = match u16_at(self.data, 0) {
            1 | 2 => None,
            17480 => {
                let (first, length) = (self.base + u32_at(self.data, 112) as usize, u32_at(self.data, 116) as usize);
                Some(Huffman::new(database.records.get(first..first + length).ok_or_else(|| damaged("HUFF"))?)?)
            }
            _ => return Err(damaged("compression")),
        };
        let packed = u16_at(self.data, 0) == 2;
        let mut text = Vec::new();
        // Phần dài hơn độ dài khai trong phần đầu đằng nào cũng bị cắt.
        let length = (u32_at(self.data, 4) as usize).min(LARGEST);
        for number in 1..=count {
            if text.len() >= length {
                break;
            }
            let record = database.get(self.base + number);
            let record = &record[..record.len() - trailing(record, flags)];
            match &mut huffman {
                Some(huffman) => text.extend(huffman.unpack(record, 0)?),
                None if packed => text.extend(unpack(record)),
                None => text.extend_from_slice(record),
            }
        }
        text.truncate(length);
        if text.is_empty() {
            return Err(damaged("no text"));
        }
        Ok(text)
    }
}

/// Chữ của cuốn sách dài nhất cũng chỉ vài chục MB.
const LARGEST: usize = 256 << 20;

/// Độ dài phần phụ ở cuối mỗi bản ghi chữ.
fn trailing(record: &[u8], flags: u32) -> usize {
    let mut length = 0;
    for _ in 0..(flags >> 1).count_ones() {
        let rest = &record[..record.len() - length];
        let size = rest[rest.len().saturating_sub(4)..].iter().fold(0usize, |size, b| if b & 0x80 != 0 { usize::from(b & 0x7f) } else { size << 7 | usize::from(*b) });
        length = (length + size).min(record.len());
    }
    if flags & 1 != 0 {
        if let Some(last) = record[..record.len() - length].last() {
            length = (length + usize::from(last & 3) + 1).min(record.len());
        }
    }
    length
}

pub fn read(data: &[u8]) -> Result<Book> {
    let database = Database::parse(data)?;
    let old = Header::parse(&database, 0)?;
    // File gộp: phần đời mới nằm sau, và giữ được nhiều định dạng hơn.
    let boundary = old.number(121).map(|b| b as usize).filter(|b| *b > 0 && database.get(b - 1).starts_with(b"BOUNDARY"));
    let new = match boundary {
        Some(boundary) => Some(Header::parse(&database, boundary)?),
        None => None,
    };
    let mut resources: Vec<&[u8]> = Vec::new();
    if let Some(first) = old.resources {
        resources.extend(database.records.get(first..boundary.map_or(database.records.len(), |b| b - 1)).unwrap_or_default());
    }
    if let Some(first) = new.as_ref().and_then(|h| h.resources) {
        resources.extend(database.records.get(first..).unwrap_or_default());
    }

    let header = new.as_ref().unwrap_or(&old);
    let mut book = if header.version >= 8 { read_new(&database, header, &resources)? } else { read_old(&database, header, &resources)? };

    let meta = &mut book.meta;
    let first = |kind: u32| header.texts(kind).into_iter().next().unwrap_or_default();
    let (position, length) = (u32_at(header.data, 84) as usize, u32_at(header.data, 88) as usize);
    meta.title = first(503);
    if meta.title.is_empty() && header.version > 1 {
        meta.title = header.data.get(position..position + length).map(|t| header.decode(t)).unwrap_or_default();
    }
    if meta.title.is_empty() {
        meta.title = String::from_utf8_lossy(&data[..32]).trim_end_matches('\0').replace('_', " ");
    }
    // Ghi chung nhiều tác giả trong một ô, cách nhau bằng dấu chấm phẩy hoặc "&".
    meta.authors = header.texts(100).iter().flat_map(|a| a.split([';', '&'])).map(str::to_owned).collect();
    meta.publisher = first(101);
    meta.description = first(103);
    meta.date = first(106);
    meta.language = first(524);
    meta.subjects = header.texts(105);
    book.comic = first(123) == "comic";
    book.right_to_left = header.texts(527).iter().any(|d| d == "rtl");
    if book.cover.is_none() {
        let cover = header.number(201).or(old.number(201)).and_then(|c| resources.get(c as usize));
        book.cover = cover.and_then(|data| {
            let known = book.resources.iter().position(|r| r.data == *data);
            known.or_else(|| book.add_resource(data.to_vec()))
        });
    }
    Ok(book)
}

/// Phông chữ trong bản ghi FONT: có thể nén, và nếu bị làm rối thì bỏ qua.
fn resource(record: &[u8]) -> Option<Vec<u8>> {
    if !record.starts_with(b"FONT") {
        return crate::model::sniff(record).map(|_| record.to_vec());
    }
    let (flags, start) = (u32_at(record, 8), u32_at(record, 12) as usize);
    if flags & 2 != 0 {
        return None;
    }
    let data = record.get(start..)?;
    if flags & 1 == 0 {
        return Some(data.to_vec());
    }
    let mut plain = Vec::new();
    std::io::Read::read_to_end(&mut std::io::Read::take(flate2::read::ZlibDecoder::new(data), 64 << 20), &mut plain).ok()?;
    Some(plain)
}

// ---------------------------------------------------------------- KF7

struct Numbered<'a>(&'a [&'a [u8]]);

impl Files for Numbered<'_> {
    fn resolve(&self, _: &str, link: &str) -> Option<String> {
        link.strip_prefix("recindex:").map(str::to_owned)
    }

    fn load(&mut self, path: &str) -> Option<Vec<u8>> {
        resource(self.0.get(path.parse::<usize>().ok()?.checked_sub(1)?)?)
    }
}

fn read_old(database: &Database, header: &Header, resources: &[&[u8]]) -> Result<Book> {
    let mut raw = header.text(database)?;
    if header.version == 1 && !raw.iter().take(2000).any(|b| *b == b'<') {
        return crate::plain::read_text(&crate::encoding::decode(&raw));
    }
    let contents = Index::read(database, header.base, header.field(244)).unwrap_or_default();

    // Liên kết trỏ bằng vị trí byte: cắm neo vào đúng các vị trí ấy trước khi đọc HTML.
    let mut places: BTreeSet<usize> = contents.entries.iter().filter_map(|e| e.get(1, 0)).map(|p| p as usize).collect();
    let mut position = 0;
    while let Some(found) = find_bytes(&raw[position..], b"filepos=") {
        position += found + 8;
        let digits: Vec<u8> = raw[position..].iter().copied().skip_while(|b| matches!(b, b'"' | b'\'')).take_while(u8::is_ascii_digit).collect();
        places.extend(std::str::from_utf8(&digits).ok().and_then(|d| d.parse::<usize>().ok()));
    }
    let mut marked = Vec::with_capacity(raw.len() + places.len() * 30);
    let mut last = 0;
    for place in places.into_iter().filter(|p| *p < raw.len()) {
        let place_in_tag = outside_tag(&raw, place).max(last);
        marked.extend_from_slice(&raw[last..place_in_tag]);
        marked.extend(format!("<a id=\"filepos{place}\"></a>").bytes());
        last = place_in_tag;
    }
    marked.extend_from_slice(&raw[last..]);
    raw = marked;

    let nodes = parse_html(&header.decode(&raw));
    let guide = find_all(&nodes, "reference").into_iter().find(|r| r.get("type").is_some_and(|t| t.eq_ignore_ascii_case("toc"))).and_then(|r| r.get("filepos")?.parse::<usize>().ok());
    let mut content = match find(&nodes, "body") {
        Some(body) => body.children.clone(),
        None => nodes,
    };
    // Neo đứng trước `<body>` (đầu sách) nằm ngoài phần thân: coi như không có.
    markup::walk_mut(&mut content, &mut |e| {
        if e.name == "mbp:pagebreak" {
            e.name = "pagebreak".into();
        }
        if let Some(place) = e.remove("filepos").and_then(|p| p.parse::<usize>().ok()) {
            e.set("href", format!("#filepos{place}"));
        }
        if e.name == "img" {
            if let Some(number) = ["recindex", "hirecindex", "lowrecindex"].iter().find_map(|n| e.get(n)?.parse::<usize>().ok()) {
                e.set("src", format!("recindex:{number}"));
            }
        }
        // `<p height="1em" width="2em">`: khoảng trống phía trên và thụt đầu dòng.
        if matches!(e.name.as_str(), "p" | "div" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "blockquote") {
            for (attribute, property) in [("height", "margin-top"), ("width", "text-indent")] {
                if let Some(value) = e.remove(attribute) {
                    let value = if value.bytes().all(|b| b.is_ascii_digit()) { format!("{value}px") } else { value };
                    let declaration = format!("{property}:{value}");
                    if declarations(&declaration) != Default::default() {
                        e.add_style(&declaration);
                    }
                }
            }
        }
    });

    let mut book = Book::default();
    Importer::default().pictures(&mut book, &mut Numbered(resources), "", &mut content);
    // Sách do công cụ cũ tạo ra: đoạn văn sát nhau, chỉ phân biệt bằng thụt đầu dòng.
    book.styles.push("p { margin: 0; text-indent: 1.5em } h1, h2, h3 { text-align: center }".into());
    let mut chapters = split_flow(content, vec![0], false);
    let ids = chapters_of_ids(&chapters);
    let place_of = |place: usize| ids.get(&format!("filepos{place}")).copied();
    let mut entries: Vec<(usize, usize, String)> =
        contents.entries.iter().filter_map(|e| Some((e.get(1, 0)? as usize, e.get(4, 0).unwrap_or(0) as usize, header.decode(contents.text(e.get(3, 0)?))))).collect();
    entries.sort();
    for (place, level, title) in entries {
        if let Some(chapter) = place_of(place) {
            book.toc.push(Entry { level, title, chapter, anchor: Some(format!("filepos{place}")) });
        }
    }
    if let Some(chapter) = guide.and_then(place_of) {
        let page = &chapters[chapter].body.children;
        if book.toc.is_empty() {
            // Không có bảng mục lục: lấy các liên kết trên trang mục lục.
            read_contents_page(page, 0, &mut book.toc);
        } else if chapter + 1 == chapters.len() && is_only_links(page, book.toc.len()) {
            // Trang mục lục do công cụ làm sách thêm vào cuối, trùng với bảng mục lục.
            chapters.pop();
            book.toc.retain(|e| e.chapter < chapter);
        }
    }
    book.chapters = chapters;
    Ok(book)
}

/// Danh sách liên kết; bậc của mục là số lần lồng trong `<ul>`, `<ol>` hoặc `<blockquote>`.
fn read_contents_page(nodes: &[Node], depth: usize, entries: &mut Vec<Entry>) {
    for element in nodes.iter().filter_map(Node::element) {
        if element.name == "a" {
            if let Some((chapter, anchor)) = element.get("href").and_then(crate::model::parse_internal) {
                entries.push(Entry { level: depth.saturating_sub(1), title: squeeze(&element.content()), chapter, anchor: anchor.map(str::to_owned) });
            }
        } else {
            read_contents_page(&element.children, depth + usize::from(matches!(element.name.as_str(), "ul" | "ol" | "blockquote")), entries);
        }
    }
}

/// Trang chỉ gồm một dòng tiêu đề và đúng chừng ấy liên kết vào trong sách.
fn is_only_links(page: &[Node], count: usize) -> bool {
    let mut linked = String::new();
    let mut links = 0;
    markup::walk(page, &mut |e| {
        if e.name == "a" && e.get("href").is_some_and(|l| l.starts_with("book:")) {
            linked += &e.content();
            links += 1;
        }
    });
    let letters = |text: &str| text.chars().filter(|c| c.is_alphanumeric()).count();
    links >= count && letters(&markup::content(page)) <= letters(&linked) + 40
}

fn find_bytes(data: &[u8], wanted: &[u8]) -> Option<usize> {
    let first = wanted[0];
    let mut position = 0;
    while let Some(found) = data[position..].iter().position(|b| *b == first) {
        if data[position + found..].starts_with(wanted) {
            return Some(position + found);
        }
        position += found + 1;
    }
    None
}

/// Vị trí rơi vào giữa một thẻ thì lùi về trước thẻ, rơi vào giữa một chữ thì lùi về đầu chữ.
fn outside_tag(raw: &[u8], place: usize) -> usize {
    for position in (0..place).rev().take(3000) {
        match raw[position] {
            b'<' => return position,
            b'>' => break,
            _ => {}
        }
    }
    let mut place = place;
    while place > 0 && raw[place] & 0xc0 == 0x80 {
        place -= 1;
    }
    place
}

// ---------------------------------------------------------------- KF8

struct Flows<'a> {
    flows: Vec<&'a [u8]>,
    resources: &'a [&'a [u8]],
}

impl Files for Flows<'_> {
    fn resolve(&self, _: &str, link: &str) -> Option<String> {
        let link = link.trim().strip_prefix("kindle:")?;
        Some(link.split('?').next().unwrap_or(link).to_owned())
    }

    fn load(&mut self, path: &str) -> Option<Vec<u8>> {
        let (kind, number) = path.split_once(':')?;
        let number = from_base32(number)?;
        match kind {
            "flow" => self.flows.get(number).map(|f| f.to_vec()),
            "embed" => resource(self.resources.get(number.checked_sub(1)?)?),
            _ => None,
        }
    }
}

/// Một file HTML được ghép lại từ khung và các mảnh.
struct Part {
    /// Vị trí trong toàn bộ phần chữ.
    start: usize,
    text: Vec<u8>,
}

fn read_new(database: &Database, header: &Header, resources: &[&[u8]]) -> Result<Book> {
    let raw = header.text(database)?;
    let table = header.field(192);
    let mut flows: Vec<&[u8]> = Vec::new();
    if table != NONE {
        let record = database.get(header.base + table as usize);
        if record.starts_with(b"FDST") {
            for index in 0..(u32_at(record, 8) as usize).min(record.len() / 8) {
                let (start, end) = (u32_at(record, 12 + 8 * index) as usize, u32_at(record, 16 + 8 * index) as usize);
                flows.push(raw.get(start..end.min(raw.len())).unwrap_or_default());
            }
        }
    }
    if flows.is_empty() {
        flows.push(&raw);
    }
    let html = flows[0];
    let fragments = Index::read(database, header.base, header.field(248))?;
    let skeletons = Index::read(database, header.base, header.field(252))?;

    let inserts: Vec<usize> = fragments.entries.iter().map(|e| e.name.trim().parse().unwrap_or(0)).collect();
    let mut parts: Vec<Part> = Vec::new();
    let mut total = 0;
    let mut fragment = 0;
    for skeleton in &skeletons.entries {
        let count = skeleton.get(1, 0).unwrap_or(0) as usize;
        let (start, length) = (skeleton.get(6, 0).unwrap_or(0) as usize, skeleton.get(6, 1).unwrap_or(0) as usize);
        let mut end = start + length;
        let mut text = html.get(start..end).ok_or_else(|| damaged("skeleton"))?.to_vec();
        for _ in 0..count {
            let (Some(place), Some(entry)) = (inserts.get(fragment), fragments.entries.get(fragment)) else { break };
            let size = entry.get(6, 1).unwrap_or(0) as usize;
            let piece = html.get(end..end + size).ok_or_else(|| damaged("fragment"))?;
            let place = place.saturating_sub(start).min(text.len());
            text.splice(place..place, piece.iter().copied());
            end += size;
            fragment += 1;
        }
        // Các khung không chồng lên nhau, nên cộng lại không thể dài hơn cả sách.
        total += text.len();
        if total > html.len() * 2 {
            return Err(damaged("skeleton"));
        }
        parts.push(Part { start, text });
    }
    if parts.is_empty() {
        parts.push(Part { start: 0, text: html.to_vec() });
    }

    // Vị trí mà liên kết và mục lục trỏ tới.
    let place = |fragment: usize, offset: usize| inserts.get(fragment).map(|i| i + offset);
    let mut targets: BTreeSet<usize> = BTreeSet::new();
    for part in &parts {
        let mut position = 0;
        while let Some(found) = find_bytes(&part.text[position..], b"kindle:pos:fid:") {
            position += found;
            targets.extend(part.text.get(position..position + 34).and_then(|l| position_of(&String::from_utf8_lossy(l), &place)));
            position += 15;
        }
    }
    let contents = Index::read(database, header.base, header.field(244)).unwrap_or_default();
    let mut entries: Vec<(usize, usize, String)> = contents
        .entries
        .iter()
        .filter_map(|e| Some((place(e.get(6, 0)? as usize, e.get(6, 1)? as usize)?, e.get(4, 0).unwrap_or(0) as usize, header.decode(contents.text(e.get(3, 0)?)))))
        .collect();
    entries.sort();
    targets.extend(entries.iter().map(|e| e.0));

    let anchors = mark_targets(&mut parts, &targets);
    let link_to = |place: usize| anchors.get(&place).map(|(chapter, anchor)| internal(*chapter, anchor.as_deref()));

    let mut book = Book::default();
    let mut files = Flows { flows: flows.clone(), resources };
    let mut importer = Importer::default();
    for part in &parts {
        let nodes = parse_html(&header.decode(&part.text));
        let styles = importer.styles_of(&mut book, &mut files, "", &nodes);
        let mut body = find(&nodes, "body").cloned().unwrap_or_else(|| Element::new("body").holding(nodes));
        importer.pictures(&mut book, &mut files, "", &mut body.children);
        markup::walk_mut(&mut body.children, &mut |e| {
            let Some(link) = e.get("href").filter(|l| l.starts_with("kindle:pos:")) else { return };
            match position_of(link, &place).and_then(&link_to) {
                Some(link) => e.set("href", link),
                None => drop(e.remove("href")),
            }
        });
        book.chapters.push(Chapter { body, styles });
    }
    for (place, level, title) in entries {
        if let Some((chapter, anchor)) = anchors.get(&place) {
            book.toc.push(Entry { level, title, chapter: *chapter, anchor: anchor.clone() });
        }
    }
    Ok(book)
}

/// `kindle:pos:fid:0001:off:0000000A` thành vị trí trong phần chữ.
fn position_of(link: &str, place: &dyn Fn(usize, usize) -> Option<usize>) -> Option<usize> {
    let mut parts = link.strip_prefix("kindle:pos:fid:")?.split(':');
    let fragment = from_base32(parts.next()?)?;
    parts.next().filter(|o| *o == "off")?;
    place(fragment, from_base32(parts.next()?)?)
}

/// Gắn `id` vào thẻ ở từng vị trí, trả về chương và neo của vị trí ấy. Neo là `None` khi vị trí nằm ở đầu chương.
fn mark_targets(parts: &mut [Part], targets: &BTreeSet<usize>) -> BTreeMap<usize, (usize, Option<String>)> {
    let mut anchors = BTreeMap::new();
    for (index, part) in parts.iter_mut().enumerate() {
        let body = find_bytes(&part.text, b"<body").and_then(|b| Some(b + part.text[b..].iter().position(|c| *c == b'>')? + 1)).unwrap_or(0);
        let end = part.start + part.text.len();
        let mut inserts: Vec<(usize, String)> = Vec::new();
        for target in targets.range(part.start..end) {
            let position = target - part.start;
            if position <= body && part.text.get(body..).is_some_and(|t| !t.starts_with(b"<") || position < body) {
                anchors.insert(*target, (index, None));
                continue;
            }
            let id = format!("fcpos{target}");
            let is_open = part.text[position] == b'<' && part.text.get(position + 1).is_some_and(u8::is_ascii_alphabetic);
            if is_open {
                let length = part.text[position..].iter().position(|b| *b == b'>').unwrap_or(part.text.len() - position);
                let tag = String::from_utf8_lossy(&part.text[position..position + length]).into_owned();
                let known = parse_html(&format!("{tag}>")).first().and_then(Node::element).and_then(|e| e.get("id").map(str::to_owned));
                match known {
                    Some(id) => drop(anchors.insert(*target, (index, Some(id)))),
                    None => {
                        let name = tag.find(|c: char| c.is_whitespace() || c == '/').unwrap_or(tag.len());
                        inserts.push((position + name, format!(" id=\"{id}\"")));
                        anchors.insert(*target, (index, Some(id)));
                    }
                }
            } else {
                inserts.push((outside_tag(&part.text, position), format!("<a id=\"{id}\"></a>")));
                anchors.insert(*target, (index, Some(id)));
            }
        }
        for (position, text) in inserts.into_iter().rev() {
            part.text.splice(position..position, text.into_bytes());
        }
    }
    anchors
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trailing_data() {
        // Một mục phụ dài 3 byte (kể cả byte độ dài) rồi phần chữ dở dang dài 2 byte.
        assert_eq!(trailing(b"abc\xe1\xba\x02xy\x83", 0b11), 6);
        assert_eq!(trailing(b"abc\0", 1), 1);
        assert_eq!(trailing(b"", 0b111), 0);
        assert_eq!(trailing(b"a\xff", 0b10), 2);
    }

    #[test]
    fn protected_books_are_refused() {
        let mut head = vec![0; 300];
        head[13] = 2;
        head[16..20].copy_from_slice(b"MOBI");
        let data = super::super::palm::write("x", &[head, vec![1]]).unwrap();
        assert!(super::super::is_mobi(&data));
        assert_eq!(read(&data).unwrap_err().downcast_ref(), Some(&BookError::Protected));
    }
}
