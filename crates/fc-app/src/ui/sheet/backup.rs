//! Giữ hộ bảng chưa lưu, để chương trình bị tắt ngang thì lần sau còn mở lại được.

use std::fs::File;
use std::path::{Path, PathBuf};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::Result;
use fc_csv::{Coding, Document, Format, Newline};
use serde::{Deserialize, Serialize};

use super::newline_name;

const PAUSE: Duration = Duration::from_secs(30);

/// Bản giữ luôn ghi cùng một kiểu, nên phải nhớ riêng kiểu thật của bảng.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct About {
    pub path: Option<PathBuf>,
    pub stamp: Option<SystemTime>,
    coding: String,
    newline: String,
    separator: u8,
    quote_all: bool,
    header: bool,
}

pub fn folder() -> Option<PathBuf> {
    Some(fc_model::settings::user_settings_path()?.with_file_name("Tables"))
}

pub struct Backup {
    folder: Option<PathBuf>,
    /// Tên chung của các file, và khoá cho cửa sổ khác biết bảng này còn đang mở.
    files: Option<(String, File)>,
    /// Lần sửa đã có trong bản giữ.
    kept: Option<u64>,
    last: Instant,
    thread: Option<JoinHandle<Result<()>>>,
}

fn data(folder: &Path, name: &str) -> PathBuf {
    folder.join(format!("{name}.csv"))
}

fn about(folder: &Path, name: &str) -> PathBuf {
    folder.join(format!("{name}.json"))
}

fn lock(folder: &Path, name: &str) -> Option<File> {
    let file = File::options().create(true).truncate(false).write(true).open(folder.join(format!("{name}.lock"))).ok()?;
    (!matches!(file.try_lock(), Err(std::fs::TryLockError::WouldBlock))).then_some(file)
}

fn remove(folder: &Path, name: &str, lock: File) {
    // Xoá phần mô tả trước: thiếu nó thì bản giữ không được mời mở lại nữa.
    let _ = std::fs::remove_file(about(folder, name));
    let _ = std::fs::remove_file(data(folder, name));
    drop(lock);
    let _ = std::fs::remove_file(folder.join(format!("{name}.lock")));
}

impl Backup {
    pub fn new(folder: Option<PathBuf>) -> Backup {
        Backup { folder, files: None, kept: None, last: Instant::now(), thread: None }
    }

    /// Gọi đều đặn khi bảng đang rảnh. Trả về lỗi của lần ghi trước nếu có.
    pub fn tick(&mut self, document: &Document, revision: u64, path: Option<&Path>, stamp: Option<SystemTime>) -> Result<()> {
        if !document.is_changed() {
            self.clear();
            self.last = Instant::now();
            return Ok(());
        }
        if let Some(thread) = self.thread.take_if(|t| t.is_finished()) {
            thread.join().unwrap_or_else(|_| anyhow::bail!("?"))?;
        }
        if self.thread.is_some() || self.kept == Some(revision) || self.last.elapsed() < PAUSE {
            return Ok(());
        }
        self.keep(document, revision, path, stamp)
    }

    fn keep(&mut self, document: &Document, revision: u64, path: Option<&Path>, stamp: Option<SystemTime>) -> Result<()> {
        let Some(folder) = self.folder.clone() else { return Ok(()) };
        // Hỏng thì cũng chờ một lượt rồi mới thử lại.
        (self.last, self.kept) = (Instant::now(), Some(revision));
        std::fs::create_dir_all(&folder)?;
        if self.files.is_none() {
            let name = format!("Table-{}-{}", SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis(), std::process::id());
            self.files = lock(&folder, &name).map(|file| (name, file));
        }
        let Some((name, _)) = &self.files else { return Ok(()) };
        let format = document.format();
        let text = serde_json::to_vec(&About {
            path: path.map(Path::to_owned),
            stamp,
            coding: format.coding.name().to_owned(),
            newline: newline_name(format.newline).to_owned(),
            separator: format.separator,
            quote_all: format.quote_all,
            header: document.header,
        })?;
        let (data, about) = (data(&folder, name), about(&folder, name));
        let mut copy = document.snapshot();
        copy.set_format(plain(format));
        self.thread = Some(std::thread::spawn(move || {
            // Ghi sang tên khác rồi đổi, để bị tắt giữa chừng vẫn còn bản trước.
            let replace = |target: &Path, write: &dyn Fn(&Path) -> Result<()>| {
                let temporary = target.with_extension("tmp");
                write(&temporary)?;
                anyhow::Ok(std::fs::rename(&temporary, target)?)
            };
            replace(&data, &|path| copy.write(path))?;
            replace(&about, &|path| Ok(std::fs::write(path, &text)?))
        }));
        Ok(())
    }

