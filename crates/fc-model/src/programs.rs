//! Tìm chương trình có sẵn trên máy Linux: trong PATH, trong Homebrew hoặc dưới dạng Flatpak.

use std::path::{Path, PathBuf};
use std::process::Command;

/// Bazzite và các bản Fedora chỉ đọc cài chương trình dòng lệnh bằng Homebrew, mà ứng dụng mở từ menu thì không có PATH ấy.
const MORE: [&str; 3] = ["/home/linuxbrew/.linuxbrew/bin", "/usr/local/bin", "/usr/bin"];

/// Chương trình đầu tiên tìm thấy.
pub fn find(names: &[&str]) -> Option<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let folders: Vec<PathBuf> = std::env::split_paths(&path).filter(|f| f.is_absolute()).chain(MORE.iter().map(PathBuf::from)).collect();
    names.iter().flat_map(|name| folders.iter().map(move |f| f.join(name))).find(|p| p.is_file())
}

/// Lệnh chạy một ứng dụng Flatpak; nó chỉ thấy thêm `folder`. `None` nếu chưa cài.
pub fn flatpak(id: &str, folder: &Path) -> Option<Command> {
    let own = std::env::var_os("HOME").map(|home| Path::new(&home).join(".local/share/flatpak/app"));
    let installed = [Some(PathBuf::from("/var/lib/flatpak/app")), own].into_iter().flatten().any(|f| f.join(id).join("current").exists());
    let mut command = Command::new(find(&["flatpak"]).filter(|_| installed)?);
    command.arg("run").arg(format!("--filesystem={}", folder.display())).arg(id);
    Some(command)
}

/// File font hợp nhất với một mẫu của fontconfig như "sans:lang=ja", và số thứ tự của font trong file.
pub fn font(pattern: &str) -> Option<(PathBuf, u32)> {
    let result = Command::new(find(&["fc-match"])?).args(["-f", "%{index}:%{file}", "--", pattern]).output().ok()?;
    let text = String::from_utf8(result.stdout).ok()?;
    let (index, file) = text.split_once(':')?;
    // 16 bit cao là số thứ tự của một kiểu có sẵn trong font biến thiên.
    let index = index.parse::<u32>().ok()? & 0xffff;
    Some((PathBuf::from(file), index)).filter(|(file, _)| file.is_file())
}

/// Địa chỉ `file://` của một đường dẫn tuyệt đối.
pub fn file_uri(path: &Path) -> String {
    use std::os::unix::ffi::OsStrExt;
    let mut uri = "file://".to_owned();
    for byte in path.as_os_str().as_bytes() {
        match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'/' | b'-' | b'_' | b'.' | b'~' => uri.push(*byte as char),
            _ => uri.push_str(&format!("%{byte:02X}")),
        }
    }
    uri
}

/// Ngược lại với `file_uri`.
pub fn path_of_uri(uri: &str) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStringExt;
    let text = uri.strip_prefix("file://")?.as_bytes();
    let mut bytes = Vec::with_capacity(text.len());
    let mut at = 0;
    while at < text.len() {
        let code = (text[at] == b'%').then(|| text.get(at + 1..at + 3)).flatten().and_then(|t| std::str::from_utf8(t).ok()).and_then(|t| u8::from_str_radix(t, 16).ok());
        bytes.push(code.unwrap_or(text[at]));
        at += if code.is_some() { 3 } else { 1 };
    }
    Some(PathBuf::from(std::ffi::OsString::from_vec(bytes)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_go_both_ways() {
        let path = Path::new("/home/a/Ảnh đẹp/50% #1?.png");
        let uri = file_uri(path);
        assert!(uri.is_ascii() && !uri.contains([' ', '#', '?']), "{uri}");
        assert_eq!(path_of_uri(&uri).unwrap(), path);
        assert_eq!(path_of_uri("https://a"), None);
        assert_eq!(path_of_uri("file:///a%zz%4").unwrap(), Path::new("/a%zz%4"));
        assert!(find(&["không có", "sh"]).is_some());
    }
}
