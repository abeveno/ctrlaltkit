//! Chép, chuyển, xoá giữa máy này và máy chủ. Cùng cách hỏi và báo cáo với việc chép file trên máy.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use fc_files::transfer::{Ask, is_good_name};
use fc_files::{Choice, Clash, Item, Progress, Report};
use fc_model::lang::tr;
use fc_tools::output::unused;

use crate::disk;
use crate::files::{Files, Lease, item, join, local_name, remote, split};

/// Nhớ thêm tên vừa gửi, để mục sau chỉ khác hoa thường không đè lên nó.
fn note(existing: &mut Vec<Item>, folder: &str, name: &str) {
    if existing.iter().all(|i| i.name != name) {
        existing.extend(item(folder, name, false, false, None, None));
    }
}

struct Work<'a> {
    progress: &'a Progress,
    ask: Ask<'a>,
    always: Option<Choice>,
    moving: bool,
    report: Report,
    /// File đã ghi trong lần này. Hai tên khác nhau trên máy chủ có thể thành một ở đây, khi đó không được đè lên nhau.
    written: HashSet<String>,
    /// Chỉ khi qua thư mục tạm: tên thật của từng mục, vì tên trên đĩa có thể đã phải đổi.
    real: Option<HashMap<PathBuf, String>>,
}

/// Ổ đĩa của Windows và macOS không phân biệt hoa thường.
fn same_file(path: &Path) -> String {
    let text = path.to_string_lossy();
    if cfg!(any(windows, target_os = "macos")) { text.to_lowercase() } else { text.into_owned() }
}

/// Chỉ "mới hơn" khi biết chắc cả hai giờ. Nhiều máy chủ chỉ nhớ tới giây.
fn is_newer(ours: Option<SystemTime>, theirs: Option<SystemTime>) -> bool {
    let seconds = |time: SystemTime| time.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    matches!((ours, theirs), (Some(a), Some(b)) if seconds(a) > seconds(b))
}

