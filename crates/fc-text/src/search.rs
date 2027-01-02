//! Tìm và thay trong văn bản.

use std::iter::Peekable;
use std::ops::Range;
use std::str::Chars;

use anyhow::{Result, anyhow};
use fancy_regex::{Captures, Expander, Regex};
use fc_model::lang::tr;

use crate::document::{Caret, Document, Manner};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Mode {
    #[default]
    Plain,
    /// `\n`, `\t`, `\x41`... là ký tự đặc biệt.
    Extended,
    Regex,
}

#[derive(Clone, Debug)]
pub struct Finder {
    pattern: Regex,
    mode: Mode,
}

/// Ký tự viết bằng `length` chữ số hệ 16 sau chữ x hoặc u.
fn code(letters: &mut Peekable<Chars>, length: usize) -> Option<char> {
    let digits: String = letters.clone().skip(1).take(length).collect();
    let found = (digits.len() == length).then(|| u32::from_str_radix(&digits, 16).ok().and_then(char::from_u32)).flatten()?;
    letters.by_ref().take(length + 1).for_each(drop);
    Some(found)
}

/// Đổi `\n`, `\t`, `\r`, `\0`, `\\`, `\xHH`, `\uHHHH` thành ký tự thật. `groups`: giữ số nhóm dạng `\1` cho phần thay.
fn unescape(text: &str, groups: bool) -> String {
    let mut out = String::new();
    let mut letters = text.chars().peekable();
    while let Some(c) = letters.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match letters.peek().copied() {
            Some('x') => out.push(code(&mut letters, 2).unwrap_or('\\')),
            Some('u') => out.push(code(&mut letters, 4).unwrap_or('\\')),
            Some(c @ ('n' | 't' | '0' | '\\')) => {
                letters.next();
                out.push(match c {
                    'n' => '\n',
                    't' => '\t',
                    '0' => '\0',
                    _ => '\\',
                });
            }
            // Trong bộ nhớ chỉ có LF, nên "\r\n" cũng chỉ là một dấu xuống dòng.
            Some('r') => {
                letters.next();
            }
            Some(c) if groups && c.is_ascii_digit() => {
                letters.next();
                out.push_str(&format!("${{{c}}}"));
            }
            _ => out.push('\\'),
        }
    }
    out
}

impl Finder {
    /// `exact`: phân biệt hoa thường. `whole`: khớp trọn từ.
    pub fn new(text: &str, mode: Mode, exact: bool, whole: bool) -> Result<Finder> {
        let body = match mode {
            Mode::Plain => fancy_regex::escape(text).into_owned(),
            Mode::Extended => fancy_regex::escape(&unescape(text, false)).into_owned(),
            Mode::Regex => text.replace("\\r\\n", "\\n").replace("\\R", "\\n"),
        };
        let body = if whole { format!(r"(?<!\w)(?:{body})(?!\w)") } else { body };
        let flags = if exact { "(?m)" } else { "(?mi)" };
        let pattern = Regex::new(&format!("{flags}{body}")).map_err(|error| anyhow!("{} {error}", tr("The pattern cannot be read:", "Không đọc được biểu thức:")))?;
        Ok(Finder { pattern, mode })
    }

    /// Các chỗ khớp, tính bằng byte. Chỗ khớp rỗng như `^` cũng được tính.
    pub fn all<'a>(&'a self, text: &'a str) -> impl Iterator<Item = Range<usize>> + 'a {
        // Biểu thức quá rối thì thư viện báo lỗi giữa chừng; khi đó dừng ở những gì đã thấy.
        self.pattern.find_iter(text).map_while(|m| m.ok()).map(|m| m.range())
    }

    fn with(&self, with: &str, found: &Captures) -> String {
        match self.mode {
            Mode::Plain => with.to_owned(),
            Mode::Extended => unescape(with, false),
            Mode::Regex => Expander::default().expansion(&unescape(with, true), found),
        }
    }

    /// Chữ sẽ thay cho chỗ khớp này.
    fn replacement(&self, text: &str, at: &Range<usize>, with: &str) -> Option<String> {
        let found = self.pattern.captures_from_pos(text, at.start).ok()??;
        (found.get(0)?.range() == *at).then(|| self.with(with, &found))
    }
}

impl Document {
    fn in_chars(&self, range: Range<usize>) -> Range<usize> {
        self.rope().byte_to_char(range.start)..self.rope().byte_to_char(range.end)
    }

