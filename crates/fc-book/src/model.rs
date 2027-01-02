//! Mô hình chung của một cuốn sách, và bước dọn dẹp mà mọi bộ đọc đều đi qua.
//!
//! Liên kết trong cây HTML có dạng chuẩn: `book:3#ghi-chu` là chương thứ 3 (tính từ 0), `res:5` là tài nguyên thứ 5.

use std::collections::{HashMap, HashSet};

use crate::css;
use crate::markup::{self, Element, Node, squeeze};

#[derive(Clone, Debug, Default)]
pub struct Meta {
    pub title: String,
    pub authors: Vec<String>,
    pub language: String,
    pub publisher: String,
    pub description: String,
    pub date: String,
    pub identifier: String,
    pub subjects: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct Chapter {
    pub body: Element,
    pub styles: Vec<usize>,
}

#[derive(Clone, Debug)]
pub struct Resource {
    pub media_type: &'static str,
    pub data: Vec<u8>,
}

/// Một mục của mục lục.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub level: usize,
    pub title: String,
    pub chapter: usize,
    pub anchor: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct Book {
    pub meta: Meta,
    pub chapters: Vec<Chapter>,
    pub styles: Vec<String>,
    pub resources: Vec<Resource>,
    pub toc: Vec<Entry>,
    pub cover: Option<usize>,
    /// Truyện tranh: mỗi chương là một trang ảnh.
    pub comic: bool,
    /// Đọc từ phải sang trái.
    pub right_to_left: bool,
}

impl Resource {
    pub fn is_image(&self) -> bool {
        self.media_type.starts_with("image/")
    }

    pub fn extension(&self) -> &'static str {
        match self.media_type {
            "image/jpeg" => "jpg",
            "image/png" => "png",
            "image/gif" => "gif",
            "image/svg+xml" => "svg",
            "image/webp" => "webp",
            "image/bmp" => "bmp",
            "font/otf" => "otf",
            "font/ttf" => "ttf",
            "font/woff" => "woff",
            "font/woff2" => "woff2",
            _ => "bin",
        }
    }
}

/// Loại file theo mấy byte đầu, chỉ gồm những gì một cuốn sách cần.
pub fn sniff(data: &[u8]) -> Option<&'static str> {
    let head = &data[..data.len().min(512)];
    Some(match head {
        [0xff, 0xd8, 0xff, ..] => "image/jpeg",
        [0x89, b'P', b'N', b'G', ..] => "image/png",
        [b'G', b'I', b'F', b'8', ..] => "image/gif",
        [b'B', b'M', ..] if data.len() > 54 => "image/bmp",
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => "image/webp",
        [b'O', b'T', b'T', b'O', ..] => "font/otf",
        [0, 1, 0, 0, ..] | [b't', b'r', b'u', b'e', ..] => "font/ttf",
        [b'w', b'O', b'F', b'F', ..] => "font/woff",
        [b'w', b'O', b'F', b'2', ..] => "font/woff2",
        _ if String::from_utf8_lossy(head).contains("<svg") => "image/svg+xml",
        _ => return None,
    })
}

/// Ảnh ở dạng mà máy Kindle và Word đều đọc được: JPEG, PNG hoặc GIF. `None` nếu không đổi được.
pub fn plain_image(resource: &Resource) -> Option<(Vec<u8>, &'static str)> {
    match resource.media_type {
        "image/jpeg" | "image/png" | "image/gif" => Some((resource.data.clone(), resource.media_type)),
        "image/webp" | "image/bmp" => {
            let picture = image::load_from_memory(&resource.data).ok()?;
            let mut data = std::io::Cursor::new(Vec::new());
            if picture.color().has_alpha() {
                picture.write_to(&mut data, image::ImageFormat::Png).ok()?;
                Some((data.into_inner(), "image/png"))
            } else {
                image::codecs::jpeg::JpegEncoder::new_with_quality(&mut data, 90).encode_image(&picture.to_rgb8()).ok()?;
                Some((data.into_inner(), "image/jpeg"))
            }
        }
        _ => None,
    }
}

pub fn image_size(data: &[u8]) -> Option<(u32, u32)> {
    image::ImageReader::new(std::io::Cursor::new(data)).with_guessed_format().ok()?.into_dimensions().ok()
}

pub fn internal(chapter: usize, anchor: Option<&str>) -> String {
    match anchor {
        Some(anchor) => format!("book:{chapter}#{anchor}"),
        None => format!("book:{chapter}"),
    }
}

/// Tách `book:3#x` thành chương và điểm neo.
pub fn parse_internal(link: &str) -> Option<(usize, Option<&str>)> {
    let link = link.strip_prefix("book:")?;
    let (chapter, anchor) = link.split_once('#').map_or((link, None), |(c, a)| (c, Some(a).filter(|a| !a.is_empty())));
    Some((chapter.parse().ok()?, anchor))
}

pub fn parse_resource(link: &str) -> Option<usize> {
    link.strip_prefix("res:")?.parse().ok()
}

pub fn is_external(link: &str) -> bool {
    let link = link.trim_start().to_ascii_lowercase();
    ["http://", "https://", "mailto:"].iter().any(|scheme| link.starts_with(scheme))
}

