//! Chép, chuyển, xoá giữa máy này và máy chủ. Cùng cách hỏi và báo cáo với việc chép file trên máy.

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::SystemTime;

use anyhow::{Context, Result, bail};
use fc_files::transfer::{Ask, is_good_name};
use fc_files::{Choice, Clash, Item, Progress, Report};
use fc_model::lang::tr;
use fc_tools::output::unused;

use crate::files::{Files, Lease, join, local_name, remote, split};

struct Work<'a> {
    progress: &'a Progress,
    ask: Ask<'a>,
    always: Option<Choice>,
    moving: bool,
    report: Report,
}

fn canceled() -> anyhow::Error {
    anyhow::anyhow!("{}", tr("Canceled", "Đã huỷ"))
}

/// Đếm byte, và dừng ngay khi người dùng bấm huỷ.
fn tick(progress: &Progress) -> impl Fn(u64) -> Result<()> + '_ {
    move |bytes| {
        progress.add(bytes);
        if progress.is_canceled() { Err(canceled()) } else { Ok(()) }
    }
}

/// Mọi file bên trong, để biết tổng dung lượng. Không đi qua liên kết.
fn remote_size(files: &mut dyn Files, item: &Item, progress: &Progress, depth: usize) -> u64 {
    if !item.folder {
        return item.size.unwrap_or(0);
    }
    if item.link || depth > 64 || progress.is_canceled() {
        return 0;
    }
    let inside = files.list(&remote(&item.path)).unwrap_or_default();
    inside.iter().map(|i| remote_size(files, i, progress, depth + 1)).sum()
}

