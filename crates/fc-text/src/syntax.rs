//! Nhận ngôn ngữ của file, tô màu theo cú pháp, và lập danh sách hàm.

use std::collections::BTreeMap;
use std::ops::Range;
use std::path::Path;
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use fancy_regex::Regex;
use syntect::parsing::{ParseState, Scope, ScopeStack, ScopeStackOp, SyntaxDefinition, SyntaxReference, SyntaxSet};

use crate::document::{Change, Document};

/// Dòng dài hơn mức này không tô: thường là file đã nén thành một dòng, tô rất chậm mà không đọc được.
const LONGEST: usize = 4000;
/// Cứ chừng này dòng thì nhớ trạng thái một lần, để tô tiếp từ giữa file.
const STEP: usize = 64;

static SETS: LazyLock<SyntaxSet> = LazyLock::new(|| {
    let mut builder = two_face::syntax::extra_newlines().into_builder();
    for text in [include_str!("../syntaxes/PowerShell.sublime-syntax"), include_str!("../syntaxes/VisualBasic.sublime-syntax"), include_str!("../syntaxes/AutoHotkey.sublime-syntax")] {
        if let Ok(syntax) = SyntaxDefinition::load_from_str(text, true, None) {
            builder.add(syntax);
        }
    }
    builder.build()
});

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Class {
    Plain,
    Comment,
    Text,
    Number,
    Keyword,
    Type,
    Function,
    Variable,
    /// Hằng như true, null.
    Constant,
    Tag,
    Attribute,
    Mark,
    Heading,
    Strong,
    Added,
    Removed,
    Wrong,
}