/// Thẻ HTML được giữ lại. Thẻ lạ thì bỏ thẻ, giữ nội dung.
const KEPT: &[&str] = &[
    "a", "abbr", "acronym", "address", "article", "aside", "b", "bdi", "bdo", "big", "blockquote", "br", "caption", "center", "cite", "code", "col", "colgroup", "dd", "del", "dfn",
    "div", "dl", "dt", "em", "figcaption", "figure", "font", "footer", "h1", "h2", "h3", "h4", "h5", "h6", "header", "hr", "i", "img", "ins", "kbd", "li", "main", "mark", "nav",
    "ol", "p", "pre", "q", "rp", "rt", "ruby", "s", "samp", "section", "small", "span", "strike", "strong", "sub", "sup", "table", "tbody", "td", "tfoot", "th", "thead", "time",
    "tr", "tt", "u", "ul", "var", "wbr",
];
/// Thẻ bỏ cùng toàn bộ nội dung.
const DROPPED: &[&str] = &["script", "style", "head", "title", "iframe", "object", "embed", "applet", "audio", "video", "canvas", "template", "noscript", "input", "select", "button", "textarea", "link", "meta", "base"];
/// Phần tử SVG và MathML được giữ. Không có `foreignObject`, `animate`, `set`: chúng đưa HTML vào hoặc đổi địa chỉ sau khi đã kiểm tra.
const DRAWN: &[&str] = &[
    "svg", "g", "defs", "symbol", "use", "path", "rect", "circle", "ellipse", "line", "polyline", "polygon", "text", "tspan", "textpath", "image", "img", "a", "desc", "switch", "lineargradient", "radialgradient",
    "stop", "clippath", "mask", "pattern", "marker", "filter", "fegaussianblur", "feoffset", "feblend", "fecolormatrix", "fecomponenttransfer", "fefunca", "fefuncb", "fefuncg", "fefuncr", "fecomposite", "feconvolvematrix",
    "fediffuselighting", "fedisplacementmap", "fedistantlight", "fedropshadow", "feflood", "femerge", "femergenode", "femorphology", "fepointlight", "fespecularlighting", "fespotlight", "fetile", "feturbulence",
    "math", "mrow", "mi", "mn", "mo", "mtext", "ms", "mspace", "mfrac", "msqrt", "mroot", "mstyle", "merror", "mpadded", "mphantom", "mfenced", "menclose", "msub", "msup", "msubsup", "munder", "mover", "munderover",
    "mmultiscripts", "mprescripts", "none", "mtable", "mtr", "mlabeledtr", "mtd", "maligngroup", "malignmark", "semantics", "annotation", "mstack", "mlongdiv", "msrow", "msline", "mscarries", "mscarry", "msgroup",
];
/// Trong hình vẽ, những thẻ này bỏ cùng nội dung.
const DROPPED_DRAWN: &[&str] = &["metadata", "annotation-xml", "set", "animate", "animatemotion", "animatetransform", "animatecolor", "discard", "handler", "listener"];
/// Thuộc tính tải file mà hình vẽ không cần.
const LOADING: &[&str] = &["srcset", "imagesrcset", "altimg", "background", "poster", "base", "cite", "longdesc", "ping", "action", "formaction", "data", "definitionurl"];
const ATTRIBUTES: &[&str] = &["id", "class", "style", "href", "src", "alt", "title", "lang", "dir", "colspan", "rowspan", "width", "height", "align", "valign", "start", "value", "reversed", "span", "border", "cellpadding", "cellspacing"];

