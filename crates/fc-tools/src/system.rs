//! Vài việc nhỏ phải hỏi hệ điều hành. Hai bản có cùng các hàm.

#[cfg(not(windows))]
#[path = "system/unix.rs"]
mod platform;
#[cfg(windows)]
#[path = "system/win.rs"]
mod platform;

use std::ffi::{CStr, CString};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub use platform::*;

fn plain(path: &Path) -> Option<CString> {
    path.to_str().filter(|p| p.is_ascii()).and_then(|p| CString::new(p).ok())
}

/// Tên ngắn 8.3 của thư mục, toàn chữ ASCII. Ổ đĩa có thể đã tắt loại tên này.
#[cfg(windows)]
fn short_path(folder: &Path) -> Option<CString> {
    use windows::Win32::Storage::FileSystem::GetShortPathNameW;
    let mut buffer = [0u16; 1024];
    let length = unsafe { GetShortPathNameW(&windows::core::HSTRING::from(folder), Some(&mut buffer)) } as usize;
    plain(Path::new(&String::from_utf16_lossy(buffer.get(..length).filter(|b| !b.is_empty())?)))
}

#[cfg(not(windows))]
fn short_path(_: &Path) -> Option<CString> {
    None
}

/// Gọi thư viện C không mở được đường dẫn có dấu, với một đường dẫn mà nó mở được.
///
/// Không có tên ngắn thì phải tạm đứng trong thư mục đó và dùng ".". Chỗ đứng là của cả chương trình, nên mỗi lúc chỉ một nơi được đổi:
/// hai nơi cùng đổi thì nơi xong sau trả về nhầm chỗ.
pub fn with_plain_path<T>(folder: &Path, action: impl FnOnce(&CStr) -> T) -> std::io::Result<T> {
    if let Some(path) = plain(folder).or_else(|| short_path(folder)) {
        return Ok(action(&path));
    }
    stand_in(folder, || action(c"."))
}

fn stand_in<T>(folder: &Path, action: impl FnOnce() -> T) -> std::io::Result<T> {
    struct Back(Option<PathBuf>);
    impl Drop for Back {
        fn drop(&mut self) {
            if let Some(before) = &self.0 {
                let _ = std::env::set_current_dir(before);
            }
        }
    }
    static TURN: Mutex<()> = Mutex::new(());
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    let _back = Back(std::env::current_dir().ok());
    std::env::set_current_dir(folder)?;
    Ok(action())
}

#[cfg(test)]
mod tests {
    use std::cmp::Ordering;
    use std::time::{Duration, SystemTime};

    use super::*;

    /// Nhiều nơi cùng cần thư mục có dấu: nơi nào cũng mở đúng file của mình, và chỗ đứng của chương trình vẫn như cũ.
    #[test]
    fn folders_with_accents_are_reached_from_everywhere() {
        let before = std::env::current_dir().unwrap();
        let root = tempfile::tempdir().unwrap();
        std::thread::scope(|scope| {
            for name in ["tiếng việt", "日本語", "한국어"] {
                let folder = root.path().join(name);
                std::fs::create_dir(&folder).unwrap();
                std::fs::write(folder.join("a.txt"), name).unwrap();
                scope.spawn(move || {
                    for _ in 0..50 {
                        let read = |path: &str| std::fs::read_to_string(Path::new(path).join("a.txt")).unwrap();
                        assert_eq!(with_plain_path(&folder, |path| read(path.to_str().unwrap())).unwrap(), name);
                        assert_eq!(stand_in(&folder, || read(".")).unwrap(), name);
                    }
                });
            }
        });
        assert_eq!(std::env::current_dir().unwrap(), before);
    }

    #[test]
    fn names_are_ordered_by_number() {
        let order = |a: &str, b: &str| natural_order(Path::new(a), Path::new(b));
        assert_eq!(order("Trang 2.pdf", "trang 10.pdf"), Ordering::Less);
        assert_eq!(order("a", "b"), Ordering::Less);
        assert_eq!(order("b10c2", "b10c1"), Ordering::Greater);
        assert_eq!(order("x", "x"), Ordering::Equal);
    }

    #[test]
    fn local_times_go_back_and_forth() {
        let time = SystemTime::UNIX_EPOCH + Duration::from_secs(1_750_000_020);
        let [year, month, day, hour, minute] = local_time(time);
        assert_eq!(from_local_time([year, month, day, hour, minute, 0]), Some(time));
    }

    #[test]
    fn a_locked_file_cannot_be_locked_again() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("lock");
        assert!(lock_file(&path, false).is_err());
        let held = lock_file(&path, true).unwrap();
        assert!(lock_file(&path, true).is_err());
        drop(held);
        assert!(lock_file(&path, false).is_ok());
        assert!(free_space(folder.path()).is_some_and(|f| f > 0) && free_memory() > 1 << 20);
        let (mut a, mut b) = ([0; 16], [0; 16]);
        random(&mut a).unwrap();
        random(&mut b).unwrap();
        assert_ne!(a, b);
    }
}
