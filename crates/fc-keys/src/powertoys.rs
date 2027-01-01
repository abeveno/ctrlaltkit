//! Lấy thiết lập của PowerToys (Keyboard Manager, Awake) sang. Chỉ đọc, không sửa gì bên đó.

use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::config::{Combo, Config, Mode, Remap, Shortcut, Target};
use crate::keys;

/// Mã riêng của PowerToys: phím bị tắt, và "phím Win nào cũng được".
const DISABLED: u32 = 0x100;
const EITHER_WIN: u32 = 0x104;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Found {
    pub keys: Vec<Remap>,
    pub shortcuts: Vec<Shortcut>,
    /// Phím tắt hai nhịp và các kiểu chưa có ở đây.
    pub skipped: usize,
    /// Đang giữ máy thức vô thời hạn, kèm có giữ màn hình sáng không.
    pub awake: Option<bool>,
}

fn folder() -> Option<PathBuf> {
    Some(Path::new(&std::env::var_os("LOCALAPPDATA")?).join("Microsoft").join("PowerToys"))
}

fn read(path: &Path) -> Option<Value> {
    serde_json::from_str(std::fs::read_to_string(path).ok()?.trim_start_matches('\u{feff}')).ok()
}

/// "162;160;48" thành Ctrl + Shift + 0. Không hiểu thì trả về `None`.
fn combo(text: &str) -> Option<Combo> {
    let mut combo = Combo::default();
    for part in text.split(';').filter(|p| !p.trim().is_empty()) {
        match part.trim().parse::<u32>().ok()? {
            0 => {}
            EITHER_WIN => combo.modifiers |= 8,
            key if keys::is_modifier(key) => combo.modifiers |= keys::modifier(key),
            key if combo.key == 0 && key < 0x100 => combo.key = key,
            _ => return None,
        }
    }
    (combo.key != 0).then_some(combo)
}

fn one_key(text: &str) -> Option<u32> {
    let key = text.trim().parse::<u32>().ok()?;
    Some(match key {
        EITHER_WIN => keys::WIN[0],
        0x10 => keys::SHIFT[0],
        0x11 => keys::CTRL[0],
        0x12 => keys::ALT[0],
        1..=0xfe => key,
        _ => return None,
    })
}

fn string<'a>(item: &'a Value, name: &str) -> &'a str {
    item[name].as_str().unwrap_or_default()
}

fn keys_target(text: &str) -> Option<Target> {
    if text.trim().parse() == Ok(DISABLED) {
        return Some(Target::Nothing);
    }
    one_key(text).map(Combo::key).or_else(|| combo(text)).map(Target::Keys)
}

fn target(item: &Value, is_text: bool) -> Option<Target> {
    match item["operationType"].as_u64().unwrap_or(0) {
        1 => Some(Target::Open { path: string(item, "runProgramFilePath").to_owned(), arguments: string(item, "runProgramArgs").to_owned() }),
        2 => Some(Target::Open { path: string(item, "openUri").to_owned(), arguments: String::new() }),
        _ if is_text => Some(Target::Text(string(item, "unicodeText").to_owned()).clone()),
        _ => keys_target(string(item, "newRemapKeys")),
    }
}