fn clean(nodes: Vec<Node>, vector: bool, resources: usize, chapters: usize) -> Vec<Node> {
    let mut cleaned = Vec::with_capacity(nodes.len());
    for node in nodes {
        let mut element = match node {
            Node::Text(text) => {
                cleaned.push(Node::Text(text));
                continue;
            }
            Node::Element(element) => element,
        };
        // Chỉ những tiền tố của XHTML, SVG và MathML mới bỏ được; `<o:p>` của Word không phải là `<p>`.
        let name = match element.name.split_once(':') {
            Some(("svg" | "m" | "mml" | "html" | "xhtml" | "h", name)) => name.to_owned(),
            _ => element.name.clone(),
        };
        let lower = name.to_ascii_lowercase();
        if DROPPED.contains(&lower.as_str()) || vector && DROPPED_DRAWN.contains(&lower.as_str()) {
            continue;
        }
        let vector = vector || name == "svg" || name == "math";
        let children = clean(std::mem::take(&mut element.children), vector, resources, chapters);
        if !vector && !KEPT.contains(&name.as_str()) || vector && !DRAWN.contains(&lower.as_str()) {
            cleaned.extend(children);
            continue;
        }
        element.name = name;
        element.children = children;
        // Neo kiểu cũ: `<a name="x">`.
        if element.name == "a" && element.get("id").is_none() {
            if let Some(name) = element.remove("name") {
                element.set("id", name);
            }
        }
        element.attributes.retain(|(name, _)| {
            let name = name.as_str();
            if vector { is_drawn_attribute(name) } else { ATTRIBUTES.contains(&name) || matches!(name, "xml:lang" | "epub:type") }
        });
        if let Some(id) = element.remove("id") {
            let id = valid_id(&id);
            if !id.is_empty() {
                element.set("id", id);
            }
        }
        // Kiểu chữ trong thuộc tính không được kéo file ngoài vào; `fill`, `mask`… của hình vẽ cũng đọc như CSS.
        for (name, value) in &mut element.attributes {
            if name == "style" || vector && value.contains(['(', '\\']) && !matches!(name.as_str(), "id" | "class" | "href" | "xlink:href" | "src" | "alt" | "alttext") {
                *value = css::clean(value, resources);
            }
        }
        for name in ["href", "xlink:href", "src"] {
            let Some(link) = element.get(name) else { continue };
            let fine = parse_internal(link).is_some_and(|(c, _)| c < chapters && name == "href")
                || parse_resource(link).is_some_and(|r| r < resources) && matches!(element.name.as_str(), "img" | "image" | "a")
                || name == "href" && element.name == "a" && is_external(link)
                || vector && link.starts_with('#');
            if !fine {
                element.remove(name);
            }
        }
        if matches!(element.name.as_str(), "img" | "image") && element.get("src").or(element.get("href")).or(element.get("xlink:href")).is_none() {
            if let Some(description) = element.get("alt").filter(|a| !a.trim().is_empty()) {
                cleaned.push(Node::Text(format!("[{}]", squeeze(description))));
            }
            continue;
        }
        if !vector {
            modernize(&mut element);
        }
        if element.name == "a" && element.attributes.is_empty() {
            cleaned.append(&mut element.children);
            continue;
        }
        cleaned.push(Node::Element(element));
    }
    cleaned
}

fn is_drawn_attribute(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    let plain = name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'));
    // Viết `HREF` thì phần kiểm tra địa chỉ ở dưới không thấy, mà trình duyệt vẫn hiểu.
    let disguised = name != lower && matches!(lower.as_str(), "href" | "src" | "style" | "id" | "class");
    name == "xlink:href" || plain && !disguised && !lower.starts_with("on") && !lower.starts_with("xmlns") && !LOADING.contains(&lower.as_str())
}

/// Thẻ và thuộc tính của HTML đời cũ thành CSS, để XHTML ghi ra đúng chuẩn.
fn modernize(element: &mut Element) {
    let (name, style) = match element.name.as_str() {
        "center" => ("div", "text-align:center"),
        "big" => ("span", "font-size:1.2em"),
        "font" => ("span", ""),
        "tt" => ("code", ""),
        "strike" => ("s", ""),
        "acronym" => ("abbr", ""),
        _ => ("", ""),
    };
    if !name.is_empty() {
        element.name = name.to_owned();
    }
    if !style.is_empty() {
        element.add_style(style);
    }
    let is_picture = element.name == "img";
    if let Some(align) = element.remove("align").map(|a| a.to_ascii_lowercase()) {
        match align.as_str() {
            "left" | "right" if is_picture => element.add_style(&format!("float:{align}")),
            "center" | "middle" if !is_picture => element.add_style("text-align:center"),
            "left" | "right" | "justify" => element.add_style(&format!("text-align:{align}")),
            _ => {}
        }
    }
    if let Some(align) = element.remove("valign").map(|a| a.to_ascii_lowercase()).filter(|a| matches!(a.as_str(), "top" | "middle" | "bottom")) {
        element.add_style(&format!("vertical-align:{align}"));
    }
    for side in ["width", "height"] {
        let Some(value) = element.remove(side) else { continue };
        let number = value.trim().trim_end_matches("px").trim_end_matches('%');
        if number.parse::<f32>().is_ok_and(|n| n > 0.0) {
            if is_picture && !value.contains('%') {
                element.set(side, number.split('.').next().unwrap_or(number));
            } else if side == "width" && matches!(element.name.as_str(), "img" | "table" | "td" | "th" | "col" | "hr") {
                element.add_style(&format!("width:{number}{}", if value.contains('%') { "%" } else { "px" }));
            }
        }
    }
    for old in ["border", "cellpadding", "cellspacing"] {
        element.remove(old);
    }
    if !matches!(element.name.as_str(), "td" | "th") {
        element.remove("colspan");
        element.remove("rowspan");
    }
    if element.name != "li" {
        element.remove("value");
    }
    if element.name != "ol" {
        element.remove("start");
        element.remove("reversed");
    }
}

/// Mã định danh hợp lệ trong XML: không có khoảng trắng, không bắt đầu bằng chữ số.
pub fn valid_id(id: &str) -> String {
    let mut valid: String = id.trim().chars().map(|c| if c.is_alphanumeric() || matches!(c, '-' | '_' | '.') { c } else { '_' }).collect();
    if valid.starts_with(|c: char| !c.is_alphabetic() && c != '_') {
        valid.insert(0, '_');
    }
    valid
}

