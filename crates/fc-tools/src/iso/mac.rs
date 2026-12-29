//! Gắn đĩa bằng `hdiutil` vào một thư mục tạm, không hiện trên màn hình nền.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Result, bail};
use fc_engine::platform::temporary_file;

/// Đĩa được tháo ra khi biến này mất.
pub struct Disc {
    root: PathBuf,
}

impl Disc {
    pub fn mount(path: &Path) -> Result<Disc> {
        let root = temporary_file("disc");
        std::fs::create_dir(&root)?;
        // Có biến này ngay từ đây để thư mục tạm luôn được dọn.
        let disc = Disc { root };
        let result = Command::new("/usr/bin/hdiutil").args(["attach", "-readonly", "-nobrowse", "-noautoopen", "-noverify", "-mountpoint"]).arg(&disc.root).arg(path).stdin(Stdio::null()).output()?;
        if !result.status.success() {
            bail!("hdiutil: {}", String::from_utf8_lossy(&result.stderr).trim());
        }
        Ok(disc)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }
}

impl Drop for Disc {
    fn drop(&mut self) {
        let _ = Command::new("/usr/bin/hdiutil").args(["detach", "-force"]).arg(&self.root).stdin(Stdio::null()).output();
        // Chỉ xoá được khi đã tháo đĩa và thư mục trống.
        let _ = std::fs::remove_dir(&self.root);
    }
}
