use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use anyhow::{Context, Result, bail};

use crate::formats::OutputType;
use crate::preset::{PostAction, Preset, keys};

/// Phiên bản định dạng XML, giống bản .NET 2.2.
pub const SERIALIZATION_VERSION: u32 = 4;

const DEFAULT_XML: &str = include_str!("../../../assets/Settings.default.xml");

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HardwareAcceleration {
    #[default]
    Off,
    Cuda,
    Amf,
}

impl HardwareAcceleration {
    pub const ALL: &'static [HardwareAcceleration] =
        &[HardwareAcceleration::Off, HardwareAcceleration::Cuda, HardwareAcceleration::Amf];

    pub fn name(self) -> &'static str {
        match self {
            HardwareAcceleration::Off => "Off",
            HardwareAcceleration::Cuda => "CUDA",
            HardwareAcceleration::Amf => "AMF",
        }
    }

    fn from_name(name: &str) -> Self {
        Self::ALL.iter().copied().find(|m| m.name() == name).unwrap_or_default()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    /// Mã ngôn ngữ; rỗng nghĩa là theo Windows.
    pub language: String,
    pub exit_when_finished: bool,
    pub exit_delay: f32,
    /// Số tiến trình ffmpeg chạy song song; `0` là tự động.
    pub max_simultaneous: u32,
    pub copy_to_clipboard: bool,
    pub hardware_acceleration: HardwareAcceleration,
    /// Chỉ giữ lại để không làm mất giá trị khi đọc/ghi file của bản .NET.
    pub check_upgrade: bool,
    pub presets: Vec<Preset>,
}

impl Settings {
    /// Preset mặc định của bản gốc, trừ đĩa CD âm thanh (cda) và GIMP (xcf) vì chưa đọc được.
    pub fn defaults() -> Settings {
        let mut settings = Settings::parse(DEFAULT_XML).expect("preset mặc định hợp lệ");
        settings.drop_unsupported();
        settings
    }

    fn drop_unsupported(&mut self) {
        for preset in &mut self.presets {
            preset.input_types.retain(|t| t != "cda" && t != "xcf");
        }
        self.presets.retain(|p| !p.input_types.is_empty());
    }

    pub fn find(&self, full_name: &str) -> Option<&Preset> {
        self.presets.iter().find(|p| p.full_name() == full_name)
    }

    pub fn parse(xml: &str) -> Result<Settings> {
        let document = roxmltree::Document::parse(xml.trim_start_matches('\u{feff}'))?;
        let root = document.root_element();
        if root.tag_name().name() != "Settings" {
            bail!("not a Ctrl-Alt-Kit settings file");
        }
        let version: u32 =
            root.attribute("SerializationVersion").and_then(|v| v.parse().ok()).unwrap_or(0);

        let text = |name: &str| {
            root.children().find(|n| n.has_tag_name(name)).and_then(|n| n.text()).map(str::trim)
        };
        let flag = |name: &str, default: bool| {
            text(name).map_or(default, |v| v.eq_ignore_ascii_case("true"))
        };

        Ok(Settings {
            language: text("ApplicationLanguageName").unwrap_or_default().to_owned(),
            exit_when_finished: flag("ExitApplicationWhenConversionsFinished", false),
            exit_delay: text("DurationBetweenEndOfConversionsAndApplicationExit")
                .and_then(|v| v.parse::<f32>().ok())
                .unwrap_or(3.0)
                .clamp(0.0, 10.0),
            max_simultaneous: text("MaximumNumberOfSimultaneousConversions")
                .and_then(|v| v.parse::<i32>().ok())
                .map_or(0, |v| v.max(0) as u32),
            copy_to_clipboard: flag("CopyFilesInClipboardAfterConversion", false),
            hardware_acceleration: HardwareAcceleration::from_name(
                text("HardwareAccelerationMode").unwrap_or("Off"),
            ),
            check_upgrade: flag("CheckUpgradeAtStartup", true),
            presets: root
                .children()
                .filter(|n| n.has_tag_name("ConversionPreset"))
                .filter_map(|n| parse_preset(n, version))
                .collect(),
        })
    }

