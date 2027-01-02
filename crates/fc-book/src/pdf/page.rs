//! Chạy các lệnh vẽ của một trang để lấy từng chữ, từng ảnh cùng vị trí của chúng.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::rc::Rc;

use lopdf::{Dictionary, Document, Object, ObjectId};

use super::content::Operations;
use super::font::Font;
use crate::blocks::Look;

/// Toạ độ tính từ góc trên bên trái trang, đơn vị point, `y` là chân chữ.
#[derive(Clone, Debug)]
pub struct Glyph {
    pub x0: f32,
    pub x1: f32,
    pub y: f32,
    pub size: f32,
    pub text: String,
    pub look: Look,
    /// Liên kết thứ mấy của trang.
    pub link: Option<usize>,
}

#[derive(Clone, Debug)]
pub struct Picture {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
    pub object: ObjectId,
}

#[derive(Default)]
pub struct Page {
    pub width: f32,
    pub height: f32,
    pub glyphs: Vec<Glyph>,
    pub pictures: Vec<Picture>,
    /// Chữ đọc từ ảnh quét.
    pub rough: bool,
}

type Matrix = [f32; 6];

const IDENTITY: Matrix = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

/// `a` rồi đến `b`.
fn multiply(a: Matrix, b: Matrix) -> Matrix {
    [
        a[0] * b[0] + a[1] * b[2],
        a[0] * b[1] + a[1] * b[3],
        a[2] * b[0] + a[3] * b[2],
        a[2] * b[1] + a[3] * b[3],
        a[4] * b[0] + a[5] * b[2] + b[4],
        a[4] * b[1] + a[5] * b[3] + b[5],
    ]
}

fn apply(m: Matrix, x: f32, y: f32) -> (f32, f32) {
    (m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5])
}

#[derive(Clone)]
struct State {
    matrix: Matrix,
    font: Option<Rc<Font>>,
    size: f32,
    spacing: f32,
    word_spacing: f32,
    stretch: f32,
    leading: f32,
    rise: f32,
    hidden: bool,
}

/// Chữ trước khi biết hướng chính của trang.
struct Raw {
    start: (f32, f32),
    end: (f32, f32),
    size: f32,
    text: String,
    look: Look,
    hidden: bool,
}

pub struct Reader<'a> {
    document: &'a Document,
    /// Theo địa chỉ của đối tượng phông, để phông khai ngay trong trang cũng chỉ đọc một lần.
    fonts: HashMap<*const Object, Rc<Font>>,
    /// Số mã mà các phông còn được khai.
    codes: usize,
    raw: Vec<Raw>,
    pictures: Vec<Picture>,
    /// Những khối đang vẽ: khối gọi lại chính nó thì bỏ qua.
    active: Vec<ObjectId>,
    /// Số byte lệnh vẽ còn được chạy trong trang này và trong cả tài liệu: mười khối, khối nào cũng gọi khối sau mười
    /// lần, là đủ để chạy không bao giờ xong.
    room: usize,
    total: usize,
}

const LARGEST_PAGE: usize = 64 << 20;
const MOST_COMMANDS: usize = 2 << 30;
/// Trang dày đặc nhất cũng chỉ vài vạn chữ.
const MOST_GLYPHS: usize = 1_000_000;

