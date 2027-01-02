//! Chép, chuyển và xoá.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use anyhow::{Context, Result, bail};
use fc_engine::platform;
use fc_model::lang::tr;
use fc_tools::output::{readable_size, unused};

use crate::system;

/// Tiến độ của một việc, đọc được từ luồng khác.
#[derive(Default)]
pub struct Progress {
    pub total: AtomicU64,
    pub done: AtomicU64,
    pub canceled: AtomicBool,
    current: Mutex<PathBuf>,
    /// Đang giải nén: tiến độ và lệnh huỷ đi qua `control`.
    pub(crate) unpacking: AtomicBool,
    pub(crate) control: fc_tools::Control,
}

impl Progress {
    pub fn cancel(&self) {
        self.canceled.store(true, Ordering::Relaxed);
        self.control.cancel();
    }

    pub fn is_canceled(&self) -> bool {
        self.canceled.load(Ordering::Relaxed)
    }

    pub fn current(&self) -> PathBuf {
        self.current.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn start(&self, path: &Path) {
        *self.current.lock().unwrap_or_else(|e| e.into_inner()) = path.to_owned();
    }

    pub fn add(&self, bytes: u64) {
        self.done.fetch_add(bytes, Ordering::Relaxed);
    }

    /// Từ 0 tới 1.
    pub fn share(&self) -> f32 {
        if self.unpacking.load(Ordering::Relaxed) {
            return self.control.progress();
        }
        let total = self.total.load(Ordering::Relaxed);
        if total == 0 { 0.0 } else { (self.done.load(Ordering::Relaxed) as f64 / total as f64).min(1.0) as f32 }
    }
}

/// Nơi đến đã có file cùng tên.
#[derive(Clone, Debug, PartialEq)]
pub struct Clash {
    pub from: PathBuf,
    pub to: PathBuf,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Choice {
    Replace,
    /// Chỉ thay khi file mới hơn bản đang có.
    ReplaceOlder,
    Skip,
    /// Giữ cả hai, file mới mang số thứ tự.
    KeepBoth,
    Cancel,
}

#[derive(Debug, Default, PartialEq)]
pub struct Report {
    pub done: usize,
    pub skipped: usize,
    pub errors: Vec<String>,
    pub canceled: bool,
}

/// Hỏi người dùng khi trùng tên; giá trị thứ hai là "áp dụng cho mọi lần sau".
pub type Ask<'a> = &'a dyn Fn(&Clash) -> (Choice, bool);

struct Work<'a> {
    progress: &'a Progress,
    ask: Ask<'a>,
    always: Option<Choice>,
    moving: bool,
    report: Report,
}

fn is_link(path: &Path) -> bool {
    path.symlink_metadata().is_ok_and(|m| m.file_type().is_symlink())
}

/// Có thật, kể cả khi là liên kết hỏng.
fn is_there(path: &Path) -> bool {
    path.symlink_metadata().is_ok()
}

/// Dung lượng của cả cây, không tính những gì nằm sau liên kết.
pub fn size_of(path: &Path, progress: &Progress) -> u64 {
    let Ok(metadata) = path.symlink_metadata() else { return 0 };
    if !metadata.is_dir() {
        return if metadata.file_type().is_symlink() { 0 } else { metadata.len() };
    }
    let mut size = 0;
    for entry in std::fs::read_dir(path).into_iter().flatten().flatten() {
        if progress.is_canceled() {
            break;
        }
        size += match entry.metadata() {
            Ok(m) if m.is_dir() => size_of(&entry.path(), progress),
            Ok(m) if m.is_file() => m.len(),
            _ => 0,
        };
    }
    size
}

/// Đường dẫn thật, để biết hai đường dẫn viết khác nhau có phải là một không.
fn real(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| std::path::absolute(path).unwrap_or_else(|_| path.to_owned()))
}

/// Cùng một mục trên đĩa. Liên kết không phải là nơi nó trỏ tới: coi chúng là một thì đổi tên liên kết sẽ đè mất file thật.
pub fn same_place(a: &Path, b: &Path) -> bool {
    if !is_link(a) && !is_link(b) {
        return real(a) == real(b);
    }
    let parts = |path: &Path| Some((real(path.parent()?), path.file_name()?.to_os_string()));
    let (Some((a, one)), Some((b, two))) = (parts(a), parts(b)) else { return false };
    a == b && (one == two || one.to_string_lossy().to_lowercase() == two.to_string_lossy().to_lowercase() && folds_case(&a))
}

