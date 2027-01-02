use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use anyhow::{Context, Result, bail};

use crate::formats::{Category, OutputType};
use crate::preset::{PostAction, Preset, keys};
use crate::recipe::{Recipe, Step};
use crate::store;
use crate::watch::Watch;

/// Phiên bản định dạng XML, giống bản .NET 2.2.
pub const SERIALIZATION_VERSION: u32 = 4;

/// Tăng khi có thêm preset hoặc quy trình mặc định, để người đang dùng bản cũ cũng nhận được.
const PRESET_GENERATION: u32 = 4;

/// Các preset mặc định thêm vào ở từng thế hệ.
const ADDED_PRESETS: &[(u32, &[&str])] = &[
    (
        1,
        &["To M4a", "More formats/To Mov", "More formats/To Opus", "More formats/To Heic", "More formats/To Jxl", "More formats/To Tiff", "More formats/To Bmp"],
    ),
    (3, &["To Epub", "To Azw3", "To Mobi", "To Docx", "To Txt", "More formats/To Fb2", "More formats/To Html"]),
];

/// Loại file đọc thêm được từ bản 0.8: preset nào nhận một trong các loại ở vế trái thì nhận luôn các loại ở vế phải.
const ADDED_INPUTS: &[(&[&str], &[&str])] = &[
    (&["mov", "avi"], &["asf", "divx", "f4v", "m2ts", "mts", "mxf", "vob"]),
    (&["wav", "aiff"], &["aif", "caf", "wv"]),
    (&["m4a", "wma"], &["ac3", "amr", "dts", "mka"]),
];

/// ffmpeg đi kèm bản macOS không có bộ lọc đổi cao độ "rubberband": phát nhanh hay chậm đi cho đổi giọng, rồi trả lại tốc độ cũ.
fn without_rubberband(command: &str) -> Option<String> {
    let (before, after) = command.split_once("rubberband=pitch=")?;
    let end = after.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(after.len());
    let pitch: f64 = after[..end].parse().ok().filter(|p| (0.5..=2.0).contains(p))?;
    Some(format!("{before}aresample=48000,asetrate={:.0},aresample=48000,atempo={:.6}{}", 48000.0 * pitch, 1.0 / pitch, &after[end..]))
}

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
    /// Hỏi GitHub xem có bản mới không, mỗi ngày nhiều nhất một lần.
    pub check_upgrade: bool,
    /// Thế hệ preset mặc định mà file này đã nhận.
    pub generation: u32,
    pub presets: Vec<Preset>,
    pub recipes: Vec<Recipe>,
    /// Mã các công cụ đứng đầu menu.
    pub pinned: Vec<String>,
    /// Thư mục tự làm việc.
    pub watches: Vec<Watch>,
}

impl Settings {
    /// Preset mặc định của bản gốc, trừ đĩa CD âm thanh (cda) và GIMP (xcf) vì chưa đọc được.
    pub fn defaults() -> Settings {
        let mut settings = Settings::parse(DEFAULT_XML).expect("preset mặc định hợp lệ");
        settings.drop_unsupported();
        settings.recipes = Recipe::samples();
        settings.generation = PRESET_GENERATION;
        settings
    }

    fn drop_unsupported(&mut self) {
        for preset in &mut self.presets {
            preset.input_types.retain(|t| t != "cda" && t != "xcf");
            if cfg!(not(windows)) {
                if let Some(command) = preset.get(keys::CUSTOM_COMMAND).and_then(without_rubberband) {
                    preset.set(keys::CUSTOM_COMMAND, command);
                }
            }
        }
        self.presets.retain(|p| p.output().is_available() && !p.input_types.is_empty());
    }