impl<'a> Work<'a> {
    fn new(progress: &'a Progress, ask: Ask<'a>, moving: bool) -> Work<'a> {
        Work { progress, ask, always: None, moving, report: Report::default() }
    }

    fn fail(&mut self, path: impl std::fmt::Display, error: &anyhow::Error) {
        if !self.progress.is_canceled() {
            self.report.errors.push(format!("{path}: {error:#}"));
        }
    }

    fn end(mut self) -> Report {
        self.report.canceled = self.progress.is_canceled();
        self.report
    }

    /// Hỏi khi trùng tên. `None`: bỏ qua mục này.
    fn choose(&mut self, from: &Path, to: &Path, newer: bool, size: u64) -> Option<Choice> {
        let clash = Clash { from: from.to_owned(), to: to.to_owned() };
        let choice = self.always.unwrap_or_else(|| {
            let (choice, always) = (self.ask)(&clash);
            self.always = always.then_some(choice);
            choice
        });
        match choice {
            Choice::Replace | Choice::KeepBoth => Some(choice),
            Choice::ReplaceOlder if newer => Some(Choice::Replace),
            Choice::Skip | Choice::ReplaceOlder => {
                self.report.skipped += 1;
                self.progress.add(size);
                None
            }
            Choice::Cancel => {
                self.progress.cancel();
                None
            }
        }
    }

    fn flaws(&self) -> usize {
        self.report.errors.len() + self.report.skipped
    }

    // ---- tải về ----

    fn down(&mut self, files: &mut dyn Files, item: &Item, target: &Path, depth: usize) {
        if self.progress.is_canceled() {
            return;
        }
        self.progress.start(&item.path);
        let result = if item.folder { self.down_folder(files, item, target, depth) } else { self.down_file(files, item, target) };
        if let Err(error) = result {
            self.fail(remote(&item.path), &error);
        }
    }

    fn down_folder(&mut self, files: &mut dyn Files, item: &Item, target: &Path, depth: usize) -> Result<()> {
        if item.link {
            bail!("{}", tr("This is a link to another place and was not copied.", "Đây là liên kết tới nơi khác nên không được chép."));
        }
        if depth > 64 {
            bail!("{}", tr("Too many folders inside each other.", "Quá nhiều thư mục lồng nhau."));
        }
        let before = self.flaws();
        let is_new = !target.exists();
        if !target.is_dir() {
            std::fs::create_dir(target)?;
        }
        for inside in files.list(&remote(&item.path))? {
            let target = target.join(local_name(&inside.name));
            self.down(files, &inside, &target, depth + 1);
        }
        if self.moving && !self.progress.is_canceled() && before == self.flaws() {
            files.remove(&remote(&item.path), true)?;
        }
        self.report.done += usize::from(is_new);
        Ok(())
    }

    fn down_file(&mut self, files: &mut dyn Files, item: &Item, target: &Path) -> Result<()> {
        let mut target = target.to_owned();
        if let Ok(there) = target.symlink_metadata() {
            if there.is_dir() {
                bail!("{}", tr("There is already a folder with this name.", "Đã có thư mục mang tên này."));
            }
            let newer = item.modified > there.modified().ok();
            match self.choose(&item.path, &target, newer, item.size.unwrap_or(0)) {
                None => return Ok(()),
                Some(Choice::KeepBoth) => target = unused(target),
                Some(_) => {}
            }
        }
        fetch(files, item, &target, self.progress)?;
        if self.moving {
            files.remove(&remote(&item.path), false)?;
        }
        self.report.done += 1;
        Ok(())
    }

    // ---- gửi lên ----

    fn up(&mut self, files: &mut dyn Files, source: &Path, target: &str, there: Option<&Item>) {
        if self.progress.is_canceled() {
            return;
        }
        self.progress.start(source);
        let result = (|| {
            let metadata = source.symlink_metadata()?;
            if metadata.file_type().is_symlink() {
                bail!("{}", tr("This is a link to another place and was not copied.", "Đây là liên kết tới nơi khác nên không được chép."));
            }
            if metadata.is_dir() { self.up_folder(files, source, target, there) } else { self.up_file(files, source, target, there, &metadata) }
        })();
        if let Err(error) = result {
            self.fail(source.display(), &error);
        }
    }

    fn up_folder(&mut self, files: &mut dyn Files, source: &Path, target: &str, there: Option<&Item>) -> Result<()> {
        if there.is_some_and(|t| !t.folder) {
            bail!("{}", tr("There is already a file with this name.", "Đã có file mang tên này."));
        }
        let before = self.flaws();
        let existing = if there.is_some() {
            files.list(target)?
        } else {
            files.create_folder(target)?;
            Vec::new()
        };
        for entry in std::fs::read_dir(source)? {
            let entry = entry?;
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                self.fail(entry.path().display(), &anyhow::anyhow!("{}", tr("This name cannot be used on the server.", "Tên này không dùng được trên máy chủ.")));
                continue;
            };
            let there = existing.iter().find(|i| i.name == name);
            self.up(files, &entry.path(), &join(target, &name), there);
        }
        if self.moving && !self.progress.is_canceled() && before == self.flaws() {
            std::fs::remove_dir(source)?;
        }
        self.report.done += usize::from(there.is_none());
        Ok(())
    }

    fn up_file(&mut self, files: &mut dyn Files, source: &Path, target: &str, there: Option<&Item>, metadata: &std::fs::Metadata) -> Result<()> {
        let mut target = target.to_owned();
        let mut replaced = false;
        if let Some(there) = there {
            if there.folder {
                bail!("{}", tr("There is already a folder with this name.", "Đã có thư mục mang tên này."));
            }
            let newer = metadata.modified().ok() > there.modified;
            match self.choose(source, &there.path, newer, metadata.len()) {
                None => return Ok(()),
                Some(Choice::KeepBoth) => target = unused_remote(files, &target)?,
                Some(_) => replaced = true,
            }
        }
        send(files, source, &target, metadata.len(), metadata.modified().ok(), replaced, self.progress)?;
        if self.moving {
            std::fs::remove_file(source)?;
        }
        self.report.done += 1;
        Ok(())
    }
}

