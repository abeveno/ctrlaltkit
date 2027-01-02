//! Font hệ thống: Segoe UI, font của ngôn ngữ giao diện, và các font khác chỉ nạp khi tên file cần tới.

#[cfg(windows)]
use std::path::PathBuf;
use std::sync::Arc;

use eframe::egui::{self, FontData, FontDefinitions, FontFamily};
use fc_model::lang::{self, Language};

#[cfg(windows)]
mod names {
    pub const MAIN: &str = "segoeui.ttf";
    pub const BOLD: &str = "segoeuib.ttf";
    pub const JAPANESE: &str = "YuGothM.ttc";
    pub const KOREAN: &str = "malgun.ttf";
    pub const SIMPLIFIED: &str = "msyh.ttc";
    pub const TRADITIONAL: &str = "msjh.ttc";
    pub const THAI: &str = "LeelawUI.ttf";
    pub const INDIC: &str = "Nirmala.ttc";
    pub const BURMESE: &str = "mmrtext.ttf";
    pub const ETHIOPIC: &str = "ebrima.ttf";
    /// Font đều chữ cho cửa sổ dòng lệnh, và số thứ tự bản đậm trong file của nó.
    pub const FIXED: &str = "consola.ttf";
    pub const FIXED_BOLD: (&str, u32) = ("consolab.ttf", 0);
    pub const TIBETAN: &str = "himalaya.ttf";
    /// Trong ba file này, font thứ hai là bản "UI", có đường chân chữ khớp với Segoe UI.
    pub const SECOND: &[&str] = &[JAPANESE, SIMPLIFIED, TRADITIONAL];
}

/// Linux không có bộ font chung, nên ứng dụng mang theo Noto trong thư mục `fonts`. Sau dấu "#" là số thứ tự của font trong file.
#[cfg(not(any(windows, target_os = "macos")))]
mod names {
    pub const MAIN: &str = "NotoSans-Regular.ttf";
    pub const BOLD: &str = "NotoSans-Bold.ttf";
    pub const JAPANESE: &str = "NotoSansCJK-Regular.ttc#0";
    pub const KOREAN: &str = "NotoSansCJK-Regular.ttc#1";
    pub const SIMPLIFIED: &str = "NotoSansCJK-Regular.ttc#2";
    pub const TRADITIONAL: &str = "NotoSansCJK-Regular.ttc#3";
    pub const THAI: &str = "NotoSansThai-Regular.ttf";
    pub const INDIC: &str = "NotoSansDevanagari-Regular.ttf";
    pub const FIXED: &str = "NotoSansMono-Regular.ttf";
    pub const FIXED_BOLD: (&str, u32) = ("NotoSansMono-Bold.ttf", 0);

    /// Mẫu của fontconfig để tìm font thay thế trên máy khi chạy không có thư mục `fonts`.
    pub fn pattern(name: &str) -> &'static str {
        match name {
            BOLD => "sans:bold",
            JAPANESE => "sans:lang=ja",
            KOREAN => "sans:lang=ko",
            SIMPLIFIED => "sans:lang=zh-cn",
            TRADITIONAL => "sans:lang=zh-tw",
            THAI => "sans:lang=th",
            INDIC => "sans:lang=hi",
            FIXED => "monospace",
            _ if name == FIXED_BOLD.0 => "monospace:bold",
            _ => "sans:lang=vi",
        }
    }
}

#[cfg(target_os = "macos")]
mod names {
    pub const MAIN: &str = "SFNS.ttf";
    /// Font hệ thống của macOS đổi độ đậm bằng trục biến thiên mà egui không dùng được.
    pub const BOLD: &str = "Supplemental/Arial Bold.ttf";
    pub const JAPANESE: &str = "ヒラギノ角ゴシック W3.ttc";
    pub const KOREAN: &str = "AppleSDGothicNeo.ttc";
    pub const SIMPLIFIED: &str = "Hiragino Sans GB.ttc";
    pub const TRADITIONAL: &str = "STHeiti Light.ttc";
    pub const THAI: &str = "ThonburiUI.ttc";
    pub const INDIC: &str = "Kohinoor.ttc";
    pub const FIXED: &str = "Menlo.ttc";
    pub const FIXED_BOLD: (&str, u32) = ("Menlo.ttc", 1);
}

use names::*;

