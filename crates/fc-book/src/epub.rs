//! EPUB 2 và 3.

use std::collections::{HashMap, HashSet};
use std::io::{Cursor, Read, Write};

use anyhow::{Context, Result};
use zip::write::SimpleFileOptions;

use crate::encoding::{decode_markup, now, percent_decode};
use crate::html::{Files, Importer, contents, cover_is_shown, join};
use crate::markup::{self, Element, Node, escape, find, find_all, parse_html, parse_xml, squeeze, to_xhtml};
use crate::model::{Book, Chapter, Entry, image_size, internal, parse_internal, parse_resource, plain_image};
use crate::{BookError, css, damaged};

/// Một file trong sách lớn hơn mức này thì coi là file hỏng cố ý.
const LARGEST: u64 = 512 << 20;
/// Mọi lần đọc cộng lại: nhiều mục nhỏ cùng nở to, hay một mục được nhắc lại nhiều lần, cũng làm đầy bộ nhớ.
const MOST: u64 = 4 << 30;

pub struct Package {
    archive: zip::ZipArchive<Cursor<Vec<u8>>>,
    /// Tên viết thường, để tìm được cả khi sách ghi sai hoa thường.
    names: HashMap<String, usize>,
    room: u64,
}

impl Package {
    pub fn open(data: Vec<u8>) -> Result<Package> {
        let mut archive = zip::ZipArchive::new(Cursor::new(data)).map_err(|e| damaged(e.to_string()))?;
        let mut names = HashMap::new();
        for index in 0..archive.len() {
            if let Ok(file) = archive.by_index_raw(index) {
                names.entry(file.name().unwrap_or_default().replace('\\', "/").trim_start_matches('/').to_lowercase()).or_insert(index);
            }
        }
        Ok(Package { archive, names, room: MOST })
    }

    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.names.keys().map(String::as_str)
    }

    pub fn bytes(&mut self, path: &str) -> Option<Vec<u8>> {
        let index = *self.names.get(&path.to_lowercase())?;
        let mut data = Vec::new();
        let limit = LARGEST.min(self.room);
        self.archive.by_index(index).ok()?.take(limit + 1).read_to_end(&mut data).ok()?;
        self.room = self.room.saturating_sub(data.len() as u64);
        (data.len() as u64 <= limit).then_some(data)
    }

    pub fn text(&mut self, path: &str) -> Option<String> {
        Some(decode_markup(&self.bytes(path)?))
    }
}

/// File của cuốn sách, trừ phông chữ bị làm rối.
struct Contents<'a> {
    package: &'a mut Package,
    obfuscated: HashSet<String>,
}

impl Files for Contents<'_> {
    fn resolve(&self, base: &str, link: &str) -> Option<String> {
        join(base, link)
    }

    fn load(&mut self, path: &str) -> Option<Vec<u8>> {
        if self.obfuscated.contains(&path.to_lowercase()) { None } else { self.package.bytes(path) }
    }
}

/// Phông chữ bị làm rối theo chuẩn thì bỏ qua được; bất cứ thứ gì khác bị mã hoá nghĩa là sách có khoá.
fn check_protection(package: &mut Package) -> Result<HashSet<String>> {
    const OBFUSCATION: &[&str] = &["http://www.idpf.org/2008/embedding", "http://ns.adobe.com/pdf/enc#RC"];
    let mut fonts = HashSet::new();
    let Some(text) = package.text("META-INF/encryption.xml") else { return Ok(fonts) };
    for data in find_all(&parse_xml(&text), "EncryptedData") {
        let method = data.child("EncryptionMethod").and_then(|m| m.get("Algorithm")).unwrap_or_default();
        if !OBFUSCATION.contains(&method) {
            return Err(BookError::Protected.into());
        }
        let path = find(&data.children, "CipherReference").and_then(|r| r.get("URI")).unwrap_or_default();
        fonts.insert(percent_decode(path).to_lowercase());
    }
    Ok(fonts)
}

struct Item {
    path: String,
    media_type: String,
    properties: String,
}

