//! Từ những chữ rải trên trang dựng lại dòng, cột và đoạn văn.

use std::collections::{HashMap, HashSet};

use super::page::{Glyph, Page, Picture};
use crate::blocks::Look;

#[derive(Clone, Debug)]
pub struct Span {
    pub text: String,
    pub look: Look,
    pub link: Option<usize>,
}

/// Một dòng chữ liền, hoặc một ô khi dòng ấy thuộc bảng.
#[derive(Clone, Debug)]
struct Segment {
    x0: f32,
    x1: f32,
    y: f32,
    size: f32,
    spans: Vec<Span>,
    /// Độ rộng của từ đầu tiên.
    first_word: f32,
    /// Số chữ theo từng cỡ.
    sizes: Vec<(f32, usize)>,
}

impl Segment {
    fn text(&self) -> String {
        self.spans.iter().map(|s| s.text.as_str()).collect()
    }

    fn letters(&self) -> usize {
        self.spans.iter().map(|s| s.text.chars().count()).sum()
    }
}

#[derive(Clone, Debug)]
struct Line {
    cells: Vec<Segment>,
}

impl Line {
    fn x0(&self) -> f32 {
        self.cells[0].x0
    }

    fn x1(&self) -> f32 {
        self.cells[self.cells.len() - 1].x1
    }

    fn y(&self) -> f32 {
        self.main().y
    }

    fn size(&self) -> f32 {
        self.main().size
    }

    fn main(&self) -> &Segment {
        self.cells.iter().max_by_key(|c| c.letters()).expect("dòng luôn có chữ")
    }

    fn text(&self) -> String {
        self.cells.iter().map(Segment::text).collect::<Vec<_>>().join(" ")
    }

