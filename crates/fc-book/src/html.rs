//! Trang HTML đứng riêng, và những việc dùng chung cho mọi định dạng dựng từ HTML.

use std::cell::Cell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use crate::css;
use crate::encoding::{decode_markup, from_base64, percent_decode, to_base64};
use crate::markup::{self, Element, Node, escape, parse_html, to_xhtml};
use crate::model::{Book, Chapter, parse_internal, parse_resource, plain_image, split_flow};

/// Tìm nội dung của một địa chỉ viết trong sách, tính từ file chứa nó.
pub trait Files {
    /// Đường dẫn chuẩn hoá của địa chỉ, tính từ `base`; `None` nếu trỏ ra ngoài.
    fn resolve(&self, base: &str, link: &str) -> Option<String>;
    fn load(&mut self, path: &str) -> Option<Vec<u8>>;
}

/// Đưa ảnh và CSS mà các trang nhắc tới vào sách, mỗi file một lần.
#[derive(Default)]
pub struct Importer {
    resources: HashMap<String, Option<usize>>,
    styles: HashMap<String, Option<usize>>,
    /// Phần CSS đã ghép từ `@import`.
    imported: usize,
}

/// Các file CSS gọi lẫn nhau nhiều lần thì số lần ghép tăng theo cấp số nhân; quá mức này thì thôi ghép.
const MOST_IMPORTED: usize = 32 << 20;

impl Importer {
    pub fn resource(&mut self, book: &mut Book, files: &mut dyn Files, base: &str, link: &str) -> Option<usize> {
        if let Some(data) = link.trim().strip_prefix("data:") {
            let (head, body) = data.split_once(',')?;
            let data = if head.contains("base64") { from_base64(body) } else { percent_decode(body).into_bytes() };
            return book.add_resource(data);
        }
        let path = files.resolve(base, link)?;
        if let Some(known) = self.resources.get(&path) {
            return *known;
        }
        let index = files.load(&path).and_then(|data| book.add_resource(data));
        self.resources.insert(path, index);
        index
    }

    /// Nội dung CSS với `url(...)` đã trỏ vào sách, `@import` đã được ghép vào.
    fn css(&mut self, book: &mut Book, files: &mut dyn Files, base: &str, text: &str, depth: usize) -> String {
        let mut imported = String::new();
        if depth < 4 {
            for part in text.split("@import").skip(1) {
                let link = part[..part.find(';').unwrap_or(part.len())].trim();
                let link = css::urls(link).next().unwrap_or_else(|| link.trim_matches(['"', '\'']).split(['"', '\'']).next().unwrap_or_default().to_owned());
                if let Some(path) = files.resolve(base, &link).filter(|_| self.imported < MOST_IMPORTED) {
                    if let Some(data) = files.load(&path) {
                        self.imported += data.len() + 1000;
                        imported += &self.css(book, files, &path, &decode_markup(&data), depth + 1);
                        imported.push('\n');
                    }
                }
            }
        }
        let links: Vec<String> = css::urls(text).collect();
        let mut known = HashMap::new();
        for link in links {
            let index = self.resource(book, files, base, &link);
            known.insert(link, index);
        }
        imported + &css::map_urls(text, &|link| known.get(link).copied().flatten().map(|r| format!("res:{r}")))
    }

    pub fn stylesheet(&mut self, book: &mut Book, files: &mut dyn Files, base: &str, link: &str) -> Option<usize> {
        let path = files.resolve(base, link)?;
        if let Some(known) = self.styles.get(&path) {
            return *known;
        }
        let index = files.load(&path).map(|data| {
            let text = self.css(book, files, &path, &decode_markup(&data), 0);
            book.styles.push(text);
            book.styles.len() - 1
        });
        self.styles.insert(path, index);
        index
    }