/// Thư mục này có coi "A.txt" và "a.txt" là một không. Ổ của Linux thì không, nhưng USB cắm vào đó thì có.
pub fn folds_case(folder: &Path) -> bool {
    #[cfg(windows)]
    let folds = {
        let _ = folder;
        true
    };
    // Thử gọi một mục có sẵn bằng tên đảo hoa thường.
    #[cfg(unix)]
    let folds = {
        use std::os::unix::fs::MetadataExt;
        let swapped = |name: &str| name.chars().map(|c| if c.is_ascii_lowercase() { c.to_ascii_uppercase() } else { c.to_ascii_lowercase() }).collect::<String>();
        let id = |path: &Path| path.symlink_metadata().ok().map(|m| (m.dev(), m.ino()));
        let names = std::fs::read_dir(folder).into_iter().flatten().flatten().filter_map(|e| e.file_name().into_string().ok());
        let found = names.map(|name| (swapped(&name), name)).find(|(other, name)| other != name);
        found.map_or(cfg!(target_os = "macos"), |(other, name)| id(&folder.join(name)).is_some_and(|i| id(&folder.join(other)) == Some(i)))
    };
    folds
}

/// Chép vào `folder`. `name` chỉ dùng khi chép một mục và muốn đổi tên luôn.
pub fn copy(sources: &[PathBuf], folder: &Path, name: Option<&str>, progress: &Progress, ask: Ask) -> Report {
    transfer(sources, folder, name, progress, ask, false)
}

/// Chuyển vào `folder`; cùng ổ đĩa thì chỉ đổi chỗ, khác ổ thì chép xong mới xoá bản cũ.
pub fn move_to(sources: &[PathBuf], folder: &Path, name: Option<&str>, progress: &Progress, ask: Ask) -> Report {
    transfer(sources, folder, name, progress, ask, true)
}

fn transfer(sources: &[PathBuf], folder: &Path, name: Option<&str>, progress: &Progress, ask: Ask, moving: bool) -> Report {
    let mut work = Work { progress, ask, always: None, moving, report: Report::default() };
    if let Err(error) = work.run(sources, folder, name.filter(|_| sources.len() == 1)) {
        work.report.errors.push(format!("{error:#}"));
    }
    work.report.canceled = progress.is_canceled();
    work.report
}