    /// Bổ sung một lần các preset mặc định ra đời sau file thiết lập này. Đã nhận rồi mà người dùng xoá thì thôi.
    fn add_new_presets(&mut self) {
        if self.generation >= PRESET_GENERATION {
            return;
        }
        let defaults = Settings::defaults().presets;
        for (index, preset) in defaults.iter().enumerate() {
            let name = preset.full_name();
            let added = ADDED_PRESETS.iter().any(|(generation, names)| *generation > self.generation && names.contains(&name.as_str()));
            if !added || self.find(&name).is_some() {
                continue;
            }
            // Đứng sau preset mặc định gần nhất phía trước mà người dùng còn giữ.
            let position = defaults[..index].iter().rev().find_map(|d| self.presets.iter().position(|p| p.full_name() == d.full_name()));
            self.presets.insert(position.map_or(self.presets.len(), |p| p + 1), preset.clone());
        }
        if self.generation < 1 {
            // Hai loại ảnh đọc được từ bản 0.7: đi cùng HEIC.
            for preset in self.presets.iter_mut().filter(|p| p.input_types.iter().any(|t| t == "heic")) {
                preset.toggle_input("heif", true);
                preset.toggle_input("jxl", true);
            }
        }
        if self.generation < 2 {
            self.presets.iter_mut().for_each(add_inputs);
        }
        if self.generation < 3 {
            // Bản 0.9 đọc được sách: preset nào làm PDF từ Word thì làm được từ sách.
            for preset in self.presets.iter_mut().filter(|p| p.output() == OutputType::Pdf && p.input_types.iter().any(|t| t == "docx")) {
                Category::Book.extensions().iter().for_each(|extension| preset.toggle_input(extension, true));
            }
        }
        if self.generation < 4 {
            self.recipes.extend(Recipe::samples());
        }
        self.generation = PRESET_GENERATION;
    }