pub fn read(data: Vec<u8>) -> Result<Book> {
    let mut package = Package::open(data)?;
    let obfuscated = check_protection(&mut package)?;
    let root = package
        .text("META-INF/container.xml")
        .and_then(|text| find(&parse_xml(&text), "rootfile").and_then(|r| r.get("full-path")).map(percent_decode))
        .or_else(|| package.names().find(|n| n.ends_with(".opf")).map(str::to_owned))
        .ok_or_else(|| damaged("no OPF"))?;
    let opf = parse_xml(&package.text(&root).ok_or_else(|| damaged(root.clone()))?);

    let mut book = Book::default();
    read_metadata(&opf, &mut book);

    let mut items: HashMap<&str, Item> = HashMap::new();
    let manifest = find(&opf, "manifest").context("manifest").map_err(|e| damaged(e.to_string()))?;
    for item in manifest.elements() {
        if let (Some(id), Some(path)) = (item.get("id"), item.get("href").and_then(|h| join(&root, h))) {
            let text = |name: &str| item.get(name).unwrap_or_default().to_owned();
            items.insert(id, Item { path, media_type: text("media-type"), properties: text("properties") });
        }
    }
    let spine = find(&opf, "spine").ok_or_else(|| damaged("no spine"))?;
    book.right_to_left = spine.get("page-progression-direction") == Some("rtl");

    // Vị trí chương của từng file, để đổi liên kết.
    let order: Vec<&Item> = spine.elements().filter_map(|r| items.get(r.get("idref")?)).collect();
    let mut places: HashMap<String, usize> = HashMap::new();
    let mut pages: Vec<(&str, Vec<Node>, bool)> = Vec::new();
    for item in order {
        if places.contains_key(&item.path.to_lowercase()) {
            continue;
        }
        let nodes = if item.media_type.starts_with("image/") {
            let name = item.path.rsplit('/').next().unwrap_or_default();
            vec![Element::new("img").with("src", name.replace('%', "%25")).into()]
        } else {
            match package.text(&item.path) {
                Some(text) => parse_html(&text),
                // Thiếu một chương thì vẫn đọc được các chương còn lại.
                None => continue,
            }
        };
        places.insert(item.path.to_lowercase(), pages.len());
        pages.push((&item.path, nodes, item.properties.split_whitespace().any(|p| p == "nav")));
    }
    if pages.is_empty() {
        return Err(damaged("no chapters"));
    }

    let mut files = Contents { package: &mut package, obfuscated };
    let mut importer = Importer::default();
    for (path, nodes, _) in &mut pages {
        let styles = importer.styles_of(&mut book, &mut files, path, nodes);
        let (attributes, mut content) = match take_body(nodes) {
            Some(body) => (body.attributes, body.children),
            None => (Vec::new(), std::mem::take(nodes)),
        };
        importer.pictures(&mut book, &mut files, path, &mut content);
        markup::walk_mut(&mut content, &mut |e| {
            if e.name == "a" {
                if let Some(link) = e.get("href").map(str::to_owned) {
                    match target(path, &link, &places) {
                        Some((chapter, anchor)) => e.set("href", internal(chapter, anchor.as_deref())),
                        None if crate::model::is_external(&link) => {}
                        None => drop(e.remove("href")),
                    }
                }
            }
        });
        let mut body = Element::new("body").holding(content);
        body.attributes = attributes;
        book.chapters.push(Chapter { body, styles });
    }

    let navigation = items.values().find(|i| i.properties.split_whitespace().any(|p| p == "nav")).map(|i| i.path.clone());
    if let Some(path) = navigation {
        if let Some(text) = files.package.text(&path) {
            book.toc = read_navigation(&parse_html(&text), &path, &places);
        }
    }
    if book.toc.is_empty() {
        let ncx = spine.get("toc").and_then(|id| items.get(id)).or_else(|| items.values().find(|i| i.media_type == "application/x-dtbncx+xml"));
        if let Some(path) = ncx.map(|i| i.path.clone()) {
            if let Some(text) = files.package.text(&path) {
                if let Some(map) = find(&parse_xml(&text), "navMap") {
                    read_ncx(map, &path, &places, 0, &mut book.toc);
                }
            }
        }
    }

    // Bìa: EPUB 3 đánh dấu trong manifest, EPUB 2 dùng thẻ meta, sách cũ hơn chỉ có mục guide.
    let named = find_all(&opf, "meta").into_iter().find(|m| m.get("name") == Some("cover")).and_then(|m| m.get("content"));
    let cover = items
        .values()
        .find(|i| i.properties.split_whitespace().any(|p| p == "cover-image"))
        .or_else(|| named.and_then(|id| items.get(id)))
        .filter(|i| i.media_type.starts_with("image/"))
        .map(|i| i.path.clone());
    book.cover = match cover {
        // Đường dẫn đã giải mã; đi qua `join` lần nữa nên phải mã hoá lại dấu %.
        Some(path) => importer.resource(&mut book, &mut files, "", &path.replace('%', "%25")),
        None => {
            let page = find_all(&opf, "reference").into_iter().find(|r| r.get("type").is_some_and(|t| t.eq_ignore_ascii_case("cover"))).and_then(|r| join(&root, r.get("href")?));
            page.and_then(|p| places.get(&p.to_lowercase())).and_then(|c| first_picture(&book.chapters[*c]))
        }
    };
    // Trang ảnh dàn sẵn (truyện tranh): mỗi chương chỉ có một ảnh, không có chữ.
    let picture_only = |c: &Chapter| c.body.content().trim().is_empty() && first_picture(c).is_some();
    book.comic = book.chapters.len() > 3 && book.chapters.iter().filter(|c| picture_only(c)).count() * 10 >= book.chapters.len() * 9;
    Ok(book)
}

