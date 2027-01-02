//! Đọc PDF thành sách có chữ chảy lại được theo cỡ màn hình.

mod content;
mod font;
mod layout;
mod page;

use std::collections::{HashMap, HashSet};
use std::path::Path;

use anyhow::{Context, Result};
use lopdf::{Dictionary, Document, Object, ObjectId};

use crate::blocks::Look;
use crate::markup::{Element, Node, squeeze};
use crate::model::{Book, Entry, chapters_of_ids, is_external, split_flow};
use crate::{BookError, Control, damaged};
use layout::{Layout, Paragraph, Role, Span, arrange, join_breaks};
use page::{Link, Page, Picture, Reader, Targets};

struct Mark {
    title: String,
    level: usize,
    page: usize,
    y: f32,
}

pub fn read(path: &Path, control: &Control) -> Result<Book> {
    let data = std::fs::read(path).with_context(|| format!("cannot read {}", path.display()))?;
    let document = Document::load_mem(&data).map_err(|e| match e {
        lopdf::Error::InvalidPassword | lopdf::Error::Decryption(_) => BookError::Protected.into(),
        other => damaged(other.to_string()),
    })?;
    if document.trailer.has(b"Encrypt") || document.was_encrypted() {
        return Err(BookError::Protected.into());
    }
    drop(data);
    let ids: Vec<ObjectId> = document.page_iter().collect();
    if ids.is_empty() {
        return Err(damaged("no pages"));
    }
    let mut reader = Reader::new(&document);
    let targets = Targets::new(&document, &ids);
    let mut pages: Vec<Page> = Vec::with_capacity(ids.len());
    let mut links: Vec<Link> = Vec::new();
    for (number, id) in ids.iter().enumerate() {
        control.step(0.4 * number as f32 / ids.len() as f32)?;
        let found = page::links(&document, *id, &targets, &reader);
        let frames: Vec<[f32; 4]> = found.iter().map(|l| l.0).collect();
        let mut page = reader.read(*id, &frames);
        page.glyphs.iter_mut().filter_map(|g| g.link.as_mut()).for_each(|l| *l += links.len());
        links.extend(found.into_iter().map(|l| l.1));
        pages.push(page);
    }
    let letters: usize = pages.iter().flat_map(|p| &p.glyphs).map(|g| g.text.chars().filter(|c| c.is_alphanumeric()).count()).sum();
    if letters < pages.len().min(20) {
        return Err(BookError::NoText.into());
    }

    // Cả sách in bằng phông đều nét thì đó là chữ thường, không phải mã lệnh.
    let typed: usize = pages.iter().flat_map(|p| &p.glyphs).filter(|g| g.look.monospace).count();
    if typed * 2 > pages.iter().map(|p| p.glyphs.len()).sum() {
        pages.iter_mut().flat_map(|p| &mut p.glyphs).for_each(|g| g.look.monospace = false);
    }

    let mut book = Book::default();
    let pictures = keep_pictures(&document, &pages, &mut book);
    control.step(0.42)?;
    let mut layout = arrange(&pages, &pictures);
    drop(pages);
    let marks = outline(&document, &targets, &reader);
    let (headings, titles) = find_headings(&layout, &marks);
    // Chỗ cần neo: đích của liên kết và của mục lục.
    let mut anchors: HashSet<(usize, i32)> = HashSet::new();
    let mut places: Vec<(usize, f32)> = links.iter().filter_map(|l| if let Link::Inside(page, y) = l { Some((*page, *y)) } else { None }).collect();
    places.extend(marks.iter().map(|m| (m.page, m.y)));
    let mut ids_of: HashMap<(usize, i32), String> = HashMap::new();
    let mut anchored: HashMap<usize, String> = HashMap::new();
    for (mark, place) in marks.iter().zip(&titles) {
        let key = (mark.page, mark.y as i32);
        if let Some(place) = place.filter(|_| anchors.insert(key)) {
            ids_of.insert(key, anchored.entry(place).or_insert_with(|| format!("p{place}")).clone());
        }
    }
    for (page, y) in places {
        let key = (page, y as i32);
        if !anchors.insert(key) {
            continue;
        }
        let place = layout.paragraphs.iter().position(|p| p.page > page || p.page == page && p.y - p.size * 0.4 > y);
        let Some(place) = place.or(layout.paragraphs.len().checked_sub(1)) else { continue };
        ids_of.insert(key, anchored.entry(place).or_insert_with(|| format!("p{place}")).clone());
    }
    // Đánh dấu trước khi nối đoạn, vì nối xong số thứ tự thay đổi.
    let mut extra: Vec<(usize, f32, Option<(usize, bool)>, Option<String>)> = layout.paragraphs.iter().enumerate().map(|(i, p)| (p.page, p.y, headings.get(&i).copied(), anchored.get(&i).cloned())).collect();
    for (index, (_, _, heading, _)) in extra.iter().enumerate() {
        // Tiêu đề không bao giờ là phần tiếp của đoạn trước.
        if heading.is_some() {
            layout.paragraphs[index].open = false;
            layout.paragraphs[index].indented = true;
        }
    }
    let before: Vec<String> = layout.paragraphs.iter().map(start_of).collect();
    join_breaks(&mut layout);
    // Ghép lại dấu với đoạn văn: đoạn nào còn đứng riêng thì chữ đầu vẫn như cũ, theo đúng thứ tự.
    let mut nodes: Vec<Node> = Vec::new();
    let mut source = 0;
    let mut waiting: Vec<String> = Vec::new();
    for paragraph in &layout.paragraphs {
        let start = start_of(paragraph);
        while source < before.len() && before[source] != start {
            waiting.extend(extra[source].3.take());
            source += 1;
        }
        let (heading, id) = extra.get(source).map_or((None, None), |e| (e.2, e.3.clone()));
        source += 1;
        for id in waiting.drain(..) {
            nodes.push(Element::new("a").with("id", id).into());
        }
        // Hai dòng của cùng một mục trong mục lục ("Chương 1", "Khởi hành") là một tiêu đề.
        if let (Some((level, true)), Some(Node::Element(last))) = (heading, nodes.last_mut()) {
            if last.name == HEADINGS[level.clamp(1, 3) - 1] {
                last.children.push(Element::new("br").into());
                last.children.extend(inline(&paragraph.spans, &links, &ids_of, true));
                if let Some(id) = id {
                    last.children.push(Element::new("a").with("id", id).into());
                }
                continue;
            }
        }
        element(paragraph, heading.map(|h| h.0), id, &links, &ids_of, layout.body, &mut nodes);
    }

    book.styles.push("p { margin: 0; text-indent: 1.2em } p.c { text-align: center; text-indent: 0; margin: 0.6em 0 } p.v { text-indent: 0; margin: 0.6em 0 } p.q { text-indent: 0; margin: 0.5em 1.5em } p.g { margin-top: 0.9em; text-indent: 0 } p.s { font-size: 0.85em; text-indent: 0; margin-top: 0.4em } div.f { text-align: center; margin: 1em 0 } img { max-width: 100% } h1, h2, h3 { margin: 1.2em 0 0.8em; text-align: left; line-height: 1.25 } h1.c, h2.c, h3.c { text-align: center } td { padding: 0.1em 0.5em; vertical-align: top }".into());
    book.chapters = split_flow(group_lists(nodes), vec![0], true);
    let chapters = chapters_of_ids(&book.chapters);
    for mark in &marks {
        let Some(id) = ids_of.get(&(mark.page, mark.y as i32)) else { continue };
        if let Some(chapter) = chapters.get(id).copied() {
            book.toc.push(Entry { level: mark.level, title: mark.title.clone(), chapter, anchor: Some(id.clone()) });
        }
    }

    let info = document.trailer.get_deref(b"Info", &document).ok().and_then(|i| i.as_dict().ok());
    let field = |key: &[u8]| info.and_then(|i| i.get_deref(key, &document).ok()).and_then(|v| lopdf::decode_text_string(v).ok()).map(|t| squeeze(&t)).unwrap_or_default();
    let title = field(b"Title");
    // Nhiều phần mềm ghi tên file, hoặc "Microsoft Word - …", vào chỗ tên sách.
    let lower = title.to_lowercase();
    if !lower.starts_with("microsoft ") && ![".doc", ".docx", ".indd", ".pdf", ".qxd", ".tex", ".dvi", ".html"].iter().any(|e| lower.ends_with(e)) && !lower.starts_with("untitled") {
        book.meta.title = title;
    }
    book.meta.authors = field(b"Author").split([';', '&']).map(str::to_owned).collect();
    book.meta.description = field(b"Subject");
    book.meta.language = document.catalog().ok().and_then(|c| c.get_deref(b"Lang", &document).ok()).and_then(|l| lopdf::decode_text_string(l).ok()).unwrap_or_default();
    Ok(book)
}

