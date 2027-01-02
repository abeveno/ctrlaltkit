//! Việc của trình quản lý file: liệt kê, chép, chuyển, xoá, đổi tên hàng loạt, tìm, so hai thư mục.
//!
//! Mọi hàm ghi đĩa đều giữ nguyên bản gốc khi có lỗi: chép qua tên tạm rồi mới đổi tên, chuyển sang ổ khác thì chép
//! xong mới xoá bản cũ, và không bao giờ đi xuyên qua liên kết thư mục.

pub mod compare;
pub mod extract;
pub mod list;
pub mod rename;
pub mod search;
#[cfg_attr(windows, path = "system/win.rs")]
#[cfg_attr(not(windows), path = "system/unix.rs")]
pub mod system;
pub mod transfer;

pub use list::{Item, list};
pub use transfer::{Choice, Clash, Progress, Report, copy, create_folder, delete, move_to};

#[cfg(test)]
mod testing {
    use std::path::{Path, PathBuf};

    /// Cây file để thử: "a/b.txt" là file chứa đúng tên của nó, "c/" là thư mục trống.
    pub fn tree(names: &[&str]) -> tempfile::TempDir {
        let folder = tempfile::tempdir().unwrap();
        for name in names {
            let path = folder.path().join(name);
            if name.ends_with('/') {
                std::fs::create_dir_all(path).unwrap();
            } else {
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, name).unwrap();
            }
        }
        folder
    }

    /// Mọi thứ trong thư mục: "đường/dẫn=nội dung", thư mục kết thúc bằng "/".
    pub fn contents(folder: &Path) -> Vec<String> {
        fn walk(root: &Path, folder: &Path, found: &mut Vec<String>) {
            for entry in std::fs::read_dir(folder).unwrap().flatten() {
                let path: PathBuf = entry.path();
                let name = path.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/");
                if path.is_dir() {
                    found.push(format!("{name}/"));
                    walk(root, &path, found);
                } else {
                    found.push(format!("{name}={}", std::fs::read_to_string(&path).unwrap()));
                }
            }
        }
        let mut found = Vec::new();
        walk(folder, folder, &mut found);
        found.sort();
        found
    }
}
