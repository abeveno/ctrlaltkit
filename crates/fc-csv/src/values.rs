//! Hiểu nội dung cột: số, ngày hay chữ, để xếp, lọc và tính tổng cho đúng.

use std::cmp::Ordering;
use std::collections::HashSet;

use fc_model::lang::{Language, current};
use rayon::prelude::*;
use unicode_normalization::UnicodeNormalization;

use crate::Document;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Meaning {
    Number,
    Date,
    Text,
}

/// Cách đọc các ô của một cột.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shape {
    pub meaning: Meaning,
    /// Dấu phẩy là phần lẻ: 1.234,56.
    comma: bool,
    /// 31/12 chứ không phải 12/31.
    day_first: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Key {
    Number(f64),
    Text(Vec<Part>, String),
    Empty,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Part {
    Number(u64),
    Text(String),
}

/// Tổng kết các ô đang chọn.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Summary {
    pub cells: usize,
    pub filled: usize,
    pub numbers: usize,
    pub sum: f64,
    pub least: f64,
    pub most: f64,
}

pub(crate) fn compare(a: &Key, b: &Key, descending: bool) -> Ordering {
    let order = match (a, b) {
        // Ô trống luôn ở cuối, dù xếp xuôi hay ngược.
        (Key::Empty, Key::Empty) => return Ordering::Equal,
        (Key::Empty, _) => return Ordering::Greater,
        (_, Key::Empty) => return Ordering::Less,
        (Key::Number(a), Key::Number(b)) => a.total_cmp(b),
        (Key::Number(_), _) => Ordering::Less,
        (_, Key::Number(_)) => Ordering::Greater,
        (Key::Text(a, whole_a), Key::Text(b, whole_b)) => a.cmp(b).then_with(|| whole_a.cmp(whole_b)),
    };
    if descending { order.reverse() } else { order }
}

/// Bỏ ký hiệu tiền, phần trăm và khoảng trắng hai đầu.
fn bare(text: &str) -> &str {
    text.trim().trim_matches(|c: char| c.is_whitespace() || "$€£¥₫₩₹%đ".contains(c)).trim()
}

fn looks_numeric(text: &str) -> bool {
    let digits = text.strip_prefix(['-', '+']).unwrap_or(text);
    digits.starts_with(|c: char| c.is_ascii_digit() || c == '.' || c == ',') && digits.bytes().any(|b| b.is_ascii_digit()) && digits.chars().all(|c| c.is_ascii_digit() || matches!(c, '.' | ',' | ' ' | '\u{a0}' | '\u{202f}' | '\''))
}

/// Mã có số 0 đứng đầu như "007" là chữ, không phải số.
fn is_code(text: &str) -> bool {
    text.len() > 1 && text.starts_with('0') && text.bytes().all(|b| b.is_ascii_digit())
}

/// Dấu nào là phần lẻ: `Some(true)` là dấu phẩy. `None` khi chưa nói lên điều gì.
fn decimal_evidence(text: &str) -> Option<bool> {
    let (points, commas) = (text.matches('.').count(), text.matches(',').count());
    // Nhóm ba chữ số không đứng sau "0" hay sau hơn ba chữ số: "0.125" và "6438.000" là số lẻ.
    let decimal = |mark: char| {
        let (whole, part) = text.split_once(mark).unwrap_or((text, ""));
        let whole = whole.trim_start_matches(['-', '+']);
        part.len() != 3 || whole.len() > 3 || matches!(whole, "" | "0")
    };
    match (points, commas) {
        (0, 0) => None,
        (0, 1) => decimal(',').then_some(true),
        (1, 0) => decimal('.').then_some(false),
        (0, _) => Some(false),
        (_, 0) => Some(true),
        _ => Some(text.rfind(',') > text.rfind('.')),
    }
}

impl Shape {
    pub fn number(&self, text: &str) -> Option<f64> {
        let text = bare(text);
        if !looks_numeric(text) {
            // Số mũ như 1.5e-7.
            return text.parse().ok().filter(|v: &f64| v.is_finite() && text.contains(['e', 'E']) && text.bytes().any(|b| b.is_ascii_digit()));
        }
        let (group, point) = if self.comma { ('.', ',') } else { (',', '.') };
        let (whole, part) = text.split_once(point).unwrap_or((text, ""));
        // Nhóm phải đủ ba chữ số, không thì "1,2,3" cũng thành số.
        let groups: Vec<&str> = whole.trim_start_matches(['-', '+']).split([group, ' ', '\u{a0}', '\u{202f}', '\'']).collect();
        if groups.len() > 1 && (groups[0].len() > 3 || groups[1..].iter().any(|g| g.len() != 3)) || part.contains(|c: char| !c.is_ascii_digit()) {
            return None;
        }
        let sign = if whole.starts_with('-') { "-" } else { "" };
        format!("{sign}{}.{part}", groups.concat()).parse().ok().or_else(|| groups.concat().parse().ok())
    }