const HEADINGS: [&str; 3] = ["h1", "h2", "h3"];

fn start_of(paragraph: &Paragraph) -> String {
    match &paragraph.role {
        Role::Picture(resource) => format!("\0{resource}"),
        _ => paragraph.text().chars().take(24).collect(),
    }
}

// ---------------------------------------------------------------- Mục lục và tiêu đề

fn outline(document: &Document, targets: &Targets, reader: &Reader) -> Vec<Mark> {
    let mut marks = Vec::new();
    let root = document.catalog().ok().and_then(|c| c.get_deref(b"Outlines", document).ok()?.as_dict().ok());
    let mut seen = HashSet::new();
    if let Some(root) = root {
        walk_outline(document, root, 0, targets, reader, &mut seen, &mut marks);
    }
    marks
}

fn walk_outline(document: &Document, parent: &Dictionary, level: usize, targets: &Targets, reader: &Reader, seen: &mut HashSet<ObjectId>, marks: &mut Vec<Mark>) {
    let mut next = parent.get(b"First").and_then(Object::as_reference).ok();
    while let Some(id) = next.filter(|id| level < 12 && marks.len() < 20_000 && seen.insert(*id)) {
        let Ok(item) = document.get_dictionary(id) else { break };
        let title = item.get_deref(b"Title", document).ok().and_then(|t| lopdf::decode_text_string(t).ok()).map(|t| squeeze(&t)).unwrap_or_default();
        let target = item.get(b"Dest").ok().and_then(|d| targets.resolve(d, reader)).or_else(|| {
            let action = item.get_deref(b"A", document).ok()?.as_dict().ok()?;
            targets.resolve(action.get(b"D").ok()?, reader)
        });
        if let Some((page, y)) = target.filter(|_| !title.is_empty()) {
            marks.push(Mark { title, level, page, y });
        }
        walk_outline(document, item, level + 1, targets, reader, seen, marks);
        next = item.get(b"Next").and_then(Object::as_reference).ok();
    }
}

