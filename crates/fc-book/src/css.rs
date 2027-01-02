//! Một phần nhỏ của CSS: đủ để biết chữ nào đậm, nghiêng, đoạn nào canh giữa, và để sửa đường dẫn trong `url(...)`.

use crate::markup::Element;

/// Những thuộc tính mà MOBI đời cũ, FB2 và Word cần. `None` là không nói gì.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Style {
    pub bold: Option<bool>,
    pub italic: Option<bool>,
    pub underline: Option<bool>,
    pub strike: Option<bool>,
    pub small_caps: Option<bool>,
    pub monospace: Option<bool>,
    pub preformatted: Option<bool>,
    pub hidden: Option<bool>,
    pub align: Option<Align>,
    /// 1 là chỉ số trên, -1 là chỉ số dưới.
    pub shift: Option<i8>,
    /// Thụt đầu dòng, đơn vị em.
    pub indent: Option<f32>,
    pub margin_left: Option<f32>,
    pub margin_top: Option<f32>,
    /// Cỡ chữ so với cha.
    pub size: Option<f32>,
    pub break_before: Option<bool>,
    pub break_after: Option<bool>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    Left,
    Center,
    Right,
    Justify,
}

impl Style {
    fn apply(&mut self, other: &Style) {
        macro_rules! take {
            ($($field:ident),*) => { $(if other.$field.is_some() { self.$field = other.$field; })* };
        }
        take!(bold, italic, underline, strike, small_caps, monospace, preformatted, hidden, align, shift, indent, margin_left, margin_top, size, break_before, break_after);
    }
}

#[derive(Debug)]
struct Compound {
    tag: Option<String>,
    id: Option<String>,
    classes: Vec<String>,
    /// Đứng ngay dưới cha (`>`), thay vì ở độ sâu bất kỳ.
    direct: bool,
}

#[derive(Debug)]
struct Rule {
    /// Từ trong ra ngoài.
    selector: Vec<Compound>,
    weight: (usize, usize, usize),
    style: Style,
}

#[derive(Debug, Default)]
pub struct Sheet(Vec<Rule>);

/// Phần tử nhìn từ góc độ bộ chọn CSS.
#[derive(Clone, Debug)]
pub struct Tag {
    name: String,
    id: String,
    classes: Vec<String>,
}

impl Tag {
    pub fn of(element: &Element) -> Tag {
        Tag {
            name: element.name.clone(),
            id: element.get("id").unwrap_or_default().to_owned(),
            classes: element.get("class").unwrap_or_default().split_whitespace().map(str::to_owned).collect(),
        }
    }
}

fn strip_comments(css: &str) -> String {
    let mut clean = String::with_capacity(css.len());
    let mut rest = css;
    while let Some(start) = rest.find("/*") {
        clean.push_str(&rest[..start]);
        clean.push(' ');
        rest = rest[start + 2..].find("*/").map_or("", |end| &rest[start + 2 + end + 2..]);
    }
    clean.push_str(rest);
    clean.replace("<!--", " ").replace("-->", " ")
}

/// `@media` lồng sâu hơn mức này thì bỏ: không sách nào cần, và mỗi bậc tốn thêm ngăn xếp.
const DEEPEST: usize = 8;

/// Cắt ở dấu ngoặc nhọn đóng tương ứng; ngoặc nằm trong chuỗi không tính.
fn block(text: &str) -> (&str, &str) {
    let mut depth = 0;
    let (mut quote, mut escaped) = (None, false);
    for (position, c) in text.char_indices() {
        if std::mem::take(&mut escaped) {
            continue;
        }
        match c {
            '\\' => escaped = true,
            '\n' | '\r' | '\u{c}' => quote = None,
            c if quote.is_some() => quote = quote.filter(|q| *q != c),
            '"' | '\'' => quote = Some(c),
            '{' => depth += 1,
            '}' if depth == 0 => return (&text[..position], &text[position + 1..]),
            '}' => depth -= 1,
            _ => {}
        }
    }
    (text, "")
}

impl Sheet {
    pub fn parse(css: &str) -> Sheet {
        let mut rules = Vec::new();
        parse_rules(&strip_comments(css), &mut rules, 0);
        // Luật mạnh hơn áp sau; `sort` giữ thứ tự viết khi bằng nhau.
        rules.sort_by_key(|r: &Rule| r.weight);
        Sheet(rules)
    }

