//! Gắn đĩa chỉ để đọc bằng `udisksctl`, dịch vụ mà trình quản lý file của Linux cũng dùng; không cần mật khẩu.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail};
use fc_model::programs;

/// Đĩa được tháo ra khi biến này mất.
pub struct Disc {
    device: String,
    root: PathBuf,
}

fn udisks(arguments: &[&str], file: Option<&Path>) -> Result<String> {
    let program = programs::find(&["udisksctl"]).context("udisksctl is not installed")?;
    let result = Command::new(program).args(arguments).args(file).arg("--no-user-interaction").env("LC_ALL", "C").stdin(Stdio::null()).output()?;
    if !result.status.success() {
        bail!("udisksctl: {}", String::from_utf8_lossy(&result.stderr).trim());
    }
    Ok(String::from_utf8_lossy(&result.stdout).trim().to_owned())
}

/// "Mapped file /a.iso as /dev/loop0." và "Mounted /dev/loop0 at /run/media/a/TÊN"; bản cũ có dấu chấm ở cuối.
fn last_path<'a>(text: &'a str, before: &str) -> Option<&'a str> {
    let at = text.rfind(before)? + before.len() - 1;
    Some(text[at..].trim_end_matches(['.', '\n'])).filter(|p| p.len() > 1)
}

impl Disc {
    pub fn mount(path: &Path) -> Result<Disc> {
        let text = udisks(&["loop-setup", "--read-only", "--file"], Some(&std::path::absolute(path)?))?;
        let device = last_path(&text, " as /").context("no loop device")?.to_owned();
        // Có biến này ngay từ đây để thiết bị luôn được tháo.
        let mut disc = Disc { device, root: PathBuf::new() };
        let text = udisks(&["mount", "--options", "ro,nosuid,nodev,noexec", "--block-device", &disc.device], None)?;
        disc.root = last_path(&text, " at /").context("no mount point")?.into();
        Ok(disc)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }
}

impl Drop for Disc {
    fn drop(&mut self) {
        if !self.root.as_os_str().is_empty() {
            let _ = udisks(&["unmount", "--force", "--block-device", &self.device], None);
        }
        let _ = udisks(&["loop-delete", "--block-device", &self.device], None);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn answers_are_understood() {
        assert_eq!(super::last_path("Mapped file /a as /b.iso as /dev/loop12.", " as /"), Some("/dev/loop12"));
        assert_eq!(super::last_path("Mounted /dev/loop12 at /run/media/a/Đĩa 1", " at /"), Some("/run/media/a/Đĩa 1"));
        assert_eq!(super::last_path("error", " at /"), None);
    }
}