/// Ảnh đầu tiên trong chương.
pub fn first_picture(chapter: &Chapter) -> Option<usize> {
    let mut first = None;
    markup::walk(&chapter.body.children, &mut |e| {
        let link = match e.local() {
            "img" => e.get("src"),
            "image" => e.get_local("href"),
            _ => None,
        };
        first = first.or(link.and_then(parse_resource));
    });
    first
}

fn take_body(nodes: &mut Vec<Node>) -> Option<Element> {
    for node in nodes {
        if let Node::Element(element) = node {
            if element.is("body") {
                return Some(std::mem::take(element));
            }
            if let Some(body) = take_body(&mut element.children) {
                return Some(body);
            }
        }
    }
    None
}

fn read_metadata(opf: &[Node], book: &mut Book) {
    let Some(metadata) = find(opf, "metadata") else { return };
    let unique = find(opf, "package").and_then(|p| p.get("unique-identifier"));
    // Một số sách EPUB 2 bọc thêm một tầng `dc-metadata`.
    let mut fields = Vec::new();
    markup::walk(&metadata.children, &mut |e| fields.push(e));
    let meta = &mut book.meta;
    for field in fields {
        let value = squeeze(&field.content());
        if value.is_empty() {
            continue;
        }
        match field.local() {
            "title" if meta.title.is_empty() => meta.title = value,
            "creator" if field.get_local("role").is_none_or(|r| r == "aut") || meta.authors.is_empty() => meta.authors.push(value),
            "language" if meta.language.is_empty() => meta.language = value,
            "publisher" if meta.publisher.is_empty() => meta.publisher = value,
            // Lời giới thiệu hay chứa thẻ HTML đã mã hoá.
            "description" if meta.description.is_empty() => meta.description = markup::content(&parse_html(&value)),
            "date" if meta.date.is_empty() => meta.date = value,
            "subject" => meta.subjects.push(value),
            "identifier" if meta.identifier.is_empty() || field.get("id").is_some() && field.get("id") == unique => meta.identifier = value,
            _ => {}
        }
    }
}

/// Liên kết viết trong `base` trỏ tới chương nào, neo nào.
fn target(base: &str, link: &str, places: &HashMap<String, usize>) -> Option<(usize, Option<String>)> {
    let (file, anchor) = link.split_once('#').map_or((link, None), |(f, a)| (f, Some(percent_decode(a)).filter(|a| !a.is_empty())));
    let path = if file.trim().is_empty() { base.to_owned() } else { join(base, file)? };
    Some((*places.get(&path.to_lowercase())?, anchor))
}

