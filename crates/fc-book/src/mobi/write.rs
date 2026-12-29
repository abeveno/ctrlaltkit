//! Ghi sách Kindle: AZW3 (KF8) giữ nguyên HTML và CSS, MOBI đời cũ (KF7) chỉ có HTML thô sơ.

use std::collections::HashMap;
use std::io::{Cursor, Write};

use anyhow::Result;

use super::index::{self, Entry as Row, Texts, put};
use super::{NONE, base32, palm};
use crate::blocks::{Block, Kind, Look, Marker, Piece, blocks};
use crate::css::{Align, map_urls};
use crate::epub::{first_picture, identifier, unique};
use crate::markup::{self, Element, Node, escape, to_xhtml};
use crate::model::{Book, image_size, is_external, parse_internal, parse_resource, plain_image};

const RECORD: usize = 4096;
/// Các mảnh HTML của KF8 dài cỡ này.
const CHUNK: usize = 8192;

// ---------------------------------------------------------------- Phần chung

/// Cắt chữ thành bản ghi 4096 byte. Chữ cái nhiều byte bị cắt đôi thì phần còn lại được chép thêm vào cuối bản ghi.
fn text_records(text: &[u8]) -> Vec<Vec<u8>> {
    text.chunks(RECORD)
        .enumerate()
        .map(|(number, piece)| {
            let mut record = palm::pack(piece);
            let rest = &text[(number * RECORD + piece.len())..];
            let overlap = rest.iter().take_while(|b| **b & 0xc0 == 0x80).count().min(3);
            record.extend_from_slice(&rest[..overlap]);
            record.push(overlap as u8);
            record
        })
        .collect()
}

struct Extras(Vec<(u32, Vec<u8>)>);

impl Extras {
    fn new(book: &Book) -> Extras {
        let meta = &book.meta;
        let mut extras = Extras(Vec::new());
        meta.authors.iter().for_each(|a| extras.text(100, a));
        extras.text(101, &meta.publisher);
        extras.text(103, &meta.description);
        meta.subjects.iter().for_each(|s| extras.text(105, s));
        extras.text(106, &meta.date);
        extras.text(108, "Ctrl-Alt-Kit");
        extras.text(112, &identifier(book));
        extras.text(113, &unique(book));
        // "EBOK" đưa sách vào mục Sách thay vì Tài liệu.
        extras.text(501, "EBOK");
        extras.text(503, &meta.title);
        extras.text(524, &meta.language);
        if book.right_to_left {
            extras.text(527, "rtl");
        }
        for (kind, value) in [(204, 201), (205, 2), (206, 9), (207, 0)] {
            extras.number(kind, value);
        }
        extras.text(535, "0730-890adc2");
        extras
    }

    fn text(&mut self, kind: u32, value: &str) {
        if !value.is_empty() {
            self.0.push((kind, value.as_bytes().to_vec()));
        }
    }

    fn number(&mut self, kind: u32, value: u32) {
        self.0.push((kind, value.to_be_bytes().to_vec()));
    }

    fn encode(mut self) -> Vec<u8> {
        self.0.sort_by_key(|e| e.0);
        let mut body = Vec::new();
        for (kind, value) in &self.0 {
            body.extend(kind.to_be_bytes());
            body.extend((value.len() as u32 + 8).to_be_bytes());
            body.extend(value);
        }
        let mut data = b"EXTH".to_vec();
        data.extend((body.len() as u32 + 12).to_be_bytes());
        data.extend((self.0.len() as u32).to_be_bytes());
        data.extend(body);
        data.resize(data.len().next_multiple_of(4), 0);
        data
    }
}

/// Bản ghi 0. `fields` là các ô còn lại: vị trí và giá trị.
/// Mã ngôn ngữ của Windows mà máy Kindle dùng; 0 là không rõ.
#[cfg(windows)]
fn language_code(name: &str) -> u32 {
    // SAFETY: chỉ tra một tên ngôn ngữ.
    let code = unsafe { windows::Win32::Globalization::LocaleNameToLCID(&windows::core::HSTRING::from(name), 0) } & 0xffff;
    // 0x1000 là "ngôn ngữ không có mã riêng".
    if code == 0x1000 { 0 } else { code }
}

#[cfg(not(windows))]
fn language_code(name: &str) -> u32 {
    // Tên đầy đủ đứng trước tên ngắn.
    const CODES: [(&str, u32); 44] = [
        ("zh-tw", 0x404), ("zh-hk", 0xc04), ("zh-hant", 0x404), ("en-gb", 0x809), ("pt-br", 0x416), ("es-mx", 0x80a), ("fr-ca", 0xc0c),
        ("vi", 0x42a), ("en", 0x409), ("zh", 0x804), ("ja", 0x411), ("ko", 0x412), ("fr", 0x40c), ("de", 0x407), ("es", 0xc0a),
        ("it", 0x410), ("pt", 0x816), ("ru", 0x419), ("nl", 0x413), ("pl", 0x415), ("cs", 0x405), ("sk", 0x41b), ("hu", 0x40e),
        ("ro", 0x418), ("bg", 0x402), ("el", 0x408), ("tr", 0x41f), ("uk", 0x422), ("sv", 0x41d), ("da", 0x406), ("fi", 0x40b),
        ("nb", 0x414), ("no", 0x414), ("hr", 0x41a), ("sr", 0x241a), ("sl", 0x424), ("lt", 0x427), ("lv", 0x426), ("et", 0x425),
        ("id", 0x421), ("ms", 0x43e), ("th", 0x41e), ("hi", 0x439), ("ar", 0x401),
    ];
    let name = name.trim().to_lowercase().replace('_', "-");
    CODES.iter().find(|(key, _)| name == *key || name.strip_prefix(key).is_some_and(|rest| rest.starts_with('-'))).map_or(0, |(_, code)| *code)
}

