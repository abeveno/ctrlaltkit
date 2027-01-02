//! Đọc và ghi các file thiết lập nhỏ sao cho mất điện, hai cửa sổ cùng ghi hay một file hỏng đều không làm mất thiết lập.

use std::fs::{File, OpenOptions, TryLockError};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow};

/// Chương trình diệt virus hay sao lưu có thể giữ file trong chốc lát.
const PATIENCE: Duration = Duration::from_millis(300);

fn patiently<T>(mut action: impl FnMut() -> std::io::Result<T>) -> std::io::Result<T> {
    let started = Instant::now();
    loop {
        match action() {
            Err(error) if error.kind() != ErrorKind::NotFound && started.elapsed() < PATIENCE => std::thread::sleep(Duration::from_millis(20)),
            result => return result,
        }
    }
}

/// `None` khi chưa có file. Có file mà không đọc được là lỗi, để không ai tưởng là chưa có rồi ghi đè.
pub fn read(path: &Path) -> Result<Option<Vec<u8>>> {
    match patiently(|| std::fs::read(path)) {
        Ok(data) => Ok(Some(data)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(anyhow!(error).context(format!("cannot read {}", path.display()))),
    }
}

fn beside(path: &Path, ending: &str) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_owned();
    name.push(ending);
    path.with_file_name(name)
}