/// Chỉ chữ và số, không phân biệt hoa thường, để so mục lục với tiêu đề in trong trang.
fn bare(text: &str) -> String {
    text.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// Mục nào của mục lục ứng với đoạn thứ mấy cũng được trả về.
/// Đoạn thứ mấy là tiêu đề, là tiêu đề bậc mấy, và có nối tiếp dòng tiêu đề ngay trước không.
fn find_headings(layout: &Layout, marks: &[Mark]) -> (HashMap<usize, (usize, bool)>, Vec<Option<usize>>) {
    let mut headings = HashMap::new();
    let mut titles = Vec::new();
    let mut by_page: HashMap<usize, Vec<usize>> = HashMap::new();
    for (index, paragraph) in layout.paragraphs.iter().enumerate() {
        by_page.entry(paragraph.page).or_default().push(index);
    }
    for mark in marks {
        let title = bare(&mark.title);
        let on_page = by_page.get(&mark.page).into_iter().flatten();
        let mut fitting: Vec<usize> = on_page.copied().filter(|i| layout.paragraphs[*i].lines <= 4 && matches!(layout.paragraphs[*i].role, Role::Text | Role::Item(_) | Role::Verse)).filter(|i| {
            let text = bare(&layout.paragraphs[*i].text());
            !text.is_empty() && (text == title || text.len() > 3 && title.contains(&text) || title.len() > 3 && text.contains(&title) && text.len() < title.len() * 2)
        }).collect();
        // Tiêu đề hai dòng ("Chương 1", "Khởi hành") là hai đoạn liền nhau.
        fitting.sort_by(|a, b| (layout.paragraphs[*a].y - mark.y).abs().total_cmp(&(layout.paragraphs[*b].y - mark.y).abs()));
        let Some(first) = fitting.first().copied() else {
            titles.push(None);
            continue;
        };
        fitting.retain(|i| i.abs_diff(first) <= 2);
        fitting.sort_unstable();
        titles.push(fitting.first().copied());
        for index in &fitting {
            let goes_on = index.checked_sub(1).is_some_and(|before| fitting.contains(&before));
            headings.entry(*index).or_insert((mark.level.min(2) + 1, goes_on));
        }
    }

    let is_short = |p: &Paragraph| p.lines <= 4 && p.text().chars().count() <= 200 && p.text().chars().any(char::is_alphanumeric) && matches!(p.role, Role::Text | Role::Item(_));
    let mut sizes: Vec<i32> = layout.paragraphs.iter().filter(|p| is_short(p) && p.size > layout.body * 1.12).map(|p| (p.size * 2.0).round() as i32).collect();
    sizes.sort_unstable_by(|a, b| b.cmp(a));
    sizes.dedup();
    let bold = layout.paragraphs.iter().filter(|p| p.bold && p.role == Role::Text).count();
    let bold_is_rare = bold * 3 < layout.paragraphs.len();
    // Có mục lục thì cỡ chữ chỉ thêm được tiêu đề phụ, không cắt thêm chương.
    let floor = if headings.len() >= 3 { 3 } else { 1 };
    for (index, paragraph) in layout.paragraphs.iter().enumerate() {
        if headings.contains_key(&index) || !is_short(paragraph) {
            continue;
        }
        let text = paragraph.text();
        let text = text.trim();
        let level = if paragraph.size > layout.body * 1.12 && paragraph.role == Role::Text {
            // Cỡ lớn nhất là bậc một; các cỡ sát nhau được coi là một.
            let size = (paragraph.size * 2.0).round() as i32;
            let above = sizes.iter().take_while(|s| **s > size).fold((0, i32::MAX), |(count, last), s| if last - s > 1 { (count + 1, *s) } else { (count, *s) });
            Some((above.0 + 1).min(3))
        } else if is_chapter_title(text) && (paragraph.centered || paragraph.bold || paragraph.lines == 1 && text.chars().count() < 60) && !text.ends_with(['.', ',', ';']) {
            Some(2)
        } else if paragraph.bold && bold_is_rare && paragraph.lines <= 2 && text.chars().count() <= 120 && !text.ends_with(['.', ',', ';', ':']) && paragraph.size >= layout.body * 0.95 {
            Some(3)
        } else {
            None
        };
        if let Some(level) = level {
            headings.insert(index, (level.max(floor), false));
        }
    }
    (headings, titles)
}

fn is_chapter_title(text: &str) -> bool {
    let lower = text.to_lowercase();
    let mut words = lower.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty());
    let Some(first) = words.next() else { return false };
    let Some(second) = words.next() else { return false };
    let is_number = second.bytes().all(|b| b.is_ascii_digit()) || second.bytes().all(|b| b"ivxlc".contains(&b));
    matches!(first, "chapter" | "chương" | "phần" | "part" | "book" | "quyển" | "hồi" | "kapitel" | "chapitre" | "capítulo" | "bab") && is_number
}