    fn is_bold(&self) -> bool {
        self.cells.iter().flat_map(|c| &c.spans).all(|s| s.look.bold || s.text.trim().is_empty())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Role {
    Text,
    /// Mục danh sách: chữ đã bỏ ký hiệu đầu dòng.
    Item(Option<i32>),
    Verse,
    Table(Vec<Vec<usize>>),
    Picture(usize),
}

#[derive(Clone, Debug)]
pub struct Paragraph {
    pub page: usize,
    /// Chân dòng đầu tiên.
    pub y: f32,
    pub size: f32,
    pub role: Role,
    pub spans: Vec<Span>,
    pub centered: bool,
    pub bold: bool,
    pub lines: usize,
    /// Dòng đầu thụt vào.
    pub indented: bool,
    /// Khối lùi vào cả hai bên: trích dẫn, thư từ.
    pub quoted: bool,
    /// Dòng cuối kéo tới sát lề phải: đoạn văn có thể còn tiếp ở cột hoặc trang sau.
    pub open: bool,
    x0: f32,
    x1: f32,
    bottom: f32,
}

impl Paragraph {
    pub fn text(&self) -> String {
        self.spans.iter().map(|s| s.text.as_str()).collect()
    }
}

// ---------------------------------------------------------------- Chữ thành dòng

const SHIFT: f32 = 0.15;

fn segments(page: &Page) -> Vec<Segment> {
    let mut all: Vec<Segment> = Vec::new();
    let mut open = false;
    let limit = if page.rough { 0.7 } else { SHIFT };
    for glyph in &page.glyphs {
        let blank = glyph.text.trim().is_empty();
        if let Some(last) = all.last_mut().filter(|_| open) {
            let size = last.size.max(glyph.size);
            let (gap, drop) = (glyph.x0 - last.x1, glyph.y - last.y);
            let near = gap < size * if drop.abs() > size * limit { 0.5 } else { 1.2 } && glyph.x0 > last.x1 - size * 0.6;
            let small = glyph.size < last.size * 0.85 || last.size < glyph.size * 0.85;
            if near && (drop.abs() <= size * limit || drop.abs() < size * 0.7 && small) {
                if !blank || gap < size * 0.3 {
                    push(last, glyph, gap, limit);
                }
                if !blank {
                    match last.sizes.iter_mut().find(|s| (s.0 - glyph.size).abs() < 0.1) {
                        Some(known) => known.1 += 1,
                        None => last.sizes.push((glyph.size, 1)),
                    }
                }
                continue;
            }
            // Dấu cách lạc giữa hai cột không nối chúng lại.
            if blank {
                continue;
            }
        }
        if blank {
            continue;
        }
        all.push(Segment {
            x0: glyph.x0,
            x1: glyph.x1,
            y: glyph.y,
            size: glyph.size,
            spans: vec![Span { text: glyph.text.clone(), look: glyph.look, link: glyph.link }],
            first_word: glyph.x1 - glyph.x0,
            sizes: vec![(glyph.size, 1)],
        });
        open = true;
    }
    for segment in &mut all {
        // Một chữ to lẫn trong dòng không làm cả dòng thành chữ to.
        segment.size = segment.sizes.iter().max_by_key(|s| s.1).map_or(segment.size, |s| s.0);
        while let Some(last) = segment.spans.last_mut() {
            last.text.truncate(last.text.trim_end().len());
            if last.text.is_empty() {
                segment.spans.pop();
            } else {
                break;
            }
        }
    }
    all.retain(|s| !s.spans.is_empty());
    all
}

fn push(segment: &mut Segment, glyph: &Glyph, gap: f32, limit: f32) {
    let mut look = glyph.look;
    let drop = glyph.y - segment.y;
    let size = segment.size.max(glyph.size);
    if drop.abs() > size * limit {
        if glyph.size < segment.size {
            look.shift = if drop < 0.0 { 1 } else { -1 };
        } else {
            // Chữ nhỏ đứng đầu dòng, như số chú thích: chính nó mới là chỉ số.
            segment.spans.iter_mut().for_each(|s| s.look.shift = if drop > 0.0 { 1 } else { -1 });
            (segment.y, segment.size) = (glyph.y, glyph.size);
        }
    } else if glyph.size > segment.size {
        segment.size = glyph.size;
    }
    let blank = glyph.text.trim().is_empty();
    let spaced = segment.spans.last().is_some_and(|s| s.text.ends_with(' '));
    let needs_space = !spaced && (blank || gap > glyph.size.min(segment.size) * 0.2);
    if needs_space && !blank {
        append(segment, " ", glyph.look, glyph.link);
    }
    let first = !segment.spans.iter().any(|s| s.text.contains(' '));
    if blank {
        if !spaced {
            append(segment, " ", look, glyph.link);
        }
    } else {
        append(segment, &glyph.text, look, glyph.link);
        segment.x1 = segment.x1.max(glyph.x1);
        if first {
            segment.first_word = segment.x1 - segment.x0;
        }
    }
}

fn append(segment: &mut Segment, text: &str, look: Look, link: Option<usize>) {
    match segment.spans.last_mut() {
        Some(last) if last.link == link && (last.look == look || text == " ") => last.text.push_str(text),
        _ => segment.spans.push(Span { text: text.to_owned(), look, link }),
    }
}

/// Các mẩu chữ cùng chân dòng thành một dòng, từ trên xuống.
fn lines(mut segments: Vec<Segment>) -> Vec<Line> {
    segments.sort_by(|a, b| a.y.total_cmp(&b.y));
    let mut lines: Vec<Line> = Vec::new();
    for segment in segments {
        match lines.last_mut() {
            Some(line) if (segment.y - line.y()).abs() < segment.size.min(line.size()) * 0.4 => line.cells.push(segment),
            _ => lines.push(Line { cells: vec![segment] }),
        }
    }
    for line in &mut lines {
        line.cells.sort_by(|a, b| a.x0.total_cmp(&b.x0));
        // Khoảng hở nhỏ chỉ là dấu cách bị kéo giãn cho đều lề.
        let mut cells: Vec<Segment> = Vec::new();
        for cell in line.cells.drain(..) {
            match cells.last_mut() {
                Some(last) if cell.x0 - last.x1 < last.size.max(cell.size) * 1.8 => {
                    if cell.x0 - last.x1 > last.size * 0.1 {
                        if let Some(span) = last.spans.last_mut() {
                            span.text.push(' ');
                        }
                    }
                    last.x1 = last.x1.max(cell.x1);
                    if cell.letters() > last.letters() {
                        (last.y, last.size) = (cell.y, cell.size);
                    }
                    last.spans.extend(cell.spans);
                }
                _ => cells.push(cell),
            }
        }
        line.cells = cells;
    }
    lines
}

// ---------------------------------------------------------------- Đầu trang, chân trang

/// Dạng rút gọn để so các trang với nhau: số nào cũng như số nào.
fn pattern(text: &str) -> String {
    let mut pattern = String::new();
    for word in text.split_whitespace() {
        let bare = word.trim_matches(|c: char| !c.is_alphanumeric());
        let is_number = !bare.is_empty() && (bare.bytes().all(|b| b.is_ascii_digit()) || bare.len() <= 7 && bare.bytes().all(|b| b"ivxlc".contains(&b)));
        pattern.push_str(if is_number { "#" } else { word });
        pattern.push(' ');
    }
    pattern.trim().to_lowercase()
}

/// Bỏ tên sách, tên chương và số trang lặp lại ở mép trên và mép dưới.
fn drop_margins(pages: &mut [Vec<Segment>], heights: &[f32], body: f32) {
    // Mẫu chữ, mép nào, và các trang có nó.
    let mut found: HashMap<(String, bool), Vec<usize>> = HashMap::new();
    let mut edges: Vec<Vec<(f32, String, bool)>> = Vec::new();
    for (number, segments) in pages.iter().enumerate() {
        let lines = lines(segments.clone());
        let mut edge = Vec::new();
        for (index, line) in lines.iter().enumerate() {
            let top = index < 2 && line.y() < heights[number] * 0.15;
            let bottom = index + 2 >= lines.len() && line.y() > heights[number] * 0.85;
            if (top || bottom) && line.size() < body * 1.25 {
                let pattern = pattern(&line.text());
                found.entry((pattern.clone(), top)).or_default().push(number);
                edge.push((line.y(), pattern, top));
            }
        }
        edges.push(edge);
    }
    let repeated: HashSet<&(String, bool)> = found
        .iter()
        .filter(|((pattern, _), pages)| {
            let close = pages.windows(2).filter(|w| w[1] - w[0] <= 2).count();
            let enough = if pattern == "#" { 2 } else { 3 };
            pages.len() >= enough && close * 2 >= pages.len()
        })
        .map(|(key, _)| key)
        .collect();
    for (segments, edge) in pages.iter_mut().zip(edges) {
        for (y, pattern, top) in edge {
            if repeated.contains(&(pattern, top)) {
                segments.retain(|s| (s.y - y).abs() >= s.size * 0.4);
            }
        }
    }
}

// ---------------------------------------------------------------- Cột

struct Region {
    lines: Vec<Line>,
    left: f32,
    right: f32,
}

/// Khe trống dọc chia những dòng này thành hai cột văn xuôi.
fn gutter(lines: &[Line], left: f32, right: f32) -> Option<f32> {
    let size = lines.iter().map(Line::size).sum::<f32>() / lines.len().max(1) as f32;
    let mut taken: Vec<(f32, f32)> = lines.iter().flat_map(|l| &l.cells).map(|c| (c.x0, c.x1)).collect();
    taken.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut best: Option<(f32, f32)> = None;
    let mut reach = left;
    for (x0, x1) in taken {
        if x0 - reach > size * 0.8 && reach > left + (right - left) * 0.15 && best.is_none_or(|b| x0 - reach > b.0) {
            best = Some((x0 - reach, (x0 + reach) / 2.0));
        }
        reach = reach.max(x1);
    }
    let middle = best?.1;
    // Bảng cũng có khe dọc, nhưng ô của bảng hiếm khi kín chiều ngang; dòng văn xuôi thì gần như luôn kín.
    let is_prose = |inside: &dyn Fn(&Segment) -> bool| {
        let rows: Vec<(f32, f32, usize)> = lines
            .iter()
            .filter_map(|l| {
                let cells: Vec<&Segment> = l.cells.iter().filter(|c| inside(c)).collect();
                Some((cells.first()?.x0, cells.last()?.x1, cells.iter().map(|c| c.letters()).sum()))
            })
            .collect();
        let (low, high) = rows.iter().fold((f32::MAX, f32::MIN), |(l, h), r| (l.min(r.0), h.max(r.1)));
        let full = rows.iter().filter(|r| r.1 - r.0 > (high - low) * 0.75).count();
        rows.len() >= 4 && full * 2 >= rows.len() && rows.iter().map(|r| r.2).sum::<usize>() >= rows.len() * 12 && high - low > (right - left) * 0.15
    };
    (is_prose(&|c| c.x1 <= middle) && is_prose(&|c| c.x0 >= middle)).then_some(middle)
}

/// Chia trang thành các vùng theo thứ tự đọc.
fn regions(all: Vec<Line>, depth: usize, target: &mut Vec<Vec<Line>>) {
    let left = all.iter().map(Line::x0).fold(f32::MAX, f32::min);
    let right = all.iter().map(Line::x1).fold(f32::MIN, f32::max);
    // Khúc dài nhất gồm những dòng liền nhau mà chia được thành hai cột.
    let mut best: Option<(usize, usize, f32)> = None;
    if depth < 4 && all.len() >= 4 {
        for start in 0..all.len() - 3 {
            if best.is_some_and(|b| b.1 - b.0 >= all.len() - start) {
                break;
            }
            for end in (start + 4..=all.len()).rev() {
                if best.is_some_and(|b| b.1 - b.0 >= end - start) {
                    break;
                }
                if let Some(middle) = gutter(&all[start..end], left, right) {
                    best = Some((start, end, middle));
                    break;
                }
            }
        }
    }
    let Some((start, end, middle)) = best else {
        if !all.is_empty() {
            target.push(all);
        }
        return;
    };
    let mut rest = all;
    let after = rest.split_off(end);
    let columns = rest.split_off(start);
    if !rest.is_empty() {
        regions(rest, depth + 1, target);
    }
    let cells: Vec<Segment> = columns.into_iter().flat_map(|l| l.cells).collect();
    let (one, two): (Vec<Segment>, Vec<Segment>) = cells.into_iter().partition(|c| c.x0 < middle);
    regions(lines(one), depth + 1, target);
    regions(lines(two), depth + 1, target);
    if !after.is_empty() {
        regions(after, depth + 1, target);
    }
}

// ---------------------------------------------------------------- Đoạn văn

/// Ký hiệu đầu mục: `Some(None)` là dấu chấm tròn, `Some(Some(3))` là "3.".
fn marker(text: &str) -> Option<(Option<i32>, usize)> {
    let mut words = text.split_inclusive(' ');
    let first = words.next()?;
    let rest = words.next()?;
    if rest.trim().is_empty() {
        return None;
    }
    let word = first.trim();
    if matches!(word, "•" | "◦" | "▪" | "■" | "●" | "○" | "‣" | "–" | "-" | "*" | "·" | "\u{f0b7}" | "\u{f0a7}" | "➢" | "✓" | "o") {
        return (word != "o").then_some((None, first.len()));
    }
    let number: i32 = word.strip_suffix(['.', ')'])?.parse().ok()?;
    (0..=999).contains(&number).then_some((Some(number), first.len()))
}

/// Dòng của trang mục lục in sẵn: "Chương 1 ........ 12". Trả về phần chữ.
fn without_leader(line: &mut Line) -> bool {
    let text = line.text();
    let trimmed = text.trim_end_matches(|c: char| c.is_ascii_digit() || "ivxlc ".contains(c));
    let dots = trimmed.chars().rev().take_while(|c| ".…·_ ".contains(*c)).filter(|c| *c != ' ').count();
    let dots = dots + 2 * trimmed.chars().rev().take_while(|c| ".…·_ ".contains(*c)).filter(|c| *c == '…').count();
    if dots < 4 || trimmed.len() == text.len() {
        return false;
    }
    let mut keep = trimmed.trim_end_matches([' ', '.', '…', '·', '_']).chars().count();
    if keep == 0 {
        return false;
    }
    let mut merged = line.cells[0].clone();
    merged.spans = Vec::new();
    for (index, cell) in line.cells.iter().enumerate() {
        if index > 0 && keep > 0 {
            keep = keep.saturating_sub(1);
            if let Some(last) = merged.spans.last_mut() {
                last.text.push(' ');
            }
        }
        for span in &cell.spans {
            let count = span.text.chars().count().min(keep);
            if count > 0 {
                merged.spans.push(Span { text: span.text.chars().take(count).collect(), ..span.clone() });
                keep -= count;
            }
        }
    }
    line.cells = vec![merged];
    true
}

/// Từ đã gặp trong sách, để biết "vi-\nệc" là một từ còn "đỏ-\nđen" thì giữ dấu nối.
pub struct Words {
    counts: HashMap<String, usize>,
    /// Gạch ngang dài viết liền: "một—hai", không phải "một — hai".
    tight_dash: bool,
    /// Sách có tự ngắt từ ở cuối dòng không. Nếu không, dấu nối cuối dòng là dấu nối thật.
    hyphenates: bool,
}

impl Words {
    fn collect(pages: &[Vec<Segment>]) -> Words {
        let mut counts: HashMap<String, usize> = HashMap::new();
        let (mut tight, mut spaced) = (0, 0);
        for segment in pages.iter().flatten() {
            let text = segment.text();
            tight += text.matches(|c| c == '—').count();
            spaced += 2 * text.matches(" — ").count();
            for word in text.split_whitespace() {
                // Nửa từ ở cuối dòng không phải là một từ.
                if !(word.ends_with(['-', '\u{ad}', '\u{2010}']) && text.trim_end().ends_with(word)) {
                    *counts.entry(word.trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase()).or_default() += 1;
                }
            }
        }
        let mut words = Words { counts, tight_dash: tight > spaced, hyphenates: true };
        let (mut broken, mut whole) = (0, 0);
        for pair in pages.iter().flat_map(|p| p.windows(2)) {
            let (before, after) = (pair[0].text(), pair[1].text());
            if let Some(half) = before.trim_end().strip_suffix('-').filter(|_| after.starts_with(char::is_lowercase)) {
                let half = half.rsplit(|c: char| !c.is_alphanumeric()).next().unwrap_or_default();
                let other = after.split(|c: char| !c.is_alphanumeric()).next().unwrap_or_default();
                whole += 1;
                broken += usize::from(words.has(&format!("{half}{other}"), 1));
            }
        }
        words.hyphenates = whole < 5 || broken * 5 > whole * 2;
        words
    }

    fn has(&self, word: &str, times: usize) -> bool {
        word.chars().count() > 1 && self.counts.get(&word.to_lowercase()).is_some_and(|c| *c >= times)
    }

    /// Nối dòng sau vào dòng trước.
    pub fn join(&self, spans: &mut Vec<Span>, next: Vec<Span>) {
        let Some(last) = spans.last_mut() else {
            *spans = next;
            return;
        };
        let start = next.first().and_then(|s| s.text.chars().next()).unwrap_or(' ');
        let end = last.text.trim_end().chars().last().unwrap_or(' ');
        let before = last.text.trim_end().trim_end_matches(['-', '\u{ad}', '\u{2010}']);
        if matches!(end, '-' | '\u{ad}' | '\u{2010}') && start.is_alphabetic() && before.ends_with(char::is_alphabetic) {
            let half = before.rsplit(|c: char| !c.is_alphanumeric()).next().unwrap_or_default();
            let other = next[0].text.split(|c: char| !c.is_alphanumeric()).next().unwrap_or_default();
            let (joined, hyphenated) = (format!("{half}{other}").to_lowercase(), format!("{half}-{other}").to_lowercase());
            // Nửa sau luôn được đếm một lần vì chính nó đứng đầu dòng này.
            let two_words = self.has(half, 1) && self.has(other, 2);
            let keep = end == '-' && !self.has(&joined, 1) && (!self.hyphenates || self.has(&hyphenated, 1) || start.is_uppercase() || two_words);
            let length = before.len();
            last.text.truncate(length);
            if keep {
                last.text.push('-');
            }
        } else if !(is_cjk(end) && is_cjk(start)) && !last.text.ends_with(' ') && !(self.tight_dash && (end == '—' || start == '—')) {
            last.text.push(' ');
        }
        for span in next {
            match spans.last_mut() {
                Some(last) if last.look == span.look && last.link == span.link => last.text.push_str(&span.text),
                _ => spans.push(span),
            }
        }
    }
}

fn is_cjk(c: char) -> bool {
    matches!(c, '\u{3000}'..='\u{30ff}' | '\u{3400}'..='\u{9fff}' | '\u{f900}'..='\u{faff}' | '\u{ff00}'..='\u{ffef}')
}

fn spans_of(line: Line) -> Vec<Span> {
    let mut spans: Vec<Span> = Vec::new();
    for cell in line.cells {
        if let Some(last) = spans.last_mut() {
            last.text.push(' ');
        }
        spans.extend(cell.spans);
    }
    spans
}

/// Những khối lùi vào cả hai bên và đều hai lề: lề trái, lề phải của khối cho từng dòng.
fn quotes(lines: &[Line], left: f32, right: f32) -> Vec<Option<(f32, f32)>> {
    let mut frames = vec![None; lines.len()];
    let mut start = 0;
    while start < lines.len() {
        let (size, mut low) = (lines[start].size(), lines[start].x0());
        let mut end = start + 1;
        // Dòng đầu đoạn trong khối có thể thụt thêm.
        while end < lines.len() && lines[end].cells.len() == 1 && (lines[end].size() - size).abs() < 0.6 && (lines[end].x0() - low).abs() < size * 2.5 && lines[end].x0() - left > size * 0.9 {
            low = low.min(lines[end].x0());
            end += 1;
        }
        let run = &lines[start..end];
        let high = run.iter().map(Line::x1).fold(f32::MIN, f32::max);
        let full = run.iter().filter(|l| high - l.x1() < 2.0).count();
        let flush = run.iter().filter(|l| l.x0() - low < 1.5).count();
        let solid = if run.len() == 2 { run[0].x1() == high && run[0].x1() - run[0].x0() > (right - left) * 0.5 } else { full >= 2 && full * 2 + 1 >= run.len() };
        if run.len() >= 2 && low - left > size * 0.9 && right - high > size * 0.9 && solid && flush * 2 >= run.len() {
            frames[start..end].fill(Some((low, high)));
        }
        start = end;
    }
    frames
}

struct Builder<'a> {
    page: usize,
    body: f32,
    /// Khoảng thụt đầu dòng thường dùng trong sách.
    indent: Option<f32>,
    words: &'a Words,
    paragraphs: Vec<Paragraph>,
}

impl Builder<'_> {
    fn region(&mut self, region: Region) {
        let Region { lines, left, right } = region;
        let mut steps: Vec<f32> = lines.windows(2).filter(|w| (w[0].size() - w[1].size()).abs() < 0.5).map(|w| (w[1].y() - w[0].y()) / w[1].size()).filter(|s| *s < 2.6).collect();
        steps.sort_by(f32::total_cmp);
        // Khoảng cách dòng bình thường: lấy phía nhỏ, vì khoảng cách giữa các đoạn làm lệch trung vị.
        let step = steps.get(steps.len() / 3).copied().unwrap_or(1.2);
        let frames = quotes(&lines, left, right);
        let (whole_left, whole_right) = (left, right);
        let is_symmetric = |l: &Line| (l.x0() - left - (right - l.x1())).abs() < l.size() * 1.2 && l.cells.len() == 1;
        let indent = self.indent;
        let is_first_line = |x0: f32| indent.is_some_and(|i| (x0 - left - i).abs() < 1.5);
        let is_centered = |l: &Line| l.x0() - left > l.size() * 1.5 && is_symmetric(l) && !is_first_line(l.x0());

        let first = self.paragraphs.len();
        let mut previous: Option<Line> = None;
        let mut table: Vec<Line> = Vec::new();
        for (mut line, frame) in lines.into_iter().zip(frames) {
            let quoted = frame.is_some();
            let (left, right) = frame.unwrap_or((whole_left, whole_right));
            let leader = without_leader(&mut line);
            let marked = marker(&line.text()).filter(|_| line.cells.len() == 1 || line.cells[0].letters() <= 4);
            if line.cells.len() >= 2 && !leader && marked.is_none() {
                table.push(line.clone());
                previous = Some(line);
                continue;
            }
            self.table(&mut table);
            let size = line.size();
            let centered = !quoted && is_centered(&line);
            // Dòng đầu của một tiêu đề giữa trang có thể dài kín cột.
            if let (true, Some(before), Some(current)) = (centered, &previous, self.paragraphs[first..].last_mut()) {
                current.centered |= current.lines == 1 && current.role == Role::Text && is_symmetric(before) && !is_first_line(before.x0()) && before.x1() + size * 0.25 + line.cells[0].first_word >= right - size * 0.6;
            }
            let indented = !centered && line.x0() - left > size * 0.7;
            let starts = match (&previous, self.paragraphs[first..].last()) {
                (Some(before), Some(current)) if current.role == Role::Text || matches!(current.role, Role::Item(_)) => {
                    let gap = (line.y() - before.y()) / size.max(before.size());
                    let same_size = (size - before.size()).abs() < size.max(before.size()) * 0.07;
                    // Từ bị ngắt ở cuối dòng thì đoạn chắc chắn chưa hết.
                    let broken = before.text().ends_with(['-', '\u{ad}', '\u{2010}']) && line.text().starts_with(char::is_lowercase);
                    let short = !broken && before.x1() + size * 0.25 + line.cells[0].first_word < right - size * 0.6;
                    let deeper = line.x0() - before.x0();
                    // Đoạn treo: mọi dòng sau dòng đầu đều thụt vào.
                    let hanging = matches!(current.role, Role::Item(_)) && deeper > -size * 0.3 && line.x0() > current.x0 + size * 0.3;
                    let speech = current.lines == 1 && deeper.abs() < 1.5 && is_first_line(before.x0()) && !hanging;
                    !same_size
                        || speech
                        || quoted != current.quoted
                        || gap > step * 1.35 + 0.05
                        || gap < 0.5
                        || marked.is_some()
                        || leader
                        || before.is_bold() != line.is_bold() && short
                        || centered != current.centered && (short || deeper.abs() > size * 1.5)
                        || !centered && !hanging && deeper > size * 0.7 && indented
                        || !centered && deeper < -size * 0.7 && current.lines > 1
                        || !centered && short
                }
                _ => true,
            };
            let role = match marked {
                Some((number, _)) => Role::Item(number),
                None => Role::Text,
            };
            let (x0, x1, y, bold) = (line.x0(), line.x1(), line.y(), line.is_bold());
            let open = x1 > right - size * 2.5 && !leader;
            previous = Some(line.clone());
            if !starts {
                let current = self.paragraphs.last_mut().expect("đã có đoạn");
                self.words.join(&mut current.spans, spans_of(line));
                current.lines += 1;
                current.bold &= bold;
                current.open = open;
                current.bottom = y;
                current.x1 = current.x1.max(x1);
                continue;
            }
            let mut spans = spans_of(line);
            if let Some((_, length)) = marked {
                drop_start(&mut spans, length);
            }
            self.paragraphs.push(Paragraph { page: self.page, y, size, role, spans, centered, bold, lines: 1, indented, quoted, open, x0, x1, bottom: y });
        }
        self.table(&mut table);
        let left = self.indent.map(|i| left + i);
        self.verses(first, step, left);
    }

