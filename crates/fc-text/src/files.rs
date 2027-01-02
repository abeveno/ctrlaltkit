//! Tìm và thay trong nhiều file của một thư mục.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use anyhow::{Context, Result, bail};
use fc_model::lang::tr;
use rayon::prelude::*;

use crate::Document;
use crate::search::Finder;

#[derive(Clone, Debug)]
pub struct Hit {
    pub path: PathBuf,
    /// Dòng tính từ 0, và chỗ khớp trong dòng tính bằng ký tự.
    pub line: usize,
    pub start: usize,
    pub length: usize,
    pub text: String,
}

#[derive(Default)]
pub struct Hunt {
    pub canceled: AtomicBool,
    pub files: AtomicUsize,
}

/// File lớn hơn mức này không phải chữ để đọc.
const BIGGEST: u64 = 64 << 20;
const MOST: usize = 50_000;

/// "*.txt;*.md", "a*", "!*.min.js". Không có dấu sao thì tìm trong tên.
fn fits(name: &str, wanted: &str) -> bool {
    let name = name.to_lowercase();
    let star = |pattern: &str| {
        let mut parts = pattern.split('*');
        let first = parts.next().unwrap_or_default();
        let Some(mut rest) = name.strip_prefix(first) else { return false };
        let parts: Vec<&str> = parts.collect();
        for (index, part) in parts.iter().enumerate() {
            if index + 1 == parts.len() {
                return rest.ends_with(part);
            }
            let Some(at) = rest.find(part) else { return false };
            rest = &rest[at + part.len()..];
        }
        rest.is_empty()
    };
    let wanted = wanted.to_lowercase();
    let (out, keep): (Vec<&str>, Vec<&str>) = wanted.split([';', ',', ' ']).filter(|p| !p.is_empty()).partition(|p| p.starts_with('!'));
    let one = |p: &str| if p.contains('*') { star(p) } else { name.contains(p) };
    (keep.is_empty() || keep.iter().any(|p| one(p))) && !out.iter().any(|p| one(&p[1..]))
}

fn list(folder: &Path, names: &str, deep: bool, hunt: &Hunt) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut waiting = vec![folder.to_owned()];
    while let Some(folder) = waiting.pop() {
        for entry in std::fs::read_dir(&folder).into_iter().flatten().flatten() {
            if hunt.canceled.load(Ordering::Relaxed) {
                return files;
            }
            let Ok(kind) = entry.file_type() else { continue };
            let name = entry.file_name().to_string_lossy().into_owned();
            if kind.is_dir() {
                // Thư mục của công cụ lập trình: hàng chục nghìn file không ai muốn tìm trong đó.
                if deep && !matches!(name.as_str(), ".git" | ".svn" | ".hg" | "node_modules" | "$RECYCLE.BIN" | "System Volume Information") {
                    waiting.push(entry.path());
                }
            } else if kind.is_file() && fits(&name, names) && entry.metadata().is_ok_and(|m| m.len() <= BIGGEST) {
                files.push(entry.path());
            }
        }
    }
    files.sort();
    files
}

fn load(path: &Path) -> Option<Document> {
    let bytes = std::fs::read(path).ok()?;
    let wide = bytes.starts_with(&[0xff, 0xfe]) || bytes.starts_with(&[0xfe, 0xff]);
    // File có byte 0 mà không phải UTF-16 thì không phải chữ.
    if !wide && bytes[..bytes.len().min(8000)].contains(&0) {
        return None;
    }
    Some(Document::from_bytes(bytes, None)).filter(|d| !d.is_binary())
}

pub fn hunt(folder: &Path, names: &str, deep: bool, finder: &Finder, hunt: &Hunt) -> Vec<Hit> {
    let found = AtomicUsize::new(0);
    let all: Vec<Vec<Hit>> = list(folder, names, deep, hunt)
        .into_par_iter()
        .map(|path| {
            if hunt.canceled.load(Ordering::Relaxed) || found.load(Ordering::Relaxed) >= MOST {
                return Vec::new();
            }
            hunt.files.fetch_add(1, Ordering::Relaxed);
            let Some(mut document) = load(&path) else { return Vec::new() };
            let hits = hits_in(&mut document, &path, finder);
            found.fetch_add(hits.len(), Ordering::Relaxed);
            hits
        })
        .collect();
    let mut hits = all.concat();
    hits.truncate(MOST);
    hits
}

/// Mọi chỗ khớp trong một văn bản, mỗi chỗ kèm chữ của dòng.
pub(crate) fn hits_in(document: &mut Document, path: &Path, finder: &Finder) -> Vec<Hit> {
    let text = document.whole();
    let rope = document.rope();
    finder.all(&text).filter(|r| !r.is_empty()).take(MOST).map(|range| {
        let at = rope.byte_to_char(range.start);
        let line = rope.char_to_line(at);
        Hit { path: path.to_owned(), line, start: at - rope.line_to_char(line), length: rope.byte_to_char(range.end) - at, text: document.line(line).chars().take(500).collect() }
    }).collect()
}

