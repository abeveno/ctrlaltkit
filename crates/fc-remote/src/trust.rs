//! Những máy chủ đã được tin: mỗi dòng một khoá, "máy:cổng loại khoá". Khoá khác lần trước thì phải hỏi lại.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use fc_model::lang::tr;

use crate::{Answer, Around, Question};

fn path(folder: &Path) -> PathBuf {
    folder.join("KnownServers.txt")
}

fn place(host: &str, port: u16) -> String {
    format!("{}:{port}", host.to_lowercase())
}

/// Các khoá đã tin của một nơi: (loại, khoá).
pub fn known(folder: &Path, host: &str, port: u16) -> Vec<(String, String)> {
    let text = std::fs::read_to_string(path(folder)).unwrap_or_default();
    let place = place(host, port);
    let parts = text.lines().filter_map(|l| {
        let mut parts = l.split_whitespace();
        (parts.next()? == place).then_some(())?;
        Some((parts.next()?.to_owned(), parts.next()?.to_owned()))
    });
    parts.collect()
}

/// Ghi khoá mới, bỏ mọi khoá cũ của nơi đó.
pub fn learn(folder: &Path, host: &str, port: u16, kind: &str, key: &str) -> Result<()> {
    let (path, place) = (path(folder), place(host, port));
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    let mut lines: Vec<String> = text.lines().filter(|l| l.split_whitespace().next().is_some_and(|p| p != place)).map(str::to_owned).collect();
    lines.push(format!("{place} {kind} {key}"));
    std::fs::create_dir_all(folder)?;
    let draft = path.with_extension(format!("{}.tmp", std::process::id()));
    std::fs::write(&draft, lines.join("\n") + "\n")?;
    std::fs::rename(&draft, &path).with_context(|| path.display().to_string())
}

/// Hỏi người dùng rồi nhớ nếu họ muốn. Trả lỗi khi họ không đồng ý.
pub fn decide(around: &Around, question: Question, host: &str, port: u16, kind: &str, key: &str) -> Result<()> {
    match around.asker.ask(question) {
        Answer::Always => learn(&around.folder, host, port, kind, key),
        Answer::Once => Ok(()),
        _ => bail!("{}", tr("The connection was stopped because the server is not trusted.", "Đã ngừng nối vì máy chủ không được tin.")),
    }
}
