//! Thiết lập bộ gõ, nằm trong `Keys.json`.

use std::collections::BTreeMap;

use fc_model::lang::{self, Language, tr};
use serde::{Deserialize, Serialize};

pub use crate::charset::Charset;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Method {
    Telex,
    SimpleTelex,
    Vni,
    Viqr,
    Hangul,
    Romaji,
    Pinyin,
    Zhuyin,
    Accents,
}

impl Method {
    pub const ALL: [Method; 9] = [Method::Telex, Method::Vni, Method::Viqr, Method::SimpleTelex, Method::Hangul, Method::Romaji, Method::Pinyin, Method::Zhuyin, Method::Accents];

    pub fn language(self) -> Language {
        match self {
            Method::Telex | Method::SimpleTelex | Method::Vni | Method::Viqr => Language::Vietnamese,
            Method::Hangul => Language::Korean,
            Method::Romaji => Language::Japanese,
            Method::Pinyin => Language::SimplifiedChinese,
            Method::Zhuyin => Language::TraditionalChinese,
            Method::Accents => Language::Portuguese,
        }
    }

    /// Các kiểu gõ của ngôn ngữ giao diện; rỗng khi ngôn ngữ đó gõ thẳng được.
    pub fn here() -> impl Iterator<Item = Method> {
        Method::ALL.into_iter().filter(|m| m.language() == lang::current())
    }

    pub fn is_vietnamese(self) -> bool {
        self.language() == Language::Vietnamese
    }

    /// Từ điển phải tải về trước khi dùng được.
    pub fn component(self) -> Option<&'static str> {
        match self {
            Method::Romaji => Some("typing-japanese"),
            Method::Pinyin => Some("typing-pinyin"),
            Method::Zhuyin => Some("typing-zhuyin"),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Method::Telex => "Telex",
            Method::SimpleTelex => tr("Simple Telex", "Telex giản lược"),
            Method::Vni => "VNI",
            Method::Viqr => "VIQR",
            Method::Hangul => tr("Korean, 2-set keyboard", "Tiếng Hàn, bàn phím 2 bộ"),
            Method::Romaji => tr("Japanese, romaji", "Tiếng Nhật, gõ romaji"),
            Method::Pinyin => tr("Simplified Chinese, pinyin", "Tiếng Trung giản thể, bính âm"),
            Method::Zhuyin => tr("Traditional Chinese, zhuyin", "Tiếng Trung phồn thể, chú âm"),
            Method::Accents => tr("Portuguese accents", "Dấu tiếng Bồ Đào Nha"),
        }
    }

    /// Chữ trên biểu tượng ở khay khi đang bật.
    pub fn badge(self) -> &'static str {
        match self.language() {
            Language::Korean => "가",
            Language::Japanese => "あ",
            Language::SimplifiedChinese => "中",
            Language::TraditionalChinese => "ㄅ",
            Language::Portuguese => "Ã",
            _ => "V",
        }
    }
}

/// Phím bật tắt bộ gõ.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Toggle {
    CtrlShift,
    AltZ,
    CtrlSpace,
    ShiftSpace,
    /// Shift bấm rồi nhả một mình.
    Shift,
    RightAlt,
    None,
}

impl Toggle {
    pub const ALL: [Toggle; 7] = [Toggle::CtrlShift, Toggle::AltZ, Toggle::CtrlSpace, Toggle::ShiftSpace, Toggle::Shift, Toggle::RightAlt, Toggle::None];

    pub fn name(self) -> String {
        match self {
            Toggle::CtrlShift => "Ctrl + Shift".into(),
            Toggle::AltZ => "Alt + Z".into(),
            Toggle::CtrlSpace => format!("Ctrl + {}", tr("Space", "Phím cách")),
            Toggle::ShiftSpace => format!("Shift + {}", tr("Space", "Phím cách")),
            Toggle::Shift => "Shift".into(),
            Toggle::RightAlt => tr("Right {}", "{} phải").replace("{}", "Alt"),
            Toggle::None => tr("No key", "Không dùng phím").into(),
        }
    }

    /// Phím quen dùng ở mỗi nước.
    pub fn usual() -> Toggle {
        match lang::current() {
            Language::Korean => Toggle::RightAlt,
            Language::SimplifiedChinese | Language::TraditionalChinese => Toggle::Shift,
            Language::Japanese => Toggle::CtrlSpace,
            _ => Toggle::CtrlShift,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Macro {
    pub from: String,
    pub to: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Typing {
    pub enabled: bool,
    /// `None`: kiểu gõ đầu tiên của ngôn ngữ giao diện.
    pub method: Option<Method>,
    /// Đang gõ ngôn ngữ đã chọn, hay đang gõ thẳng như bàn phím thường.
    pub on: bool,
    pub toggle: Option<Toggle>,
    pub spelling: bool,
    pub modern: bool,
    pub foreign: bool,
    pub charset: Charset,
    pub macros: Vec<Macro>,
    pub macros_when_off: bool,
    /// Trình duyệt và Excel tự điền tiếp chữ, làm phím xoá lùi xoá nhầm.
    pub fix_suggestions: bool,
    pub remember_apps: bool,
    pub apps: BTreeMap<String, bool>,
    /// Chương trình không bao giờ dùng bộ gõ, ví dụ trò chơi.
    pub skip: Vec<String>,
}

impl Default for Typing {
    fn default() -> Typing {
        Typing {
            enabled: false,
            method: None,
            on: true,
            toggle: None,
            spelling: true,
            modern: false,
            foreign: false,
            charset: Charset::Unicode,
            macros: Vec::new(),
            macros_when_off: true,
            fix_suggestions: true,
            remember_apps: true,
            apps: BTreeMap::new(),
            skip: Vec::new(),
        }
    }
}

impl Typing {
    pub fn method(&self) -> Option<Method> {
        self.method.or_else(|| Method::here().next())
    }

    pub fn toggle(&self) -> Toggle {
        self.toggle.unwrap_or_else(Toggle::usual)
    }
}
