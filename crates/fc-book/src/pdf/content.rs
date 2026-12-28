//! Tách dòng lệnh vẽ của một trang. Tự viết vì bộ tách của lopdf dừng giữa chừng ở những ảnh nhúng nén.

use lopdf::{Dictionary, Object, StringFormat};

pub struct Operations<'a> {
    data: &'a [u8],
    position: usize,
}

impl<'a> Operations<'a> {
    pub fn new(data: &'a [u8]) -> Operations<'a> {
        Operations { data, position: 0 }
    }

    fn peek(&self) -> Option<u8> {
        self.data.get(self.position).copied()
    }

    fn skip_space(&mut self) {
        while let Some(byte) = self.peek() {
            if byte == b'%' {
                while self.peek().is_some_and(|b| b != b'\n' && b != b'\r') {
                    self.position += 1;
                }
            } else if is_space(byte) {
                self.position += 1;
            } else {
                break;
            }
        }
    }

    fn word(&mut self) -> &'a [u8] {
        let start = self.position;
        while self.peek().is_some_and(|b| !is_space(b) && !is_delimiter(b)) {
            self.position += 1;
        }
        &self.data[start..self.position]
    }

    fn name(&mut self) -> Vec<u8> {
        let word = self.word();
        let mut name = Vec::with_capacity(word.len());
        let mut index = 0;
        while index < word.len() {
            let code = (word[index] == b'#').then(|| word.get(index + 1..index + 3)).flatten();
            match code.and_then(|c| u8::from_str_radix(std::str::from_utf8(c).ok()?, 16).ok()) {
                Some(byte) => {
                    name.push(byte);
                    index += 3;
                }
                None => {
                    name.push(word[index]);
                    index += 1;
                }
            }
        }
        name
    }

    fn string(&mut self) -> Vec<u8> {
        let mut text = Vec::new();
        let mut depth = 1;
        while let Some(byte) = self.peek() {
            self.position += 1;
            match byte {
                b'(' => depth += 1,
                b')' => {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
                b'\\' => {
                    let Some(next) = self.peek() else { break };
                    self.position += 1;
                    match next {
                        b'n' => text.push(b'\n'),
                        b'r' => text.push(b'\r'),
                        b't' => text.push(b'\t'),
                        b'b' => text.push(8),
                        b'f' => text.push(12),
                        b'\r' => {
                            if self.peek() == Some(b'\n') {
                                self.position += 1;
                            }
                        }
                        b'\n' => {}
                        b'0'..=b'7' => {
                            let mut value = u32::from(next - b'0');
                            for _ in 0..2 {
                                let Some(digit @ b'0'..=b'7') = self.peek() else { break };
                                value = value * 8 + u32::from(digit - b'0');
                                self.position += 1;
                            }
                            text.push(value as u8);
                        }
                        other => text.push(other),
                    }
                    continue;
                }
                _ => {}
            }
            text.push(byte);
        }
        text
    }

    fn hexadecimal(&mut self) -> Vec<u8> {
        let mut digits = Vec::new();
        while let Some(byte) = self.peek() {
            self.position += 1;
            if byte == b'>' {
                break;
            }
            digits.extend((byte as char).to_digit(16).map(|d| d as u8));
        }
        digits.chunks(2).map(|c| c[0] << 4 | c.get(1).copied().unwrap_or(0)).collect()
    }

    /// Một giá trị, hoặc `Err` với tên lệnh.
    fn value(&mut self, depth: usize) -> Option<Result<Object, &'a [u8]>> {
        self.skip_space();
        let byte = self.peek()?;
        Some(Ok(match byte {
            b'/' => {
                self.position += 1;
                Object::Name(self.name())
            }
            b'(' => {
                self.position += 1;
                Object::String(self.string(), StringFormat::Literal)
            }
            b'<' if self.data.get(self.position + 1) == Some(&b'<') => {
                self.position += 2;
                let mut dictionary = Dictionary::new();
                loop {
                    self.skip_space();
                    match self.peek() {
                        Some(b'/') if depth < 30 => {
                            self.position += 1;
                            let key = self.name();
                            match self.value(depth + 1)? {
                                Ok(value) => dictionary.set(key, value),
                                Err(_) => continue,
                            }
                        }
                        Some(b'>') => {
                            self.position = (self.position + 2).min(self.data.len());
                            break;
                        }
                        Some(_) => self.position += 1,
                        None => break,
                    }
                }
                Object::Dictionary(dictionary)
            }
            b'<' => {
                self.position += 1;
                Object::String(self.hexadecimal(), StringFormat::Hexadecimal)
            }
            b'[' => {
                self.position += 1;
                let mut items = Vec::new();
                loop {
                    self.skip_space();
                    match self.peek() {
                        Some(b']') => {
                            self.position += 1;
                            break;
                        }
                        Some(_) if depth < 30 => {
                            if let Ok(value) = self.value(depth + 1)? {
                                items.push(value);
                            }
                        }
                        Some(_) => self.position += 1,
                        None => break,
                    }
                }
                Object::Array(items)
            }
            b'0'..=b'9' | b'+' | b'-' | b'.' => {
                let text = std::str::from_utf8(self.word()).unwrap_or("0");
                // "--5" và "1.2.3" có trong những file viết ẩu.
                match text.parse::<i64>() {
                    Ok(number) => Object::Integer(number),
                    Err(_) => Object::Real(text.trim_start_matches("--").parse().unwrap_or(0.0)),
                }
            }
            _ if is_delimiter(byte) => {
                self.position += 1;
                return Some(Err(b""));
            }
            _ => match self.word() {
                b"true" => Object::Boolean(true),
                b"false" => Object::Boolean(false),
                b"null" => Object::Null,
                word => return Some(Err(word)),
            },
        }))
    }