impl<'a> Reader<'a> {
    pub fn new(document: &'a Document) -> Reader<'a> {
        Reader { document, fonts: HashMap::new(), codes: 8_000_000, raw: Vec::new(), pictures: Vec::new(), active: Vec::new(), room: 0, total: MOST_COMMANDS }
    }

    fn inherited(&self, page: &'a Dictionary, key: &[u8]) -> Option<&'a Object> {
        let mut current = page;
        for _ in 0..40 {
            if let Ok(value) = current.get_deref(key, self.document) {
                return Some(value);
            }
            current = current.get_deref(b"Parent", self.document).ok()?.as_dict().ok()?;
        }
        None
    }

    fn numbers(&self, object: Option<&Object>) -> Vec<f32> {
        let items = object.and_then(|o| o.as_array().ok());
        items.into_iter().flatten().filter_map(|n| self.document.dereference(n).ok()?.1.as_float().ok()).collect()
    }

    /// Phép đổi từ toạ độ PDF sang toạ độ trang (gốc ở góc trên bên trái, đã xoay), cùng khổ trang.
    pub fn frame(&self, id: ObjectId) -> Option<(Matrix, f32, f32)> {
        let page = self.document.get_dictionary(id).ok()?;
        let frame = [b"CropBox".as_slice(), b"MediaBox"].iter().map(|k| self.numbers(self.inherited(page, k))).find(|n| n.len() == 4).unwrap_or(vec![0.0, 0.0, 612.0, 792.0]);
        let (x0, y0) = (frame[0].min(frame[2]), frame[1].min(frame[3]));
        let (width, height) = ((frame[2] - frame[0]).abs(), (frame[3] - frame[1]).abs());
        let turn = self.inherited(page, b"Rotate").and_then(|r| r.as_i64().ok()).unwrap_or(0).rem_euclid(360);
        let flat = [1.0, 0.0, 0.0, 1.0, -x0, -y0];
        Some(match turn {
            90 => (multiply(flat, [0.0, 1.0, 1.0, 0.0, 0.0, 0.0]), height, width),
            180 => (multiply(flat, [-1.0, 0.0, 0.0, 1.0, width, 0.0]), width, height),
            270 => (multiply(flat, [0.0, -1.0, -1.0, 0.0, height, width]), height, width),
            _ => (multiply(flat, [1.0, 0.0, 0.0, -1.0, 0.0, height]), width, height),
        })
    }

    /// `links` là khung của từng liên kết, theo toạ độ trang.
    pub fn read(&mut self, id: ObjectId, links: &[[f32; 4]]) -> Page {
        let Some((matrix, width, height)) = self.frame(id) else { return Page::default() };
        self.raw.clear();
        self.pictures.clear();
        self.room = LARGEST_PAGE;
        let mut content: Vec<u8> = Vec::new();
        for part in self.document.get_page_contents(id) {
            let Some(stream) = self.document.get_object(part).ok().and_then(|o| o.as_stream().ok()) else { continue };
            let Ok(part) = stream.get_plain_content_with_limit(LARGEST_PAGE.saturating_sub(content.len())) else { continue };
            content.extend(part);
            content.push(b'\n');
        }
        let resources = self.document.get_dictionary(id).ok().and_then(|p| self.inherited(p, b"Resources")).and_then(|r| r.as_dict().ok());
        let state = State { matrix, font: None, size: 0.0, spacing: 0.0, word_spacing: 0.0, stretch: 1.0, leading: 0.0, rise: 0.0, hidden: false };
        self.run(&content, resources, state, 0);

        let mut page = Page { width, height, glyphs: Vec::new(), pictures: std::mem::take(&mut self.pictures), rough: false };
        // Chữ ẩn là kết quả nhận dạng của bản quét; nếu trang đã có chữ thật thì chữ ẩn chỉ là bản lặp.
        let count = |hidden: bool| self.raw.iter().filter(|r| r.hidden == hidden && !r.text.trim().is_empty()).count();
        let drop_hidden = count(false) >= count(true);
        let direction = |r: &Raw| {
            let (dx, dy) = (r.end.0 - r.start.0, r.end.1 - r.start.1);
            if dx.abs() >= dy.abs() * 6.0 {
                if dx >= 0.0 { Some(0) } else { Some(2) }
            } else if dy.abs() >= dx.abs() * 6.0 {
                if dy > 0.0 { Some(1) } else { Some(3) }
            } else {
                None
            }
        };
        let mut votes = [0usize; 4];
        for raw in &self.raw {
            if let Some(d) = direction(raw).filter(|_| !raw.text.trim().is_empty()) {
                votes[d] += 1;
            }
        }
        // Chữ chạy theo hướng khác hướng chính là chữ chìm hoặc nhãn bên lề.
        let main = (0..4).max_by_key(|d| (votes[*d], 4 - d)).unwrap_or(0);
        let turn = |(x, y): (f32, f32)| match main {
            1 => (y, width - x),
            2 => (width - x, height - y),
            3 => (height - y, x),
            _ => (x, y),
        };
        if main % 2 == 1 {
            (page.width, page.height) = (height, width);
        }
        for picture in &mut page.pictures {
            let (a, b) = (turn((picture.x0, picture.y0)), turn((picture.x1, picture.y1)));
            (picture.x0, picture.x1, picture.y0, picture.y1) = (a.0.min(b.0), a.0.max(b.0), a.1.min(b.1), a.1.max(b.1));
        }
        let mut seen: HashMap<(i32, i32), Vec<(f32, f32, String)>> = HashMap::new();
        for raw in self.raw.drain(..) {
            if raw.hidden && drop_hidden || raw.size < 1.0 || !raw.size.is_finite() || direction(&raw).is_some_and(|d| d != main) || direction(&raw).is_none() {
                continue;
            }
            let ((x0, y), (x1, _)) = (turn(raw.start), turn(raw.end));
            if x1 < -5.0 || x0 > page.width + 5.0 || y < -5.0 || y > page.height + raw.size {
                continue;
            }
            let link = links.iter().position(|l| {
                let (a, b) = (turn((l[0], l[1])), turn((l[2], l[3])));
                let (x, y) = ((x0 + x1) / 2.0, y - raw.size * 0.3);
                (a.0.min(b.0)..=a.0.max(b.0)).contains(&x) && (a.1.min(b.1)..=a.1.max(b.1)).contains(&y)
            });
            if !raw.text.trim().is_empty() {
                // Chữ đậm giả: cùng một chữ được in hai lần, lệch nhau một chút.
                let cell = ((x0 / 2.0) as i32, (y / 2.0) as i32);
                let near = raw.size * 0.12;
                let doubled = (-1..=1).flat_map(|dx| (-1..=1).map(move |dy| (cell.0 + dx, cell.1 + dy))).filter_map(|c| seen.get(&c)).flatten().any(|(x, v, t)| (x - x0).abs() < near && (v - y).abs() < near && *t == raw.text);
                if doubled {
                    continue;
                }
                seen.entry(cell).or_default().push((x0, y, raw.text.clone()));
            }
            page.glyphs.push(Glyph { x0, x1: x1.max(x0), y, size: raw.size, text: raw.text, look: raw.look, link });
        }
        // Chữ do máy nhận dạng từ ảnh quét: chân dòng và cỡ chữ dao động từng từ một.
        page.rough = !drop_hidden;
        if page.rough {
            let mut sizes: Vec<f32> = page.glyphs.iter().map(|g| g.size).collect();
            sizes.sort_by(f32::total_cmp);
            let usual = sizes.get(sizes.len() / 2).copied().unwrap_or_default();
            page.glyphs.iter_mut().filter(|g| (g.size / usual - 1.0).abs() < 0.35).for_each(|g| g.size = usual);
        }
        page
    }

    fn font(&mut self, resources: Option<&Dictionary>, name: &[u8]) -> Option<Rc<Font>> {
        let fonts = resources?.get_deref(b"Font", self.document).ok()?.as_dict().ok()?;
        let entry = fonts.get(name).ok()?;
        let (_, object) = self.document.dereference(entry).ok()?;
        if let Some(known) = self.fonts.get(&std::ptr::from_ref(object)) {
            return Some(known.clone());
        }
        let font = Rc::new(Font::new(self.document, object.as_dict().ok()?, &mut self.codes));
        self.fonts.insert(object, font.clone());
        Some(font)
    }

    fn run(&mut self, content: &[u8], resources: Option<&Dictionary>, initial: State, depth: usize) {
        if content.len() > self.room.min(self.total) {
            return;
        }
        self.room -= content.len();
        self.total -= content.len();
        let mut state = initial;
        let mut stack: Vec<State> = Vec::new();
        let (mut text, mut line) = (IDENTITY, IDENTITY);
        // Vùng đánh dấu đang mở: bỏ qua (đầu trang, chân trang), hoặc thay bằng chữ ghi sẵn.
        let mut marks: Vec<Mark> = Vec::new();
        for (operator, operands) in Operations::new(content) {
            let number = |index: usize| operands.get(index).and_then(|o| o.as_float().ok()).unwrap_or(0.0);
            match operator {
                b"q" if stack.len() < 500 => stack.push(state.clone()),
                b"Q" => state = stack.pop().unwrap_or(state),
                b"cm" => state.matrix = multiply([number(0), number(1), number(2), number(3), number(4), number(5)], state.matrix),
                b"BT" => (text, line) = (IDENTITY, IDENTITY),
                b"Tf" => {
                    state.font = operands.first().and_then(|n| n.as_name().ok()).and_then(|n| self.font(resources, n));
                    state.size = number(1);
                }
                b"Tc" => state.spacing = number(0),
                b"Tw" => state.word_spacing = number(0),
                b"Tz" => state.stretch = number(0) / 100.0,
                b"TL" => state.leading = number(0),
                b"Ts" => state.rise = number(0),
                b"Tr" => state.hidden = matches!(number(0) as i32, 3 | 7),
                b"Td" | b"TD" | b"T*" | b"'" | b"\"" => {
                    let (x, y) = match operator {
                        b"Td" | b"TD" => (number(0), number(1)),
                        _ => (0.0, -state.leading),
                    };
                    if operator == b"TD" {
                        state.leading = -y;
                    }
                    if operator == b"\"" {
                        (state.word_spacing, state.spacing) = (number(0), number(1));
                    }
                    line = multiply([1.0, 0.0, 0.0, 1.0, x, y], line);
                    text = line;
                    if matches!(operator, b"'" | b"\"") {
                        if let Some(string) = operands.last().and_then(|s| s.as_str().ok()) {
                            self.show(string, &state, &mut text, &mut marks);
                        }
                    }
                }
                b"Tm" => {
                    line = [number(0), number(1), number(2), number(3), number(4), number(5)];
                    text = line;
                }
                b"Tj" => {
                    if let Some(string) = operands.first().and_then(|s| s.as_str().ok()) {
                        self.show(string, &state, &mut text, &mut marks);
                    }
                }
                b"TJ" => {
                    for item in operands.first().and_then(|a| a.as_array().ok()).into_iter().flatten() {
                        match item.as_str() {
                            Ok(string) => self.show(string, &state, &mut text, &mut marks),
                            Err(_) => {
                                let move_by = -item.as_float().unwrap_or(0.0) / 1000.0 * state.size * state.stretch;
                                text = multiply([1.0, 0.0, 0.0, 1.0, move_by, 0.0], text);
                            }
                        }
                    }
                }
                b"BMC" | b"BDC" => {
                    let tag = operands.first().and_then(|t| t.as_name().ok()).unwrap_or_default();
                    let property = operands.get(1).and_then(|p| match p {
                        Object::Name(name) => resources?.get_deref(b"Properties", self.document).ok()?.as_dict().ok()?.get_deref(name, self.document).ok()?.as_dict().ok(),
                        other => other.as_dict().ok(),
                    });
                    let written = property.and_then(|p| p.get_deref(b"ActualText", self.document).ok()).and_then(|t| lopdf::decode_text_string(t).ok());
                    marks.push(if tag == b"Artifact" {
                        Mark::Skip
                    } else if let Some(written) = written {
                        Mark::Written(Some(written))
                    } else {
                        Mark::Plain
                    });
                }
                b"EMC" => drop(marks.pop()),
                b"Do" => {
                    let Some(name) = operands.first().and_then(|n| n.as_name().ok()) else { continue };
                    let objects = resources.and_then(|r| r.get_deref(b"XObject", self.document).ok()?.as_dict().ok());
                    let Some((id, Ok(stream))) = objects.and_then(|o| o.get(name).ok()).and_then(|o| self.document.dereference(o).ok()).map(|(id, o)| (id, o.as_stream())) else { continue };
                    match stream.dict.get(b"Subtype").and_then(Object::as_name) {
                        Ok(b"Image") => {
                            let corners = [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)].map(|(x, y)| apply(state.matrix, x, y));
                            let low = |v: fn(&(f32, f32)) -> f32| corners.iter().map(v).fold(f32::MAX, f32::min);
                            let high = |v: fn(&(f32, f32)) -> f32| corners.iter().map(v).fold(f32::MIN, f32::max);
                            if let Some(object) = id.filter(|_| !marks.iter().any(|m| matches!(m, Mark::Skip))) {
                                self.pictures.push(Picture { x0: low(|c| c.0), y0: low(|c| c.1), x1: high(|c| c.0), y1: high(|c| c.1), object });
                            }
                        }
                        Ok(b"Form") if depth < 12 && id.is_none_or(|id| !self.active.contains(&id)) => {
                            // Mỗi lần gọi tốn ít nhất chừng này, kể cả khối rỗng.
                            self.room = self.room.saturating_sub(100);
                            let Ok(content) = stream.get_plain_content_with_limit(self.room) else { continue };
                            let matrix = self.numbers(stream.dict.get_deref(b"Matrix", self.document).ok());
                            let mut inner = state.clone();
                            if let Ok(matrix) = Matrix::try_from(matrix) {
                                inner.matrix = multiply(matrix, inner.matrix);
                            }
                            let own = stream.dict.get_deref(b"Resources", self.document).ok().and_then(|r| r.as_dict().ok());
                            self.active.extend(id);
                            self.run(&content, own.or(resources), inner, depth + 1);
                            if id.is_some() {
                                self.active.pop();
                            }
                        }
                        _ => {}
                    }
                }
                _ => {}
            }
        }
    }

    fn show(&mut self, bytes: &[u8], state: &State, text: &mut Matrix, marks: &mut [Mark]) {
        let Some(font) = &state.font else { return };
        let skipped = marks.iter().any(|m| matches!(m, Mark::Skip));
        for character in font.characters(bytes) {
            let whole = multiply(*text, state.matrix);
            let width = character.width * state.size;
            let advance = (width + state.spacing + if character.is_space { state.word_spacing } else { 0.0 }) * state.stretch;
            // Giãn chữ tính vào chữ, để "C H Ư Ơ N G" không bị hiểu là sáu từ.
            let end = (width + state.spacing.max(0.0)) * state.stretch;
            let mut written = character.text;
            if let Some(Mark::Written(replacement)) = marks.iter_mut().find(|m| matches!(m, Mark::Written(_))) {
                written = replacement.take().unwrap_or_default();
            }
            if !skipped && !written.is_empty() && self.raw.len() < MOST_GLYPHS {
                let size = state.size.abs() * font.scale * whole[2].hypot(whole[3]);
                self.raw.push(Raw { start: apply(whole, 0.0, state.rise), end: apply(whole, end.max(0.01), state.rise), size, text: written, look: font.look, hidden: state.hidden });
            }
            *text = multiply([1.0, 0.0, 0.0, 1.0, advance, 0.0], *text);
        }
    }
}

enum Mark {
    Plain,
    Skip,
    Written(Option<String>),
}

/// Nơi một liên kết hoặc một mục trong mục lục trỏ tới: trang thứ mấy, cách đầu trang bao nhiêu.
pub struct Targets<'a> {
    document: &'a Document,
    pages: HashMap<ObjectId, usize>,
    names: BTreeMap<Vec<u8>, &'a Object>,
}

