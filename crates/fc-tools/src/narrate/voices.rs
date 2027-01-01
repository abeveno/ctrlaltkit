//! Danh sách ngôn ngữ và giọng đọc.

use anyhow::Result;
use fc_capture::tr;
use fc_model::lang;

use super::Reader;
use super::kokoro::Kokoro;
use super::supertonic::Supertonic;
use super::turbo::Turbo;
use crate::components::{self, State, require};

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
    engine: Engine,
}

#[derive(Clone, Copy)]
enum Engine {
    Vieneu(Region, Style),
    Kokoro,
    /// Kèm mã của tiếng cần đọc: giọng nào cũng đọc được mọi tiếng.
    Supertonic(&'static str),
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
    Voice { id, name: "", woman, engine: Engine::Vieneu(region, style) }
}

const fn kokoro(id: &'static str, name: &'static str, woman: bool) -> Voice {
    Voice { id, name, woman, engine: Engine::Kokoro }
}

/// Mười giọng của Supertonic trong một thứ tiếng.
const fn supertonic(language: &'static str) -> [Voice; 10] {
    const fn voice(id: &'static str, name: &'static str, woman: bool, language: &'static str) -> Voice {
        Voice { id, name, woman, engine: Engine::Supertonic(language) }
    }
    [
        voice("F1", "1", true, language),
        voice("F2", "2", true, language),
        voice("F3", "3", true, language),
        voice("F4", "4", true, language),
        voice("F5", "5", true, language),
        voice("M1", "6", false, language),
        voice("M2", "7", false, language),
        voice("M3", "8", false, language),
        voice("M4", "9", false, language),
        voice("M5", "10", false, language),
    ]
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
    Language { id: "id", field: "voice-id", voices: &supertonic("id") },
    Language { id: "ko", field: "voice-ko", voices: &supertonic("ko") },
    Language { id: "ja", field: "voice-ja", voices: &supertonic("ja") },
    Language { id: "pt-br", field: "voice-pt-br", voices: &supertonic("pt") },
    Language { id: "en", field: "voice-en", voices: &supertonic("en") },
];

impl Language {
    pub fn find(id: &str) -> Option<&'static Language> {
        LANGUAGES.iter().find(|l| l.id == id)
    }

