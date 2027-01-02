//! Vài việc nhỏ phải hỏi hệ điều hành. Hai bản có cùng các hàm.

#[cfg(not(windows))]
#[path = "system/unix.rs"]
mod platform;
#[cfg(windows)]
#[path = "system/win.rs"]
mod platform;

pub use platform::*;

#[cfg(test)]
mod tests {
    use std::cmp::Ordering;
    use std::path::Path;
    use std::time::{Duration, SystemTime};

    use super::*;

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
