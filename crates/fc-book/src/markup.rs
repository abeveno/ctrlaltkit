//! Cây HTML/XML: bộ đọc chịu được mã viết sai và bộ ghi ra XHTML đúng chuẩn.

use std::borrow::Cow;
use std::sync::OnceLock;

#[derive(Clone, Debug, PartialEq)]
pub enum Node {
    Text(String),
    Element(Element),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Element {
    pub name: String,
    pub attributes: Vec<(String, String)>,
    pub children: Vec<Node>,
}

impl Element {
    pub fn new(name: &str) -> Element {
        Element { name: name.to_owned(), ..Default::default() }
    }

    pub fn with(mut self, name: &str, value: impl Into<String>) -> Element {
        self.set(name, value);
        self
    }

    pub fn holding(mut self, children: Vec<Node>) -> Element {
        self.children = children;
        self
    }

    pub fn text(self, text: impl Into<String>) -> Element {
        self.holding(vec![Node::Text(text.into())])
    }

    /// Tên không kèm tiền tố không gian tên.
    pub fn local(&self) -> &str {
        local(&self.name)
    }

    pub fn is(&self, local_name: &str) -> bool {
        self.local() == local_name
    }

    pub fn get(&self, name: &str) -> Option<&str> {
        self.attributes.iter().find(|(n, _)| n == name).map(|(_, v)| v.as_str())
    }

    /// Thuộc tính theo tên không kèm tiền tố: `xlink:href`, `l:href` đều là `href`.
    pub fn get_local(&self, name: &str) -> Option<&str> {
        self.attributes.iter().find(|(n, _)| local(n) == name).map(|(_, v)| v.as_str())
    }

    pub fn set(&mut self, name: &str, value: impl Into<String>) {
        let value = value.into();
        match self.attributes.iter_mut().find(|(n, _)| n == name) {
            Some((_, slot)) => *slot = value,
            None => self.attributes.push((name.to_owned(), value)),
        }
    }

    pub fn remove(&mut self, name: &str) -> Option<String> {
        let position = self.attributes.iter().position(|(n, _)| n == name)?;
        Some(self.attributes.remove(position).1)
    }

    /// Thêm khai báo CSS vào `style`, đứng trước những gì đã có để phần cũ vẫn thắng.
    pub fn add_style(&mut self, declaration: &str) {
        let old = self.remove("style").unwrap_or_default();
        self.set("style", if old.is_empty() { declaration.to_owned() } else { format!("{declaration};{old}") });
    }

    pub fn elements(&self) -> impl Iterator<Item = &Element> {
        self.children.iter().filter_map(Node::element)
    }

    pub fn child(&self, local_name: &str) -> Option<&Element> {
        self.elements().find(|e| e.is(local_name))
    }

    pub fn content(&self) -> String {
        content(&self.children)
    }
}

impl Node {
    pub fn element(&self) -> Option<&Element> {
        match self {
            Node::Element(element) => Some(element),
            Node::Text(_) => None,
        }
    }
}

impl From<Element> for Node {
    fn from(element: Element) -> Node {
        Node::Element(element)
    }
}

pub fn local(name: &str) -> &str {
    name.rsplit(':').next().unwrap_or(name)
}

/// Toàn bộ chữ bên trong, giữ nguyên khoảng trắng.
pub fn content(nodes: &[Node]) -> String {
    fn collect(nodes: &[Node], text: &mut String) {
        for node in nodes {
            match node {
                Node::Text(t) => text.push_str(t),
                Node::Element(e) if e.is("br") => text.push(' '),
                Node::Element(e) => collect(&e.children, text),
            }
        }
    }
    let mut text = String::new();
    collect(nodes, &mut text);
    text
}

/// Gộp mọi khoảng trắng thành một dấu cách.
pub fn squeeze(text: &str) -> String {
    text.split(|c: char| c.is_whitespace() && c != '\u{a0}').filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ")
}

pub fn walk<'a>(nodes: &'a [Node], visit: &mut dyn FnMut(&'a Element)) {
    for element in nodes.iter().filter_map(Node::element) {
        visit(element);
        walk(&element.children, visit);
    }
}

pub fn walk_mut(nodes: &mut [Node], visit: &mut dyn FnMut(&mut Element)) {
    for node in nodes {
        if let Node::Element(element) = node {
            visit(element);
            walk_mut(&mut element.children, visit);
        }
    }
}

/// Phần tử đầu tiên mang tên này, tìm ở mọi độ sâu.
pub fn find<'a>(nodes: &'a [Node], local_name: &str) -> Option<&'a Element> {
    nodes.iter().filter_map(Node::element).find_map(|e| if e.is(local_name) { Some(e) } else { find(&e.children, local_name) })
}

