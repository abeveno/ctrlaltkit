//! Đọc chữ trong ảnh bằng chương trình Tesseract của máy.

use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail};
use fc_model::lang::{self, Language};
use fc_model::programs;
use image::RgbaImage;

use super::Word;
use crate::tr;

fn program() -> Option<PathBuf> {
    programs::find(&["tesseract"])
}

/// Mã của Tesseract, như "vie", "eng", "chi_sim".
pub fn languages() -> Vec<String> {
    let Some(result) = program().and_then(|p| Command::new(p).arg("--list-langs").stdin(Stdio::null()).output().ok()) else { return Vec::new() };
    // Dòng đầu là lời giới thiệu; "osd" chỉ để nhận ra chiều của trang.
    String::from_utf8_lossy(&result.stdout).lines().skip(1).map(|l| l.trim().to_owned()).filter(|l| !l.is_empty() && l != "osd").collect()
}

pub fn language_name(code: &str) -> String {
    let known = match code {
        "eng" => Some(Language::English),
        "vie" => Some(Language::Vietnamese),
        "ind" => Some(Language::Indonesian),
        "por" => Some(Language::Portuguese),
        "jpn" => Some(Language::Japanese),
        "kor" => Some(Language::Korean),
        "chi_sim" => Some(Language::SimplifiedChinese),
        "chi_tra" => Some(Language::TraditionalChinese),
        _ => None,
    };
    known.map_or_else(|| code.to_owned(), |language| format!("{} ({code})", language.name()))
}

/// Ngôn ngữ của giao diện kèm tiếng Anh, trong số đang có trên máy.
fn usual(installed: &[String]) -> String {
    let own = match lang::current() {
        Language::English => "eng",
        Language::Vietnamese => "vie",
        Language::Indonesian => "ind",
        Language::Portuguese => "por",
        Language::Japanese => "jpn",
        Language::Korean => "kor",
        Language::SimplifiedChinese => "chi_sim",
        Language::TraditionalChinese => "chi_tra",
    };
    let mut wanted = vec![own];
    if own != "eng" {
        wanted.push("eng");
    }
    wanted.retain(|w| installed.iter().any(|i| i == w));
    if wanted.is_empty() { installed.first().cloned().unwrap_or_default() } else { wanted.join("+") }
}

pub fn lines(image: &RgbaImage, language: &str) -> Result<Vec<Vec<Word>>> {
    let program = program().context(tr("Reading text in pictures needs Tesseract. On Bazzite open a terminal and run: brew install tesseract tesseract-lang", "Đọc chữ trong ảnh cần Tesseract. Trên Bazzite hãy mở cửa sổ dòng lệnh và chạy: brew install tesseract tesseract-lang"))?;
    let installed = languages();
    let language = if language.is_empty() { usual(&installed) } else { language.to_owned() };
    if language.is_empty() || !language.split('+').all(|l| installed.iter().any(|i| i == l)) {
        bail!("{} {language}", tr("Tesseract has no data for this language:", "Tesseract chưa có dữ liệu của tiếng này:"));
    }
    let mut child = Command::new(program).args(["stdin", "stdout", "-l", &language, "tsv"]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?;
    let mut input = child.stdin.take().context("no input pipe")?;
    let picture = crate::output::png_bytes(image)?;
    // Ghi ở luồng khác để không bên nào chờ bên nào.
    let writer = std::thread::spawn(move || input.write_all(&picture));
    let result = child.wait_with_output()?;
    let _ = writer.join();
    if !result.status.success() {
        bail!("tesseract: {}", result.status);
    }
    Ok(parse(&String::from_utf8_lossy(&result.stdout)))
}

/// Bảng của Tesseract: cấp, trang, khối, đoạn, dòng, từ, trái, trên, rộng, cao, độ tin cậy, chữ. Cấp 5 là một từ.
fn parse(table: &str) -> Vec<Vec<Word>> {
    let mut lines: Vec<([&str; 4], Vec<Word>)> = Vec::new();
    for row in table.lines() {
        let cells: Vec<&str> = row.splitn(12, '\t').collect();
        let [level, page, block, paragraph, line, _, x, y, width, height, _, text] = cells[..] else { continue };
        let size = |cell: &str| cell.parse::<f32>().unwrap_or(0.0);
        if level != "5" || text.trim().is_empty() {
            continue;
        }
        let place = [page, block, paragraph, line];
        if lines.last().is_none_or(|(last, _)| *last != place) {
            lines.push((place, Vec::new()));
        }
        let word = Word { text: text.trim().to_owned(), x: size(x), y: size(y), width: size(width), height: size(height) };
        lines.last_mut().expect("vừa thêm").1.push(word);
    }
    lines.into_iter().map(|(_, words)| words).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_table_becomes_lines() {
        let table = "level\tpage_num\tblock_num\tpar_num\tline_num\tword_num\tleft\ttop\twidth\theight\tconf\ttext\n4\t1\t1\t1\t1\t0\t1\t2\t30\t9\t-1\t\n5\t1\t1\t1\t1\t1\t1\t2\t10\t9\t96.1\tXin\n5\t1\t1\t1\t1\t2\t14\t2\t17\t9\t95\tchào\n5\t1\t1\t1\t2\t1\t1\t20\t10\t9\t90\tbạn\n5\t1\t1\t1\t2\t2\t1\t20\t10\t9\t90\t \n";
        let lines = parse(table);
        assert_eq!(lines.iter().map(|l| super::super::join(l)).collect::<Vec<_>>(), ["Xin chào", "bạn"]);
        assert_eq!((lines[0][1].x, lines[1][0].y), (14.0, 20.0));
        assert!(parse("").is_empty());
    }
}
