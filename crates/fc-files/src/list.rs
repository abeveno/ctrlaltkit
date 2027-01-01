//! Liệt kê một thư mục và sắp xếp.

use std::cmp::Ordering;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use anyhow::{Context, Result};
use fc_model::paths::extension_of;
use fc_tools::system::{is_hidden, natural_order};

#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub path: PathBuf,
    pub name: String,
    pub folder: bool,
    /// Liên kết tới nơi khác; xoá hay chép nó không đụng tới nơi kia.
    pub link: bool,
    pub hidden: bool,
    /// Với thư mục thì chỉ có khi người dùng đã bảo đếm.
    pub size: Option<u64>,
    pub modified: Option<SystemTime>,
}

impl Item {
    pub fn of(path: &Path) -> std::io::Result<Item> {
        let metadata = path.symlink_metadata()?;
        let link = metadata.file_type().is_symlink();
        // Liên kết hỏng vẫn được liệt kê, như một file trống.
        let target = if link { path.metadata().unwrap_or_else(|_| metadata.clone()) } else { metadata.clone() };
        Ok(Item {
            name: path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned()),
            path: path.to_owned(),
            folder: target.is_dir(),
            link,
            hidden: is_hidden(&metadata),
            size: (!target.is_dir()).then(|| target.len()),
            modified: metadata.modified().ok(),
        })
    }

    pub fn extension(&self) -> String {
        if self.folder { String::new() } else { extension_of(&self.path) }
    }
}

pub fn list(folder: &Path) -> Result<Vec<Item>> {
    let entries = std::fs::read_dir(folder).with_context(|| folder.display().to_string())?;
    // `DirEntry::metadata` trên Windows không phải hỏi lại ổ đĩa, nên chỉ liên kết mới cần đọc riêng.
    Ok(entries
        .flatten()
        .filter_map(|entry| {
            let metadata = entry.metadata().ok()?;
            if metadata.file_type().is_symlink() {
                return Item::of(&entry.path()).ok();
            }
            Some(Item {
                name: entry.file_name().to_string_lossy().into_owned(),
                path: entry.path(),
                folder: metadata.is_dir(),
                link: false,
                hidden: is_hidden(&metadata),
                size: metadata.is_file().then(|| metadata.len()),
                modified: metadata.modified().ok(),
            })
        })
        .collect())
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Key {
    #[default]
    Name,
    Extension,
    Size,
    Modified,
}

/// Thư mục luôn đứng trước file, cả khi sắp ngược.
pub fn sort(items: &mut [Item], key: Key, reversed: bool) {
    items.sort_by(|a, b| {
        let by_name = || natural_order(Path::new(&a.name), Path::new(&b.name));
        let order = match key {
            Key::Name => Ordering::Equal,
            Key::Extension => a.extension().cmp(&b.extension()),
            Key::Size => a.size.cmp(&b.size),
            Key::Modified => a.modified.cmp(&b.modified),
        };
        let order = order.then_with(by_name);
        b.folder.cmp(&a.folder).then(if reversed { order.reverse() } else { order })
    });
}

/// Khớp một trong các mẫu cách nhau bằng ";" hoặc dấu cách, ví dụ "*.jpg;*.png". Mẫu không có `*` và `?` thì chỉ cần
/// nằm trong tên.
pub fn matches(name: &str, patterns: &str) -> bool {
    fn wild(name: &[char], pattern: &[char]) -> bool {
        // Nhớ chỗ dấu * gần nhất để lùi lại, nên không bùng nổ với mẫu nhiều dấu *.
        let (mut n, mut p, mut star) = (0, 0, None);
        while n < name.len() {
            match pattern.get(p) {
                Some('*') => {
                    star = Some((p, n));
                    p += 1;
                }
                Some(c) if *c == '?' || *c == name[n] => {
                    n += 1;
                    p += 1;
                }
                _ => match &mut star {
                    Some((at, from)) => {
                        *from += 1;
                        (p, n) = (*at + 1, *from);
                    }
                    None => return false,
                },
            }
        }
        pattern[p..].iter().all(|c| *c == '*')
    }
    let name = name.to_lowercase();
    let letters: Vec<char> = name.chars().collect();
    let mut patterns = patterns.split(';').map(str::trim).filter(|p| !p.is_empty()).peekable();
    if patterns.peek().is_none() {
        return true;
    }
    patterns.any(|pattern| {
        let pattern = pattern.to_lowercase();
        if !pattern.contains(['*', '?']) {
            return name.contains(&pattern);
        }
        // "*.*" theo thói quen từ thời DOS nghĩa là mọi file, kể cả file không có đuôi.
        pattern == "*.*" || wild(&letters, &pattern.chars().collect::<Vec<_>>())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::tree;

    #[test]
    fn listing_and_sorting() {
        let folder = tree(&["b10.txt", "b2.txt", "a.zip", "z/", "x/"]);
        std::fs::write(folder.path().join("b2.txt"), "dài hơn nhiều").unwrap();
        let mut items = list(folder.path()).unwrap();
        let mut names = |key, reversed| {
            sort(&mut items, key, reversed);
            items.iter().map(|i| i.name.clone()).collect::<Vec<_>>()
        };
        assert_eq!(names(Key::Name, false), ["x", "z", "a.zip", "b2.txt", "b10.txt"]);
        assert_eq!(names(Key::Name, true), ["z", "x", "b10.txt", "b2.txt", "a.zip"]);
        assert_eq!(names(Key::Extension, false)[2..], ["b2.txt", "b10.txt", "a.zip"]);
        assert_eq!(names(Key::Size, true)[2], "b2.txt");
        assert!(list(&folder.path().join("none")).is_err());
    }

    #[test]
    fn patterns() {
        assert!(matches("Ảnh.JPG", "*.png;*.jpg"));
        assert!(matches("báo cáo.docx", "CÁO"));
        assert!(matches("README", "*.*"));
        assert!(matches("a1b", "a?b") && !matches("a12b", "a?b"));
        assert!(matches("aXbXc", "a*b*c") && !matches("aXbX", "a*b*c"));
        assert!(matches("gì cũng được", "  "));
        assert!(!matches(&"a".repeat(200), &("a*".repeat(50) + "b")));
    }
}
