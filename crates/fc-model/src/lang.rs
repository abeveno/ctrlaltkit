//! Ngôn ngữ giao diện, dùng chung cho ứng dụng và menu chuột phải.
//!
//! Tiếng Anh và tiếng Việt nằm ngay trong mã nguồn: `tr("Save", "Lưu")`. Các ngôn ngữ khác nằm trong `lang/*.po`,
//! tra theo câu tiếng Anh; câu nào chưa dịch thì hiện tiếng Anh. Thêm ngôn ngữ: thêm một dòng vào `ALL`, `code`,
//! `name`, `source`, rồi tạo file `.po` (mở được bằng Poedit). Bài test `translations` báo câu còn thiếu.

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU8, Ordering};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Language {
    English,
    Vietnamese,
    TraditionalChinese,
    SimplifiedChinese,
    Indonesian,
    Portuguese,
    Korean,
    Japanese,
}

use Language::*;

pub const ALL: [Language; 8] = [English, Vietnamese, TraditionalChinese, SimplifiedChinese, Indonesian, Portuguese, Korean, Japanese];

static CURRENT: AtomicU8 = AtomicU8::new(0);

impl Language {
    /// Mã ghi trong file thiết lập.
    pub fn code(self) -> &'static str {
        match self {
            English => "en",
            Vietnamese => "vi-VN",
            TraditionalChinese => "zh-Hant",
            SimplifiedChinese => "zh-Hans",
            Indonesian => "id",
            Portuguese => "pt-BR",
            Korean => "ko",
            Japanese => "ja",
        }
    }

    /// Tên viết bằng chính ngôn ngữ đó.
    pub fn name(self) -> &'static str {
        match self {
            English => "English",
            Vietnamese => "Tiếng Việt",
            TraditionalChinese => "繁體中文",
            SimplifiedChinese => "简体中文",
            Indonesian => "Bahasa Indonesia",
            Portuguese => "Português",
            Korean => "한국어",
            Japanese => "日本語",
        }
    }

    /// Bản dịch; tiếng Anh và tiếng Việt đã có sẵn trong mã nguồn.
    pub fn source(self) -> Option<&'static str> {
        Some(match self {
            English | Vietnamese => return None,
            TraditionalChinese => include_str!("../lang/zh-Hant.po"),
            SimplifiedChinese => include_str!("../lang/zh-Hans.po"),
            Indonesian => include_str!("../lang/id.po"),
            Portuguese => include_str!("../lang/pt-BR.po"),
            Korean => include_str!("../lang/ko.po"),
            Japanese => include_str!("../lang/ja.po"),
        })
    }

    /// Nhận cả mã của File Converter gốc như `zh-CN`, `pt-PT`.
    pub fn from_code(code: &str) -> Option<Language> {
        let code = code.to_ascii_lowercase();
        let mut parts = code.split(['-', '_']);
        Some(match parts.next()? {
            "en" => English,
            "vi" => Vietnamese,
            "zh" if parts.any(|p| matches!(p, "hant" | "tw" | "hk" | "mo")) => TraditionalChinese,
            "zh" => SimplifiedChinese,
            "id" => Indonesian,
            "pt" => Portuguese,
            "ko" => Korean,
            "ja" => Japanese,
            _ => return None,
        })
    }

    /// Từ mã ngôn ngữ (LANGID) của Windows.
    pub fn from_windows(id: u16) -> Option<Language> {
        Some(match (id & 0x3ff, id) {
            (0x09, _) => English,
            (0x2a, _) => Vietnamese,
            (0x04, 0x0404 | 0x0c04 | 0x1404 | 0x7c04) => TraditionalChinese,
            (0x04, _) => SimplifiedChinese,
            (0x21, _) => Indonesian,
            (0x16, _) => Portuguese,
            (0x12, _) => Korean,
            (0x11, _) => Japanese,
            _ => return None,
        })
    }

    fn table(self) -> Option<&'static Table> {
        static TABLES: [OnceLock<Table>; ALL.len()] = [const { OnceLock::new() }; ALL.len()];
        let source = self.source()?;
        Some(TABLES[self as usize].get_or_init(|| Table::parse(source)))
    }

    /// Bản dịch của một câu; `None` nếu chưa có.
    pub fn translate(self, english: &'static str, vietnamese: &'static str) -> Option<&'static str> {
        match self {
            English => Some(english),
            Vietnamese => Some(vietnamese),
            _ => self.table()?.find(english, vietnamese),
        }
    }
}

pub fn current() -> Language {
    ALL[CURRENT.load(Ordering::Relaxed) as usize]
}

/// `code` là mã trong thiết lập; rỗng nghĩa là theo ngôn ngữ của Windows.
pub fn set(code: &str) {
    let language = if code.is_empty() { windows_language() } else { Language::from_code(code) };
    CURRENT.store(language.unwrap_or(English) as u8, Ordering::Relaxed);
}

#[cfg(windows)]
fn windows_language() -> Option<Language> {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        safe fn GetUserDefaultUILanguage() -> u16;
    }
    Language::from_windows(GetUserDefaultUILanguage())
}

#[cfg(not(windows))]
fn windows_language() -> Option<Language> {
    None
}

/// Chọn câu theo ngôn ngữ giao diện.
pub fn tr(english: &'static str, vietnamese: &'static str) -> &'static str {
    current().translate(english, vietnamese).unwrap_or(english)
}