/// Tải một file về: qua tên tạm, đủ rồi mới thay bản đang có.
pub fn fetch(files: &mut dyn Files, item: &Item, target: &Path, progress: &Progress) -> Result<()> {
    let folder = target.parent().context("")?;
    let draft = folder.join(fc_engine::platform::temporary_file("part").file_name().context("")?);
    let result = (|| {
        let file = std::fs::OpenOptions::new().write(true).create_new(true).open(&draft)?;
        let mut file = std::io::BufWriter::with_capacity(1 << 20, file);
        files.read(&remote(&item.path), &mut file, &tick(progress))?;
        let file = file.into_inner().map_err(|e| e.into_error())?;
        if item.size.is_some_and(|s| file.metadata().is_ok_and(|m| m.len() < s)) {
            bail!("{}", tr("The file arrived incomplete.", "File về chưa đủ."));
        }
        if let Some(time) = item.modified {
            let _ = file.set_modified(time);
        }
        drop(file);
        Ok(std::fs::rename(&draft, target)?)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&draft);
    }
    result
}

/// Gửi một file lên. File mới mà gửi dở thì xoá; file đang thay thì ghi thẳng vào để giữ nguyên quyền của nó.
pub fn send(files: &mut dyn Files, source: &Path, target: &str, size: u64, time: Option<SystemTime>, replaced: bool, progress: &Progress) -> Result<()> {
    let mut from = std::fs::File::open(source)?;
    let result = files.write(target, &mut from, &tick(progress)).and_then(|()| {
        // Máy chủ hết chỗ có khi vẫn báo xong.
        match files.stat(target) {
            Ok(Some(there)) if there.size.is_some_and(|s| s != size) => bail!("{}", tr("The server did not receive the whole file.", "Máy chủ nhận chưa đủ file.")),
            _ => Ok(()),
        }
    });
    match result {
        Ok(()) => {
            if let Some(time) = time {
                let _ = files.set_time(target, time);
            }
            Ok(())
        }
        Err(error) if replaced => Err(error).context(tr("The file on the server is now incomplete. Send it again.", "File trên máy chủ đang dở dang. Hãy gửi lại.")),
        Err(error) => {
            let _ = files.remove(target, false);
            Err(error)
        }
    }
}

/// "a.txt" → "a (2).txt" cho tới khi chưa có.
fn unused_remote(files: &mut dyn Files, path: &str) -> Result<String> {
    let (folder, name) = split(path);
    let items = files.list(folder)?;
    let (stem, end) = match name.rfind('.') {
        Some(at) if at > 0 => name.split_at(at),
        _ => (name, ""),
    };
    let name = (2..).map(|n| format!("{stem} ({n}){end}")).find(|n| items.iter().all(|i| i.name != *n)).unwrap_or_default();
    Ok(join(folder, &name))
}

/// Chạy trọn một việc trên một đường nối; bị dừng giữa chừng thì bỏ luôn đường nối đó.
fn with(mut lease: Lease, progress: &Progress, work: impl FnOnce(&mut dyn Files) -> Report) -> Report {
    let report = work(&mut *lease);
    lease.doubt = !report.errors.is_empty();
    if progress.is_canceled() {
        lease.close();
    }
    report
}

/// Dung lượng cả cây của từng mục.
pub fn sizes(files: &mut dyn Files, items: &[Item]) -> Vec<(PathBuf, u64)> {
    let progress = Progress::default();
    items.iter().map(|i| (i.path.clone(), remote_size(files, i, &progress, 0))).collect()
}

pub fn download(lease: Lease, items: &[Item], folder: &Path, name: Option<&str>, moving: bool, progress: &Progress, ask: Ask) -> Report {
    with(lease, progress, |files| {
        let mut work = Work::new(progress, ask, moving);
        let total: u64 = items.iter().map(|i| remote_size(files, i, progress, 0)).sum();
        progress.total.store(total, Ordering::Relaxed);
        if let Err(error) = std::fs::create_dir_all(folder).map_err(Into::into).and_then(|()| room(folder, total)) {
            work.fail(folder.display(), &error);
            return work.end();
        }
        for item in items {
            let own = local_name(&item.name);
            let name = name.filter(|_| items.len() == 1).unwrap_or(&own);
            work.down(files, item, &folder.join(name), 0);
        }
        work.end()
    })
}

fn room(folder: &Path, total: u64) -> Result<()> {
    if let Some(free) = fc_tools::system::free_space(folder).filter(|f| *f < total) {
        let size = fc_tools::output::readable_size;
        bail!("{} {}, {} {}", tr("Not enough room on the target drive: needs", "Ổ đĩa đích không đủ chỗ: cần"), size(total), tr("has", "còn"), size(free));
    }
    Ok(())
}