    /// Các bảng kiểu của một trang: `<link>` và `<style>`, theo thứ tự.
    pub fn styles_of(&mut self, book: &mut Book, files: &mut dyn Files, base: &str, page: &[Node]) -> Vec<usize> {
        let mut found = Vec::new();
        let mut sheets = Vec::new();
        markup::walk(page, &mut |e| match e.local() {
            "link" if e.get("rel").is_some_and(|r| r.to_ascii_lowercase().contains("stylesheet") && !r.to_ascii_lowercase().contains("alternate")) => sheets.push((e.get("href"), None)),
            "style" => sheets.push((None, Some(e.content()))),
            _ => {}
        });
        for sheet in sheets {
            match sheet {
                (Some(link), _) => found.extend(self.stylesheet(book, files, base, link)),
                (_, Some(text)) => {
                    let text = self.css(book, files, base, &text, 0);
                    // Các chương hay lặp lại đúng một đoạn `<style>`.
                    let index = book.styles.iter().position(|s| *s == text).unwrap_or_else(|| {
                        book.styles.push(text);
                        book.styles.len() - 1
                    });
                    found.push(index);
                }
                _ => {}
            }
        }
        found
    }

    /// Đổi địa chỉ ảnh thành `res:N`.
    pub fn pictures(&mut self, book: &mut Book, files: &mut dyn Files, base: &str, nodes: &mut [Node]) {
        for node in nodes {
            let Node::Element(element) = node else { continue };
            let attribute = match element.local() {
                "img" => Some("src".to_owned()),
                "image" => element.attributes.iter().map(|(n, _)| n.clone()).find(|n| markup::local(n) == "href"),
                _ => None,
            };
            if let Some(name) = attribute {
                let index = element.get(&name).map(str::to_owned).and_then(|link| self.resource(book, files, base, &link));
                match index {
                    Some(index) => element.set(&name, format!("res:{index}")),
                    None => drop(element.remove(&name)),
                }
            }
            if let Some(style) = element.get("style").filter(|s| s.contains("url(")) {
                let style = style.to_owned();
                let style = self.css(book, files, base, &style, 9);
                element.set("style", style);
            }
            self.pictures(book, files, base, &mut element.children);
        }
    }
}

/// Nối địa chỉ tương đối vào thư mục của `base`. Dấu gạch chéo xuôi, không cho ra khỏi gốc.
pub fn join(base: &str, link: &str) -> Option<String> {
    let link = link.trim();
    let link = link.split(['#', '?']).next().unwrap_or_default();
    if link.is_empty() || link.contains(':') {
        return None;
    }
    let mut parts: Vec<&str> = if link.starts_with('/') { Vec::new() } else { base.split('/').collect() };
    parts.pop();
    let decoded = percent_decode(link).replace('\\', "/");
    for part in decoded.split('/') {
        match part {
            "" | "." => {}
            ".." => drop(parts.pop()?),
            part => parts.push(part),
        }
    }
    Some(parts.join("/"))
}

// ---------------------------------------------------------------- Đọc

/// Các file nằm cạnh trang HTML. Chỉ đọc trong thư mục của trang, không tải gì trên mạng.
struct Beside(PathBuf);

impl Files for Beside {
    fn resolve(&self, base: &str, link: &str) -> Option<String> {
        if link.trim_start().starts_with('/') { None } else { join(base, link) }
    }

    fn load(&mut self, path: &str) -> Option<Vec<u8>> {
        let folder = self.0.canonicalize().ok()?;
        let file = folder.join(path).canonicalize().ok()?;
        (file.starts_with(&folder) && file.metadata().ok()?.len() < 200 << 20).then(|| std::fs::read(file).ok()).flatten()
    }
}

pub fn read(data: &[u8], path: &Path) -> Result<Book> {
    from_nodes(without_contents(parse_html(&decode_markup(data))), path)
}

pub fn from_nodes(nodes: Vec<Node>, path: &Path) -> Result<Book> {
    let mut book = Book::default();
    let mut files = Beside(path.parent().unwrap_or(Path::new("")).to_owned());
    let mut importer = Importer::default();
    let styles = importer.styles_of(&mut book, &mut files, "", &nodes);

    book.meta.title = markup::find(&nodes, "title").map(Element::content).unwrap_or_default();
    markup::walk(&nodes, &mut |e| match e.name.as_str() {
        "html" => book.meta.language = e.get("lang").or(e.get("xml:lang")).unwrap_or_default().to_owned(),
        "meta" => {
            let value = e.get("content").unwrap_or_default().to_owned();
            match e.get("name").unwrap_or_default().to_ascii_lowercase().as_str() {
                "author" | "dc.creator" => book.meta.authors.push(value),
                "description" | "dc.description" => book.meta.description = value,
                "publisher" | "dc.publisher" => book.meta.publisher = value,
                _ => {}
            }
        }
        _ => {}
    });
    let body = markup::find(&nodes, "body").cloned();
    let (attributes, mut content) = body.map_or((Vec::new(), nodes), |b| (b.attributes, b.children));
    importer.pictures(&mut book, &mut files, "", &mut content);
    book.chapters = split_flow(content, styles, true);
    for chapter in &mut book.chapters {
        chapter.body.attributes = attributes.iter().filter(|(n, _)| matches!(n.as_str(), "class" | "style" | "dir" | "lang")).cloned().collect();
    }
    Ok(book)
}

