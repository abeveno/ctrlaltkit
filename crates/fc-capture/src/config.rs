//! Thiết lập chụp và quay, lưu ở `Capture.json` cạnh thiết lập chuyển đổi.

use std::path::PathBuf;

use anyhow::{Context, Result};
use fc_model::store::json;
use serde::{Deserialize, Serialize};

use crate::annotate::Style;
use crate::geometry::Rect;
use crate::tr;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Mode {
    ActiveWindow,
    Object,
    Region,
    Freehand,
    FullScreen,
    Scrolling,
    Fixed,
    Repeat,
    Text,
    Clipboard,
    Record,
    ColorPicker,
    Magnifier,
    Ruler,
    Crosshair,
    Focus,
    TogglePanel,
    Command,
}

impl Mode {
    pub const ALL: [Mode; 18] = [
        Mode::ActiveWindow, Mode::Object, Mode::Region, Mode::Freehand, Mode::FullScreen, Mode::Scrolling, Mode::Fixed,
        Mode::Repeat, Mode::Text, Mode::Clipboard, Mode::Record, Mode::ColorPicker, Mode::Magnifier, Mode::Ruler,
        Mode::Crosshair, Mode::Focus, Mode::TogglePanel, Mode::Command,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Mode::ActiveWindow => tr("Active window", "Cửa sổ đang dùng"),
            Mode::Object => tr("Window or object", "Cửa sổ hoặc đối tượng"),
            Mode::Region => tr("Rectangular region", "Vùng chữ nhật"),
            Mode::Freehand => tr("Freehand region", "Vùng vẽ tay"),
            Mode::FullScreen => tr("Full screen", "Toàn màn hình"),
            Mode::Scrolling => tr("Scrolling window", "Cửa sổ cuộn"),
            Mode::Fixed => tr("Fixed-size region", "Vùng cỡ cố định"),
            Mode::Repeat => tr("Repeat last capture", "Lặp lại lần chụp trước"),
            Mode::Text => tr("Capture text (OCR)", "Chụp lấy chữ (OCR)"),
            Mode::Clipboard => tr("Import from clipboard", "Lấy ảnh từ clipboard"),
            Mode::Record => tr("Screen recorder", "Quay màn hình"),
            Mode::ColorPicker => tr("Color picker", "Lấy màu"),
            Mode::Magnifier => tr("Magnifier", "Kính lúp"),
            Mode::Ruler => tr("Ruler", "Thước đo"),
            Mode::Crosshair => tr("Crosshair", "Đường ngắm"),
            Mode::Focus => tr("Focus", "Làm nổi một vùng"),
            Mode::TogglePanel => tr("Show or hide the toolbar", "Hiện hoặc ẩn thanh công cụ"),
            Mode::Command => tr("Command box", "Ô lệnh"),
        }
    }

    /// Tên dùng trên dòng lệnh.
    pub fn key(self) -> &'static str {
        match self {
            Mode::ActiveWindow => "active-window",
            Mode::Object => "object",
            Mode::Region => "region",
            Mode::Freehand => "freehand",
            Mode::FullScreen => "full-screen",
            Mode::Scrolling => "scrolling",
            Mode::Fixed => "fixed",
            Mode::Repeat => "repeat",
            Mode::Text => "text",
            Mode::Clipboard => "clipboard",
            Mode::Record => "record",
            Mode::ColorPicker => "color-picker",
            Mode::Magnifier => "magnifier",
            Mode::Ruler => "ruler",
            Mode::Crosshair => "crosshair",
            Mode::Focus => "focus",
            Mode::TogglePanel => "panel",
            Mode::Command => "command",
        }
    }

    pub fn from_key(key: &str) -> Option<Mode> {
        Mode::ALL.into_iter().find(|m| m.key() == key)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Destination {
    Editor,
    Clipboard,
    File,
    Pin,
    Printer,
    Email,
    Word,
    Excel,
    PowerPoint,
    ExternalEditor,
}

impl Destination {
    pub const ALL: [Destination; 10] = [
        Destination::Editor, Destination::Clipboard, Destination::File, Destination::Pin, Destination::Printer,
        Destination::Email, Destination::Word, Destination::Excel, Destination::PowerPoint, Destination::ExternalEditor,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Destination::Editor => tr("Editor", "Trình chỉnh sửa"),
            Destination::Clipboard => "Clipboard",
            Destination::File => tr("File (automatic name)", "File (tự đặt tên)"),
            Destination::Pin => tr("Pin to screen", "Ghim lên màn hình"),
            Destination::Printer => tr("Printer", "Máy in"),
            Destination::Email => "Email",
            Destination::Word => "Word",
            Destination::Excel => "Excel",
            Destination::PowerPoint => "PowerPoint",
            Destination::ExternalEditor => tr("External editor", "Trình sửa ảnh khác"),
        }
    }
}