/// `<svg><image xlink:href="res:1"/></svg>` (trang bìa hay viết thế) thành `<img>`, để định dạng nào cũng hiện được.
pub fn unwrap_picture(element: &Element) -> Option<&str> {
    if !element.is("svg") {
        return None;
    }
    let mut picture = None;
    let mut others = 0;
    markup::walk(&element.children, &mut |e| match e.local() {
        "image" => picture = e.get_local("href"),
        "g" | "title" | "desc" | "defs" => {}
        _ => others += 1,
    });
    picture.filter(|_| others == 0)
}

impl Book {
    pub fn add_resource(&mut self, data: Vec<u8>) -> Option<usize> {
        let media_type = sniff(&data)?;
        self.resources.push(Resource { media_type, data });
        Some(self.resources.len() - 1)
    }

    /// Dọn dẹp và bổ sung những gì còn thiếu. Bộ đọc nào cũng phải đi qua đây.
    pub(crate) fn finish(&mut self, file_name: &str) {
        let (resources, count) = (self.resources.len(), self.chapters.len());
        for chapter in &mut self.chapters {
            for name in ["href", "src", "background", "bgcolor", "text", "link", "vlink", "epub:type"] {
                chapter.body.remove(name);
            }
            chapter.body.name = "body".into();
            chapter.body.attributes.retain(|(n, _)| ATTRIBUTES.contains(&n.as_str()));
            chapter.body.children = clean(std::mem::take(&mut chapter.body.children), false, resources, count);
            chapter.styles.retain(|s| *s < self.styles.len());
        }
        for style in &mut self.styles {
            *style = css::clean(style, resources);
        }
        self.drop_empty_chapters();
        self.unique_ids();

        let meta = &mut self.meta;
        for text in [&mut meta.title, &mut meta.publisher, &mut meta.date, &mut meta.identifier, &mut meta.language, &mut meta.description] {
            *text = squeeze(text);
        }
        for list in [&mut meta.authors, &mut meta.subjects] {
            list.iter_mut().for_each(|a| *a = squeeze(a));
            let mut seen = HashSet::new();
            list.retain(|a| !a.is_empty() && seen.insert(a.clone()));
        }
        if meta.title.is_empty() {
            meta.title = squeeze(&file_name.replace('_', " "));
        }
        // Nhiều phần mềm ghi bừa là tiếng Anh: nhìn chữ thì biết ngay là không phải.
        let doubtful = meta.language.get(..2).is_some_and(|l| l.eq_ignore_ascii_case("en"));
        if meta.language.is_empty() || meta.language.eq_ignore_ascii_case("und") || doubtful {
            let guess = guess_language(&self.chapters);
            if !doubtful || matches!(guess, "vi" | "id" | "pt" | "ja" | "ko" | "zh") {
                meta.language = guess.to_owned();
            }
        }
        meta.language = meta.language.replace('_', "-");
        if self.cover.is_some_and(|c| self.resources.get(c).is_none_or(|r| !r.is_image())) {
            self.cover = None;
        }

        self.toc.iter_mut().for_each(|e| e.title = squeeze(&e.title));
        self.toc.retain(|e| !e.title.is_empty() && e.chapter < self.chapters.len());
        if self.toc.len() < 2 && !self.comic {
            let found = self.headings();
            if found.len() > self.toc.len() {
                self.toc = found;
            }
        }
        // Cấp mục lục phải tăng từng bậc một.
        let mut previous: Option<usize> = None;
        for entry in &mut self.toc {
            entry.level = entry.level.min(previous.map_or(0, |p| p + 1)).min(8);
            previous = Some(entry.level);
        }
    }

    fn drop_empty_chapters(&mut self) {
        let empty = |c: &Chapter| c.body.content().trim().is_empty() && !has_picture(&c.body.children);
        if self.chapters.iter().all(empty) || !self.chapters.iter().any(empty) {
            return;
        }
        // Liên kết tới chương bị bỏ chuyển sang chương còn lại ngay sau nó.
        let mut kept = 0;
        let mut positions = Vec::new();
        for chapter in &self.chapters {
            positions.push(kept);
            kept += usize::from(!empty(chapter));
        }
        let removed: Vec<bool> = self.chapters.iter().map(empty).collect();
        self.chapters.retain(|c| !empty(c));
        let moved = |chapter: usize, anchor: Option<&str>| {
            let position = positions[chapter].min(kept - 1);
            (position, anchor.filter(|_| !removed[chapter]).map(str::to_owned))
        };
        for chapter in &mut self.chapters {
            markup::walk_mut(&mut chapter.body.children, &mut |e| {
                if let Some((chapter, anchor)) = e.get("href").and_then(parse_internal) {
                    let (chapter, anchor) = moved(chapter, anchor);
                    let link = internal(chapter, anchor.as_deref());
                    e.set("href", link);
                }
            });
        }
        self.toc.retain(|e| e.chapter < positions.len());
        for entry in &mut self.toc {
            (entry.chapter, entry.anchor) = moved(entry.chapter, entry.anchor.as_deref());
        }
    }