// ---------------------------------------------------------------- HTML

fn element(paragraph: &Paragraph, heading: Option<usize>, id: Option<String>, links: &[Link], ids: &HashMap<(usize, i32), String>, body: f32, nodes: &mut Vec<Node>) {
    let mut element = match (&paragraph.role, heading) {
        (Role::Picture(resource), _) => Element::new("div").with("class", "f").holding(vec![Element::new("img").with("src", format!("res:{resource}")).with("alt", "").into()]),
        (Role::Table(rows), _) => {
            let mut spans = paragraph.spans.iter();
            let rows = rows
                .iter()
                .map(|counts| {
                    let cells = counts.iter().map(|count| {
                        let cell: Vec<Span> = spans.by_ref().take(*count).cloned().collect();
                        Element::new("td").holding(inline(&cell, links, ids, false)).into()
                    });
                    Element::new("tr").holding(cells.collect()).into()
                })
                .collect();
            Element::new("table").holding(rows)
        }
        (_, Some(level)) => Element::new(HEADINGS[level.clamp(1, 3) - 1]).holding(inline(&paragraph.spans, links, ids, true)),
        (Role::Item(number), _) => {
            let item = Element::new("li").holding(inline(&paragraph.spans, links, ids, false));
            if let Some(number) = number { item.with("value", number.to_string()) } else { item }
        }
        _ => Element::new("p").holding(inline(&paragraph.spans, links, ids, false)),
    };
    let class = match paragraph.role {
        Role::Text | Role::Verse if paragraph.centered => "c",
        Role::Verse => "v",
        Role::Text if heading.is_none() && paragraph.quoted => "q",
        Role::Text if heading.is_none() && paragraph.size < body * 0.93 => "s",
        Role::Text if heading.is_none() && !paragraph.indented => "g",
        _ => "",
    };
    if !class.is_empty() {
        element.set("class", class);
    }
    if let Some(id) = id {
        element.set("id", id);
    }
    nodes.push(element.into());
}