pub fn find_all<'a>(nodes: &'a [Node], local_name: &str) -> Vec<&'a Element> {
    let mut found = Vec::new();
    walk(nodes, &mut |e| {
        if e.is(local_name) {
            found.push(e);
        }
    });
    found
}

// ---------------------------------------------------------------- Đọc

/// Lồng sâu hơn mức này thì bỏ thẻ, giữ nội dung: file hỏng cố ý không làm tràn ngăn xếp.
const DEEPEST: usize = 160;

const VOID: &[&str] = &["area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source", "track", "wbr"];
const RAW: &[&str] = &["script", "style", "title", "textarea", "xmp"];
/// Thẻ mở ra những khối này thì đoạn văn đang dở phải đóng lại.
const CLOSES_PARAGRAPH: &[&str] = &[
    "address", "article", "aside", "blockquote", "center", "dir", "div", "dl", "fieldset", "figcaption", "figure", "footer", "form", "h1", "h2", "h3", "h4", "h5", "h6",
    "header", "hr", "main", "menu", "nav", "ol", "p", "pre", "section", "table", "ul",
];

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Html,
    Xml,
}

pub fn parse_html(text: &str) -> Vec<Node> {
    parse(text, Mode::Html)
}

pub fn parse_xml(text: &str) -> Vec<Node> {
    parse(text, Mode::Xml)
}

struct Builder {
    root: Vec<Node>,
    open: Vec<Element>,
    mode: Mode,
    /// Số thẻ đã bỏ vì lồng quá sâu.
    skipped: usize,
}

impl Builder {
    fn text(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        let nodes = self.open.last_mut().map_or(&mut self.root, |e| &mut e.children);
        match nodes.last_mut() {
            Some(Node::Text(last)) => last.push_str(text),
            _ => nodes.push(Node::Text(text.to_owned())),
        }
    }

    fn close(&mut self) {
        if let Some(element) = self.open.pop() {
            self.open.last_mut().map_or(&mut self.root, |e| &mut e.children).push(Node::Element(element));
        }
    }

    fn close_through(&mut self, position: usize) {
        while self.open.len() > position {
            self.close();
        }
    }

    /// Vị trí thẻ đang mở gần nhất thuộc `names`, không vượt qua `walls`.
    fn nearest(&self, names: &[&str], walls: &[&str]) -> Option<usize> {
        for (position, element) in self.open.iter().enumerate().rev() {
            if names.contains(&element.name.as_str()) {
                return Some(position);
            }
            if walls.contains(&element.name.as_str()) {
                return None;
            }
        }
        None
    }

    fn start(&mut self, element: Element, closed: bool) {
        if self.mode == Mode::Html {
            let name = element.name.as_str();
            let implied = match name {
                "li" => self.nearest(&["li"], &["ul", "ol", "menu", "dir"]),
                "dt" | "dd" => self.nearest(&["dt", "dd"], &["dl"]),
                "tr" => self.nearest(&["tr"], &["table"]),
                "td" | "th" => self.nearest(&["td", "th"], &["tr", "table"]),
                "thead" | "tbody" | "tfoot" => self.nearest(&["thead", "tbody", "tfoot"], &["table"]),
                "option" => self.nearest(&["option"], &["select"]),
                _ if CLOSES_PARAGRAPH.contains(&name) => self.nearest(&["p"], &["table", "td", "th", "svg", "button", "object"]),
                _ => None,
            };
            if let Some(position) = implied {
                self.close_through(position);
            }
        }
        if closed || self.mode == Mode::Html && VOID.contains(&element.name.as_str()) {
            self.open.last_mut().map_or(&mut self.root, |e| &mut e.children).push(Node::Element(element));
        } else if self.open.len() >= DEEPEST {
            self.skipped += 1;
        } else {
            self.open.push(element);
        }
    }