impl<'a> Targets<'a> {
    pub fn new(document: &'a Document, pages: &[ObjectId]) -> Targets<'a> {
        let mut names = BTreeMap::new();
        if let Ok(catalog) = document.catalog() {
            if let Some(old) = catalog.get_deref(b"Dests", document).ok().and_then(|d| d.as_dict().ok()) {
                names.extend(old.iter().map(|(k, v)| (k.clone(), v)));
            }
            if let Some(tree) = catalog.get_deref(b"Names", document).ok().and_then(|n| n.as_dict().ok()?.get_deref(b"Dests", document).ok()?.as_dict().ok()) {
                collect_names(document, tree, &mut names, &mut HashSet::new(), 0);
            }
        }
        Targets { document, pages: pages.iter().enumerate().map(|(i, p)| (*p, i)).collect(), names }
    }

    pub fn resolve(&self, object: &Object, reader: &Reader) -> Option<(usize, f32)> {
        let mut object = self.document.dereference(object).ok()?.1;
        for _ in 0..4 {
            object = match object {
                Object::Name(name) | Object::String(name, _) => self.document.dereference(self.names.get(name)?).ok()?.1,
                Object::Dictionary(dictionary) => dictionary.get_deref(b"D", self.document).ok()?,
                _ => break,
            };
        }
        let parts = object.as_array().ok()?;
        let page = match parts.first()? {
            Object::Reference(id) => *id,
            // Vài phần mềm ghi thẳng số trang.
            other => {
                let index = other.as_i64().ok()? as usize;
                *self.pages.iter().find(|(_, i)| **i == index)?.0
            }
        };
        let index = *self.pages.get(&page)?;
        let top = match parts.get(1).and_then(|k| k.as_name().ok()) {
            Some(b"XYZ") => parts.get(3),
            Some(b"FitH" | b"FitBH") => parts.get(2),
            _ => None,
        };
        let y = top.and_then(|t| t.as_float().ok()).and_then(|t| Some(apply(reader.frame(page)?.0, 0.0, t).1)).unwrap_or(0.0);
        Some((index, y))
    }
}

fn collect_names<'a>(document: &'a Document, node: &'a Dictionary, names: &mut BTreeMap<Vec<u8>, &'a Object>, seen: &mut HashSet<*const Dictionary>, depth: usize) {
    // Nút trỏ vòng hoặc được nhiều nút cùng trỏ tới chỉ đọc một lần.
    if depth > 20 || !seen.insert(node) {
        return;
    }
    if let Some(items) = node.get_deref(b"Names", document).ok().and_then(|n| n.as_array().ok()) {
        names.extend(items.chunks_exact(2).filter_map(|p| Some((document.dereference(&p[0]).ok()?.1.as_str().ok()?.to_vec(), &p[1]))));
    }
    for kid in node.get_deref(b"Kids", document).ok().and_then(|k| k.as_array().ok()).into_iter().flatten() {
        if let Some(kid) = document.dereference(kid).ok().and_then(|(_, k)| k.as_dict().ok()) {
            collect_names(document, kid, names, seen, depth + 1);
        }
    }
}