// ---------------------------------------------------------------- Ghi

/// Cả cuốn sách trong một trang HTML. Neo thành `cN_neo`, đầu chương là `cN`.
pub struct Whole {
    pub css: String,
    pub body: String,
}

/// `picture` cho biết địa chỉ ghi vào `src` của từng ảnh.
pub fn whole(book: &Book, picture: &dyn Fn(usize) -> Option<String>) -> Whole {
    let mut css_text = String::new();
    let mut body = String::new();
    if let Some(link) = book.cover.filter(|c| !cover_is_shown(book, *c)).and_then(picture) {
        body.push_str(&format!("<div class=\"fc-chapter fc-cover\"><img src=\"{}\" alt=\"\"/></div>\n", escape(&link)));
    }
    // Mỗi bộ kiểu chữ chỉ áp dụng cho những chương dùng nó, nhờ lớp bọc ngoài.
    let mut groups: Vec<&[usize]> = Vec::new();
    for (index, chapter) in book.chapters.iter().enumerate() {
        let group = groups.iter().position(|g| *g == chapter.styles.as_slice()).unwrap_or_else(|| {
            groups.push(&chapter.styles);
            groups.len() - 1
        });
        let mut frame = chapter.body.clone();
        markup::walk_mut(&mut frame.children, &mut |e| rewrite(e, index, picture));
        rewrite(&mut frame, index, picture);
        frame.name = "div".into();
        // Khung SVG quanh ảnh bìa chỉ hợp với màn hình; ở đây một ảnh thường là đủ.
        if let Some(link) = book.cover.filter(|_| index == 0 && cover_page(book)).and_then(picture) {
            frame.attributes.clear();
            frame.children = vec![Element::new("img").with("src", link).with("alt", "").into()];
        }
        // Chương đầu chỉ có ảnh bìa thì chính nó là trang bìa.
        let is_cover = index == 0 && cover_page(book);
        let class = format!("fc-chapter fc-s{group} {}{}", if is_cover { "fc-cover " } else { "" }, frame.get("class").unwrap_or_default());
        frame.set("class", class.trim());
        // Khung của chương mang mã riêng; mã cũ của `<body>` (nếu có) chuyển vào một neo ở đầu.
        if let Some(id) = frame.remove("id") {
            frame.children.insert(0, Element::new("a").with("id", id).into());
        }
        frame.set("id", format!("c{index}"));
        body.push_str(&to_xhtml(&[frame.into()]));
        body.push('\n');
    }
    for (group, styles) in groups.iter().enumerate() {
        let text: String = styles.iter().map(|s| book.styles[*s].as_str()).collect::<Vec<_>>().join("\n");
        // Thay địa chỉ sau cùng, để bước này soát đúng những gì trình duyệt sẽ đọc.
        css_text.push_str(&css::map_urls(&css::scope(&text, &format!(".fc-s{group}")), &|link| parse_resource(link).and_then(picture)));
        css_text.push('\n');
    }
    Whole { css: css_text, body }
}

fn rewrite(element: &mut Element, chapter: usize, picture: &dyn Fn(usize) -> Option<String>) {
    element.attributes.retain(|(name, _)| !name.starts_with("epub:"));
    if let Some(id) = element.remove("id") {
        element.set("id", format!("c{chapter}_{id}"));
    }
    for name in ["href", "xlink:href", "src"] {
        let Some(link) = element.get(name) else { continue };
        let new = if let Some((chapter, anchor)) = parse_internal(link) {
            Some(match anchor {
                Some(anchor) => format!("#c{chapter}_{anchor}"),
                None => format!("#c{chapter}"),
            })
        } else if let Some(resource) = parse_resource(link) {
            // Liên kết mở riêng một ảnh không chạy được trong trang gộp, chỉ làm trang nặng gấp đôi.
            if element.name == "a" { None } else { picture(resource) }
        } else if let Some(local) = link.strip_prefix('#') {
            Some(format!("#c{chapter}_{local}"))
        } else {
            continue;
        };
        match new {
            Some(link) => element.set(name, link),
            None => drop(element.remove(name)),
        }
    }
    for (name, value) in &mut element.attributes {
        if value.contains("url(") && (name == "style" || value.contains("url(#")) {
            *value = css::map_urls(value, &|link| match link.strip_prefix('#') {
                Some(id) => Some(format!("#c{chapter}_{id}")),
                None => parse_resource(link).and_then(picture),
            });
        }
    }
}