fn inline(spans: &[Span], links: &[Link], ids: &HashMap<(usize, i32), String>, heading: bool) -> Vec<Node> {
    let mut nodes = Vec::new();
    for span in spans {
        let mut content: Vec<Node> = Vec::new();
        // Dấu cách cuối để ra ngoài thẻ, cho gọn.
        let text = span.text.trim_end_matches(' ');
        for (index, line) in text.split('\n').enumerate() {
            if index > 0 {
                content.push(Element::new("br").into());
            }
            if !line.is_empty() {
                content.push(Node::Text(line.to_owned()));
            }
        }
        let Look { bold, italic, monospace, shift, .. } = span.look;
        // Tiêu đề vốn đã đậm.
        for (tag, wanted) in [("sup", shift > 0), ("sub", shift < 0), ("code", monospace && !heading), ("i", italic), ("b", bold && !heading)] {
            if wanted {
                content = vec![Element::new(tag).holding(content).into()];
            }
        }
        let link = span.link.and_then(|l| links.get(l)).and_then(|l| match l {
            Link::Outside(link) => Some(link.clone()).filter(|l| is_external(l)),
            Link::Inside(page, y) => ids.get(&(*page, *y as i32)).map(|id| format!("#{id}")),
        });
        match link {
            Some(link) => nodes.push(Element::new("a").with("href", link).holding(content).into()),
            None => nodes.append(&mut content),
        }
        if text.len() < span.text.len() {
            nodes.push(Node::Text(" ".into()));
        }
    }
    nodes
}

/// Các `<li>` liền nhau thành một danh sách.
fn group_lists(nodes: Vec<Node>) -> Vec<Node> {
    let mut grouped: Vec<Node> = Vec::new();
    for node in nodes {
        let Node::Element(mut item) = node else { continue };
        if item.name != "li" {
            grouped.push(item.into());
            continue;
        }
        let tag = if item.get("value").is_some() { "ol" } else { "ul" };
        let number: Option<usize> = item.remove("value").and_then(|v| v.parse().ok());
        if let Some(Node::Element(list)) = grouped.last_mut() {
            let next = list.get("start").and_then(|s| s.parse::<usize>().ok()).unwrap_or(1) + list.children.len();
            if list.name == tag && number.is_none_or(|n| n == next) {
                list.children.push(item.into());
                continue;
            }
        }
        let mut list = Element::new(tag);
        if let Some(number) = number.filter(|n| *n != 1) {
            list.set("start", number.to_string());
        }
        grouped.push(list.holding(vec![item.into()]).into());
    }
    grouped
}

// ---------------------------------------------------------------- Ảnh

/// Chọn những ảnh đáng giữ, thêm vào sách, trả về số tài nguyên và vị trí theo từng trang.
fn keep_pictures(document: &Document, pages: &[Page], book: &mut Book) -> Vec<Vec<(usize, Picture)>> {
    let mut uses: HashMap<ObjectId, usize> = HashMap::new();
    for picture in pages.iter().flat_map(|p| &p.pictures) {
        *uses.entry(picture.object).or_default() += 1;
    }
    let mut known: HashMap<ObjectId, Option<usize>> = HashMap::new();
    let mut kept = Vec::new();
    for (number, page) in pages.iter().enumerate() {
        let mut list = Vec::new();
        let letters = page.glyphs.iter().filter(|g| !g.text.trim().is_empty()).count();
        for picture in &page.pictures {
            let (width, height) = (picture.x1 - picture.x0, picture.y1 - picture.y0);
            let covers = width * height > page.width * page.height * 0.8;
            // Hoa văn nhỏ, biểu trưng lặp lại ở nhiều trang, và ảnh nền nằm dưới chữ.
            if width < 24.0 || height < 24.0 || uses[&picture.object] > 3 || covers && letters > 40 {
                continue;
            }
            let resource = *known.entry(picture.object).or_insert_with(|| image_data(document, picture.object).and_then(|d| book.add_resource(d)));
            let Some(resource) = resource else { continue };
            // Trang đầu chỉ có một ảnh lớn là bìa, kể cả khi còn lề trắng.
            if number == 0 && letters == 0 && page.pictures.len() == 1 && width * height > page.width * page.height * 0.4 {
                book.cover = Some(resource);
            }
            list.push((resource, picture.clone()));
        }
        list.sort_by(|a, b| a.1.y0.total_cmp(&b.1.y0));
        kept.push(list);
    }
    // Trang bìa đã được ghi riêng.
    if book.cover.is_some() {
        kept[0].clear();
    }
    kept
}

