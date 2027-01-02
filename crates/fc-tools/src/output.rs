//! Ghi kết quả an toàn: không ghi đè file nào, và không để lại file dở khi hỏng hoặc bị huỷ.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use fc_capture::tr;
use fc_engine::platform;

use crate::Control;

pub fn stem(path: &Path) -> String {
    path.file_stem().map_or_else(String::new, |s| s.to_string_lossy().into_owned())
}

pub fn name(path: &Path) -> String {
    path.file_name().map_or_else(|| path.display().to_string(), |s| s.to_string_lossy().into_owned())
}

pub fn parent(path: &Path) -> PathBuf {
    path.parent().filter(|p| !p.as_os_str().is_empty()).map_or_else(|| PathBuf::from("."), Path::to_owned)
}

/// Thêm " (2)", " (3)"... cho tới khi chưa có gì mang tên ấy.
pub fn unused(path: PathBuf) -> PathBuf {
    if path.symlink_metadata().is_err() {
        return path;
    }
    let (folder, base) = (parent(&path), if path.is_dir() { name(&path) } else { stem(&path) });
    let extension = if path.is_dir() { String::new() } else { path.extension().map_or_else(String::new, |e| format!(".{}", e.to_string_lossy())) };
    (2..).map(|n| folder.join(format!("{base} ({n}){extension}"))).find(|p| p.symlink_metadata().is_err()).expect("luôn tìm được tên trống")
}

/// File mới cạnh file nguồn: `ảnh.jpg` thành `ảnh_logo.jpg`.
pub fn beside(source: &Path, suffix: &str, extension: &str) -> PathBuf {
    let extension = if extension.is_empty() { String::new() } else { format!(".{extension}") };
    unused(parent(source).join(format!("{}{suffix}{extension}", stem(source))))
}