/// Đọc nội dung `default.json` của Keyboard Manager.
pub fn parse(data: &Value) -> Found {
    let mut found = Found::default();
    let list = |section: &str, part: &str| data[section][part].as_array().cloned().unwrap_or_default();
    for (section, is_text) in [("remapKeys", false), ("remapKeysToText", true)] {
        for item in list(section, "inProcess") {
            // "Chỉ khi bấm một mình" chưa có ở đây.
            let to = target(&item, is_text).filter(|_| string(&item, "condition") != "alone");
            let from = string(&item, "originalKeys").trim().parse::<u32>().ok();
            // Ctrl, Alt, Shift, Win không phân biệt bên thì thành hai dòng.
            let from: Vec<u32> = match from {
                Some(EITHER_WIN) => keys::WIN.to_vec(),
                Some(key @ 0x10..=0x12) => keys::sides(keys::modifier(key)).to_vec(),
                Some(key @ 1..=0xfe) => vec![key],
                _ => Vec::new(),
            };
            match to {
                Some(to) if !from.is_empty() => found.keys.extend(from.into_iter().map(|from| Remap { from, to: to.clone(), enabled: true })),
                _ => found.skipped += 1,
            }
        }
    }
    for (section, is_text) in [("remapShortcuts", false), ("remapShortcutsToText", true)] {
        for part in ["global", "appSpecific"] {
            for item in list(section, part) {
                match combo(string(&item, "originalKeys")).filter(|c| c.modifiers != 0).zip(target(&item, is_text)) {
                    Some((from, to)) => found.shortcuts.push(Shortcut { from, to, app: string(&item, "targetApp").to_owned(), enabled: true }),
                    None => found.skipped += 1,
                }
            }
        }
    }
    found
}

/// Thiết lập PowerToys trên máy này; `None` nếu không có gì để lấy.
pub fn find() -> Option<Found> {
    let folder = folder()?;
    let settings = read(&folder.join("settings.json")).unwrap_or_default();
    let is_on = |name: &str| settings["enabled"][name].as_bool().unwrap_or(false);
    let keyboard = folder.join("Keyboard Manager");
    let active = read(&keyboard.join("settings.json"));
    let name = active.as_ref().and_then(|s| s["properties"]["activeConfiguration"]["value"].as_str()).unwrap_or("default");
    let mut found = read(&keyboard.join(format!("{name}.json"))).map(|d| parse(&d)).unwrap_or_default();
    if is_on("Awake") {
        let awake = read(&folder.join("Awake").join("settings.json")).unwrap_or_default();
        // 1 là "giữ vô thời hạn"; các kiểu có hạn thì đã qua lúc đặt rồi.
        if awake["properties"]["mode"].as_u64() == Some(1) {
            found.awake = Some(awake["properties"]["keepDisplayOn"].as_bool().unwrap_or(false));
        }
    }
    (!found.keys.is_empty() || !found.shortcuts.is_empty() || found.awake.is_some()).then_some(found)
}

/// Keyboard Manager của PowerToys đang chạy: hai chương trình cùng đổi phím thì không biết cái nào thắng.
#[cfg(windows)]
pub fn is_changing_keys() -> bool {
    running(&["PowerToys.KeyboardManagerEngine.exe"]).is_some()
}

/// Bộ gõ khác đang chạy cùng lúc: mỗi chữ sẽ bị sửa hai lần.
#[cfg(windows)]
pub fn other_typing_tool() -> Option<String> {
    running(&["UniKeyNT.exe", "UniKey.exe", "EVKey64.exe", "EVKey32.exe", "EVKey.exe", "OpenKey64.exe", "OpenKey32.exe", "OpenKey.exe", "GoTiengViet.exe", "VietKey.exe", "WinVNKey.exe"])
}

/// Chương trình đầu tiên trong danh sách đang chạy.
#[cfg(windows)]
fn running(names: &[&str]) -> Option<String> {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS};
    unsafe {
        let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return None };
        let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut more = Process32FirstW(snapshot, &mut entry).is_ok();
        let mut found = None;
        while more && found.is_none() {
            let length = entry.szExeFile.iter().position(|c| *c == 0).unwrap_or(entry.szExeFile.len());
            found = Some(String::from_utf16_lossy(&entry.szExeFile[..length])).filter(|name| names.iter().any(|n| n.eq_ignore_ascii_case(name)));
            more = Process32NextW(snapshot, &mut entry).is_ok();
        }
        let _ = CloseHandle(snapshot);
        found
    }
}

impl Found {
    /// Có phím nào chưa nằm trong thiết lập này không.
    pub fn has_new_keys(&self, config: &Config) -> bool {
        self.keys.iter().any(|k| !config.keys.iter().any(|o| o.from == k.from)) || self.shortcuts.iter().any(|s| !config.shortcuts.iter().any(|o| o.from == s.from && o.app == s.app))
    }

