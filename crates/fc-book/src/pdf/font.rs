//! Phông chữ của PDF: đổi mã ký tự thành chữ Unicode và độ rộng.

use std::collections::HashMap;

use lopdf::{Dictionary, Document, Object, StringFormat};

use super::content::Operations;
use crate::blocks::Look;

pub struct Font {
    composite: bool,
    unicode: Option<UnicodeMap>,
    /// Bảng mã của phông một byte.
    table: Vec<Option<String>>,
    /// Bảng mã châu Á, khi phông nhiều byte không có bảng `ToUnicode`.
    legacy: Option<&'static encoding_rs::Encoding>,
    widths: HashMap<u32, f32>,
    default_width: f32,
    /// Cỡ của một đơn vị phông: 1/1000, trừ phông Type 3.
    pub unit: f32,
    /// Phông Type 3 tự định cỡ: nhân với cỡ chữ để ra cỡ thật.
    pub scale: f32,
    pub look: Look,
    /// Phông tiếng Việt đời cũ (.VnTime): mã TCVN3 đội lốt Latin-1; `true` khi là phông chữ hoa.
    tcvn: Option<bool>,
}

/// Một ký tự: mã, chữ, độ rộng (phần của cỡ chữ), có phải dấu cách một byte không.
pub struct Character {
    pub text: String,
    pub width: f32,
    pub is_space: bool,
}

impl Font {
    /// `room` là số mã mà mọi phông của tài liệu còn được khai: một khoảng vài byte có thể khai cả vạn mã.
    pub fn new(document: &Document, font: &Dictionary, room: &mut usize) -> Font {
        let get = |dictionary: &Dictionary, key: &[u8]| dictionary.get_deref(key, document).ok().cloned();
        let subtype = font.get(b"Subtype").and_then(Object::as_name).unwrap_or_default().to_vec();
        let composite = subtype == b"Type0";
        let descendant = get(font, b"DescendantFonts").and_then(|d| Some(document.dereference(d.as_array().ok()?.first()?).ok()?.1.as_dict().ok()?.clone()));
        let base = descendant.as_ref().unwrap_or(font);
        let descriptor = get(base, b"FontDescriptor").and_then(|d| d.as_dict().ok().cloned()).unwrap_or_default();
        let name = font.get(b"BaseFont").or_else(|_| descriptor.get(b"FontName")).and_then(Object::as_name).map(|n| String::from_utf8_lossy(n).into_owned()).unwrap_or_default();
        // "ABCDEF+Times" là phần cắt ra từ phông Times.
        let name = name.split_once('+').filter(|(tag, _)| tag.len() == 6).map_or(name.as_str(), |(_, n)| n);
        let lower = name.to_ascii_lowercase();
        let has = |words: &[&str]| words.iter().any(|w| lower.contains(w));
        let flags = descriptor.get(b"Flags").and_then(Object::as_i64).unwrap_or(0);
        let look = Look {
            bold: has(&["bold", "black", "heavy", "-bd", "cmbx"]) || flags & 1 << 18 != 0,
            italic: has(&["italic", "oblique", "-it", "cmti", "slanted"]) || flags & 64 != 0,
            monospace: flags & 1 != 0 && !composite || has(&["courier", "mono", "consol", "cmtt"]),
            ..Look::default()
        };

        let number = |object: &Object| object.as_float().ok().or_else(|| document.dereference(object).ok()?.1.as_float().ok());
        let mut widths = HashMap::new();
        let mut default_width = descriptor.get(b"MissingWidth").ok().and_then(number).unwrap_or(0.0);
        if composite {
            default_width = base.get(b"DW").ok().and_then(number).unwrap_or(1000.0);
            if let Some(Object::Array(items)) = get(base, b"W") {
                read_wide_widths(document, &items, &mut widths, room);
            }
        } else if let Some(Object::Array(items)) = get(font, b"Widths") {
            let first = font.get(b"FirstChar").and_then(Object::as_i64).unwrap_or(0) as u32;
            widths.extend(items.iter().enumerate().filter_map(|(i, w)| Some((first + i as u32, number(w)?))));
        }
        if widths.is_empty() && !composite {
            // Mười bốn phông chuẩn không cần khai độ rộng.
            default_width = if look.monospace { 600.0 } else { 0.0 };
            if !look.monospace {
                widths.extend((32..256).map(|c| (c, common_width(c as u8))));
            }
        }

        let (mut unit, mut scale) = (0.001, 1.0);
        if subtype == b"Type3" {
            let numbers = |key: &[u8]| get(font, key).and_then(|a| Some(a.as_array().ok()?.iter().filter_map(number).collect::<Vec<f32>>())).unwrap_or_default();
            let (matrix, frame) = (numbers(b"FontMatrix"), numbers(b"FontBBox"));
            unit = matrix.first().copied().unwrap_or(0.001).abs();
            let height = match frame[..] {
                [_, bottom, _, top] => (top - bottom).abs(),
                _ => 0.0,
            };
            scale = matrix.get(3).map_or(1.0, |d| d.abs() * height * 0.9);
            if scale <= 0.0 || !scale.is_finite() {
                scale = 1.0;
            }
        }

        let unicode = get(font, b"ToUnicode").and_then(|s| s.as_stream().ok()?.get_plain_content_with_limit(16 << 20).ok()).map(|c| UnicodeMap::parse(&c, room)).filter(|m| !m.characters.is_empty());
        let encoding = get(font, b"Encoding");
        let mut legacy = None;
        if composite {
            let name = encoding.as_ref().and_then(|e| e.as_name().ok()).unwrap_or_default();
            let name = String::from_utf8_lossy(name);
            legacy = if name.starts_with("Uni") && (name.contains("UCS2") || name.contains("UTF16")) {
                Some(encoding_rs::UTF_16BE)
            } else if name.starts_with("GB") {
                Some(encoding_rs::GB18030)
            } else if name.contains("RKSJ") {
                Some(encoding_rs::SHIFT_JIS)
            } else if name.starts_with("B5") || name.starts_with("ETen") || name.starts_with("HK") {
                Some(encoding_rs::BIG5)
            } else if name.starts_with("KSC") {
                Some(encoding_rs::EUC_KR)
            } else {
                None
            };
        }
        let table = if composite { Vec::new() } else { table_of(document, encoding.as_ref(), flags & 4 != 0 && subtype != b"Type3") };
        let tcvn = name.starts_with(".Vn").then(|| name.split(['-', ',', ' ']).next().is_some_and(|n| n.ends_with('H')));
        Font { composite, unicode, table, legacy, widths, default_width, unit, scale, look, tcvn }
    }