fn image_data(document: &Document, id: ObjectId) -> Option<Vec<u8>> {
    let stream = document.get_object(id).ok()?.as_stream().ok()?;
    let value = |key: &[u8]| stream.dict.get_deref(key, document).ok();
    let number = |key: &[u8]| value(key)?.as_i64().ok();
    if value(b"ImageMask").is_some_and(|m| m.as_bool().unwrap_or(false)) {
        return None;
    }
    let (width, height) = (number(b"Width")? as u32, number(b"Height")? as u32);
    if width < 16 || height < 16 || u64::from(width) * u64::from(height) > 100_000_000 {
        return None;
    }
    let filters = stream.filters().unwrap_or_default();
    let mask = value(b"SMask").and_then(|m| m.as_stream().ok()).and_then(|m| alpha(m, width, height));
    let picture = if filters.last() == Some(&b"DCTDecode".as_slice()) {
        let data = if filters.len() == 1 { stream.content.clone() } else { unpack_before_jpeg(stream)? };
        let colors = value(b"ColorSpace").and_then(|c| color_space(document, c)).map(|c| c.0);
        if mask.is_none() && colors != Some(4) {
            return Some(data);
        }
        image::load_from_memory_with_format(&data, image::ImageFormat::Jpeg).ok()?.to_rgb8()
    } else {
        let bits = number(b"BitsPerComponent").unwrap_or(8) as usize;
        let (channels, palette) = color_space(document, value(b"ColorSpace")?)?;
        if !matches!(bits, 1 | 2 | 4 | 8) {
            return None;
        }
        let row = (width as usize * channels * bits).div_ceil(8);
        // Dư ra cho các lớp nén lồng nhau và cho phần thừa ở cuối.
        let raw = stream.get_plain_content_with_limit((row + 1) * height as usize * 2 + (1 << 20)).ok()?;
        if raw.len() < row * height as usize {
            return None;
        }
        // Bảng `[1 0]`: ảnh đen trắng lưu ngược màu.
        let inverted = value(b"Decode").and_then(|d| d.as_array().ok()).and_then(|d| d.first()?.as_float().ok()).is_some_and(|f| f >= 0.99) && palette.is_none();
        let top = (1usize << bits) - 1;
        let sample = |x: usize, y: usize, channel: usize| {
            let position = (x * channels + channel) * bits;
            let byte = raw[y * row + position / 8];
            let value = usize::from(byte) >> (8 - bits - position % 8) & top;
            if palette.is_some() { value } else { value * 255 / top }
        };
        image::RgbImage::from_fn(width, height, |x, y| {
            let get = |channel: usize| {
                let value = sample(x as usize, y as usize, channel) as u8;
                if inverted { 255 - value } else { value }
            };
            image::Rgb(match (&palette, channels) {
                (Some(palette), _) => palette.get(usize::from(get(0))).copied().unwrap_or([255; 3]),
                (None, 1) => [get(0); 3],
                (None, 3) => [get(0), get(1), get(2)],
                _ => from_cmyk([get(0), get(1), get(2), get(3)]),
            })
        })
    };
    let picture = match mask {
        Some(mask) => image::RgbImage::from_fn(picture.width(), picture.height(), |x, y| {
            let alpha = u32::from(mask.get_pixel(x * mask.width() / picture.width(), y * mask.height() / picture.height())[0]);
            image::Rgb(picture.get_pixel(x, y).0.map(|v| ((u32::from(v) * alpha + 255 * (255 - alpha)) / 255) as u8))
        }),
        None => picture,
    };
    let mut data = std::io::Cursor::new(Vec::new());
    // Ảnh ít màu (hình vẽ, biểu đồ) thì PNG vừa nét vừa nhỏ, ảnh chụp thì JPEG.
    let mut colors = HashSet::new();
    let step = (picture.pixels().len() / 5000).max(1);
    colors.extend(picture.pixels().step_by(step).map(|p| p.0));
    if colors.len() < 400 {
        picture.write_to(&mut data, image::ImageFormat::Png).ok()?;
    } else {
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut data, 88).encode_image(&picture).ok()?;
    }
    Some(data.into_inner())
}