/// Chương đầu tiên chỉ gồm ảnh bìa.
pub fn cover_page(book: &Book) -> bool {
    book.cover.is_some_and(|c| cover_is_shown(book, c)) && book.chapters[0].body.content().trim().is_empty()
}

/// Ảnh bìa đã nằm trong chương đầu tiên.
pub fn cover_is_shown(book: &Book, cover: usize) -> bool {
    let link = format!("res:{cover}");
    let mut shown = false;
    if let Some(first) = book.chapters.first() {
        markup::walk(&first.body.children, &mut |e| shown |= e.attributes.iter().any(|(_, v)| *v == link));
    }
    shown
}

/// Mục lục dạng danh sách lồng nhau. `link` cho biết địa chỉ của từng mục.
pub fn contents(book: &Book, link: &dyn Fn(&crate::model::Entry) -> String) -> String {
    let mut text = String::new();
    let mut open = 0;
    for entry in &book.toc {
        if entry.level + 1 > open {
            text.push_str("<ol>");
            open += 1;
        } else {
            text.push_str("</li>");
            while open > entry.level + 1 {
                text.push_str("</ol></li>");
                open -= 1;
            }
        }
        text.push_str(&format!("<li><a href=\"{}\">{}</a>", escape(&link(entry)), escape(&entry.title)));
    }
    for _ in 0..open {
        text.push_str("</li></ol>");
    }
    text
}

