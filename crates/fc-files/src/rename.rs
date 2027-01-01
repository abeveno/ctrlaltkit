//! Đổi tên hàng loạt theo mẫu.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use fc_model::lang::tr;
use fc_tools::system::local_time;

use crate::transfer::is_good_name;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Case {
    #[default]
    Keep,
    Lower,
    Upper,
    /// Viết hoa chữ đầu mỗi từ.
    Title,
    /// Bỏ dấu tiếng Việt: "Đường đi" thành "Duong di".
    Plain,
}

/// `[N]` tên cũ, `[N2-5]` chữ thứ 2 tới 5 của tên, `[E]` đuôi, `[C]` số thứ tự, `[P]` tên thư mục, `[YMD]` ngày sửa,
/// `[hm]` giờ sửa.
#[derive(Clone, Debug, PartialEq)]
pub struct Rule {
    pub name: String,
    pub extension: String,
    /// Nhiều cụm cách nhau bằng "|", mỗi cụm thay bằng cụm cùng vị trí trong `replacement`.
    pub search: String,
    pub replacement: String,
    pub case: Case,
    pub start: i64,
    pub step: i64,
    pub digits: usize,
}

impl Default for Rule {
    fn default() -> Rule {
        Rule { name: "[N]".into(), extension: "[E]".into(), search: String::new(), replacement: String::new(), case: Case::Keep, start: 1, step: 1, digits: 2 }
    }
}

/// Chữ cái tiếng Việt về chữ không dấu; chữ khác giữ nguyên.
fn plain(c: char) -> char {
    const GROUPS: [(&str, char); 7] = [
        ("àáảãạăằắẳẵặâầấẩẫậ", 'a'),
        ("èéẻẽẹêềếểễệ", 'e'),
        ("ìíỉĩị", 'i'),
        ("òóỏõọôồốổỗộơờớởỡợ", 'o'),
        ("ùúủũụưừứửữự", 'u'),
        ("ỳýỷỹỵ", 'y'),
        ("đ", 'd'),
    ];
    let lower = c.to_lowercase().next().unwrap_or(c);
    match GROUPS.iter().find(|(letters, _)| letters.contains(lower)) {
        Some((_, letter)) if lower == c => *letter,
        Some((_, letter)) => letter.to_ascii_uppercase(),
        None => c,
    }
}

fn apply_case(text: &str, case: Case) -> String {
    match case {
        Case::Keep => text.to_owned(),
        Case::Lower => text.to_lowercase(),
        Case::Upper => text.to_uppercase(),
        // macOS ghi dấu thành ký tự riêng đứng sau chữ.
        Case::Plain => text.chars().filter(|c| !('\u{300}'..='\u{36f}').contains(c)).map(plain).collect(),
        Case::Title => {
            let mut start = true;
            text.chars()
                .flat_map(|c| {
                    let letters: Vec<char> = if start { c.to_uppercase().collect() } else { c.to_lowercase().collect() };
                    start = !c.is_alphanumeric() && c != '\'';
                    letters
                })
                .collect()
        }
    }
}

fn replace(text: &str, search: &str, replacement: &str) -> String {
    let replacements: Vec<&str> = replacement.split('|').collect();
    let mut text = text.to_owned();
    for (index, wanted) in search.split('|').enumerate().filter(|(_, w)| !w.is_empty()) {
        text = text.replace(wanted, replacements.get(index).copied().unwrap_or(""));
    }
    text
}