fn read_navigation(nodes: &[Node], path: &str, places: &HashMap<String, usize>) -> Vec<Entry> {
    fn list(element: &Element, level: usize, path: &str, places: &HashMap<String, usize>, entries: &mut Vec<Entry>) {
        for item in element.elements().filter(|e| e.name == "li") {
            let link = item.elements().find(|e| e.name == "a").or_else(|| find(&item.children, "a").filter(|_| item.child("ol").is_none()));
            let heading = link.or_else(|| item.child("span"));
            let children = item.child("ol");
            let mut place = link.and_then(|a| target(path, a.get("href")?, places));
            if place.is_none() {
                // Tên phần không có liên kết: trỏ tới mục con đầu tiên.
                place = children.and_then(|c| find_all(&c.children, "a").into_iter().find_map(|a| target(path, a.get("href")?, places)));
            }
            if let (Some(heading), Some((chapter, anchor))) = (heading, place) {
                entries.push(Entry { level, title: squeeze(&heading.content()), chapter, anchor });
            }
            if let Some(children) = children {
                list(children, level + 1, path, places, entries);
            }
        }
    }
    let navs = find_all(nodes, "nav");
    let chosen = navs.iter().find(|n| n.get("epub:type").is_some_and(|t| t.split_whitespace().any(|t| t == "toc"))).or(navs.first());
    let mut entries = Vec::new();
    if let Some(top) = chosen.and_then(|n| find(&n.children, "ol")) {
        list(top, 0, path, places, &mut entries);
    }
    entries
}

fn read_ncx(parent: &Element, path: &str, places: &HashMap<String, usize>, level: usize, entries: &mut Vec<Entry>) {
    for point in parent.elements().filter(|e| e.is("navPoint")) {
        let title = point.child("navLabel").map(|l| squeeze(&l.content())).unwrap_or_default();
        let place = point.child("content").and_then(|c| target(path, c.get("src")?, places));
        if let Some((chapter, anchor)) = place {
            entries.push(Entry { level, title, chapter, anchor });
        }
        if level < 20 {
            read_ncx(point, path, places, level + 1, entries);
        }
    }
}

// ---------------------------------------------------------------- Ghi

/// Mã định danh cố định theo nội dung chính của sách.
pub fn identifier(book: &Book) -> String {
    if !book.meta.identifier.is_empty() {
        return book.meta.identifier.clone();
    }
    format!("urn:uuid:{}", unique(book))
}

/// Mã UUID tính từ nội dung sách: cùng một cuốn luôn ra cùng một mã.
pub fn unique(book: &Book) -> String {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let half = |salt: u8| {
        let mut hasher = DefaultHasher::new();
        (salt, &book.meta.title, &book.meta.authors, book.chapters.len()).hash(&mut hasher);
        for chapter in &book.chapters {
            chapter.body.content().hash(&mut hasher);
        }
        hasher.finish()
    };
    let (a, b) = (half(1), half(2));
    format!("{:08x}-{:04x}-4{:03x}-{:04x}-{:012x}", a >> 32, a >> 16 & 0xffff, a & 0xfff, b >> 48 & 0x3fff | 0x8000, b & 0xffff_ffff_ffff)
}