impl Work<'_> {
    fn run(&mut self, sources: &[PathBuf], folder: &Path, name: Option<&str>) -> Result<()> {
        std::fs::create_dir_all(folder).with_context(|| folder.display().to_string())?;
        let total: u64 = sources.iter().map(|s| size_of(s, self.progress)).sum();
        self.progress.total.store(total, Ordering::Relaxed);
        let stays = self.moving && sources.iter().all(|s| system::same_drive(s, folder));
        if let Some(free) = fc_tools::system::free_space(folder).filter(|f| !stays && *f < total) {
            let need = tr("Not enough room on the target drive: needs", "Ổ đĩa đích không đủ chỗ: cần");
            bail!("{need} {}, {} {}", readable_size(total), tr("has", "còn"), readable_size(free));
        }
        let inside = real(folder);
        for source in sources {
            if self.progress.is_canceled() {
                break;
            }
            let Some(own) = source.file_name() else {
                self.fail(source, tr("A whole drive cannot be copied this way.", "Không chép nguyên cả ổ đĩa theo cách này được."));
                continue;
            };
            let mut target = folder.join(name.map_or(own, std::ffi::OsStr::new));
            if !is_link(source) && source.is_dir() && inside.starts_with(real(source)) && !same_place(source, &target) {
                self.fail(source, tr("A folder cannot be put inside itself.", "Không đưa được một thư mục vào trong chính nó."));
                continue;
            }
            if is_there(&target) && same_place(source, &target) {
                // Chép ngay tại chỗ là muốn có thêm một bản; chuyển tại chỗ thì không có gì để làm, trừ khi đổi hoa thường.
                if !self.moving {
                    target = unused(target);
                } else if source.file_name() == target.file_name() {
                    self.report.skipped += 1;
                    continue;
                }
            }
            self.entry(source, &target);
        }
        Ok(())
    }

    fn fail(&mut self, path: &Path, reason: impl std::fmt::Display) {
        self.report.errors.push(format!("{}: {reason}", path.display()));
    }

    fn entry(&mut self, source: &Path, target: &Path) {
        if self.progress.is_canceled() {
            return;
        }
        self.progress.start(source);
        let result = self.try_entry(source, target);
        if let Err(error) = result {
            if !self.progress.is_canceled() {
                self.fail(source, format!("{error:#}"));
            }
        }
    }

    fn try_entry(&mut self, source: &Path, target: &Path) -> Result<()> {
        let metadata = source.symlink_metadata()?;
        let occupied = is_there(target) && !same_place(source, target);
        if self.moving && !occupied {
            // Đổi chỗ trong cùng một ổ là tức thì, và mang theo được cả liên kết.
            let size = size_of(source, self.progress);
            match std::fs::rename(source, target) {
                Ok(()) => {
                    self.progress.add(size);
                    self.report.done += 1;
                    return Ok(());
                }
                Err(error) if error.kind() == std::io::ErrorKind::CrossesDevices => {}
                Err(error) => return Err(error.into()),
            }
        }
        if metadata.file_type().is_symlink() {
            bail!("{}", tr("This is a link to another place and was not copied.", "Đây là liên kết tới nơi khác nên không được chép."));
        }
        if metadata.is_dir() { self.folder(source, target, occupied) } else { self.file(source, target, metadata.len(), occupied) }
    }

    fn folder(&mut self, source: &Path, target: &Path, occupied: bool) -> Result<()> {
        if occupied && !target.is_dir() {
            bail!("{}", tr("There is already a file with this name.", "Đã có file mang tên này."));
        }
        // Ở đích là một liên kết trỏ về chính thư mục nguồn.
        if occupied && real(source) == real(target) {
            bail!("{}", tr("A folder cannot be put inside itself.", "Không đưa được một thư mục vào trong chính nó."));
        }
        let failed = self.report.errors.len() + self.report.skipped;
        if !occupied {
            std::fs::create_dir(target)?;
        }
        // Đọc hết danh sách trước, kẻo lại gặp chính những gì vừa chép vào.
        let entries: Vec<PathBuf> = std::fs::read_dir(source)?.map(|e| e.map(|e| e.path())).collect::<std::io::Result<_>>()?;
        for path in entries {
            if let Some(name) = path.file_name() {
                self.entry(&path, &target.join(name));
            }
        }
        if let Ok(metadata) = source.metadata() {
            let _ = system::copy_folder_times(&metadata, target);
        }
        // Còn gì sót lại thì giữ thư mục nguồn; `remove_dir` cũng từ chối thư mục chưa trống.
        if self.moving && !self.progress.is_canceled() && failed == self.report.errors.len() + self.report.skipped {
            std::fs::remove_dir(source)?;
        }
        self.report.done += usize::from(!occupied);
        Ok(())
    }

    fn file(&mut self, source: &Path, target: &Path, size: u64, occupied: bool) -> Result<()> {
        let mut target = target.to_owned();
        if occupied {
            if target.is_dir() {
                bail!("{}", tr("There is already a folder with this name.", "Đã có thư mục mang tên này."));
            }
            let clash = Clash { from: source.to_owned(), to: target.clone() };
            let choice = self.always.unwrap_or_else(|| {
                let (choice, always) = (self.ask)(&clash);
                self.always = always.then_some(choice);
                choice
            });
            let time = |p: &Path| p.metadata().and_then(|m| m.modified()).ok();
            match choice {
                Choice::Replace => {}
                Choice::ReplaceOlder if time(source) > time(&target) => {}
                Choice::Skip | Choice::ReplaceOlder => {
                    self.report.skipped += 1;
                    self.progress.add(size);
                    return Ok(());
                }
                Choice::KeepBoth => target = unused(target),
                Choice::Cancel => {
                    self.progress.cancel();
                    return Ok(());
                }
            }
        }
        if self.moving {
            match std::fs::rename(source, &target) {
                Ok(()) => {
                    self.progress.add(size);
                    self.report.done += 1;
                    return Ok(());
                }
                Err(error) if error.kind() == std::io::ErrorKind::CrossesDevices => {}
                Err(error) => return Err(error.into()),
            }
        }
        copy_file(source, &target, self.progress)?;
        if self.moving {
            let copied = target.metadata()?.len();
            if copied != source.metadata()?.len() {
                bail!("{}", tr("The copy is incomplete, so the original was kept.", "Bản chép chưa đủ nên bản gốc được giữ lại."));
            }
            std::fs::remove_file(source)?;
        }
        self.report.done += 1;
        Ok(())
    }
}