/// Phần cần dùng của định dạng `.po`: `msgctxt`, `msgid`, `msgstr`, mỗi chuỗi có thể kéo dài nhiều dòng.
///
/// Một từ tiếng Anh có hai nghĩa thì `msgctxt` là câu tiếng Việt đi cùng nó, ví dụ "Line" là "Dòng" hay "Đường".
#[derive(Default)]
pub struct Table {
    plain: HashMap<Cow<'static, str>, &'static str>,
    exact: HashMap<(Cow<'static, str>, Cow<'static, str>), &'static str>,
}

impl Table {
    pub fn parse(source: &'static str) -> Table {
        let mut table = Table::default();
        // msgctxt, msgid, msgstr của mục đang đọc.
        let mut entry: [Option<Cow<'static, str>>; 3] = Default::default();
        let mut field = 0;
        for line in source.lines().map(str::trim) {
            let text = if let Some(rest) = line.strip_prefix("msgctxt ") {
                table.add(&mut entry);
                field = 0;
                rest
            } else if let Some(rest) = line.strip_prefix("msgid ") {
                if entry[1].is_some() {
                    table.add(&mut entry);
                }
                field = 1;
                rest
            } else if let Some(rest) = line.strip_prefix("msgstr ") {
                field = 2;
                rest
            } else if line.starts_with('"') {
                line
            } else {
                continue;
            };
            let Some(text) = text.strip_prefix('"').and_then(|t| t.strip_suffix('"')) else { continue };
            let text = unescape(text);
            entry[field] = Some(match entry[field].take() {
                Some(before) => Cow::Owned(before.into_owned() + &text),
                None => text,
            });
        }
        table.add(&mut entry);
        table
    }

    fn add(&mut self, entry: &mut [Option<Cow<'static, str>>; 3]) {
        let [context, id, text] = std::mem::take(entry);
        let (Some(id), Some(text)) = (id, text) else { return };
        // Mục có `msgid` rỗng là phần đầu file; câu chưa dịch thì `msgstr` rỗng.
        if id.is_empty() || text.is_empty() {
            return;
        }
        let text: &'static str = match text {
            Cow::Borrowed(text) => text,
            Cow::Owned(text) => Box::leak(text.into_boxed_str()),
        };
        match context {
            Some(context) => drop(self.exact.insert((id, context), text)),
            None => drop(self.plain.insert(id, text)),
        }
    }

    pub fn find(&self, english: &'static str, vietnamese: &'static str) -> Option<&'static str> {
        let exact = if self.exact.is_empty() { None } else { self.exact.get(&(Cow::Borrowed(english), Cow::Borrowed(vietnamese))) };
        exact.or_else(|| self.plain.get(english)).copied()
    }

    pub fn len(&self) -> usize {
        self.plain.len() + self.exact.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Các cặp câu tiếng Anh và bản dịch.
    pub fn entries(&self) -> impl Iterator<Item = (&str, &'static str)> {
        self.plain.iter().map(|(id, text)| (&**id, *text)).chain(self.exact.iter().map(|((id, _), text)| (&**id, *text)))
    }
}

fn unescape(text: &'static str) -> Cow<'static, str> {
    if !text.contains('\\') {
        return Cow::Borrowed(text);
    }
    let mut result = String::with_capacity(text.len());
    let mut characters = text.chars();
    while let Some(c) = characters.next() {
        match (c, if c == '\\' { characters.next() } else { None }) {
            (_, Some('n')) => result.push('\n'),
            (_, Some('t')) => result.push('\t'),
            (_, Some(other)) => result.push(other),
            (c, None) => result.push(c),
        }
    }
    Cow::Owned(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_are_understood() {
        for language in ALL {
            assert_eq!(Language::from_code(language.code()), Some(language));
        }
        assert_eq!(Language::from_code("zh-TW"), Some(TraditionalChinese));
        assert_eq!(Language::from_code("zh-CN"), Some(SimplifiedChinese));
        assert_eq!(Language::from_code("pt-PT"), Some(Portuguese));
        assert_eq!(Language::from_code("fr-FR"), None);
        assert_eq!(Language::from_windows(0x0404), Some(TraditionalChinese));
        assert_eq!(Language::from_windows(0x0804), Some(SimplifiedChinese));
        assert_eq!(Language::from_windows(0x0816), Some(Portuguese));
        assert_eq!(Language::from_windows(0x040c), None);
    }

    #[test]
    fn translation_files_are_read() {
        let table = Table::parse(
            "msgid \"\"\nmsgstr \"Language: x\\n\"\n\n# ghi chú\nmsgid \"Line\"\nmsgstr \"một\"\n\nmsgctxt \"Dòng\"\nmsgid \"Line\"\nmsgstr \"hai\"\n\nmsgid \"a \\\"b\\\"\\n\"\n\"c\"\nmsgstr \"\"\n\"d\\\\e\"\n\nmsgid \"empty\"\nmsgstr \"\"\n",
        );
        assert_eq!(table.len(), 3);
        assert_eq!(table.find("Line", "Đường"), Some("một"));
        assert_eq!(table.find("Line", "Dòng"), Some("hai"));
        assert_eq!(table.find("a \"b\"\nc", ""), Some("d\\e"));
        assert_eq!(table.find("empty", ""), None);
    }
}