    pub fn characters(&self, bytes: &[u8]) -> Vec<Character> {
        let mut characters = Vec::new();
        let mut position = 0;
        while position < bytes.len() {
            let rest = &bytes[position..];
            let length = if !self.composite {
                1
            } else if let Some(map) = &self.unicode {
                map.length(rest)
            } else if let Some(encoding) = self.legacy.filter(|e| *e != encoding_rs::UTF_16BE) {
                1 + usize::from(!encoding.decode_without_bom_handling(&rest[..1]).0.chars().all(|c| c.is_ascii()))
            } else {
                2
            }
            .min(rest.len());
            position += length;
            let code = rest[..length].iter().fold(0u32, |c, b| c << 8 | u32::from(*b));
            let known = self.unicode.as_ref().and_then(|m| m.characters.get(&code).cloned());
            let text = known.or_else(|| match self.legacy {
                Some(encoding) => Some(encoding.decode_without_bom_handling(&rest[..length]).0.into_owned()),
                None => self.table.get(code as usize)?.clone(),
            });
            let mut text = text.unwrap_or_default();
            if let Some(upper) = self.tcvn {
                text = text.chars().map(from_tcvn).collect();
                if upper {
                    text = text.to_uppercase();
                }
            }
            characters.push(Character { text, width: self.widths.get(&code).copied().unwrap_or(self.default_width) * self.unit, is_space: length == 1 && code == 32 });
        }
        characters
    }
}

fn read_wide_widths(document: &Document, items: &[Object], widths: &mut HashMap<u32, f32>, room: &mut usize) {
    let mut index = 0;
    while index + 1 < items.len() {
        let Ok(first) = items[index].as_float().map(|f| f as u32) else { break };
        let second = document.dereference(&items[index + 1]).map_or(&items[index + 1], |(_, o)| o);
        if let Ok(list) = second.as_array() {
            widths.extend(list.iter().enumerate().filter_map(|(i, w)| Some((first + i as u32, w.as_float().ok()?))));
            index += 2;
        } else {
            let (Ok(last), Some(Ok(width))) = (second.as_float().map(|f| f as u32), items.get(index + 2).map(Object::as_float)) else { break };
            let codes = first..=last.min(first.saturating_add(0xffff));
            widths.extend(codes.take(*room).inspect(|_| *room -= 1).map(|c| (c, width)));
            index += 3;
        }
    }
}