/// Họ font đậm cho phần xem tài liệu; chỉ có trong cửa sổ dùng `install_with_bold`.
pub fn bold() -> FontFamily {
    FontFamily::Name("bold".into())
}

/// Họ font đều chữ nét đậm; chỉ có trong cửa sổ dùng `install_for_terminal`.
pub fn fixed_bold() -> FontFamily {
    FontFamily::Name("fixed-bold".into())
}

pub struct Fonts {
    definitions: FontDefinitions,
    /// Theo thứ tự đã nạp; font không có trên máy cũng nằm đây để khỏi tìm lại.
    loaded: Vec<&'static str>,
    language: Option<&'static str>,
    bold: bool,
    terminal: bool,
}

/// Nội dung file font và số thứ tự của font trong file.
#[cfg(windows)]
fn read(name: &str) -> Option<(Vec<u8>, u32)> {
    let windows = std::env::var_os("WINDIR").map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from);
    Some((std::fs::read(windows.join("Fonts").join(name)).ok()?, SECOND.contains(&name) as u32))
}

#[cfg(target_os = "macos")]
fn read(name: &str) -> Option<(Vec<u8>, u32)> {
    Some((std::fs::read(std::path::Path::new("/System/Library/Fonts").join(name)).ok()?, 0))
}

#[cfg(not(any(windows, target_os = "macos")))]
fn read(name: &str) -> Option<(Vec<u8>, u32)> {
    let (file, index) = name.split_once('#').unwrap_or((name, "0"));
    let bundled = std::env::current_exe().ok().and_then(|exe| std::fs::read(exe.parent()?.join("fonts").join(file)).ok());
    if let Some(data) = bundled {
        return Some((data, index.parse().ok()?));
    }
    let (file, index) = fc_model::programs::font(names::pattern(name))?;
    Some((std::fs::read(file).ok()?, index))
}

/// Font có chữ cho ký tự này, nếu Segoe UI không có.
fn special_font(c: char) -> Option<&'static str> {
    match c as u32 {
        0x3040..=0x30ff => Some(JAPANESE),
        0x1100..=0x11ff | 0x3130..=0x318f | 0xac00..=0xd7af => Some(KOREAN),
        0x2e80..=0x9fff | 0xf900..=0xfaff | 0xff00..=0xffef => Some(SIMPLIFIED),
        0x0e00..=0x0e7f => Some(THAI),
        // Bản đang dịch có thể là các tiếng này; font tiếng Thái của Windows có luôn chữ Lào và Khmer.
        #[cfg(windows)]
        0x0e80..=0x0eff | 0x1780..=0x17ff => Some(THAI),
        #[cfg(windows)]
        0x1000..=0x109f => Some(BURMESE),
        #[cfg(windows)]
        0x1200..=0x139f => Some(ETHIOPIC),
        #[cfg(windows)]
        0x0f00..=0x0fff => Some(TIBETAN),
        0x0900..=0x0dff => Some(INDIC),
        _ => None,
    }
}

/// Chữ Hán của Nhật, Đài Loan và Trung Quốc có nét khác nhau, nên font của ngôn ngữ đang dùng phải đứng trước.
fn language_font(language: Language) -> Option<&'static str> {
    match language {
        Language::Japanese => Some(JAPANESE),
        Language::Korean => Some(KOREAN),
        Language::SimplifiedChinese => Some(SIMPLIFIED),
        Language::TraditionalChinese => Some(TRADITIONAL),
        _ => None,
    }
}

impl Fonts {
    pub fn install(context: &egui::Context) -> Self {
        let mut fonts = Fonts { definitions: FontDefinitions::default(), loaded: Vec::new(), language: language_font(lang::current()), bold: false, terminal: false };
        fonts.load(MAIN);
        if let Some(name) = fonts.language {
            fonts.load(name);
        }
        fonts.apply(context);
        fonts
    }

    /// Phải gọi khi mở cửa sổ: font chỉ có hiệu lực từ khung hình sau, mà dùng họ chữ chưa có thì egui dừng chương trình.
    pub fn install_with_bold(context: &egui::Context) -> Self {
        let mut fonts = Fonts::install(context);
        fonts.bold = true;
        // Không đi qua `load`: font đậm chỉ dùng cho họ riêng của nó.
        if let Some((data, index)) = read(BOLD) {
            fonts.definitions.font_data.insert(BOLD.to_owned(), Arc::new(FontData { index, ..FontData::from_owned(data) }));
        }
        fonts.apply(context);
        fonts
    }