/// Tên dùng được làm tên file trên Windows.
pub fn clean_name(name: &str) -> String {
    let mut clean: String = name.chars().map(|c| if c < ' ' || r#"\/:*?"<>|"#.contains(c) { '_' } else { c }).take(100).collect();
    clean.truncate(clean.trim_end_matches(['.', ' ']).len());
    let clean = clean.trim_start().to_owned();
    let base = clean.split('.').next().unwrap_or_default().to_ascii_uppercase();
    let reserved = matches!(base.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (base.len() == 4 && (base.starts_with("COM") || base.starts_with("LPT")) && base.ends_with(|c: char| c.is_ascii_digit()));
    match (clean.is_empty(), reserved) {
        (true, _) => "_".into(),
        (_, true) => format!("_{clean}"),
        _ => clean,
    }
}

/// File đang ghi dở, chỉ mang tên thật khi `keep` được gọi.
pub struct Draft {
    pub temporary: PathBuf,
    target: PathBuf,
}

impl Draft {
    pub fn new(target: PathBuf) -> Draft {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let extension = target.extension().map_or_else(String::new, |e| format!(".{}", e.to_string_lossy()));
        let number = COUNTER.fetch_add(1, Ordering::Relaxed);
        Draft { temporary: target.with_file_name(format!(".ctrlaltkit-{}-{number}{extension}", std::process::id())), target }
    }

    pub fn keep(self) -> Result<PathBuf> {
        // Có thể ai đó vừa tạo file cùng tên trong lúc đang ghi.
        let target = unused(self.target.clone());
        std::fs::rename(&self.temporary, &target).with_context(|| format!("cannot write {}", target.display()))?;
        Ok(target)
    }

    /// Thay file nguồn; bản cũ vào Thùng rác.
    pub fn replace(self, source: &Path) -> Result<PathBuf> {
        if let Ok(metadata) = std::fs::metadata(source) {
            let _ = platform::copy_timestamps(&metadata, &self.temporary);
        }
        platform::recycle(source)?;
        self.take_place(source)
    }

    fn take_place(mut self, source: &Path) -> Result<PathBuf> {
        // Chương trình diệt virus hay chương trình đồng bộ có thể giữ file trong chốc lát.
        for _ in 0..20 {
            if std::fs::rename(&self.temporary, source).is_ok() {
                return Ok(source.to_owned());
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        // Bản cũ đã vào Thùng rác, nên không được xoá luôn bản mới: để nó lại với một tên nhìn thấy được.
        let place = beside(source, "_new", &source.extension().map_or_else(String::new, |e| e.to_string_lossy().into_owned()));
        let left = if std::fs::rename(&self.temporary, &place).is_ok() { place } else { std::mem::take(&mut self.temporary) };
        bail!("{} {}. {} {}", tr("Cannot write", "Không ghi được"), source.display(), tr("The new file is here:", "File mới nằm ở đây:"), left.display())
    }
}

impl Drop for Draft {
    fn drop(&mut self) {
        // Trống khi file được để lại cho người dùng.
        if !self.temporary.as_os_str().is_empty() {
            let _ = std::fs::remove_file(&self.temporary);
        }
    }
}

pub fn size_of(path: &Path) -> u64 {
    std::fs::metadata(path).map_or(0, |m| m.len())
}

pub fn readable_size(bytes: u64) -> String {
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1000.0 && unit < 4 {
        value /= 1024.0;
        unit += 1;
    }
    let digits = if unit == 0 || value >= 100.0 { 0 } else { 1 };
    format!("{value:.digits$} {}", ["B", "KB", "MB", "GB", "TB"][unit])
}

/// Thư viện đọc file có thể dừng giữa chừng vì file hỏng; coi đó là một lỗi bình thường.
pub fn guarded<R>(work: impl FnOnce() -> Result<R>) -> Result<R> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(work)).unwrap_or_else(|_| Err(anyhow!(tr("The file is damaged.", "File bị hỏng."))))
}

/// Làm từng mục trên nhiều luồng, trả kết quả theo đúng thứ tự ban đầu. Mục hỏng không làm dừng các mục khác.
pub fn each<T: Sync, R: Send>(items: &[T], control: &Control, work: impl Fn(&T) -> Result<R> + Sync) -> Result<Vec<Result<R>>> {
    let threads = std::thread::available_parallelism().map_or(2, usize::from).div_ceil(2).min(items.len()).max(1);
    let (next, done) = (AtomicUsize::new(0), AtomicUsize::new(0));
    let results: Mutex<Vec<(usize, Result<R>)>> = Mutex::default();
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                let _com = platform::ComGuard::multithreaded();
                loop {
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    let (Some(item), false) = (items.get(index), control.is_canceled()) else { break };
                    let result = guarded(|| work(item));
                    results.lock().unwrap_or_else(PoisonError::into_inner).push((index, result));
                    control.set_progress((done.fetch_add(1, Ordering::Relaxed) + 1) as f64 / items.len() as f64);
                }
            });
        }
    });
    control.check()?;
    let mut results = results.into_inner().unwrap_or_else(PoisonError::into_inner);
    results.sort_by_key(|(index, _)| *index);
    Ok(results.into_iter().map(|(_, result)| result).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert_eq!(clean_name("a/b: c?. "), "a_b_ c_");
        assert_eq!(clean_name("con"), "_con");
        assert_eq!(clean_name("COM1.txt"), "_COM1.txt");
        assert_eq!(clean_name(" .. "), "_");
        assert_eq!(clean_name("Hà Nội"), "Hà Nội");
        assert_eq!(readable_size(999), "999 B");
        assert_eq!(readable_size(1536), "1.5 KB");
    }

    #[test]
    fn nothing_is_overwritten_or_left_behind() {
        let folder = tempfile::tempdir().unwrap();
        let source = folder.path().join("ảnh.png");
        std::fs::write(&source, "1").unwrap();
        std::fs::write(folder.path().join("ảnh_x.png"), "2").unwrap();
        let draft = Draft::new(beside(&source, "_x", "png"));
        std::fs::write(&draft.temporary, "3").unwrap();
        assert_eq!(name(&draft.keep().unwrap()), "ảnh_x (2).png");
        let draft = Draft::new(beside(&source, "_y", "png"));
        std::fs::write(&draft.temporary, "4").unwrap();
        drop(draft);
        assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 3);
    }

    /// Chỗ của file cũ bị chiếm sau khi nó vào Thùng rác: kết quả vẫn còn, và người dùng biết nó ở đâu.
    #[test]
    fn a_replacement_is_never_lost() {
        let folder = tempfile::tempdir().unwrap();
        // Không có file nguồn thì `recycle` có thể báo lỗi, nên thử thẳng phần để lại.
        let source = folder.path().join("a.txt");
        std::fs::create_dir(&source).unwrap();
        std::fs::write(source.join("b"), "").unwrap();
        let draft = Draft::new(source.clone());
        std::fs::write(&draft.temporary, "mới").unwrap();
        let error = draft.take_place(&source).unwrap_err();
        assert!(error.to_string().contains("a_new.txt"), "{error}");
        assert_eq!(std::fs::read_to_string(folder.path().join("a_new.txt")).unwrap(), "mới");
    }

    #[test]
    fn order_is_kept() {
        let items: Vec<u32> = (0..50).collect();
        let stopped = each(&items, &Control::default(), |i| if *i == 7 { panic!("file hỏng") } else { Ok(*i) }).unwrap();
        assert_eq!((stopped.len(), stopped.iter().filter(|r| r.is_err()).count()), (50, 1));
        let results = each(&items, &Control::default(), |i| if i % 7 == 3 { anyhow::bail!("x") } else { Ok(i * 2) }).unwrap();
        assert_eq!(results.len(), 50);
        assert_eq!(*results[20].as_ref().unwrap(), 40);
        assert!(results[3].is_err());
    }
}