    fn end(&mut self, name: &str) {
        if self.skipped > 0 {
            self.skipped -= 1;
            return;
        }
        let walls: &[&str] = match self.mode {
            Mode::Html if !matches!(name, "table" | "tr" | "td" | "th" | "tbody" | "thead" | "tfoot" | "body" | "html") => &["table", "td", "th"],
            _ => &[],
        };
        if let Some(position) = self.nearest(&[name], walls) {
            self.close_through(position);
        }
    }
}

fn parse(text: &str, mode: Mode) -> Vec<Node> {
    let mut builder = Builder { root: Vec::new(), open: Vec::new(), mode, skipped: 0 };
    let mut rest = text.trim_start_matches('\u{feff}');
    while let Some(position) = rest.find('<') {
        builder.text(&decode_entities(&rest[..position]));
        rest = &rest[position..];
        if let Some(comment) = rest.strip_prefix("<!--") {
            rest = comment.find("-->").map_or("", |end| &comment[end + 3..]);
        } else if let Some(data) = rest.strip_prefix("<![CDATA[") {
            let end = data.find("]]>").unwrap_or(data.len());
            builder.text(&data[..end]);
            rest = data.get(end + 3..).unwrap_or("");
        } else if rest.starts_with("<!") {
            rest = skip_declaration(rest);
        } else if rest.starts_with("<?") {
            rest = rest.find('>').map_or("", |end| &rest[end + 1..]);
        } else if let Some(tag) = rest.strip_prefix("</") {
            let end = tag.find('>').unwrap_or(tag.len());
            builder.end(&tag_name(tag[..end].trim(), mode));
            rest = tag.get(end + 1..).unwrap_or("");
        } else if rest[1..].starts_with(|c: char| c.is_alphabetic() || c == '_') {
            let (element, closed, after) = read_tag(&rest[1..], mode);
            rest = after;
            if mode == Mode::Html && !closed && RAW.contains(&element.name.as_str()) {
                let (raw, after) = raw_text(rest, &element.name);
                rest = after;
                let raw = if element.name == "title" || element.name == "textarea" { decode_entities(raw) } else { Cow::Borrowed(raw) };
                builder.start(element.text(raw.into_owned()), true);
            } else {
                builder.start(element, closed);
            }
        } else {
            // Dấu "<" viết trần trong câu.
            builder.text("<");
            rest = &rest[1..];
        }
    }
    builder.text(&decode_entities(rest));
    builder.close_through(0);
    builder.root
}

/// `<!DOCTYPE ... [ ... ]>`: phần trong ngoặc vuông có thể chứa dấu `>`.
fn skip_declaration(text: &str) -> &str {
    let end = text.find('>').unwrap_or(text.len());
    match text.find('[').filter(|b| *b < end) {
        Some(_) => text.find("]>").map_or("", |e| &text[e + 2..]),
        None => text.get(end + 1..).unwrap_or(""),
    }
}

fn raw_text<'a>(text: &'a str, name: &str) -> (&'a str, &'a str) {
    let bytes = text.as_bytes();
    let mut position = 0;
    while let Some(found) = text[position..].find("</") {
        let start = position + found;
        let after = start + 2 + name.len();
        if bytes.get(start + 2..after).is_some_and(|n| n.eq_ignore_ascii_case(name.as_bytes())) {
            let end = text[start..].find('>').map_or(text.len(), |e| start + e + 1);
            return (&text[..start], &text[end..]);
        }
        position = start + 2;
    }
    (text, "")
}

fn tag_name(name: &str, mode: Mode) -> String {
    match mode {
        Mode::Html => name.to_lowercase(),
        Mode::Xml => name.to_owned(),
    }
}