fn head(book: &Book, version: u32, text: usize, records: usize, fields: &[(usize, u32)], extras: Extras) -> Vec<u8> {
    let length = if version >= 8 { 264 } else { 232 };
    let mut data = vec![0; 16 + length];
    data[1] = 2;
    put(&mut data, 4, text as u32);
    data[8..10].copy_from_slice(&(records as u16).to_be_bytes());
    data[10..12].copy_from_slice(&(RECORD as u16).to_be_bytes());
    data[16..20].copy_from_slice(b"MOBI");
    data[40..80].fill(0xff);
    data[164..172].fill(0xff);
    data[224..228].fill(0xff);
    data[232..240].fill(0xff);
    let id = identifier(book).bytes().fold(0x811c_9dc5u32, |h, b| (h ^ u32::from(b)).wrapping_mul(0x0100_0193));
    let language = language_code(&book.meta.language);
    let extras = extras.encode();
    let title = book.meta.title.as_bytes();
    for (position, value) in [
        (20, length as u32),
        (24, 2),
        (28, 65001),
        (32, id),
        (36, version),
        (84, (data.len() + extras.len()) as u32),
        (88, title.len() as u32),
        (92, language),
        (104, version),
        (128, 0x50),
        (240, 1),
    ] {
        put(&mut data, position, value);
    }
    fields.iter().for_each(|(position, value)| put(&mut data, *position, *value));
    data.extend(extras);
    data.extend(title);
    data.extend([0, 0]);
    data.resize(data.len().next_multiple_of(4) + 8192, 0);
    data
}

fn flis() -> Vec<u8> {
    let mut data = b"FLIS".to_vec();
    data.extend([0, 0, 0, 8, 0, 0x41, 0, 0, 0, 0, 0, 0, 0xff, 0xff, 0xff, 0xff, 0, 1, 0, 3, 0, 0, 0, 3, 0, 0, 0, 1, 0xff, 0xff, 0xff, 0xff]);
    data
}

fn fcis(text: usize) -> Vec<u8> {
    let mut data = b"FCIS".to_vec();
    for value in [0x14, 0x10, 2, 0, text as u32, 0, 0x28, 0, 0x28, 8, 0x0001_0001, 0] {
        data.extend(value.to_be_bytes());
    }
    data
}

const END: &[u8] = &[0xe9, 0x8e, 0x0d, 0x0a];

/// Ảnh thu nhỏ của bìa cho màn hình thư viện.
fn thumbnail(data: &[u8], width: u32, height: u32) -> Option<Vec<u8>> {
    jpeg(&image::load_from_memory(data).ok()?.thumbnail(width, height), 85)
}

/// JPEG không có độ trong suốt: chỗ trong suốt thành trắng.
fn jpeg(picture: &image::DynamicImage, quality: u8) -> Option<Vec<u8>> {
    let mut picture = picture.to_rgba8();
    for pixel in picture.pixels_mut() {
        let alpha = u32::from(pixel[3]);
        for channel in 0..3 {
            pixel[channel] = ((u32::from(pixel[channel]) * alpha + 255 * (255 - alpha)) / 255) as u8;
        }
    }
    let mut data = Cursor::new(Vec::new());
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut data, quality).encode_image(&image::DynamicImage::from(picture).to_rgb8()).ok()?;
    Some(data.into_inner())
}

/// Một mục của mục lục, đã xếp theo chiều rộng: mọi mục bậc trên đứng trước bậc dưới, con của một mục nằm liền nhau.
struct Contents {
    title: String,
    depth: u32,
    start: usize,
    length: usize,
    parent: Option<usize>,
    children: Option<(usize, usize)>,
    /// Mảnh và vị trí trong mảnh, chỉ dùng cho KF8.
    place: (usize, usize),
}

/// `entries` gồm bậc, tiêu đề, vị trí, nơi đến.
fn contents(entries: &[(usize, String, usize, (usize, usize))], end: usize) -> Vec<Contents> {
    // Bậc nhảy cóc (h1 rồi h3) được kéo về liền nhau.
    let mut parents: Vec<Option<usize>> = Vec::new();
    let mut depths: Vec<usize> = Vec::new();
    for (index, entry) in entries.iter().enumerate() {
        let mut parent = index.checked_sub(1);
        while let Some(candidate) = parent.filter(|p| entries[*p].0 >= entry.0) {
            parent = parents[candidate];
        }
        depths.push(parent.map_or(0, |p| depths[p] + 1));
        parents.push(parent);
    }
    let mut order: Vec<usize> = (0..entries.len()).collect();
    // Sắp xếp giữ thứ tự: theo bậc, rồi theo thứ tự trong sách; con của cùng một mục vẫn liền nhau.
    order.sort_by_key(|i| depths[*i]);
    let mut place = vec![0; entries.len()];
    order.iter().enumerate().for_each(|(new, old)| place[*old] = new);
    order
        .iter()
        .map(|&index| {
            let next = (index + 1..entries.len()).find(|n| depths[*n] <= depths[index]).map_or(end, |n| entries[n].2);
            let mut children = (0..entries.len()).filter(|c| parents[*c] == Some(index)).map(|c| place[c]);
            let first = children.next();
            let (_, title, start, target) = &entries[index];
            Contents {
                title: title.clone(),
                depth: depths[index] as u32,
                start: *start,
                length: next.saturating_sub(*start),
                parent: parents[index].map(|p| place[p]),
                children: first.map(|f| (f, children.last().unwrap_or(f))),
                place: *target,
            }
        })
        .collect()
}