    /// Những dòng gồm nhiều ô, thẳng cột với nhau, thành bảng; nếu không thì mỗi dòng một đoạn.
    fn table(&mut self, rows: &mut Vec<Line>) {
        if rows.is_empty() {
            return;
        }
        let rows = std::mem::take(rows);
        let mut columns: Vec<(f32, f32)> = Vec::new();
        for cell in rows.iter().flat_map(|r| &r.cells) {
            columns.push((cell.x0, cell.x1));
        }
        columns.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut merged: Vec<(f32, f32)> = Vec::new();
        for (x0, x1) in columns {
            match merged.last_mut() {
                Some(last) if x0 < last.1 + self.body * 0.3 => last.1 = last.1.max(x1),
                _ => merged.push((x0, x1)),
            }
        }
        let (y, bottom) = (rows[0].y(), rows[rows.len() - 1].y());
        let (x0, x1) = (merged[0].0, merged[merged.len() - 1].1);
        let base = Paragraph { page: self.page, y, size: rows[0].size(), role: Role::Text, spans: Vec::new(), centered: false, bold: false, lines: rows.len(), indented: false, quoted: false, open: false, x0, x1, bottom };
        if rows.len() >= 2 && merged.len() >= 2 {
            let mut spans = Vec::new();
            let mut table = Vec::new();
            for row in rows {
                let mut counts = vec![0; merged.len()];
                for cell in row.cells {
                    let column = merged.iter().position(|c| cell.x0 >= c.0 - 0.1 && cell.x0 <= c.1).unwrap_or(0);
                    counts[column] += cell.spans.len();
                    spans.extend(cell.spans);
                }
                table.push(counts);
            }
            self.paragraphs.push(Paragraph { role: Role::Table(table), spans, ..base });
        } else {
            for row in rows {
                let (y, bold, size) = (row.y(), row.is_bold(), row.size());
                self.paragraphs.push(Paragraph { y, bottom: y, bold, size, lines: 1, spans: spans_of(row), ..base.clone() });
            }
        }
    }

