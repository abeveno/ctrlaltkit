//! Lấy file ra khỏi file nén vào một thư mục đã có đồ, và duyệt bên trong nó như một thư mục.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

use anyhow::Result;
use fc_model::lang::tr;
use fc_tools::archive::{Listing, unpack};

use crate::list::Item;
use crate::transfer::{Ask, Progress, Report, move_to};

/// Những mục nằm ngay trong thư mục `inside` của file nén. Có file nén không ghi thư mục nên phải suy ra từ đường dẫn.
pub fn list_inside(archive: &Path, listing: &Listing, inside: &[String]) -> Vec<Item> {
    let base = inside.iter().fold(archive.to_owned(), |path, part| path.join(part));
    let mut found: BTreeMap<&str, Item> = BTreeMap::new();
    for member in &listing.items {
        let Some(rest) = member.path.strip_prefix(inside) else { continue };
        let Some(name) = rest.first() else { continue };
        let direct = rest.len() == 1;
        let folder = !direct || member.folder;
        let item = found.entry(name).or_insert_with(|| Item { path: base.join(name), name: name.clone(), folder, link: false, hidden: false, size: None, modified: None });
        item.folder |= folder;
        if direct {
            item.modified = member.modified;
            item.size = member.size.filter(|_| !member.folder);
        }
        if item.folder {
            item.size = None;
        }
    }
    found.into_values().collect()
}

/// Chép các mục ra `folder`; `only` trống là lấy hết. Giải nén vào một thư mục nháp cạnh nơi đến rồi mới chuyển sang, nên
/// hỏi trùng tên như khi chép thường và không bao giờ đè lên file đang có khi giải nén dở.
pub fn extract(archive: &Path, only: &[Vec<String>], password: &str, folder: &Path, progress: &Progress, ask: Ask) -> Report {
    let mut report = Report::default();
    let result = (|| -> Result<()> {
        std::fs::create_dir_all(folder)?;
        let name = fc_engine::platform::temporary_file("unpack");
        let draft = Draft(folder.join(name.file_name().unwrap_or_default()));
        std::fs::create_dir(&draft.0)?;
        progress.start(archive);
        progress.unpacking.store(true, Ordering::Relaxed);
        let errors = unpack(archive, only, password, &draft.0, &progress.control);
        progress.unpacking.store(false, Ordering::Relaxed);
        let mut errors = errors?;
        let sources: Vec<PathBuf> = if only.is_empty() {
            std::fs::read_dir(&draft.0)?.flatten().map(|e| e.path()).collect()
        } else {
            // Mục đã chọn mà không có sau khi giải nén thì phải báo, không thì người dùng tưởng là đã xong.
            let (found, missing): (Vec<_>, Vec<_>) = only.iter().map(|m| (m, m.iter().fold(draft.0.clone(), |path, part| path.join(part)))).partition(|(_, p)| p.symlink_metadata().is_ok());
            let names = missing.iter().map(|(m, _)| m.join("/")).filter(|name| !errors.iter().any(|e| e.starts_with(name.as_str()))).collect::<Vec<_>>();
            errors.extend(names.iter().map(|name| format!("{} {name}", tr("Not found:", "Không tìm thấy:"))));
            found.into_iter().map(|(_, p)| p).collect()
        };
        report = move_to(&sources, folder, None, progress, ask);
        report.errors.extend(errors);
        Ok(())
    })();
    report.canceled = progress.is_canceled();
    if let (Err(error), false) = (result, report.canceled) {
        report.errors.push(format!("{}: {error:#}", archive.display()));
    }
    report
}

/// Thư mục nháp do chính ta tạo; xoá khi xong dù thành hay bại.
struct Draft(PathBuf);

impl Drop for Draft {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{contents, tree};
    use crate::transfer::Choice;

    #[test]
    fn taking_files_out() {
        let folder = tree(&["src/a.txt", "src/sub/b.txt", "src/sub/c.txt", "to/b.txt"]);
        let root = folder.path();
        let archive = root.join("x.tar");
        // tar có sẵn trong cả Windows 10 lẫn macOS.
        let tar = if cfg!(windows) { r"C:\Windows\System32\tar.exe" } else { "/usr/bin/tar" };
        assert!(std::process::Command::new(tar).arg("-cf").arg(&archive).arg("-C").arg(root.join("src")).args(["a.txt", "sub"]).status().unwrap().success());
        let listing = fc_tools::archive::list(&archive, "").unwrap();
        let names = |inside: &[String]| list_inside(&archive, &listing, inside).into_iter().map(|i| (i.name, i.folder)).collect::<Vec<_>>();
        assert_eq!(names(&[]), [("a.txt".to_owned(), false), ("sub".to_owned(), true)]);
        assert_eq!(names(&["sub".into()]), [("b.txt".to_owned(), false), ("c.txt".to_owned(), false)]);

        let only = [vec!["sub".to_owned(), "b.txt".to_owned()]];
        let to = root.join("to");
        let report = extract(&archive, &only, "", &to, &Progress::default(), &|_| (Choice::Skip, false));
        assert_eq!((report.skipped, contents(&to)), (1, vec!["b.txt=to/b.txt".to_owned()]), "{report:?}");
        let report = extract(&archive, &[vec!["mất.txt".to_owned()]], "", &to, &Progress::default(), &|_| (Choice::Skip, false));
        assert!(report.errors.len() == 1 && report.errors[0].contains("mất.txt"), "{report:?}");
        let report = extract(&archive, &[], "", &to, &Progress::default(), &|_| (Choice::Replace, false));
        assert!(report.errors.is_empty(), "{report:?}");
        assert_eq!(contents(&to), ["a.txt=src/a.txt", "b.txt=to/b.txt", "sub/", "sub/b.txt=src/sub/b.txt", "sub/c.txt=src/sub/c.txt"]);
    }
}
