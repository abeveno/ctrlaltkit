use crate::formats::{Category, OutputType};

/// Tên các thiết lập, giữ nguyên như bản .NET để đọc được file cũ.
pub mod keys {
    pub const AUDIO_ENCODING_MODE: &str = "AudioEncodingMode";
    pub const AUDIO_BITRATE: &str = "AudioBitrate";
    pub const AUDIO_CHANNEL_COUNT: &str = "AudioChannelCount";
    pub const IMAGE_QUALITY: &str = "ImageQuality";
    pub const IMAGE_SCALE: &str = "ImageScale";
    pub const IMAGE_ROTATION: &str = "ImageRotation";
    pub const IMAGE_CLAMP_POWER_OF_2: &str = "ImageClampSizePowerOf2";
    pub const IMAGE_MAXIMUM_SIZE: &str = "ImageMaximumSize";
    pub const VIDEO_QUALITY: &str = "VideoQuality";
    pub const VIDEO_ENCODING_SPEED: &str = "VideoEncodingSpeed";
    pub const VIDEO_SCALE: &str = "VideoScale";
    pub const VIDEO_ROTATION: &str = "VideoRotation";
    pub const VIDEO_FPS: &str = "VideoFramesPerSecond";
    pub const BOOK_PAGE_SIZE: &str = "BookPageSize";
    pub const BOOK_TEXT_SIZE: &str = "BookTextSize";
    pub const ENABLE_AUDIO: &str = "EnableAudio";
    pub const ENABLE_CUSTOM_COMMAND: &str = "EnableFFMPEGCustomCommand";
    pub const CUSTOM_COMMAND: &str = "FFMPEGCustomCommand";
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PostAction {
    #[default]
    None,
    MoveInArchiveFolder,
    Delete,
}

impl PostAction {
    pub const ALL: &'static [PostAction] =
        &[PostAction::None, PostAction::MoveInArchiveFolder, PostAction::Delete];

    pub fn name(self) -> &'static str {
        match self {
            PostAction::None => "None",
            PostAction::MoveInArchiveFolder => "MoveInArchiveFolder",
            PostAction::Delete => "Delete",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|a| a.name() == name)
    }
}

/// Khổ trang khi dàn sách thành PDF: tên, rộng và cao (milimét).
pub const BOOK_PAGES: &[(&str, f32, f32)] =
    &[("A4", 210.0, 297.0), ("B5", 176.0, 250.0), ("A5", 148.0, 210.0), ("A6", 105.0, 148.0), ("Reader6", 91.0, 122.0), ("Reader10", 157.0, 210.0)];

pub const DEFAULT_TEMPLATE: &str = "(p)(f)";

#[derive(Clone, Debug, PartialEq)]
pub struct Preset {
    pub folders: Vec<String>,
    pub name: String,
    pub is_default: bool,
    pub input_types: Vec<String>,
    pub post_action: PostAction,
    pub template: String,
    output: OutputType,
    settings: Vec<(&'static str, String)>,
}

impl Preset {
    pub fn new(full_name: &str, output: OutputType) -> Self {
        let mut folders: Vec<String> = full_name.split('/').map(str::to_owned).collect();
        let name = folders.pop().unwrap_or_default();
        Preset {
            folders,
            name,
            is_default: false,
            input_types: Vec::new(),
            post_action: PostAction::None,
            template: DEFAULT_TEMPLATE.to_owned(),
            output,
            settings: default_settings(output),
        }
    }

    pub fn full_name(&self) -> String {
        let mut full = String::new();
        for folder in &self.folders {
            full.push_str(folder);
            full.push('/');
        }
        full.push_str(&self.name);
        full
    }

    pub fn output(&self) -> OutputType {
        self.output
    }

    /// Đổi định dạng đầu ra: đưa thiết lập về mặc định và bỏ đầu vào không còn tương thích.
    pub fn set_output(&mut self, output: OutputType) {
        if self.output != output {
            self.output = output;
            self.settings = default_settings(output);
        }
        self.coerce_input_types();
    }

    pub fn coerce_input_types(&mut self) {
        let mut seen: Vec<String> = Vec::with_capacity(self.input_types.len());
        for input in &self.input_types {
            let input = input.trim().to_lowercase();
            if self.output.accepts(Category::of(&input)) && !seen.contains(&input) {
                seen.push(input);
            }
        }
        self.input_types = seen;
    }

    pub fn toggle_input(&mut self, extension: &str, enabled: bool) {
        let present = self.input_types.iter().any(|t| t == extension);
        if enabled && !present {
            self.input_types.push(extension.to_owned());
        } else if !enabled {
            self.input_types.retain(|t| t != extension);
        }
    }

    pub fn settings(&self) -> impl Iterator<Item = (&'static str, &str)> {
        self.settings.iter().map(|(k, v)| (*k, v.as_str()))
    }

    /// Một thiết lập chỉ có ý nghĩa với một số định dạng đầu ra.
    pub fn has(&self, key: &str) -> bool {
        self.settings.iter().any(|(k, _)| *k == key)
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.settings.iter().find(|(k, _)| *k == key).map(|(_, v)| v.as_str())
    }

    /// Bỏ qua (trả về `false`) nếu thiết lập không áp dụng cho định dạng đầu ra.
    pub fn set(&mut self, key: &str, value: impl Into<String>) -> bool {
        match self.settings.iter_mut().find(|(k, _)| *k == key) {
            Some((_, slot)) => {
                *slot = value.into();
                true
            }
            None => false,
        }
    }

