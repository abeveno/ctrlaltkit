//! Truyện tranh CBZ và CBR: một thư mục ảnh được nén lại.

use std::io;
use std::path::Path;

use anyhow::Result;

use crate::epub::Package;
use crate::html::picture_page;
use crate::markup::{find, parse_xml};
use crate::model::Book;
use crate::{BookError, damaged};

/// Tổng dung lượng sau khi giải nén tối đa.
const LARGEST: usize = 4 << 30;

/// "trang 10" đứng sau "trang 9".
fn natural_key(name: &str) -> Vec<(u64, String)> {
    let mut key = Vec::new();
    let mut rest = name;
    while !rest.is_empty() {
        let digits = rest.find(|c: char| !c.is_ascii_digit()).unwrap_or(rest.len());
        let number = rest[..digits].parse().unwrap_or(u64::MAX);
        rest = &rest[digits..];
        let letters = rest.find(|c: char| c.is_ascii_digit()).unwrap_or(rest.len());
        key.push((if digits == 0 { 0 } else { number }, rest[..letters].to_owned()));
        rest = &rest[letters..];
    }
    key
}

fn is_page(name: &str) -> bool {
    let file = name.rsplit('/').next().unwrap_or_default();
    [".jpg", ".jpeg", ".png", ".gif", ".webp", ".bmp"].iter().any(|e| file.ends_with(e)) && !file.starts_with('.') && !name.starts_with("__macosx/")
}

fn assemble(mut files: Vec<(String, Vec<u8>)>, info: Option<String>) -> Result<Book> {
    files.sort_by_cached_key(|(name, _)| natural_key(name));
    let mut book = Book { comic: true, ..Default::default() };
    for (_, data) in files {
        if let Some(index) = book.add_resource(data) {
            book.chapters.push(picture_page(index));
        }
    }
    if book.chapters.is_empty() {
        return Err(damaged("no pictures"));
    }
    book.cover = Some(0);
    if let Some(info) = info {
        let nodes = parse_xml(&info);
        let field = |name: &str| find(&nodes, name).map(|e| e.content().trim().to_owned()).unwrap_or_default();
        let (title, series, number) = (field("Title"), field("Series"), field("Number"));
        let volume = [series, number].into_iter().filter(|t| !t.is_empty()).collect::<Vec<_>>().join(" #");
        book.meta.title = [volume, title].into_iter().filter(|t| !t.is_empty()).collect::<Vec<_>>().join(" – ");
        book.meta.authors = field("Writer").split(',').map(str::to_owned).collect();
        book.meta.publisher = field("Publisher");
        book.meta.language = field("LanguageISO");
        book.right_to_left = field("Manga") == "YesAndRightToLeft";
    }
    Ok(book)
}

pub fn read_zip(data: Vec<u8>) -> Result<Book> {
    let mut package = Package::open(data)?;
    let names: Vec<String> = package.names().map(str::to_owned).collect();
    let mut files = Vec::new();
    let (mut total, mut unread) = (0, false);
    for name in names.iter().filter(|n| is_page(n)) {
        match package.bytes(name) {
            Some(data) => {
                total += data.len();
                files.push((name.clone(), data));
            }
            None => unread = true,
        }
        if total > LARGEST {
            return Err(damaged("too large"));
        }
    }
    if files.is_empty() && unread {
        return Err(BookError::Protected.into());
    }
    let info = names.iter().find(|n| n.ends_with("comicinfo.xml")).and_then(|n| package.text(n));
    assemble(files, info)
}

#[derive(Default)]
struct Pages {
    files: Vec<(String, Vec<u8>)>,
    total: usize,
}

impl rarchive::Sink for Pages {
    fn begin(&mut self, entry: &rarchive::Entry) -> io::Result<bool> {
        let name = entry.name.replace('\\', "/").to_lowercase();
        let wanted = !entry.is_dir && !entry.is_link && (is_page(&name) || name.ends_with("comicinfo.xml"));
        if wanted {
            self.files.push((name, Vec::new()));
        }
        Ok(wanted)
    }

    fn data(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.total += bytes.len();
        if self.total > LARGEST {
            return Err(io::Error::other("too large"));
        }
        if let Some((_, data)) = self.files.last_mut() {
            data.extend_from_slice(bytes);
        }
        Ok(())
    }

    fn end(&mut self, _: &rarchive::Entry) -> io::Result<()> {
        Ok(())
    }
}

pub fn read_rar(path: &Path) -> Result<Book> {
    let explain = |error: rarchive::Error| match error {
        rarchive::Error::NeedPassword | rarchive::Error::BadPassword => BookError::Protected.into(),
        rarchive::Error::Io(error) => error.into(),
        other => damaged(other.to_string()),
    };
    // Nhiều file `.cbr` thật ra là ZIP đổi tên.
    let mut head = [0; 2];
    io::Read::read_exact(&mut std::fs::File::open(path)?, &mut head).map_err(|e| damaged(e.to_string()))?;
    if head == *b"PK" {
        return read_zip(std::fs::read(path)?);
    }
    let mut pages = Pages::default();
    rarchive::Archive::open(path).map_err(explain)?.extract(&mut pages).map_err(explain)?;
    let mut files = pages.files;
    let info = files.iter().position(|(n, _)| n.ends_with("comicinfo.xml")).map(|i| String::from_utf8_lossy(&files.remove(i).1).into_owned());
    assemble(files, info)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn pages_in_natural_order() {
        let mut zip = zip::ZipWriter::new(io::Cursor::new(Vec::new()));
        for (name, data) in [("p10.png", "\u{89}PNG-10"), ("p2.png", "x"), ("__MACOSX/p1.png", "y"), ("p9.jpg", "z"), ("ComicInfo.xml", "<ComicInfo><Series>Bộ</Series><Number>3</Number><Manga>YesAndRightToLeft</Manga></ComicInfo>")] {
            zip.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
            if name.starts_with('p') {
                zip.write_all(b"\x89PNG").unwrap();
            }
            zip.write_all(data.as_bytes()).unwrap();
        }
        let book = read_zip(zip.finish().unwrap().into_inner()).unwrap();
        assert_eq!((book.chapters.len(), book.meta.title.as_str(), book.right_to_left), (3, "Bộ #3", true));
        assert!(book.resources[0].data.ends_with(b"x") && book.resources[1].data.ends_with(b"z"));
    }
}