fn contents_index(nodes: &[Contents], with_place: bool) -> Vec<Vec<u8>> {
    let mut texts = Texts::default();
    let width = format!("{:X}", nodes.len()).len().max(3);
    let rows: Vec<Row> = nodes
        .iter()
        .enumerate()
        .map(|(number, node)| {
            let mut tags = std::collections::BTreeMap::from([(1, vec![node.start as u32]), (2, vec![node.length as u32]), (3, vec![texts.add(&node.title)]), (4, vec![node.depth])]);
            if let Some(parent) = node.parent {
                tags.insert(21, vec![parent as u32]);
            }
            if let Some((first, last)) = node.children {
                tags.insert(22, vec![first as u32]);
                tags.insert(23, vec![last as u32]);
            }
            if with_place {
                tags.insert(6, vec![node.place.0 as u32, node.place.1 as u32]);
            }
            Row { name: format!("{number:0width$X}"), tags }
        })
        .collect();
    let mut rules = vec![(1, 1, 1), (2, 1, 2), (3, 1, 4), (4, 1, 8), (21, 1, 16), (22, 1, 32), (23, 1, 64)];
    if with_place {
        rules.push((6, 2, 128));
    }
    index::write(&rows, &rules, texts)
}

/// Ảnh và phông chữ, đánh số từ 1 theo thứ tự bản ghi.
#[derive(Default)]
struct Media {
    records: Vec<Vec<u8>>,
    numbers: HashMap<usize, (usize, &'static str)>,
}

impl Media {
    fn add(&mut self, data: Vec<u8>) -> usize {
        self.records.push(data);
        self.records.len()
    }

    /// Bìa và ảnh thu nhỏ của nó: vị trí tính từ 0.
    fn cover(&mut self, book: &Book, extras: &mut Extras, size: (u32, u32)) -> Option<usize> {
        let cover = book.cover?;
        let number = self.numbers.get(&cover)?.0;
        extras.number(201, number as u32 - 1);
        extras.number(203, 0);
        if let Some(small) = thumbnail(&book.resources[cover].data, size.0, size.1) {
            let small = self.add(small);
            extras.number(202, small as u32 - 1);
        }
        Some(number)
    }
}

// ---------------------------------------------------------------- KF8

/// Mảnh HTML và chỗ chèn nó vào khung.
struct Chunk {
    file: usize,
    /// Mã của thẻ chứa mảnh này.
    holder: String,
    /// Vị trí chèn, tính từ đầu phần chữ.
    insert: usize,
    /// Vị trí của mảnh trong các mảnh cùng khung.
    start: usize,
    text: String,
}

/// Khung của một chương: chữ trước, và các mảnh nằm giữa.
struct Frame {
    text: String,
    /// Vị trí trong khung, mã thẻ chứa, nội dung mảnh.
    pieces: Vec<(usize, String, String)>,
}

impl Frame {
    /// Thẻ nhỏ gom vào mảnh hiện tại; thẻ quá lớn thì thẻ ở lại khung, còn nội dung chia tiếp.
    fn fill(&mut self, element: &Element) {
        let holder = element.get("aid").unwrap_or_default().to_owned();
        let mut piece = String::new();
        for child in &element.children {
            let mut parts = vec![to_xhtml(std::slice::from_ref(child))];
            if parts[0].len() > CHUNK {
                match child {
                    Node::Text(text) => {
                        // Cắt trước khi đổi ký tự đặc biệt, để không cắt vào giữa `&amp;`.
                        parts.clear();
                        let mut rest = text.as_str();
                        while !rest.is_empty() {
                            let mut end = rest.len().min(CHUNK / 2);
                            while !rest.is_char_boundary(end) {
                                end -= 1;
                            }
                            parts.push(escape(&rest[..end]));
                            rest = &rest[end..];
                        }
                    }
                    Node::Element(big) if big.get("aid").is_some() && !big.children.is_empty() && !matches!(big.name.as_str(), "table" | "svg") => {
                        self.push(&holder, &mut piece);
                        let mut shell = big.clone();
                        shell.children.clear();
                        let shell = to_xhtml(&[shell.into()]);
                        let (open, close) = shell.split_at(shell.len() - big.name.len() - 3);
                        self.text.push_str(open);
                        self.fill(big);
                        self.text.push_str(close);
                        continue;
                    }
                    Node::Element(_) => {}
                }
            }
            for part in parts {
                if !piece.is_empty() && piece.len() + part.len() > CHUNK {
                    self.push(&holder, &mut piece);
                }
                piece.push_str(&part);
            }
        }
        self.push(&holder, &mut piece);
    }