    /// `ancestors` đi từ ngoài vào trong, không gồm chính phần tử.
    pub fn style(&self, tag: &Tag, ancestors: &[Tag], inline: Option<&str>) -> Style {
        let mut style = Style::default();
        for rule in &self.0 {
            if matches(&rule.selector, tag, ancestors) {
                style.apply(&rule.style);
            }
        }
        if let Some(inline) = inline {
            style.apply(&declarations(inline));
        }
        style
    }
}

fn parse_rules(css: &str, rules: &mut Vec<Rule>, depth: usize) {
    let mut rest = css;
    loop {
        rest = rest.trim_start_matches(|c: char| c.is_whitespace() || c == '}' || c == ';');
        if rest.is_empty() {
            return;
        }
        if rest.starts_with('@') {
            let end = rest.find(['{', ';']).unwrap_or(rest.len());
            let (head, after) = (rest[..end].to_ascii_lowercase(), rest.get(end + 1..).unwrap_or(""));
            if rest[end..].starts_with('{') {
                let (inside, after) = block(after);
                if depth < DEEPEST && head.starts_with("@media") && (head.contains("screen") || head.contains("all") || head.contains("amzn-kf8")) && !head.contains("not ") {
                    parse_rules(inside, rules, depth + 1);
                }
                rest = after;
            } else {
                rest = after;
            }
            continue;
        }
        let Some(open) = rest.find('{') else { return };
        let (selectors, (inside, after)) = (&rest[..open], block(&rest[open + 1..]));
        rest = after;
        let style = declarations(inside);
        if style == Style::default() {
            continue;
        }
        for selector in selectors.split(',').filter_map(parse_selector) {
            let count = |f: &dyn Fn(&Compound) -> usize| selector.iter().map(f).sum();
            let weight = (count(&|c| usize::from(c.id.is_some())), count(&|c| c.classes.len()), count(&|c| usize::from(c.tag.is_some())));
            rules.push(Rule { selector, weight, style });
        }
    }
}

/// Bộ chọn có phần không hiểu (`:hover`, `[x]`, `+`) thì bỏ cả luật.
fn parse_selector(text: &str) -> Option<Vec<Compound>> {
    let mut compounds: Vec<Compound> = Vec::new();
    let spaced = text.replace('>', " > ");
    let mut direct = false;
    for word in spaced.split_whitespace() {
        if word == ">" {
            direct = true;
            continue;
        }
        if word.contains([':', '[', '+', '~', '(']) {
            return None;
        }
        let mut compound = Compound { tag: None, id: None, classes: Vec::new(), direct };
        direct = false;
        let mut rest = word;
        while !rest.is_empty() {
            let kind = rest.chars().next()?;
            let body = if matches!(kind, '.' | '#') { &rest[1..] } else { rest };
            let end = body.find(['.', '#']).unwrap_or(body.len());
            let name = &body[..end];
            match kind {
                '.' => compound.classes.push(name.to_owned()),
                '#' => compound.id = Some(name.to_owned()),
                _ if name == "*" => {}
                _ => compound.tag = Some(name.to_ascii_lowercase()),
            }
            rest = &body[end..];
        }
        compounds.push(compound);
    }
    compounds.reverse();
    (!compounds.is_empty()).then_some(compounds)
}

fn fits(compound: &Compound, tag: &Tag) -> bool {
    compound.tag.as_ref().is_none_or(|t| *t == tag.name)
        && compound.id.as_ref().is_none_or(|id| *id == tag.id)
        && compound.classes.iter().all(|c| tag.classes.contains(c))
}

/// Mỗi phần của bộ chọn chỉ duyệt tổ tiên một lượt: thử từng cách ghép thì `div div div…` trong trang lồng sâu chạy mãi.
fn matches(selector: &[Compound], tag: &Tag, ancestors: &[Tag]) -> bool {
    let Some((first, rest)) = selector.split_first() else { return true };
    if !fits(first, tag) {
        return false;
    }
    // Những tổ tiên có thể ứng với phần vừa xét.
    let mut places = vec![ancestors.len()];
    let mut direct = first.direct;
    for compound in rest {
        let inside = |p: &usize| if direct { places.contains(&(p + 1)) } else { places.last().is_some_and(|last| p < last) };
        places = (0..ancestors.len()).filter(|p| fits(compound, &ancestors[*p]) && inside(p)).collect();
        direct = compound.direct;
    }
    !places.is_empty()
}