    /// Nhiều dòng ngắn liền nhau, không thụt dòng, không cách đoạn: thơ, địa chỉ. Giữ chỗ xuống dòng.
    fn verses(&mut self, first: usize, step: f32, first_line: Option<f32>) {
        let mut index = first;
        while index + 1 < self.paragraphs.len() {
            let (current, next) = (&self.paragraphs[index], &self.paragraphs[index + 1]);
            // Mỗi dòng đều thụt đúng bằng đầu đoạn: lời thoại ngắn, không phải thơ.
            let is_speech = |p: &Paragraph| !p.centered && first_line.is_some_and(|x| (p.x0 - x).abs() < 1.5);
            let fits = !current.quoted && !next.quoted && !is_speech(next) && !(current.role == Role::Text && is_speech(current)) && matches!(current.role, Role::Text | Role::Verse)
                && next.role == Role::Text
                && next.lines == 1
                && (current.role == Role::Verse || current.lines == 1)
                && !current.open
                && current.centered == next.centered
                && current.bold == next.bold
                && (current.size - next.size).abs() < 0.5
                && current.size < self.body * 1.12
                && !(current.bold && current.lines == 1 && next.bold)
                && (next.centered || (next.x0 - current.x0).abs() < current.size * 3.0)
                && (next.y - current.bottom) / current.size <= step * 1.35 + 0.05
                && next.y > current.bottom;
            if !fits {
                index += 1;
                continue;
            }
            let next = self.paragraphs.remove(index + 1);
            let current = &mut self.paragraphs[index];
            current.role = Role::Verse;
            if let Some(last) = current.spans.last_mut() {
                last.text.push('\n');
            }
            current.spans.extend(next.spans);
            current.lines += 1;
            current.bottom = next.bottom;
            current.open = next.open;
        }
    }
}