    pub fn install_for_terminal(context: &egui::Context) -> Self {
        let mut fonts = Fonts::install(context);
        fonts.terminal = true;
        for (key, name, index) in [("fixed", FIXED, 0), ("fixed-bold", FIXED_BOLD.0, FIXED_BOLD.1)] {
            if let Some((data, own)) = read(name) {
                let data = FontData { index: index.max(own), ..FontData::from_owned(data) };
                fonts.definitions.font_data.insert(key.to_owned(), Arc::new(data));
            }
        }
        fonts.apply(context);
        fonts
    }

    fn load(&mut self, name: &'static str) -> bool {
        if self.loaded.contains(&name) {
            return false;
        }
        self.loaded.push(name);
        let Some((data, index)) = read(name) else { return false };
        let data = FontData { index, ..FontData::from_owned(data) };
        self.definitions.font_data.insert(name.to_owned(), Arc::new(data));
        true
    }

    /// Segoe UI, font của ngôn ngữ, font có sẵn của egui, rồi các font còn lại.
    fn apply(&mut self, context: &egui::Context) {
        let mut families = FontDefinitions::default().families;
        for (family, list) in &mut families {
            let first: Vec<&str> = [Some(MAIN), self.language].into_iter().flatten().filter(|n| self.definitions.font_data.contains_key(*n)).collect();
            let others = self.loaded.iter().filter(|n| !first.contains(n) && self.definitions.font_data.contains_key(**n)).map(|n| (*n).to_owned());
            let at = if *family == FontFamily::Monospace { list.len() } else { 0 };
            list.splice(at..at, first.iter().map(|n| (*n).to_owned()));
            list.extend(others);
        }
        if self.bold {
            let mut list = families[&FontFamily::Proportional].clone();
            if self.definitions.font_data.contains_key(BOLD) {
                list.insert(0, BOLD.to_owned());
            }
            families.insert(bold(), list);
        }
        if self.terminal {
            let list = families[&FontFamily::Monospace].clone();
            for (key, family) in [("fixed", FontFamily::Monospace), ("fixed-bold", fixed_bold())] {
                let first = self.definitions.font_data.contains_key(key).then(|| key.to_owned());
                families.insert(family, first.into_iter().chain(list.clone()).collect());
            }
        }
        self.definitions.families = families;
        context.set_fonts(self.definitions.clone());
    }

    /// Gọi khi ngôn ngữ giao diện có thể đã đổi.
    pub fn follow_language(&mut self, context: &egui::Context) {
        let wanted = language_font(lang::current());
        if wanted != self.language {
            self.language = wanted;
            if let Some(name) = wanted {
                self.load(name);
            }
            self.apply(context);
        }
    }

    pub fn ensure(&mut self, context: &egui::Context, texts: impl Iterator<Item = String>) {
        let mut changed = false;
        for text in texts {
            for name in text.chars().filter_map(special_font) {
                changed |= self.load(name);
            }
        }
        if changed {
            self.apply(context);
        }
    }
}

#[cfg(all(test, not(windows)))]
mod tests {
    use super::*;

    /// Font thiếu hoặc không đọc được thì chữ hiện thành ô vuông.
    #[test]
    fn system_fonts_have_the_letters() {
        for (name, letters) in [(MAIN, "Aảữợđ"), (JAPANESE, "あ漢"), (KOREAN, "한"), (SIMPLIFIED, "汉"), (TRADITIONAL, "漢"), (THAI, "ก"), (INDIC, "अ")] {
            let (data, index) = read(name).unwrap_or_else(|| panic!("thiếu {name}"));
            let context = egui::Context::default();
            let mut definitions = FontDefinitions::empty();
            definitions.font_data.insert(name.to_owned(), Arc::new(FontData { index, ..FontData::from_owned(data) }));
            definitions.families.insert(FontFamily::Proportional, vec![name.to_owned()]);
            definitions.families.insert(FontFamily::Monospace, vec![name.to_owned()]);
            context.set_fonts(definitions);
            let _ = context.run(Default::default(), |c| {
                assert!(c.fonts(|f| f.has_glyphs(&egui::FontId::proportional(14.0), letters)), "{name}: {letters}");
            });
        }
    }
}