pub fn write(book: &Book) -> Result<Vec<u8>> {
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let deflate = SimpleFileOptions::default();
    let store = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    // Máy đọc nhận ra EPUB nhờ file này đứng đầu và không nén.
    zip.start_file("mimetype", store)?;
    zip.write_all(b"application/epub+zip")?;
    zip.start_file("META-INF/container.xml", deflate)?;
    zip.write_all(b"<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<container version=\"1.0\" xmlns=\"urn:oasis:names:tc:opendocument:xmlns:container\"><rootfiles><rootfile full-path=\"OEBPS/content.opf\" media-type=\"application/oebps-package+xml\"/></rootfiles></container>\n")?;

    let mut manifest = String::new();
    let mut used: Vec<usize> = book.used_resources().into_iter().filter(|r| *r < book.resources.len()).collect();
    used.sort_unstable();
    let mut names: HashMap<usize, String> = HashMap::new();
    for index in used {
        let resource = &book.resources[index];
        // Nhiều máy đọc chưa hiện được WebP và BMP.
        let (data, media_type) = match resource.media_type {
            "image/webp" | "image/bmp" => match plain_image(resource) {
                Some(converted) => converted,
                None => continue,
            },
            other => (resource.data.clone(), other),
        };
        let extension = match media_type {
            "image/jpeg" => "jpg",
            "image/png" => "png",
            _ => resource.extension(),
        };
        let name = format!("{}/r{index}.{extension}", if resource.is_image() { "images" } else { "fonts" });
        zip.start_file(format!("OEBPS/{name}"), if media_type == "image/svg+xml" || !resource.is_image() { deflate } else { store })?;
        zip.write_all(&data)?;
        let properties = if book.cover == Some(index) { " properties=\"cover-image\"" } else { "" };
        manifest += &format!("<item id=\"r{index}\" href=\"{name}\" media-type=\"{media_type}\"{properties}/>\n");
        names.insert(index, name);
    }

    for (index, style) in book.styles.iter().enumerate() {
        let text = css::map_urls(style, &|link| Some(format!("../{}", names.get(&parse_resource(link)?)?)));
        zip.start_file(format!("OEBPS/styles/s{index}.css"), deflate)?;
        zip.write_all(text.as_bytes())?;
        manifest += &format!("<item id=\"s{index}\" href=\"styles/s{index}.css\" media-type=\"text/css\"/>\n");
    }

    let mut spine = String::new();
    let mut cover_page = "";
    if let Some(name) = book.cover.filter(|c| !cover_is_shown(book, *c)).and_then(|c| names.get(&c)) {
        let body = format!("<body style=\"margin:0;padding:0;text-align:center\"><div><img src=\"../{name}\" alt=\"\" style=\"max-width:100%;max-height:100%\"/></div></body>");
        zip.start_file("OEBPS/text/cover.xhtml", deflate)?;
        zip.write_all(page(book, "", &body).as_bytes())?;
        manifest += "<item id=\"cover-page\" href=\"text/cover.xhtml\" media-type=\"application/xhtml+xml\"/>\n";
        spine += "<itemref idref=\"cover-page\"/>\n";
        cover_page = "<reference type=\"cover\" title=\"Cover\" href=\"text/cover.xhtml\"/>";
    }
    for (index, chapter) in book.chapters.iter().enumerate() {
        let mut body = chapter.body.clone();
        let mut properties = Vec::new();
        for (tag, property) in [("svg", "svg"), ("math", "mathml")] {
            if find(&body.children, tag).is_some() {
                properties.push(property);
            }
        }
        markup::walk_mut(&mut body.children, &mut |e| rewrite(e, &names));
        rewrite(&mut body, &names);
        let mut head: String = chapter.styles.iter().map(|s| format!("<link rel=\"stylesheet\" type=\"text/css\" href=\"../styles/s{s}.css\"/>\n")).collect();
        if book.comic {
            // Truyện tranh: trang dàn sẵn đúng bằng cỡ ảnh.
            if let Some((width, height)) = first_picture(chapter).and_then(|r| image_size(&book.resources[r].data)) {
                head += &format!("<meta name=\"viewport\" content=\"width={width}, height={height}\"/>\n<style>html, body {{ margin: 0; padding: 0 }} img {{ width: 100%; height: 100% }}</style>\n");
            }
        }
        zip.start_file(format!("OEBPS/text/c{index}.xhtml"), deflate)?;
        zip.write_all(page(book, &head, &to_xhtml(&[body.into()])).as_bytes())?;
        let properties = if properties.is_empty() { String::new() } else { format!(" properties=\"{}\"", properties.join(" ")) };
        manifest += &format!("<item id=\"c{index}\" href=\"text/c{index}.xhtml\" media-type=\"application/xhtml+xml\"{properties}/>\n");
        spine += &format!("<itemref idref=\"c{index}\"/>\n");
    }

    let place = |entry: &Entry| match &entry.anchor {
        Some(anchor) => format!("text/c{}.xhtml#{anchor}", entry.chapter),
        None => format!("text/c{}.xhtml", entry.chapter),
    };
    // Cả hai loại mục lục đều phải có ít nhất một mục.
    let start = Entry { level: 0, title: book.meta.title.clone(), chapter: 0, anchor: None };
    let list = if book.toc.is_empty() {
        format!("<ol><li><a href=\"{}\">{}</a></li></ol>", place(&start), escape(&start.title))
    } else {
        contents(book, &place)
    };
    zip.start_file("OEBPS/nav.xhtml", deflate)?;
    zip.write_all(page(book, "", &format!("<body>\n<nav epub:type=\"toc\" id=\"toc\"><h1>{}</h1>{list}</nav>\n</body>", escape(&book.meta.title))).as_bytes())?;
    zip.start_file("OEBPS/toc.ncx", deflate)?;
    let id = identifier(book);
    zip.write_all(ncx(book, &id, if book.toc.is_empty() { std::slice::from_ref(&start) } else { &book.toc }, &place).as_bytes())?;

    let meta = &book.meta;
    let mut fields = format!("<dc:identifier id=\"id\">{}</dc:identifier>\n<dc:title>{}</dc:title>\n<dc:language>{}</dc:language>\n", escape(&id), escape(&meta.title), escape(&meta.language));
    for (index, author) in meta.authors.iter().enumerate() {
        fields += &format!("<dc:creator id=\"a{index}\">{}</dc:creator>\n<meta refines=\"#a{index}\" property=\"role\" scheme=\"marc:relators\">aut</meta>\n", escape(author));
    }
    for (name, value) in [("publisher", &meta.publisher), ("description", &meta.description), ("date", &meta.date)] {
        if !value.is_empty() {
            fields += &format!("<dc:{name}>{}</dc:{name}>\n", escape(value));
        }
    }
    fields.extend(meta.subjects.iter().map(|s| format!("<dc:subject>{}</dc:subject>\n", escape(s))));
    fields += &format!("<meta property=\"dcterms:modified\">{}</meta>\n", now());
    if let Some(cover) = book.cover.filter(|c| names.contains_key(c)) {
        fields += &format!("<meta name=\"cover\" content=\"r{cover}\"/>\n");
    }
    if book.comic {
        fields += "<meta property=\"rendition:layout\">pre-paginated</meta>\n<meta property=\"rendition:spread\">landscape</meta>\n";
    }
    let direction = if book.right_to_left { " page-progression-direction=\"rtl\"" } else { "" };
    let guide = if cover_page.is_empty() { String::new() } else { format!("<guide>{cover_page}</guide>\n") };
    zip.start_file("OEBPS/content.opf", deflate)?;
    write!(
        zip,
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<package xmlns=\"http://www.idpf.org/2007/opf\" version=\"3.0\" unique-identifier=\"id\" xml:lang=\"{}\">\n<metadata xmlns:dc=\"http://purl.org/dc/elements/1.1/\">\n{fields}</metadata>\n\
         <manifest>\n<item id=\"nav\" href=\"nav.xhtml\" media-type=\"application/xhtml+xml\" properties=\"nav\"/>\n<item id=\"ncx\" href=\"toc.ncx\" media-type=\"application/x-dtbncx+xml\"/>\n{manifest}</manifest>\n\
         <spine toc=\"ncx\"{direction}>\n{spine}</spine>\n{guide}</package>\n",
        escape(&meta.language)
    )?;
    Ok(zip.finish()?.into_inner())
}