/// `text` bắt đầu ngay sau dấu `<`.
fn read_tag(text: &str, mode: Mode) -> (Element, bool, &str) {
    let end = text.find(|c: char| c.is_whitespace() || c == '>' || c == '/').unwrap_or(text.len());
    // Tên phần tử SVG phân biệt hoa thường: để nguyên dạng gốc nếu có chữ hoa ở giữa.
    let raw = &text[..end];
    let camel = matches!(raw, "linearGradient" | "radialGradient" | "clipPath" | "textPath" | "foreignObject");
    let mut element = Element { name: if camel { raw.to_owned() } else { tag_name(raw, mode) }, ..Default::default() };
    let mut rest = &text[end..];
    loop {
        rest = rest.trim_start();
        if rest.is_empty() {
            return (element, false, rest);
        }
        if let Some(after) = rest.strip_prefix('>') {
            return (element, false, after);
        }
        if let Some(after) = rest.strip_prefix('/') {
            if let Some(after) = after.strip_prefix('>') {
                return (element, true, after);
            }
            rest = after;
            continue;
        }
        let end = rest.find(|c: char| c.is_whitespace() || matches!(c, '=' | '>' | '/')).unwrap_or(rest.len());
        let end = if end == 0 { 1 } else { end };
        let name = &rest[..end];
        rest = rest[end..].trim_start();
        let mut value = Cow::Borrowed("");
        if let Some(after) = rest.strip_prefix('=') {
            let after = after.trim_start();
            let quote = after.chars().next().filter(|c| matches!(c, '"' | '\''));
            let (raw, remaining) = match quote {
                Some(quote) => {
                    let inner = &after[1..];
                    let end = inner.find(quote).unwrap_or(inner.len());
                    (&inner[..end], inner.get(end + 1..).unwrap_or(""))
                }
                None => {
                    let end = after.find(|c: char| c.is_whitespace() || c == '>').unwrap_or(after.len());
                    (&after[..end], &after[end..])
                }
            };
            value = decode_entities(raw);
            rest = remaining;
        }
        let name = if mode == Mode::Html && !matches!(name, "viewBox" | "preserveAspectRatio" | "gradientUnits" | "gradientTransform" | "spreadMethod" | "clipPathUnits" | "textLength") {
            name.to_lowercase()
        } else {
            name.to_owned()
        };
        if element.get(&name).is_none() {
            element.attributes.push((name, value.into_owned()));
        }
    }
}

pub fn decode_entities(text: &str) -> Cow<'_, str> {
    if !text.contains('&') {
        return Cow::Borrowed(text);
    }
    let mut decoded = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(position) = rest.find('&') {
        decoded.push_str(&rest[..position]);
        rest = &rest[position + 1..];
        let end = rest.bytes().take(12).position(|b| !b.is_ascii_alphanumeric() && b != b'#').unwrap_or(rest.len().min(12));
        // Có thể dừng giữa một chữ nhiều byte: chỉ xảy ra khi 12 byte đầu đều là ASCII, nên vẫn đúng ranh giới.
        let name = rest.get(..end).unwrap_or("");
        let terminated = rest.as_bytes().get(end) == Some(&b';');
        let character = match name.strip_prefix('#') {
            Some(number) => {
                let code = match number.strip_prefix(['x', 'X']) {
                    Some(hex) => u32::from_str_radix(hex, 16).ok(),
                    None => number.parse().ok(),
                };
                // Số 128–159 gần như luôn là mã Windows-1252 viết nhầm.
                code.and_then(|c| match c {
                    0x80..=0x9f => encoding_rs::WINDOWS_1252.decode(&[c as u8]).0.chars().next(),
                    _ => char::from_u32(c).filter(|c| is_xml_char(*c)),
                })
            }
            None if terminated => named_entity(name),
            None => None,
        };
        match character {
            Some(character) => {
                decoded.push(character);
                rest = &rest[end + usize::from(terminated)..];
            }
            None => decoded.push('&'),
        }
    }
    decoded.push_str(rest);
    Cow::Owned(decoded)
}