/// Độ rộng gần đúng của phông chữ thường gặp, đủ để biết đâu là khoảng trắng.
fn common_width(code: u8) -> f32 {
    match code {
        b'i' | b'j' | b'l' | b't' | b'f' | b'I' | b' ' | b'.' | b',' | b':' | b';' | b'!' | b'\'' | b'|' | b'(' | b')' | b'[' | b']' | b'/' => 278.0,
        b'm' | b'M' | b'W' | b'w' | b'@' | b'%' => 860.0,
        b'A'..=b'Z' => 690.0,
        _ => 530.0,
    }
}

// ---------------------------------------------------------------- ToUnicode

#[derive(Default)]
struct UnicodeMap {
    characters: HashMap<u32, String>,
    /// Khoảng mã hợp lệ: số byte, mã đầu, mã cuối.
    spaces: Vec<(usize, u32, u32)>,
}

impl UnicodeMap {
    fn parse(data: &[u8], room: &mut usize) -> UnicodeMap {
        let mut map = UnicodeMap::default();
        let number = |b: &[u8]| b.iter().take(4).fold(0u32, |c, b| c << 8 | u32::from(*b));
        let text = |b: &[u8]| {
            let units: Vec<u16> = b.chunks(2).map(|c| if c.len() == 2 { u16::from(c[0]) << 8 | u16::from(c[1]) } else { u16::from(c[0]) }).collect();
            String::from_utf16_lossy(&units).replace('\0', "")
        };
        for (operator, operands) in LongOperations(data) {
            let strings: Vec<&Object> = operands.iter().filter(|o| matches!(o, Object::String(_, StringFormat::Hexadecimal) | Object::Array(_))).collect();
            let bytes = |o: &Object| o.as_str().unwrap_or_default().to_vec();
            match operator {
                b"endcodespacerange" => map.spaces.extend(strings.chunks_exact(2).map(|c| (bytes(c[0]).len(), number(&bytes(c[0])), number(&bytes(c[1]))))),
                b"endbfchar" => map.characters.extend(strings.chunks_exact(2).map(|c| (number(&bytes(c[0])), text(&bytes(c[1]))))),
                b"endbfrange" => {
                    for range in strings.chunks_exact(3) {
                        let (first, last) = (number(&bytes(range[0])), number(&bytes(range[1])));
                        if let Object::Array(items) = range[2] {
                            map.characters.extend(items.iter().zip(first..=last).map(|(t, code)| (code, text(&bytes(t)))));
                            continue;
                        }
                        let mut start = bytes(range[2]);
                        // Một mã ứng với vài chữ là cùng; chuỗi dài bị nhân lên với số mã.
                        start.truncate(64);
                        for code in first..=last.min(first.saturating_add(0xffff)) {
                            let Some(left) = room.checked_sub(1) else { break };
                            *room = left;
                            // Chỉ ký tự cuối cùng tăng dần.
                            let mut units: Vec<u16> = start.chunks(2).map(|c| if c.len() == 2 { u16::from(c[0]) << 8 | u16::from(c[1]) } else { u16::from(c[0]) }).collect();
                            if let Some(unit) = units.last_mut() {
                                *unit = unit.wrapping_add((code - first) as u16);
                            }
                            map.characters.insert(code, String::from_utf16_lossy(&units).replace('\0', ""));
                        }
                    }
                }
                _ => {}
            }
        }
        map
    }

    fn length(&self, bytes: &[u8]) -> usize {
        for length in 1..=bytes.len().min(4) {
            let code = bytes[..length].iter().fold(0u32, |c, b| c << 8 | u32::from(*b));
            if self.spaces.iter().any(|(l, first, last)| *l == length && (*first..=*last).contains(&code)) {
                return length;
            }
        }
        self.spaces.iter().map(|s| s.0).min().filter(|l| *l > 0).unwrap_or(2)
    }
}

/// Như `Operations`, nhưng bảng mã có hàng trăm tham số trước một lệnh.
struct LongOperations<'a>(&'a [u8]);