    pub fn to_xml(&self) -> String {
        let mut xml = String::with_capacity(64 * 1024);
        xml.push_str("<?xml version=\"1.0\" encoding=\"utf-8\"?>\n");
        xml.push_str(&format!("<Settings SerializationVersion=\"{SERIALIZATION_VERSION}\">\n"));
        let mut element = |name: &str, value: &str| {
            xml.push_str(&format!("  <{name}>{}</{name}>\n", escape(value)));
        };
        element("ApplicationLanguageName", &self.language);
        element("ExitApplicationWhenConversionsFinished", &self.exit_when_finished.to_string());
        element("DurationBetweenEndOfConversionsAndApplicationExit", &self.exit_delay.to_string());
        element("MaximumNumberOfSimultaneousConversions", &self.max_simultaneous.to_string());
        element("CheckUpgradeAtStartup", &self.check_upgrade.to_string());
        element("CopyFilesInClipboardAfterConversion", &self.copy_to_clipboard.to_string());
        element("HardwareAccelerationMode", self.hardware_acceleration.name());
        for preset in &self.presets {
            write_preset(&mut xml, preset);
        }
        xml.push_str("</Settings>\n");
        xml
    }

    pub fn load_file(path: &Path) -> Result<Settings> {
        let xml = std::fs::read_to_string(path)
            .with_context(|| format!("cannot read {}", path.display()))?;
        Settings::parse(&xml).with_context(|| format!("invalid settings: {}", path.display()))
    }

    /// Ghi qua file tạm rồi đổi tên, để Explorer không bao giờ đọc phải file dở dang.
    pub fn save_file(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let temporary = path.with_extension(format!("{}.tmp", std::process::id()));
        std::fs::write(&temporary, self.to_xml())?;
        std::fs::rename(&temporary, path)
            .inspect_err(|_| {
                let _ = std::fs::remove_file(&temporary);
            })
            .with_context(|| format!("cannot write {}", path.display()))
    }

    /// Thứ tự: thiết lập của bản Rust, rồi của bản .NET (chỉ đọc), rồi mặc định.
    /// Bản portable không đọc gì của máy đang chạy.
    pub fn load() -> Result<Settings> {
        if let Some(path) = user_settings_path().filter(|p| p.exists()) {
            return Settings::load_file(&path);
        }
        if std::env::var_os(SETTINGS_ENV).is_none() && !is_portable() {
            if let Some(path) = legacy_settings_path().filter(|p| p.exists()) {
                if let Ok(mut settings) = Settings::load_file(&path) {
                    settings.drop_unsupported();
                    return Ok(settings);
                }
            }
        }
        Ok(Settings::defaults())
    }

    pub fn save(&self) -> Result<()> {
        self.save_file(&user_settings_path().context("LOCALAPPDATA is not defined")?)
    }
}

/// Cho phép trỏ tới file thiết lập khác (kiểm thử).
pub const SETTINGS_ENV: &str = "FILECONVERTER_SETTINGS";

/// Có file này cạnh chương trình thì thiết lập nằm ngay trong thư mục đó.
pub const PORTABLE_MARKER: &str = "portable.txt";

static PORTABLE_FOLDER: OnceLock<Option<PathBuf>> = OnceLock::new();

/// Gọi một lần lúc khởi động. DLL chạy trong `explorer.exe` nên không thể tự suy ra từ `current_exe`.
pub fn set_program_folder(folder: &Path) {
    let _ = PORTABLE_FOLDER.set(folder.join(PORTABLE_MARKER).is_file().then(|| folder.to_owned()));
}

pub fn is_portable() -> bool {
    portable_folder().is_some()
}

fn portable_folder() -> Option<&'static PathBuf> {
    PORTABLE_FOLDER.get()?.as_ref()
}

fn local_app_data() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
}

pub fn user_settings_path() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os(SETTINGS_ENV) {
        return Some(PathBuf::from(path));
    }
    if let Some(folder) = portable_folder() {
        return Some(folder.join("Settings.user.xml"));
    }
    Some(local_app_data()?.join("FileConverterRust").join("Settings.user.xml"))
}

/// Thiết lập của bản .NET: chỉ đọc để nhập sang, không bao giờ ghi đè.
pub fn legacy_settings_path() -> Option<PathBuf> {
    Some(local_app_data()?.join("FileConverter").join("Settings.user.xml"))
}