/// Độ dài theo em. Phần trăm tính trên bề rộng trang chừng 30 em.
fn length(value: &str) -> Option<f32> {
    let value = value.trim();
    let end = value.find(|c: char| !(c.is_ascii_digit() || matches!(c, '.' | '-' | '+'))).unwrap_or(value.len());
    let number: f32 = value[..end].parse().ok()?;
    let em = match &value[end..] {
        "em" | "rem" => number,
        "ex" | "ch" => number / 2.0,
        "px" => number / 16.0,
        "pt" => number / 12.0,
        "in" => number * 6.0,
        "cm" => number * 2.36,
        "mm" => number * 0.236,
        "%" => number * 0.3,
        "" if number == 0.0 => 0.0,
        _ => return None,
    };
    Some(em.clamp(-20.0, 20.0))
}

pub fn declarations(text: &str) -> Style {
    let mut style = Style::default();
    for declaration in text.split(';') {
        let Some((name, value)) = declaration.split_once(':') else { continue };
        let value = value.trim().trim_end_matches("!important").trim().to_ascii_lowercase();
        let value = value.as_str();
        match name.trim().to_ascii_lowercase().as_str() {
            "font-weight" => style.bold = Some(matches!(value, "bold" | "bolder") || value.parse::<u32>().is_ok_and(|w| w >= 600)),
            "font-style" => style.italic = Some(matches!(value, "italic" | "oblique")),
            "font-variant" | "font-variant-caps" => style.small_caps = Some(value.contains("small-caps")),
            "font-family" => style.monospace = Some(value.contains("monospace") || value.contains("courier")),
            "font-size" => {
                style.size = match value {
                    "xx-small" => Some(0.6),
                    "x-small" => Some(0.75),
                    "small" | "smaller" => Some(0.85),
                    "medium" => Some(1.0),
                    "large" | "larger" => Some(1.2),
                    "x-large" => Some(1.5),
                    "xx-large" => Some(2.0),
                    _ if value.ends_with('%') => value.trim_end_matches('%').parse::<f32>().ok().map(|v| v / 100.0),
                    _ => length(value),
                }
                .filter(|s| *s > 0.1 && *s < 10.0)
            }
            "font" => {
                style.bold = Some(value.contains("bold"));
                style.italic = Some(value.contains("italic") || value.contains("oblique"));
            }
            "text-decoration" | "text-decoration-line" => {
                style.underline = Some(value.contains("underline"));
                style.strike = Some(value.contains("line-through"));
            }
            "text-align" => {
                style.align = match value {
                    "center" => Some(Align::Center),
                    "right" | "end" => Some(Align::Right),
                    "justify" => Some(Align::Justify),
                    "left" | "start" => Some(Align::Left),
                    _ => None,
                }
            }
            "text-indent" => style.indent = length(value),
            "margin-left" => style.margin_left = length(value),
            "margin-top" => style.margin_top = length(value),
            "margin" => {
                let parts: Vec<_> = value.split_whitespace().map(length).collect();
                style.margin_top = parts.first().copied().flatten();
                style.margin_left = match parts.len() {
                    0 => None,
                    1 => parts[0],
                    2 | 3 => parts[1],
                    _ => parts[3],
                };
            }
            "vertical-align" => {
                style.shift = match value {
                    "super" | "text-top" | "top" => Some(1),
                    "sub" | "text-bottom" => Some(-1),
                    "baseline" => Some(0),
                    _ => None,
                }
            }
            "white-space" => style.preformatted = Some(value.starts_with("pre")),
            "display" => style.hidden = Some(value == "none"),
            "visibility" => style.hidden = Some(value == "hidden"),
            "page-break-before" | "break-before" => style.break_before = Some(matches!(value, "always" | "page" | "left" | "right")),
            "page-break-after" | "break-after" => style.break_after = Some(matches!(value, "always" | "page" | "left" | "right")),
            _ => {}
        }
    }
    style
}