impl<'a> IntoIterator for LongOperations<'a> {
    type Item = (&'a [u8], Vec<Object>);
    type IntoIter = std::vec::IntoIter<Self::Item>;

    fn into_iter(self) -> Self::IntoIter {
        let mut all: Vec<(&[u8], Vec<Object>)> = Vec::new();
        let mut position = 0;
        // Tách theo từng khối "begin… end…".
        while let Some(start) = find(&self.0[position..], b"begin") {
            let start = position + start;
            let Some(end) = find(&self.0[start..], b"end") else { break };
            let end = start + end;
            let word = &self.0[end..];
            let word = &word[..word.iter().position(|b| !b.is_ascii_alphabetic()).unwrap_or(word.len())];
            let block = &self.0[start..end];
            let block = &block[block.iter().position(|b| !b.is_ascii_alphabetic()).unwrap_or(block.len())..];
            all.push((word, values(block)));
            position = end + word.len();
        }
        all.into_iter()
    }
}

fn values(data: &[u8]) -> Vec<Object> {
    // Ngoặc vuông bao cả khối: đọc như một mảng.
    let wrapped = [b"[", data, b"] x"].concat();
    Operations::new(&wrapped).next().and_then(|(_, operands)| operands.into_iter().next()).and_then(|o| o.as_array().ok().cloned()).unwrap_or_default()
}

fn find(data: &[u8], wanted: &[u8]) -> Option<usize> {
    data.windows(wanted.len()).position(|w| w == wanted)
}

// ---------------------------------------------------------------- Bảng mã một byte

fn table_of(document: &Document, encoding: Option<&Object>, symbolic: bool) -> Vec<Option<String>> {
    let (base, differences) = match encoding {
        Some(Object::Name(name)) => (Some(name.clone()), None),
        Some(Object::Dictionary(dictionary)) => (
            dictionary.get(b"BaseEncoding").and_then(Object::as_name).ok().map(<[u8]>::to_vec),
            dictionary.get_deref(b"Differences", document).ok().and_then(|d| d.as_array().ok()),
        ),
        _ => (None, None),
    };
    let mut table: Vec<Option<String>> = (0..=255u8)
        .map(|code| {
            if code < 32 {
                return None;
            }
            let decoded = match base.as_deref() {
                Some(b"MacRomanEncoding") => encoding_rs::MACINTOSH.decode_without_bom_handling(&[code]).0.into_owned(),
                Some(b"WinAnsiEncoding") => encoding_rs::WINDOWS_1252.decode_without_bom_handling(&[code]).0.into_owned(),
                // Không khai bảng mã: phần lớn là bảng chuẩn của Adobe, phông ký hiệu thì chịu.
                _ => standard(code).map(str::to_owned).unwrap_or_else(|| encoding_rs::WINDOWS_1252.decode_without_bom_handling(&[code]).0.into_owned()),
            };
            (!symbolic || code < 128).then_some(decoded)
        })
        .collect();
    let mut code = 0usize;
    for item in differences.into_iter().flatten() {
        match item {
            Object::Name(name) => {
                if let Some(slot) = table.get_mut(code) {
                    *slot = glyph(&String::from_utf8_lossy(name));
                }
                code += 1;
            }
            other => code = other.as_i64().unwrap_or(0).clamp(0, 256) as usize,
        }
    }
    table
}

fn standard(code: u8) -> Option<&'static str> {
    Some(match code {
        0x27 => "’",
        0x60 => "‘",
        0xa4 => "⁄",
        0xa9 => "'",
        0xaa => "“",
        0xac => "‹",
        0xad => "›",
        0xae => "ﬁ",
        0xaf => "ﬂ",
        0xb1 => "–",
        0xb7 => "•",
        0xb8 => "‚",
        0xb9 => "„",
        0xba => "”",
        0xbc => "…",
        0xd0 => "—",
        0xe1 => "Æ",
        0xe9 => "Ø",
        0xea => "Œ",
        0xf1 => "æ",
        0xf5 => "ı",
        0xf8 => "ł",
        0xf9 => "ø",
        0xfa => "œ",
        0xfb => "ß",
        _ => return None,
    })
}

