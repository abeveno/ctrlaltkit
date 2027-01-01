//! Thiết lập bàn phím và giữ máy thức, lưu ở `Keys.json` cạnh thiết lập chung.

use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use fc_model::lang::tr;
use fc_typing::{Method, Typing};
use serde::{Deserialize, Serialize};

use crate::keys;

/// Phím bổ trợ (theo `MOD_*` của Windows: 1 Alt, 2 Ctrl, 4 Shift, 8 Win) và một phím chính.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Combo {
    pub modifiers: u32,
    pub key: u32,
}

impl Combo {
    pub fn key(key: u32) -> Combo {
        Combo { modifiers: 0, key }
    }

    pub fn text(self) -> String {
        let mut text = String::new();
        for (bit, name) in keys::MODIFIERS {
            if self.modifiers & bit != 0 {
                text = text + name + " + ";
            }
        }
        text + &keys::name(self.key)
    }
}

/// Điều xảy ra thay cho phím gốc.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Target {
    /// Phím bị tắt.
    Nothing,
    Keys(Combo),
    Text(String),
    /// Chương trình, file, thư mục hoặc địa chỉ web.
    Open { path: String, arguments: String },
    /// Một việc của Ctrl-Alt-Kit, viết bằng tham số dòng lệnh.
    App(String),
}