    /// Bỏ `id` trùng trong cùng một chương, và liên kết tới `id` không tồn tại thì trỏ về đầu chương.
    fn unique_ids(&mut self) {
        let mut known: Vec<HashSet<String>> = Vec::with_capacity(self.chapters.len());
        for chapter in &mut self.chapters {
            let mut ids: HashSet<String> = chapter.body.get("id").map(str::to_owned).into_iter().collect();
            markup::walk_mut(&mut chapter.body.children, &mut |e| {
                if e.get("id").is_some_and(|id| !ids.insert(id.to_owned())) {
                    e.remove("id");
                }
            });
            known.push(ids);
        }
        let exists = |chapter: usize, anchor: &str| known[chapter].contains(anchor);
        for chapter in &mut self.chapters {
            markup::walk_mut(&mut chapter.body.children, &mut |e| {
                let link = e.get("href").and_then(parse_internal).and_then(|(c, a)| a.map(|a| (c, valid_id(a))));
                if let Some((chapter, anchor)) = link {
                    let anchor = Some(anchor.as_str()).filter(|a| exists(chapter, a));
                    e.set("href", internal(chapter, anchor));
                }
            });
        }
        for entry in &mut self.toc {
            entry.anchor = entry.anchor.take().map(|a| valid_id(&a)).filter(|a| known.get(entry.chapter).is_some_and(|k| k.contains(a)));
        }
    }

    /// Mục lục dựng từ các tiêu đề h1, h2, h3; sách không có tiêu đề thì để trống.
    fn headings(&mut self) -> Vec<Entry> {
        let mut entries = Vec::new();
        for (index, chapter) in self.chapters.iter_mut().enumerate() {
            let mut ids: HashSet<String> = HashSet::new();
            markup::walk(&chapter.body.children, &mut |e| ids.extend(e.get("id").map(str::to_owned)));
            let mut number = 0;
            markup::walk_mut(&mut chapter.body.children, &mut |e| {
                let level = match e.name.as_str() {
                    "h1" => 0,
                    "h2" => 1,
                    "h3" => 2,
                    _ => return,
                };
                let title = squeeze(&e.content());
                if title.is_empty() || title.chars().count() > 200 {
                    return;
                }
                if e.get("id").is_none() {
                    let id = loop {
                        number += 1;
                        let id = format!("toc_{number}");
                        if ids.insert(id.clone()) {
                            break id;
                        }
                    };
                    e.set("id", id);
                }
                entries.push(Entry { level, title, chapter: index, anchor: e.get("id").map(str::to_owned) });
            });
        }
        // Sách chỉ dùng h2: h2 là cấp cao nhất.
        let top = entries.iter().map(|e| e.level).min().unwrap_or(0);
        entries.iter_mut().for_each(|e| e.level -= top);
        entries
    }

    /// CSS áp dụng cho một chương, đã ghép lại.
    pub fn css_of(&self, chapter: &Chapter) -> String {
        chapter.styles.iter().map(|s| self.styles[*s].as_str()).collect::<Vec<_>>().join("\n")
    }

    /// Những tài nguyên được dùng tới trong sách.
    pub fn used_resources(&self) -> HashSet<usize> {
        let mut used: HashSet<usize> = self.cover.into_iter().collect();
        for chapter in &self.chapters {
            markup::walk(&chapter.body.children, &mut |e| {
                for (_, value) in &e.attributes {
                    used.extend(parse_resource(value));
                    used.extend(css::urls(value).filter_map(|u| parse_resource(&u)));
                }
            });
            used.extend(chapter.body.get("style").into_iter().flat_map(css::urls).filter_map(|u| parse_resource(&u)));
        }
        for style in &self.styles {
            used.extend(css::urls(style).filter_map(|u| parse_resource(&u)));
        }
        used
    }
}

pub fn has_picture(nodes: &[Node]) -> bool {
    markup::find(nodes, "img").is_some() || markup::find(nodes, "svg").is_some() || markup::find(nodes, "math").is_some()
}

/// Từ rất hay gặp của các tiếng viết bằng chữ Latinh.
const COMMON: &[(&str, &[&str])] = &[
    ("en", &["the", "and", "of", "to", "is", "in", "that", "for", "with", "was"]),
    ("id", &["yang", "dan", "di", "ini", "itu", "dengan", "untuk", "dari", "tidak", "adalah"]),
    ("pt", &["que", "não", "uma", "para", "com", "os", "em", "do", "da", "é"]),
    ("es", &["que", "el", "los", "una", "para", "con", "las", "en", "del", "es"]),
    ("fr", &["le", "les", "des", "une", "est", "et", "que", "dans", "pour", "du"]),
    ("it", &["che", "il", "di", "una", "per", "con", "non", "sono", "della", "è"]),
    ("de", &["der", "die", "und", "das", "ist", "nicht", "ein", "zu", "mit", "den"]),
];

/// Tiếng viết bằng chữ Latinh, đoán theo những từ hay gặp nhất. `None` khi không tiếng nào nổi bật.
pub fn latin_language(text: &str) -> Option<&'static str> {
    let lower = text.to_lowercase();
    let words: Vec<&str> = lower.split(|c: char| !c.is_alphabetic()).filter(|w| !w.is_empty()).collect();
    let mut counts: Vec<(usize, &str)> = COMMON.iter().map(|(code, list)| (words.iter().filter(|w| list.contains(w)).count(), *code)).collect();
    counts.sort_by_key(|(count, _)| std::cmp::Reverse(*count));
    (counts[0].0 > counts[1].0 && counts[0].0 * 20 > words.len()).then_some(counts[0].1)
}

