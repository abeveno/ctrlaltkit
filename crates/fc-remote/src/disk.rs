//! Ghi những file không được phép mất: tới hẳn đĩa rồi mới thay bản cũ, và hai cửa sổ không ghi đè nhau.

use std::fs::{File, OpenOptions, TryLockError};
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};

/// Đẩy một file đã ghi xong, và tên của nó, xuống đĩa.
pub fn settle(path: &Path) -> std::io::Result<()> {
    // Windows chỉ cho đẩy khi file được mở để ghi.
    OpenOptions::new().write(true).open(path)?.sync_all()?;
    #[cfg(unix)]
    if let Some(folder) = path.parent() {
        // Có hệ file không cho làm việc này với thư mục; nội dung thì đã xuống đĩa rồi.
        let _ = File::open(folder).and_then(|f| f.sync_all());
    }
    Ok(())
}

/// Ghi ra tên tạm, tới hẳn đĩa, rồi mới thay. Chỉ người dùng này đọc được.
pub fn replace(path: &Path, data: &[u8]) -> Result<()> {
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    // Hai lần ghi cùng lúc, dù cùng một chương trình, cũng không được dùng chung tên tạm.
    static COUNTER: AtomicU32 = AtomicU32::new(0);
    let draft = path.with_extension(format!("{}-{}.tmp", std::process::id(), COUNTER.fetch_add(1, Ordering::Relaxed)));
    let write = || -> std::io::Result<()> {
        let mut options = OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let mut file = options.open(&draft)?;
        file.write_all(data)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&draft, path)?;
        #[cfg(unix)]
        settle(path)?;
        Ok(())
    };
    write().inspect_err(|_| drop(std::fs::remove_file(&draft))).with_context(|| path.display().to_string())
}

/// Thư mục tạm chỉ người dùng này vào được; đã có sẵn thì là lỗi, vì có thể do người khác bày ra.
pub fn private_folder(path: &Path) -> std::io::Result<()> {
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(path)
}

/// Giữ lượt ghi cho tới khi bỏ ra. Cửa sổ khác giữ quá lâu, hay ổ đĩa không biết khoá, thì vẫn làm tiếp:
/// thà có thể mất một thay đổi cùng lúc còn hơn không lưu được gì.
pub fn turn(path: &Path) -> Option<File> {
    // Đẩy xuống một ổ đĩa đang bận có thể mất cả giây, nên người đang giữ không hẳn là bị treo.
    const WAIT: Duration = Duration::from_secs(if cfg!(test) { 60 } else { 10 });
    std::fs::create_dir_all(path.parent()?).ok()?;
    let since = Instant::now();
    loop {
        // Trình diệt virus có khi giữ file trong chốc lát, nên mở không được cũng thử lại.
        match OpenOptions::new().write(true).create(true).truncate(false).open(path.with_extension("lock")) {
            Ok(file) => match file.try_lock() {
                Ok(()) => return Some(file),
                Err(TryLockError::WouldBlock) => {}
                Err(TryLockError::Error(_)) => return None,
            },
            Err(_) if since.elapsed() > Duration::from_secs(1) => return None,
            Err(_) => {}
        }
        if since.elapsed() > WAIT {
            return None;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}