pub fn upload(lease: Lease, sources: &[PathBuf], folder: &str, name: Option<&str>, moving: bool, progress: &Progress, ask: Ask) -> Report {
    with(lease, progress, |files| {
        let mut work = Work::new(progress, ask, moving);
        let total: u64 = sources.iter().map(|s| fc_files::transfer::size_of(s, progress)).sum();
        progress.total.store(total, Ordering::Relaxed);
        let existing = match files.list(folder) {
            Ok(items) => items,
            Err(error) => {
                work.fail(folder, &error);
                return work.end();
            }
        };
        for source in sources {
            let Some(own) = source.file_name().and_then(|n| n.to_str()) else {
                work.fail(source.display(), &anyhow::anyhow!("{}", tr("This name cannot be used on the server.", "Tên này không dùng được trên máy chủ.")));
                continue;
            };
            let name = name.filter(|_| sources.len() == 1).unwrap_or(own);
            work.up(files, source, &join(folder, name), existing.iter().find(|i| i.name == name));
        }
        work.end()
    })
}

/// Giữa hai nơi ở xa: qua một thư mục tạm trên máy này. Cùng một máy chủ mà chỉ chuyển chỗ thì đổi tên là xong.
pub fn between(mut from: Lease, to: Lease, items: &[Item], folder: &str, name: Option<&str>, moving: bool, same: bool, progress: &Progress, ask: Ask) -> Report {
    if same && moving {
        let report = with(from, progress, |files| {
            let mut work = Work::new(progress, ask, true);
            progress.total.store(items.len() as u64, Ordering::Relaxed);
            let existing = match files.list(folder) {
                Ok(existing) => existing,
                Err(error) => {
                    work.fail(folder, &error);
                    return work.end();
                }
            };
            for item in items {
                if progress.is_canceled() {
                    break;
                }
                progress.start(&item.path);
                let (source, name) = (remote(&item.path), name.filter(|_| items.len() == 1).unwrap_or(&item.name));
                let target = join(folder, name);
                let result = if target == source {
                    work.report.skipped += 1;
                    Ok(())
                } else if item.folder && format!("{target}/").starts_with(&format!("{source}/")) {
                    Err(anyhow::anyhow!("{}", tr("A folder cannot be put inside itself.", "Không đưa được một thư mục vào trong chính nó.")))
                } else if existing.iter().any(|i| i.name == name) {
                    Err(anyhow::anyhow!("{}", tr("It already exists on the server.", "Trên máy chủ đã có sẵn.")))
                } else {
                    files.rename(&source, &target).map(|()| work.report.done += 1)
                };
                if let Err(error) = result {
                    work.fail(source, &error);
                }
                progress.add(1);
            }
            work.end()
        });
        drop(to);
        return report;
    }
    let draft = fc_engine::platform::temporary_file("remote");
    let mut run = || -> Result<(Report, Vec<PathBuf>)> {
        std::fs::create_dir_all(&draft)?;
        let quiet: Ask = &|_| (Choice::KeepBoth, true);
        let mut work = Work::new(progress, quiet, false);
        let total: u64 = items.iter().map(|i| remote_size(&mut *from, i, progress, 0)).sum();
        progress.total.store(total * 2, Ordering::Relaxed);
        room(&draft, total)?;
        for item in items {
            work.down(&mut *from, item, &draft.join(local_name(&item.name)), 0);
        }
        Ok((work.end(), items.iter().map(|i| draft.join(local_name(&i.name))).filter(|p| p.exists()).collect()))
    };
    let result = run();
    let (first, paths) = match result {
        Ok(done) => done,
        Err(error) => (Report { errors: vec![format!("{error:#}")], ..Report::default() }, Vec::new()),
    };
    let mut report = Report { errors: first.errors, skipped: first.skipped, canceled: progress.is_canceled(), done: 0 };
    if !report.canceled && !paths.is_empty() {
        let second = with(to, progress, |files| {
            let mut work = Work::new(progress, ask, true);
            let existing = match files.list(folder) {
                Ok(existing) => existing,
                Err(error) => {
                    work.fail(folder, &error);
                    return work.end();
                }
            };
            for path in &paths {
                let own = path.file_name().and_then(|n| n.to_str()).unwrap_or_default();
                let name = name.filter(|_| paths.len() == 1).unwrap_or(own);
                work.up(files, path, &join(folder, name), existing.iter().find(|i| i.name == name));
            }
            work.end()
        });
        report.done = second.done;
        report.skipped += second.skipped;
        report.errors.extend(second.errors);
        report.canceled = second.canceled;
    }
    // Chỉ xoá bản gốc khi mọi thứ đã sang đủ.
    if moving && !report.canceled && report.errors.is_empty() && report.skipped == 0 {
        for item in items {
            if let Err(error) = remove(&mut *from, item, progress, 0) {
                report.errors.push(format!("{}: {error:#}", remote(&item.path)));
            }
        }
    }
    let _ = std::fs::remove_dir_all(&draft);
    if progress.is_canceled() {
        from.close();
    }
    report
}

