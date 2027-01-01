//! Menu thật ở con trỏ cho một nhóm của menu chuột phải, vì Explorer chỉ hiện được một cấp menu con.

use std::path::{Path, PathBuf};

use fc_capture::screen::{self, Rect};
use fc_capture::tools::Menu;
use fc_capture::window::Window;
use fc_model::Settings;
use fc_model::menu::{self, Entry, Group};
use fc_model::tools::Selection;
use windows::Win32::UI::WindowsAndMessaging::{WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP};

use crate::cli::Action;

/// Dựng menu; `choices` nhận mục ứng với từng mã, mã 1 là phần tử đầu.
fn fill(menu: &Menu, entries: Vec<Entry>, choices: &mut Vec<Entry>) {
    let mut add = |menu: &Menu, title: String, entry: Entry| {
        choices.push(entry);
        menu.item(choices.len(), &title, false);
    };
    let mut folders = Vec::new();
    for entry in entries {
        match entry {
            Entry::Preset { name, enabled: false, .. } => menu.label(&name),
            Entry::Preset { ref name, .. } => add(menu, name.clone(), entry),
            Entry::Tool(tool) => add(menu, tool.name().to_owned(), entry),
            Entry::Recipe(ref recipe) => add(menu, recipe.title().to_owned(), entry),
            Entry::Folder { name, children } => folders.push((name, children)),
            _ => {}
        }
    }
    for (name, children) in folders {
        let inner = Menu::new();
        fill(&inner, children, choices);
        menu.submenu(&name, inner);
    }
}

fn action(entry: Entry, files: Vec<PathBuf>) -> Option<Action> {
    Some(match entry {
        Entry::Preset { full_name, .. } => Action::Convert { preset: full_name, files, folder: None },
        Entry::Tool(tool) => Action::Tool { id: tool.id.to_owned(), files, values: Vec::new() },
        Entry::Recipe(recipe) => Action::Recipe { name: recipe.name, files, folder: None },
        _ => return None,
    })
}

/// Hiện menu và chờ người dùng chọn. `None` nếu họ bỏ qua.
pub fn choose(settings: &Settings, group: Group, files: Vec<PathBuf>) -> Option<Action> {
    let absolute: Vec<&Path> = files.iter().map(PathBuf::as_path).collect();
    let menu = Menu::new();
    let mut choices = Vec::new();
    fill(&menu, menu::inside(settings, &Selection::of(&absolute), group), &mut choices);
    screen::enable_dpi_awareness();
    // Menu cần một cửa sổ đứng tên; cửa sổ này không bao giờ hiện.
    let owner = Window::new("CtrlAltKitMenu", WS_EX_TOOLWINDOW | WS_EX_TOPMOST, WS_POPUP, Rect::new(0, 0, 1, 1), |_, _, _, _| None).ok()?;
    let chosen = menu.show(owner.0);
    drop(owner);
    choices.into_iter().nth(chosen.checked_sub(1)?).and_then(|entry| action(entry, files))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_choice_runs_something() {
        let settings = Settings::defaults();
        for (name, group) in [("a.mp4", Group::Formats), ("a.mp4", Group::Tools), ("a.png", Group::Formats), ("a.pdf", Group::General)] {
            let files = vec![PathBuf::from(name)];
            let mut choices = Vec::new();
            fill(&Menu::new(), menu::inside(&settings, &Selection::of(&files), group), &mut choices);
            assert!(choices.len() > 3, "{name}: {}", choices.len());
            assert!(choices.into_iter().all(|entry| action(entry, files.clone()).is_some()));
        }
    }
}