    /// Chọn chỗ khớp kế tiếp, hết văn bản thì vòng lại. Trả về `None` khi không có, `Some(true)` khi đã vòng.
    pub fn find(&mut self, finder: &Finder, back: bool) -> Option<bool> {
        let text = self.whole();
        let range = self.caret().range();
        let (start, end) = (self.rope().char_to_byte(range.start), self.rope().char_to_byte(range.end));
        let (found, turned) = if back {
            let (mut before, mut last) = (None, None);
            for at in finder.all(&text) {
                if at.start < start {
                    before = Some(at.clone());
                } else if before.is_some() {
                    break;
                }
                last = Some(at);
            }
            (before.clone().or(last)?, before.is_none())
        } else {
            let after = finder.pattern.find_from_pos(&text, end).ok().flatten().map(|m| m.range());
            // Chỗ khớp rỗng ngay tại con trỏ là chỗ đang đứng: đi tiếp một chữ.
            let stuck = after.as_ref().is_some_and(|a| a.is_empty() && a.start == end && range.is_empty());
            let after = if stuck { text[end..].chars().next().and_then(|c| finder.pattern.find_from_pos(&text, end + c.len_utf8()).ok().flatten()).map(|m| m.range()) } else { after };
            match after {
                Some(after) => (after, false),
                None => (finder.all(&text).next()?, true),
            }
        };
        let found = self.in_chars(found);
        self.set_carets(vec![Caret { anchor: found.start, head: found.end, column: None }]);
        Some(turned)
    }

    /// Thay chỗ đang chọn nếu nó khớp, rồi sang chỗ kế tiếp.
    pub fn replace_one(&mut self, finder: &Finder, with: &str) -> Option<bool> {
        let text = self.whole();
        let range = self.caret().range();
        let bytes = self.rope().char_to_byte(range.start)..self.rope().char_to_byte(range.end);
        if let Some(new) = finder.replacement(&text, &bytes, with) {
            self.replace(vec![(range, new)], None, Manner::Other);
        }
        self.find(finder, false)
    }

    /// Thay hết, trong `within` nếu có. Trả về số chỗ đã thay. Biểu thức quá rối thì báo lỗi và không đổi gì.
    pub fn replace_all(&mut self, finder: &Finder, with: &str, within: Option<Range<usize>>) -> Result<usize> {
        let text = self.whole();
        let bytes = within.map_or(0..text.len(), |r| self.rope().char_to_byte(r.start)..self.rope().char_to_byte(r.end));
        let mut parts = Vec::new();
        for found in finder.pattern.captures_iter(&text) {
            let found = found.map_err(|error| anyhow!("{} {error}", tr("The pattern is too complex for this text, so nothing was replaced:", "Biểu thức quá phức tạp với văn bản này nên chưa thay gì:")))?;
            let Some(whole) = found.get(0) else { continue };
            if whole.start() >= bytes.start && whole.end() <= bytes.end {
                parts.push((self.in_chars(whole.range()), finder.with(with, &found)));
            }
        }
        let count = parts.len();
        if count > 0 {
            let caret = self.caret().range().start;
            let shift: isize = parts.iter().filter(|(r, _)| r.end <= caret).map(|(r, t)| t.chars().count() as isize - r.len() as isize).sum();
            self.replace(parts, Some(vec![Caret::at(caret.saturating_add_signed(shift))]), Manner::Other);
        }
        Ok(count)
    }

    /// Chọn mọi chỗ khớp, để sửa cùng lúc.
    pub fn select_all_found(&mut self, finder: &Finder) -> usize {
        let text = self.whole();
        let carets: Vec<Caret> = finder.all(&text).filter(|r| !r.is_empty()).take(20_000).map(|r| self.in_chars(r)).map(|r| Caret { anchor: r.start, head: r.end, column: None }).collect();
        let count = carets.len();
        self.set_carets(carets);
        count
    }

    /// Đánh dấu trang mọi dòng có chỗ khớp.
    pub fn mark_found(&mut self, finder: &Finder) -> usize {
        let text = self.whole();
        let lines: Vec<usize> = finder.all(&text).map(|r| self.rope().byte_to_line(r.start)).collect();
        let marks = self.marks().iter().copied().chain(lines.iter().copied()).collect::<Vec<_>>();
        self.set_marks(marks);
        let mut lines = lines;
        lines.dedup();
        lines.len()
    }