pub enum Link {
    Outside(String),
    Inside(usize, f32),
}

/// Liên kết của trang: khung và nơi đến.
pub fn links(document: &Document, page: ObjectId, targets: &Targets, reader: &Reader) -> Vec<([f32; 4], Link)> {
    let Some((matrix, ..)) = reader.frame(page) else { return Vec::new() };
    let annotations = document.get_dictionary(page).ok().and_then(|p| p.get_deref(b"Annots", document).ok()?.as_array().ok());
    let mut links = Vec::new();
    for annotation in annotations.into_iter().flatten() {
        let Some(annotation) = document.dereference(annotation).ok().and_then(|(_, a)| a.as_dict().ok()) else { continue };
        let rect = reader.numbers(annotation.get_deref(b"Rect", document).ok());
        if annotation.get(b"Subtype").and_then(Object::as_name).unwrap_or_default() != b"Link" || rect.len() != 4 {
            continue;
        }
        let action = annotation.get_deref(b"A", document).ok().and_then(|a| a.as_dict().ok());
        let link = match action.map(|a| (a, a.get(b"S").and_then(Object::as_name).unwrap_or_default())) {
            Some((action, b"URI")) => action.get_deref(b"URI", document).ok().and_then(|u| u.as_str().ok()).map(|u| Link::Outside(String::from_utf8_lossy(u).into_owned())),
            Some((action, b"GoTo")) => action.get(b"D").ok().and_then(|d| targets.resolve(d, reader)).map(|(p, y)| Link::Inside(p, y)),
            _ => annotation.get(b"Dest").ok().and_then(|d| targets.resolve(d, reader)).map(|(p, y)| Link::Inside(p, y)),
        };
        if let Some(link) = link {
            let (a, b) = (apply(matrix, rect[0], rect[1]), apply(matrix, rect[2], rect[3]));
            links.push(([a.0.min(b.0), a.1.min(b.1), a.0.max(b.0), a.1.max(b.1)], link));
        }
    }
    links
}