/// Tên của phần mục lục, viết bằng tiếng của sách.
pub fn contents_title(language: &str) -> &'static str {
    let language = language.to_lowercase();
    match language.split(['-', '_']).next().unwrap_or_default() {
        "vi" => "Mục lục",
        "id" => "Daftar Isi",
        "pt" => "Sumário",
        "ja" => "目次",
        "ko" => "목차",
        "zh" if ["tw", "hk", "hant"].iter().any(|r| language.contains(r)) => "目錄",
        "zh" => "目录",
        _ => "Contents",
    }
}

fn guess_language(chapters: &[Chapter]) -> &'static str {
    let mut counts: HashMap<&'static str, usize> = HashMap::new();
    let mut letters = 0;
    // Trang đầu hay là bìa, giấy phép: xem cả một đoạn ở giữa sách.
    let middle = chapters.len() / 2;
    let text: String = chapters.iter().skip(middle).chain(chapters).take(12).flat_map(|c| c.body.content().chars().take(4000).chain([' ']).collect::<Vec<_>>()).collect();
    for c in text.chars().filter(|c| c.is_alphabetic()) {
        letters += 1;
        let language = match c {
            'ă' | 'â' | 'đ' | 'ơ' | 'ư' | 'Đ' | 'Ơ' | 'Ư' | '\u{1ea0}'..='\u{1ef9}' => "vi",
            '\u{3040}'..='\u{30ff}' => "ja",
            '\u{ac00}'..='\u{d7a3}' => "ko",
            '\u{4e00}'..='\u{9fff}' => "zh",
            'ї' | 'є' | 'ґ' => "uk",
            '\u{400}'..='\u{4ff}' => "ru",
            '\u{370}'..='\u{3ff}' => "el",
            '\u{600}'..='\u{6ff}' => "ar",
            '\u{590}'..='\u{5ff}' => "he",
            '\u{e00}'..='\u{e7f}' => "th",
            _ => continue,
        };
        *counts.entry(language).or_default() += 1;
    }
    let share = |language: &str, percent: usize| counts.get(language).is_some_and(|n| n * 100 > letters * percent);
    if share("ja", 5) {
        return "ja";
    }
    if share("uk", 1) {
        return "uk";
    }
    ["vi", "ko", "zh", "ru", "el", "ar", "he", "th"].into_iter().find(|l| share(l, if *l == "vi" { 4 } else { 30 })).or_else(|| latin_language(&text)).unwrap_or("en")
}

// ---------------------------------------------------------------- Chia chương

/// Quá cỡ này thì máy đọc sách mở chương rất chậm.
const LARGEST: usize = 220_000;

/// Mỗi `id` nằm ở chương nào.
pub fn chapters_of_ids(chapters: &[Chapter]) -> HashMap<String, usize> {
    let mut places = HashMap::new();
    for (index, chapter) in chapters.iter().enumerate() {
        markup::walk(&chapter.body.children, &mut |e| {
            if let Some(id) = e.get("id") {
                places.entry(id.to_owned()).or_insert(index);
            }
        });
    }
    places
}

/// Dựng chương từ một dòng nội dung liền mạch, trong đó liên kết còn ở dạng `#neo`. Cắt tại `<pagebreak/>`, và tại
/// tiêu đề lớn nếu `at_headings`.
pub(crate) fn split_flow(nodes: Vec<Node>, styles: Vec<usize>, at_headings: bool) -> Vec<Chapter> {
    let mut parts: Vec<Vec<Node>> = Vec::new();
    split_into(nodes, at_headings, &mut Vec::new(), &mut parts, &mut (true, 0));
    let mut chapters: Vec<Chapter> = parts.into_iter().map(|children| Chapter { body: Element::new("body").holding(children), styles: styles.clone() }).collect();

    let mut places: HashMap<String, usize> = HashMap::new();
    for (index, chapter) in chapters.iter().enumerate() {
        markup::walk(&chapter.body.children, &mut |e| {
            for id in [e.get("id"), e.get("name").filter(|_| e.name == "a")].into_iter().flatten() {
                places.entry(id.to_owned()).or_insert(index);
            }
        });
    }
    for chapter in &mut chapters {
        markup::walk_mut(&mut chapter.body.children, &mut |e| {
            let target = e.get("href").and_then(|h| h.strip_prefix('#')).map(str::to_owned);
            if let Some(anchor) = target.filter(|_| e.name == "a") {
                match places.get(&anchor) {
                    Some(chapter) => e.set("href", internal(*chapter, Some(&anchor))),
                    None => drop(e.remove("href")),
                }
            }
        });
    }
    chapters
}