fn parse_preset(node: roxmltree::Node, version: u32) -> Option<Preset> {
    let output = OutputType::from_name(node.attribute("OutputType")?)?;
    let mut preset = Preset::new(node.attribute("Name")?, output);
    preset.is_default =
        node.attribute("IsDefaultSettings").is_some_and(|v| v.eq_ignore_ascii_case("true"));

    for child in node.children().filter(|n| n.is_element()) {
        let text = child.text().unwrap_or_default();
        match child.tag_name().name() {
            "InputTypes" => preset.input_types.push(text.trim().to_lowercase()),
            "InputPostConversionAction" => {
                preset.post_action = PostAction::from_name(text.trim()).unwrap_or_default();
            }
            "OutputFileNameTemplate" => preset.template = text.to_owned(),
            "Settings" => {
                if let (Some(key), Some(value)) = (child.attribute("Key"), child.attribute("Value")) {
                    let key = match key {
                        "Bitrate" => keys::AUDIO_BITRATE,
                        "Encoding" => keys::AUDIO_ENCODING_MODE,
                        other => other,
                    };
                    preset.set(key, migrate_value(key, value, version));
                }
            }
            _ => {}
        }
    }

    preset.coerce_input_types();
    Some(preset)
}

fn migrate_value(key: &str, value: &str, version: u32) -> String {
    if version <= 2 && key == keys::VIDEO_ENCODING_SPEED {
        return value.replace(' ', "");
    }
    if version <= 3 && (key == keys::IMAGE_SCALE || key == keys::VIDEO_SCALE) {
        return value.replace(',', ".");
    }
    value.to_owned()
}

fn write_preset(xml: &mut String, preset: &Preset) {
    xml.push_str(&format!(
        "  <ConversionPreset Name=\"{}\" OutputType=\"{}\" IsDefaultSettings=\"{}\">\n",
        escape(&preset.full_name()),
        preset.output().name(),
        preset.is_default
    ));
    for input in &preset.input_types {
        xml.push_str(&format!("    <InputTypes>{}</InputTypes>\n", escape(input)));
    }
    xml.push_str(&format!(
        "    <InputPostConversionAction>{}</InputPostConversionAction>\n",
        preset.post_action.name()
    ));
    for (key, value) in preset.settings() {
        xml.push_str(&format!("    <Settings Key=\"{key}\" Value=\"{}\" />\n", escape(value)));
    }
    xml.push_str(&format!(
        "    <OutputFileNameTemplate>{}</OutputFileNameTemplate>\n  </ConversionPreset>\n",
        escape(&preset.template)
    ));
}

fn escape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for c in value.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\n' => out.push_str("&#10;"),
            '\r' => out.push_str("&#13;"),
            '\t' => out.push_str("&#9;"),
            // Ký tự điều khiển không hợp lệ trong XML 1.0.
            c if (c as u32) < 0x20 => {}
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_load_without_cda() {
        let settings = Settings::defaults();
        assert!(settings.presets.len() > 60, "{}", settings.presets.len());
        assert!(settings.find("To Mp3").is_some());
        assert!(settings.find("Scale 25%/To Jpg").is_some());
        assert!(settings.find("Extract CDA to Mp3").is_none());
        assert!(settings.find("Scale 720p/To Mp4").unwrap().get_bool(keys::ENABLE_CUSTOM_COMMAND));
    }

    #[test]
    fn xml_round_trip_is_lossless() {
        let mut settings = Settings::defaults();
        settings.language = "vi".into();
        settings.hardware_acceleration = HardwareAcceleration::Cuda;
        let preset = settings.presets.iter_mut().find(|p| p.has(keys::CUSTOM_COMMAND)).unwrap();
        preset.name = "A & B <\"x\">".into();
        preset.set(keys::CUSTOM_COMMAND, "-vf \"scale=1:2\" \n -x <&>");
        assert_eq!(Settings::parse(&settings.to_xml()).unwrap(), settings);
    }

    #[test]
    fn migrates_old_versions() {
        let xml = r#"<Settings SerializationVersion="2">
            <ConversionPreset Name="v" OutputType="Mp4">
              <InputTypes>AVI</InputTypes>
              <Settings Key="VideoEncodingSpeed" Value="Very Slow" />
              <Settings Key="VideoScale" Value="0,75" />
              <Settings Key="Bitrate" Value="96" />
            </ConversionPreset>
            <ConversionPreset Name="lạ" OutputType="Nope" />
        </Settings>"#;
        let settings = Settings::parse(xml).unwrap();
        assert_eq!(settings.presets.len(), 1);
        let preset = &settings.presets[0];
        assert_eq!(preset.get(keys::VIDEO_ENCODING_SPEED), Some("VerySlow"));
        assert_eq!(preset.get(keys::VIDEO_SCALE), Some("0.75"));
        assert_eq!(preset.get_i32(keys::AUDIO_BITRATE), 96);
        assert_eq!(preset.input_types, ["avi"]);
    }

    #[test]
    fn rejects_other_xml() {
        assert!(Settings::parse("<Other/>").is_err());
        assert!(Settings::parse("not xml").is_err());
    }
}