fn yes() -> bool {
    true
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Remap {
    pub from: u32,
    pub to: Target,
    #[serde(default = "yes")]
    pub enabled: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Shortcut {
    pub from: Combo,
    pub to: Target,
    /// Chỉ có tác dụng trong chương trình này, ví dụ "chrome.exe". Rỗng là mọi nơi.
    #[serde(default)]
    pub app: String,
    #[serde(default = "yes")]
    pub enabled: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Mode {
    #[default]
    Off,
    Always,
    /// Tới một thời điểm.
    Until,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Awake {
    pub mode: Mode,
    /// Giây tính từ 1970.
    pub until: u64,
    /// Màn hình cũng không tắt.
    pub screen: bool,
}

impl Default for Awake {
    fn default() -> Awake {
        Awake { mode: Mode::Off, until: 0, screen: true }
    }
}

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

impl Awake {
    pub fn is_on(&self) -> bool {
        match self.mode {
            Mode::Off => false,
            Mode::Always => true,
            Mode::Until => self.until > now(),
        }
    }

    pub fn stay_for(&mut self, minutes: u64) {
        self.mode = Mode::Until;
        self.until = now() + minutes * 60;
    }

    /// Thời gian còn lại, làm tròn lên phút.
    pub fn minutes_left(&self) -> Option<u64> {
        (self.mode == Mode::Until && self.is_on()).then(|| (self.until - now()).div_ceil(60))
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Công tắc chung cho phím và phím tắt.
    pub enabled: bool,
    pub keys: Vec<Remap>,
    pub shortcuts: Vec<Shortcut>,
    pub awake: Awake,
    pub typing: Typing,
}

impl Default for Config {
    fn default() -> Config {
        Config { enabled: true, keys: Vec::new(), shortcuts: Vec::new(), awake: Awake::default(), typing: Typing::default() }
    }
}

fn path() -> Option<PathBuf> {
    Some(fc_model::settings::user_settings_path()?.with_file_name("Keys.json"))
}

/// Nơi ghi những chữ bộ gõ đã học của một ngôn ngữ. Chỉ nằm trên máy này.
pub fn learned_path(method: Method) -> Option<PathBuf> {
    let name = match method {
        Method::Romaji => "Typing-japanese.txt",
        Method::Pinyin => "Typing-pinyin.txt",
        Method::Zhuyin => "Typing-zhuyin.txt",
        _ => return None,
    };
    Some(path()?.with_file_name(name))
}

impl Config {
    pub fn load() -> Config {
        path().and_then(|p| std::fs::read_to_string(p).ok()).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
    }

    /// Lần ghi gần nhất, để biết cửa sổ khác vừa đổi gì.
    pub fn modified() -> Option<SystemTime> {
        std::fs::metadata(path()?).and_then(|m| m.modified()).ok()
    }

    pub fn save(&self) -> Result<()> {
        let path = path().context("the settings folder is unknown")?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let temporary = path.with_extension(format!("{}.tmp", std::process::id()));
        std::fs::write(&temporary, serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(&temporary, &path).with_context(|| format!("cannot write {}", path.display()))
    }

    /// Đọc, sửa rồi ghi lại, để không đè mất thay đổi của cửa sổ khác.
    pub fn update(change: impl FnOnce(&mut Config)) -> Result<Config> {
        let mut config = Config::load();
        change(&mut config);
        config.save()?;
        Ok(config)
    }

    /// Có phím nào đang được đổi không.
    pub fn changes_keys(&self) -> bool {
        self.enabled && (self.keys.iter().any(|k| k.enabled) || self.shortcuts.iter().any(|s| s.enabled))
    }

    /// Có việc gì cần nghe bàn phím không.
    pub fn watches_keys(&self) -> bool {
        self.changes_keys() || self.typing.enabled
    }

    /// Chương trình nền có việc để làm.
    pub fn is_needed(&self) -> bool {
        self.watches_keys() || self.awake.is_on()
    }

    /// Các phím không còn cách nào gõ ra, vì đã thành phím khác mà không phím nào thành nó.
    pub fn lost_keys(&self) -> Vec<u32> {
        let active = || self.keys.iter().filter(|k| k.enabled);
        let made = |key: u32| active().any(|k| k.to == Target::Keys(Combo::key(key)));
        active().map(|k| k.from).filter(|key| !made(*key)).collect()
    }
}

/// Lý do một thay đổi phím không dùng được.
pub fn problem(from: Combo, to: &Target, is_shortcut: bool) -> Option<&'static str> {
    if from.key == 0 {
        return Some(tr("Choose the key to change.", "Hãy chọn phím muốn đổi."));
    }
    if is_shortcut {
        if keys::is_modifier(from.key) {
            return Some(tr("A shortcut needs one more key besides Ctrl, Alt, Shift and Win.", "Phím tắt cần thêm một phím ngoài Ctrl, Alt, Shift và Win."));
        }
        if from.modifiers & !4 == 0 && (from.modifiers == 0 || keys::types_text(from.key)) {
            return Some(tr("Add Ctrl, Alt or Win to the shortcut.", "Hãy thêm Ctrl, Alt hoặc Win vào phím tắt."));
        }
        // Windows giữ hai tổ hợp này, không chương trình nào nhận được.
        if from == (Combo { modifiers: 8, key: 0x4c }) || from == (Combo { modifiers: 3, key: 0x2e }) {
            return Some(tr("Windows keeps this shortcut for itself.", "Windows giữ riêng phím tắt này."));
        }
    }
    match to {
        Target::Keys(combo) if combo.key == 0 => Some(tr("Choose the new key.", "Hãy chọn phím mới.")),
        Target::Keys(combo) if *combo == from => Some(tr("Both keys are the same.", "Hai phím giống nhau.")),
        Target::Text(text) if text.is_empty() => Some(tr("Type the text to insert.", "Hãy gõ đoạn chữ cần chèn.")),
        Target::Open { path, .. } if path.trim().is_empty() => Some(tr("Choose what to open.", "Hãy chọn thứ cần mở.")),
        Target::App(action) if action.is_empty() => Some(tr("Choose a feature.", "Hãy chọn tính năng.")),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn older_and_newer_files_still_load() {
        let config: Config = serde_json::from_str(r#"{"keys":[{"from":33,"to":{"Keys":{"modifiers":0,"key":36}}}],"future":1}"#).unwrap();
        assert!(config.enabled && config.keys[0].enabled && config.changes_keys() && config.awake.screen);
        assert!(!Config::default().is_needed());
        let text = serde_json::to_string(&config).unwrap();
        assert_eq!(serde_json::from_str::<Config>(&text).unwrap(), config);
    }

    #[test]
    fn awake_ends() {
        let mut awake = Awake::default();
        assert!(!awake.is_on());
        awake.stay_for(30);
        assert!(awake.is_on() && awake.minutes_left() == Some(30));
        awake.until = now() - 1;
        assert!(!awake.is_on() && awake.minutes_left().is_none());
    }

    #[test]
    fn lost_keys_are_found() {
        let remap = |from, to| Remap { from, to: Target::Keys(Combo::key(to)), enabled: true };
        // Home và Page Up đổi chỗ cho nhau: không mất phím nào.
        let mut config = Config { keys: vec![remap(0x21, 0x24), remap(0x24, 0x21)], ..Config::default() };
        assert!(config.lost_keys().is_empty());
        config.keys.push(remap(0x14, 0xa2));
        assert_eq!(config.lost_keys(), [0x14]);
    }

    #[test]
    fn useless_changes_are_refused() {
        let keys = |modifiers, key| Target::Keys(Combo { modifiers, key });
        let combo = |modifiers, key| Combo { modifiers, key };
        assert!(problem(combo(0, 0x14), &keys(0, 0xa2), false).is_none());
        assert!(problem(combo(0, 0x14), &keys(0, 0x14), false).is_some());
        assert!(problem(combo(6, 0x30), &Target::Text("a".into()), true).is_none());
        for (from, to) in [(combo(0, 0x41), keys(2, 0x43)), (combo(4, 0x41), keys(2, 0x43)), (combo(2, 0xa4), keys(0, 0x43)), (combo(8, 0x4c), Target::Nothing), (combo(2, 0x41), Target::Text(String::new()))] {
            assert!(problem(from, &to, true).is_some(), "{from:?}");
        }
        assert!(problem(combo(4, 0x70), &Target::Nothing, true).is_none());
    }
}
