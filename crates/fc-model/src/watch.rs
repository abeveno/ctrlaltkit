//! Thư mục tự làm việc: thả file vào là một quy trình hay preset chạy ngay.

use crate::Settings;
use crate::recipe;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Work {
    /// Tên lưu trong thiết lập, không phải tên hiện ra.
    Recipe(String),
    /// Tên đầy đủ của preset.
    Preset(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Watch {
    pub folder: String,
    pub work: Work,
    /// Nơi đặt kết quả. Rỗng thì là thư mục con `Results`.
    pub output: String,
    pub enabled: bool,
    /// Xong thì chuyển file gốc vào thư mục con, để thư mục chỉ còn file chưa làm.
    pub move_originals: bool,
}

impl Watch {
    pub(crate) fn parse(node: roxmltree::Node) -> Option<Watch> {
        let text = |name: &str| node.attribute(name).map(str::to_owned);
        let flag = |name: &str, default: bool| node.attribute(name).map_or(default, |v| v.eq_ignore_ascii_case("true"));
        Some(Watch {
            folder: text("Folder")?,
            work: text("Recipe").map(Work::Recipe).or_else(|| text("Preset").map(Work::Preset))?,
            output: text("Output").unwrap_or_default(),
            enabled: flag("Enabled", true),
            move_originals: flag("MoveOriginals", false),
        })
    }

    /// Các thuộc tính của phần tử `Watch`, chưa thoát ký tự.
    pub(crate) fn attributes(&self) -> Vec<(&'static str, String)> {
        let (kind, name) = match &self.work {
            Work::Recipe(name) => ("Recipe", name),
            Work::Preset(name) => ("Preset", name),
        };
        vec![
            ("Folder", self.folder.clone()),
            (kind, name.clone()),
            ("Output", self.output.clone()),
            ("Enabled", self.enabled.to_string()),
            ("MoveOriginals", self.move_originals.to_string()),
        ]
    }

    /// Hai đường dẫn cùng chỉ một thư mục trên Windows.
    pub fn same_folder(a: &str, b: &str) -> bool {
        // Linux coi "Anh" và "anh" là hai thư mục.
        let fold = |p: String| if cfg!(any(windows, target_os = "macos")) { p.to_lowercase() } else { p };
        let plain = |p: &str| fold(p.replace('/', "\\").trim_end_matches('\\').to_owned());
        plain(a) == plain(b)
    }
}

impl Work {
    /// Quy trình hay preset này còn trong thiết lập không.
    pub fn exists(&self, settings: &Settings) -> bool {
        match self {
            Work::Recipe(name) => recipe::find(&settings.recipes, name).is_some(),
            Work::Preset(name) => settings.find(name).is_some(),
        }
    }

    pub fn accepts(&self, settings: &Settings, extension: &str) -> bool {
        match self {
            Work::Recipe(name) => recipe::find(&settings.recipes, name).is_some_and(|r| r.works_with(extension)),
            Work::Preset(name) => settings.find(name).is_some_and(|p| p.input_types.iter().any(|t| t == extension)),
        }
    }

    pub fn title<'a>(&'a self, settings: &'a Settings) -> &'a str {
        match self {
            Work::Recipe(name) => recipe::find(&settings.recipes, name).map_or(name, |r| r.title()),
            Work::Preset(name) => name,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_and_work() {
        assert!(Watch::same_folder("D:\\Anh\\", "D:/Anh"));
        assert_eq!(Watch::same_folder("D:/Anh", "d:/anh"), cfg!(any(windows, target_os = "macos")));
        assert!(!Watch::same_folder("D:\\Anh", "D:\\Anh 2"));
        let settings = Settings::defaults();
        let recipe = Work::Recipe("Product picture".into());
        assert!(recipe.exists(&settings) && recipe.accepts(&settings, "jpg") && !recipe.accepts(&settings, "mp4"));
        let preset = Work::Preset("To Mp3".into());
        assert!(preset.accepts(&settings, "wav") && !preset.accepts(&settings, "jpg"));
        assert!(!Work::Preset("nope".into()).exists(&settings));
    }
}