    /// Số ngày, lẻ là giờ trong ngày.
    pub fn date(&self, text: &str) -> Option<f64> {
        let text = text.trim();
        let end = text.find([' ', 'T']).unwrap_or(text.len());
        let mark = text[..end].chars().find(|c| matches!(c, '/' | '-' | '.'))?;
        let mut parts = text[..end].split(mark).map(|p| p.parse::<i64>().ok().filter(|_| p.len() <= 4));
        let (a, b, c) = (parts.next()??, parts.next()??, parts.next()??);
        if parts.next().is_some() {
            return None;
        }
        let century = |year: i64| if year < 100 { year + if year < 70 { 2000 } else { 1900 } } else { year };
        let (year, month, day) = if a > 31 { (a, b, c) } else if self.day_first { (century(c), b, a) } else { (century(c), a, b) };
        if !(1..=12).contains(&month) || !(1..=31).contains(&day) || !(1000..=9999).contains(&year) {
            return None;
        }
        let shifted = if month <= 2 { year - 1 } else { year };
        let of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
        let days = shifted * 365 + shifted.div_euclid(4) - shifted.div_euclid(100) + shifted.div_euclid(400) + of_year;
        let clock = text[end..].trim_start_matches([' ', 'T']);
        let mut time = 0.0;
        for (piece, unit) in clock.trim_end_matches('Z').split(':').zip([24.0, 1440.0, 86_400.0]) {
            time += piece.trim().parse::<f64>().unwrap_or(0.0) / unit;
        }
        Some(days as f64 + time)
    }

    pub(crate) fn value(&self, text: &str) -> Option<f64> {
        match self.meaning {
            Meaning::Number => self.number(text),
            Meaning::Date => self.date(text),
            Meaning::Text => None,
        }
    }

    pub(crate) fn key(&self, text: &str) -> Key {
        if text.trim().is_empty() {
            return Key::Empty;
        }
        self.value(text).map_or_else(|| Key::Text(natural(text), text.to_owned()), Key::Number)
    }
}

/// "Bài 2" đứng trước "Bài 10"; không phân biệt hoa thường, có dấu hay không.
fn natural(text: &str) -> Vec<Part> {
    let plain: String = text.trim().to_lowercase().nfd().filter(|c| !matches!(c, '\u{300}'..='\u{36f}')).collect();
    let mut parts = Vec::new();
    let mut rest = plain.as_str();
    while let Some(first) = rest.chars().next() {
        let digits = first.is_ascii_digit();
        let end = rest.find(|c: char| c.is_ascii_digit() != digits).unwrap_or(rest.len());
        parts.push(match rest[..end].parse() {
            Ok(number) if digits => Part::Number(number),
            _ => Part::Text(rest[..end].to_owned()),
        });
        rest = &rest[end..];
    }
    parts
}

/// Đoán từ tối đa vài nghìn ô rải đều trong cột.
fn shape_of(samples: &[String], comma_default: bool) -> Shape {
    let filled: Vec<&str> = samples.iter().map(|s| s.trim()).filter(|s| !s.is_empty()).collect();
    let votes = filled.iter().map(|t| bare(t)).filter(|t| looks_numeric(t)).filter_map(decimal_evidence).fold(0i64, |sum, comma| sum + if comma { 1 } else { -1 });
    let comma = if votes == 0 { comma_default } else { votes > 0 };
    let firsts = |index: usize| filled.iter().filter_map(|t| t.split(['/', '-', '.']).nth(index)?.parse::<u32>().ok()).any(|n| n > 12 && n <= 31);
    let day_first = if firsts(0) { true } else { !firsts(1) && current() != Language::English };
    let mut shape = Shape { meaning: Meaning::Text, comma, day_first };
    if filled.is_empty() {
        return shape;
    }
    let most = |count: usize| count * 10 >= filled.len() * 8;
    if most(filled.iter().filter(|t| shape.date(t).is_some()).count()) {
        shape.meaning = Meaning::Date;
    } else if most(filled.iter().filter(|t| shape.number(t).is_some()).count()) && !filled.iter().any(|t| is_code(t)) {
        shape.meaning = Meaning::Number;
    }
    shape
}

impl Document {
    pub fn shape(&self, column: usize) -> Shape {
        let first = self.first_row();
        let step = (self.rows().saturating_sub(first) / 2000).max(1);
        let samples: Vec<String> = (first..self.rows()).step_by(step).map(|row| self.cell(row, column)).collect();
        // "45.000" là bốn mươi lăm nghìn ở nước dùng dấu phẩy cho phần lẻ; các nước ấy cũng hay ngăn cột bằng dấu chấm phẩy.
        let here = matches!(current(), Language::Vietnamese | Language::Indonesian | Language::Portuguese);
        shape_of(&samples, here || self.format.separator == b';')
    }

