//! Danh sách ngôn ngữ và giọng đọc.

use anyhow::Result;
use fc_capture::tr;

use super::Reader;
use super::kokoro::Kokoro;
use super::turbo::Turbo;
use crate::components::require;

pub struct Language {
    /// Cũng là phần cuối của tên ô chọn giọng.
    pub id: &'static str,
    pub field: &'static str,
    pub voices: &'static [Voice],
}

pub struct Voice {
    /// Tên giọng trong mô hình.
    pub id: &'static str,
    /// Tên riêng; trống nếu trùng với `id`.
    name: &'static str,
    pub woman: bool,
    /// Miền và kiểu đọc, chỉ có ở giọng tiếng Việt.
    kind: Option<(Region, Style)>,
}

#[derive(Clone, Copy)]
enum Region {
    North,
    Center,
    South,
}

#[derive(Clone, Copy)]
enum Style {
    Story,
    News,
    Natural,
}

use Region::{Center, North, South};
use Style::{Natural, News, Story};

const fn vieneu(id: &'static str, woman: bool, region: Region, style: Style) -> Voice {
    Voice { id, name: "", woman, kind: Some((region, style)) }
}

const fn kokoro(id: &'static str, name: &'static str, woman: bool) -> Voice {
    Voice { id, name, woman, kind: None }
}

pub const VIETNAMESE: &str = "vi";

/// Giọng đứng đầu mỗi danh sách là giọng mặc định. Giọng kể chuyện xếp trước vì hợp với sách.
pub const LANGUAGES: &[Language] = &[
    Language {
        id: VIETNAMESE,
        field: "voice-vi",
        voices: &[
            vieneu("Ngọc Linh", true, North, Story),
            vieneu("Thanh Bình", false, North, Story),
            vieneu("Quỳnh Anh", true, North, Story),
            vieneu("Thiện Minh", false, North, Story),
            vieneu("Thiền Tâm Đức", false, North, Story),
            vieneu("Mỹ Duyên", true, South, Story),
            vieneu("Thái Sơn", false, South, Story),
            vieneu("Thục Đoan", true, South, Story),
            vieneu("Đức Trí", false, South, Story),
            vieneu("Kim Thanh", true, South, Story),
            vieneu("Mai Anh", true, North, News),
            vieneu("Minh Đức", false, North, News),
            vieneu("Thùy Dung", true, South, News),
            vieneu("Minh Triết", false, South, News),
            vieneu("Trúc Ly", true, North, Natural),
            vieneu("Hải Đăng", false, North, Natural),
            vieneu("Ngọc Huyền", true, North, Natural),
            vieneu("Đoan Trang", true, North, Natural),
            vieneu("Phạm Tuyên", false, North, Natural),
            vieneu("Xuân Vĩnh", false, North, Natural),
            vieneu("Quốc Tuấn", false, North, Natural),
            vieneu("Adam bựa", false, North, Natural),
            vieneu("Ngọc Trân", true, Center, Natural),
            vieneu("Quang Sơn", false, Center, Natural),
            vieneu("Adam", false, South, Natural),
        ],
    },
    Language {
        id: "en-us",
        field: "voice-en-us",
        voices: &[
            kokoro("af_heart", "Heart", true),
            kokoro("af_bella", "Bella", true),
            kokoro("af_nicole", "Nicole", true),
            kokoro("af_sarah", "Sarah", true),
            kokoro("af_kore", "Kore", true),
            kokoro("af_aoede", "Aoede", true),
            kokoro("am_michael", "Michael", false),
            kokoro("am_fenrir", "Fenrir", false),
            kokoro("am_puck", "Puck", false),
        ],
    },
    Language {
        id: "en-gb",
        field: "voice-en-gb",
        voices: &[kokoro("bf_emma", "Emma", true), kokoro("bf_isabella", "Isabella", true), kokoro("bm_george", "George", false), kokoro("bm_fable", "Fable", false)],
    },
    Language { id: "es", field: "voice-es", voices: &[kokoro("ef_dora", "Dora", true), kokoro("em_alex", "Alex", false)] },
    Language { id: "fr", field: "voice-fr", voices: &[kokoro("ff_siwis", "Siwis", true)] },
    Language {
        id: "hi",
        field: "voice-hi",
        voices: &[kokoro("hf_alpha", "Alpha", true), kokoro("hf_beta", "Beta", true), kokoro("hm_omega", "Omega", false), kokoro("hm_psi", "Psi", false)],
    },
    Language { id: "it", field: "voice-it", voices: &[kokoro("if_sara", "Sara", true), kokoro("im_nicola", "Nicola", false)] },
    Language { id: "pt", field: "voice-pt", voices: &[kokoro("pf_dora", "Dora", true), kokoro("pm_alex", "Alex", false)] },
    Language {
        id: "zh",
        field: "voice-zh",
        voices: &[
            kokoro("zf_xiaobei", "Xiaobei", true),
            kokoro("zf_xiaoni", "Xiaoni", true),
            kokoro("zf_xiaoxiao", "Xiaoxiao", true),
            kokoro("zf_xiaoyi", "Xiaoyi", true),
            kokoro("zm_yunjian", "Yunjian", false),
            kokoro("zm_yunxi", "Yunxi", false),
            kokoro("zm_yunxia", "Yunxia", false),
            kokoro("zm_yunyang", "Yunyang", false),
        ],
    },
];