/// Mọi địa chỉ trong `url(...)`.
pub fn urls(css: &str) -> impl Iterator<Item = String> + use<> {
    let mut found = Vec::new();
    rewrite(css, &mut |link| {
        found.push(link.to_owned());
        None
    }, true);
    found.into_iter()
}

/// Thay từng địa chỉ trong `url(...)`; `None` thì thay bằng một địa chỉ rỗng vô hại. Mọi cách khác để kéo file ngoài
/// vào (`@import`, `image-set`, phông chữ không tìm thấy) đều bị bỏ, nên thứ trả về không thể chạm tới ổ đĩa hay mạng.
pub fn map_urls(css: &str, map: &dyn Fn(&str) -> Option<String>) -> String {
    rewrite(css, &mut |link| map(link), true)
}

/// Bỏ `@import`, địa chỉ ra ngoài sách, và phông chữ không có trong sách.
pub fn clean(css: &str, resources: usize) -> String {
    map_urls(css, &|link| crate::model::parse_resource(link).filter(|r| *r < resources).map(|r| format!("res:{r}"))).trim().to_owned()
}

/// Những hàm nhận địa chỉ viết thẳng trong dấu nháy, và mã lệnh của Internet Explorer.
const LOADING: &[&str] = &["image-set", "-webkit-image-set", "image", "src", "expression"];

/// Tách từ đúng như trình duyệt rồi viết lại: `\75rl(`, `URL(`, `u/**/rl(` hay một chuỗi thiếu dấu đóng đều không giấu
/// được địa chỉ nào khỏi `map`.
fn rewrite(css: &str, map: &mut dyn FnMut(&str) -> Option<String>, fonts: bool) -> String {
    let mut result = String::with_capacity(css.len());
    // Chỗ vừa bỏ đi phải để lại khoảng trống, không thì hai bên dính lại thành từ mới.
    fn gap(result: &mut String) {
        if !result.is_empty() && !result.ends_with([' ', '\n']) {
            result.push(' ');
        }
    }
    let mut rest = css;
    while let Some(c) = rest.chars().next() {
        if let Some(comment) = rest.strip_prefix("/*") {
            rest = comment.find("*/").map_or("", |end| &comment[end + 2..]);
            gap(&mut result);
        } else if let Some(after) = rest.strip_prefix("<!--").or_else(|| rest.strip_prefix("-->")) {
            rest = after;
            gap(&mut result);
        } else if matches!(c, '"' | '\'') {
            let (text, after) = string(rest);
            rest = after;
            match text {
                // Thẻ đóng `</style` trong CSS sẽ làm hỏng trang HTML chứa nó.
                Some(text) => result.push_str(&format!("{c}{}{c}", text.replace('<', " "))),
                None => gap(&mut result),
            }
        } else if c == '@' {
            let (name, after) = identifier(&rest[1..]);
            match name.to_ascii_lowercase().as_str() {
                "import" | "charset" | "namespace" => {
                    rest = after.find(';').map_or("", |end| &after[end + 1..]);
                    gap(&mut result);
                }
                "font-face" if fonts => {
                    let (inside, after) = after.find('{').map_or(("", ""), |open| block(&after[open + 1..]));
                    rest = after;
                    let mut found = false;
                    let inside = rewrite(inside, &mut |link| map(link).inspect(|_| found = true), false);
                    gap(&mut result);
                    if found {
                        result.push_str(&format!("@font-face {{{inside}}}"));
                    }
                }
                _ => {
                    result.push('@');
                    result.push_str(&name);
                    rest = after;
                }
            }
        } else if let (name, after) = identifier(rest) && !name.is_empty() {
            rest = after;
            let Some(inside) = rest.strip_prefix('(') else {
                result.push_str(&name);
                continue;
            };
            let lower = name.to_ascii_lowercase();
            if lower == "url" {
                let (link, after) = address(inside);
                rest = after;
                let safe = |link: &String| !link.contains(|c: char| c.is_whitespace() || c.is_control() || matches!(c, '"' | '\'' | '(' | ')' | '\\' | '<'));
                // `url(#x)` là hình khai báo ngay trong trang.
                let link = map(&link).or_else(|| Some(link).filter(|l| l.starts_with('#'))).filter(safe).unwrap_or_default();
                result.push_str(&format!("url({link})"));
            } else if LOADING.contains(&lower.as_str()) {
                rest = skip_brackets(inside);
                result.push_str("none");
            } else {
                result.push_str(&name);
            }
        } else {
            match c {
                '<' => result.push(' '),
                // Dấu thoát không thoát được gì.
                '\\' => {}
                c => result.push(c),
            }
            rest = &rest[c.len_utf8()..];
        }
    }
    result
}