    /// Công cụ đã ghim hợp với vùng chọn, theo thứ tự ghim.
    pub fn pinned_tools(&self) -> impl Iterator<Item = &'static crate::tools::Tool> {
        self.pinned.iter().filter_map(|id| crate::tools::available().find(|t| t.id == *id))
    }

    pub fn pin(&mut self, id: &str, on: bool) {
        self.pinned.retain(|p| p != id);
        if on {
            self.pinned.push(id.to_owned());
        }
    }

    pub fn find(&self, full_name: &str) -> Option<&Preset> {
        self.presets.iter().find(|p| p.full_name() == full_name)
    }

    /// Tên gõ tay: không phân biệt hoa thường, và bỏ được phần thư mục nếu chỉ có một preset mang tên đó.
    pub fn find_typed(&self, typed: &str) -> Option<&Preset> {
        let wanted = typed.trim().to_lowercase();
        let mut short = self.presets.iter().filter(|p| p.name.to_lowercase() == wanted);
        self.find(typed)
            .or_else(|| self.presets.iter().find(|p| p.full_name().to_lowercase() == wanted))
            .or_else(|| short.next().filter(|_| short.next().is_none()))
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
                // "NaN" cũng là một số hợp lệ với `parse`, mà `clamp` thì để nguyên.
                .filter(|v| v.is_finite())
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
            generation: text("PresetGeneration").and_then(|v| v.parse().ok()).unwrap_or(0),
            presets: root
                .children()
                .filter(|n| n.has_tag_name("ConversionPreset"))
                .filter_map(|n| parse_preset(n, version))
                .collect(),
            recipes: root.children().filter(|n| n.has_tag_name("Recipe")).filter_map(parse_recipe).collect(),
            pinned: root.children().filter(|n| n.has_tag_name("PinnedTool")).filter_map(|n| n.text()).map(|t| t.trim().to_owned()).collect(),
            watches: root.children().filter(|n| n.has_tag_name("Watch")).filter_map(Watch::parse).collect(),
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
        element("PresetGeneration", &self.generation.to_string());
        element("CopyFilesInClipboardAfterConversion", &self.copy_to_clipboard.to_string());
        element("HardwareAccelerationMode", self.hardware_acceleration.name());
        self.pinned.iter().for_each(|id| element("PinnedTool", id));
        for preset in &self.presets {
            write_preset(&mut xml, preset);
        }
        for recipe in &self.recipes {
            write_recipe(&mut xml, recipe);
        }
        for watch in &self.watches {
            let attributes: String = watch.attributes().iter().map(|(name, value)| format!(" {name}=\"{}\"", escape(value))).collect();
            xml.push_str(&format!("  <Watch{attributes} />\n"));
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
        store::write(path, self.to_xml().as_bytes())
    }

    /// Như trên, nhưng file đang có mà không đọc được thì giữ lại một bản `.bad`: trong đó có thể còn preset của người dùng.
    fn replace_file(&self, path: &Path) -> Result<()> {
        store::replace(path, self.to_xml().as_bytes(), |old| std::str::from_utf8(old).is_ok_and(|xml| Settings::parse(xml).is_ok()))
    }

    /// Thứ tự: thiết lập của bản Rust, rồi của bản .NET (chỉ đọc), rồi mặc định.
    /// Bản portable không đọc gì của máy đang chạy.
    pub fn load() -> Result<Settings> {
        if let Some(path) = user_settings_path().filter(|p| p.exists()) {
            let mut settings = Settings::load_file(&path)?;
            settings.add_new_presets();
            return Ok(settings);
        }
        if std::env::var_os(SETTINGS_ENV).is_none() && !is_portable() {
            if let Some(path) = legacy_settings_path().filter(|p| p.exists()) {
                if let Ok(mut settings) = Settings::load_file(&path) {
                    settings.drop_unsupported();
                    settings.add_new_presets();
                    return Ok(settings);
                }
            }
        }
        Ok(Settings::defaults())
    }

    pub fn save(&self) -> Result<()> {
        let path = user_settings_path().context("LOCALAPPDATA is not defined")?;
        let _lock = store::lock(&path);
        self.replace_file(&path)
    }

    /// Sửa một chỗ trong thiết lập đang lưu, giữ nguyên mọi thứ mà cửa sổ khác vừa đổi.
    pub fn change(change: impl FnOnce(&mut Settings)) -> Result<Settings> {
        let path = user_settings_path().context("LOCALAPPDATA is not defined")?;
        let _lock = store::lock(&path);
        let mut settings = Settings::load()?;
        change(&mut settings);
        settings.replace_file(&path)?;
        Ok(settings)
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

/// Thư mục riêng của ứng dụng trên máy này.
fn data_folder() -> Option<PathBuf> {
    if cfg!(windows) {
        std::env::var_os("LOCALAPPDATA").map(|folder| PathBuf::from(folder).join("FileConverterRust"))
    } else if cfg!(target_os = "macos") {
        std::env::var_os("HOME").map(|home| PathBuf::from(home).join("Library/Application Support/Ctrl-Alt-Kit"))
    } else {
        // Có cả các mô hình đã tải, nên là thư mục dữ liệu chứ không phải thư mục thiết lập.
        let data = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).filter(|folder| folder.is_absolute());
        data.or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".local/share"))).map(|folder| folder.join("ctrl-alt-kit"))
    }
}

pub fn user_settings_path() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os(SETTINGS_ENV) {
        return Some(PathBuf::from(path));
    }
    if let Some(folder) = portable_folder() {
        return Some(folder.join("Settings.user.xml"));
    }
    Some(data_folder()?.join("Settings.user.xml"))
}

/// Thiết lập của bản .NET: chỉ đọc để nhập sang, không bao giờ ghi đè.
pub fn legacy_settings_path() -> Option<PathBuf> {
    if !cfg!(windows) {
        return None;
    }
    Some(PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("FileConverter").join("Settings.user.xml"))
}

