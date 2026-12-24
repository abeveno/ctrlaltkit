//! Thiết lập của cửa sổ cắt, lưu ở `Cut.json` cạnh thiết lập chuyển đổi.

use std::path::PathBuf;

use fc_cut::export::Options;
use fc_cut::merge::MergeOptions;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    pub export: Options,
    pub merge_chapters: bool,
    pub merge_metadata: bool,
    pub volume: f32,
    pub thumbnails: bool,
    pub waveform: bool,
    /// Tự lưu các đoạn cắt vào file `.llc` cạnh video.
    pub autosave: bool,
    /// Đuôi của ảnh chụp khung hình: jpg hoặc png.
    pub picture: String,
}

impl Default for Preferences {
    fn default() -> Self {
        Preferences {
            export: Options::default(),
            merge_chapters: false,
            merge_metadata: true,
            volume: 0.5,
            thumbnails: true,
            waveform: true,
            autosave: true,
            picture: "jpg".into(),
        }
    }
}

fn path() -> Option<PathBuf> {
    Some(fc_model::settings::user_settings_path()?.with_file_name("Cut.json"))
}

impl Preferences {
    pub fn load() -> Preferences {
        let text = path().and_then(|p| std::fs::read_to_string(p).ok());
        let mut preferences: Preferences = text.and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        preferences.volume = preferences.volume.clamp(0.0, 1.0);
        if preferences.picture != "png" {
            preferences.picture = "jpg".into();
        }
        // Kiểu file chọn riêng cho từng video, nên luôn bắt đầu từ "như file gốc".
        preferences.export.container.clear();
        preferences
    }

    pub fn save(&self) -> std::io::Result<()> {
        let Some(path) = path() else { return Ok(()) };
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let temporary = path.with_extension(format!("{}.tmp", std::process::id()));
        std::fs::write(&temporary, serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(&temporary, &path)
    }

    pub fn merge_options(&self) -> MergeOptions {
        MergeOptions { chapters: self.merge_chapters, keep_metadata: self.merge_metadata }
    }
}
