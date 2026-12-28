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

/// Cắt ở dấu ngoặc nhọn đóng tương ứng.
fn block(text: &str) -> (&str, &str) {
    let mut depth = 0;
    for (position, c) in text.char_indices() {
        match c {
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
        parse_rules(&strip_comments(css), &mut rules);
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

fn parse_rules(css: &str, rules: &mut Vec<Rule>) {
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
                if head.starts_with("@media") && (head.contains("screen") || head.contains("all") || head.contains("amzn-kf8")) && !head.contains("not ") {
                    parse_rules(inside, rules);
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

fn matches(selector: &[Compound], tag: &Tag, ancestors: &[Tag]) -> bool {
    let Some((first, rest)) = selector.split_first() else { return true };
    if !fits(first, tag) {
        return false;
    }
    if rest.is_empty() {
        return true;
    }
    for (position, ancestor) in ancestors.iter().enumerate().rev() {
        if matches(rest, ancestor, &ancestors[..position]) {
            return true;
        }
        if first.direct {
            return false;
        }
    }
    false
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
pub fn urls(css: &str) -> impl Iterator<Item = String> + '_ {
    let mut rest = css;
    std::iter::from_fn(move || {
        let start = rest.find("url(")? + 4;
        let end = rest[start..].find(')').map_or(rest.len(), |e| start + e);
        let link = unquote(&rest[start..end]);
        rest = &rest[end..];
        Some(link)
    })
}

fn unquote(text: &str) -> String {
    text.trim().trim_matches(['"', '\'']).trim().to_owned()
}

/// Thay từng địa chỉ trong `url(...)`; `None` thì thay bằng một địa chỉ rỗng vô hại.
pub fn map_urls(css: &str, map: &dyn Fn(&str) -> Option<String>) -> String {
    let mut result = String::with_capacity(css.len());
    let mut rest = css;
    while let Some(start) = rest.find("url(") {
        result.push_str(&rest[..start]);
        let end = rest[start..].find(')').map_or(rest.len(), |e| start + e + 1);
        let link = unquote(rest[start + 4..end].trim_end_matches(')'));
        match map(&link) {
            Some(link) => result.push_str(&format!("url({link})")),
            None => result.push_str("url()"),
        }
        rest = &rest[end..];
    }
    result.push_str(rest);
    result
}

/// Bỏ `@import`, địa chỉ ra ngoài sách, và phông chữ không có trong sách.
pub fn clean(css: &str, resources: usize) -> String {
    let css = strip_comments(css);
    let mut result = String::with_capacity(css.len());
    let mut rest = css.as_str();
    while let Some(position) = rest.find('@') {
        result.push_str(&rest[..position]);
        rest = &rest[position..];
        let head = rest.get(..12).unwrap_or(rest).to_ascii_lowercase();
        if head.starts_with("@import") || head.starts_with("@charset") || head.starts_with("@namespace") {
            rest = rest.find(';').map_or("", |end| &rest[end + 1..]);
        } else if head.starts_with("@font-face") {
            let Some(open) = rest.find('{') else { break };
            let (inside, after) = block(&rest[open + 1..]);
            if urls(inside).any(|u| crate::model::parse_resource(&u).is_some_and(|r| r < resources)) {
                result.push_str(&rest[..rest.len() - after.len()]);
            }
            rest = after;
        } else {
            result.push('@');
            rest = &rest[1..];
        }
    }
    result.push_str(rest);
    // Thẻ đóng `</style` trong CSS sẽ làm hỏng trang HTML chứa nó.
    let cleaned = map_urls(&result, &|link| crate::model::parse_resource(link).filter(|r| *r < resources).map(|r| format!("res:{r}")));
    cleaned.replace('<', " ").replace("expression(", "(").trim().to_owned()
}

/// Giới hạn mọi luật vào bên trong `frame`; `body` và `html` thành chính khung đó.
pub fn scope(css: &str, frame: &str) -> String {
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
            result.push_str(&format!("{head} {{ {} }}\n", scope(inside, frame)));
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