impl Language {
    pub fn find(id: &str) -> Option<&'static Language> {
        LANGUAGES.iter().find(|l| l.id == id)
    }

    /// Ngôn ngữ ghi trong sách, ví dụ `en-GB`, `pt_BR`, `vie`.
    pub fn of_book(code: &str) -> Option<&'static Language> {
        let code = code.to_lowercase().replace('_', "-");
        let first = code.split('-').next().unwrap_or_default();
        Language::find(match first {
            "vi" | "vie" => VIETNAMESE,
            "en" | "eng" if code.ends_with("-gb") => "en-gb",
            "en" | "eng" => "en-us",
            "es" | "spa" => "es",
            "fr" | "fra" | "fre" => "fr",
            "hi" | "hin" => "hi",
            "it" | "ita" => "it",
            "pt" | "por" => "pt",
            "zh" | "zho" | "chi" => "zh",
            _ => return None,
        })
    }

    pub fn name(&self) -> &'static str {
        match self.id {
            VIETNAMESE => tr("Vietnamese", "Tiếng Việt"),
            "en-us" => tr("English (American)", "Tiếng Anh (Mỹ)"),
            "en-gb" => tr("English (British)", "Tiếng Anh (Anh)"),
            "es" => tr("Spanish", "Tiếng Tây Ban Nha"),
            "fr" => tr("French", "Tiếng Pháp"),
            "hi" => tr("Hindi", "Tiếng Hindi"),
            "it" => tr("Italian", "Tiếng Ý"),
            "pt" => tr("Portuguese (Brazil)", "Tiếng Bồ Đào Nha (Brazil)"),
            _ => tr("Chinese (Mandarin)", "Tiếng Trung (Quan thoại)"),
        }
    }

    pub fn component(&self) -> &'static str {
        if self.id == VIETNAMESE { "vieneu" } else { "kokoro" }
    }
}

impl Voice {
    pub fn name(&self) -> &'static str {
        if self.name.is_empty() { self.id } else { self.name }
    }

    /// "Ngọc Linh (nữ, miền Bắc, kể chuyện)".
    pub fn label(&self) -> String {
        let mut about = vec![if self.woman { tr("woman", "nữ") } else { tr("man", "nam") }];
        if let Some((region, style)) = self.kind {
            about.push(match region {
                North => tr("northern accent", "miền Bắc"),
                Center => tr("central accent", "miền Trung"),
                South => tr("southern accent", "miền Nam"),
            });
            about.push(match style {
                Story => tr("storytelling", "kể chuyện"),
                News => tr("news", "tin tức"),
                Natural => tr("everyday speech", "nói tự nhiên"),
            });
        }
        format!("{} ({})", self.name(), about.join(", "))
    }

    /// Hợp để nói chuyện hơn là kể chuyện hay đọc tin.
    pub fn is_talk(&self) -> bool {
        !matches!(self.kind, Some((_, Story | News)))
    }

    /// Mở mô hình; mỗi luồng đọc cần một bản riêng.
    pub fn open(&self, threads: usize) -> Result<Box<dyn Reader>> {
        Ok(if self.kind.is_some() {
            let folder = require("vieneu")?;
            Box::new(Turbo::open(&folder, &folder.join("sea_g2p.bin"), self.id)?)
        } else {
            Box::new(Kokoro::open(&require("kokoro")?, self.id, threads)?)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn book_languages() {
        let of = |code: &str| Language::of_book(code).map(|l| l.id);
        assert_eq!([of("vi-VN"), of("en"), of("en_GB"), of("pt-BR"), of("fre"), of("ja"), of("")], [Some("vi"), Some("en-us"), Some("en-gb"), Some("pt"), Some("fr"), None, None]);
    }

    #[test]
    fn every_kokoro_voice_is_downloaded() {
        let files = crate::components::find("kokoro").unwrap().file_names();
        for voice in LANGUAGES.iter().filter(|l| l.id != VIETNAMESE).flat_map(|l| l.voices) {
            assert!(files.contains(&format!("{}.bin", voice.id).as_str()), "{}", voice.id);
        }
    }
}