const GLYPHS: &[(&str, &str)] = &[
    ("space", " "), ("exclam", "!"), ("quotedbl", "\""), ("numbersign", "#"), ("dollar", "$"), ("percent", "%"), ("ampersand", "&"), ("quotesingle", "'"), ("parenleft", "("),
    ("parenright", ")"), ("asterisk", "*"), ("plus", "+"), ("comma", ","), ("hyphen", "-"), ("minus", "−"), ("period", "."), ("slash", "/"), ("zero", "0"), ("one", "1"), ("two", "2"),
    ("three", "3"), ("four", "4"), ("five", "5"), ("six", "6"), ("seven", "7"), ("eight", "8"), ("nine", "9"), ("colon", ":"), ("semicolon", ";"), ("less", "<"), ("equal", "="),
    ("greater", ">"), ("question", "?"), ("at", "@"), ("bracketleft", "["), ("backslash", "\\"), ("bracketright", "]"), ("asciicircum", "^"), ("underscore", "_"), ("grave", "`"),
    ("braceleft", "{"), ("bar", "|"), ("braceright", "}"), ("asciitilde", "~"), ("quoteleft", "‘"), ("quoteright", "’"), ("quotedblleft", "“"), ("quotedblright", "”"),
    ("quotesinglbase", "‚"), ("quotedblbase", "„"), ("guilsinglleft", "‹"), ("guilsinglright", "›"), ("guillemotleft", "«"), ("guillemotright", "»"), ("endash", "–"), ("emdash", "—"),
    ("bullet", "•"), ("ellipsis", "…"), ("dagger", "†"), ("daggerdbl", "‡"), ("section", "§"), ("paragraph", "¶"), ("copyright", "©"), ("registered", "®"), ("trademark", "™"),
    ("degree", "°"), ("plusminus", "±"), ("multiply", "×"), ("divide", "÷"), ("mu", "µ"), ("cent", "¢"), ("sterling", "£"), ("yen", "¥"), ("Euro", "€"), ("currency", "¤"), ("dong", "₫"),
    ("fraction", "⁄"), ("onehalf", "½"), ("onequarter", "¼"), ("threequarters", "¾"), ("onesuperior", "¹"), ("twosuperior", "²"), ("threesuperior", "³"), ("ordfeminine", "ª"),
    ("ordmasculine", "º"), ("exclamdown", "¡"), ("questiondown", "¿"), ("periodcentered", "·"), ("logicalnot", "¬"), ("brokenbar", "¦"), ("nbspace", " "), ("nonbreakingspace", " "),
    ("softhyphen", "\u{ad}"), ("sfthyphen", "\u{ad}"), ("AE", "Æ"), ("ae", "æ"), ("OE", "Œ"), ("oe", "œ"), ("Oslash", "Ø"), ("oslash", "ø"), ("Lslash", "Ł"), ("lslash", "ł"), ("germandbls", "ß"),
    ("Eth", "Ð"), ("eth", "ð"), ("Thorn", "Þ"), ("thorn", "þ"), ("dotlessi", "ı"), ("Dcroat", "Đ"), ("dcroat", "đ"), ("Dslash", "Đ"), ("dmacron", "đ"), ("ff", "ff"), ("fi", "fi"), ("fl", "fl"), ("ffi", "ffi"),
    ("ffl", "ffl"), ("f_f", "ff"), ("f_i", "fi"), ("f_l", "fl"), ("f_f_i", "ffi"), ("f_f_l", "ffl"), ("lozenge", "◊"), ("infinity", "∞"), ("notequal", "≠"), ("lessequal", "≤"),
    ("greaterequal", "≥"), ("approxequal", "≈"), ("arrowright", "→"), ("arrowleft", "←"), ("arrowup", "↑"), ("arrowdown", "↓"), ("arrowdblright", "⇒"), ("alpha", "α"), ("beta", "β"),
    ("gamma", "γ"), ("delta", "δ"), ("epsilon", "ε"), ("theta", "θ"), ("lambda", "λ"), ("pi", "π"), ("rho", "ρ"), ("sigma", "σ"), ("tau", "τ"), ("phi", "φ"), ("omega", "ω"), ("Omega", "Ω"),
    ("Delta", "Δ"), ("Sigma", "Σ"), ("Gamma", "Γ"), ("summation", "∑"), ("integral", "∫"), ("radical", "√"), ("partialdiff", "∂"), ("element", "∈"), ("intersection", "∩"), ("union", "∪"),
    ("similar", "∼"), ("proportional", "∝"), ("universal", "∀"), ("existential", "∃"), ("logicaland", "∧"), ("logicalor", "∨"), ("dotmath", "⋅"), ("asteriskmath", "∗"), ("prime", "′"),
];