/// Phím tắt toàn cục: `modifiers` theo `MOD_*` của Windows (1 Alt, 2 Ctrl, 4 Shift, 8 Win).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hotkey {
    pub modifiers: u32,
    pub key: u32,
}

impl Hotkey {
    pub fn text(self) -> String {
        let mut text = String::new();
        for (bit, name) in [(2, "Ctrl+"), (4, "Shift+"), (1, "Alt+"), (8, "Win+")] {
            if self.modifiers & bit != 0 {
                text.push_str(name);
            }
        }
        let key = match self.key {
            0x2c => "PrtSc".to_owned(),
            0x70..=0x87 => format!("F{}", self.key - 0x6f),
            0x30..=0x39 | 0x41..=0x5a => char::from(self.key as u8).to_string(),
            0x21 => "PgUp".into(),
            0x22 => "PgDn".into(),
            0x23 => "End".into(),
            0x24 => "Home".into(),
            0x2d => "Insert".into(),
            0x13 => "Pause".into(),
            other => format!("0x{other:02X}"),
        };
        text + &key
    }

    /// Chữ hoặc số không kèm Ctrl, Alt, Win: đặt làm phím tắt là không gõ được phím đó ở đâu nữa.
    pub fn blocks_typing(self) -> bool {
        self.modifiers & !4 == 0 && matches!(self.key, 0x30..=0x39 | 0x41..=0x5a)
    }

    /// Các phím cho chọn trong phần cài đặt.
    pub fn keys() -> Vec<u32> {
        [0x2c, 0x13, 0x2d, 0x24, 0x23, 0x21, 0x22].into_iter().chain(0x70..=0x7b).chain(0x30..=0x39).chain(0x41..=0x5a).collect()
    }
}

/// Phím đang bấm hiện trên video.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ShownKeys {
    #[default]
    Off,
    /// Chỉ phím tắt như Ctrl + S và phím chức năng; chữ gõ vào không hiện.
    Shortcuts,
    All,
}

impl ShownKeys {
    pub const ALL: [ShownKeys; 3] = [ShownKeys::Off, ShownKeys::Shortcuts, ShownKeys::All];