    /// Bỏ hoặc chỉ giữ các dòng có dấu trang.
    pub fn drop_marked(&mut self, marked: bool) {
        let text = self.whole();
        let kept: Vec<&str> = text.split('\n').enumerate().filter(|(line, _)| self.marks().contains(line) != marked).map(|(_, text)| text).collect();
        let kept = kept.join("\n");
        self.set_marks([]);
        self.set_text(&kept);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn finder(text: &str, mode: Mode) -> Finder {
        Finder::new(text, mode, false, false).unwrap()
    }

    #[test]
    fn walking_through_matches() {
        let mut d = Document::from_text("Ảnh, ảnh và ẢNH");
        let f = finder("ảnh", Mode::Plain);
        let mut seen = Vec::new();
        for _ in 0..4 {
            let turned = d.find(&f, false).unwrap();
            seen.push((d.caret().range().start, turned));
        }
        assert_eq!(seen, [(0, false), (5, false), (12, false), (0, true)]);
        assert_eq!((d.find(&f, true), d.caret().head), (Some(true), 15));
        assert_eq!((d.find(&f, true), d.caret().head), (Some(false), 8));
        assert_eq!(d.find(&finder("không", Mode::Plain), false), None);
        let whole = Finder::new("nh", Mode::Plain, false, true).unwrap();
        assert_eq!(whole.all("nh anh nh_ (nh)").count(), 2);
        let exact = Finder::new("ảnh", Mode::Plain, true, false).unwrap();
        assert_eq!(exact.all("Ảnh, ảnh và ẢNH").count(), 1);
        // Biểu thức khớp rỗng không được làm con trỏ kẹt một chỗ.
        let mut d = Document::from_text("a\nb\nc");
        let f = finder("^", Mode::Regex);
        let places: Vec<usize> = (0..4).map(|_| { d.find(&f, false); d.caret().head }).collect();
        assert_eq!(places, [2, 4, 0, 2]);
    }

    #[test]
    fn replacing() {
        let mut d = Document::from_text("x=1\ny=22\n");
        assert_eq!(d.replace_all(&finder(r"^(\w)=(\d+)$", Mode::Regex), r"$2\t\1", None).unwrap(), 2);
        assert_eq!(d.rope().to_string(), "1\tx\n22\ty\n");
        assert_eq!(d.replace_all(&finder(r"\t", Mode::Extended), r"\n", Some(0..4)).unwrap(), 1);
        assert_eq!(d.rope().to_string(), "1\nx\n22\ty\n");
        d.undo();
        assert_eq!(d.replace_all(&finder("X", Mode::Plain), "$1\\n", None).unwrap(), 1);
        assert_eq!(d.rope().to_string(), "1\t$1\\n\n22\ty\n");
        let mut d = Document::from_text("aa aa");
        let f = finder("a", Mode::Plain);
        d.find(&f, false);
        d.set_carets(vec![Caret { anchor: 0, head: 1, column: None }]);
        assert_eq!(d.replace_one(&f, "bb"), Some(false));
        assert_eq!((d.rope().to_string().as_str(), d.caret().range()), ("bba aa", 2..3));
        assert!(Finder::new("(", Mode::Regex, false, false).is_err());
    }

    #[test]
    fn a_pattern_that_gives_up_changes_nothing() {
        let text = format!("ab {}", "a".repeat(40));
        let mut d = Document::from_text(&text);
        let f = finder(r"(?:(a|aa)+\1?)+b", Mode::Regex);
        assert!(d.replace_all(&f, "x", None).is_err());
        assert_eq!(d.rope().to_string(), text);
    }

    #[test]
    fn special_letters() {
        assert_eq!(unescape(r"a\tb\x41\u1EA3\\n\q\x", false), "a\tbAả\\n\\q\\x");
        assert_eq!(unescape(r"\1\r\n", true), "${1}\n");
    }

    #[test]
    fn marked_lines() {
        let mut d = Document::from_text("lỗi 1\nổn\nlỗi 2 lỗi\nổn");
        assert_eq!(d.mark_found(&finder("lỗi", Mode::Plain)), 2);
        d.drop_marked(true);
        assert_eq!(d.rope().to_string(), "ổn\nổn");
        d.undo();
        assert_eq!(d.select_all_found(&finder("lỗi", Mode::Plain)), 3);
        assert_eq!(d.selected(), "lỗi\nlỗi\nlỗi");
    }
}