impl Document {
    pub fn hits(&mut self, path: &Path, finder: &Finder) -> Vec<Hit> {
        hits_in(self, path, finder)
    }
}

/// Thay trong các file này và lưu lại theo bảng mã của từng file. Trả về số chỗ đã thay và lỗi.
pub fn replace_in_files(files: &[PathBuf], finder: &Finder, with: &str, hunt: &Hunt) -> (usize, Vec<String>) {
    let results: Vec<Result<usize>> = files.par_iter().filter(|_| !hunt.canceled.load(Ordering::Relaxed)).map(|path| {
        let mut document = Document::open(path, None)?;
        // Không hoàn tác được, nên file nào lưu lại mà khác đi ở chỗ khác ngoài chỗ thay thì để yên.
        let reason = if document.is_binary() || document.broken {
            Some(tr("This file is not plain text, so it was left alone:", "File này không phải chữ thuần nên được để yên:"))
        } else {
            document.mixed.then(|| tr("This file mixes several kinds of line ends, so it was left alone:", "File này lẫn nhiều kiểu xuống dòng nên được để yên:"))
        };
        if let Some(reason) = reason {
            bail!("{reason} {}", path.display());
        }
        let count = document.replace_all(finder, with, None).with_context(|| path.display().to_string())?;
        if count > 0 {
            document.save(path)?;
        }
        Ok(count)
    }).collect();
    let errors = results.iter().filter_map(|r| r.as_ref().err()).map(|e| format!("{e:#}")).collect();
    (results.into_iter().flatten().sum(), errors)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Mode;

    #[test]
    fn names_with_stars() {
        for (name, wanted, fit) in [("a.TXT", "*.txt", true), ("a.txt.bak", "*.txt", false), ("Ảnh 1.md", "ảnh*;*.x", true), ("a.min.js", "*.js !*.min.js", false), ("b.js", "*.js,!*.min.js", true), ("đọc.md", "đọc", true), ("x", "", true), ("abcb", "a*b", true), ("ab", "a*b*c", false)] {
            assert_eq!(fits(name, wanted), fit, "{name} {wanted}");
        }
    }

    #[test]
    fn searching_and_replacing_in_a_folder() {
        let folder = tempfile::tempdir().unwrap();
        let at = |name: &str| folder.path().join(name);
        std::fs::create_dir_all(at("con/node_modules")).unwrap();
        std::fs::write(at("a.txt"), "một\r\nhai một\r\n").unwrap();
        std::fs::write(at("con/b.txt"), [0xff, 0xfe].into_iter().chain("Một".encode_utf16().flat_map(u16::to_le_bytes)).collect::<Vec<u8>>()).unwrap();
        std::fs::write(at("con/node_modules/c.txt"), "một").unwrap();
        std::fs::write(at("d.txt"), b"m\0t m\xe1\xbb\x99t").unwrap();
        let finder = Finder::new("một", Mode::Plain, false, false).unwrap();
        let hits = hunt(folder.path(), "*.txt", true, &finder, &Hunt::default());
        assert_eq!(hits.iter().map(|h| (h.path.file_name().unwrap().to_str().unwrap(), h.line, h.start, h.length)).collect::<Vec<_>>(), [("a.txt", 0, 0, 3), ("a.txt", 1, 4, 3), ("b.txt", 0, 0, 3)]);
        assert_eq!(hunt(folder.path(), "", false, &finder, &Hunt::default()).len(), 2);
        let files = [at("a.txt"), at("con/b.txt"), at("mất.txt")];
        let (count, errors) = replace_in_files(&files, &finder, "1", &Hunt::default());
        assert_eq!((count, errors.len()), (3, 1));
        assert_eq!(std::fs::read(at("a.txt")).unwrap(), b"1\r\nhai 1\r\n");
        assert_eq!(std::fs::read(at("con/b.txt")).unwrap(), [0xff, 0xfe, b'1', 0]);
    }

    #[test]
    fn files_that_would_be_damaged_are_left_alone() {
        let folder = tempfile::tempdir().unwrap();
        let binary = [b"%PDF mot\r\n".as_slice(), &[b'x'; 9000], b"\0\r"].concat();
        let files: Vec<PathBuf> = [binary.clone(), b"mot\r\nhai\n".to_vec(), b"mot\r\n".to_vec()].iter().enumerate().map(|(index, bytes)| {
            let path = folder.path().join(format!("{index}.txt"));
            std::fs::write(&path, bytes).unwrap();
            path
        }).collect();
        let finder = Finder::new("mot", Mode::Plain, false, false).unwrap();
        assert_eq!(hunt(folder.path(), "", true, &finder, &Hunt::default()).len(), 2);
        let (count, errors) = replace_in_files(&files, &finder, "1", &Hunt::default());
        assert_eq!((count, errors.len()), (1, 2));
        assert_eq!(std::fs::read(&files[0]).unwrap(), binary);
        assert_eq!(std::fs::read(&files[1]).unwrap(), b"mot\r\nhai\n");
        assert_eq!(std::fs::read(&files[2]).unwrap(), b"1\r\n");
    }
}