fn add_inputs(preset: &mut Preset) {
    for (known, added) in ADDED_INPUTS {
        if preset.input_types.iter().any(|t| known.contains(&t.as_str())) {
            added.iter().for_each(|extension| preset.toggle_input(extension, true));
        }
    }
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

fn parse_recipe(node: roxmltree::Node) -> Option<Recipe> {
    let steps = node.children().filter(|n| n.has_tag_name("Step")).filter_map(|step| {
        let options = step.children().filter(|n| n.has_tag_name("Option"));
        let options = options.filter_map(|o| Some((o.attribute("Key")?.to_owned(), o.attribute("Value")?.to_owned()))).collect();
        Some(Step { tool: step.attribute("Tool")?.to_owned(), options })
    });
    Some(Recipe { name: node.attribute("Name")?.to_owned(), steps: steps.collect() })
}

fn write_recipe(xml: &mut String, recipe: &Recipe) {
    xml.push_str(&format!("  <Recipe Name=\"{}\">\n", escape(&recipe.name)));
    for step in &recipe.steps {
        xml.push_str(&format!("    <Step Tool=\"{}\">\n", escape(&step.tool)));
        for (key, value) in &step.options {
            xml.push_str(&format!("      <Option Key=\"{}\" Value=\"{}\" />\n", escape(key), escape(value)));
        }
        xml.push_str("    </Step>\n");
    }
    xml.push_str("  </Recipe>\n");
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
            c if (c as u32) < 0x20 || matches!(c, '\u{fffe}' | '\u{ffff}') => {}
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::watch::Work;

    #[test]
    fn pitch_without_rubberband() {
        assert_eq!(
            without_rubberband("-filter:a \"rubberband=pitch=1.059463094352953\" -b:a 1k").unwrap(),
            "-filter:a \"aresample=48000,asetrate=50854,aresample=48000,atempo=0.943874\" -b:a 1k"
        );
        assert_eq!(without_rubberband("-vf scale=2:2"), None);
    }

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
        settings.recipes[0].name = "Ảnh & <\"logo\">".into();
        settings.recipes[0].steps[2].options.insert("logo".into(), "D:\\a & b\\\"x\".png".into());
        settings.recipes.push(Recipe::default());
        settings.pin("loudness", true);
        settings.pin("add-logo", true);
        settings.pin("loudness", true);
        let watch = |work| Watch { folder: "D:\\Ảnh & \"mới\"".into(), work, output: String::new(), enabled: false, move_originals: true };
        settings.watches = vec![watch(Work::Recipe("a<b".into())), watch(Work::Preset("Scale 25%/To Jpg".into()))];
        assert_eq!(settings.pinned_tools().map(|t| t.id).collect::<Vec<_>>(), ["add-logo", "loudness"]);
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
    fn new_presets_reach_old_settings_once() {
        let mut old = Settings::defaults();
        old.presets.retain(|p| !ADDED_PRESETS[0].1.contains(&p.full_name().as_str()) && p.name != "To Webm");
        old.presets.iter_mut().for_each(|p| p.input_types.retain(|t| t != "heif" && t != "jxl"));
        old.generation = 0;
        let mut settings = Settings::parse(&old.to_xml().replace("<PresetGeneration>0</PresetGeneration>", "")).unwrap();
        settings.add_new_presets();

        // Giống hệt mặc định, trừ các preset mà người dùng đã xoá.
        let names = |s: &Settings| s.presets.iter().map(|p| p.full_name()).collect::<Vec<_>>();
        let mut expected = Settings::defaults();
        expected.presets.retain(|p| p.name != "To Webm");
        assert_eq!(names(&settings), names(&expected));
        assert!(settings.find("To Jpg").unwrap().input_types.contains(&"jxl".to_owned()));
        assert!(!settings.find("To Mp3").unwrap().input_types.contains(&"jxl".to_owned()));

        // Loại file của máy quay và máy ghi âm: thiết lập cũ nhận được đúng như mặc định.
        let mut old = Settings::defaults();
        for preset in &mut old.presets {
            preset.input_types.retain(|t| !ADDED_INPUTS.iter().any(|(_, added)| added.contains(&t.as_str())));
        }
        old.generation = 1;
        old.add_new_presets();
        let sorted = |s: &Settings, name: &str| {
            let mut inputs = s.find(name).unwrap().input_types.clone();
            inputs.sort();
            inputs
        };
        for name in ["To Mp4", "To Mp3", "To Flac", "To Png", "To Gif"] {
            assert_eq!(sorted(&old, name), sorted(&Settings::defaults(), name), "{name}");
        }
        assert!(sorted(&old, "To Mp4").contains(&"mts".to_owned()) && !sorted(&old, "To Flac").contains(&"mts".to_owned()));

        // Sách, từ bản 0.9.
        let mut old = Settings::defaults();
        old.presets.retain(|p| !p.output().is_book());
        old.presets.iter_mut().for_each(|p| p.input_types.retain(|t| Category::of(t) != Category::Book));
        old.generation = 2;
        old.add_new_presets();
        assert_eq!(names(&old), names(&Settings::defaults()));
        assert_eq!(sorted(&old, "To Pdf"), sorted(&Settings::defaults(), "To Pdf"));

        // Quy trình mẫu, từ bản 0.11: nhận một lần, xoá rồi thì thôi.
        let mut old = Settings::defaults();
        old.recipes.clear();
        old.generation = 3;
        old.add_new_presets();
        assert_eq!(old.recipes, Recipe::samples());
        old.recipes.clear();
        let mut again = Settings::parse(&old.to_xml()).unwrap();
        again.add_new_presets();
        assert!(again.recipes.is_empty());

        // Xoá preset mới rồi lưu thì nó không quay lại.
        settings.presets.retain(|p| p.name != "To M4a");
        let mut again = Settings::parse(&settings.to_xml()).unwrap();
        again.add_new_presets();
        assert!(again.find("To M4a").is_none());
    }

    #[test]
    fn typed_names_are_forgiving() {
        let settings = Settings::defaults();
        let name = |typed: &str| settings.find_typed(typed).map(|p| p.full_name());
        assert_eq!(name("to mp4").as_deref(), Some("To Mp4"));
        assert_eq!(name("To Mov").as_deref(), Some("More formats/To Mov"));
        assert_eq!(name("mp4"), None);
        let names = || settings.presets.iter().map(|p| p.full_name());
        assert!(crate::closest("mp4", names()).contains(&"To Mp4".to_owned()));
        assert!(crate::closest("To Mp5", names()).contains(&"To Mp3".to_owned()));
        assert!(crate::closest("zzzzzzzzz", names()).is_empty());
    }

    #[test]
    fn strange_files_survive_another_save() {
        let xml = r#"<Settings SerializationVersion="4"><DurationBetweenEndOfConversionsAndApplicationExit>NaN</DurationBetweenEndOfConversionsAndApplicationExit>
            <ConversionPreset Name="A" OutputType="Mp3"><InputTypes>wav</InputTypes></ConversionPreset></Settings>"#;
        let mut settings = Settings::parse(xml).unwrap();
        assert_eq!(settings.exit_delay, 3.0);
        // XML không chứa được hai ký tự này; ghi nguyên ra thì lần sau cả file không đọc được.
        settings.presets[0].template = "(p)\u{fffe}(f)\u{ffff}".into();
        assert_eq!(Settings::parse(&settings.to_xml()).unwrap().presets[0].template, "(p)(f)");
    }

    #[test]
    fn a_broken_file_is_kept_when_saving_over_it() {
        let folder = tempfile::tempdir().unwrap();
        let (path, aside) = (folder.path().join("Settings.user.xml"), folder.path().join("Settings.user.xml.bad"));
        let settings = Settings::defaults();
        settings.replace_file(&path).unwrap();
        settings.replace_file(&path).unwrap();
        assert!(!aside.exists());
        std::fs::write(&path, "<Settings><ConversionPreset Name=\"Của tôi\"").unwrap();
        settings.replace_file(&path).unwrap();
        assert!(std::fs::read_to_string(&aside).unwrap().contains("Của tôi"));
        assert!(Settings::load_file(&path).is_ok());
    }

    #[test]
    fn rejects_other_xml() {
        assert!(Settings::parse("<Other/>").is_err());
        assert!(Settings::parse("not xml").is_err());
    }
}
