//! Font hệ thống: Segoe UI, font của ngôn ngữ giao diện, và các font khác chỉ nạp khi tên file cần tới.

use std::path::PathBuf;
use std::sync::Arc;

use eframe::egui::{self, FontData, FontDefinitions, FontFamily};
use fc_model::lang::{self, Language};

const MAIN: &str = "segoeui.ttf";

pub struct Fonts {
    definitions: FontDefinitions,
    /// Theo thứ tự đã nạp; font không có trên máy cũng nằm đây để khỏi tìm lại.
    loaded: Vec<&'static str>,
    language: Option<&'static str>,
}

fn read(name: &str) -> Option<Vec<u8>> {
    let windows = std::env::var_os("WINDIR").map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from);
    std::fs::read(windows.join("Fonts").join(name)).ok()
}

/// Font có chữ cho ký tự này, nếu Segoe UI không có.
fn special_font(c: char) -> Option<&'static str> {
    match c as u32 {
        0x3040..=0x30ff => Some("YuGothM.ttc"),
        0x1100..=0x11ff | 0x3130..=0x318f | 0xac00..=0xd7af => Some("malgun.ttf"),
        0x2e80..=0x9fff | 0xf900..=0xfaff | 0xff00..=0xffef => Some("msyh.ttc"),
        0x0e00..=0x0e7f => Some("LeelawUI.ttf"),
        0x0900..=0x0dff => Some("Nirmala.ttc"),
        _ => None,
    }
}

/// Chữ Hán của Nhật, Đài Loan và Trung Quốc có nét khác nhau, nên font của ngôn ngữ đang dùng phải đứng trước.
fn language_font(language: Language) -> Option<&'static str> {
    match language {
        Language::Japanese => Some("YuGothM.ttc"),
        Language::Korean => Some("malgun.ttf"),
        Language::SimplifiedChinese => Some("msyh.ttc"),
        Language::TraditionalChinese => Some("msjh.ttc"),
        _ => None,
    }
}

impl Fonts {
    pub fn install(context: &egui::Context) -> Self {
        let mut fonts = Fonts { definitions: FontDefinitions::default(), loaded: Vec::new(), language: language_font(lang::current()) };
        fonts.load(MAIN);
        if let Some(name) = fonts.language {
            fonts.load(name);
        }
        fonts.apply(context);
        fonts
    }

    fn load(&mut self, name: &'static str) -> bool {
        if self.loaded.contains(&name) {
            return false;
        }
        self.loaded.push(name);
        let Some(data) = read(name) else { return false };
        let mut data = FontData::from_owned(data);
        // Trong ba file này, font thứ hai là bản "UI", có đường chân chữ khớp với Segoe UI.
        if matches!(name, "YuGothM.ttc" | "msyh.ttc" | "msjh.ttc") {
            data.index = 1;
        }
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