    pub fn summary(&self, rows: &[usize], columns: &[usize]) -> Summary {
        let shapes: Vec<(usize, Shape)> = columns.iter().map(|c| (*c, Shape { meaning: Meaning::Number, ..self.shape(*c) })).collect();
        let add = |a: Summary, b: Summary| match (a.numbers, b.numbers) {
            (_, 0) => Summary { cells: a.cells + b.cells, filled: a.filled + b.filled, ..a },
            (0, _) => Summary { cells: a.cells + b.cells, filled: a.filled + b.filled, ..b },
            _ => Summary { cells: a.cells + b.cells, filled: a.filled + b.filled, numbers: a.numbers + b.numbers, sum: a.sum + b.sum, least: a.least.min(b.least), most: a.most.max(b.most) },
        };
        rows.par_iter()
            .map(|row| {
                let cells = self.row(*row);
                shapes.iter().fold(Summary::default(), |sum, (column, shape)| {
                    let text = cells.get(*column).map_or("", |c| c);
                    let value = shape.number(text);
                    let number = value.unwrap_or(0.0);
                    add(sum, Summary { cells: 1, filled: usize::from(!text.trim().is_empty()), numbers: usize::from(value.is_some()), sum: number, least: number, most: number })
                })
            })
            .reduce(Summary::default, add)
    }

    /// Các giá trị khác nhau của cột trong các dòng này kèm số lần gặp, nhiều nhất trước; `None` khi quá nhiều.
    pub fn distinct(&self, column: usize, rows: &[usize], most: usize) -> Option<Vec<(String, usize)>> {
        let mut counts = std::collections::HashMap::new();
        for row in rows {
            *counts.entry(self.cell(*row, column)).or_insert(0usize) += 1;
            if counts.len() > most {
                return None;
            }
        }
        let mut list: Vec<(String, usize)> = counts.into_iter().collect();
        list.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        Some(list)
    }
}

/// Dòng đầu là tên cột khi nó không có số, không lặp, và phần lớn ô có chữ.
pub(crate) fn has_header(document: &Document) -> bool {
    if document.rows() < 2 {
        return false;
    }
    let first = document.row(0);
    let shape = Shape { meaning: Meaning::Number, comma: false, day_first: true };
    let filled: Vec<&str> = first.iter().map(|c| c.trim()).filter(|c| !c.is_empty()).collect();
    let different: HashSet<&&str> = filled.iter().collect();
    filled.len() * 2 > first.len() && different.len() == filled.len() && !filled.iter().any(|t| shape.number(t).is_some() || shape.date(t).is_some() || t.chars().count() > 80)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shape(samples: &[&str]) -> Shape {
        shape_of(&samples.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>(), false)
    }

    #[test]
    fn numbers_follow_the_column() {
        let english = shape(&["1,234.50", "12", "$7.25"]);
        assert_eq!((english.meaning, english.number("1,234.50"), english.number("-3%")), (Meaning::Number, Some(1234.5), Some(-3.0)));
        let vietnamese = shape(&["1.234,50", "12.000 ₫", "7"]);
        assert_eq!((vietnamese.number("1.234,50"), vietnamese.number("12.000 ₫"), vietnamese.number("1.234.567")), (Some(1234.5), Some(12000.0), Some(1_234_567.0)));
        // Nhiều nhóm ba số thì dấu chấm là phần nghìn.
        assert_eq!(shape(&["1.234.567", "2.500"]).number("2.500"), Some(2500.0));
        assert_eq!(english.number("1,2,3"), None);
        for text in ["0.125", "6438.000", "-0.500"] {
            assert_eq!((decimal_evidence(text), shape_of(&[text.to_owned()], true).number(text)), (Some(false), text.parse().ok()));
        }
        assert_eq!(english.number("1.5e-3"), Some(0.0015));
        // Số điện thoại và mã có số 0 đứng đầu là chữ.
        assert_eq!(shape(&["0901234567", "0912345678"]).meaning, Meaning::Text);
        assert_eq!(shape(&["an", "bình", "1"]).meaning, Meaning::Text);
    }

    #[test]
    fn dates_follow_the_column() {
        let day = shape(&["31/12/2026", "1/2/2026"]);
        assert_eq!(day.meaning, Meaning::Date);
        assert!(day.date("1/2/2026") < day.date("31/12/2026") && day.date("2/1/2026") < day.date("1/2/2026"));
        let month = shape(&["12/31/2026", "1/2/2026"]);
        assert!(month.date("1/2/2026") < month.date("2/1/2026"));
        let iso = shape(&["2026-12-31T10:00:00Z", "2026-12-31 09:30"]);
        assert!(iso.date("2026-12-31 09:30") < iso.date("2026-12-31T10:00:00Z"));
        assert_eq!(iso.date("2026-03-01").unwrap() - iso.date("2026-02-28").unwrap(), 1.0);
        assert_eq!(iso.date("2024-03-01").unwrap() - iso.date("2024-02-28").unwrap(), 2.0);
    }

    #[test]
    fn text_sorts_like_people_expect() {
        let mut list = ["Bài 10", "bài 2", "An", "Ánh", "ao"];
        let text = Shape { meaning: Meaning::Text, comma: false, day_first: true };
        list.sort_by(|a, b| compare(&text.key(a), &text.key(b), false));
        assert_eq!(list, ["An", "Ánh", "ao", "bài 2", "Bài 10"]);
    }
}
