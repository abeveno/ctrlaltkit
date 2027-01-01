//! Tìm file theo tên, nội dung, dung lượng và ngày.

use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::time::{Duration, SystemTime};

use crate::list::{Item, list, matches};
use crate::transfer::Progress;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Query {
    pub names: String,
    /// Chữ nằm trong file, không phân biệt hoa thường.
    pub text: String,
    pub subfolders: bool,
    pub hidden: bool,
    /// Byte; 0 là không giới hạn.
    pub at_least: u64,
    pub at_most: u64,
    /// Sửa trong chừng này ngày gần đây; 0 là không giới hạn.
    pub days: u32,
}

/// Một ký tự cần tìm: byte của chữ thường và chữ hoa.
type Letter = [Vec<u8>; 2];

/// Chữ cần tìm viết bằng UTF-8 và UTF-16.
struct Needle([Vec<Letter>; 2]);

impl Needle {
    fn new(text: &str) -> Needle {
        let forms = |c: char| [c.to_lowercase().collect::<String>(), c.to_uppercase().collect::<String>()];
        Needle([
            text.chars().map(|c| forms(c).map(String::into_bytes)).collect(),
            text.chars().map(|c| forms(c).map(|f| f.encode_utf16().flat_map(u16::to_le_bytes).collect())).collect(),
        ])
    }

    /// Chiều dài lớn nhất tính bằng byte, để hai khúc đọc liền nhau gối lên nhau đủ.
    fn longest(&self) -> usize {
        let length = |letters: &Vec<Letter>| letters.iter().map(|l| l[0].len().max(l[1].len())).sum::<usize>();
        self.0.iter().map(length).max().unwrap_or(0)
    }

    fn is_in(&self, data: &[u8]) -> bool {
        self.0.iter().any(|letters| {
            let Some(first) = letters.first() else { return true };
            let starts = [first[0].first(), first[1].first()];
            data.iter().enumerate().any(|(at, byte)| {
                starts.contains(&Some(byte)) && letters.iter().try_fold(&data[at..], |rest, [lower, upper]| rest.strip_prefix(&lower[..]).or_else(|| rest.strip_prefix(&upper[..]))).is_some()
            })
        })
    }
}

fn contains(path: &Path, needle: &Needle, progress: &Progress) -> std::io::Result<bool> {
    let mut file = File::open(path)?;
    let mut data = Vec::new();
    loop {
        // Giữ lại phần cuối của khúc trước, vì chữ cần tìm có thể nằm vắt qua hai khúc.
        let kept = data.len().min(needle.longest());
        data.drain(..data.len() - kept);
        if (&mut file).take(1 << 20).read_to_end(&mut data)? == 0 || progress.is_canceled() {
            return Ok(false);
        }
        if needle.is_in(&data) {
            return Ok(true);
        }
    }
}

/// Tìm trong `folder`, gọi `found` với từng mục ngay khi thấy. Thư mục không đọc được thì bỏ qua.
pub fn search(folder: &Path, query: &Query, progress: &Progress, found: &mut dyn FnMut(Item)) {
    let needle = (!query.text.is_empty()).then(|| Needle::new(&query.text));
    let since = (query.days > 0).then(|| SystemTime::now() - Duration::from_secs(query.days as u64 * 86_400));
    let only_files = needle.is_some() || query.at_least > 0 || query.at_most > 0;
    let mut folders = vec![folder.to_owned()];
    while let Some(folder) = folders.pop() {
        progress.start(&folder);
        for item in list(&folder).unwrap_or_default() {
            if progress.is_canceled() {
                return;
            }
            if item.hidden && !query.hidden {
                continue;
            }
            if item.folder && !item.link && query.subfolders {
                folders.push(item.path.clone());
            }
            let size = item.size.unwrap_or(0);
            let fits = !(item.folder && only_files)
                && matches(&item.name, &query.names)
                && size >= query.at_least
                && (query.at_most == 0 || size <= query.at_most)
                && since.is_none_or(|since| item.modified.is_some_and(|m| m >= since));
            if fits && needle.as_ref().is_none_or(|n| contains(&item.path, n, progress).unwrap_or(false)) {
                found(item);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::tree;

    fn run(folder: &Path, query: Query) -> Vec<String> {
        let mut names = Vec::new();
        search(folder, &Query { subfolders: true, ..query }, &Progress::default(), &mut |item| names.push(item.name));
        names.sort();
        names
    }

    #[test]
    fn by_name_text_and_size() {
        let folder = tree(&["a.txt", "sub/b.txt", "sub/deep/c.log", "text/"]);
        let root = folder.path();
        std::fs::write(root.join("a.txt"), "Hôm nay ĐI CHỢ").unwrap();
        std::fs::write(root.join("sub/b.txt"), "đi chợ mua cá".encode_utf16().flat_map(u16::to_le_bytes).collect::<Vec<_>>()).unwrap();
        let names = |names: &str| Query { names: names.into(), ..Query::default() };
        assert_eq!(run(root, names("*.txt")), ["a.txt", "b.txt"]);
        assert_eq!(run(root, names("te")), ["text"]);
        assert_eq!(run(root, Query { text: "Đi chợ".into(), ..Query::default() }), ["a.txt", "b.txt"]);
        assert_eq!(run(root, Query { text: "không có".into(), ..Query::default() }), [""; 0]);
        assert_eq!(run(root, Query { at_most: 15, ..names("*") }), ["c.log"]);
        assert_eq!(run(root, Query { days: 1, ..names("*.log") }), ["c.log"]);
        let mut flat = Vec::new();
        search(root, &names("*.txt"), &Progress::default(), &mut |item| flat.push(item.name));
        assert_eq!(flat, ["a.txt"]);
    }

    #[test]
    fn text_across_two_chunks() {
        let folder = tree(&["a"]);
        let mut data = vec![b'.'; (1 << 20) - 3];
        data.extend(b"needle");
        std::fs::write(folder.path().join("a"), &data).unwrap();
        assert_eq!(run(folder.path(), Query { text: "NEEDLE".into(), ..Query::default() }), ["a"]);
    }
}