/// Chia đệ quy qua các khung bao ngoài (`<div>` chứa cả cuốn sách): mỗi phần được bọc lại bằng bản sao của khung.
fn split_into(nodes: Vec<Node>, at_headings: bool, frames: &mut Vec<Element>, parts: &mut Vec<Vec<Node>>, fresh: &mut (bool, usize)) {
    for node in nodes {
        let (breaks, size) = match &node {
            Node::Text(text) => (false, text.len()),
            Node::Element(e) if e.is("pagebreak") => {
                fresh.0 = true;
                continue;
            }
            Node::Element(e) => (at_headings && matches!(e.name.as_str(), "h1" | "h2"), size_of(e)),
        };
        if let Node::Element(e) = &node {
            let has_break = !breaks && matches!(e.name.as_str(), "div" | "section" | "article" | "main" | "center" | "font" | "span" | "blockquote" | "p" | "b" | "i") && {
                let mut inside = size > LARGEST;
                markup::walk(&e.children, &mut |c| inside |= c.is("pagebreak") || at_headings && matches!(c.name.as_str(), "h1" | "h2"));
                inside
            };
            if has_break {
                let Node::Element(mut element) = node else { unreachable!() };
                let children = std::mem::take(&mut element.children);
                let depth = frames.len();
                // Khung mở trong phần hiện tại; những phần sau dùng bản sao không có `id`.
                if fresh.0 || parts.is_empty() {
                    parts.push(Vec::new());
                    *fresh = (false, 0);
                    open_frames(parts.last_mut().expect("vừa thêm"), frames);
                }
                deepest(parts.last_mut().expect("đã có"), depth).push(Node::Element(element.clone()));
                element.remove("id");
                frames.push(element);
                split_into(children, at_headings, frames, parts, fresh);
                frames.pop();
                continue;
            }
        }
        let blank = matches!(&node, Node::Text(t) if t.trim().is_empty());
        // Hai tiêu đề liền nhau (tên phần rồi tên chương) ở chung một trang.
        let after_heading = breaks && parts.last().is_some_and(|p| only_headings(p));
        if (fresh.0 && !blank) || parts.is_empty() || breaks && !after_heading || fresh.1 + size > LARGEST && fresh.1 > 0 && !blank {
            parts.push(Vec::new());
            *fresh = (false, 0);
            open_frames(parts.last_mut().expect("vừa thêm"), frames);
        }
        fresh.1 += size;
        deepest(parts.last_mut().expect("đã có"), frames.len()).push(node);
    }
}

fn open_frames(part: &mut Vec<Node>, frames: &[Element]) {
    let mut level = part;
    for frame in frames {
        level.push(Node::Element(frame.clone()));
        let Some(Node::Element(element)) = level.last_mut() else { unreachable!() };
        level = &mut element.children;
    }
}

/// Danh sách con ở độ sâu `depth`, luôn đi theo phần tử cuối cùng.
fn deepest(part: &mut Vec<Node>, depth: usize) -> &mut Vec<Node> {
    let mut level = part;
    for _ in 0..depth {
        match level.last_mut() {
            Some(Node::Element(element)) => level = &mut element.children,
            _ => unreachable!("khung đã được mở"),
        }
    }
    level
}

fn only_headings(nodes: &[Node]) -> bool {
    nodes.iter().all(|node| match node {
        Node::Text(text) => text.trim().is_empty(),
        Node::Element(e) if matches!(e.name.as_str(), "h1" | "h2" | "h3" | "hr" | "br") => true,
        Node::Element(e) if e.name == "a" => e.content().trim().is_empty(),
        Node::Element(e) if matches!(e.name.as_str(), "div" | "section" | "article" | "main" | "p") => only_headings(&e.children),
        Node::Element(_) => false,
    })
}

