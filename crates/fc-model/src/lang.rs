//! Ngôn ngữ giao diện, dùng chung cho ứng dụng và menu chuột phải.
//!
//! Tiếng Anh và tiếng Việt nằm ngay trong mã nguồn: `tr("Save", "Lưu")`. Các ngôn ngữ khác nằm trong `lang/*.po`,
//! tra theo câu tiếng Anh; câu nào chưa dịch thì hiện tiếng Anh. Thêm ngôn ngữ: thêm một dòng vào `ALL`, `code`,
//! `name`, `source`, rồi tạo file `.po` (mở được bằng Poedit). Bài test `translations` báo câu còn thiếu.

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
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

    /// Mã của tiếng nói, không kể vùng hay kiểu chữ.
    pub fn spoken(self) -> &'static str {
        match self {
            English => "en",
            Vietnamese => "vi",
            TraditionalChinese | SimplifiedChinese => "zh",
            Indonesian => "id",
            Portuguese => "pt",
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

/// `code` là mã trong thiết lập; rỗng nghĩa là theo ngôn ngữ của máy.
pub fn set(code: &str) {
    let language = if code.is_empty() { system_language() } else { Language::from_code(code) };
    CURRENT.store(language.unwrap_or(English) as u8, Ordering::Relaxed);
}

#[cfg(windows)]
fn system_language() -> Option<Language> {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        safe fn GetUserDefaultUILanguage() -> u16;
    }
    Language::from_windows(GetUserDefaultUILanguage())
}

/// Ngôn ngữ đầu tiên trong Cài đặt hệ thống mà ứng dụng có.
#[cfg(target_os = "macos")]
fn system_language() -> Option<Language> {
    use std::ffi::{CStr, c_char, c_void};
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFLocaleCopyPreferredLanguages() -> *const c_void;
        fn CFArrayGetCount(array: *const c_void) -> isize;
        fn CFArrayGetValueAtIndex(array: *const c_void, index: isize) -> *const c_void;
        fn CFStringGetCString(string: *const c_void, buffer: *mut c_char, size: isize, encoding: u32) -> u8;
        fn CFRelease(object: *const c_void);
    }
    const UTF8: u32 = 0x0800_0100;
    // SAFETY: các chuỗi thuộc về mảng, mảng chỉ được trả lại sau khi đọc xong.
    unsafe {
        let list = CFLocaleCopyPreferredLanguages();
        if list.is_null() {
            return None;
        }
        let found = (0..CFArrayGetCount(list)).find_map(|index| {
            let mut buffer = [0 as c_char; 64];
            let read = CFStringGetCString(CFArrayGetValueAtIndex(list, index), buffer.as_mut_ptr(), buffer.len() as isize, UTF8);
            (read != 0).then(|| CStr::from_ptr(buffer.as_ptr()).to_str().ok().and_then(Language::from_code)).flatten()
        });
        CFRelease(list);
        found
    }
}

/// `LANGUAGE` là danh sách ưu tiên như "vi:en"; các biến khác như "vi_VN.UTF-8".
#[cfg(not(any(windows, target_os = "macos")))]
fn system_language() -> Option<Language> {
    let of = |name: &str| std::env::var(name).ok().filter(|v| !v.is_empty());
    let locale = of("LC_ALL").or_else(|| of("LC_MESSAGES")).or_else(|| of("LANG"))?;
    from_locale(&of("LANGUAGE").map_or(locale.clone(), |list| format!("{list}:{locale}")))
}

#[cfg(any(test, not(any(windows, target_os = "macos"))))]
fn from_locale(list: &str) -> Option<Language> {
    list.split(':').find_map(|locale| {
        let name = locale.split(['.', '@']).next().unwrap_or_default();
        Language::from_code(&name.replace('_', "-"))
    })
}

/// Chọn câu theo ngôn ngữ giao diện.
pub fn tr(english: &'static str, vietnamese: &'static str) -> &'static str {
    let text = current().translate(english, vietnamese).unwrap_or(english);
    if cfg!(windows) { text } else { for_system(text, WORDS) }
}

/// Tên phím tắt theo cách viết của hệ điều hành.
pub fn shortcut(keys: &'static str) -> &'static str {
    if cfg!(windows) { keys } else { for_system(keys, WORDS) }
}

/// Từ của Windows và cách gọi trên hệ điều hành này.
type Words = &'static [(&'static str, &'static str)];

const WORDS: Words = if cfg!(target_os = "macos") { MAC } else { LINUX };
/// Tên chung, vì mỗi bản Linux có một trình quản lý file riêng.
const LINUX: Words = &[(r"2026\2026", "2026/2026"), ("Recycle Bin", "Trash"), ("Explorer", "Dolphin / Files"), ("回收站", "废纸篓"), ("資源回收筒", "垃圾桶")];
const MAC: Words = &[("Ctrl+", "⌘"), (r"2026\2026", "2026/2026"), ("Recycle Bin", "Trash"), ("Explorer", "Finder"), ("回收站", "废纸篓"), ("資源回收筒", "垃圾桶")];

/// Các câu viết cho Windows, đổi vài từ cho đúng với hệ điều hành này.
fn for_system(text: &'static str, words: Words) -> &'static str {
    // Mỗi câu chỉ đổi một lần rồi giữ lại, vì giao diện hỏi lại ở mọi khung hình.
    static DONE: Mutex<Option<HashMap<&'static str, &'static str>>> = Mutex::new(None);
    if !words.iter().any(|(from, _)| text.contains(from)) {
        return text;
    }
    let mut done = DONE.lock().unwrap_or_else(|e| e.into_inner());
    done.get_or_insert_default().entry(text).or_insert_with(|| {
        let changed = words.iter().fold(text.to_owned(), |text, (from, to)| text.replace(from, to));
        Box::leak(changed.into_boxed_str())
    })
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
    fn system_languages_of_linux() {
        assert_eq!(from_locale("vi_VN.UTF-8"), Some(Vietnamese));
        assert_eq!(from_locale("fr:pt_BR:en:en_US.UTF-8"), Some(Portuguese));
        assert_eq!(from_locale("zh_TW.UTF-8@x"), Some(TraditionalChinese));
        assert_eq!(from_locale("C.UTF-8"), None);
    }

    #[test]
    fn windows_words_are_changed_for_mac() {
        assert_eq!(for_system("Undo (Ctrl+Z)", MAC), "Undo (⌘Z)");
        assert_eq!(for_system("Move to the Recycle Bin", MAC), "Move to the Trash");
        assert_eq!(for_system("Move to the Recycle Bin", MAC), "Move to the Trash");
        assert_eq!(for_system("Ctrl-Alt-Kit", MAC), "Ctrl-Alt-Kit");
    }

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