/// Một khúc cùng màu, tính bằng byte trong dòng.
#[derive(Clone, Debug, PartialEq)]
pub struct Piece {
    pub range: Range<usize>,
    pub class: Class,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Comments {
    pub line: Option<&'static str>,
    pub block: Option<(&'static str, &'static str)>,
}

#[derive(Clone, Copy)]
pub struct Language(&'static SyntaxReference);

impl PartialEq for Language {
    fn eq(&self, other: &Language) -> bool {
        self.0.name == other.0.name
    }
}

impl Language {
    pub fn plain() -> Language {
        Language(SETS.find_syntax_plain_text())
    }

    pub fn name(self) -> &'static str {
        &self.0.name
    }

    pub fn is_plain(self) -> bool {
        self == Language::plain()
    }

    pub fn named(name: &str) -> Option<Language> {
        SETS.find_syntax_by_name(name).map(Language)
    }

    /// Mọi ngôn ngữ, xếp theo tên.
    pub fn all() -> Vec<Language> {
        let mut list: BTreeMap<String, Language> = BTreeMap::new();
        for syntax in SETS.syntaxes().iter().filter(|s| !s.hidden) {
            list.insert(syntax.name.to_lowercase(), Language(syntax));
        }
        list.into_values().collect()
    }

    /// Theo tên file, đuôi file, rồi dòng đầu như `#!/bin/bash`.
    pub fn of(path: Option<&Path>, first_line: &str) -> Language {
        let name = path.and_then(|p| p.file_name()).map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
        let end = name.rsplit_once('.').map_or("", |(_, end)| end);
        // Đuôi hay gặp trên Windows mà bộ cú pháp không có, hoặc hiểu thành thứ khác.
        let other = match end {
            "vcxproj" | "csproj" | "vbproj" | "props" | "targets" | "resx" | "xaml" | "nuspec" | "manifest" | "config" | "wxs" | "rss" | "xsd" | "plist" => "xml",
            "inf" | "reg" | "url" | "editorconfig" | "gitconfig" | "ovpn" => "ini",
            "jsonc" | "json5" | "ipynb" | "webmanifest" | "code-workspace" => "json",
            "mjs" | "cjs" => "js",
            "psm1" | "psd1" => "ps1",
            "txt" | "log" if end == "txt" => return Language::plain(),
            other => other,
        };
        let find = |token: &str| SETS.syntaxes().iter().rev().find(|s| s.file_extensions.iter().any(|e| e.eq_ignore_ascii_case(token)));
        let found = (!name.is_empty()).then(|| find(&name)).flatten().or_else(|| (!other.is_empty()).then(|| find(other)).flatten());
        found.or_else(|| SETS.find_syntax_by_first_line(first_line)).map_or_else(Language::plain, Language)
    }

    pub fn comments(self) -> Comments {
        let both = |line, open, close| Comments { line: Some(line), block: Some((open, close)) };
        let line = |line| Comments { line: Some(line), block: None };
        let block = |open, close| Comments { line: None, block: Some((open, close)) };
        let scope = self.0.scope.build_string();
        let has = |names: &[&str]| names.iter().any(|n| scope.split('.').any(|part| part == *n));
        if has(&["html", "xml", "markdown", "vue", "svelte", "svg"]) && !has(&["php"]) {
            block("<!--", "-->")
        } else if has(&["css"]) && !has(&["sass", "scss", "less"]) {
            block("/*", "*/")
        } else if has(&["sql", "haskell", "elm", "ada", "vhdl"]) {
            if has(&["haskell", "elm"]) { both("--", "{-", "-}") } else { both("--", "/*", "*/") }
        } else if has(&["lua"]) {
            both("--", "--[[", "]]")
        } else if has(&["powershell"]) {
            both("#", "<#", "#>")
        } else if has(&["python", "shell", "bash", "ruby", "perl", "yaml", "toml", "makefile", "dockerfile", "r", "cmake", "nix", "elixir", "fish", "tcl", "crystal", "julia", "gitignore", "graphql", "nim", "robot", "puppet"]) {
            line("#")
        } else if has(&["ini", "assembly", "asm", "lisp", "clojure", "scheme", "autohotkey", "registry"]) {
            line(";")
        } else if has(&["batchfile", "dosbatch"]) {
            line("REM")
        } else if has(&["visualbasic", "vbs", "basic"]) {
            line("'")
        } else if has(&["tex", "latex", "matlab", "erlang"]) {
            line("%")
        } else if has(&["ocaml"]) || has(&["pascal"]) {
            if has(&["pascal"]) { both("//", "{", "}") } else { block("(*", "*)") }
        } else if has(&["plain", "json", "csv", "diff"]) {
            Comments::default()
        } else {
            both("//", "/*", "*/")
        }
    }
}

/// Phạm vi sâu nhất quyết định màu.
fn class_of(stack: &[Scope]) -> Class {
    static RULES: LazyLock<Vec<(Scope, Class)>> = LazyLock::new(|| {
        [
            ("comment", Class::Comment),
            ("punctuation.definition.comment", Class::Comment),
            ("string", Class::Text),
            ("punctuation.definition.string", Class::Text),
            ("constant.character.escape", Class::Constant),
            ("constant.numeric", Class::Number),
            ("constant", Class::Constant),
            ("keyword.operator", Class::Mark),
            ("keyword", Class::Keyword),
            ("storage.type.function", Class::Keyword),
            ("storage", Class::Keyword),
            ("entity.name.tag", Class::Tag),
            ("entity.other.attribute-name", Class::Attribute),
            ("entity.name.function", Class::Function),
            ("entity.name.section", Class::Heading),
            ("entity.name", Class::Type),
            ("entity.other.inherited-class", Class::Type),
            ("support.function", Class::Function),
            ("variable.function", Class::Function),
            ("support.type.property-name", Class::Attribute),
            ("meta.mapping.key", Class::Attribute),
            ("support", Class::Type),
            ("variable.language", Class::Keyword),
            ("variable.parameter", Class::Plain),
            ("variable.other.constant", Class::Constant),
            ("variable", Class::Variable),
            ("markup.heading", Class::Heading),
            ("markup.bold", Class::Strong),
            ("markup.italic", Class::Strong),
            ("markup.raw", Class::Text),
            ("markup.underline.link", Class::Variable),
            ("markup.inserted", Class::Added),
            ("markup.deleted", Class::Removed),
            ("invalid", Class::Wrong),
            ("punctuation.section.embedded", Class::Keyword),
            ("punctuation", Class::Mark),
        ]
        .into_iter()
        .filter_map(|(name, class)| Scope::new(name).ok().map(|scope| (scope, class)))
        .collect()
    });
    // Khoá JSON và YAML cũng là chuỗi, nhưng nên khác màu với giá trị.
    let key = |scope: &Scope| RULES.iter().any(|(rule, class)| *class == Class::Attribute && rule.is_prefix_of(*scope));
    let found = stack.iter().rev().find_map(|scope| RULES.iter().filter(|(rule, _)| rule.is_prefix_of(*scope)).max_by_key(|(rule, _)| rule.len()).map(|(_, class)| *class));
    match found {
        Some(Class::Text) if stack.iter().any(key) => Class::Attribute,
        // Dấu câu nằm trong tiêu đề hay thẻ thì theo màu bao quanh.
        Some(Class::Mark) => stack.iter().rev().skip(1).find_map(|scope| RULES.iter().find(|(rule, class)| matches!(class, Class::Heading | Class::Strong | Class::Comment) && rule.is_prefix_of(*scope)).map(|(_, class)| *class)).unwrap_or(Class::Mark),
        Some(class) => class,
        None => Class::Plain,
    }
}

#[derive(Clone)]
struct State {
    parse: ParseState,
    stack: ScopeStack,
}

/// Tô màu dần theo chỗ đang xem, nhớ lại phần đã tô.
pub struct Painter {
    language: Language,
    /// Trạng thái ở đầu dòng `index * STEP`.
    states: Vec<State>,
    /// Màu của những dòng đã tô gần đây.
    lines: BTreeMap<usize, Vec<Piece>>,
}

impl Painter {
    pub fn new(language: Language) -> Painter {
        let first = State { parse: ParseState::new(language.0), stack: ScopeStack::new() };
        Painter { language, states: vec![first], lines: BTreeMap::new() }
    }