    pub fn name(self) -> &'static str {
        match self {
            ShownKeys::Off => tr("None", "Không"),
            ShownKeys::Shortcuts => tr("Shortcuts only", "Chỉ phím tắt"),
            ShownKeys::All => tr("Every key", "Mọi phím"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum RecordArea {
    Region,
    Window,
    Fixed,
    FullScreen,
    /// Khung cỡ cố định chạy theo con trỏ.
    FollowMouse,
    AudioOnly,
}

impl RecordArea {
    pub const ALL: [RecordArea; 6] = [
        RecordArea::Region, RecordArea::Window, RecordArea::Fixed, RecordArea::FullScreen, RecordArea::FollowMouse, RecordArea::AudioOnly,
    ];

    pub fn name(self) -> &'static str {
        match self {
            RecordArea::Region => tr("Rectangular region", "Vùng chữ nhật"),
            RecordArea::Window => tr("Window or object", "Cửa sổ hoặc đối tượng"),
            RecordArea::Fixed => tr("Fixed-size region", "Vùng cỡ cố định"),
            RecordArea::FullScreen => tr("Full screen", "Toàn màn hình"),
            RecordArea::FollowMouse => tr("Follow the mouse pointer", "Chạy theo con trỏ chuột"),
            RecordArea::AudioOnly => tr("Audio only (MP3)", "Chỉ ghi âm (MP3)"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Recorder {
    pub area: RecordArea,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    /// 1 thấp, 2 vừa, 3 cao.
    pub quality: u32,
    pub hardware: bool,
    pub speakers: bool,
    pub microphone: bool,
    /// Mã thiết bị của Windows; rỗng là micro mặc định.
    pub microphone_id: String,
    pub speaker_volume: f32,
    pub microphone_volume: f32,
    pub cursor: bool,
    pub highlight_cursor: bool,
    pub highlight_clicks: bool,
    pub click_sound: bool,
    pub keys: ShownKeys,
    pub webcam: bool,
    pub webcam_name: String,
    /// 0 trên trái, 1 trên phải, 2 dưới trái, 3 dưới phải.
    pub webcam_corner: usize,
    /// Bề rộng ảnh webcam, theo phần trăm khung quay.
    pub webcam_size: u32,
    pub countdown: u32,
    /// Tự dừng sau số giây này; 0 là không.
    pub stop_after: u32,
    pub edit_when_done: bool,
    pub folder: String,
    pub stop_key: Hotkey,
    pub pause_key: Hotkey,
    pub zoom_key: Hotkey,
    pub last_area: Option<Rect>,
}

impl Default for Recorder {
    fn default() -> Self {
        Recorder {
            area: RecordArea::Region,
            width: 1280,
            height: 720,
            fps: 30,
            quality: 2,
            hardware: true,
            speakers: true,
            microphone: false,
            microphone_id: String::new(),
            speaker_volume: 1.0,
            microphone_volume: 1.0,
            cursor: true,
            highlight_cursor: false,
            highlight_clicks: true,
            click_sound: false,
            keys: ShownKeys::Off,
            webcam: false,
            webcam_name: String::new(),
            webcam_corner: 3,
            webcam_size: 20,
            countdown: 3,
            stop_after: 0,
            edit_when_done: true,
            folder: String::new(),
            stop_key: Hotkey { modifiers: 2 | 4, key: 0x79 },
            pause_key: Hotkey { modifiers: 2 | 4, key: 0x78 },
            zoom_key: Hotkey { modifiers: 0, key: 0x74 },
            last_area: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Panel {
    /// Tự trượt lên khi chạm mép trên màn hình, giống FastStone Capture.
    pub auto_hide: bool,
    pub show_delay_ms: u32,
    pub hide_delay_ms: u32,
    /// Góc trên trái; `None` là giữa mép trên.
    pub position: Option<(i32, i32)>,
    pub visible: bool,
    pub locked: bool,
    pub large: bool,
    pub buttons: Vec<Mode>,
    /// Ẩn thanh công cụ trong lúc quay.
    pub hide_while_recording: bool,
}

impl Default for Panel {
    fn default() -> Self {
        Panel {
            auto_hide: true,
            show_delay_ms: 150,
            hide_delay_ms: 700,
            position: None,
            visible: true,
            locked: false,
            large: false,
            buttons: vec![
                Mode::ActiveWindow, Mode::Object, Mode::Region, Mode::Freehand, Mode::FullScreen, Mode::Scrolling,
                Mode::Fixed, Mode::Text, Mode::Repeat, Mode::ColorPicker, Mode::Record,
            ],
            hide_while_recording: true,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Thế hệ phím tắt mặc định mà file này đã nhận. File cũ không ghi gì nên phải đọc ra 0.
    #[serde(default)]
    pub generation: u32,
    pub destination: Destination,
    pub copy_always: bool,
    /// Rỗng là thư mục Ảnh\Screenshots.
    pub folder: String,
    pub template: String,
    pub format: String,
    pub quality: u8,
    pub cursor: bool,
    pub all_screens: bool,
    pub delay: u32,
    /// Chụp lặp lại sau mỗi số giây này; 0 là tắt.
    pub interval: u32,
    pub fixed_width: u32,
    pub fixed_height: u32,
    pub magnifier: bool,
    pub date_stamp: bool,
    pub external_editor: String,
    pub color_format: usize,
    pub hotkeys: Vec<(Mode, Hotkey)>,
    pub panel: Panel,
    pub recorder: Recorder,
    pub last_region: Option<(Mode, Rect)>,
    /// Kiểu nét dùng gần nhất trong trình chỉnh sửa, và kiểu của bút dạ quang.
    pub editor_style: Style,
    pub marker_style: Style,
}

impl Default for Config {
    fn default() -> Self {
        const PRINT: u32 = 0x2c;
        let key = |modifiers| Hotkey { modifiers, key: PRINT };
        Config {
            generation: KEY_GENERATION,
            destination: Destination::Editor,
            copy_always: false,
            folder: String::new(),
            template: "(f) (d:yyyy-MM-dd HH.mm.ss)".into(),
            format: "png".into(),
            quality: 90,
            cursor: false,
            all_screens: false,
            delay: 0,
            interval: 0,
            fixed_width: 800,
            fixed_height: 600,
            magnifier: true,
            date_stamp: false,
            external_editor: if cfg!(windows) { "mspaint.exe" } else if cfg!(target_os = "macos") { "Preview" } else { "xdg-open" }.into(),
            color_format: 0,
            // Giống bố trí quen thuộc của FastStone Capture.
            hotkeys: vec![
                (Mode::FullScreen, key(0)),
                (Mode::ActiveWindow, key(1)),
                (Mode::Object, key(4)),
                (Mode::Region, key(2)),
                (Mode::Scrolling, key(1 | 2)),
                (Mode::Repeat, key(1 | 2 | 4)),
                (Mode::Record, key(2 | 4)),
                (Mode::Command, COMMAND_KEY),
            ],
            panel: Panel::default(),
            recorder: Recorder::default(),
            last_region: None,
            editor_style: Style::default(),
            marker_style: Style { color: [255, 235, 60, 255], width: 18.0, ..Style::default() },
        }
    }
}

/// Tăng khi có phím tắt mặc định mới; `add_new_keys` bổ sung cho thiết lập cũ.
const KEY_GENERATION: u32 = 1;

/// Ctrl+Alt+K, đúng như tên ứng dụng.
const COMMAND_KEY: Hotkey = Hotkey { modifiers: 1 | 2, key: 0x4b };

fn path() -> Option<PathBuf> {
    Some(fc_model::settings::user_settings_path()?.with_file_name("Capture.json"))
}

impl Config {
    pub fn load() -> Config {
        let mut config: Config = path().and_then(|p| json::load(&p).ok()).unwrap_or_default();
        config.add_new_keys();
        config
    }

    /// Bổ sung một lần; người dùng bỏ đi rồi thì thôi. Phím đang dùng cho việc khác thì không giành.
    fn add_new_keys(&mut self) {
        if self.generation < 1 && !self.hotkeys.iter().any(|(mode, key)| *mode == Mode::Command || *key == COMMAND_KEY) {
            self.hotkeys.push((Mode::Command, COMMAND_KEY));
        }
        self.generation = KEY_GENERATION;
    }

    pub fn save(&self) -> Result<()> {
        json::save(&path().context("the settings folder is unknown")?, self)
    }

    /// Đọc, sửa rồi ghi lại, để không đè mất thay đổi của cửa sổ khác. File đang có mà không đọc được thì không ghi gì.
    pub fn update(change: impl FnOnce(&mut Config)) -> Config {
        let changed = path().and_then(|path| {
            json::update(&path, |config: &mut Config| {
                config.add_new_keys();
                change(config);
            })
            .ok()
        });
        changed.unwrap_or_else(Config::load)
    }

    pub fn modified() -> Option<std::time::SystemTime> {
        std::fs::metadata(path()?).ok()?.modified().ok()
    }

    pub fn hotkey(&self, mode: Mode) -> Option<Hotkey> {
        self.hotkeys.iter().find(|(m, _)| *m == mode).map(|(_, key)| *key)
    }

    pub fn picture_folder(&self) -> PathBuf {
        if !self.folder.trim().is_empty() {
            return PathBuf::from(self.folder.trim());
        }
        PathBuf::from(fc_engine::platform::template_context().pictures).join("Screenshots")
    }

    pub fn video_folder(&self) -> PathBuf {
        if !self.recorder.folder.trim().is_empty() {
            return PathBuf::from(self.recorder.folder.trim());
        }
        PathBuf::from(fc_engine::platform::template_context().videos).join("Screen Recordings")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letters_need_a_modifier() {
        let blocks = |modifiers, key| Hotkey { modifiers, key }.blocks_typing();
        assert!(blocks(0, 0x41) && blocks(4, 0x35));
        assert!(!blocks(2, 0x41) && !blocks(0, 0x2c) && !blocks(4, 0x70) && !blocks(8 | 4, 0x53));
    }

    #[test]
    fn partial_and_unknown_files_still_load() {
        let config: Config = serde_json::from_str(r#"{"format":"jpg","panel":{"auto_hide":false},"future":1}"#).unwrap();
        assert_eq!(config.format, "jpg");
        assert!(!config.panel.auto_hide && config.panel.visible);
        let text = serde_json::to_string(&Config::default()).unwrap();
        assert_eq!(serde_json::from_str::<Config>(&text).unwrap(), Config::default());
    }

    #[test]
    fn unknown_parts_do_not_lose_the_rest() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("Capture.json");
        let text = r#"{"folder":"D:\\Ảnh","destination":"Hologram","hotkeys":[["Region",{"modifiers":2,"key":65}],["Teleport",{"modifiers":2,"key":66}]],
            "editor_style":{"color":[1,2],"width":7.0},"recorder":{"fps":60,"area":"Moon"}}"#;
        std::fs::write(&path, text).unwrap();
        let config: Config = json::update(&path, |c: &mut Config| c.quality = 50).unwrap();
        assert_eq!((config.folder.as_str(), config.quality, config.hotkeys.len(), config.recorder.fps, config.editor_style.width), ("D:\\Ảnh", 50, 1, 60, 7.0));
        assert_eq!(config.destination, Destination::Editor);
        assert_eq!(std::fs::read_to_string(folder.path().join("Capture.json.bad")).unwrap(), text);
    }

    #[test]
    fn older_settings_get_the_command_key_once() {
        let mut old: Config = serde_json::from_str(r#"{"hotkeys":[]}"#).unwrap();
        assert_eq!(old.generation, 0);
        old.add_new_keys();
        assert_eq!(old.hotkey(Mode::Command).unwrap().text(), "Ctrl+Alt+K");
        old.hotkeys.clear();
        old.add_new_keys();
        assert!(old.hotkeys.is_empty());
        let mut taken: Config = serde_json::from_str(r#"{"hotkeys":[["Region",{"modifiers":3,"key":75}]]}"#).unwrap();
        taken.add_new_keys();
        assert_eq!(taken.hotkeys.len(), 1);
    }

    #[test]
    fn names() {
        assert_eq!(Hotkey { modifiers: 6, key: 0x79 }.text(), "Ctrl+Shift+F10");
        for mode in Mode::ALL {
            assert_eq!(Mode::from_key(mode.key()), Some(mode));
        }
    }
}
