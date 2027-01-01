//! Dựng cây menu chuột phải từ preset và phần mở rộng của các file được chọn.

use crate::lang::tr;
use crate::preset::Preset;
use crate::tools::{self, Selection, Tool};
use crate::{Category, Recipe, Settings};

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
    let media = |e: &String| e != "cda" && matches!(Category::of(e), Category::Audio | Category::Video);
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

/// Windows chỉ hiện một cấp menu con cho loại menu này, và menu cổ điển bỏ hết mục từ thứ 17 trở đi, kể cả đường kẻ.
pub const LIMIT: usize = 16;
/// Quá số này thì công cụ đã ghim và quy trình gom vào một nhóm.
const CHOSEN: usize = 4;

/// Nhóm mục không đủ chỗ. Bấm vào thì ứng dụng mở một menu thật ở con trỏ.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    /// Công cụ đã ghim và quy trình.
    Chosen,
    Formats,
    /// Công cụ riêng của loại file đang chọn.
    Tools,
    General,
}

impl Group {
    pub const ALL: [Group; 4] = [Group::Chosen, Group::Formats, Group::Tools, Group::General];

    pub fn key(self) -> &'static str {
        match self {
            Group::Chosen => "chosen",
            Group::Formats => "formats",
            Group::Tools => "tools",
            Group::General => "general",
        }
    }

    pub fn from_key(key: &str) -> Option<Group> {
        Group::ALL.into_iter().find(|g| g.key() == key)
    }

    pub fn title(self, selection: Option<&Selection>) -> String {
        match self {
            Group::Chosen => tr("Recipes and pinned tools...", "Quy trình và công cụ đã ghim...").to_owned(),
            Group::Formats => tr("More formats and presets...", "Định dạng và preset khác...").to_owned(),
            Group::Tools => format!("{}...", selection.map_or(tr("Tools", "Công cụ"), |s| s.group())),
            Group::General => format!("{}...", tr("Compress, send, lock", "Nén, gửi, khoá, so sánh")),
        }
    }
}