/// Ghi ra file tạm, chờ tới khi nó nằm hẳn trên đĩa rồi mới thay file cũ.
pub fn write(path: &Path, data: &[u8]) -> Result<()> {
    // Hai luồng của một chương trình cũng có thể cùng ghi, nên số tiến trình chưa đủ để khác tên.
    static NEXT: AtomicU32 = AtomicU32::new(0);
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let temporary = beside(path, &format!(".{}-{}.tmp", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    let result = (|| {
        let mut file = File::create(&temporary)?;
        file.write_all(data)?;
        file.sync_all()?;
        drop(file);
        patiently(|| std::fs::rename(&temporary, path))
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    result.with_context(|| format!("cannot write {}", path.display()))
}

/// Chỉ một chương trình được đọc, sửa rồi ghi trong một thư mục thiết lập, cho tới khi giá trị này mất đi.
pub struct Lock(#[allow(dead_code)] Option<File>);

/// Không khoá được (ổ chỉ đọc, hay ai đó giữ quá lâu) thì vẫn làm tiếp như khi chưa có khoá.
pub fn lock(path: &Path) -> Lock {
    let open = || {
        let folder = path.parent()?;
        std::fs::create_dir_all(folder).ok()?;
        OpenOptions::new().write(true).create(true).truncate(false).open(folder.join("Settings.lock")).ok()
    };
    let Some(file) = open() else { return Lock(None) };
    let started = Instant::now();
    loop {
        match file.try_lock() {
            Ok(()) => return Lock(Some(file)),
            Err(TryLockError::WouldBlock) if started.elapsed() < Duration::from_secs(3) => std::thread::sleep(Duration::from_millis(10)),
            Err(_) => return Lock(None),
        }
    }
}

/// Thay file thiết lập. Bản đang có mà `understood` không hiểu hết thì được giữ lại thành `<tên>.bad` trước khi bị ghi đè.
pub fn replace(path: &Path, data: &[u8], understood: impl FnOnce(&[u8]) -> bool) -> Result<()> {
    if let Some(old) = read(path)?.filter(|old| !old.is_empty() && !understood(old)) {
        write(&beside(path, ".bad"), &old)?;
    }
    write(path, data)
}

/// Các file JSON: mục nào không hiểu được thì bỏ riêng mục đó.
#[cfg(feature = "json")]
pub mod json {
    use std::path::Path;

    use anyhow::Result;
    use serde::Serialize;
    use serde::de::DeserializeOwned;
    use serde_json::{Map, Value};

    /// Đọc từng phần của một file mà cả file thì không đọc được, ví dụ do bản mới hơn ghi ra.
    fn salvage<T: DeserializeOwned>(text: &[u8]) -> Option<T> {
        let Value::Object(map) = serde_json::from_slice(text).ok()? else { return None };
        let fits = |key: &str, value: Value| serde_json::from_value::<T>(Value::Object(Map::from_iter([(key.to_owned(), value)]))).is_ok();
        let mut kept = Map::new();
        for (key, value) in map {
            let value = match value {
                value if fits(&key, value.clone()) => {
                    kept.insert(key, value);
                    continue;
                }
                Value::Array(items) => items.into_iter().filter(|item| fits(&key, Value::Array(vec![item.clone()]))).collect(),
                Value::Object(inner) => Value::Object(inner.into_iter().filter(|(name, item)| fits(&key, Value::Object(Map::from_iter([(name.clone(), item.clone())])))).collect()),
                _ => continue,
            };
            // Mảng có số phần tử cố định, như một màu, thiếu đi phần tử nào cũng không dùng được nữa.
            if fits(&key, value.clone()) {
                kept.insert(key, value);
            }
        }
        serde_json::from_value(Value::Object(kept)).ok()
    }

    fn understand<T: DeserializeOwned + Default>(text: &[u8]) -> T {
        serde_json::from_slice(text).ok().or_else(|| salvage(text)).unwrap_or_default()
    }

    /// Chưa có file thì là mặc định. Lỗi chỉ khi có file mà Windows không cho đọc.
    pub fn load<T: DeserializeOwned + Default>(path: &Path) -> Result<T> {
        Ok(super::read(path)?.map(|text| understand(&text)).unwrap_or_default())
    }

    fn put<T: Serialize + DeserializeOwned>(path: &Path, value: &T) -> Result<()> {
        super::replace(path, &serde_json::to_vec_pretty(value)?, |old| serde_json::from_slice::<T>(old).is_ok())
    }

    pub fn save<T: Serialize + DeserializeOwned>(path: &Path, value: &T) -> Result<()> {
        let _lock = super::lock(path);
        put(path, value)
    }

    /// Đọc, sửa rồi ghi lại, không chương trình nào chen vào giữa được.
    pub fn update<T: Serialize + DeserializeOwned + Default>(path: &Path, change: impl FnOnce(&mut T)) -> Result<T> {
        let _lock = super::lock(path);
        let mut value = load(path)?;
        change(&mut value);
        put(path, &value)?;
        Ok(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(folder: &Path) -> Vec<String> {
        let mut names: Vec<_> = std::fs::read_dir(folder).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        names.sort();
        names
    }

    #[test]
    fn a_file_nobody_understands_is_kept_aside() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("a.xml");
        assert!(read(&path).unwrap().is_none());
        replace(&path, b"1", |_| panic!("chưa có gì để hỏi")).unwrap();
        replace(&path, b"2", |old| old == b"1").unwrap();
        assert_eq!(names(folder.path()), ["a.xml"]);
        replace(&path, b"3", |_| false).unwrap();
        assert_eq!(std::fs::read(folder.path().join("a.xml.bad")).unwrap(), b"2");
        assert_eq!(std::fs::read(&path).unwrap(), b"3");
        assert_eq!(names(folder.path()), ["a.xml", "a.xml.bad"]);
    }

    #[test]
    fn a_file_that_cannot_be_read_is_an_error() {
        let folder = tempfile::tempdir().unwrap();
        // Thư mục mang tên của file: có đó mà không đọc được.
        let path = folder.path().join("a.json");
        std::fs::create_dir(&path).unwrap();
        assert!(read(&path).is_err() && replace(&path, b"1", |_| true).is_err());
        assert_eq!(names(folder.path()), ["a.json"]);
    }

    #[test]
    fn threads_do_not_share_a_temporary_file() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("a.txt");
        std::thread::scope(|scope| {
            for number in 0..8u8 {
                let path = &path;
                scope.spawn(move || {
                    for _ in 0..10 {
                        write(path, &vec![number; 5000]).unwrap();
                    }
                });
            }
        });
        let data = std::fs::read(&path).unwrap();
        assert!(data.len() == 5000 && data.iter().all(|b| *b == data[0]));
        assert_eq!(names(folder.path()), ["a.txt"]);
    }

    #[test]
    fn the_lock_waits_for_its_turn() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("a.txt");
        write(&path, b"0").unwrap();
        std::thread::scope(|scope| {
            for _ in 0..6 {
                scope.spawn(|| {
                    for _ in 0..10 {
                        let lock = lock(&path);
                        assert!(lock.0.is_some());
                        let number: u32 = String::from_utf8(read(&path).unwrap().unwrap()).unwrap().parse().unwrap();
                        write(&path, (number + 1).to_string().as_bytes()).unwrap();
                    }
                });
            }
        });
        assert_eq!(std::fs::read(&path).unwrap(), b"60");
    }
}