/// Kiểu chữ nền: dễ đọc, và để CSS của sách thắng khi có.
const BASE_CSS: &str = "body { margin: 0 auto; max-width: 42em; padding: 1.5em; line-height: 1.6; font-family: Georgia, 'Times New Roman', serif; }
img, svg { max-width: 100%; height: auto; } .fc-cover { text-align: center; } .fc-chapter + .fc-chapter { margin-top: 3em; }
.fc-toc { font-family: 'Segoe UI', sans-serif; border-bottom: 1px solid #ccc; margin-bottom: 2em; } .fc-toc ol { list-style: none; padding-left: 1.2em; }
table { border-collapse: collapse; } pre { white-space: pre-wrap; }
@media (prefers-color-scheme: dark) { body { background: #1b1b1b; color: #ddd; } a { color: #8ab4f8; } }";

/// Trang sách không được chạy mã lệnh, gọi ra mạng hay đọc file khác: ảnh và phông chữ đều nhúng sẵn.
pub const POLICY: &str = "<meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; img-src data:; font-src data:; style-src 'unsafe-inline'\"/>";

/// Số byte ảnh nhiều nhất được nhúng vào một trang, tính cả mỗi lần một ảnh được nhắc lại.
pub const MOST_EMBEDDED: usize = 800 << 20;

pub fn write(book: &Book) -> Result<Vec<u8>> {
    let room = Cell::new(Some(MOST_EMBEDDED));
    let picture = |index: usize| {
        let resource = &book.resources[index];
        room.set(room.get().and_then(|r| r.checked_sub(resource.data.len())));
        room.get()?;
        // Ảnh nhúng thẳng vào trang nên gửi một file là đủ.
        let (data, media_type) = match resource.media_type {
            "image/bmp" => plain_image(resource)?,
            other => (resource.data.clone(), other),
        };
        Some(format!("data:{media_type};base64,{}", to_base64(&data)))
    };
    let whole = whole(book, &picture);
    room.get().context("the pictures of this book are too large for one page")?;
    let toc = if book.toc.len() > 1 {
        let link = |e: &crate::model::Entry| internal_link(e);
        format!("<nav class=\"fc-toc\">{}</nav>\n", contents(book, &link))
    } else {
        String::new()
    };
    let authors: String = book.meta.authors.iter().map(|a| format!("<meta name=\"author\" content=\"{}\"/>\n", escape(a))).collect();
    let direction = if book.right_to_left && !book.comic { " dir=\"rtl\"" } else { "" };
    let page = format!(
        "<!DOCTYPE html>\n<html lang=\"{}\"{direction}>\n<head>\n<meta charset=\"utf-8\"/>\n<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\"/>\n{POLICY}\n<title>{}</title>\n{authors}<style>\n{BASE_CSS}\n{}</style>\n</head>\n<body>\n{toc}{}</body>\n</html>\n",
        escape(&book.meta.language),
        escape(&book.meta.title),
        whole.css,
        whole.body
    );
    Ok(page.into_bytes())
}

/// Địa chỉ của một mục trong mục lục, trong trang gộp.
pub fn internal_link(entry: &crate::model::Entry) -> String {
    match &entry.anchor {
        Some(anchor) => format!("#c{}_{anchor}", entry.chapter),
        None => format!("#c{}", entry.chapter),
    }
}

/// Trang gộp do chính ứng dụng ghi ra có mục lục riêng; khi đọc lại thì bỏ đi.
fn without_contents(nodes: Vec<Node>) -> Vec<Node> {
    nodes
        .into_iter()
        .filter(|n| n.element().is_none_or(|e| !(e.name == "nav" && e.get("class") == Some("fc-toc"))))
        .map(|n| match n {
            Node::Element(mut e) => {
                e.children = without_contents(e.children);
                Node::Element(e)
            }
            text => text,
        })
        .collect()
}

/// Một chương chỉ gồm một ảnh.
pub fn picture_page(resource: usize) -> Chapter {
    Chapter { body: Element::new("body").holding(vec![Element::new("img").with("src", format!("res:{resource}")).with("alt", "").into()]), styles: Vec::new() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_stay_inside() {
        assert_eq!(join("text/a.xhtml", "../images/b%20c.png#x").as_deref(), Some("images/b c.png"));
        assert_eq!(join("a.html", "../b.png"), None);
        assert_eq!(join("x/a.html", "/b.png").as_deref(), Some("b.png"));
        assert_eq!(join("a.html", "http://x/y"), None);
    }

    #[test]
    fn importing_in_circles_ends() {
        let folder = tempfile::tempdir().unwrap();
        std::fs::write(folder.path().join("a.css"), "@import 'a.css';".repeat(2000)).unwrap();
        let book = read(b"<link rel=stylesheet href=a.css><p>x", &folder.path().join("t.html")).unwrap();
        assert!(book.styles[0].len() < 64 << 20);
    }

    #[test]
    fn page_with_local_picture_round_trips() {
        let folder = tempfile::tempdir().unwrap();
        let outside = folder.path().join("ngoai.png");
        std::fs::write(&outside, b"\x89PNG1234").unwrap();
        let page = folder.path().join("trang");
        std::fs::create_dir(&page).unwrap();
        std::fs::write(page.join("ảnh.png"), b"\x89PNG5678").unwrap();
        std::fs::write(page.join("a.css"), "p { color: red } b { background: url(ảnh.png) }").unwrap();
        let html = "<html lang=vi><head><title>Thử</title><meta name=author content='A B'><link rel=stylesheet href=a.css></head><body class=x>\
            <h1>Một</h1><p>x<a href='#z'>z</a><img src='ảnh.png'><img src='../ngoai.png' alt='ngoài'><h1 id=z>Hai</h1><p>y</body></html>";
        let mut book = read(html.as_bytes(), &page.join("t.html")).unwrap();
        book.finish("t");
        assert_eq!((book.meta.title.as_str(), book.meta.authors.len(), book.chapters.len(), book.resources.len()), ("Thử", 1, 2, 1));
        assert!(book.chapters[0].body.content().contains("[ngoài]"));
        assert_eq!(book.styles, ["p { color: red } b { background: url(res:0) }"]);

        let written = String::from_utf8(write(&book).unwrap()).unwrap();
        assert!(written.contains("href=\"#c1_z\"") && written.contains("data:image/png;base64,iVBORzU2Nzg=") && written.contains(".fc-s0 p { color: red }"));
        let mut again = read(written.as_bytes(), &page.join("t.html")).unwrap();
        again.finish("t");
        assert_eq!((again.meta.title.as_str(), again.toc.len(), again.chapters.len()), ("Thử", 2, 2));
        crate::epub::tests::same_text(&book, &again);
    }
}
