//! Cây HTML quy về danh sách đoạn văn phẳng, cho những định dạng không hiểu CSS: MOBI đời cũ, FB2, Word và văn bản thuần.

pub use crate::css::Align;
use crate::css::{Sheet, Style, Tag};
use crate::markup::{Element, Node};
use crate::model::{Book, Chapter, parse_resource, unwrap_picture};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Look {
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    pub small_caps: bool,
    pub monospace: bool,
    /// 1 là chỉ số trên, -1 là chỉ số dưới.
    pub shift: i8,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Piece {
    Text { text: String, look: Look, link: Option<String> },
    Image { resource: usize, alt: String },
    Break,
    /// Điểm neo cho liên kết.
    Anchor(String),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    Paragraph,
    Heading(u8),
    /// Độ sâu (từ 0) và ký hiệu đầu dòng.
    Item { depth: usize, marker: Marker },
    Preformatted,
    Rule,
    Table(Vec<Vec<Cell>>),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Marker {
    Bullet,
    Number(i32),
    /// Đoạn thứ hai trở đi của cùng một mục.
    None,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Cell {
    pub blocks: Vec<Block>,
    pub header: bool,
    pub columns: usize,
    pub rows: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Block {
    pub kind: Kind,
    pub pieces: Vec<Piece>,
    pub align: Option<Align>,
    pub indent: Option<f32>,
    /// Khoảng trống phía trên, đơn vị em.
    pub space: Option<f32>,
    /// Số lần nằm trong `<blockquote>`.
    pub quote: usize,
    pub page_break: bool,
}

impl Block {
    fn new(kind: Kind) -> Block {
        Block { kind, pieces: Vec::new(), align: None, indent: None, space: None, quote: 0, page_break: false }
    }

    pub fn text(&self) -> String {
        self.pieces
            .iter()
            .map(|p| match p {
                Piece::Text { text, .. } => text.as_str(),
                Piece::Break => "\n",
                _ => "",
            })
            .collect()
    }

    fn is_empty(&self) -> bool {
        self.pieces.iter().all(|p| match p {
            Piece::Text { text, .. } => text.trim().is_empty(),
            Piece::Break => true,
            _ => false,
        })
    }
}

#[derive(Clone, Default)]
struct State {
    look: Look,
    link: Option<String>,
    align: Option<Align>,
    indent: Option<f32>,
    preformatted: bool,
    quote: usize,
    /// Danh sách đang mở: có đánh số không, số kế tiếp.
    lists: usize,
}

struct Walker<'a> {
    sheet: &'a Sheet,
    ancestors: Vec<Tag>,
    blocks: Vec<Block>,
    current: Option<Block>,
    /// Neo gặp giữa hai đoạn, chờ đoạn kế tiếp.
    waiting: Vec<String>,
    page_break: bool,
    /// Mục danh sách chưa có đoạn nào.
    marker: Option<(usize, Marker)>,
    space: Option<f32>,
}

pub fn blocks(book: &Book, chapter: &Chapter) -> Vec<Block> {
    let sheet = Sheet::parse(&book.css_of(chapter));
    let mut walker = Walker { sheet: &sheet, ancestors: Vec::new(), blocks: Vec::new(), current: None, waiting: Vec::new(), page_break: false, marker: None, space: None };
    walker.element(&chapter.body, &State::default());
    walker.flush();
    if !walker.waiting.is_empty() {
        let mut last = Block::new(Kind::Paragraph);
        last.pieces = std::mem::take(&mut walker.waiting).into_iter().map(Piece::Anchor).collect();
        walker.blocks.push(last);
    }
    walker.blocks
}

const BLOCKS: &[&str] = &[
    "address", "article", "aside", "blockquote", "body", "caption", "center", "dd", "div", "dl", "dt", "figcaption", "figure", "footer", "h1", "h2", "h3", "h4", "h5", "h6", "header", "li",
    "main", "nav", "ol", "p", "pre", "section", "ul",
];

impl Walker<'_> {
    fn flush(&mut self) {
        let Some(mut block) = self.current.take() else { return };
        if block.is_empty() {
            // Đoạn rỗng: giữ lại neo của nó cho đoạn sau.
            self.waiting.extend(block.pieces.into_iter().filter_map(|p| if let Piece::Anchor(a) = p { Some(a) } else { None }));
            self.page_break |= block.page_break;
            return;
        }
        if block.kind != Kind::Preformatted {
            tidy(&mut block.pieces);
        }
        self.blocks.push(block);
    }

    /// Đoạn đang dở, mở đoạn mới nếu chưa có.
    fn open(&mut self, state: &State) -> &mut Block {
        if self.current.is_none() {
            let kind = match self.marker.take() {
                Some((depth, marker)) => {
                    self.marker = Some((depth, Marker::None));
                    Kind::Item { depth, marker }
                }
                None if state.preformatted => Kind::Preformatted,
                None => Kind::Paragraph,
            };
            let mut block = Block::new(kind);
            block.align = state.align;
            block.indent = state.indent;
            block.quote = state.quote;
            block.space = self.space.take();
            block.page_break = std::mem::take(&mut self.page_break);
            block.pieces = std::mem::take(&mut self.waiting).into_iter().map(Piece::Anchor).collect();
            self.current = Some(block);
        }
        self.current.as_mut().expect("vừa mở")
    }

    fn nodes(&mut self, nodes: &[Node], state: &State) {
        for node in nodes {
            match node {
                Node::Text(text) => self.text(text, state),
                Node::Element(element) => self.element(element, state),
            }
        }
    }

    fn text(&mut self, text: &str, state: &State) {
        if state.preformatted {
            let text = text.replace("\r\n", "\n");
            for (index, line) in text.split('\n').enumerate() {
                if index > 0 {
                    self.open(state).pieces.push(Piece::Break);
                }
                if !line.is_empty() {
                    self.push(line.to_owned(), state);
                }
            }
            return;
        }
        if self.current.is_none() && text.trim().is_empty() {
            return;
        }
        let mut squeezed = String::with_capacity(text.len());
        for c in text.chars() {
            // Dấu cách không ngắt (U+00A0) là nội dung, không phải khoảng trắng thừa.
            if c.is_whitespace() && c != '\u{a0}' && c != '\u{3000}' {
                if !squeezed.ends_with(' ') {
                    squeezed.push(' ');
                }
            } else if c != '\u{ad}' {
                squeezed.push(c);
            }
        }
        if !squeezed.is_empty() {
            self.push(squeezed, state);
        }
    }

    fn push(&mut self, text: String, state: &State) {
        let (look, link) = (state.look, state.link.clone());
        let pieces = &mut self.open(state).pieces;
        if let Some(Piece::Text { text: last, look: l, link: k }) = pieces.last_mut() {
            if *l == look && *k == link {
                last.push_str(&text);
                return;
            }
        }
        pieces.push(Piece::Text { text, look, link });
    }

    fn anchor(&mut self, element: &Element) {
        if let Some(id) = element.get("id") {
            match &mut self.current {
                Some(block) => block.pieces.push(Piece::Anchor(id.to_owned())),
                None => self.waiting.push(id.to_owned()),
            }
        }
    }

    fn element(&mut self, element: &Element, outer: &State) {
        let tag = Tag::of(element);
        let mut style = self.sheet.style(&tag, &self.ancestors, element.get("style"));
        if style.hidden == Some(true) {
            return;
        }
        let name = element.name.as_str();
        let mut state = outer.clone();
        let picture = if name == "img" { element.get("src").and_then(parse_resource) } else { unwrap_picture(element).and_then(parse_resource) };
        if let Some(resource) = picture {
            self.anchor(element);
            let alt = element.get("alt").unwrap_or_default().trim().to_owned();
            self.open(&state).pieces.push(Piece::Image { resource, alt });
            return;
        }
        match name {
            "svg" | "math" => {
                // Hình vẽ và công thức: chỉ giữ được chữ bên trong.
                let text = crate::markup::squeeze(&element.content());
                if !text.is_empty() {
                    self.push(text, &state);
                }
                return;
            }
            "br" => {
                self.open(&state).pieces.push(Piece::Break);
                return;
            }
            "hr" => {
                self.flush();
                self.anchor(element);
                let mut rule = Block::new(Kind::Rule);
                rule.pieces = std::mem::take(&mut self.waiting).into_iter().map(Piece::Anchor).collect();
                rule.page_break = std::mem::take(&mut self.page_break) || style.break_before == Some(true);
                self.blocks.push(rule);
                return;
            }
            // Phiên âm trên đầu chữ Nhật: để trong ngoặc đơn.
            "rp" => return,
            "rt" => {
                self.push("(".into(), &state);
                self.nodes(&element.children, &state);
                self.push(")".into(), &state);
                return;
            }
            "table" => {
                self.table(element, tag, &state);
                return;
            }
            _ => {}
        }

        defaults(name, element, &mut style);
        let look = &mut state.look;
        look.bold = style.bold.unwrap_or(look.bold);
        look.italic = style.italic.unwrap_or(look.italic);
        look.underline = style.underline.map_or(look.underline, |u| u && name != "a");
        look.strike = style.strike.unwrap_or(look.strike);
        look.small_caps = style.small_caps.unwrap_or(look.small_caps);
        look.monospace = style.monospace.unwrap_or(look.monospace);
        state.preformatted = style.preformatted.unwrap_or(state.preformatted);

        let is_block = BLOCKS.contains(&name);
        if !is_block {
            state.look.shift = style.shift.unwrap_or(state.look.shift);
            self.anchor(element);
            if name == "a" {
                state.link = element.get("href").map(str::to_owned).or(state.link);
            }
            self.ancestors.push(tag);
            if name == "q" {
                self.push("“".into(), &state);
            }
            self.nodes(&element.children, &state);
            if name == "q" {
                self.push("”".into(), &state);
            }
            self.ancestors.pop();
            return;
        }

        self.flush();
        self.anchor(element);
        state.align = style.align.or(state.align);
        state.indent = style.indent.or(state.indent);
        self.page_break |= style.break_before == Some(true);
        self.space = style.margin_top.filter(|_| !matches!(name, "body" | "section" | "article")).or(self.space);
        let outer_marker = self.marker.clone();
        match name {
            "blockquote" => state.quote += 1,
            "dd" => state.quote += 1,
            "ul" | "ol" => state.lists += 1,
            _ => {}
        }
        self.ancestors.push(tag);
        if name == "ul" || name == "ol" {
            let mut number: i32 = element.get("start").and_then(|s| s.trim().parse().ok()).unwrap_or(1);
            for child in &element.children {
                match child {
                    Node::Element(item) if item.name == "li" => {
                        number = item.get("value").and_then(|v| v.trim().parse().ok()).unwrap_or(number);
                        let marker = if name == "ol" { Marker::Number(number) } else { Marker::Bullet };
                        number = number.saturating_add(1);
                        self.flush();
                        self.marker = Some((state.lists - 1, marker));
                        self.element(item, &state);
                        self.flush();
                        self.marker = None;
                    }
                    Node::Element(other) => self.element(other, &state),
                    Node::Text(text) => self.text(text, &state),
                }
            }
        } else if let Some(level) = name.strip_prefix('h').and_then(|l| l.parse::<u8>().ok()) {
            // Tiêu đề vốn đã đậm: chữ đậm trong đó không cần ghi lại.
            state.look.bold = false;
            state.indent = None;
            self.open(&state).kind = Kind::Heading(level);
            self.nodes(&element.children, &state);
            // Khung con trong tiêu đề có thể đã cắt đoạn ra; những mảnh sau vẫn là tiêu đề.
            if let Some(block) = self.current.as_mut().filter(|b| b.kind == Kind::Paragraph) {
                block.kind = Kind::Heading(level);
            }
        } else {
            self.nodes(&element.children, &state);
        }
        self.flush();
        self.ancestors.pop();
        if name != "li" {
            self.marker = outer_marker.map(|(depth, marker)| (depth, if self.blocks.is_empty() { marker } else { self.marker.as_ref().map_or(marker, |m| m.1.clone()) }));
        }
        self.page_break |= style.break_after == Some(true);
    }

    fn table(&mut self, element: &Element, tag: Tag, state: &State) {
        self.flush();
        self.anchor(element);
        self.ancestors.push(tag);
        let mut rows = Vec::new();
        self.rows(element, state, &mut rows);
        self.ancestors.pop();
        if rows.is_empty() {
            return;
        }
        // Bảng một cột chỉ để dàn trang: trải ra thành đoạn văn thường.
        if rows.iter().all(|r: &Vec<Cell>| r.len() == 1) {
            self.blocks.extend(rows.into_iter().flatten().flat_map(|c| c.blocks));
            return;
        }
        let mut table = Block::new(Kind::Table(rows));
        table.pieces = std::mem::take(&mut self.waiting).into_iter().map(Piece::Anchor).collect();
        table.page_break = std::mem::take(&mut self.page_break);
        table.quote = state.quote;
        self.blocks.push(table);
    }

    fn rows(&mut self, element: &Element, state: &State, rows: &mut Vec<Vec<Cell>>) {
        for child in element.elements() {
            match child.name.as_str() {
                "caption" => self.element(child, state),
                "tr" => {
                    self.ancestors.push(Tag::of(child));
                    let mut row = Vec::new();
                    for cell in child.elements().filter(|c| matches!(c.name.as_str(), "td" | "th")) {
                        let tag = Tag::of(cell);
                        let style = self.sheet.style(&tag, &self.ancestors, cell.get("style"));
                        let mut inner = state.clone();
                        inner.align = style.align.or(align_attribute(cell));
                        inner.look.bold = style.bold.unwrap_or(cell.name == "th" || state.look.bold);
                        inner.quote = 0;
                        inner.lists = 0;
                        let mut walker = Walker {
                            sheet: self.sheet,
                            ancestors: self.ancestors.clone(),
                            blocks: Vec::new(),
                            current: None,
                            waiting: cell.get("id").map(str::to_owned).into_iter().collect(),
                            page_break: false,
                            marker: None,
                            space: None,
                        };
                        walker.ancestors.push(tag);
                        walker.nodes(&cell.children, &inner);
                        walker.flush();
                        self.waiting.append(&mut walker.waiting);
                        let span = |name: &str| cell.get(name).and_then(|v| v.trim().parse::<usize>().ok()).unwrap_or(1).clamp(1, 100);
                        row.push(Cell { blocks: walker.blocks, header: cell.name == "th", columns: span("colspan"), rows: span("rowspan") });
                    }
                    self.ancestors.pop();
                    if !row.is_empty() {
                        rows.push(row);
                    }
                }
                _ => {
                    self.ancestors.push(Tag::of(child));
                    self.rows(child, state, rows);
                    self.ancestors.pop();
                }
            }
        }
    }
}

fn align_attribute(element: &Element) -> Option<Align> {
    match element.get("align")?.to_ascii_lowercase().as_str() {
        "center" | "middle" => Some(Align::Center),
        "right" => Some(Align::Right),
        "justify" => Some(Align::Justify),
        _ => None,
    }
}

/// Kiểu mặc định của thẻ HTML, chỉ điền vào chỗ CSS không nói gì.
fn defaults(name: &str, element: &Element, style: &mut Style) {
    match name {
        "b" | "strong" => style.bold = style.bold.or(Some(true)),
        "i" | "em" | "cite" | "var" | "dfn" | "address" => style.italic = style.italic.or(Some(true)),
        "u" | "ins" => style.underline = style.underline.or(Some(true)),
        "s" | "strike" | "del" => style.strike = style.strike.or(Some(true)),
        "code" | "tt" | "kbd" | "samp" => style.monospace = style.monospace.or(Some(true)),
        "pre" => {
            style.monospace = style.monospace.or(Some(true));
            style.preformatted = style.preformatted.or(Some(true));
        }
        "sup" => style.shift = style.shift.filter(|s| *s != 0).or(Some(1)),
        "sub" => style.shift = style.shift.filter(|s| *s != 0).or(Some(-1)),
        "center" => style.align = style.align.or(Some(Align::Center)),
        "dt" => style.bold = style.bold.or(Some(true)),
        _ => {}
    }
    style.align = style.align.or_else(|| align_attribute(element));
}

/// Bỏ dấu cách thừa ở đầu, cuối đoạn và quanh chỗ xuống dòng.
fn tidy(pieces: &mut Vec<Piece>) {
    let mut space_before = true;
    for piece in pieces.iter_mut() {
        match piece {
            Piece::Text { text, .. } => {
                if space_before && text.starts_with(' ') {
                    text.remove(0);
                }
                if !text.is_empty() {
                    space_before = text.ends_with(' ');
                }
            }
            Piece::Break => space_before = true,
            Piece::Image { .. } => space_before = false,
            Piece::Anchor(_) => {}
        }
    }
    let mut space_after = true;
    for piece in pieces.iter_mut().rev() {
        match piece {
            Piece::Text { text, .. } => {
                if space_after && text.ends_with(' ') {
                    text.pop();
                }
                space_after &= text.is_empty();
            }
            Piece::Break => space_after = true,
            Piece::Image { .. } => space_after = false,
            Piece::Anchor(_) => {}
        }
    }
    pieces.retain(|p| !matches!(p, Piece::Text { text, .. } if text.is_empty()));
    while matches!(pieces.last(), Some(Piece::Break)) {
        pieces.pop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::markup::parse_html;

    fn of(css: &str, html: &str) -> Vec<Block> {
        let mut book = Book { styles: vec![css.into()], ..Default::default() };
        book.add_resource(b"\x89PNG....".to_vec());
        let chapter = Chapter { body: Element::new("body").holding(parse_html(html)), styles: vec![0] };
        blocks(&book, &chapter)
    }

    #[test]
    fn paragraphs_and_looks() {
        let blocks = of(".i { font-style: italic } .c { text-align: center }", "<div class=\"c\"> Một <b>hai</b>\n <span class=\"i\">ba </span></div><p id=\"x\"></p><p>bốn<br> năm <br></p>");
        assert_eq!(blocks.len(), 2);
        assert_eq!((blocks[0].text().as_str(), blocks[0].align), ("Một hai ba", Some(Align::Center)));
        assert!(matches!(&blocks[0].pieces[1], Piece::Text { look, .. } if look.bold));
        assert!(matches!(&blocks[0].pieces[3], Piece::Text { look, .. } if look.italic));
        assert_eq!(blocks[1].text(), "bốn\nnăm");
        assert_eq!(blocks[1].pieces[0], Piece::Anchor("x".into()));
    }

    #[test]
    fn lists_quotes_and_headings() {
        let blocks = of("", "<h2>T <b>x</b></h2><ol start=\"3\"><li>a<ul><li>b</li></ul>c</li><li><p>d</p><p>e</p></li></ol><blockquote><p>q</p></blockquote><hr><pre>1\n  2</pre>");
        let kinds: Vec<_> = blocks.iter().map(|b| (b.kind.clone(), b.text(), b.quote)).collect();
        assert_eq!(kinds[0], (Kind::Heading(2), "T x".into(), 0));
        assert_eq!(kinds[1], (Kind::Item { depth: 0, marker: Marker::Number(3) }, "a".into(), 0));
        assert_eq!(kinds[2], (Kind::Item { depth: 1, marker: Marker::Bullet }, "b".into(), 0));
        assert_eq!(kinds[3], (Kind::Item { depth: 0, marker: Marker::None }, "c".into(), 0));
        assert_eq!(kinds[4], (Kind::Item { depth: 0, marker: Marker::Number(4) }, "d".into(), 0));
        assert_eq!(kinds[5], (Kind::Item { depth: 0, marker: Marker::None }, "e".into(), 0));
        assert_eq!(kinds[6], (Kind::Paragraph, "q".into(), 1));
        assert_eq!(kinds[7].0, Kind::Rule);
        assert_eq!(kinds[8], (Kind::Preformatted, "1\n  2".into(), 0));
    }

    #[test]
    fn tables_and_pictures() {
        let blocks = of("", "<table><tr><th>a</th><td colspan=\"2\">b</td></tr></table><table><tr><td>chỉ một cột</td></tr></table><p><img src=\"res:0\" alt=\"x\"></p><svg><image xlink:href=\"res:0\"/></svg>");
        let Kind::Table(rows) = &blocks[0].kind else { panic!() };
        assert_eq!((rows[0][0].header, rows[0][1].columns, rows[0][1].blocks[0].text().as_str()), (true, 2, "b"));
        assert_eq!(blocks[1].text(), "chỉ một cột");
        assert_eq!(blocks[2].pieces, [Piece::Image { resource: 0, alt: "x".into() }]);
        assert_eq!(blocks[3].pieces, [Piece::Image { resource: 0, alt: "".into() }]);
    }
}