fn drop_start(spans: &mut Vec<Span>, mut length: usize) {
    while length > 0 && !spans.is_empty() {
        let first = spans[0].text.len();
        if first <= length {
            length -= first;
            spans.remove(0);
        } else {
            spans[0].text.drain(..length);
            length = 0;
        }
    }
    if let Some(first) = spans.first_mut() {
        first.text = first.text.trim_start().to_owned();
    }
}

/// Chữ cái đầu chương phóng to nhiều dòng: gắn lại vào đầu dòng bên phải nó.
fn attach_capitals(segments: &mut Vec<Segment>, body: f32) {
    let capitals: Vec<Segment> = segments.iter().filter(|s| s.size > body * 1.8 && s.letters() <= 2 && s.text().chars().any(char::is_alphabetic)).cloned().collect();
    for capital in capitals {
        let beside = |s: &Segment| s.size < capital.size * 0.7 && s.y > capital.y - capital.size && s.y < capital.y + body * 0.4 && s.x0 >= capital.x1 - body * 0.5 && s.x0 < capital.x1 + body * 1.5;
        let Some(first) = segments.iter().enumerate().filter(|(_, s)| beside(s)).min_by(|a, b| a.1.y.total_cmp(&b.1.y)).map(|(i, _)| i) else { continue };
        let mut spans = capital.spans.clone();
        spans.append(&mut segments[first].spans);
        segments[first].spans = spans;
        for segment in segments.iter_mut().filter(|s| beside(s)) {
            segment.x0 = capital.x0;
        }
        segments.retain(|s| s.x0 != capital.x0 || s.y != capital.y || s.size != capital.size);
    }
}