/// Tên thực thể HTML 4, đủ cho sách điện tử.
const ENTITIES: &str = "quot 34 amp 38 apos 39 lt 60 gt 62 OElig 338 oelig 339 Scaron 352 scaron 353 Yuml 376 circ 710 tilde 732 ensp 8194 emsp 8195 thinsp 8201 \
zwnj 8204 zwj 8205 lrm 8206 rlm 8207 ndash 8211 mdash 8212 lsquo 8216 rsquo 8217 sbquo 8218 ldquo 8220 rdquo 8221 bdquo 8222 dagger 8224 Dagger 8225 permil 8240 \
lsaquo 8249 rsaquo 8250 euro 8364 fnof 402 bull 8226 hellip 8230 prime 8242 Prime 8243 oline 8254 frasl 8260 weierp 8472 image 8465 real 8476 trade 8482 alefsym 8501 \
larr 8592 uarr 8593 rarr 8594 darr 8595 harr 8596 crarr 8629 lArr 8656 uArr 8657 rArr 8658 dArr 8659 hArr 8660 forall 8704 part 8706 exist 8707 empty 8709 nabla 8711 \
isin 8712 notin 8713 ni 8715 prod 8719 sum 8721 minus 8722 lowast 8727 radic 8730 prop 8733 infin 8734 ang 8736 and 8743 or 8744 cap 8745 cup 8746 int 8747 there4 8756 \
sim 8764 cong 8773 asymp 8776 ne 8800 equiv 8801 le 8804 ge 8805 sub 8834 sup 8835 nsub 8836 sube 8838 supe 8839 oplus 8853 otimes 8855 perp 8869 sdot 8901 lceil 8968 \
rceil 8969 lfloor 8970 rfloor 8971 lang 9001 rang 9002 loz 9674 spades 9824 clubs 9827 hearts 9829 diams 9830";
const LATIN: &str = "nbsp iexcl cent pound curren yen brvbar sect uml copy ordf laquo not shy reg macr deg plusmn sup2 sup3 acute micro para middot cedil sup1 ordm raquo \
frac14 frac12 frac34 iquest Agrave Aacute Acirc Atilde Auml Aring AElig Ccedil Egrave Eacute Ecirc Euml Igrave Iacute Icirc Iuml ETH Ntilde Ograve Oacute Ocirc Otilde Ouml \
times Oslash Ugrave Uacute Ucirc Uuml Yacute THORN szlig agrave aacute acirc atilde auml aring aelig ccedil egrave eacute ecirc euml igrave iacute icirc iuml eth ntilde \
ograve oacute ocirc otilde ouml divide oslash ugrave uacute ucirc uuml yacute thorn yuml";
const GREEK: &str = "Alpha Beta Gamma Delta Epsilon Zeta Eta Theta Iota Kappa Lambda Mu Nu Xi Omicron Pi Rho - Sigma Tau Upsilon Phi Chi Psi Omega - - - - - - - alpha beta \
gamma delta epsilon zeta eta theta iota kappa lambda mu nu xi omicron pi rho sigmaf sigma tau upsilon phi chi psi omega";

fn named_entity(name: &str) -> Option<char> {
    static NAMES: OnceLock<std::collections::HashMap<&'static str, char>> = OnceLock::new();
    NAMES
        .get_or_init(|| {
            let mut names = std::collections::HashMap::new();
            let mut words = ENTITIES.split_whitespace();
            while let (Some(name), Some(code)) = (words.next(), words.next()) {
                names.extend(code.parse().ok().and_then(char::from_u32).map(|c| (name, c)));
            }
            names.extend(LATIN.split_whitespace().zip('\u{a0}'..));
            names.extend(GREEK.split_whitespace().zip('\u{391}'..).filter(|(n, _)| *n != "-"));
            names
        })
        .get(name)
        .copied()
}

/// Ký tự được phép có trong XML 1.0.
pub fn is_xml_char(c: char) -> bool {
    matches!(c, '\t' | '\n' | '\r' | ' '..='\u{d7ff}' | '\u{e000}'..='\u{fffd}' | '\u{10000}'..)
}

// ---------------------------------------------------------------- Ghi

pub fn escape(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len() + 16);
    push_escaped(&mut escaped, text);
    escaped
}

fn push_escaped(target: &mut String, text: &str) {
    for c in text.chars() {
        match c {
            '&' => target.push_str("&amp;"),
            '<' => target.push_str("&lt;"),
            '>' => target.push_str("&gt;"),
            '"' => target.push_str("&quot;"),
            c if is_xml_char(c) => target.push(c),
            _ => {}
        }
    }
}

fn is_name(name: &str) -> bool {
    let mut parts = name.split(':');
    let valid = |part: &str| {
        part.starts_with(|c: char| c.is_alphabetic() || c == '_') && part.chars().all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.'))
    };
    parts.next().is_some_and(valid) && parts.next().is_none_or(valid) && parts.next().is_none()
}

/// XHTML đúng chuẩn XML. Thẻ mang tên không hợp lệ thì bỏ thẻ, giữ nội dung.
pub fn to_xhtml(nodes: &[Node]) -> String {
    let mut text = String::new();
    for node in nodes {
        write_node(node, &mut text);
    }
    text
}