    pub fn get_i32(&self, key: &str) -> i32 {
        self.get(key).and_then(|v| v.trim().parse().ok()).unwrap_or(0)
    }

    pub fn get_f32(&self, key: &str) -> f32 {
        self.get(key).and_then(|v| v.trim().replace(',', ".").parse().ok()).unwrap_or(0.0)
    }

    pub fn get_bool(&self, key: &str) -> bool {
        self.get(key).is_some_and(|v| v.trim().eq_ignore_ascii_case("true"))
    }

    pub fn set_bool(&mut self, key: &str, value: bool) -> bool {
        self.set(key, if value { "True" } else { "False" })
    }
}

fn default_settings(output: OutputType) -> Vec<(&'static str, String)> {
    use OutputType::*;
    use keys::*;

    const CUSTOM: &[(&str, &str)] = &[(ENABLE_CUSTOM_COMMAND, "False"), (CUSTOM_COMMAND, "")];
    const IMAGE: &[(&str, &str)] = &[
        (IMAGE_SCALE, "1"),
        (IMAGE_ROTATION, "0"),
        (IMAGE_CLAMP_POWER_OF_2, "False"),
        (IMAGE_MAXIMUM_SIZE, "0"),
    ];
    const TRANSFORM: &[(&str, &str)] = &[(VIDEO_SCALE, "1"), (VIDEO_ROTATION, "0")];

    let groups: Vec<&[(&'static str, &str)]> = match output {
        Aac | M4a => vec![&[(AUDIO_BITRATE, "128"), (AUDIO_CHANNEL_COUNT, "0")], CUSTOM],
        Flac => vec![&[(AUDIO_CHANNEL_COUNT, "0")], CUSTOM],
        Opus => vec![&[(AUDIO_BITRATE, "128"), (AUDIO_CHANNEL_COUNT, "0")], CUSTOM],
        Ogg => vec![&[(AUDIO_BITRATE, "160"), (AUDIO_CHANNEL_COUNT, "0")], CUSTOM],
        Mp3 => vec![
            &[(AUDIO_ENCODING_MODE, "Mp3VBR"), (AUDIO_BITRATE, "190"), (AUDIO_CHANNEL_COUNT, "0")],
            CUSTOM,
        ],
        Wav => vec![&[(AUDIO_ENCODING_MODE, "Wav16"), (AUDIO_CHANNEL_COUNT, "0")], CUSTOM],
        Avi => vec![
            &[(ENABLE_AUDIO, "True"), (VIDEO_QUALITY, "20")],
            TRANSFORM,
            &[(AUDIO_BITRATE, "190")],
            CUSTOM,
        ],
        Mkv | Mov | Mp4 => vec![
            &[(ENABLE_AUDIO, "True"), (VIDEO_QUALITY, "28"), (VIDEO_ENCODING_SPEED, "Medium")],
            TRANSFORM,
            &[(AUDIO_BITRATE, "128")],
            CUSTOM,
        ],
        Ogv => vec![
            &[(ENABLE_AUDIO, "True"), (VIDEO_QUALITY, "7")],
            TRANSFORM,
            &[(AUDIO_BITRATE, "160")],
            CUSTOM,
        ],
        Webm => vec![
            &[(ENABLE_AUDIO, "True"), (VIDEO_QUALITY, "40")],
            TRANSFORM,
            &[(AUDIO_BITRATE, "160")],
            CUSTOM,
        ],
        Gif => vec![TRANSFORM, &[(VIDEO_FPS, "15")]],
        Avif => vec![&[(IMAGE_QUALITY, "50")], IMAGE],
        Heic => vec![&[(IMAGE_QUALITY, "75")], IMAGE],
        Jpg | Jxl => vec![&[(IMAGE_QUALITY, "90")], IMAGE],
        Webp => vec![&[(IMAGE_QUALITY, "40")], IMAGE],
        Bmp | Png | Tiff => vec![IMAGE],
        Pdf => vec![&[(BOOK_PAGE_SIZE, "A5"), (BOOK_TEXT_SIZE, "11")]],
        Ico | Epub | Azw3 | Mobi | Fb2 | Docx | Html | Txt => vec![],
    };

    groups.into_iter().flatten().map(|(k, v)| (*k, (*v).to_owned())).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_name_round_trip() {
        let preset = Preset::new("Scale 75%/Sub/To Mp4", OutputType::Mp4);
        assert_eq!(preset.folders, ["Scale 75%", "Sub"]);
        assert_eq!(preset.name, "To Mp4");
        assert_eq!(preset.full_name(), "Scale 75%/Sub/To Mp4");
    }

    #[test]
    fn irrelevant_settings_are_ignored() {
        let mut preset = Preset::new("x", OutputType::Png);
        assert!(!preset.set(keys::AUDIO_BITRATE, "128"));
        assert!(preset.set(keys::IMAGE_SCALE, "0,5"));
        assert_eq!(preset.get_f32(keys::IMAGE_SCALE), 0.5);
    }

    #[test]
    fn changing_output_drops_incompatible_inputs() {
        let mut preset = Preset::new("x", OutputType::Mp3);
        preset.input_types = vec!["MP4".into(), "wav".into(), "wav".into()];
        preset.set_output(OutputType::Mp4);
        assert_eq!(preset.input_types, ["mp4"]);
        assert!(preset.has(keys::VIDEO_QUALITY));
    }
}
