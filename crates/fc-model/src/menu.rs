//! Dựng cây menu chuột phải từ preset và phần mở rộng của các file được chọn.

use crate::Category;
use crate::preset::Preset;

#[derive(Clone, Debug, PartialEq)]
pub enum MenuItem {
    Folder { name: String, children: Vec<MenuItem> },
    Preset { name: String, full_name: String, enabled: bool },
}

/// Preset hợp với ít nhất một file sẽ hiện ra, nhưng chỉ bấm được nếu hợp với mọi file.
pub fn build(presets: &[Preset], extensions: &[String]) -> Vec<MenuItem> {
    let mut root = Vec::new();
    for preset in presets {
        let matching =
            extensions.iter().filter(|e| preset.input_types.iter().any(|t| t == *e)).count();
        if matching == 0 {
            continue;
        }
        let mut level = &mut root;
        for folder in &preset.folders {
            level = enter_folder(level, folder);
        }
        level.push(MenuItem::Preset {
            name: preset.name.clone(),
            full_name: preset.full_name(),
            enabled: matching == extensions.len(),
        });
    }
    root
}

pub fn any_match(presets: &[Preset], extensions: &[String]) -> bool {
    presets.iter().any(|p| p.input_types.iter().any(|t| extensions.contains(t)))
}

/// Cắt và ghép không mã hoá lại dùng được khi mọi file đều là video hoặc âm thanh.
pub fn can_cut(extensions: &[String]) -> bool {
    // CDA chỉ trỏ tới một bài trên đĩa CD, không chứa âm thanh.
    let media = |e: &String| e != "cda" && matches!(Category::of(e), Category::Audio | Category::Video) || ["m2ts", "mts", "mka", "ac3"].contains(&e.as_str());
    !extensions.is_empty() && extensions.iter().all(media)
}

fn enter_folder<'a>(level: &'a mut Vec<MenuItem>, folder: &str) -> &'a mut Vec<MenuItem> {
    let position = level
        .iter()
        .position(|item| matches!(item, MenuItem::Folder { name, .. } if name == folder))
        .unwrap_or_else(|| {
            level.push(MenuItem::Folder { name: folder.to_owned(), children: Vec::new() });
            level.len() - 1
        });
    match &mut level[position] {
        MenuItem::Folder { children, .. } => children,
        MenuItem::Preset { .. } => unreachable!(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::OutputType;

    fn preset(name: &str, output: OutputType, inputs: &[&str]) -> Preset {
        let mut preset = Preset::new(name, output);
        preset.input_types = inputs.iter().map(|s| s.to_string()).collect();
        preset
    }

    #[test]
    fn groups_folders_and_disables_partial_matches() {
        let presets = [
            preset("To Jpg", OutputType::Jpg, &["png", "pdf"]),
            preset("Scale/To Jpg", OutputType::Jpg, &["png"]),
            preset("To Mp3", OutputType::Mp3, &["wav"]),
            preset("Scale/To Png", OutputType::Png, &["png", "pdf"]),
        ];
        let menu = build(&presets, &["png".into(), "pdf".into()]);
        assert_eq!(menu.len(), 2);
        let MenuItem::Folder { name, children } = &menu[1] else { panic!() };
        assert_eq!(name, "Scale");
        let enabled: Vec<bool> = children
            .iter()
            .map(|c| matches!(c, MenuItem::Preset { enabled: true, .. }))
            .collect();
        assert_eq!(enabled, [false, true]);
        assert!(!any_match(&presets, &["txt".into()]));
        assert!(can_cut(&["mp4".into(), "mp3".into(), "m2ts".into()]));
        for other in [vec![], vec!["cda"], vec!["mp4", "png"], vec![""]] {
            assert!(!can_cut(&other.iter().map(|e| e.to_string()).collect::<Vec<_>>()), "{other:?}");
        }
    }
}