fn page(book: &Book, head: &str, body: &str) -> String {
    let language = escape(&book.meta.language);
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE html>\n<html xmlns=\"http://www.w3.org/1999/xhtml\" xmlns:epub=\"http://www.idpf.org/2007/ops\" xmlns:xlink=\"http://www.w3.org/1999/xlink\" lang=\"{language}\" xml:lang=\"{language}\">\n<head>\n<title>{}</title>\n{head}</head>\n{body}\n</html>\n",
        escape(&book.meta.title)
    )
}

fn rewrite(element: &mut Element, names: &HashMap<usize, String>) {
    let picture = |link: &str| Some(format!("../{}", names.get(&parse_resource(link)?)?));
    for name in ["href", "xlink:href", "src"] {
        let Some(link) = element.get(name) else { continue };
        let new = if let Some((chapter, anchor)) = parse_internal(link) {
            Some(format!("c{chapter}.xhtml{}", anchor.map(|a| format!("#{a}")).unwrap_or_default()))
        } else if link.starts_with("res:") {
            picture(link)
        } else {
            continue;
        };
        match new {
            Some(link) => element.set(name, link),
            None => drop(element.remove(name)),
        }
    }
    if element.name == "img" && element.get("alt").is_none() {
        element.set("alt", "");
    }
    if let Some(style) = element.get("style").filter(|s| s.contains("url(")) {
        let style = css::map_urls(style, &picture);
        element.set("style", style);
    }
}