/// Chuỗi trong nháy ở đầu `text`, không kèm dấu nháy. Chuỗi bị xuống dòng giữa chừng là chuỗi hỏng: `None`.
fn string(text: &str) -> (Option<&str>, &str) {
    let quote = text.chars().next().unwrap_or('"');
    let inside = &text[quote.len_utf8()..];
    let mut escaped = false;
    for (position, c) in inside.char_indices() {
        match c {
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            '\n' | '\r' | '\u{c}' => return (None, &inside[position..]),
            c if c == quote => return (Some(&inside[..position]), &inside[position + c.len_utf8()..]),
            _ => {}
        }
    }
    (Some(if escaped { &inside[..inside.len() - 1] } else { inside }), "")
}

/// Ký tự được đứng trong tên. Ngoài ASCII thì theo danh sách của chuẩn CSS: những ký tự còn lại tách từ.
fn is_name(c: char) -> bool {
    c.is_ascii_alphanumeric()
        || matches!(c, '-' | '_' | '\u{b7}' | '\u{c0}'..='\u{d6}' | '\u{d8}'..='\u{f6}' | '\u{f8}'..='\u{37d}' | '\u{37f}'..='\u{1fff}' | '\u{200c}' | '\u{200d}' | '\u{203f}' | '\u{2040}')
        || matches!(c, '\u{2070}'..='\u{218f}' | '\u{2c00}'..='\u{2fef}' | '\u{3001}'..='\u{d7ff}' | '\u{f900}'..='\u{fdcf}' | '\u{fdf0}'..='\u{fffd}' | '\u{10000}'..)
}

/// Tên ở đầu `text`; chữ cái và dấu gạch viết bằng mã thoát được trả về dạng thường (`image\2dset` là `image-set`), chữ số và
/// ký tự khác giữ mã thoát.
fn identifier(text: &str) -> (String, &str) {
    let mut name = String::new();
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        if is_name(c) {
            name.push(c);
            rest = &rest[c.len_utf8()..];
        } else if let Some((c, after)) = escape(rest) {
            if is_name(c) && !c.is_ascii_digit() {
                name.push(c);
            } else {
                name.push_str(&format!("\\{:x} ", u32::from(c)));
            }
            rest = after;
        } else {
            break;
        }
    }
    (name, rest)
}

/// Mã thoát ở đầu `text` (`\75`, `\:`), và phần sau nó.
fn escape(text: &str) -> Option<(char, &str)> {
    let rest = text.strip_prefix('\\')?;
    let digits = rest.bytes().take(6).take_while(u8::is_ascii_hexdigit).count();
    if digits == 0 {
        let c = rest.chars().next().filter(|c| !matches!(c, '\n' | '\r' | '\u{c}'))?;
        return Some((c, &rest[c.len_utf8()..]));
    }
    let code = u32::from_str_radix(&rest[..digits], 16).ok().filter(|c| *c != 0).and_then(char::from_u32).unwrap_or('\u{fffd}');
    let after = &rest[digits..];
    // Một khoảng trắng ngay sau thuộc về mã.
    Some((code, after.strip_prefix("\r\n").or_else(|| after.strip_prefix([' ', '\t', '\n', '\r', '\u{c}'])).unwrap_or(after)))
}

/// Địa chỉ ngay sau `url(`, và phần sau dấu đóng ngoặc.
fn address(text: &str) -> (String, &str) {
    let inside = text.trim_start();
    if inside.starts_with(['"', '\'']) {
        let (link, after) = string(inside);
        return (plain(link.unwrap_or_default()), skip_brackets(after));
    }
    let mut escaped = false;
    let end = inside.char_indices().find(|(_, c)| {
        let found = *c == ')' && !escaped;
        escaped = *c == '\\' && !escaped;
        found
    });
    let end = end.map_or(inside.len(), |(position, _)| position);
    (plain(&inside[..end]), inside.get(end + 1..).unwrap_or(""))
}