/// Xoá cả cây. Với liên kết thì chỉ gỡ liên kết.
fn remove(files: &mut dyn Files, item: &Item, progress: &Progress, depth: usize) -> Result<()> {
    let path = remote(&item.path);
    if !may_delete(&path) {
        bail!("{}", tr("The top folder of a server is never deleted.", "Không bao giờ xoá thư mục gốc của máy chủ."));
    }
    if progress.is_canceled() {
        return Err(canceled());
    }
    progress.start(&item.path);
    if item.link || !item.folder {
        return files.remove(&path, false);
    }
    if depth > 64 {
        bail!("{}", tr("Too many folders inside each other.", "Quá nhiều thư mục lồng nhau."));
    }
    for inside in files.list(&path)? {
        remove(files, &inside, progress, depth + 1)?;
    }
    files.remove(&path, true)
}

fn may_delete(path: &str) -> bool {
    let path = path.trim_end_matches('/');
    path.starts_with('/') && path.len() > 1 && !path.split('/').any(|p| p == ".." || p == ".")
}

/// Xoá hẳn: máy chủ không có Thùng rác.
pub fn delete(lease: Lease, items: &[Item], progress: &Progress) -> Report {
    with(lease, progress, |files| {
        let mut report = Report::default();
        progress.total.store(items.len() as u64, Ordering::Relaxed);
        for item in items {
            if progress.is_canceled() {
                break;
            }
            match remove(files, item, progress, 0) {
                Ok(()) => report.done += 1,
                Err(_) if progress.is_canceled() => {}
                Err(error) => report.errors.push(format!("{}: {error:#}", remote(&item.path))),
            }
            progress.add(1);
        }
        report.canceled = progress.is_canceled();
        report
    })
}

fn good(name: &str) -> Result<&str> {
    let name = name.trim();
    if name.is_empty() || name == "." || name == ".." || name.contains('/') || name.chars().any(char::is_control) {
        bail!("{} {name}", tr("This name cannot be used:", "Tên này không dùng được:"));
    }
    Ok(name)
}

pub fn create_folder(files: &mut dyn Files, parent: &str, name: &str) -> Result<String> {
    let path = join(parent, good(name)?);
    files.create_folder(&path)?;
    Ok(path)
}

pub fn rename(files: &mut dyn Files, path: &str, name: &str) -> Result<String> {
    let (folder, old) = split(path);
    let name = good(name)?;
    let target = join(folder, name);
    if name != old && files.list(folder)?.iter().any(|i| i.name == name) {
        bail!("{} {name}", tr("It already exists:", "Đã có sẵn:"));
    }
    files.rename(path, &target)?;
    Ok(target)
}

/// Một file tải về để xem hay sửa, trong thư mục tạm riêng.
pub fn fetch_to_view(files: &mut dyn Files, item: &Item, folder: &Path) -> Result<PathBuf> {
    std::fs::create_dir_all(folder)?;
    let name = local_name(&item.name);
    let name = if is_good_name(&name) { name } else { "file".into() };
    let target = folder.join(name);
    fetch(files, item, &target, &Progress::default())?;
    Ok(target)
}