/// Một dòng trong menu chuột phải.
#[derive(Clone, Debug)]
pub enum Entry {
    View,
    FileManager,
    Tool(&'static Tool),
    Recipe(Recipe),
    Preset { name: String, full_name: String, enabled: bool },
    /// Chỉ có trong menu mở từ [`Group::Formats`].
    Folder { name: String, children: Vec<Entry> },
    Cut,
    Merge,
    Group(Group),
    Rename,
    Configure,
    Separator,
}

impl From<MenuItem> for Entry {
    fn from(item: MenuItem) -> Entry {
        match item {
            MenuItem::Preset { name, full_name, enabled } => Entry::Preset { name, full_name, enabled },
            MenuItem::Folder { name, children } => Entry::Folder { name, children: children.into_iter().map(Entry::from).collect() },
        }
    }
}

struct Parts {
    chosen: Vec<Entry>,
    presets: Vec<Entry>,
    special: Vec<&'static Tool>,
    general: Vec<&'static Tool>,
}

fn parts(settings: &Settings, selection: &Selection) -> Parts {
    let tools = settings.pinned_tools().filter(|t| t.accepts(selection)).map(Entry::Tool);
    let recipes = settings.recipes.iter().filter(|r| r.accepts(selection)).cloned().map(Entry::Recipe);
    // Có cả thư mục trong vùng chọn thì không chuyển đổi được.
    let presets = if selection.folders == 0 { build(&settings.presets, &selection.extensions) } else { Vec::new() };
    let (special, general) = tools::matching(selection);
    Parts { chosen: tools.chain(recipes).collect(), presets: presets.into_iter().map(Entry::from).collect(), special, general }
}

/// Bao nhiêu preset đứng thẳng trong menu, và công cụ riêng có đủ chỗ để bày ra không.
fn layout(parts: &Parts, selection: &Selection) -> (usize, bool) {
    let can_cut = selection.folders == 0 && can_cut(&selection.extensions);
    let shown_first = selection.folders == 0 || selection.files == 0 && selection.folders <= 2;
    let chosen = if parts.chosen.len() > CHOSEN { 1 } else { parts.chosen.len() };
    let cut = if can_cut { 1 + usize::from(selection.files > 1) } else { 0 };
    // Đổi tên, cấu hình và hai đường kẻ luôn có mặt.
    let fixed = usize::from(shown_first) + chosen + cut + usize::from(!parts.general.is_empty()) + 4;
    let room = LIMIT - fixed;
    let tools = parts.special.len();
    let direct = parts.presets.iter().filter(|p| matches!(p, Entry::Preset { .. })).count();
    let all_direct = direct == parts.presets.len();
    let presets = |room: usize| if all_direct && direct <= room { direct } else { direct.min(room.saturating_sub(1)) };
    let taken = |shown: usize| shown + usize::from(shown < parts.presets.len());
    // Ưu tiên bày công cụ nếu vẫn còn chỗ cho vài định dạng đầu danh sách.
    let few = presets(room.saturating_sub(tools));
    if taken(few) + tools <= room && few >= direct.min(3) {
        return (few, true);
    }
    (presets(room - usize::from(tools > 0)), false)
}

/// Menu chuột phải cho vùng chọn này, không bao giờ quá [`LIMIT`] dòng. Chưa biết vùng chọn thì chỉ có những mục tự ẩn được.
pub fn explorer(settings: &Settings, selection: Option<&Selection>) -> Vec<Entry> {
    let Some(selection) = selection else {
        let groups = Group::ALL.map(Entry::Group);
        return [Entry::View, Entry::FileManager, Entry::Cut, Entry::Merge].into_iter().chain(groups).chain([Entry::Rename, Entry::Separator, Entry::Configure]).collect();
    };
    let parts = parts(settings, selection);
    let (presets, tools_in_sight) = layout(&parts, selection);
    let mut menu = Vec::new();
    if selection.folders == 0 {
        menu.push(Entry::View);
    } else if selection.files == 0 && selection.folders <= 2 {
        menu.push(Entry::FileManager);
    }
    if parts.chosen.len() > CHOSEN { menu.push(Entry::Group(Group::Chosen)) } else { menu.extend(parts.chosen) }
    menu.push(Entry::Separator);
    let more = presets < parts.presets.len();
    menu.extend(parts.presets.into_iter().filter(|p| matches!(p, Entry::Preset { .. })).take(presets));
    if more {
        menu.push(Entry::Group(Group::Formats));
    }
    if selection.folders == 0 && can_cut(&selection.extensions) {
        menu.push(Entry::Cut);
        if selection.files > 1 {
            menu.push(Entry::Merge);
        }
    }
    if !matches!(menu.last(), Some(Entry::Separator)) {
        menu.push(Entry::Separator);
    }
    if tools_in_sight {
        menu.extend(parts.special.into_iter().map(Entry::Tool));
    } else if !parts.special.is_empty() {
        menu.push(Entry::Group(Group::Tools));
    }
    if !parts.general.is_empty() {
        menu.push(Entry::Group(Group::General));
    }
    menu.extend([Entry::Rename, Entry::Configure]);
    menu
}

/// Những gì nằm trong một nhóm; định dạng đã có sẵn trong menu thì không lặp lại.
pub fn inside(settings: &Settings, selection: &Selection, group: Group) -> Vec<Entry> {
    let parts = parts(settings, selection);
    match group {
        Group::Chosen => parts.chosen,
        Group::Tools => parts.special.into_iter().map(Entry::Tool).collect(),
        Group::General => parts.general.into_iter().map(Entry::Tool).collect(),
        Group::Formats => {
            let (mut shown, _) = layout(&parts, selection);
            let rest = parts.presets.into_iter().filter(|p| {
                let skip = shown > 0 && matches!(p, Entry::Preset { .. });
                shown -= usize::from(skip);
                !skip
            });
            let mut rest: Vec<Entry> = rest.collect();
            // Chỉ có một thư mục thì vào thẳng trong đó.
            if let [Entry::Folder { children, .. }] = &mut rest[..] {
                rest = std::mem::take(children);
            }
            rest
        }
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

    fn presets_of(entries: &[Entry]) -> Vec<String> {
        let mut names = Vec::new();
        for entry in entries {
            match entry {
                Entry::Preset { full_name, .. } => names.push(full_name.clone()),
                Entry::Folder { children, .. } => names.extend(presets_of(children)),
                _ => {}
            }
        }
        names
    }

    #[test]
    fn one_level_within_the_limit_and_nothing_lost() {
        let mut settings = Settings::defaults();
        let mut kinds: Vec<String> = settings.presets.iter().flat_map(|p| p.input_types.clone()).collect();
        kinds.extend(["txt", "xlsx", "zip", "srt", "unknown", ""].map(String::from));
        kinds.sort();
        kinds.dedup();
        for pins in 0..4 {
            for (files, folders) in [(1, 0), (2, 0), (0, 1), (0, 2), (0, 3), (1, 1)] {
                for kind in &kinds {
                    let selection = Selection { extensions: if files > 0 { vec![kind.clone()] } else { vec![] }, files, folders };
                    let menu = explorer(&settings, Some(&selection));
                    assert!(menu.len() <= LIMIT, "{kind} {files} {folders}: {}", menu.len());
                    assert!(!menu.iter().any(|e| matches!(e, Entry::Folder { .. })));
                    assert!(!menu.windows(2).any(|w| matches!(w, [Entry::Separator, Entry::Separator])), "{kind}");
                    let has = |group| menu.iter().any(|e| matches!(e, Entry::Group(g) if *g == group));
                    // Mọi preset và công cụ hợp với file đều tới được, mỗi thứ một chỗ.
                    let mut names = presets_of(&menu);
                    let rest = presets_of(&inside(&settings, &selection, Group::Formats));
                    assert_eq!(has(Group::Formats), !rest.is_empty(), "{kind}");
                    names.extend(rest);
                    let mut expected = presets_of(&parts(&settings, &selection).presets);
                    names.sort();
                    expected.sort();
                    assert_eq!(names, expected, "{kind}");
                    let (special, general) = tools::matching(&selection);
                    assert_eq!(has(Group::General), !general.is_empty());
                    assert!(has(Group::Tools) || special.iter().all(|t| menu.iter().any(|e| matches!(e, Entry::Tool(x) if x.id == t.id))), "{kind}");
                }
            }
            settings.pin(["strip-metadata", "loudness", "qr", "zip"][pins], true);
            settings.recipes.push(settings.recipes[0].clone());
        }
        assert!(explorer(&settings, None).len() <= LIMIT);
        assert!(Group::ALL.iter().all(|g| Group::from_key(g.key()) == Some(*g)));
    }
}