    fn push(&mut self, holder: &str, piece: &mut String) {
        if !piece.is_empty() {
            self.pieces.push((self.text.len(), holder.to_owned(), std::mem::take(piece)));
        }
    }
}

/// Thẻ được đánh mã `aid`, để Kindle nhớ vị trí đang đọc và chỗ ghi chú.
const MARKED: &[&str] = &[
    "a", "abbr", "address", "article", "aside", "b", "bdo", "blockquote", "body", "cite", "code", "dd", "del", "dfn", "div", "dl", "dt", "em", "figcaption", "figure", "footer", "h1", "h2",
    "h3", "h4", "h5", "h6", "header", "i", "ins", "kbd", "li", "mark", "nav", "ol", "p", "pre", "q", "rp", "rt", "samp", "section", "small", "span", "strong", "sub", "sup", "time", "ul",
    "var",
];

/// Chỗ dành sẵn cho địa chỉ, dài đúng bằng địa chỉ thật để không xê dịch vị trí nào.
fn target_link(fragment: usize, offset: usize) -> String {
    format!("kindle:pos:fid:{}:off:{}", base32(fragment, 4), base32(offset, 10))
}

const WAITING: usize = 32usize.pow(4) / 2;

pub fn write_new(book: &Book) -> Result<Vec<u8>> {
    let mut extras = Extras::new(book);
    let mut media = Media::default();
    let mut flows: Vec<Vec<u8>> = Vec::new();
    let mut used: Vec<usize> = book.used_resources().into_iter().filter(|r| *r < book.resources.len()).collect();
    used.sort_unstable();
    let mut drawings: HashMap<usize, usize> = HashMap::new();
    for index in used {
        let resource = &book.resources[index];
        if resource.media_type == "image/svg+xml" {
            // Số của nhánh chữ được xếp sau, vì các bảng định dạng đứng trước.
            drawings.insert(index, 1 + book.styles.len() + drawings.len());
        } else if resource.is_image() {
            if let Some((data, media_type)) = plain_image(resource) {
                let number = media.add(data);
                media.numbers.insert(index, (number, media_type));
            }
        } else if matches!(resource.media_type, "font/ttf" | "font/otf") {
            let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
            encoder.write_all(&resource.data)?;
            let mut data = b"FONT".to_vec();
            for value in [resource.data.len() as u32, 1, 24, 0, 24] {
                data.extend(value.to_be_bytes());
            }
            data.extend(encoder.finish()?);
            let number = media.add(data);
            media.numbers.insert(index, (number, "application/x-font-truetype"));
        }
    }
    let address = |link: &str| {
        let index = parse_resource(link)?;
        if let Some(flow) = drawings.get(&index) {
            return Some(format!("kindle:flow:{}?mime=image/svg+xml", base32(*flow, 4)));
        }
        media.numbers.get(&index).map(|(number, media_type)| format!("kindle:embed:{}?mime={media_type}", base32(*number, 4)))
    };
    flows.extend(book.styles.iter().map(|s| map_urls(s, &address).into_bytes()));
    let mut order: Vec<(&usize, &usize)> = drawings.iter().collect();
    order.sort_by_key(|(_, flow)| **flow);
    flows.extend(order.into_iter().map(|(index, _)| book.resources[*index].data.clone()));

    // Khung và mảnh của từng chương.
    let mut mark = 0;
    let mut marks: HashMap<(usize, String), String> = HashMap::new();
    let mut links: Vec<(usize, Option<String>)> = Vec::new();
    let mut raw = String::new();
    let mut frames: Vec<(usize, usize, usize)> = Vec::new();
    let mut chunks: Vec<Chunk> = Vec::new();
    for (number, chapter) in book.chapters.iter().enumerate() {
        let mut body = [Node::from(chapter.body.clone())];
        // Hình vẽ SVG nằm ngay trong trang được tách ra thành nhánh riêng, như kindlegen vẫn làm.
        take_drawings(&mut body, &mut flows, &address);
        markup::walk_mut(&mut body, &mut |e| {
            for name in ["href", "src"] {
                let Some(link) = e.get(name) else { continue };
                if let Some((chapter, anchor)) = parse_internal(link) {
                    links.push((chapter, anchor.map(str::to_owned)));
                    e.set(name, target_link(WAITING, links.len() - 1));
                } else if link.starts_with("res:") {
                    match address(link) {
                        Some(link) => e.set(name, link),
                        None => drop(e.remove(name)),
                    }
                }
            }
            if let Some(style) = e.get("style").filter(|s| s.contains("url(")) {
                let style = map_urls(style, &address);
                e.set("style", style);
            }
            e.remove("aid");
            if MARKED.contains(&e.name.as_str()) || e.get("id").is_some() {
                let code = base32(mark, 1);
                mark += 1;
                if let Some(id) = e.get("id") {
                    marks.entry((number, id.to_owned())).or_insert_with(|| code.clone());
                }
                e.attributes.insert(0, ("aid".into(), code));
            }
        });
        let Node::Element(body) = &body[0] else { unreachable!("thân trang luôn là một thẻ") };
        let mut shell = body.clone();
        shell.children.clear();
        let shell = to_xhtml(&[shell.into()]);
        let mut top: String = chapter.styles.iter().map(|s| format!("<link rel=\"stylesheet\" type=\"text/css\" href=\"kindle:flow:{}?mime=text/css\"/>\n", base32(s + 1, 4))).collect();
        if let Some((width, height)) = Some(chapter).filter(|_| book.comic).and_then(first_picture).and_then(|r| image_size(&book.resources[r].data)) {
            top += &format!("<meta name=\"viewport\" content=\"width={width}, height={height}\"/>\n");
        }
        let mut frame = Frame {
            text: format!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<html xmlns=\"http://www.w3.org/1999/xhtml\">\n<head>\n<title>{}</title>\n<meta http-equiv=\"Content-Type\" content=\"text/html; charset=utf-8\"/>\n{top}</head>\n{}",
                escape(&book.meta.title),
                shell.strip_suffix("</body>").unwrap_or(&shell),
            ),
            pieces: Vec::new(),
        };
        frame.fill(body);
        if frame.pieces.is_empty() {
            frame.pieces.push((frame.text.len(), body.get("aid").unwrap_or_default().to_owned(), "<p></p>".into()));
        }
        frame.text += "</body>\n</html>\n";
        let start = raw.len();
        raw.push_str(&frame.text);
        frames.push((frame.pieces.len(), start, frame.text.len()));
        let mut before = 0;
        for (place, holder, text) in frame.pieces {
            raw.push_str(&text);
            chunks.push(Chunk { file: number, holder, insert: start + place + before, start: before, text });
            before += chunks[chunks.len() - 1].text.len();
        }
    }