    /// Bỏ qua ảnh nhúng trong dòng lệnh: chúng nhỏ, thường là hoa văn.
    fn skip_inline_image(&mut self) {
        while let Some(value) = self.value(0) {
            if value == Err(b"ID") {
                break;
            }
        }
        self.position = (self.position + 1).min(self.data.len());
        while self.position < self.data.len() {
            let rest = &self.data[self.position..];
            let ends = rest.starts_with(b"EI") && rest.get(2).is_none_or(|b| is_space(*b)) && self.data[..self.position].last().is_none_or(|b| is_space(*b));
            // Dữ liệu ảnh có thể tình cờ chứa "EI": sau "EI" thật chỉ có chữ thường.
            if ends && rest[2..].iter().take(12).all(|b| b.is_ascii_graphic() || is_space(*b)) {
                self.position += 2;
                return;
            }
            self.position += 1;
        }
    }
}

impl<'a> Iterator for Operations<'a> {
    type Item = (&'a [u8], Vec<Object>);

    fn next(&mut self) -> Option<Self::Item> {
        let mut operands = Vec::new();
        loop {
            match self.value(0)? {
                Ok(value) => {
                    operands.push(value);
                    // Không lệnh nào có nhiều tham số tới vậy.
                    if operands.len() > 100 {
                        operands.clear();
                    }
                }
                Err(b"") => {}
                Err(b"BI") => {
                    self.skip_inline_image();
                    operands.clear();
                }
                Err(operator) => return Some((operator, operands)),
            }
        }
    }
}

fn is_space(byte: u8) -> bool {
    matches!(byte, 0 | 9 | 10 | 12 | 13 | 32)
}

fn is_delimiter(byte: u8) -> bool {
    matches!(byte, b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'/' | b'%')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_commands() {
        let data = b"q 1 0 0 -1.5 .5 +2 cm % note\n/F#311 12 Tf [(a\\(b\\051\\\nc) -20 <4 142>]TJ BI /W 2 /H 1 /F /Fl ID \x01 EI\xffEIx EI Q << /A [1 /B] /C (x) >> BDC (tail";
        let all: Vec<_> = Operations::new(data).collect();
        let names: Vec<_> = all.iter().map(|(n, _)| std::str::from_utf8(n).unwrap()).collect();
        assert_eq!(names, ["q", "cm", "Tf", "TJ", "Q", "BDC"]);
        assert_eq!(all[1].1.iter().map(|o| o.as_float().unwrap()).collect::<Vec<_>>(), [1.0, 0.0, 0.0, -1.5, 0.5, 2.0]);
        assert_eq!(all[2].1[0].as_name().unwrap(), b"F11");
        let items = all[3].1[0].as_array().unwrap();
        assert_eq!((items[0].as_str().unwrap(), items[2].as_str().unwrap()), (b"a(b)c".as_slice(), b"AB".as_slice()));
        assert_eq!(all[5].1[0].as_dict().unwrap().get(b"C").unwrap().as_str().unwrap(), b"x");
        for end in 0..data.len() {
            Operations::new(&data[..end]).for_each(drop);
        }
    }
}