fn ncx(book: &Book, id: &str, entries: &[Entry], place: &dyn Fn(&Entry) -> String) -> String {
    let mut points = String::new();
    let mut open = 0;
    for (index, entry) in entries.iter().enumerate() {
        while open > entry.level {
            points += "</navPoint>";
            open -= 1;
        }
        points += &format!("<navPoint id=\"n{0}\" playOrder=\"{0}\"><navLabel><text>{1}</text></navLabel><content src=\"{2}\"/>", index + 1, escape(&entry.title), escape(&place(entry)));
        open += 1;
    }
    points += &"</navPoint>".repeat(open);
    let depth = entries.iter().map(|e| e.level + 1).max().unwrap_or(1);
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<ncx xmlns=\"http://www.daisy.org/z3986/2005/ncx/\" version=\"2005-1\">\n<head><meta name=\"dtb:uid\" content=\"{}\"/><meta name=\"dtb:depth\" content=\"{depth}\"/><meta name=\"dtb:totalPageCount\" content=\"0\"/><meta name=\"dtb:maxPageNumber\" content=\"0\"/></head>\n\
         <docTitle><text>{}</text></docTitle>\n<navMap>{points}</navMap>\n</ncx>\n",
        escape(id),
        escape(&book.meta.title)
    )
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// Một cuốn sách nhỏ có đủ mọi thứ: ảnh, liên kết, chú thích, mục lục hai cấp, CSS.
    pub fn sample() -> Book {
        let mut picture = Cursor::new(Vec::new());
        image::RgbImage::from_fn(60, 80, |x, y| image::Rgb([x as u8 * 4, y as u8 * 3, 90])).write_to(&mut picture, image::ImageFormat::Png).unwrap();
        let mut book = Book { styles: vec![".center { text-align: center } p { text-indent: 1em } .ghi { font-style: italic }".into()], ..Default::default() };
        book.meta.title = "Truyện <Thử> & Nghiệm".into();
        book.meta.authors = vec!["Nguyễn Văn A".into(), "Trần B".into()];
        book.meta.language = "vi".into();
        book.meta.description = "Một cuốn sách để thử.".into();
        book.cover = book.add_resource(picture.into_inner());
        for html in [
            "<h1 id=\"mo-dau\">Phần mở đầu</h1><p class=\"center\">Xin <b>chào</b> các <i>bạn</i>.</p><p><img src=\"res:0\" alt=\"Hình\"/></p><p>Xem <a href=\"book:1#muc2\">mục hai</a> và <a href=\"https://example.com/?a=1&amp;b=2\">trang này</a>.</p>",
            "<h1>Chương một</h1><p>Đoạn thứ nhất, có số H<sub>2</sub>O và x<sup>2</sup>.</p><h2 id=\"muc2\">Mục hai</h2><ul><li>Một</li><li>Hai</li></ul><blockquote><p class=\"ghi\">Trích dẫn</p></blockquote><table><tr><th>Tên</th><th>Giá</th></tr><tr><td>Bút</td><td>5</td></tr></table>",
            "<h1>Chương hai</h1><p>Ký tự lạ: “ngoặc”, — … € 日本語 😀</p><pre>dòng 1\n  dòng 2</pre><p>Hết. <a href=\"book:0\">Về đầu</a></p>",
        ] {
            book.chapters.push(Chapter { body: Element::new("body").holding(parse_html(html)), styles: vec![0] });
        }
        book.finish("");
        book
    }

    /// So sánh những gì phải giữ được khi đi qua một định dạng.
    pub fn same_text(a: &Book, b: &Book) {
        let text = |book: &Book| book.chapters.iter().map(|c| squeeze(&c.body.content())).collect::<Vec<_>>().join(" ").split_whitespace().collect::<Vec<_>>().join(" ");
        assert_eq!(text(a).replace(' ', ""), text(b).replace(' ', ""));
    }

    pub fn reread(mut book: Book) -> Book {
        book.finish("x");
        book
    }

    #[test]
    fn round_trip() {
        let book = sample();
        let again = reread(read(write(&book).unwrap()).unwrap());
        same_text(&book, &again);
        assert_eq!((&again.meta.title, &again.meta.authors, &again.meta.language), (&book.meta.title, &book.meta.authors, &book.meta.language));
        assert_eq!(again.toc, book.toc);
        assert_eq!(again.toc.iter().map(|e| (e.level, e.title.as_str(), e.chapter)).collect::<Vec<_>>(), [(0, "Phần mở đầu", 0), (0, "Chương một", 1), (1, "Mục hai", 1), (0, "Chương hai", 2)]);
        assert_eq!(again.resources[again.cover.unwrap()].data, book.resources[0].data);
        let links: Vec<_> = find_all(&again.chapters[0].body.children, "a").iter().filter_map(|a| a.get("href").map(str::to_owned)).collect();
        assert_eq!(links, ["book:1#muc2", "https://example.com/?a=1&b=2"]);
    }

    fn package(files: &[(&str, &str)]) -> Vec<u8> {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, text) in files {
            zip.start_file(*name, SimpleFileOptions::default()).unwrap();
            zip.write_all(text.as_bytes()).unwrap();
        }
        zip.finish().unwrap().into_inner()
    }

    const CONTAINER: (&str, &str) = ("META-INF/container.xml", "<container><rootfiles><rootfile full-path=\"a/b.opf\"/></rootfiles></container>");
    const OPF: (&str, &str) = (
        "a/b.opf",
        "<package><metadata><dc:title>T</dc:title></metadata><manifest><item id=\"x\" href=\"Text/One%20a.html\" media-type=\"text/html\"/><item id=\"y\" href=\"two.html\"/><item id=\"n\" href=\"t.ncx\" media-type=\"application/x-dtbncx+xml\"/></manifest>\
         <spine toc=\"n\"><itemref idref=\"x\"/><itemref idref=\"thieu\"/><itemref idref=\"y\"/></spine></package>",
    );

    #[test]
    fn old_books_with_mistakes() {
        let data = package(&[
            CONTAINER,
            OPF,
            ("a/text/one a.html", "<html><body><p>Một &nbsp;<a href=\"../two.html#q\">x</a></body></html>"),
            ("a/two.html", "<p id=q>Hai"),
            ("a/t.ncx", "<ncx><navMap><navPoint><navLabel><text>I</text></navLabel><content src=\"Text/One%20a.html\"/><navPoint><navLabel><text>II</text></navLabel><content src=\"two.html#q\"/></navPoint></navPoint></navMap></ncx>"),
        ]);
        let book = reread(read(data).unwrap());
        assert_eq!(book.chapters.len(), 2);
        assert_eq!(find(&book.chapters[0].body.children, "a").unwrap().get("href"), Some("book:1#q"));
        assert_eq!(book.toc[1], Entry { level: 1, title: "II".into(), chapter: 1, anchor: Some("q".into()) });
    }

    #[test]
    fn reading_has_a_total_limit() {
        let mut package = Package::open(package(&[("a.txt", "0123456789")])).unwrap();
        package.room = 25;
        assert_eq!([(); 3].map(|_| package.bytes("A.txt").map(|d| d.len())), [Some(10), Some(10), None]);
    }

    #[test]
    fn protected_books_are_refused() {
        let encryption = |method: &str| format!("<encryption><enc:EncryptedData><enc:EncryptionMethod Algorithm=\"{method}\"/><enc:CipherData><enc:CipherReference URI=\"a/f.ttf\"/></enc:CipherData></enc:EncryptedData></encryption>");
        let page = ("a/two.html", "<p>x");
        let locked = encryption("http://www.w3.org/2001/04/xmlenc#aes128-cbc");
        let error = read(package(&[CONTAINER, OPF, page, ("META-INF/encryption.xml", &locked)])).unwrap_err();
        assert_eq!(error.downcast_ref(), Some(&BookError::Protected));
        let fonts = encryption("http://www.idpf.org/2008/embedding");
        assert!(read(package(&[CONTAINER, OPF, page, ("META-INF/encryption.xml", &fonts)])).is_ok());
        assert!(matches!(read(b"PK\x03\x04rubbish".to_vec()).unwrap_err().downcast_ref(), Some(BookError::Damaged(_))));
    }
}