fn size_of(element: &Element) -> usize {
    let mut size = 0;
    fn add(nodes: &[Node], size: &mut usize) {
        for node in nodes {
            match node {
                Node::Text(text) => *size += text.len(),
                Node::Element(e) => {
                    *size += 2 * e.name.len() + 5 + e.attributes.iter().map(|(n, v)| n.len() + v.len() + 4).sum::<usize>();
                    add(&e.children, size);
                }
            }
        }
    }
    add(&element.children, &mut size);
    size
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::markup::{parse_html, to_xhtml};

    fn bodies(chapters: &[Chapter]) -> Vec<String> {
        chapters.iter().map(|c| to_xhtml(&c.body.children)).collect()
    }

    #[test]
    fn flow_is_split_at_headings_and_links_follow() {
        let nodes = parse_html("<div class=\"all\" id=\"w\"><p><a href=\"#b\">tới</a></p><h1>Một</h1><h2>A</h2><p>x</p><h2 id=\"b\">B</h2><p>y</p></div>");
        let chapters = split_flow(nodes, vec![], true);
        assert_eq!(
            bodies(&chapters),
            [
                "<div class=\"all\" id=\"w\"><p><a href=\"book:2#b\">tới</a></p></div>",
                "<div class=\"all\"><h1>Một</h1><h2>A</h2><p>x</p></div>",
                "<div class=\"all\"><h2 id=\"b\">B</h2><p>y</p></div>",
            ]
        );
    }

    #[test]
    fn page_breaks_and_size() {
        let chapters = split_flow(parse_html("<p>a</p><pagebreak></pagebreak><pagebreak></pagebreak><p>b</p>"), vec![], false);
        assert_eq!(bodies(&chapters), ["<p>a</p>", "<p>b</p>"]);
        let paragraph = format!("<p>{}</p>", "x".repeat(1000));
        let chapters = split_flow(parse_html(&format!("<div>{}</div>", paragraph.repeat(500))), vec![], false);
        assert_eq!(chapters.len(), 3);
        assert_eq!(chapters.iter().map(|c| c.body.content().len()).sum::<usize>(), 500_000);
    }

    #[test]
    fn finishing_removes_what_is_unsafe_or_broken() {
        let mut book = Book {
            chapters: vec![
                Chapter { body: Element::new("body").holding(parse_html("<h2 onclick=\"x()\">Một</h2><script>x</script><p><a href=\"javascript:x\">j</a><a href=\"book:2#z\">z</a><a href=\"book:9\">9</a><o:p>o</o:p><img src=\"http://a/b.png\" alt=\"ảnh\"></p>")), styles: vec![7] },
                Chapter { body: Element::new("body"), styles: vec![] },
                Chapter { body: Element::new("body").holding(parse_html("<h2 id=\"1 x\">Hai</h2><p id=\"1 x\">x</p><p style=\"background:url(http://x)\">y</p>")), styles: vec![] },
            ],
            ..Default::default()
        };
        book.finish("Ten_sach");
        assert_eq!(bodies(&book.chapters), ["<h2 id=\"toc_1\">Một</h2><p>j<a href=\"book:1\">z</a>9o[ảnh]</p>", "<h2 id=\"_1_x\">Hai</h2><p>x</p><p style=\"background:url()\">y</p>"]);
        assert_eq!(book.meta.title, "Ten sach");
        let old = clean(parse_html("<center><font size=3>a</font><p align=right width=5>b</p><img src=res:0 width=20.5 align=left></center>"), false, 1, 0);
        assert_eq!(to_xhtml(&old), "<div style=\"text-align:center\"><span>a</span><p style=\"text-align:right\">b</p><img src=\"res:0\" style=\"float:left\" width=\"20\"/></div>");
        assert_eq!(book.toc[1], Entry { level: 0, title: "Hai".into(), chapter: 1, anchor: Some("_1_x".into()) });
    }

    #[test]
    fn drawings_cannot_reach_outside_the_book() {
        let clean = |text: &str, nodes: Vec<Node>| (text.to_owned(), to_xhtml(&super::clean(nodes, false, 1, 1)));
        for text in [
            "<svg><image href=\"//may/x.png\"/><image xlink:href=\"file:///c:/x\"/><use href=\"//may/x.svg#a\"/></svg>",
            "<svg><image HREF=\"//may/x.png\" alt=\"a\"/><rect STYLE=\"fill:url(//may/x)\" fill=\"URL(//may/x)\" mask='\\75rl(//may/x)' filter=\"image-set('//may/x' 1x)\"/></svg>",
            "<svg><image href=\"res:0\"><animate attributeName=\"href\" values=\"//may/x.png\"/><set attributeName=\"href\" to=\"//may/x.png\"/></image></svg>",
            "<svg><foreignObject><img srcset=\"//may/x.png\" src=\"//may/y.png\"/><video poster=\"//may/z\"></video><iframe src=\"//may/z\"/></foreignObject></svg>",
            "<math><semantics><mi altimg=\"//may/x\">x</mi><annotation-xml><img src=\"//may/x\"/></annotation-xml></semantics></math>",
            "<p style=\"background:url(res:0), url(//may/x)\">a</p><p style=\"background:URL(//may/x)\">b</p><p style='background:\\75rl(//may/x)'>c</p>",
            "<svg><SCRIPT href=\"//may/x\">may</SCRIPT><Style>@import '//may/x'</Style><linearGradient id=\"g\" OnLoad=\"may()\"/></svg>",
        ] {
            for (source, html) in [clean(text, parse_html(text)), clean(text, markup::parse_xml(text))] {
                assert!(!html.contains("may"), "{source} -> {html}");
            }
        }
        let good = "<svg viewBox=\"0 0 9 9\"><defs><linearGradient id=\"g\"><stop offset=\"0\"/></linearGradient></defs><rect fill=\"url(#g)\" transform=\"rotate(5)\"/><image href=\"res:0\"/></svg>";
        let shown = clean(good, parse_html(good)).1.replace(" xmlns=\"http://www.w3.org/2000/svg\"", "").replace("></stop>", "/>").replace("></rect>", "/>").replace("></image>", "/>");
        assert_eq!(shown, good);
    }

    #[test]
    fn language_from_the_letters() {
        let of = |text: &str| guess_language(&[Chapter { body: Element::new("body").text(text), styles: vec![] }]);
        assert_eq!(of("Hôm nay trời đẹp quá, chúng ta đi chơi nhé"), "vi");
        assert_eq!(of("A quiet café in the façade"), "en");
        assert_eq!(of("Pada suatu hari seekor kancil yang cerdik berjalan di tepi sungai dan ia ingin menyeberang."), "id");
        assert_eq!(of("Era uma vez um coelho que não queria atravessar o rio com os outros."), "pt");
        assert_eq!(of("吾輩は猫である。名前はまだ無い。"), "ja");
        assert_eq!(of("Все счастливые семьи"), "ru");
    }
}
