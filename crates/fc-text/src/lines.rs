//! Việc làm trên cả dòng và đổi chữ hoa chữ thường.

use std::cmp::Ordering;
use std::collections::HashSet;

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum LineJob {
    SortUp,
    SortDown,
    /// Theo số đứng đầu dòng; "a10" đứng sau "a9".
    SortNumbers,
    Reverse,
    /// Giữ lần đầu của mỗi dòng.
    DropRepeats,
    DropEmpty,
    TrimEnds,
    TrimBoth,
    TabsToSpaces,
    SpacesToTabs,
    Join,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Case {
    Upper,
    Lower,
    Title,
    Sentence,
    Swap,
}

/// So theo cách người đọc: số so bằng giá trị, chữ không phân biệt hoa thường.
fn natural(a: &str, b: &str) -> Ordering {
    let (mut left, mut right) = (a.trim_start().chars().peekable(), b.trim_start().chars().peekable());
    loop {
        match (left.peek().copied(), right.peek().copied()) {
            (None, None) => return a.cmp(b),
            (None, _) => return Ordering::Less,
            (_, None) => return Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let digits = |side: &mut std::iter::Peekable<std::str::Chars>| std::iter::from_fn(|| side.next_if(char::is_ascii_digit)).collect::<String>().trim_start_matches('0').to_owned();
                let (x, y) = (digits(&mut left), digits(&mut right));
                let order = x.len().cmp(&y.len()).then(x.cmp(&y));
                if order != Ordering::Equal {
                    return order;
                }
            }
            (Some(x), Some(y)) => {
                let order = x.to_lowercase().cmp(y.to_lowercase());
                if order != Ordering::Equal {
                    return order;
                }
                left.next();
                right.next();
            }
        }
    }
}

fn to_spaces(line: &str, tab: usize) -> String {
    let (mut out, mut column) = (String::with_capacity(line.len()), 0);
    for c in line.chars() {
        let wide = crate::rows::cells(c, column, tab);
        if c == '\t' { out.push_str(&" ".repeat(wide)) } else { out.push(c) }
        column += wide;
    }
    out
}

/// Chỉ đổi phần thụt đầu dòng.
fn to_tabs(line: &str, tab: usize) -> String {
    let rest = line.trim_start_matches([' ', '\t']);
    let column = line[..line.len() - rest.len()].chars().fold(0, |column, c| column + crate::rows::cells(c, column, tab));
    "\t".repeat(column / tab) + &" ".repeat(column % tab) + rest
}

pub(crate) fn run(job: LineJob, text: &str, tab: usize) -> String {
    let mut lines: Vec<&str> = text.split('\n').collect();
    let each = |change: &dyn Fn(&str) -> String| lines.iter().map(|l| change(l)).collect::<Vec<_>>().join("\n");
    match job {
        LineJob::SortUp => lines.sort_by(|a, b| a.to_lowercase().cmp(&b.to_lowercase()).then(a.cmp(b))),
        LineJob::SortDown => lines.sort_by(|a, b| b.to_lowercase().cmp(&a.to_lowercase()).then(b.cmp(a))),
        LineJob::SortNumbers => lines.sort_by(|a, b| natural(a, b)),
        LineJob::Reverse => lines.reverse(),
        LineJob::DropRepeats => {
            let mut seen = HashSet::new();
            lines.retain(|l| seen.insert(*l));
        }
        LineJob::DropEmpty => lines.retain(|l| !l.trim().is_empty()),
        LineJob::TrimEnds => lines.iter_mut().for_each(|l| *l = l.trim_end()),
        LineJob::TrimBoth => lines.iter_mut().for_each(|l| *l = l.trim()),
        LineJob::TabsToSpaces => return each(&|l| to_spaces(l, tab)),
        LineJob::SpacesToTabs => return each(&|l| to_tabs(l, tab)),
        LineJob::Join => return lines.iter().enumerate().map(|(i, l)| if i == 0 { l.trim_end() } else { l.trim() }).filter(|l| !l.is_empty()).collect::<Vec<_>>().join(" "),
    }
    lines.join("\n")
}

pub(crate) fn recase(text: &str, case: Case) -> String {
    let mut fresh = true;
    text.chars()
        .flat_map(|c| {
            let upper = match case {
                Case::Upper => true,
                Case::Lower => false,
                Case::Title | Case::Sentence => fresh,
                Case::Swap => c.is_lowercase(),
            };
            match case {
                Case::Title => fresh = !(c.is_alphanumeric() || c == '\'' || matches!(c, '\u{300}'..='\u{36f}')),
                Case::Sentence if c.is_alphanumeric() => fresh = false,
                Case::Sentence if matches!(c, '.' | '!' | '?' | '\n' | '。' | '！' | '？') => fresh = true,
                _ => {}
            }
            if upper { c.to_uppercase().collect::<Vec<_>>() } else { c.to_lowercase().collect() }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jobs_on_lines() {
        for (job, given, wanted) in [
            (LineJob::SortUp, "b\nA\nc\na", "A\na\nb\nc"),
            (LineJob::SortDown, "b\nA\nc", "c\nb\nA"),
            (LineJob::SortNumbers, "bài 10\nbài 9\nbài 010\n2\n-", "-\n2\nbài 9\nbài 010\nbài 10"),
            (LineJob::Reverse, "1\n2\n3", "3\n2\n1"),
            (LineJob::DropRepeats, "a\nb\na\nA", "a\nb\nA"),
            (LineJob::DropEmpty, "a\n\n  \nb", "a\nb"),
            (LineJob::TrimEnds, " a \nb\t", " a\nb"),
            (LineJob::TrimBoth, " a \n\tb", "a\nb"),
            (LineJob::TabsToSpaces, "a\tb\n\tc", "a   b\n    c"),
            (LineJob::SpacesToTabs, "      a  b\n    c", "\t  a  b\n\tc"),
            (LineJob::Join, "một\n  hai\n\nba ", "một hai ba"),
        ] {
            assert_eq!(run(job, given, 4), wanted, "{job:?}");
        }
    }

    #[test]
    fn letters_change_case() {
        for (case, wanted) in [(Case::Upper, "ĐÂY LÀ. ỨNG DỤNG"), (Case::Lower, "đây là. ứng dụng"), (Case::Title, "Đây Là. Ứng Dụng"), (Case::Sentence, "Đây là. Ứng dụng"), (Case::Swap, "ĐÂY lÀ. ứNG DỤNG")] {
            assert_eq!(recase("đây Là. Ứng dụng", case), wanted, "{case:?}");
        }
    }
}