fn plain(text: &str) -> String {
    let mut result = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        let (c, after) = escape(rest).unwrap_or((c, &rest[c.len_utf8()..]));
        result.push(c);
        rest = after;
    }
    result.trim().to_owned()
}

/// Phần sau dấu đóng ngoặc tương ứng; `text` bắt đầu ngay sau dấu mở.
fn skip_brackets(text: &str) -> &str {
    let mut depth = 0;
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        if matches!(c, '"' | '\'') {
            rest = string(rest).1;
            continue;
        }
        let after = escape(rest).map_or(&rest[c.len_utf8()..], |(_, after)| after);
        match c {
            '(' => depth += 1,
            ')' if depth == 0 => return after,
            ')' => depth -= 1,
            _ => {}
        }
        rest = after;
    }
    ""
}

/// Giới hạn mọi luật vào bên trong `frame`; `body` và `html` thành chính khung đó.
pub fn scope(css: &str, frame: &str) -> String {
    scope_at(css, frame, 0)
}

fn scope_at(css: &str, frame: &str, depth: usize) -> String {
    let mut result = String::with_capacity(css.len() * 2);
    let mut rest = css;
    loop {
        rest = rest.trim_start_matches(|c: char| c.is_whitespace() || c == '}' || c == ';');
        if rest.is_empty() {
            return result;
        }
        let Some(open) = rest.find(['{', ';']) else { return result };
        if rest[open..].starts_with(';') {
            // `@import`, `@charset`… đã được xử lý từ trước.
            rest = &rest[open + 1..];
            continue;
        }
        let head = rest[..open].trim();
        let (inside, after) = block(&rest[open + 1..]);
        rest = after;
        if head.starts_with("@media") || head.starts_with("@supports") {
            if depth < DEEPEST {
                result.push_str(&format!("{head} {{ {} }}\n", scope_at(inside, frame, depth + 1)));
            }
        } else if head.starts_with("@page") {
            // Khổ giấy do ứng dụng quyết định.
        } else if head.starts_with('@') {
            result.push_str(&format!("{head} {{{inside}}}\n"));
        } else {
            let selectors: Vec<String> = head
                .split(',')
                .map(|selector| {
                    let selector = selector.trim();
                    let end = selector.find(|c: char| !c.is_ascii_alphanumeric()).unwrap_or(selector.len());
                    match selector[..end].to_ascii_lowercase().as_str() {
                        "html" if selector[end..].trim_start().starts_with("body") => format!("{frame}{}", &selector[end..].trim_start()[4..]),
                        "html" | "body" => format!("{frame}{}", &selector[end..]),
                        _ => format!("{frame} {selector}"),
                    }
                })
                .collect();
            result.push_str(&format!("{} {{{inside}}}\n", selectors.join(", ")));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tag(name: &str, id: &str, classes: &str) -> Tag {
        Tag::of(&Element::new(name).with("id", id).with("class", classes))
    }

    #[test]
    fn cascade() {
        let sheet = Sheet::parse(
            "/* x */ p { text-indent: 1em; font-style: italic } .c, h1 { text-align: center } p.c { text-indent: 0 } div.q > p { font-weight: bold }
             @media print { p { display: none } } @media amzn-kf8 { p { margin: 1em 2em } } p:first-child { display: none } #x { font-weight: normal }",
        );
        let style = sheet.style(&tag("p", "", "c"), &[tag("body", "", ""), tag("div", "", "q")], None);
        assert_eq!((style.indent, style.italic, style.bold, style.align, style.hidden), (Some(0.0), Some(true), Some(true), Some(Align::Center), None));
        assert_eq!((style.margin_top, style.margin_left), (Some(1.0), Some(2.0)));
        let far = sheet.style(&tag("p", "", ""), &[tag("div", "", "q"), tag("section", "", "")], Some("font-style: normal"));
        assert_eq!((far.bold, far.italic, far.align), (None, Some(false), None));
        assert_eq!(sheet.style(&tag("p", "x", ""), &[tag("div", "", "q")], None).bold, Some(false));
    }

    #[test]
    fn addresses() {
        assert_eq!(urls("a{background:url( 'x y.png' )} b{src:url(z.ttf)}").collect::<Vec<_>>(), ["x y.png", "z.ttf"]);
        let css = "@charset \"utf-8\"; @import url(http://a/b.css); @font-face { src: url(font.ttf) } @font-face { src: url(res:0) } p { background: url(http://x/y.png) }";
        let clean = clean(css, 1);
        assert_eq!(clean, "@font-face { src: url(res:0) } p { background: url() }");
    }

    #[test]
    fn no_spelling_hides_an_address() {
        let bad = [
            "p{background:URL(//may/x.png)}", r"p{background:\75rl(//may/x.png)}", r"p{background:\000075\72 l(//may/x.png)}", r"p{background:ur\6c(//may/x.png)}",
            "p{background:image-set('//may/x.png' 1x)}", "p{background:-webkit-image-set( \"//may/x.png\" 1x)}", r"p{background:image\2dset('//may/x.png' 1x)}", "@IMPORT '//may/x.css';", r"@\69mport '//may/x.css';",
            "p{content:'@import';background:image-set('//may/x.png')}", "/* \" */ p{background:url(//may/x.png)} /* \" */", "p{content:\"\n;background:url(//may/x.png)}", "p{content:'} b{background:url(//may/x.png)} '}",
            "@font-face{src:url(//may/x.ttf)}", "p{background:url('//may/x.png' foo('))')}", "×url(//may/x.png)", "p{background:url(//may/x.png", "p{background:url(res:0) ,url(//may/x.png)}", "//**/* x */ p{background:url(//may/x.png)}",
        ];
        for css in bad {
            let cleaned = clean(css, 1);
            // Chữ trong chuỗi `content` thì vô hại.
            let shown = scope(&cleaned, ".f");
            let last = map_urls(&shown, &|l| Some(l.to_owned()));
            for text in [cleaned, last] {
                assert!(!text.replace("'} b{background:url(//may/x.png)} '", "").contains("may"), "{css} -> {text}");
            }
        }
        assert_eq!(clean(r".sm\:x > p::before { content: '\201C url(x)'; background: URL( 'res:0' ) } q { fill: url(#a) }", 1), r".sm\3a x > p::before { content: '\201C url(x)'; background: url(res:0) } q { fill: url(#a) }");
        // Bỏ phần ở giữa thì hai mảnh không được dính lại thành `url(` hay `@import`.
        assert_eq!(clean("p{background:ur/**/l(//may/x.png)}", 1), "p{background:ur l(//may/x.png)}");
        assert_eq!(clean("ur@import;l(//may/x.png)", 1), "ur l(//may/x.png)");
        assert_eq!(clean("@im@import;port '//may/x.css';", 1), "@im port '//may/x.css';");
        assert_eq!(urls(r"a{b:url('x\'y.png')} c{d:URL(a\)b.png)}").collect::<Vec<_>>(), ["x'y.png", "a)b.png"]);
    }

    #[test]
    fn deep_or_long_css_does_not_hang() {
        let deep = "@media screen {".repeat(100_000);
        Sheet::parse(&deep);
        scope(&deep, ".x");
        let sheet = Sheet::parse(&format!("i {} p {{ color: red; font-weight: bold }}", "div ".repeat(20)));
        assert_eq!(sheet.style(&tag("p", "", ""), &vec![tag("div", "", ""); 150], None).bold, None);
        let sheet = Sheet::parse("i > div div > p { font-weight: bold }");
        assert_eq!(sheet.style(&tag("p", "", ""), &[tag("i", "", ""), tag("div", "", ""), tag("b", "", ""), tag("div", "", "")], None).bold, Some(true));
        assert_eq!(sheet.style(&tag("p", "", ""), &[tag("i", "", ""), tag("div", "", ""), tag("b", "", "")], None).bold, None);
    }

    #[test]
    fn scoping() {
        assert_eq!(scope("p, body.x { a: b } @media screen { h1 { c: d } } html body p { e: f } @page { margin: 0 }", ".f"), ".f p, .f.x { a: b }\n@media screen { .f h1 { c: d }\n }\n.f p { e: f }\n");
    }

    #[test]
    fn odd_css_is_harmless() {
        for css in ["{", "}", "@", "@media", "p{", "p", "/*", "url(", "p{a}", "é{é:é}", "@font-face", "@font-face{", "> p{color:red}", ". {font-weight:bold}"] {
            Sheet::parse(css);
            clean(css, 0);
            scope(css, ".x");
        }
    }
}