    pub fn language(&self) -> Language {
        self.language
    }

    /// Bỏ những gì đã tô từ dòng đầu tiên bị sửa.
    pub fn follow(&mut self, changes: &[Change]) {
        let Some(line) = changes.iter().map(|c| c.line).min() else { return };
        self.states.truncate(line / STEP + 1);
        self.lines.split_off(&line);
    }

    /// Tô tới hết các dòng này, hoặc tới khi hết giờ. Trả về `false` khi chưa xong: gọi lại ở khung hình sau.
    pub fn paint(&mut self, document: &Document, lines: Range<usize>, budget: Duration) -> bool {
        if self.language.is_plain() || lines.clone().all(|l| self.lines.contains_key(&l)) {
            return true;
        }
        if self.lines.len() > 20_000 {
            self.lines.clear();
        }
        let started = Instant::now();
        let mut block = (lines.start / STEP).min(self.states.len() - 1);
        while block * STEP < lines.end.min(document.lines()) {
            let mut state = self.states[block].clone();
            for line in block * STEP..((block + 1) * STEP).min(document.lines()) {
                let pieces = step(&mut state, document, line);
                if lines.contains(&line) {
                    self.lines.insert(line, pieces);
                }
            }
            block += 1;
            if block == self.states.len() {
                self.states.push(state);
            }
            if started.elapsed() > budget {
                return lines.end.min(document.lines()) <= block * STEP;
            }
        }
        true
    }