    /// Bảng đã được lưu, hoặc người dùng đã bỏ nó.
    pub fn clear(&mut self) {
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        self.kept = None;
        if let (Some(folder), Some((name, lock))) = (&self.folder, self.files.take()) {
            remove(folder, &name, lock);
        }
    }

    /// Dùng tiếp bản giữ của lần chạy trước, để nó chỉ mất đi khi bảng đã được lưu.
    pub fn adopt(&mut self, orphan: Orphan, revision: u64) {
        self.clear();
        (self.files, self.kept, self.last) = (Some((orphan.name, orphan.lock)), Some(revision), Instant::now());
    }
}

impl Drop for Backup {
    fn drop(&mut self) {
        // Đang hỏng giữa chừng thì chính là lúc cần tới bản giữ.
        if !std::thread::panicking() {
            self.clear();
        }
    }
}

fn plain(format: &Format) -> Format {
    Format { coding: Coding::Utf8Mark, separator: b',', newline: Newline::Windows, quote_all: false, ..format.clone() }
}

/// Bảng chưa lưu của một cửa sổ đã bị tắt ngang.
pub struct Orphan {
    folder: PathBuf,
    name: String,
    lock: File,
    pub about: About,
}

impl Orphan {
    pub fn discard(self) {
        remove(&self.folder, &self.name, self.lock);
    }

    /// Việc đọc lại bảng, chạy được ở luồng khác.
    pub fn reader(&self) -> impl FnOnce() -> Result<Document> + Send + 'static {
        let (path, about) = (data(&self.folder, &self.name), self.about.clone());
        move || {
            let mut document = Document::open_as(&path, Some(Coding::Utf8Mark), Some(b','))?;
            let format = document.format().clone();
            document.set_format(Format {
                coding: Coding::all().into_iter().find(|c| c.name() == about.coding).unwrap_or(Coding::Utf8Mark),
                newline: [Newline::Windows, Newline::Unix, Newline::Mac].into_iter().find(|n| newline_name(*n) == about.newline).unwrap_or(format.newline),
                separator: about.separator,
                quote_all: about.quote_all,
                ..format
            });
            document.header = about.header;
            document.mark_unsaved();
            Ok(document)
        }
    }
}

pub fn orphans(folder: &Path) -> Vec<Orphan> {
    let names = std::fs::read_dir(folder).into_iter().flatten().flatten().filter_map(|e| Some(e.file_name().to_str()?.strip_suffix(".json")?.to_owned()));
    let mut names: Vec<String> = names.filter(|n| n.starts_with("Table-") && data(folder, n).exists()).collect();
    names.sort();
    let read = |name: String| {
        let about = serde_json::from_slice(&std::fs::read(about(folder, &name)).ok()?).ok()?;
        Some(Orphan { folder: folder.to_owned(), lock: lock(folder, &name)?, name, about })
    };
    names.into_iter().filter_map(read).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_table_comes_back_after_a_crash() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("bảng.csv");
        std::fs::write(&file, "tên;số\nan;1\nbình;2\n").unwrap();
        let store = folder.path().join("Tables");
        let mut document = Document::open_as(&file, None, None).unwrap();
        let format = document.format().clone();
        let mut backup = Backup::new(Some(store.clone()));
        backup.tick(&document, 1, Some(&file), None).unwrap();
        assert!(!store.exists());
        document.set(vec![(1, 0, "ẩn, \"danh\"".into())]);
        backup.keep(&document, 2, Some(&file), None).unwrap();
        backup.thread.take().unwrap().join().unwrap().unwrap();
        // Cửa sổ kia còn mở thì không mời mở lại.
        assert!(orphans(&store).is_empty());
        backup.files = None;

        let orphan = orphans(&store).pop().unwrap();
        let back = orphan.reader()().unwrap();
        assert_eq!((back.cell(1, 0).as_str(), back.cell(2, 1).as_str()), ("ẩn, \"danh\"", "2"));
        assert!(back.is_changed() && *back.format() == format && orphan.about.path.as_deref() == Some(&file));
        let mut next = Backup::new(Some(store.clone()));
        next.adopt(orphan, 1);
        assert!(data(&store, &next.files.as_ref().unwrap().0).exists());
        drop(next);
        assert_eq!(std::fs::read_dir(&store).unwrap().count(), 0);
    }
}