const ACCENTS: &[(&str, char)] = &[
    ("circumflex", '\u{302}'), ("breve", '\u{306}'), ("horn", '\u{31b}'), ("acute", '\u{301}'), ("grave", '\u{300}'), ("hookabove", '\u{309}'), ("tilde", '\u{303}'), ("dotbelow", '\u{323}'),
    ("dieresis", '\u{308}'), ("ring", '\u{30a}'), ("caron", '\u{30c}'), ("cedilla", '\u{327}'), ("ogonek", '\u{328}'), ("macron", '\u{304}'), ("dotaccent", '\u{307}'),
    ("hungarumlaut", '\u{30b}'), ("commaaccent", '\u{326}'),
];

/// Tên nét chữ theo bảng của Adobe: "A", "ecircumflexacute", "uni1EA1", "f_i", "one.oldstyle".
fn glyph(name: &str) -> Option<String> {
    if let Some((_, text)) = GLYPHS.iter().find(|(n, _)| *n == name) {
        return Some((*text).to_owned());
    }
    if let Some((base, _)) = name.split_once('.').filter(|(b, _)| !b.is_empty()) {
        return glyph(base);
    }
    for prefix in ["uni", "u"] {
        let Some(digits) = name.strip_prefix(prefix).filter(|d| d.len() >= 4 && d.bytes().all(|b| b.is_ascii_hexdigit())) else { continue };
        let codes: Vec<u32> = if prefix == "uni" { digits.as_bytes().chunks(4).filter_map(|c| u32::from_str_radix(std::str::from_utf8(c).ok()?, 16).ok()).collect() } else { u32::from_str_radix(digits, 16).ok().into_iter().collect() };
        return Some(codes.into_iter().filter_map(char::from_u32).collect());
    }
    let mut characters = name.chars();
    let letter = characters.next().filter(char::is_ascii_alphabetic)?;
    let mut rest = characters.as_str();
    let mut text = String::from(letter);
    while !rest.is_empty() {
        let (accent, mark) = ACCENTS.iter().find(|(n, _)| rest.starts_with(n))?;
        text.push(*mark);
        rest = &rest[accent.len()..];
    }
    Some(crate::encoding::composed(text))
}

fn from_tcvn(c: char) -> char {
    const FROM: &str = "µ¸¶·¹¨»¾¼½Æ©ÇÊÈÉË®ÌÐÎÏÑªÒÕÓÔÖ×ÝØÜÞßãáâä«åèæçé¬êíëìîïóñòô\u{ad}õøö÷ùúýûüþ¡¢§£¤¥¦";
    const TO: &str = "àáảãạăằắẳẵặâầấẩẫậđèéẻẽẹêềếểễệìíỉĩịòóỏõọôồốổỗộơờớởỡợùúủũụưừứửữựỳýỷỹỵĂÂĐÊÔƠƯ";
    FROM.chars().position(|f| f == c).and_then(|i| TO.chars().nth(i)).unwrap_or(c)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glyph_names() {
        let names = ["A", "ecircumflexacute", "Uhorndotbelow", "uni1EA1", "u1F600", "f_f_i", "one.oldstyle", "dcroat", "abrevehookabove", "g123", ".notdef"];
        let texts: Vec<_> = names.iter().map(|n| glyph(n).unwrap_or("?".into())).collect();
        assert_eq!(texts, ["A", "ế", "Ự", "ạ", "😀", "ffi", "1", "đ", "ẳ", "?", "?"]);
    }

    #[test]
    fn unicode_map() {
        let map = UnicodeMap::parse(b"/CIDInit /ProcSet findresource begin 12 dict begin begincmap 1 begincodespacerange <0000> <FFFF> endcodespacerange 2 beginbfchar <0003> <0020> <0004> <00660069> endbfchar 2 beginbfrange <0010><0012><1EA0> <0020> <0021> [<0041> <D83DDE00>] endbfrange endcmap", &mut 1000);
        let get = |c: u32| map.characters.get(&c).map(String::as_str);
        assert_eq!([get(3), get(4), get(0x12), get(0x20), get(0x21), get(5)], [Some(" "), Some("fi"), Some("Ả"), Some("A"), Some("😀"), None]);
        assert_eq!(map.length(&[0, 3, 0]), 2);
    }

    #[test]
    fn old_vietnamese_fonts() {
        let text: String = "TiÕng ViÖt, ®­êng s¾t; §Êt n­íc".chars().map(from_tcvn).collect();
        assert_eq!(text, "Tiếng Việt, đường sắt; Đất nước");
    }
}