fn write_node(node: &Node, target: &mut String) {
    let element = match node {
        Node::Text(text) => return push_escaped(target, text),
        Node::Element(element) => element,
    };
    if !is_name(&element.name) {
        element.children.iter().for_each(|child| write_node(child, target));
        return;
    }
    target.push('<');
    target.push_str(&element.name);
    match element.name.as_str() {
        "svg" if element.get("xmlns").is_none() => target.push_str(" xmlns=\"http://www.w3.org/2000/svg\""),
        "math" if element.get("xmlns").is_none() => target.push_str(" xmlns=\"http://www.w3.org/1998/Math/MathML\""),
        _ => {}
    }
    for (name, value) in &element.attributes {
        if is_name(name) {
            target.push(' ');
            target.push_str(name);
            target.push_str("=\"");
            // Xuống dòng trong thuộc tính bị bộ đọc XML đổi thành dấu cách; ghi bằng mã số để giữ lại là thừa với sách.
            push_escaped(target, value);
            target.push('"');
        }
    }
    if element.children.is_empty() && (VOID.contains(&element.name.as_str()) || element.name.contains(':')) {
        target.push_str("/>");
        return;
    }
    target.push('>');
    element.children.iter().for_each(|child| write_node(child, target));
    target.push_str("</");
    target.push_str(&element.name);
    target.push('>');
}

#[cfg(test)]
mod tests {
    use super::*;

    fn html(text: &str) -> String {
        to_xhtml(&parse_html(text))
    }

    #[test]
    fn repairs_broken_html() {
        assert_eq!(html("<P>Một<p>Hai<BR>ba"), "<p>Một</p><p>Hai<br/>ba</p>");
        assert_eq!(html("<ul><li>a<li>b</ul>c"), "<ul><li>a</li><li>b</li></ul>c");
        assert_eq!(html("<table><tr><td>a<td>b<tr><td>c</table>"), "<table><tr><td>a</td><td>b</td></tr><tr><td>c</td></tr></table>");
        assert_eq!(html("a < b & c &nbsp;&eacute;&#8212;&#x1EA1;&unknown;"), "a &lt; b &amp; c \u{a0}é—ạ&amp;unknown;");
        assert_eq!(html("<b><i>x</b>y</i>z"), "<b><i>x</i></b>yz");
        assert_eq!(html("<img src=a.png alt='x \"y\"'>"), "<img src=\"a.png\" alt=\"x &quot;y&quot;\"/>");
        assert_eq!(html("<a id=\"x\"/>chữ"), "<a id=\"x\"></a>chữ");
        assert_eq!(html("<!DOCTYPE html [<!ENTITY a \"b\">]><p>1"), "<p>1</p>");
        assert_eq!(html("<p>\u{1}a\u{b}</p>"), "<p>a</p>");
        // Bảng nằm trong một thẻ `div` để ngỏ: `</div>` bên trong ô không được phá bảng.
        assert_eq!(html("<div><table><tr><td>a</div>b</td></tr></table>"), "<div><table><tr><td>ab</td></tr></table></div>");
    }

    #[test]
    fn raw_text_is_not_markup() {
        let nodes = parse_html("<style>a > b { }</style><script>if (a<b) x()</script><p>x");
        assert_eq!(find(&nodes, "style").unwrap().content(), "a > b { }");
        assert_eq!(find(&nodes, "script").unwrap().content(), "if (a<b) x()");
        assert!(find(&nodes, "p").is_some());
    }

    #[test]
    fn deep_nesting_does_not_overflow() {
        let text = format!("{}x{}", "<div>".repeat(100_000), "</div>".repeat(100_000));
        let nodes = parse_html(&text);
        assert_eq!(content(&nodes), "x");
        assert!(to_xhtml(&nodes).len() < 3000);
    }

    #[test]
    fn xml_keeps_names() {
        let nodes = parse_xml("<?xml version='1.0'?><dc:Title a:Href='1'>X<![CDATA[<y>]]></dc:Title><p/><br>z</br>");
        let title = find(&nodes, "Title").unwrap();
        assert_eq!((title.get_local("Href"), title.content().as_str()), (Some("1"), "X<y>"));
        assert_eq!(find(&nodes, "br").unwrap().content(), "z");
    }

    #[test]
    fn unfinished_input_is_harmless() {
        for text in ["<", "</", "<a", "<a b", "<a b=", "<a b='", "<!--", "<![CDATA[", "<!", "<?", "&", "&#", "&#x", "<style>", "é&é", "<é"] {
            parse_html(text);
            parse_xml(text);
        }
    }
}
