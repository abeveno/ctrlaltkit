//! Những máy chủ đã được tin: mỗi dòng một khoá, "máy:cổng loại khoá". Khoá khác lần trước thì phải hỏi lại.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use fc_model::lang::tr;

use crate::{Answer, Around, Question, disk};

fn path(folder: &Path) -> PathBuf {
    folder.join("KnownServers.txt")
}

fn place(host: &str, port: u16) -> String {
    format!("{}:{port}", host.to_lowercase())
}

/// Chưa có file thì là chưa tin ai. Có mà không đọc được thì phải báo: coi như trống là quên hết những khoá đã tin.
fn read(path: &Path) -> Result<String> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(String::from_utf8_lossy(&bytes).into_owned()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(error) => Err(error).with_context(|| path.display().to_string()),
    }
}

/// Các khoá đã tin của một nơi: (loại, khoá).
pub fn known(folder: &Path, host: &str, port: u16) -> Result<Vec<(String, String)>> {
    let text = read(&path(folder))?;
    let place = place(host, port);
    let parts = text.lines().filter_map(|l| {
        let mut parts = l.split_whitespace();
        (parts.next()? == place).then_some(())?;
        Some((parts.next()?.to_owned(), parts.next()?.to_owned()))
    });
    Ok(parts.collect())
}

/// Ghi khoá mới, bỏ mọi khoá cũ của nơi đó.
pub fn learn(folder: &Path, host: &str, port: u16, kind: &str, key: &str) -> Result<()> {
    let (path, place) = (path(folder), place(host, port));
    let _turn = disk::turn(&path);
    let text = read(&path)?;
    let mut lines: Vec<String> = text.lines().filter(|l| l.split_whitespace().next().is_some_and(|p| p != place)).map(str::to_owned).collect();
    lines.push(format!("{place} {kind} {key}"));
    disk::replace(&path, (lines.join("\n") + "\n").as_bytes())
}

/// Hỏi người dùng rồi nhớ nếu họ muốn. Trả lỗi khi họ không đồng ý.
pub fn decide(around: &Around, question: Question, host: &str, port: u16, kind: &str, key: &str) -> Result<()> {
    match around.asker.ask(question) {
        Answer::Always => learn(&around.folder, host, port, kind, key),
        Answer::Once => Ok(()),
        _ => bail!("{}", tr("The connection was stopped because the server is not trusted.", "Đã ngừng nối vì máy chủ không được tin.")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_that_cannot_be_read_is_not_an_empty_one() {
        let folder = tempfile::tempdir().unwrap();
        assert!(known(folder.path(), "a.vn", 22).unwrap().is_empty());
        learn(folder.path(), "a.vn", 22, "k", "1").unwrap();
        learn(folder.path(), "b.vn", 22, "k", "2").unwrap();
        // Một byte hỏng không làm mất những dòng còn lại.
        let text = std::fs::read(path(folder.path())).unwrap();
        std::fs::write(path(folder.path()), [&b"\xff\xfe\n"[..], &text].concat()).unwrap();
        learn(folder.path(), "b.vn", 22, "k", "3").unwrap();
        assert_eq!(known(folder.path(), "A.vn", 22).unwrap(), [("k".to_owned(), "1".to_owned())]);
        assert_eq!(known(folder.path(), "b.vn", 22).unwrap(), [("k".to_owned(), "3".to_owned())]);
        // Không đọc được (ở đây nó là thư mục): báo lỗi và không ghi gì.
        std::fs::remove_file(path(folder.path())).unwrap();
        std::fs::create_dir(path(folder.path())).unwrap();
        assert!(known(folder.path(), "a.vn", 22).is_err() && learn(folder.path(), "a.vn", 22, "k", "4").is_err());
    }

    #[test]
    fn lists_written_at_once_keep_every_line() {
        let folder = tempfile::tempdir().unwrap();
        std::thread::scope(|scope| {
            for n in 0..8 {
                let folder = folder.path();
                scope.spawn(move || learn(folder, &format!("m{n}"), 22, "k", "1").unwrap());
            }
        });
        assert!((0..8).all(|n| known(folder.path(), &format!("m{n}"), 22).unwrap().len() == 1));
    }
}