    /// Các tiếng đáng đưa ra chọn: có giọng hợp với người dùng giao diện đang chọn, hoặc giọng đã tải.
    /// Tiếng của người dùng đứng đầu, rồi tới tiếng Anh.
    pub fn offered() -> Vec<&'static Language> {
        let useful = |id: &str| components::find(id).is_some_and(|c| c.fits() || components::state(c) != State::Missing);
        let engines = [("vieneu", useful("vieneu")), ("kokoro", useful("kokoro")), ("supertonic", useful("supertonic"))];
        let mut list: Vec<_> = LANGUAGES.iter().filter(|l| engines.contains(&(l.component(), true))).collect();
        let own = lang::current().spoken();
        // Hai bộ giọng cùng đọc một tiếng thì bộ đã tải đứng trước.
        let ready = |l: &Language| components::find(l.component()).is_some_and(|c| components::state(c) == State::Ready);
        list.sort_by_key(|l| (if l.code() == own { 0 } else if l.code() == "en" { 1 } else { 2 }, !ready(l)));
        list
    }

    /// Danh sách để chọn. Hai bộ giọng cùng đọc một tiếng thì ghi thêm tên bộ giọng.
    pub fn choices() -> Vec<(&'static str, String)> {
        let list = Language::offered();
        let twice = |l: &Language| list.iter().filter(|o| o.name() == l.name()).count() > 1;
        list.iter().map(|l| (l.id, if twice(l) { format!("{} · {}", l.name(), l.engine()) } else { l.name().to_owned() })).collect()
    }

    /// Mã của tiếng nói, không kể vùng.
    pub fn code(&self) -> &'static str {
        self.id.split('-').next().unwrap_or_default()
    }

    /// Ngôn ngữ ghi trong sách, ví dụ `en-GB`, `pt_BR`, `vie`.
    pub fn of_book(code: &str) -> Option<&'static Language> {
        let code = code.to_lowercase().replace('_', "-");
        let first = code.split('-').next().unwrap_or_default();
        let list = Language::offered();
        if matches!(first, "en" | "eng") && code.ends_with("-gb") {
            if let Some(british) = list.iter().find(|l| l.id == "en-gb") {
                return Some(british);
            }
        }
        let wanted = match first {
            "vi" | "vie" => VIETNAMESE,
            "en" | "eng" => "en",
            "es" | "spa" => "es",
            "fr" | "fra" | "fre" => "fr",
            "hi" | "hin" => "hi",
            "it" | "ita" => "it",
            "pt" | "por" => "pt",
            "zh" | "zho" | "chi" => "zh",
            "id" | "ind" => "id",
            "ko" | "kor" => "ko",
            "ja" | "jpn" => "ja",
            _ => return None,
        };
        list.into_iter().find(|l| l.code() == wanted)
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
            "en" => tr("English", "Tiếng Anh"),
            "id" => tr("Indonesian", "Tiếng Indonesia"),
            "ko" => tr("Korean", "Tiếng Hàn"),
            "ja" => tr("Japanese", "Tiếng Nhật"),
            "pt" | "pt-br" => tr("Portuguese (Brazil)", "Tiếng Bồ Đào Nha (Brazil)"),
            _ => tr("Chinese (Mandarin)", "Tiếng Trung (Quan thoại)"),
        }
    }

    pub fn component(&self) -> &'static str {
        match self.voices[0].engine {
            Engine::Vieneu(..) => "vieneu",
            Engine::Kokoro => "kokoro",
            Engine::Supertonic(_) => "supertonic",
        }
    }

    /// Tên mô hình.
    pub fn engine(&self) -> &'static str {
        match self.voices[0].engine {
            Engine::Vieneu(..) => "VieNeu-TTS",
            Engine::Kokoro => "Kokoro",
            Engine::Supertonic(_) => "Supertonic",
        }
    }
}

impl Voice {
    pub fn name(&self) -> &'static str {
        if self.name.is_empty() { self.id } else { self.name }
    }

    /// "Ngọc Linh (nữ, miền Bắc, kể chuyện)"; giọng không có tên thì là "Giọng 1 (nữ)".
    pub fn label(&self) -> String {
        let mut about = vec![if self.woman { tr("woman", "nữ") } else { tr("man", "nam") }];
        if let Engine::Vieneu(region, style) = self.engine {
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
        let number = if matches!(self.engine, Engine::Supertonic(_)) { format!("{} ", tr("Voice", "Giọng đọc")) } else { String::new() };
        format!("{number}{} ({})", self.name(), about.join(", "))
    }

    /// Hợp để nói chuyện hơn là kể chuyện hay đọc tin.
    pub fn is_talk(&self) -> bool {
        !matches!(self.engine, Engine::Vieneu(_, Story | News))
    }

    /// Mở mô hình; mỗi luồng đọc cần một bản riêng.
    pub fn open(&self, threads: usize) -> Result<Box<dyn Reader>> {
        Ok(match self.engine {
            Engine::Vieneu(..) => {
                let folder = require("vieneu")?;
                Box::new(Turbo::open(&folder, &folder.join("sea_g2p.bin"), self.id)?)
            }
            Engine::Kokoro => Box::new(Kokoro::open(&require("kokoro")?, self.id, threads)?),
            Engine::Supertonic(language) => Box::new(Supertonic::open(&require("supertonic")?, self.id, language, threads)?),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn book_languages() {
        let of = |code: &str| Language::of_book(code).map(|l| l.id);
        assert_eq!([of("en"), of("en_GB"), of("fre"), of("zho"), of("")], [Some("en-us"), Some("en-gb"), Some("fr"), Some("zh"), None]);
    }

    #[test]
    fn every_voice_is_downloaded() {
        for language in LANGUAGES.iter().filter(|l| l.id != VIETNAMESE) {
            let files = crate::components::find(language.component()).unwrap().file_names();
            for voice in language.voices {
                assert!(files.iter().any(|f| f.split('.').next() == Some(voice.id)), "{}", voice.id);
            }
        }
    }
}
