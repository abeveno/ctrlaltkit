//! Mọi câu trong mã nguồn phải có bản dịch ở từng ngôn ngữ, và bản dịch phải giữ đúng chỗ điền giá trị.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use fc_model::lang::{ALL, Language, Table};

fn sources(folder: &Path, list: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            sources(&path, list);
        } else if path.extension().is_some_and(|e| e == "rs") {
            list.push(path);
        }
    }
}

/// Chuỗi trong ngoặc kép ở đầu `text`: nội dung, và phần còn lại sau nó.
fn literal(text: &str) -> Option<(String, &str)> {
    let mut characters = text.strip_prefix('"')?.char_indices();
    let mut value = String::new();
    while let Some((index, c)) = characters.next() {
        match c {
            '"' => return Some((value, &text[index + 2..])),
            '\\' => match characters.next()?.1 {
                'n' => value.push('\n'),
                't' => value.push('\t'),
                '\r' | '\n' => {
                    while characters.as_str().starts_with(char::is_whitespace) {
                        characters.next();
                    }
                }
                other => value.push(other),
            },
            c => value.push(c),
        }
    }
    None
}

/// Hai chuỗi liền nhau, cách nhau dấu phẩy (và `between`).
fn pair<'a>(text: &'a str, between: &str) -> Option<(String, String, &'a str)> {
    let (english, rest) = literal(text.trim_start())?;
    let rest = rest.trim_start().strip_prefix(',')?.trim_start().strip_prefix(between)?;
    let (vietnamese, rest) = literal(rest.trim_start())?;
    Some((english, vietnamese, rest))
}

fn texts() -> BTreeSet<(String, String)> {
    let mut found = BTreeSet::new();
    let mut add = |pair: Option<(String, String, &str)>| {
        if let Some((english, vietnamese, _)) = pair {
            if !english.is_empty() {
                found.insert((english, vietnamese));
            }
        }
    };
    let mut files = Vec::new();
    sources(&Path::new(env!("CARGO_MANIFEST_DIR")).join(".."), &mut files);
    for path in files.iter().filter(|p| p.components().any(|c| c.as_os_str() == "src") && !p.ends_with("lang.rs")) {
        let text = std::fs::read_to_string(path).unwrap();
        let text = text.split("#[cfg(test)]\nmod tests").next().unwrap();
        for (index, _) in text.match_indices("tr(") {
            if !text[..index].ends_with(|c: char| c.is_alphanumeric() || c == '_' || c == '.') {
                add(pair(&text[index + 3..], ""));
            }
        }
        for (field, other) in [("english: ", "vietnamese: "), ("use_english: ", "use_vietnamese: ")] {
            for (index, _) in text.match_indices(field) {
                add(pair(&text[index + field.len()..], other));
            }
        }
        // `tool("mã", "Anh", "Việt")`, và bảng biến trong tên file.
        let tables: &[&str] = if path.ends_with("fc-model/src/tools.rs") { &["tool(", "folder("] } else if path.ends_with("template.rs") { &["("] } else { &[] };
        for (index, name) in tables.iter().flat_map(|t| text.match_indices(t)) {
            if let Some((_, rest)) = literal(&text[index + name.len()..]) {
                add(rest.strip_prefix(',').and_then(|r| pair(r, "")));
            }
        }
        if path.ends_with("i18n.rs") {
            let list = &text[text.find("texts! {").unwrap()..];
            for (index, _) in list.match_indices(": \"") {
                add(pair(&list[index + 2..], ""));
            }
        }
    }
    found
}

fn placeholders(text: &str) -> BTreeMap<&str, usize> {
    let mut found = BTreeMap::new();
    for (open, close) in [('{', '}'), ('(', ')')] {
        for (index, _) in text.match_indices(open) {
            let Some(end) = text[index..].find(close) else { continue };
            let part = &text[index..=index + end];
            // Trong ngoặc tròn chỉ tính mã của mẫu tên file, như `(f)` hay `(d:yyyy-MM-dd)`.
            if open == '{' || part.len() == 3 || part.contains(':') && !part.contains(' ') {
                *found.entry(part).or_default() += 1;
            }
        }
    }
    found
}

fn escape(text: &str) -> String {
    text.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n").replace('\t', "\\t")
}

#[test]
fn every_text_is_translated() {
    let texts = texts();
    assert!(texts.len() > 1000, "chỉ thấy {} câu", texts.len());
    for language in ALL {
        let Some(source) = language.source() else { continue };
        let table = Table::parse(source);
        let mut problems = String::new();
        for (english, vietnamese) in &texts {
            let (english, vietnamese): (&'static str, &'static str) = (english.clone().leak(), vietnamese.clone().leak());
            match table.find(english, vietnamese) {
                None => problems += &format!("\n# {}\nmsgid \"{}\"\nmsgstr \"\"\n", escape(vietnamese), escape(english)),
                Some(text) if placeholders(text) != placeholders(english) || text.matches('\n').count() != english.matches('\n').count() => {
                    problems += &format!("\n# sai chỗ điền giá trị\nmsgid \"{}\"\nmsgstr \"{}\"\n", escape(english), escape(text));
                }
                Some(_) => {}
            }
        }
        assert!(problems.is_empty(), "{language:?} còn thiếu, thêm vào crates/fc-model/lang/{}.po:\n{problems}", language.code());
    }
}

#[test]
fn no_translation_is_left_over() {
    let known: BTreeSet<String> = texts().into_iter().map(|(english, _)| english).collect();
    for language in ALL {
        let Some(source) = language.source() else { continue };
        let unused: Vec<String> = Table::parse(source).entries().map(|(id, _)| id.to_owned()).filter(|id| !known.contains(id)).collect();
        assert!(unused.is_empty(), "{language:?} có câu không còn dùng: {unused:#?}");
    }
}

/// Công cụ có dấu ba chấm nghĩa là còn phải chọn thêm; giữ đúng ở mọi ngôn ngữ.
#[test]
fn tool_names_keep_their_dots() {
    for language in ALL {
        for tool in fc_model::tools::TOOLS {
            let name = language.translate(tool.english, tool.vietnamese).unwrap();
            assert_eq!(name.ends_with("..."), tool.english.ends_with("..."), "{language:?}: {name}");
        }
    }
    assert_eq!(Language::English.translate("a", "b"), Some("a"));
}