    // Mã thẻ nằm ở mảnh nào, vị trí nào. Thẻ ở lại trong khung thì lấy mảnh đầu tiên bên trong nó.
    let mut places: HashMap<&str, (usize, usize)> = HashMap::new();
    let mut first_of_file: HashMap<usize, usize> = HashMap::new();
    for (number, chunk) in chunks.iter().enumerate() {
        first_of_file.entry(chunk.file).or_insert(number);
        places.entry(&chunk.holder).or_insert((number, 0));
        for (position, _) in chunk.text.match_indices(" aid=\"") {
            let rest = &chunk.text[position + 6..];
            let tag = chunk.text[..position].rfind('<').unwrap_or(0);
            places.insert(&rest[..rest.find('"').unwrap_or(0)], (number, tag));
        }
    }
    let place_of = |chapter: usize, anchor: Option<&str>| {
        let known = anchor.and_then(|a| places.get(marks.get(&(chapter, a.to_owned()))?.as_str()));
        known.copied().unwrap_or_else(|| (first_of_file.get(&chapter).copied().unwrap_or(0), 0))
    };
    let waiting = format!("kindle:pos:fid:{}:off:", base32(WAITING, 4));
    let mut position = 0;
    while let Some(found) = raw[position..].find(&waiting) {
        position += found;
        let end = position + waiting.len() + 10;
        let link = super::from_base32(&raw[position + waiting.len()..end]).and_then(|l| links.get(l));
        let (fragment, offset) = link.map_or((0, 0), |(chapter, anchor)| place_of(*chapter, anchor.as_deref()));
        raw.replace_range(position..end, &target_link(fragment, offset));
        position = end;
    }

    let entries: Vec<_> = book
        .toc
        .iter()
        .map(|e| {
            let place = place_of(e.chapter, e.anchor.as_deref());
            (e.level, e.title.clone(), chunks[place.0].insert + place.1, place)
        })
        .collect();
    let mut texts = Texts::default();
    let chunk_rows: Vec<Row> = chunks
        .iter()
        .enumerate()
        .map(|(number, c)| Row {
            name: format!("{:010}", c.insert),
            tags: [(2, vec![texts.add(&format!("P-//*[@aid='{}']", c.holder))]), (3, vec![c.file as u32]), (4, vec![number as u32]), (6, vec![c.start as u32, c.text.len() as u32])].into(),
        })
        .collect();
    let frame_rows: Vec<Row> = frames
        .iter()
        .enumerate()
        .map(|(number, (count, start, length))| {
            let (count, start, length) = (*count as u32, *start as u32, *length as u32);
            Row { name: format!("SKEL{number:010}"), tags: [(1, vec![count, count]), (6, vec![start, length, start, length])].into() }
        })
        .collect();

    // Các nhánh chữ nối nhau: HTML, rồi các bảng định dạng và hình vẽ.
    let html = raw.len();
    let mut raw = raw.into_bytes();
    let mut table = vec![(0, html)];
    for flow in &flows {
        table.push((raw.len(), raw.len() + flow.len()));
        raw.extend_from_slice(flow);
    }
    let mut boundaries = b"FDST".to_vec();
    boundaries.extend(12u32.to_be_bytes());
    boundaries.extend((table.len() as u32).to_be_bytes());
    for (start, end) in &table {
        boundaries.extend((*start as u32).to_be_bytes());
        boundaries.extend((*end as u32).to_be_bytes());
    }

    let mut records = vec![Vec::new()];
    records.extend(text_records(&raw));
    let text_count = records.len() - 1;
    let padding = records.iter().map(Vec::len).sum::<usize>() % 4;
    if padding > 0 {
        records.push(vec![0; 4 - padding]);
    }
    let first_other = records.len() as u32;
    let mut add = |more: Vec<Vec<u8>>| {
        let first = records.len() as u32;
        records.extend(more);
        first
    };
    let chunk_index = add(index::write(&chunk_rows, &[(2, 1, 1), (3, 1, 2), (4, 1, 4), (6, 2, 8)], texts));
    let frame_index = add(index::write(&frame_rows, &[(1, 1, 3), (6, 2, 12)], Texts::default()));
    let contents_index = if entries.is_empty() { NONE } else { add(contents_index(&contents(&entries, html), true)) };

    if let Some(number) = media.cover(book, &mut extras, (330, 470)) {
        extras.text(129, &format!("kindle:embed:{}", base32(number, 4)));
    }
    extras.number(125, media.records.len() as u32);
    extras.number(131, 0);
    if book.comic {
        extras.text(122, "true");
        extras.text(123, "comic");
        let size = book.chapters.iter().find_map(first_picture).and_then(|r| image_size(&book.resources[r].data));
        extras.text(126, &size.map(|(w, h)| format!("{w}x{h}")).unwrap_or_default());
        extras.text(525, if book.right_to_left { "horizontal-rl" } else { "horizontal-lr" });
    } else if book.resources.iter().any(|r| r.media_type.starts_with("font/")) {
        extras.text(528, "true");
    }
    let resources = add(media.records);
    let boundary = add(vec![boundaries]);
    let flis = add(vec![flis()]);
    let fcis = add(vec![fcis(raw.len())]);
    add(vec![END.to_vec()]);
    let fields = [
        (80, first_other),
        (108, resources),
        (192, boundary),
        (196, table.len() as u32),
        (200, fcis),
        (204, 1),
        (208, flis),
        (212, 1),
        (244, contents_index),
        (248, chunk_index),
        (252, frame_index),
        (256, NONE),
        (260, NONE),
        (264, NONE),
        (272, NONE),
    ];
    records[0] = head(book, 8, raw.len(), text_count, &fields, extras);
    palm::write(&book.meta.title, &records)
}