/// Mục đang mang tên này trên máy chủ. Tên chỉ khác hoa thường, hay danh sách có dòng không hiểu được, thì hỏi thẳng máy chủ.
fn present(files: &mut dyn Files, existing: &[Item], folder: &str, name: &str) -> Option<Item> {
    if let Some(same) = existing.iter().find(|i| i.name == name) {
        return Some(same.clone());
    }
    let alike = existing.iter().find(|i| i.name.to_lowercase() == name.to_lowercase());
    if alike.is_none() && !files.misses_some() {
        return None;
    }
    let found = files.look(&join(folder, name))?;
    Some(match alike {
        Some(alike) => Item { folder: found.folder, ..alike.clone() },
        None => found,
    })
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
        Work { progress, ask, always: None, moving, report: Report::default(), written: HashSet::new(), real: None }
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

    /// Chỗ để một mục trong thư mục này.
    fn place(&mut self, folder: &Path, name: &str) -> PathBuf {
        let target = folder.join(local_name(name));
        let Some(real) = &mut self.real else { return target };
        let target = unused(target);
        real.insert(target.clone(), name.to_owned());
        target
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
            let target = self.place(target, &inside.name);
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
            let newer = is_newer(files.exact_time(item), there.modified().ok());
            let choice = if self.written.contains(&same_file(&target)) { Some(Choice::KeepBoth) } else { self.choose(&item.path, &target, newer, item.size.unwrap_or(0)) };
            match choice {
                None => return Ok(()),
                Some(Choice::KeepBoth) => target = unused(target),
                Some(_) => {}
            }
        }
        fetch(files, item, &target, self.progress)?;
        self.written.insert(same_file(&target));
        if self.moving {
            // Mất điện ngay sau đây cũng không được mất cả hai bản.
            disk::settle(&target)?;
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
        let mut existing = if there.is_some() {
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
            let name = self.real.as_ref().and_then(|r| r.get(&entry.path()).cloned()).unwrap_or(name);
            let there = present(files, &existing, target, &name);
            self.up(files, &entry.path(), &join(target, &name), there.as_ref());
            note(&mut existing, target, &name);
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
            let newer = is_newer(metadata.modified().ok(), files.exact_time(there));
            let choice = if self.written.contains(&remote(&there.path).to_lowercase()) { Some(Choice::KeepBoth) } else { self.choose(source, &there.path, newer, metadata.len()) };
            match choice {
                None => return Ok(()),
                Some(Choice::KeepBoth) => target = unused_remote(files, &target)?,
                Some(_) => replaced = true,
            }
        }
        let sure = send(files, source, &target, metadata.len(), metadata.modified().ok(), replaced, self.progress)?;
        self.written.insert(target.to_lowercase());
        if self.moving {
            if !sure {
                bail!("{}", tr("The server did not confirm that it has the whole file, so the original was kept.", "Máy chủ không xác nhận đã nhận đủ file nên bản gốc được giữ lại."));
            }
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
        if let Some(time) = files.exact_time(item) {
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

/// Gửi một file lên; `true` khi máy chủ xác nhận đã có đủ. File mới mà gửi dở thì xoá; file đang thay thì ghi thẳng vào để giữ nguyên quyền của nó.
pub fn send(files: &mut dyn Files, source: &Path, target: &str, size: u64, time: Option<SystemTime>, replaced: bool, progress: &Progress) -> Result<bool> {
    let mut from = std::fs::File::open(source)?;
    let result = files.write(target, &mut from, &tick(progress)).and_then(|()| {
        // Máy chủ hết chỗ có khi vẫn báo xong.
        match files.stat(target) {
            Ok(Some(there)) if there.size.is_some_and(|s| s != size) => bail!("{}", tr("The server did not receive the whole file.", "Máy chủ nhận chưa đủ file.")),
            Ok(Some(there)) => Ok(there.size.is_some()),
            // Không hỏi lại được thì chưa hẳn là hỏng, nhưng cũng không được coi là chắc.
            _ => Ok(false),
        }
    });
    match result {
        Ok(sure) => {
            if let Some(time) = time {
                let _ = files.set_time(target, time);
            }
            Ok(sure)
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
    let name = (2..).map(|n| format!("{stem} ({n}){end}")).find(|n| present(files, &items, folder, n).is_none()).unwrap_or_default();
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
        let mut existing = match files.list(folder) {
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
            let there = present(files, &existing, folder, name);
            work.up(files, source, &join(folder, name), there.as_ref());
            note(&mut existing, folder, name);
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
                } else if present(files, &existing, folder, name).is_some() {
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
    let mut real = HashMap::new();
    let mut run = || -> Result<(Report, Vec<PathBuf>)> {
        disk::private_folder(&draft)?;
        let quiet: Ask = &|_| (Choice::KeepBoth, true);
        let mut work = Work::new(progress, quiet, false);
        work.real = Some(HashMap::new());
        let total: u64 = items.iter().map(|i| remote_size(&mut *from, i, progress, 0)).sum();
        progress.total.store(total * 2, Ordering::Relaxed);
        room(&draft, total)?;
        let mut paths = Vec::new();
        for item in items {
            let target = work.place(&draft, &item.name);
            work.down(&mut *from, item, &target, 0);
            paths.extend(Some(target).filter(|t| t.exists()));
        }
        real = work.real.take().unwrap_or_default();
        Ok((work.end(), paths))
    };
    let result = run();
    let (first, paths) = match result {
        Ok(done) => done,
        Err(error) => (Report { errors: vec![format!("{error:#}")], ..Report::default() }, Vec::new()),
    };
    let mut report = Report { errors: first.errors, skipped: first.skipped, canceled: progress.is_canceled(), done: 0 };
    if !report.canceled && !paths.is_empty() {
        let second = with(to, progress, |files| {
            let mut work = Work::new(progress, ask, moving);
            let mut existing = match files.list(folder) {
                Ok(existing) => existing,
                Err(error) => {
                    work.fail(folder, &error);
                    return work.end();
                }
            };
            work.real = Some(std::mem::take(&mut real));
            for path in &paths {
                let own = work.real.as_ref().and_then(|r| r.get(path).cloned()).unwrap_or_default();
                let name = name.filter(|_| items.len() == 1).unwrap_or(&own);
                let there = present(files, &existing, folder, name);
                work.up(files, path, &join(folder, name), there.as_ref());
                note(&mut existing, folder, name);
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
    let existing = files.list(folder)?;
    // Chỉ đổi hoa thường thì máy chủ không phân biệt sẽ thấy chính file này.
    let is_taken = if name.to_lowercase() == old.to_lowercase() { existing.iter().any(|i| i.name == name) } else { present(files, &existing, folder, name).is_some() };
    if name != old && is_taken {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unknown_time_is_never_older() {
        let at = |millis| Some(UNIX_EPOCH + std::time::Duration::from_millis(millis));
        assert!(is_newer(at(5000), at(4000)) && !is_newer(at(4000), at(5000)));
        assert!(!is_newer(at(5000), None) && !is_newer(None, at(5000)) && !is_newer(None, None));
        // Máy chủ bỏ phần lẻ của giây: cùng một file thì không phải là mới hơn.
        assert!(!is_newer(at(5900), at(5000)));
    }
}