fn fill(mask: &str, path: &Path, stem: &str, extension: &str, counter: &str) -> String {
    let mut text = String::new();
    let mut rest = mask;
    while let Some(at) = rest.find('[') {
        text += &rest[..at];
        let Some(end) = rest[at..].find(']').map(|e| at + e) else { break };
        let key = &rest[at + 1..end];
        let time = || path.metadata().and_then(|m| m.modified()).ok().map(local_time);
        let value = match key {
            "N" => Some(stem.to_owned()),
            "E" => Some(extension.to_owned()),
            "C" => Some(counter.to_owned()),
            "P" => Some(path.parent().and_then(Path::file_name).unwrap_or_default().to_string_lossy().into_owned()),
            "YMD" => Some(time().map_or_else(String::new, |[y, m, d, ..]| format!("{y}-{m:02}-{d:02}"))),
            "hm" => Some(time().map_or_else(String::new, |[_, _, _, h, m]| format!("{h:02}-{m:02}"))),
            _ => key.strip_prefix('N').and_then(|range| {
                let (from, to) = range.split_once('-').unwrap_or((range, range));
                let from: usize = from.parse().ok()?;
                let to: usize = if to.is_empty() { usize::MAX } else { to.parse().ok()? };
                Some(stem.chars().skip(from.saturating_sub(1)).take(to.saturating_sub(from.saturating_sub(1))).collect())
            }),
        };
        // Không phải mã nào đã biết thì là chữ thường.
        text += &value.unwrap_or_else(|| rest[at..=end].to_owned());
        rest = &rest[end + 1..];
    }
    text + rest
}

/// Tên mới của từng mục, theo đúng thứ tự.
pub fn plan(paths: &[PathBuf], rule: &Rule) -> Vec<String> {
    let name_of = |(index, path): (usize, &PathBuf)| {
        let whole = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let (stem, extension) = match whole.rfind('.').filter(|at| *at > 0 && !path.is_dir()) {
            Some(at) => (&whole[..at], &whole[at + 1..]),
            None => (whole.as_str(), ""),
        };
        let counter = format!("{:0width$}", rule.start + index as i64 * rule.step, width = rule.digits.min(12));
        let name = fill(&rule.name, path, stem, extension, &counter);
        let name = apply_case(&replace(&name, &rule.search, &rule.replacement), rule.case);
        let extension = fill(&rule.extension, path, stem, extension, &counter);
        let extension = if rule.case == Case::Title { extension } else { apply_case(&extension, rule.case) };
        if extension.is_empty() { name } else { format!("{name}.{extension}") }
    };
    paths.iter().enumerate().map(name_of).collect()
}

/// Lý do không đổi được mục thứ mấy; rỗng là đổi được hết.
pub fn problems(paths: &[PathBuf], names: &[String]) -> Vec<(usize, &'static str)> {
    let renamed: HashSet<PathBuf> = paths.iter().map(|p| key(p)).collect();
    let mut seen = HashSet::new();
    let mut problems = Vec::new();
    for (index, (path, name)) in paths.iter().zip(names).enumerate() {
        let target = path.with_file_name(name);
        if !is_good_name(name) {
            problems.push((index, tr("This name cannot be used.", "Tên này không dùng được.")));
        } else if !seen.insert(key(&target)) {
            problems.push((index, tr("Two items would get the same name.", "Hai mục sẽ trùng tên nhau.")));
        } else if !renamed.contains(&key(&target)) && target.symlink_metadata().is_ok() {
            problems.push((index, tr("There is already a file with this name.", "Đã có file mang tên này.")));
        }
    }
    problems
}

fn key(path: &Path) -> PathBuf {
    PathBuf::from(path.to_string_lossy().to_lowercase())
}