fn take_drawings(nodes: &mut [Node], flows: &mut Vec<Vec<u8>>, address: &dyn Fn(&str) -> Option<String>) {
    for node in nodes {
        let Node::Element(element) = node else { continue };
        if element.name != "svg" {
            take_drawings(&mut element.children, flows, address);
            continue;
        }
        let mut drawing = std::mem::replace(element, Element::new("img"));
        markup::walk_mut(&mut drawing.children, &mut |e| {
            for name in ["href", "xlink:href"] {
                match e.get(name).filter(|l| l.starts_with("res:")).map(address) {
                    Some(Some(link)) => e.set(name, link),
                    Some(None) => drop(e.remove(name)),
                    None => {}
                }
            }
        });
        drawing.set("xmlns:xlink", "http://www.w3.org/1999/xlink");
        // Nhánh 0 là phần HTML.
        flows.push(to_xhtml(&[drawing.into()]).into_bytes());
        element.set("src", format!("kindle:flow:{}?mime=image/svg+xml", base32(flows.len(), 4)));
        element.set("alt", "");
    }
}

// ---------------------------------------------------------------- KF7

/// HTML của KF7. Liên kết ghi bằng vị trí byte, điền sau khi biết mọi vị trí.
struct Old<'a> {
    text: String,
    media: &'a Media,
    anchors: HashMap<(usize, String), usize>,
    chapter: usize,
    /// Chỗ cần điền, chương và neo.
    links: Vec<(usize, usize, Option<String>)>,
}

impl Old<'_> {
    fn link(&mut self, chapter: usize, anchor: Option<&str>) {
        self.text += "<a filepos=";
        self.links.push((self.text.len(), chapter, anchor.map(str::to_owned)));
        self.text += "0000000000>";
    }

    fn block(&mut self, block: &Block) {
        if block.page_break {
            self.text += "<mbp:pagebreak/>";
        }
        // Liên kết phải trỏ vào đầu đoạn: máy cũ hiện sai nếu nhảy vào giữa.
        for piece in &block.pieces {
            if let Piece::Anchor(id) = piece {
                self.anchors.entry((self.chapter, id.clone())).or_insert(self.text.len());
            }
        }
        let align = match block.align {
            Some(Align::Center) => " align=\"center\"",
            Some(Align::Right) => " align=\"right\"",
            Some(Align::Justify) => " align=\"justify\"",
            Some(Align::Left) => " align=\"left\"",
            None => "",
        };
        let space = block.space.filter(|s| *s > 0.0).map_or(0.0, |s| s.min(5.0));
        let quotes = block.quote.min(5);
        self.text += &"<blockquote>".repeat(quotes);
        match &block.kind {
            Kind::Rule => self.text += "<hr/>",
            Kind::Heading(level) => {
                self.text += &format!("<h{level}{}>", if align.is_empty() { " align=\"center\"" } else { align });
                self.pieces(block);
                self.text += &format!("</h{level}>");
            }
            Kind::Preformatted => {
                self.text += "<pre>";
                self.pieces(block);
                self.text += "</pre>";
            }
            Kind::Item { depth, marker } => {
                // Máy cũ không đánh số tiếp được khi danh sách bị ngắt, nên ghi luôn ký hiệu vào chữ.
                let marker = match marker {
                    Marker::Bullet => "•\u{a0}".to_owned(),
                    Marker::Number(number) => format!("{number}.\u{a0}"),
                    Marker::None => String::new(),
                };
                self.text += &"<blockquote>".repeat(depth.min(&4) + 1);
                self.text += &format!("<p height=\"0\" width=\"0\"{align}>{marker}");
                self.pieces(block);
                self.text += "</p>";
                self.text += &"</blockquote>".repeat(depth.min(&4) + 1);
            }
            Kind::Table(rows) => {
                self.text += "<table border=\"1\">";
                for row in rows {
                    self.text += "<tr>";
                    for cell in row {
                        let tag = if cell.header { "th" } else { "td" };
                        self.text += &format!("<{tag}");
                        for (name, count) in [("colspan", cell.columns), ("rowspan", cell.rows)] {
                            if count > 1 {
                                self.text += &format!(" {name}=\"{count}\"");
                            }
                        }
                        self.text += ">";
                        for (index, inner) in cell.blocks.iter().enumerate() {
                            if index > 0 {
                                self.text += "<br/>";
                            }
                            // Bảng lồng bảng làm máy cũ treo: chỉ giữ chữ.
                            match &inner.kind {
                                Kind::Table(inner) => self.text += &escape(&inner.iter().flatten().flat_map(|c| &c.blocks).map(Block::text).collect::<Vec<_>>().join(" ")),
                                _ => self.pieces(inner),
                            }
                        }
                        self.text += &format!("</{tag}>");
                    }
                    self.text += "</tr>";
                }
                self.text += "</table>";
            }
            Kind::Paragraph => {
                let indent = block.indent.map_or(0.0, |i| i.clamp(0.0, 5.0));
                self.text += &format!("<p height=\"{space}em\" width=\"{indent}em\"{align}>");
                self.pieces(block);
                self.text += "</p>";
            }
        }
        self.text += &"</blockquote>".repeat(quotes);
        self.text.push('\n');
    }

    fn pieces(&mut self, block: &Block) {
        for piece in &block.pieces {
            match piece {
                Piece::Anchor(_) => {}
                Piece::Break => self.text += "<br/>",
                Piece::Image { resource, alt } => match self.media.numbers.get(resource) {
                    Some((number, _)) => self.text += &format!("<img recindex=\"{number:05}\" alt=\"{}\"/>", escape(alt)),
                    None => self.text += &escape(alt),
                },
                Piece::Text { text, look, link } => {
                    let linked = match link.as_deref() {
                        Some(link) => match parse_internal(link) {
                            Some((chapter, anchor)) => {
                                self.link(chapter, anchor);
                                true
                            }
                            None if is_external(link) => {
                                self.text += &format!("<a href=\"{}\">", escape(link));
                                true
                            }
                            None => false,
                        },
                        None => false,
                    };
                    let tags = tags_of(*look);
                    tags.iter().for_each(|t| self.text += &format!("<{t}>"));
                    if look.small_caps {
                        self.text += &escape(&text.to_uppercase());
                    } else {
                        self.text += &escape(text);
                    }
                    tags.iter().rev().for_each(|t| self.text += &format!("</{}>", t.split(' ').next().unwrap_or(t)));
                    if linked {
                        self.text += "</a>";
                    }
                }
            }
        }
    }
}