/// Chép một file, thay bản đang có. Bản cũ chỉ mất khi bản mới đã nằm trọn trên đĩa.
pub fn copy_file(source: &Path, target: &Path, progress: &Progress) -> Result<()> {
    let folder = target.parent().context("")?;
    let name = platform::temporary_file("part");
    let draft = folder.join(name.file_name().context("")?);
    let result = system::copy_file(source, &draft, progress).and_then(|()| std::fs::rename(&draft, target));
    if result.is_err() {
        let _ = std::fs::remove_file(&draft);
    }
    Ok(result?)
}

/// Xoá. `forever`: xoá hẳn thay vì bỏ vào Thùng rác.
pub fn delete(paths: &[PathBuf], forever: bool, progress: &Progress) -> Report {
    let mut report = Report::default();
    progress.total.store(paths.len() as u64, Ordering::Relaxed);
    for path in paths {
        if progress.is_canceled() {
            report.canceled = true;
            break;
        }
        progress.start(path);
        let result = if forever { delete_forever(path) } else { platform::recycle(path) };
        match result {
            Ok(()) => report.done += 1,
            Err(error) => report.errors.push(format!("{}: {error:#}", path.display())),
        }
        progress.add(1);
    }
    report
}

/// Gốc ổ đĩa, đường dẫn tương đối hay có ".." thì không bao giờ được xoá hẳn.
fn may_delete(path: &Path) -> bool {
    use std::path::Component;
    path.is_absolute() && path.file_name().is_some() && !path.components().any(|c| matches!(c, Component::ParentDir))
}

fn delete_forever(path: &Path) -> Result<()> {
    if !may_delete(path) {
        bail!("{}", tr("A whole drive is never deleted.", "Không bao giờ xoá cả ổ đĩa."));
    }
    let metadata = path.symlink_metadata()?;
    if metadata.file_type().is_symlink() {
        // Chỉ gỡ liên kết, không đụng tới nơi nó trỏ tới.
        return Ok(std::fs::remove_file(path).or_else(|_| std::fs::remove_dir(path))?);
    }
    if metadata.is_dir() { std::fs::remove_dir_all(path)? } else { std::fs::remove_file(path)? }
    Ok(())
}

pub fn is_good_name(name: &str) -> bool {
    !name.trim().is_empty() && !name.contains(['\\', '/', ':', '*', '?', '"', '<', '>', '|']) && !name.ends_with([' ', '.']) && !name.chars().any(char::is_control)
}

/// Tạo thư mục; "a\b\c" tạo cả ba. Nhiều thư mục cách nhau bằng "|".
pub fn create_folder(parent: &Path, names: &str) -> Result<PathBuf> {
    let mut first = None;
    for path in names.split('|').map(str::trim).filter(|n| !n.is_empty()) {
        let parts: Vec<&str> = path.split(['\\', '/']).filter(|p| !p.is_empty()).collect();
        if parts.is_empty() || !parts.iter().all(|p| is_good_name(p)) {
            bail!("{} {path}", tr("This name cannot be used:", "Tên này không dùng được:"));
        }
        let folder = parts.iter().fold(parent.to_owned(), |folder, part| folder.join(part));
        if folder.exists() {
            bail!("{} {path}", tr("It already exists:", "Đã có sẵn:"));
        }
        std::fs::create_dir_all(&folder)?;
        first.get_or_insert(parent.join(parts[0]));
    }
    first.with_context(|| tr("Type a name first.", "Hãy gõ tên trước.").to_owned())
}

/// Đổi tên tại chỗ, không đè lên file khác.
pub fn rename(path: &Path, name: &str) -> Result<PathBuf> {
    if !is_good_name(name) {
        bail!("{} {name}", tr("This name cannot be used:", "Tên này không dùng được:"));
    }
    let target = path.with_file_name(name);
    if is_there(&target) && !same_place(path, &target) {
        bail!("{} {name}", tr("It already exists:", "Đã có sẵn:"));
    }
    std::fs::rename(path, &target)?;
    Ok(target)
}