    /// Thêm vào thiết lập; phím đã có ở đây thì giữ nguyên.
    pub fn add_keys(&self, config: &mut Config) {
        for key in &self.keys {
            if !config.keys.iter().any(|k| k.from == key.from) {
                config.keys.push(key.clone());
            }
        }
        for shortcut in &self.shortcuts {
            if !config.shortcuts.iter().any(|s| s.from == shortcut.from && s.app == shortcut.app) {
                config.shortcuts.push(shortcut.clone());
            }
        }
        config.enabled = true;
    }

    pub fn add_awake(&self, config: &mut Config) {
        if let Some(screen) = self.awake {
            config.awake.mode = Mode::Always;
            config.awake.screen = screen;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keyboard_manager_settings_are_read() {
        let data = serde_json::json!({
            "remapKeys": {"inProcess": [
                {"originalKeys": "33", "newRemapKeys": "36"}, {"originalKeys": "164", "newRemapKeys": "91"}, {"originalKeys": "20", "newRemapKeys": "256"},
                {"originalKeys": "119", "newRemapKeys": "162;67"}, {"originalKeys": "260", "newRemapKeys": "17"}, {"originalKeys": "9", "newRemapKeys": "8", "condition": "alone"}]},
            "remapKeysToText": {"inProcess": [{"originalKeys": "120", "unicodeText": "chào\nbạn"}]},
            "remapShortcuts": {
                "global": [{"originalKeys": "260;65", "newRemapKeys": "17;66", "operationType": 0}, {"originalKeys": "17;75;67", "newRemapKeys": "65"},
                    {"originalKeys": "162;18;84", "operationType": 1, "runProgramFilePath": "C:\\a.exe", "runProgramArgs": "-x", "unicodeText": "*Unsupported*"}],
                "appSpecific": [{"originalKeys": "162;74", "newRemapKeys": "40", "targetApp": "chrome.exe"}]},
            "remapShortcutsToText": {"global": [{"originalKeys": "162;160;48", "exactMatch": false, "unicodeText": "a\\nb"}], "appSpecific": []}
        });
        let found = parse(&data);
        let keys: Vec<(u32, Target)> = found.keys.iter().map(|k| (k.from, k.to.clone())).collect();
        let to = |modifiers, key| Target::Keys(Combo { modifiers, key });
        assert_eq!(
            keys,
            [(33, to(0, 36)), (164, to(0, 91)), (20, Target::Nothing), (119, to(2, 67)), (0x5b, to(0, 0xa2)), (0x5c, to(0, 0xa2)), (120, Target::Text("chào\nbạn".into()))]
        );
        let shortcuts: Vec<(String, Target, &str)> = found.shortcuts.iter().map(|s| (s.from.text(), s.to.clone(), s.app.as_str())).collect();
        assert_eq!(
            shortcuts,
            [
                ("Win + A".to_owned(), to(2, 66), ""),
                ("Ctrl + Alt + T".to_owned(), Target::Open { path: "C:\\a.exe".into(), arguments: "-x".into() }, ""),
                ("Ctrl + J".to_owned(), to(0, 40), "chrome.exe"),
                // Giữ đúng từng chữ như PowerToys đang gõ ra.
                ("Ctrl + Shift + 0".to_owned(), Target::Text("a\\nb".into()), ""),
            ]
        );
        assert_eq!(found.skipped, 2);

        let mut config = Config::default();
        assert!(found.has_new_keys(&config));
        config.keys.push(Remap { from: 33, to: Target::Nothing, enabled: true });
        found.add_keys(&mut config);
        found.add_keys(&mut config);
        assert_eq!((config.keys.len(), config.shortcuts.len()), (7, 4));
        assert_eq!(config.keys[0].to, Target::Nothing);
        assert!(!found.has_new_keys(&config));
        assert_eq!(parse(&Value::Null), Found::default());
    }
}
