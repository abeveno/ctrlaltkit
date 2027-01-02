//! Các bộ màu của trình soạn thảo.

use eframe::egui::Color32;
use fc_text::Class;

pub struct Theme {
    pub name: &'static str,
    pub ground: Color32,
    pub text: Color32,
    /// Số dòng và các ký hiệu phụ.
    pub faint: Color32,
    /// Nền của dòng đang đứng.
    pub line: Color32,
    pub selection: Color32,
    pub found: Color32,
    pub same: Color32,
    comment: Color32,
    string: Color32,
    number: Color32,
    keyword: Color32,
    kind: Color32,
    function: Color32,
    variable: Color32,
    tag: Color32,
}

const fn hex(value: u32) -> Color32 {
    Color32::from_rgb((value >> 16) as u8, (value >> 8) as u8, value as u8)
}

pub const THEMES: [Theme; 6] = [
    Theme { name: "Dark", ground: hex(0x1e1e1e), text: hex(0xd4d4d4), faint: hex(0x858585), line: hex(0x282828), selection: hex(0x264f78), found: hex(0x613214), same: hex(0x3a3d41), comment: hex(0x6a9955), string: hex(0xce9178), number: hex(0xb5cea8), keyword: hex(0x569cd6), kind: hex(0x4ec9b0), function: hex(0xdcdcaa), variable: hex(0x9cdcfe), tag: hex(0x569cd6) },
    Theme { name: "Light", ground: hex(0xffffff), text: hex(0x1f1f1f), faint: hex(0x7a8490), line: hex(0xf1f5fa), selection: hex(0xadd6ff), found: hex(0xffd88a), same: hex(0xe3e6ea), comment: hex(0x008000), string: hex(0xa31515), number: hex(0x098658), keyword: hex(0x0000ff), kind: hex(0x267f99), function: hex(0x795e26), variable: hex(0x001080), tag: hex(0x800000) },
    Theme { name: "Monokai", ground: hex(0x272822), text: hex(0xf8f8f2), faint: hex(0x90908a), line: hex(0x32332b), selection: hex(0x555646), found: hex(0x6b5a1e), same: hex(0x414339), comment: hex(0x95917e), string: hex(0xe6db74), number: hex(0xae81ff), keyword: hex(0xf92672), kind: hex(0x66d9ef), function: hex(0xa6e22e), variable: hex(0xfd971f), tag: hex(0xf92672) },
    Theme { name: "Dracula", ground: hex(0x282a36), text: hex(0xf8f8f2), faint: hex(0x8690b8), line: hex(0x313442), selection: hex(0x4b5170), found: hex(0x6d5a2a), same: hex(0x3d4052), comment: hex(0x7f8fc4), string: hex(0xf1fa8c), number: hex(0xbd93f9), keyword: hex(0xff79c6), kind: hex(0x8be9fd), function: hex(0x50fa7b), variable: hex(0xffb86c), tag: hex(0xff79c6) },
    Theme { name: "Solarized Light", ground: hex(0xfdf6e3), text: hex(0x4b626b), faint: hex(0x7c8a8a), line: hex(0xf3ecd7), selection: hex(0xd9d2b9), found: hex(0xf4d38a), same: hex(0xe9e2cc), comment: hex(0x7b8b8b), string: hex(0x1f857c), number: hex(0xc02f73), keyword: hex(0x6b7a00), kind: hex(0x946f00), function: hex(0x1f78b8), variable: hex(0xb8450f), tag: hex(0x1f78b8) },
    Theme { name: "Nord", ground: hex(0x2e3440), text: hex(0xd8dee9), faint: hex(0x8792a8), line: hex(0x373e4c), selection: hex(0x4c5a73), found: hex(0x6b5b34), same: hex(0x434c5e), comment: hex(0x8493ad), string: hex(0xa3be8c), number: hex(0xc79bc1), keyword: hex(0x81a1c1), kind: hex(0x8fbcbb), function: hex(0x88c0d0), variable: hex(0xe0b58a), tag: hex(0x81a1c1) },
];

impl Theme {
    pub fn named(name: &str) -> &'static Theme {
        THEMES.iter().find(|t| t.name == name).unwrap_or(&THEMES[0])
    }

    pub fn is_dark(&self) -> bool {
        self.ground.r() < 128
    }

    pub fn color(&self, class: Class) -> Color32 {
        match class {
            Class::Plain | Class::Mark => self.text,
            Class::Comment => self.comment,
            Class::Text | Class::Added => self.string,
            Class::Number | Class::Constant => self.number,
            Class::Keyword => self.keyword,
            Class::Type => self.kind,
            Class::Function => self.function,
            Class::Variable | Class::Attribute => self.variable,
            Class::Tag | Class::Heading => self.tag,
            Class::Strong => self.kind,
            Class::Removed | Class::Wrong => if self.is_dark() { hex(0xf48771) } else { hex(0xc02020) },
        }
    }

    pub fn heavy(class: Class) -> bool {
        matches!(class, Class::Heading | Class::Strong)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn light(color: Color32) -> f32 {
        let part = |v: u8| {
            let v = v as f32 / 255.0;
            if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
        };
        0.2126 * part(color.r()) + 0.7152 * part(color.g()) + 0.0722 * part(color.b())
    }

    /// Chữ nào cũng phải đọc được trên nền thường và trên dòng đang đứng.
    #[test]
    fn every_colour_can_be_read() {
        let classes = [Class::Plain, Class::Comment, Class::Text, Class::Number, Class::Keyword, Class::Type, Class::Function, Class::Variable, Class::Tag, Class::Wrong];
        for theme in &THEMES {
            for ground in [theme.ground, theme.line] {
                for color in classes.map(|c| theme.color(c)).into_iter().chain([theme.faint]) {
                    let (a, b) = (light(color), light(ground));
                    let contrast = (a.max(b) + 0.05) / (a.min(b) + 0.05);
                    assert!(contrast >= 3.0, "{} {color:?} {contrast:.2}", theme.name);
                }
            }
        }
    }
}