/// Bỏ lớp nén ngoài của một ảnh JPEG được nén thêm lần nữa.
fn unpack_before_jpeg(stream: &lopdf::Stream) -> Option<Vec<u8>> {
    let filters = stream.filters().ok()?;
    let mut outer = stream.clone();
    outer.dict.set("Filter", Object::Array(filters[..filters.len() - 1].iter().map(|f| Object::Name(f.to_vec())).collect()));
    outer.dict.remove(b"DecodeParms");
    outer.decompressed_content_with_limit(256 << 20).ok()
}

fn alpha(mask: &lopdf::Stream, width: u32, height: u32) -> Option<image::GrayImage> {
    let number = |key: &[u8]| mask.dict.get(key).ok()?.as_i64().ok();
    let (w, h) = (number(b"Width")? as u32, number(b"Height")? as u32);
    if w == 0 || h == 0 || number(b"BitsPerComponent") != Some(8) || u64::from(w) * u64::from(h) > 4 * u64::from(width) * u64::from(height) + 1_000_000 {
        return None;
    }
    let mask = if mask.filters().is_ok_and(|f| f == [b"DCTDecode"]) {
        image::load_from_memory_with_format(&mask.content, image::ImageFormat::Jpeg).ok()?.to_luma8()
    } else {
        let mut raw = mask.get_plain_content_with_limit((w as usize + 1) * h as usize * 2 + (1 << 20)).ok()?;
        raw.truncate(w as usize * h as usize);
        image::GrayImage::from_raw(w, h, raw)?
    };
    // Mặt nạ đặc hoàn toàn thì khỏi pha.
    (mask.width() == w && mask.pixels().any(|p| p[0] < 250)).then_some(mask)
}

/// Số kênh màu, và bảng màu nếu ảnh dùng bảng.
fn color_space(document: &Document, space: &Object) -> Option<(usize, Option<Vec<[u8; 3]>>)> {
    match space {
        Object::Name(name) => match name.as_slice() {
            b"DeviceGray" | b"CalGray" | b"G" => Some((1, None)),
            b"DeviceRGB" | b"CalRGB" | b"RGB" => Some((3, None)),
            b"DeviceCMYK" | b"CMYK" => Some((4, None)),
            _ => None,
        },
        Object::Array(items) => {
            let get = |index: usize| items.get(index).and_then(|i| document.dereference(i).ok()).map(|(_, o)| o);
            match get(0)?.as_name().ok()? {
                b"ICCBased" => {
                    let count = get(1)?.as_stream().ok()?.dict.get(b"N").ok()?.as_i64().ok()?;
                    matches!(count, 1 | 3 | 4).then_some((count as usize, None))
                }
                b"CalGray" => Some((1, None)),
                b"CalRGB" => Some((3, None)),
                b"Indexed" | b"I" => {
                    // Bảng màu không được dựa trên bảng màu khác; file hỏng có thể trỏ vòng về chính nó.
                    let base = get(1)?;
                    if base.as_array().is_ok_and(|b| b.first().and_then(|n| document.dereference(n).ok()).is_some_and(|(_, n)| n.as_name().is_ok_and(|n| matches!(n, b"Indexed" | b"I")))) {
                        return None;
                    }
                    let (channels, None) = color_space(document, base)? else { return None };
                    let table = match get(3)? {
                        Object::String(data, _) => data.clone(),
                        Object::Stream(stream) => stream.get_plain_content_with_limit(1 << 20).ok()?,
                        _ => return None,
                    };
                    let palette = table.chunks_exact(channels).map(|c| match *c {
                        [gray] => [gray; 3],
                        [r, g, b] => [r, g, b],
                        [c, m, y, k] => from_cmyk([c, m, y, k]),
                        _ => [0; 3],
                    });
                    Some((1, Some(palette.collect())))
                }
                _ => None,
            }
        }
        _ => None,
    }
}

fn from_cmyk([c, m, y, k]: [u8; 4]) -> [u8; 3] {
    [c, m, y].map(|v| ((255 - u32::from(v)) * (255 - u32::from(k)) / 255) as u8)
}

#[cfg(test)]
mod tests;