/// Đổi tên tất cả hoặc không đổi gì. Đi qua tên tạm để hai file đổi chéo tên cho nhau được.
pub fn apply(paths: &[PathBuf], names: &[String]) -> Result<Vec<PathBuf>> {
    if let Some((index, reason)) = problems(paths, names).first() {
        bail!("{}: {reason}", names[*index]);
    }
    let changes: Vec<(&PathBuf, PathBuf, PathBuf)> = paths
        .iter()
        .zip(names)
        .filter(|(path, name)| path.file_name().is_some_and(|n| n.to_string_lossy() != name.as_str()))
        .map(|(path, name)| {
            let draft = fc_engine::platform::temporary_file("rename");
            (path, path.with_file_name(draft.file_name().unwrap_or_default()), path.with_file_name(name))
        })
        .collect();
    let mut steps: Vec<(&Path, &Path)> = changes.iter().map(|(old, draft, _)| (old.as_path(), draft.as_path())).collect();
    steps.extend(changes.iter().map(|(_, draft, new)| (draft.as_path(), new.as_path())));
    for (index, (from, to)) in steps.iter().enumerate() {
        // `rename` của hệ thống đè lên file có sẵn mà không hỏi, nên nhìn lại ngay trước khi đổi.
        let result = if to.symlink_metadata().is_ok() { Err(anyhow::anyhow!("{}", to.display())) } else { std::fs::rename(from, to).map_err(Into::into) };
        if let Err(error) = result {
            for (from, to) in steps[..index].iter().rev() {
                let _ = std::fs::rename(to, from);
            }
            return Err(error).with_context(|| tr("Nothing was renamed", "Chưa đổi tên mục nào").to_owned());
        }
    }
    Ok(paths.iter().zip(names).map(|(path, name)| path.with_file_name(name)).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{contents, tree};

    fn names(rule: Rule, files: &[&str]) -> Vec<String> {
        plan(&files.iter().map(|f| Path::new("Ảnh Tết").join(f)).collect::<Vec<_>>(), &rule)
    }

    #[test]
    fn masks() {
        let rule = |name: &str| Rule { name: name.into(), ..Rule::default() };
        assert_eq!(names(rule("[P] [C]"), &["a.jpg", "b.tar.gz", "README"]), ["Ảnh Tết 01.jpg", "Ảnh Tết 02.gz", "Ảnh Tết 03"]);
        assert_eq!(names(rule("[N2-3]-[N4-]"), &["abcdef.x"]), ["bc-def.x"]);
        assert_eq!(names(rule("[N] [khác]"), &["a.x"]), ["a [khác].x"]);
        let counted = Rule { name: "x[C]".into(), start: 10, step: 5, digits: 3, ..Rule::default() };
        assert_eq!(names(counted, &["a", "b"]), ["x010", "x015"]);
        let replaced = Rule { search: "IMG_| ".into(), replacement: "Ảnh |_".into(), ..Rule::default() };
        assert_eq!(names(replaced, &["IMG_1 2.JPG"]), ["Ảnh_1_2.JPG"]);
        let case = |case| names(Rule { case, ..Rule::default() }, &["ĐƯỜNG đi.JPG"]).remove(0);
        assert_eq!([Case::Lower, Case::Title, Case::Plain].map(case), ["đường đi.jpg", "Đường Đi.JPG", "DUONG di.JPG"]);
    }

    #[test]
    fn names_can_be_swapped() {
        let folder = tree(&["1.txt", "2.txt", "3.txt"]);
        let paths: Vec<PathBuf> = ["1.txt", "2.txt"].iter().map(|n| folder.path().join(n)).collect();
        apply(&paths, &["2.txt".into(), "1.txt".into()]).unwrap();
        assert_eq!(contents(folder.path()), ["1.txt=2.txt", "2.txt=1.txt", "3.txt=3.txt"]);
    }

    #[test]
    fn trouble_changes_nothing() {
        let folder = tree(&["1.txt", "2.txt", "3.txt"]);
        let before = contents(folder.path());
        let paths: Vec<PathBuf> = ["1.txt", "2.txt"].iter().map(|n| folder.path().join(n)).collect();
        for names in [["3.txt", "x.txt"], ["x.txt", "X.txt"], ["a/b", "c"], ["y.txt", " "]] {
            assert!(apply(&paths, &names.map(String::from)).is_err(), "{names:?}");
            assert_eq!(contents(folder.path()), before);
        }
        // File thứ hai biến mất giữa chừng: file thứ nhất phải về tên cũ.
        std::fs::remove_file(&paths[1]).unwrap();
        assert!(apply(&paths, &["a.txt".into(), "b.txt".into()]).is_err());
        assert_eq!(contents(folder.path()), ["1.txt=1.txt", "3.txt=3.txt"]);
    }
}