fn tags_of(look: Look) -> Vec<&'static str> {
    [
        (look.bold, "b"),
        (look.italic, "i"),
        (look.underline, "u"),
        (look.strike, "s"),
        (look.monospace, "tt"),
        (look.small_caps, "small"),
        (look.shift > 0, "sup"),
        (look.shift < 0, "sub"),
    ]
    .into_iter()
    .filter(|(wanted, _)| *wanted)
    .map(|(_, tag)| tag)
    .collect()
}

pub fn write_old(book: &Book) -> Result<Vec<u8>> {
    let mut extras = Extras::new(book);
    let mut media = Media::default();
    let mut used: Vec<usize> = book.used_resources().into_iter().filter(|r| *r < book.resources.len()).collect();
    used.sort_unstable();
    for index in used {
        let resource = &book.resources[index];
        // Máy đời cũ không hiện được một số ảnh PNG, nên đổi sang JPEG.
        let data = match resource.media_type {
            "image/jpeg" | "image/gif" => Some(resource.data.clone()),
            "image/png" | "image/webp" | "image/bmp" => image::load_from_memory(&resource.data).ok().and_then(|p| jpeg(&p, 90)),
            _ => None,
        };
        if let Some(data) = data {
            let number = media.add(data);
            media.numbers.insert(index, (number, "image/jpeg"));
        }
    }
    media.cover(book, &mut extras, (180, 240));

    let title = if book.meta.language.starts_with("vi") { "Mục lục" } else { "Table of Contents" };
    let mut old = Old { text: String::new(), media: &media, anchors: HashMap::new(), chapter: 0, links: Vec::new() };
    old.text += "<html><head>";
    let mut contents_place = None;
    if !book.toc.is_empty() {
        old.text += &format!("<guide><reference type=\"toc\" title=\"{title}\" filepos=");
        contents_place = Some(old.text.len());
        old.text += "0000000000 /></guide>";
    }
    old.text += "</head><body>";
    for (number, chapter) in book.chapters.iter().enumerate() {
        old.chapter = number;
        if number > 0 {
            old.text += "<mbp:pagebreak/>";
        }
        old.anchors.insert((number, String::new()), old.text.len());
        for (index, block) in blocks(book, chapter).iter().enumerate() {
            let mut block = block.clone();
            block.page_break &= index > 0;
            old.block(&block);
        }
    }
    // Nút "Mục lục" của máy đời cũ chỉ mở được một trang có thật.
    let end = old.text.len();
    if !book.toc.is_empty() {
        old.text += "<mbp:pagebreak/>";
        let place = old.text.len();
        old.text += &format!("<h2 align=\"center\">{title}</h2>");
        for entry in &book.toc {
            let level = entry.level.min(4);
            old.text += &"<blockquote>".repeat(level);
            old.text += "<p height=\"0\" width=\"0\">";
            old.link(entry.chapter, entry.anchor.as_deref());
            old.text += &format!("{}</a></p>", escape(&entry.title));
            old.text += &"</blockquote>".repeat(level);
            old.text.push('\n');
        }
        if let Some(target) = contents_place {
            old.text.replace_range(target..target + 10, &format!("{place:010}"));
        }
    }
    old.text += "</body></html>";

    let Old { mut text, anchors, links, .. } = old;
    let place_of = |chapter: usize, anchor: Option<&str>| {
        let exact = anchor.and_then(|a| anchors.get(&(chapter, a.to_owned())));
        exact.or_else(|| anchors.get(&(chapter, String::new()))).copied().unwrap_or(0)
    };
    for (position, chapter, anchor) in links {
        text.replace_range(position..position + 10, &format!("{:010}", place_of(chapter, anchor.as_deref())));
    }
    let entries: Vec<_> = book.toc.iter().map(|e| (e.level, e.title.clone(), place_of(e.chapter, e.anchor.as_deref()), (0, 0))).collect();

    let mut records = vec![Vec::new()];
    records.extend(text_records(text.as_bytes()));
    let text_count = records.len() - 1;
    let padding = records.iter().map(Vec::len).sum::<usize>() % 4;
    if padding > 0 {
        records.push(vec![0; 4 - padding]);
    }
    let first_other = records.len() as u32;
    let contents_index = if entries.is_empty() {
        NONE
    } else {
        records.extend(contents_index(&contents(&entries, end), false));
        first_other
    };
    let resources = records.len() as u32;
    records.extend(media.records);
    let last = records.len() as u32 - 1;
    let flis_record = records.len() as u32;
    records.extend([flis(), fcis(text.len()), END.to_vec()]);
    let fields = [
        (80, first_other),
        (108, resources),
        // Bản ghi nội dung đầu và cuối, mỗi số 16 bit.
        (192, 1 << 16 | last & 0xffff),
        (196, 1),
        (200, flis_record + 1),
        (204, 1),
        (208, flis_record),
        (212, 1),
        (244, contents_index),
    ];
    records[0] = head(book, 6, text.len(), text_count, &fields, extras);
    palm::write(&book.meta.title, &records)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::epub::tests::{reread, sample, same_text};
    use crate::markup::parse_html;
    use crate::model::Chapter;

    #[test]
    fn records_repeat_the_rest_of_a_split_letter() {
        let text = format!("{}ắn", "a".repeat(RECORD - 1));
        let records = text_records(text.as_bytes());
        assert_eq!(records.len(), 2);
        assert!(records[0].ends_with(&["ắ".as_bytes()[1], "ắ".as_bytes()[2], 2]));
        assert!(records[1].ends_with(&[0]));
    }

    #[test]
    fn contents_are_ordered_by_depth() {
        let entry = |level: usize, title: &str, start: usize| (level, title.to_owned(), start, (0, 0));
        let nodes = contents(&[entry(0, "A", 0), entry(2, "a1", 10), entry(1, "a2", 20), entry(0, "B", 30), entry(1, "b1", 40)], 50);
        let shape: Vec<_> = nodes.iter().map(|n| (n.title.as_str(), n.depth, n.length, n.parent, n.children)).collect();
        assert_eq!(shape, [("A", 0, 30, None, Some((2, 3))), ("B", 0, 20, None, Some((4, 4))), ("a1", 1, 10, Some(0), None), ("a2", 1, 10, Some(0), None), ("b1", 1, 10, Some(1), None)]);
    }

    fn check(book: &Book, again: &Book) {
        same_text(book, again);
        assert_eq!((&again.meta.title, &again.meta.authors, &again.meta.language, &again.meta.description), (&book.meta.title, &book.meta.authors, &book.meta.language, &book.meta.description));
        assert_eq!(again.toc.iter().map(|e| (e.level, e.title.as_str())).collect::<Vec<_>>(), book.toc.iter().map(|e| (e.level, e.title.as_str())).collect::<Vec<_>>());
        assert!(again.cover.is_some());
    }

    #[test]
    fn new_book_round_trip() {
        let book = sample();
        let again = reread(super::super::read(&write_new(&book).unwrap()).unwrap());
        check(&book, &again);
        assert_eq!(again.chapters.len(), book.chapters.len());
        let html = to_xhtml(&again.chapters[0].body.children);
        assert!(html.contains("href=\"book:1#muc2\"") && html.contains("src=\"res:") && html.contains("https://example.com/?a=1&amp;b=2"), "{html}");
        assert!(again.styles[0].contains("text-indent"));
        assert_eq!(again.resources[0].data, book.resources[0].data);
    }

    #[test]
    fn old_book_round_trip() {
        let book = sample();
        let again = reread(super::super::read(&write_old(&book).unwrap()).unwrap());
        // Danh sách được ghi thành chữ có dấu đầu dòng.
        let mut plain = again.clone();
        for chapter in &mut plain.chapters {
            let html = to_xhtml(&chapter.body.children).replace("•\u{a0}", "");
            chapter.body.children = parse_html(&html);
        }
        check(&book, &plain);
        let html = to_xhtml(&again.chapters[0].body.children);
        assert!(html.contains("href=\"book:1#") && html.contains("src=\"res:"), "{html}");
    }

    #[test]
    fn long_chapters_are_cut_into_chunks() {
        let mut book = sample();
        let long = "Một câu dài & khó <b>đọc</b>. ".replace('&', "&amp;").repeat(900);
        let html = format!("<div id=\"to\"><p id=\"dai\">{long}</p>{}<p id=\"cuoi\">Cuối</p></div><p><a href=\"book:3#cuoi\">a</a><a href=\"book:3#dai\">b</a><a href=\"book:3#to\">c</a></p>", "<p>Đoạn vừa phải.</p>".repeat(2000));
        book.chapters.push(Chapter { body: Element::new("body").holding(parse_html(&html)), styles: vec![] });
        book.chapters.push(Chapter { body: Element::new("body").holding(vec![Node::Text("chữ".repeat(9000))]), styles: vec![] });
        book.chapters.push(Chapter { body: Element::new("body"), styles: vec![] });
        let again = reread(super::super::read(&write_new(&book).unwrap()).unwrap());
        same_text(&book, &again);
        let html = to_xhtml(&again.chapters[3].body.children);
        assert!(html.contains("<p id=\"cuoi\">Cuối</p>") && html.contains("href=\"book:3#cuoi\""), "{}", &html[html.len() - 300..]);
        same_text(&reread(super::super::read(&write_old(&book).unwrap()).unwrap()), &{
            let mut book = book.clone();
            book.chapters[1].body = again.chapters[1].body.clone();
            markup::walk_mut(&mut book.chapters[1].body.children, &mut |e| {
                if e.name == "li" {
                    e.children.insert(0, Node::Text("•\u{a0}".into()));
                }
            });
            book
        });
    }

    #[test]
    fn drawings_and_fonts_survive() {
        let mut book = sample();
        let font = [b"\0\x01\0\0".as_slice(), &[7; 400]].concat();
        let font = book.add_resource(font).unwrap();
        book.styles.push(format!("@font-face {{ font-family: X; src: url(res:{font}) }}"));
        book.chapters[1].styles.push(1);
        book.chapters[1].body.children.extend(parse_html("<svg viewBox=\"0 0 9 9\"><path d=\"M0 0L9 9\"/></svg>"));
        let again = reread(super::super::read(&write_new(&book).unwrap()).unwrap());
        assert!(again.resources.iter().any(|r| r.media_type == "font/ttf" && r.data.len() == 404));
        assert!(again.resources.iter().any(|r| r.media_type == "image/svg+xml" && String::from_utf8_lossy(&r.data).contains("M0 0L9 9")));
    }
}