/// Bỏ những mục nằm trong một thư mục cũng được chọn, để không làm hai lần.
pub fn outermost(paths: &[PathBuf]) -> Vec<PathBuf> {
    let all: HashSet<&Path> = paths.iter().map(PathBuf::as_path).collect();
    paths.iter().filter(|p| !p.ancestors().skip(1).any(|a| all.contains(a))).cloned().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{contents, tree};

    fn never(_: &Clash) -> (Choice, bool) {
        panic!("không được hỏi")
    }

    fn done(report: &Report) -> (usize, usize, usize) {
        (report.done, report.skipped, report.errors.len())
    }

    #[test]
    fn folders_are_copied_whole() {
        let folder = tree(&["a/b.txt", "a/c/d.txt", "a/e/", "to/"]);
        let root = folder.path();
        let progress = Progress::default();
        let report = copy(&[root.join("a")], &root.join("to"), None, &progress, &never);
        assert_eq!(done(&report), (5, 0, 0), "{report:?}");
        assert_eq!(contents(&root.join("to")), ["a/", "a/b.txt=a/b.txt", "a/c/", "a/c/d.txt=a/c/d.txt", "a/e/"]);
        assert_eq!(progress.share(), 1.0);
        let times = |p: &str| root.join(p).metadata().unwrap().modified().unwrap();
        assert_eq!(times("a/b.txt"), times("to/a/b.txt"));
    }

    #[test]
    fn moving_takes_the_original_away() {
        let folder = tree(&["a/b.txt", "x.txt", "to/"]);
        let root = folder.path();
        let report = move_to(&[root.join("a"), root.join("x.txt")], &root.join("to"), None, &Progress::default(), &never);
        assert_eq!(done(&report), (2, 0, 0), "{report:?}");
        assert_eq!(contents(root), ["to/", "to/a/", "to/a/b.txt=a/b.txt", "to/x.txt=x.txt"]);
        // Đổi tên khi chuyển.
        move_to(&[root.join("to/x.txt")], root, Some("y.txt"), &Progress::default(), &never);
        assert!(root.join("y.txt").exists());
    }

    #[test]
    fn a_folder_never_goes_into_itself() {
        let folder = tree(&["a/b/c.txt"]);
        let root = folder.path();
        let before = contents(root);
        for moving in [false, true] {
            let report = transfer(&[root.join("a")], &root.join("a/b"), None, &Progress::default(), &never, moving);
            assert_eq!(done(&report), (0, 0, 1));
            assert_eq!(contents(root), before);
        }
        // Chuyển về đúng chỗ cũ thì không mất gì; chép tại chỗ thì có thêm một bản.
        assert_eq!(done(&move_to(&[root.join("a")], root, None, &Progress::default(), &never)), (0, 1, 0));
        assert_eq!(contents(root), before);
        let report = copy(&[root.join("a")], root, None, &Progress::default(), &never);
        assert!(report.errors.is_empty(), "{report:?}");
        assert_eq!(std::fs::read_dir(root).unwrap().count(), 2);
    }

    #[test]
    fn clashes_follow_the_choice() {
        let run = |choice: Choice, moving: bool| {
            let folder = tree(&["a/1.txt", "a/2.txt", "to/a/1.txt", "to/a/2.txt", "to/a/3.txt"]);
            let root = folder.path().to_owned();
            let asked = std::cell::Cell::new(0);
            let ask = |_: &Clash| {
                asked.set(asked.get() + 1);
                (choice, true)
            };
            let report = transfer(&[root.join("a")], &root.join("to"), None, &Progress::default(), &ask, moving);
            (report, contents(&root), asked.get())
        };
        let old = ["to/", "to/a/", "to/a/1.txt=to/a/1.txt", "to/a/2.txt=to/a/2.txt", "to/a/3.txt=to/a/3.txt"];
        let (report, after, asked) = run(Choice::Replace, false);
        assert_eq!((done(&report), asked), ((2, 0, 0), 1));
        assert!(after.contains(&"to/a/1.txt=a/1.txt".into()) && after.contains(&"to/a/3.txt=to/a/3.txt".into()));
        let (report, after, _) = run(Choice::Skip, true);
        assert_eq!(done(&report), (0, 2, 0));
        assert!(after.contains(&"a/1.txt=a/1.txt".into()) && old.iter().all(|o| after.contains(&o.to_string())));
        let (_, after, _) = run(Choice::KeepBoth, true);
        assert!(after.iter().filter(|a| a.starts_with("to/a/1")).count() == 2 && !after.iter().any(|a| a.starts_with("a/")));
        let (report, after, asked) = run(Choice::Cancel, true);
        assert!(report.canceled && asked == 1);
        assert!(["a/1.txt=a/1.txt", "a/2.txt=a/2.txt"].iter().chain(&old).all(|o| after.contains(&o.to_string())));
    }

    #[test]
    fn only_newer_files_replace() {
        let folder = tree(&["a.txt", "to/a.txt"]);
        let root = folder.path();
        let set = |name: &str, seconds: u64| {
            let time = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(seconds);
            std::fs::OpenOptions::new().write(true).open(root.join(name)).unwrap().set_modified(time).unwrap();
        };
        let run = || copy(&[root.join("a.txt")], &root.join("to"), None, &Progress::default(), &|_| (Choice::ReplaceOlder, false));
        set("a.txt", 1_000_000);
        set("to/a.txt", 2_000_000);
        assert_eq!(done(&run()), (0, 1, 0));
        set("a.txt", 3_000_000);
        assert_eq!(done(&run()), (1, 0, 0));
        assert_eq!(std::fs::read_to_string(root.join("to/a.txt")).unwrap(), "a.txt");
    }

    #[test]
    fn a_file_does_not_replace_a_folder() {
        let folder = tree(&["a", "to/a/x.txt", "b/y.txt", "to/b"]);
        let root = folder.path();
        let before = contents(root);
        let report = move_to(&[root.join("a"), root.join("b")], &root.join("to"), None, &Progress::default(), &|_| (Choice::Replace, true));
        assert_eq!(done(&report), (0, 0, 2), "{report:?}");
        assert_eq!(contents(root), before);
    }

    #[test]
    fn canceled_work_leaves_no_half_files() {
        let folder = tree(&["a.txt", "b.txt", "to/"]);
        let root = folder.path();
        let progress = Progress::default();
        progress.cancel();
        let report = move_to(&[root.join("a.txt"), root.join("b.txt")], &root.join("to"), None, &progress, &never);
        assert!(report.canceled && report.done == 0);
        assert_eq!(contents(root), ["a.txt=a.txt", "b.txt=b.txt", "to/"]);
        assert!(copy_file(&root.join("a.txt"), &root.join("to/a.txt"), &progress).is_err());
        assert_eq!(contents(&root.join("to")), [""; 0]);
    }

    #[test]
    fn deleting_forever() {
        let folder = tree(&["a/b.txt", "c.txt", "d.txt"]);
        let root = folder.path();
        let mut lock = root.join("c.txt").metadata().unwrap().permissions();
        lock.set_readonly(true);
        std::fs::set_permissions(root.join("c.txt"), lock).unwrap();
        let report = delete(&[root.join("a"), root.join("c.txt"), root.join("none")], true, &Progress::default());
        assert_eq!(done(&report), (2, 0, 1), "{report:?}");
        assert_eq!(contents(root), ["d.txt=d.txt"]);
    }

    /// Chỉ hỏi hàm canh gác, không bao giờ gọi hàm xoá với những đường dẫn này.
    #[test]
    fn drives_are_guarded() {
        let root = std::env::temp_dir();
        assert!(!may_delete(root.ancestors().last().unwrap()));
        assert!(!may_delete(Path::new("a.txt")) && !may_delete(Path::new("")) && !may_delete(&root.join("..")) && !may_delete(&root.join("a/../..")));
        assert!(may_delete(&root.join("a.txt")));
    }

    /// Liên kết tới file cùng thư mục, hoặc tới file mang đúng tên ấy ở nơi đến: không được thay file thật bằng liên kết.
    #[cfg(unix)]
    #[test]
    fn a_link_never_replaces_what_it_points_to() {
        let folder = tree(&["b.txt", "x/", "to/c.txt"]);
        let root = folder.path();
        std::os::unix::fs::symlink("b.txt", root.join("a.txt")).unwrap();
        std::os::unix::fs::symlink(root.join("to/c.txt"), root.join("x/c.txt")).unwrap();
        assert!(rename(&root.join("a.txt"), "b.txt").is_err());
        assert!(!is_link(&root.join("b.txt")));
        let report = move_to(&[root.join("x/c.txt")], &root.join("to"), None, &Progress::default(), &|_| (Choice::Skip, true));
        assert_eq!(done(&report), (0, 0, 1), "{report:?}");
        assert!(!is_link(&root.join("to/c.txt")) && is_link(&root.join("x/c.txt")));
        // Đổi tên chính liên kết thì vẫn được.
        assert!(is_link(&rename(&root.join("a.txt"), "d.txt").unwrap()));
    }

    #[cfg(windows)]
    #[test]
    fn a_link_never_replaces_what_it_points_to() {
        let folder = tree(&["real/keep.txt", "x/"]);
        let root = folder.path();
        let made = std::process::Command::new("cmd").args(["/c", "mklink", "/J"]).arg(root.join("x").join("real")).arg(root.join("real")).output().unwrap();
        assert!(made.status.success());
        assert!(!same_place(&root.join("x/real"), &root.join("real")) && same_place(&root.join("x/real"), &root.join("x/REAL")));
        move_to(&[root.join("x/real")], root, None, &Progress::default(), &never);
        assert!(!is_link(&root.join("real")) && is_link(&root.join("x/real")));
        assert_eq!(std::fs::read_to_string(root.join("real/keep.txt")).unwrap(), "real/keep.txt");
    }

    #[test]
    fn names_differing_only_in_case() {
        let folder = tree(&["a.txt"]);
        let root = folder.path();
        let folds = folds_case(root);
        assert_eq!(folds, root.join("A.TXT").exists());
        if !folds {
            std::fs::write(root.join("A.txt"), "khác").unwrap();
            assert!(rename(&root.join("a.txt"), "A.txt").is_err());
            assert_eq!(std::fs::read_to_string(root.join("A.txt")).unwrap(), "khác");
        }
    }

    /// Junction tạo được mà không cần quyền quản trị.
    #[cfg(windows)]
    #[test]
    fn links_are_never_followed() {
        let folder = tree(&["real/keep.txt", "a/b.txt", "to/"]);
        let root = folder.path();
        let made = std::process::Command::new("cmd").args(["/c", "mklink", "/J"]).arg(root.join("a").join("link")).arg(root.join("real")).output().unwrap();
        assert!(made.status.success());
        assert_eq!(size_of(&root.join("a"), &Progress::default()), 7);
        let report = copy(&[root.join("a")], &root.join("to"), None, &Progress::default(), &never);
        assert_eq!(report.errors.len(), 1);
        assert!(!root.join("to/a/link").exists());
        assert!(delete(&[root.join("a")], true, &Progress::default()).errors.is_empty());
        assert_eq!(contents(&root.join("real")), ["keep.txt=real/keep.txt"]);
    }

    /// Dấu "tải từ Internet" nằm ở luồng phụ của file, mất nó thì Windows không còn cảnh báo.
    #[cfg(windows)]
    #[test]
    fn the_internet_mark_is_kept() {
        let folder = tree(&["a.exe", "to/"]);
        let root = folder.path();
        std::fs::write(root.join("a.exe:Zone.Identifier"), "[ZoneTransfer]\r\nZoneId=3").unwrap();
        copy(&[root.join("a.exe")], &root.join("to"), None, &Progress::default(), &never);
        assert!(std::fs::read_to_string(root.join("to").join("a.exe:Zone.Identifier")).unwrap().contains("ZoneId=3"));
    }

    #[test]
    fn names_and_new_folders() {
        let folder = tree(&["a.txt", "b.txt"]);
        let root = folder.path();
        assert_eq!(create_folder(root, r"x\y | z").unwrap(), root.join("x"));
        assert!(root.join("x/y").is_dir() && root.join("z").is_dir());
        assert!(create_folder(root, "x").is_err() && create_folder(root, r"..\out").is_err() && create_folder(root, " ").is_err());
        assert!(rename(&root.join("a.txt"), "b.txt").is_err() && rename(&root.join("a.txt"), "c/d").is_err());
        assert_eq!(rename(&root.join("a.txt"), "A.txt").unwrap(), root.join("A.txt"));
        assert_eq!(outermost(&[root.join("x"), root.join("x/y"), root.join("z")]), [root.join("x"), root.join("z")]);
    }
}