pub struct Layout {
    pub paragraphs: Vec<Paragraph>,
    /// Cỡ chữ của thân bài.
    pub body: f32,
    pub words: Words,
}

/// `pictures` là những ảnh đáng giữ của từng trang.
pub fn arrange(pages: &[Page], pictures: &[Vec<(usize, Picture)>]) -> Layout {
    let mut all: Vec<Vec<Segment>> = pages.iter().map(segments).collect();
    let mut sizes: HashMap<i32, usize> = HashMap::new();
    for segment in all.iter().flatten() {
        *sizes.entry((segment.size * 4.0).round() as i32).or_default() += segment.letters();
    }
    let body = sizes.iter().max_by_key(|(size, count)| (**count, -**size)).map_or(10.0, |(size, _)| *size as f32 / 4.0);
    drop_margins(&mut all, &pages.iter().map(|p| p.height).collect::<Vec<_>>(), body);
    all.iter_mut().for_each(|s| attach_capitals(s, body));
    let words = Words::collect(&all);

    let mut split: Vec<Vec<Vec<Line>>> = Vec::new();
    for segments in all {
        let mut target = Vec::new();
        regions(lines(segments), 0, &mut target);
        split.push(target);
    }
    // Lề của trang chẵn và trang lẻ có thể khác nhau: lấy lề trái hay gặp nhất, lề phải xa nhất hay gặp.
    let usual = |parity: usize| {
        let mut left: HashMap<i32, usize> = HashMap::new();
        let mut right: HashMap<i32, usize> = HashMap::new();
        for lines in split.iter().skip(parity).step_by(2).filter(|p| p.len() == 1).flatten() {
            for line in lines.iter().filter(|l| (l.size() - body).abs() < 0.6) {
                *left.entry((line.x0() / 2.0).round() as i32).or_default() += 1;
                *right.entry((line.x1() / 2.0).round() as i32).or_default() += 1;
            }
        }
        let total: usize = left.values().sum();
        if total < 12 {
            return None;
        }
        // Dòng văn dài phủ kín từ lề này tới lề kia; những lề hiếm gặp là của bảng, chú thích.
        let low = left.iter().filter(|(_, c)| **c * 10 >= total).map(|(x, _)| *x).min();
        let high = right.iter().filter(|(_, c)| **c * 20 >= total).map(|(x, _)| *x).max();
        Some((low.or_else(|| left.iter().max_by_key(|(_, c)| **c).map(|(x, _)| *x))? as f32 * 2.0, high.or_else(|| right.keys().max().copied())? as f32 * 2.0))
    };
    let usual = [usual(0), usual(1)];

    // Khoảng thụt đầu dòng: dòng thụt vào mà dòng ngay sau nó lại sát lề.
    let mut indents: HashMap<i32, usize> = HashMap::new();
    let mut count = 0;
    for (number, lines) in split.iter().enumerate().flat_map(|(n, p)| p.iter().map(move |l| (n, l))) {
        let left = usual[number % 2].map_or_else(|| lines.iter().map(Line::x0).fold(f32::MAX, f32::min), |u| u.0);
        for pair in lines.windows(2) {
            if (pair[0].size() - body).abs() < 0.6 && (pair[1].size() - body).abs() < 0.6 && (pair[1].x0() - left).abs() < 1.5 {
                count += 1;
                let indent = pair[0].x0() - left;
                if (body * 0.7..body * 6.0).contains(&indent) {
                    *indents.entry(indent.round() as i32).or_default() += 1;
                }
            }
        }
    }
    let indent = indents.into_iter().max_by_key(|(_, c)| *c).filter(|(_, c)| *c * 25 >= count && *c >= 3).map(|(i, _)| i as f32);

    let mut paragraphs = Vec::new();
    for (number, regions) in split.into_iter().enumerate() {
        let mut builder = Builder { page: number, body, indent, words: &words, paragraphs: Vec::new() };
        let single = regions.len() == 1;
        for lines in regions {
            let mut left = lines.iter().map(Line::x0).fold(f32::MAX, f32::min);
            let mut right = lines.iter().map(Line::x1).fold(f32::MIN, f32::max);
            if let Some((low, high)) = usual[number % 2].filter(|_| single) {
                (left, right) = (left.min(low), right.max(high));
                // Một dòng lấn ra ngoài lề không làm cả trang bị coi là thụt vào.
                if lines.iter().filter(|l| l.x0() < low - body).count() * 5 < lines.len() {
                    left = low;
                }
            } else if single && right - left < pages[number].width * 0.5 {
                // Trang chỉ có vài dòng ngắn: coi như hai lề bằng nhau.
                right = right.max(pages[number].width - left);
            }
            builder.region(Region { lines, left, right });
        }
        for (resource, picture) in &pictures[number] {
            let place = builder.paragraphs.iter().position(|p| p.y > picture.y1 - body * 0.5 && p.x0 < picture.x1 && p.x1 > picture.x0).unwrap_or(builder.paragraphs.len());
            builder.paragraphs.insert(
                place,
                Paragraph {
                    page: number,
                    y: picture.y0,
                    size: body,
                    role: Role::Picture(*resource),
                    spans: Vec::new(),
                    centered: true,
                    bold: false,
                    lines: 0,
                    indented: false,
                    quoted: false,
                    open: false,
                    x0: picture.x0,
                    x1: picture.x1,
                    bottom: picture.y1,
                },
            );
        }
        paragraphs.append(&mut builder.paragraphs);
    }
    Layout { paragraphs, body, words }
}

