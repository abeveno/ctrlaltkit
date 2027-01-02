//! Gửi danh sách file cho cửa sổ chỉnh sửa đang mở, để mỗi lần chụp chỉ thêm một thẻ.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Item {
    pub path: PathBuf,
    /// Ảnh vừa chụp: file tạm, đọc xong thì xoá.
    #[serde(default)]
    pub captured: bool,
    #[serde(default)]
    pub title: String,
}

#[cfg(not(windows))]
#[path = "ipc/unix.rs"]
mod system;
#[cfg(windows)]
#[path = "ipc/win.rs"]
mod system;

pub use system::{listen, send};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn items_reach_the_listener() {
        let name = "FileConverterIpcTest";
        let item = Item { path: r"C:\ảnh\a.png".into(), captured: true, title: "Tiêu đề".into() };
        assert!(!send(name, std::slice::from_ref(&item)));
        let receiver = listen(name, || {});
        let sent = (0..100).any(|_| {
            std::thread::sleep(std::time::Duration::from_millis(20));
            send(name, std::slice::from_ref(&item))
        });
        assert!(sent);
        assert_eq!(receiver.try_recv().unwrap(), vec![item]);
    }
}
