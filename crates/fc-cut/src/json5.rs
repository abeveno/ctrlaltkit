//! Đọc JSON5 (dự án LosslessCut dùng tên khoá không ngoặc, nháy đơn, dấu phẩy thừa và chú thích).

use std::iter::Peekable;
use std::str::Chars;

use serde_json::{Map, Value};

struct Reader<'a>(Peekable<Chars<'a>>);

/// Lồng sâu hơn mức này là file cố ý phá, không phải dự án.
const DEEPEST: usize = 64;

pub fn parse(text: &str) -> Option<Value> {
    let mut reader = Reader(text.trim_start_matches('\u{feff}').chars().peekable());
    let value = reader.value(0)?;
    reader.blank()?;
    reader.0.next().is_none().then_some(value)
}

impl Reader<'_> {
    /// Bỏ khoảng trắng và chú thích.
    fn blank(&mut self) -> Option<()> {
        loop {
            match self.0.peek() {
                Some(c) if c.is_whitespace() || *c == '\u{feff}' => drop(self.0.next()),
                Some('/') => {
                    self.0.next();
                    match self.0.next()? {
                        '/' => while self.0.next_if(|c| *c != '\n').is_some() {},
                        '*' => while !(self.0.next()? == '*' && self.0.peek() == Some(&'/')) {},
                        _ => return None,
                    }
                    self.0.next();
                }
                _ => return Some(()),
            }
        }
    }

    fn value(&mut self, depth: usize) -> Option<Value> {
        self.blank()?;
        if depth > DEEPEST {
            return None;
        }
        match self.0.peek()? {
            '{' => {
                let mut map = Map::new();
                self.items('}', |r| {
                    let key = if matches!(r.0.peek(), Some('"' | '\'')) { r.string()? } else { r.word() };
                    r.blank()?;
                    r.0.next_if_eq(&':')?;
                    map.insert(key, r.value(depth + 1)?);
                    Some(())
                })?;
                Some(Value::Object(map))
            }
            '[' => {
                let mut list = Vec::new();
                self.items(']', |r| {
                    list.push(r.value(depth + 1)?);
                    Some(())
                })?;
                Some(Value::Array(list))
            }
            '"' | '\'' => self.string().map(Value::String),
            _ => {
                let word = self.word();
                match word.as_str() {
                    "null" | "undefined" => Some(Value::Null),
                    "true" => Some(true.into()),
                    "false" => Some(false.into()),
                    // `f64` còn nhận "inf" và "nan"; hai số đó không ghi được thành JSON nên `from_f64` loại đi.
                    text => serde_json::Number::from_f64(text.parse().ok()?).map(Value::Number),
                }
            }
        }
    }

    fn items(&mut self, close: char, mut item: impl FnMut(&mut Self) -> Option<()>) -> Option<()> {
        self.0.next();
        loop {
            self.blank()?;
            if self.0.next_if_eq(&close).is_some() {
                return Some(());
            }
            item(self)?;
            self.blank()?;
            if self.0.next_if_eq(&',').is_none() {
                return self.0.next_if_eq(&close).map(drop);
            }
        }
    }

    fn word(&mut self) -> String {
        let mut word = String::new();
        while let Some(c) = self.0.next_if(|c| c.is_alphanumeric() || "_$.+-".contains(*c)) {
            word.push(c);
        }
        word
    }

    fn string(&mut self) -> Option<String> {
        let quote = self.0.next()?;
        let mut text = String::new();
        loop {
            match self.0.next()? {
                c if c == quote => return Some(text),
                '\\' => match self.0.next()? {
                    'n' => text.push('\n'),
                    't' => text.push('\t'),
                    'r' => text.push('\r'),
                    'b' => text.push('\u{8}'),
                    'f' => text.push('\u{c}'),
                    'v' => text.push('\u{b}'),
                    '0' => text.push('\0'),
                    '\n' => {}
                    'x' => text.push(char::from_u32(self.hex(2)?)?),
                    'u' => {
                        let mut code = self.hex(4)?;
                        // Ký tự ngoài mặt phẳng cơ bản được viết thành hai nửa.
                        if (0xd800..0xdc00).contains(&code) {
                            self.0.next_if_eq(&'\\')?;
                            self.0.next_if_eq(&'u')?;
                            code = 0x10000 + ((code - 0xd800) << 10) + self.hex(4)?.checked_sub(0xdc00)?;
                        }
                        text.push(char::from_u32(code)?);
                    }
                    c => text.push(c),
                },
                c => text.push(c),
            }
        }
    }

    fn hex(&mut self, digits: usize) -> Option<u32> {
        (0..digits).try_fold(0, |code, _| Some(code * 16 + self.0.next()?.to_digit(16)?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_losslesscut_writes() {
        let text = "// chú thích\n{ a: 'x\\'y', \"b\": [1, -2.5, .5, 1e3,], /* c */ $c_1: { d: null, e: true, }, f: '\\u1ed1\\ud83d\\ude00\\x41\\n' }\n";
        assert_eq!(parse(text).unwrap(), serde_json::json!({ "a": "x'y", "b": [1.0, -2.5, 0.5, 1000.0], "$c_1": { "d": null, "e": true }, "f": "ố😀A\n" }));
    }

    #[test]
    fn rejects_damaged_text() {
        for text in ["", "{", "{a}", "{a:1", "[1 2]", "'abc", "{a:1} x", "NaN", "/*", "/", "'\\ud83d'", "'\\ud83d\\u0001'"] {
            assert_eq!(parse(text), None, "{text}");
        }
        assert_eq!(parse(&"[".repeat(100_000)), None);
    }
}