    /// Màu của dòng; trống khi chưa tô tới.
    pub fn line(&self, line: usize) -> &[Piece] {
        self.lines.get(&line).map_or(&[], Vec::as_slice)
    }
}

fn step(state: &mut State, document: &Document, line: usize) -> Vec<Piece> {
    let mut text = document.line(line).into_owned();
    let length = text.len();
    if length > LONGEST {
        return Vec::new();
    }
    text.push('\n');
    let Ok(ops) = state.parse.parse_line(&text, &SETS) else { return Vec::new() };
    let mut pieces: Vec<Piece> = Vec::new();
    let mut add = |range: Range<usize>, stack: &ScopeStack| {
        let range = range.start.min(length)..range.end.min(length);
        if range.is_empty() {
            return;
        }
        let class = class_of(stack.as_slice());
        match pieces.last_mut() {
            Some(last) if last.class == class && last.range.end == range.start => last.range.end = range.end,
            _ => pieces.push(Piece { range, class }),
        }
    };
    let mut at = 0;
    for (place, op) in &ops {
        add(at..*place, &state.stack);
        at = at.max(*place);
        if !matches!(op, ScopeStackOp::Noop) && state.stack.apply(op).is_err() {
            state.stack = ScopeStack::new();
        }
    }
    add(at..length, &state.stack);
    pieces
}

/// Một hàm, lớp hay tiêu đề trong danh sách nhảy nhanh.
#[derive(Clone, Debug, PartialEq)]
pub struct Symbol {
    pub line: usize,
    pub name: String,
    /// Độ thụt vào, để thấy cái nào nằm trong cái nào.
    pub depth: usize,
}

/// Hàm, lớp, tiêu đề theo cách viết thường gặp của từng nhóm ngôn ngữ.
pub fn symbols(text: &str, language: Language) -> Vec<Symbol> {
    static PATTERNS: LazyLock<Vec<(&[&str], Regex)>> = LazyLock::new(|| {
        let list: [(&[&str], &str); 12] = [
            (&["markdown"], r"^(#{1,6})\s+(?P<name>.+?)\s*#*$"),
            (&["ini", "toml", "registry"], r"^\s*\[+(?P<name>[^\]]+)\]+"),
            (&["python"], r"^(?P<in>\s*)(?:async\s+)?(?:def|class)\s+(?P<name>\w+)"),
            (&["rust"], r#"^(?P<in>\s*)(?:pub(?:\([^)]*\))?\s+)?(?:default\s+|const\s+|async\s+|unsafe\s+|extern\s+"[^"]*"\s+)*(?:(?:fn|struct|enum|trait|mod|union|macro_rules!)\s+(?P<name>\w+)|(?P<impl>impl\b[^{]*))"#),
            (&["js", "ts", "jsx", "tsx", "javascript", "typescript", "vue", "svelte"], r"^(?P<in>\s*)(?:export\s+)?(?:default\s+)?(?:abstract\s+)?(?:(?:async\s+)?function\s*\*?\s*(?P<name>[\w$]+)|(?:class|interface|enum|namespace)\s+(?P<b>[\w$]+)|(?:const|let|var)\s+(?P<c>[\w$]+)\s*(?::[^=]+)?=\s*(?:async\s*)?(?:function|\([^)]*\)\s*(?::[^=]+)?=>|[\w$]+\s*=>)|(?:(?:public|private|protected|static|async|get|set|readonly)\s+)*(?!if\b|for\b|while\b|switch\b|catch\b|return\b|function\b)(?P<d>[\w$#]+)\s*\([^;]*\)\s*(?::[^{;]+)?\{\s*$)"),
            (&["go"], r"^(?P<in>)(?:func\s+(?:\([^)]*\)\s*)?(?P<name>\w+)|type\s+(?P<b>\w+))"),
            (&["php"], r"^(?P<in>\s*)(?:(?:public|private|protected|static|final|abstract)\s+)*(?:function\s+&?|class\s+|interface\s+|trait\s+)(?P<name>\w+)"),
            (&["ruby", "elixir", "crystal"], r"^(?P<in>\s*)(?:def|defp|class|module|defmodule)\s+(?P<name>[\w.:?!]+)"),
            (&["shell", "bash", "powershell", "lua", "r"], r"^(?P<in>\s*)(?:(?:local\s+)?[Ff]unction\s+(?P<name>[\w.:-]+)|(?P<b>[\w-]+)\s*\(\)\s*\{?\s*$|(?P<c>[\w.]+)\s*(?:<-|=)\s*function\b)"),
            (&["sql"], r"(?i)^(?P<in>\s*)create\s+(?:or\s+replace\s+|temp(?:orary)?\s+|unique\s+)*(?:table|view|function|procedure|trigger|index)\s+(?:if\s+not\s+exists\s+)?(?P<name>[\w.`\x22\[\]]+)"),
            (&["visualbasic", "vbs", "basic", "pascal"], r"(?i)^(?P<in>\s*)(?:(?:public|private|friend|shared|class)\s+)*(?:sub|function|class|module|procedure|property\s+(?:get|let|set))\s+(?P<name>[\w.]+)"),
            (&["c", "c++", "cs", "java", "kotlin", "swift", "scala", "dart", "d", "objc", "groovy", "zig"], r"^(?P<in>\s*)(?:(?:[\w\[\]<>,?@*&:]+\s+)*(?:class|struct|enum|interface|namespace|fun|func|def|fn|object|record|protocol|extension)\s+(?P<name>[\w.~:]+)|(?!\s*(?:if|for|while|switch|catch|return|else|using|new|throw|do|try|lock|case|typedef)\b)(?:[\w\[\]<>,?*&:]+[\s*&]+)+(?P<b>[\w:~]+)\s*\([^;]*\)\s*(?:const\s*|override\s*|noexcept\s*|throws\s+[\w.,\s]+)*\{?\s*$)"),
        ];
        list.into_iter().filter_map(|(names, pattern)| Regex::new(pattern).ok().map(|p| (names, p))).collect()
    });
    let scope = language.0.scope.build_string();
    let Some((names, pattern)) = PATTERNS.iter().find(|(names, _)| scope.split('.').any(|part| names.contains(&part))) else { return Vec::new() };
    let markdown = names.contains(&"markdown");
    let mut fenced = false;
    let mut list = Vec::new();
    for (line, text) in text.lines().enumerate() {
        if markdown && text.trim_start().starts_with("```") {
            fenced = !fenced;
        }
        if fenced || text.len() > 500 {
            continue;
        }
        let Ok(Some(found)) = pattern.captures(text) else { continue };
        let Some(name) = ["name", "impl", "b", "c", "d"].iter().find_map(|n| found.name(n)) else { continue };
        let depth = if markdown { found.get(1).map_or(0, |m| m.as_str().len() - 1) } else { found.name("in").map_or(0, |m| m.as_str().chars().map(|c| if c == '\t' { 4 } else { 1 }).sum::<usize>() / 4) };
        list.push(Symbol { line, name: name.as_str().trim().to_owned(), depth });
    }
    list
}

#[cfg(test)]
mod tests {
    use super::*;

    fn painted(language: &str, text: &str) -> Vec<(String, Class)> {
        let document = Document::from_text(text);
        let mut painter = Painter::new(Language::named(language).unwrap_or_else(|| panic!("thiếu {language}")));
        assert!(painter.paint(&document, 0..document.lines(), Duration::from_secs(20)));
        (0..document.lines()).flat_map(|l| painter.line(l).iter().map(|p| (document.line(l)[p.range.clone()].trim().to_owned(), p.class)).collect::<Vec<_>>()).filter(|(t, _)| !t.is_empty()).collect()
    }

    #[test]
    fn languages_are_found_by_name() {
        for (path, name) in [("a.rs", "Rust"), ("A.PY", "Python"), ("x.json", "JSON"), ("m.csproj", "XML"), ("Makefile", "Makefile"), ("Dockerfile", "Dockerfile"), ("a.ps1", "PowerShell"), ("b.vbs", "Visual Basic"), ("c.ahk", "AutoHotkey"), ("a.bat", "Batch File"), ("a.txt", "Plain Text"), ("a.ini", "INI"), ("a.ts", "TypeScript"), ("a.md", "Markdown"), ("a.sql", "SQL"), ("lạ", "Plain Text")] {
            assert_eq!(Language::of(Some(Path::new(path)), "").name(), name, "{path}");
        }
        assert!(Language::of(None, "#!/usr/bin/env python3").name() == "Python");
        assert!(Language::all().len() > 120);
    }

    #[test]
    fn colours() {
        let has = |list: &[(String, Class)], text: &str, class: Class| assert!(list.iter().any(|(t, c)| t == text && *c == class), "{text} {class:?} trong {list:?}");
        let rust = painted("Rust", "// chú thích\nfn main() { let x = \"chữ\"; 12 }");
        has(&rust, "// chú thích", Class::Comment);
        has(&rust, "main", Class::Function);
        has(&rust, "\"chữ\"", Class::Text);
        has(&rust, "12", Class::Number);
        let json = painted("JSON", "{\"khoá\": \"giá trị\", \"b\": true}");
        has(&json, "\"khoá\"", Class::Attribute);
        has(&json, "\"giá trị\"", Class::Text);
        let shell = painted("PowerShell", "# x\nif ($a -eq 'b') { Get-Item \"$c\" }\n<# nhiều\ndòng #>");
        has(&shell, "# x", Class::Comment);
        has(&shell, "if", Class::Keyword);
        has(&shell, "$a", Class::Variable);
        has(&shell, "Get-Item", Class::Function);
        has(&shell, "dòng #>", Class::Comment);
        let basic = painted("Visual Basic", "' x\nDim a As String = \"y\"");
        has(&basic, "' x", Class::Comment);
        has(&basic, "Dim", Class::Keyword);
        let hotkey = painted("AutoHotkey", "; x\n^j::MsgBox \"chào\"");
        has(&hotkey, "; x", Class::Comment);
        has(&hotkey, "\"chào\"", Class::Text);
    }

    #[test]
    fn editing_repaints_what_follows() {
        let mut document = Document::from_text(&"let a = 1;\n".repeat(500));
        let language = Language::named("Rust").unwrap();
        let mut painter = Painter::new(language);
        assert!(painter.paint(&document, 400..420, Duration::from_secs(20)));
        assert_eq!(painter.line(410).first().map(|p| p.class), Some(Class::Keyword));
        crate::perform(&mut document, &crate::Scene::default(), &crate::Command::Type("/*".into()));
        painter.follow(&document.take_changes());
        assert!(painter.line(410).is_empty());
        painter.paint(&document, 400..420, Duration::from_secs(20));
        assert_eq!(painter.line(410).first().map(|p| p.class), Some(Class::Comment));
        // Hết giờ thì báo chưa xong nhưng vẫn tiến thêm.
        let mut painter = Painter::new(language);
        let mut turns = 0;
        while !painter.paint(&document, 480..500, Duration::ZERO) {
            turns += 1;
        }
        assert!(turns > 2 && turns < 10 && !painter.line(490).is_empty());
    }

    #[test]
    fn every_language_survives_a_sample() {
        for language in Language::all() {
            let document = Document::from_text("a = \"b\" # c\n<d e='f'> { } // ế 漢\n");
            assert!(Painter::new(language).paint(&document, 0..3, Duration::from_secs(20)), "{}", language.name());
            language.comments();
        }
    }

    #[test]
    fn lists_of_functions() {
        let names = |language: &str, text: &str| symbols(text, Language::named(language).unwrap()).into_iter().map(|s| (s.line, s.name, s.depth)).collect::<Vec<_>>();
        let wanted = |list: &[(usize, &str, usize)]| list.iter().map(|(l, n, d)| (*l, (*n).to_owned(), *d)).collect::<Vec<_>>();
        assert_eq!(names("Rust", "pub(crate) fn a() {}\nimpl X for Y {\n    async fn b() {}\n}"), wanted(&[(0, "a", 0), (1, "impl X for Y", 0), (2, "b", 1)]));
        assert_eq!(names("Python", "class A:\n    def b(self):\n        pass"), wanted(&[(0, "A", 0), (1, "b", 1)]));
        assert_eq!(names("JavaScript", "function a() {}\nconst b = (x) => 1;\nclass C {\n    d(x) {\n    }\n    if (x) {\n"), wanted(&[(0, "a", 0), (1, "b", 0), (2, "C", 0), (3, "d", 1)]));
        assert_eq!(names("C++", "int main(int a) {\n    return f(a);\n    if (x) {\nclass B {"), wanted(&[(0, "main", 0), (3, "B", 0)]));
        assert_eq!(names("Markdown", "# Một\n```\n# không\n```\n## Hai"), wanted(&[(0, "Một", 0), (4, "Hai", 1)]));
        assert!(names("JSON", "{}").is_empty());
    }
}
