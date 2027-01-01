//! So hai thư mục và làm cho chúng giống nhau.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use anyhow::{Result, bail};

use crate::list::{Item, matches};
use crate::transfer::{Progress, Report, copy_file};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum State {
    Same,
    LeftNewer,
    RightNewer,
    /// Cùng giờ mà khác nội dung hoặc dung lượng.
    Different,
    OnlyLeft,
    OnlyRight,
}

/// Việc sẽ làm với một cặp file.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    Nothing,
    ToRight,
    ToLeft,
    DeleteLeft,
    DeleteRight,
}

#[derive(Clone, Debug)]
pub struct Pair {
    /// Đường dẫn tính từ thư mục gốc, viết bằng "/".
    pub name: String,
    pub left: Option<Item>,
    pub right: Option<Item>,
    pub state: State,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Options {
    pub subfolders: bool,
    /// Đọc và so từng byte, thay vì chỉ so dung lượng và giờ sửa.
    pub contents: bool,
}

/// Ổ FAT chỉ ghi giờ tới 2 giây.
const TOLERANCE: Duration = Duration::from_secs(2);

fn newer(a: Option<SystemTime>, b: Option<SystemTime>) -> Option<bool> {
    let (a, b) = (a?, b?);
    if a > b + TOLERANCE {
        Some(true)
    } else if b > a + TOLERANCE {
        Some(false)
    } else {
        None
    }
}

pub fn same_contents(a: &Path, b: &Path, progress: &Progress) -> Result<bool> {
    let (mut a, mut b) = (File::open(a)?, File::open(b)?);
    if a.metadata()?.len() != b.metadata()?.len() {
        return Ok(false);
    }
    let (mut one, mut two) = (vec![0; 1 << 20], vec![0; 1 << 20]);
    loop {
        if progress.is_canceled() {
            bail!("canceled");
        }
        let count = a.read(&mut one)?;
        if count == 0 {
            return Ok(true);
        }
        b.read_exact(&mut two[..count])?;
        if one[..count] != two[..count] {
            return Ok(false);
        }
    }
}

fn collect(root: &Path, folder: &Path, filter: &str, deep: bool, progress: &Progress, found: &mut BTreeMap<String, Item>) -> Result<()> {
    for item in crate::list(folder)? {
        if progress.is_canceled() {
            bail!("canceled");
        }
        if item.folder {
            if deep && !item.link {
                collect(root, &item.path, filter, deep, progress, found)?;
            }
        } else if matches(&item.name, filter) {
            let name = item.path.strip_prefix(root).unwrap_or(&item.path).to_string_lossy().replace('\\', "/");
            found.insert(name, item);
        }
    }
    Ok(())
}

/// Chỉ so file; thư mục trống không được tính.
pub fn compare(left: &Path, right: &Path, filter: &str, options: Options, progress: &Progress) -> Result<Vec<Pair>> {
    let (mut ours, mut theirs) = (BTreeMap::new(), BTreeMap::new());
    collect(left, left, filter, options.subfolders, progress, &mut ours)?;
    collect(right, right, filter, options.subfolders, progress, &mut theirs)?;
    // Windows không phân biệt hoa thường, nên "A.txt" và "a.txt" là một cặp.
    let mut theirs: BTreeMap<String, (String, Item)> = theirs.into_iter().map(|(name, item)| (name.to_lowercase(), (name, item))).collect();
    let mut pairs = Vec::new();
    for (name, a) in ours {
        progress.start(&a.path);
        let b = theirs.remove(&name.to_lowercase()).map(|(_, b)| b);
        let state = match &b {
            None => State::OnlyLeft,
            Some(b) => {
                let differs = a.size != b.size || options.contents && !same_contents(&a.path, &b.path, progress)?;
                match newer(a.modified, b.modified) {
                    _ if options.contents && !differs => State::Same,
                    Some(true) => State::LeftNewer,
                    Some(false) => State::RightNewer,
                    None if differs => State::Different,
                    None => State::Same,
                }
            }
        };
        pairs.push(Pair { name, left: Some(a), right: b, state });
    }
    pairs.extend(theirs.into_values().map(|(name, b)| Pair { name, left: None, right: Some(b), state: State::OnlyRight }));
    pairs.sort_by(|a, b| fc_tools::system::natural_order(Path::new(&a.name), Path::new(&b.name)));
    Ok(pairs)
}

/// Gợi ý: bản mới đè bản cũ. `mirror`: làm bên phải giống hệt bên trái, kể cả xoá file thừa.
pub fn suggest(state: State, mirror: bool) -> Action {
    match state {
        State::Same | State::Different if !mirror => Action::Nothing,
        State::Same => Action::Nothing,
        State::OnlyRight if mirror => Action::DeleteRight,
        State::LeftNewer | State::OnlyLeft => Action::ToRight,
        State::RightNewer | State::Different if mirror => Action::ToRight,
        State::RightNewer | State::OnlyRight | State::Different => Action::ToLeft,
    }
}

/// Làm những việc đã chọn. File bị xoá đi vào Thùng rác.
pub fn apply(left: &Path, right: &Path, work: &[(String, Action)], progress: &Progress) -> Report {
    use std::sync::atomic::Ordering;
    let path = |root: &Path, name: &str| -> PathBuf { name.split('/').fold(root.to_owned(), |p, part| p.join(part)) };
    let size = |p: PathBuf| p.metadata().map_or(0, |m| m.len());
    let total = work.iter().map(|(name, action)| match action {
        Action::ToRight => size(path(left, name)),
        Action::ToLeft => size(path(right, name)),
        _ => 0,
    });
    progress.total.store(total.sum(), Ordering::Relaxed);
    let mut report = Report::default();
    for (name, action) in work {
        if progress.is_canceled() {
            report.canceled = true;
            break;
        }
        let (a, b) = (path(left, name), path(right, name));
        let put = |from: &Path, to: &Path| -> Result<()> {
            progress.start(from);
            if let Some(folder) = to.parent() {
                std::fs::create_dir_all(folder)?;
            }
            copy_file(from, to, progress)
        };
        let result = match action {
            Action::Nothing => continue,
            Action::ToRight => put(&a, &b),
            Action::ToLeft => put(&b, &a),
            Action::DeleteLeft => fc_engine::platform::recycle(&a),
            Action::DeleteRight => fc_engine::platform::recycle(&b),
        };
        match result {
            Ok(()) => report.done += 1,
            Err(_) if progress.is_canceled() => {}
            Err(error) => report.errors.push(format!("{name}: {error:#}")),
        }
    }
    report
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{contents, tree};

    #[test]
    fn comparing_and_synchronizing() {
        let folder = tree(&["l/same.txt", "l/new.txt", "l/old.txt", "l/sub/only.txt", "l/skip.log", "r/extra.txt", "r/sub/"]);
        let (left, right) = (folder.path().join("l"), folder.path().join("r"));
        for name in ["same.txt", "new.txt", "old.txt"] {
            std::fs::write(right.join(name.to_uppercase()), format!("l/{name}")).unwrap();
        }
        let age = |path: PathBuf, seconds: u64| {
            let time = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000 + seconds);
            std::fs::OpenOptions::new().write(true).open(path).unwrap().set_modified(time).unwrap();
        };
        for (name, a, b) in [("same.txt", 0, 1), ("new.txt", 50, 0), ("old.txt", 0, 50)] {
            age(left.join(name), a);
            age(right.join(name), b);
        }
        std::fs::write(left.join("new.txt"), "mới").unwrap();
        age(left.join("new.txt"), 50);
        let run = |options| {
            let pairs = compare(&left, &right, "*.txt", options, &Progress::default()).unwrap();
            pairs.into_iter().map(|p| (p.name, p.state)).collect::<Vec<_>>()
        };
        let deep = Options { subfolders: true, contents: false };
        let found = run(deep);
        let expected = [("extra.txt", State::OnlyRight), ("new.txt", State::LeftNewer), ("old.txt", State::RightNewer), ("same.txt", State::Same), ("sub/only.txt", State::OnlyLeft)];
        assert_eq!(found, expected.map(|(n, s)| (n.to_owned(), s)));
        // So nội dung thì giờ khác mà chữ giống vẫn là giống.
        assert!(run(Options { subfolders: false, contents: true }).contains(&("old.txt".into(), State::Same)));

        let work: Vec<_> = found.iter().map(|(name, state)| (name.clone(), suggest(*state, false))).collect();
        let report = apply(&left, &right, &work, &Progress::default());
        assert_eq!((report.done, report.errors.len()), (4, 0), "{report:?}");
        assert!(run(deep).iter().all(|(_, state)| *state == State::Same));
        assert!(contents(&right).iter().any(|c| c.eq_ignore_ascii_case("new.txt=mới")) && left.join("extra.txt").exists());
    }

    #[test]
    fn mirroring_removes_what_is_extra() {
        assert_eq!(suggest(State::OnlyRight, true), Action::DeleteRight);
        assert_eq!(suggest(State::RightNewer, true), Action::ToRight);
        assert_eq!(suggest(State::Different, false), Action::Nothing);
        assert_eq!(suggest(State::Same, true), Action::Nothing);
    }
}