/// Nối đoạn văn bị ngắt vì hết cột hoặc hết trang. Chú thích cuối trang đứng chen giữa thì lùi ra sau.
pub fn join_breaks(layout: &mut Layout) {
    let indented = layout.paragraphs.iter().filter(|p| p.role == Role::Text && p.indented && p.lines > 1).count();
    let plain = layout.paragraphs.iter().filter(|p| p.role == Role::Text && !p.indented && p.lines > 1).count();
    let uses_indent = indented > plain;
    let body = layout.body;
    let mut joined: Vec<Paragraph> = Vec::with_capacity(layout.paragraphs.len());
    for paragraph in layout.paragraphs.drain(..) {
        let is_text = |p: &Paragraph| matches!(p.role, Role::Text | Role::Item(_)) && !p.centered;
        // Tìm ngược qua ảnh và chữ nhỏ cuối trang trước.
        let candidate = joined.iter().rposition(|p| !matches!(p.role, Role::Picture(_)) && !(p.size < body * 0.93 && paragraph.size >= body * 0.93));
        let candidate = candidate.filter(|c| {
            let last = &joined[*c];
            let first = paragraph.text().chars().find(|c| c.is_alphanumeric()).unwrap_or(' ');
            let end = last.text().trim_end().trim_end_matches(['"', '”', '’', ')', '»']).chars().last().unwrap_or(' ');
            let elsewhere = paragraph.page == last.page + 1 || paragraph.page == last.page && paragraph.y < last.bottom;
            let goes_on = first.is_lowercase() || !matches!(end, '.' | '!' | '?' | '…' | ':') || uses_indent;
            elsewhere && last.open && is_text(last) && paragraph.role == Role::Text && is_text(&paragraph) && !paragraph.indented && (last.size - paragraph.size).abs() < 0.6 && last.bold == paragraph.bold && goes_on
        });
        match candidate {
            Some(index) => {
                let last = &mut joined[index];
                layout.words.join(&mut last.spans, paragraph.spans);
                last.lines += paragraph.lines;
                last.open = paragraph.open;
                // Vị trí cuối đoạn chuyển sang trang mới, để đoạn dài hơn một trang vẫn nối tiếp được.
                last.bottom = paragraph.bottom;
                if paragraph.page != last.page {
                    last.page = paragraph.page;
                    last.y = f32::MIN;
                }
            }
            None => joined.push(paragraph),
        }
    }
    layout.paragraphs = joined;
}
