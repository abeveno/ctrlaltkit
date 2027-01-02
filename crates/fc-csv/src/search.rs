//! Tìm, thay và lọc.

use std::collections::HashSet;

use anyhow::{Result, anyhow};
use fancy_regex::{NoExpand, Regex};
use fc_model::lang::tr;
use rayon::prelude::*;

use crate::values::Shape;
use crate::Document;

#[derive(Clone, Debug)]
pub struct Finder {
    pattern: Regex,
    literal: bool,
}

impl Finder {
    /// `exact`: phân biệt hoa thường. `whole`: khớp cả ô. `regex`: `text` là biểu thức chính quy.
    pub fn new(text: &str, exact: bool, whole: bool, regex: bool) -> Result<Finder> {
        let body = if regex { text.to_owned() } else { fancy_regex::escape(text).into_owned() };
        let body = if whole { format!("^(?:{body})$") } else { body };
        let pattern = Regex::new(&format!("{}{body}", if exact { "" } else { "(?i)" }))
            .map_err(|error| anyhow!("{} {error}", tr("The pattern cannot be read:", "Không đọc được biểu thức:")))?;
        Ok(Finder { pattern, literal: !regex })
    }

    pub fn matches(&self, text: &str) -> bool {
        self.pattern.is_match(text).unwrap_or(false)
    }

    /// `None` khi ô không có gì để thay. Với biểu thức chính quy, `$1` là nhóm thứ nhất.
    pub fn replace(&self, text: &str, with: &str) -> Option<String> {
        self.matches(text).then(|| if self.literal { self.pattern.replace_all(text, NoExpand(with)) } else { self.pattern.replace_all(text, with) }.into_owned()).filter(|new| new != text)
    }
}

#[derive(Clone, Debug)]
pub enum Test {
    Contains(Finder),
    Lacks(Finder),
    Less(f64),
    More(f64),
    Between(f64, f64),
    Empty,
    Filled,
    OneOf(HashSet<String>),
}

#[derive(Clone, Debug)]
pub struct Filter {
    /// `None`: cột nào cũng được.
    pub column: Option<usize>,
    pub test: Test,
}

impl Test {
    fn holds(&self, text: &str, shape: Option<&Shape>) -> bool {
        let value = || shape.and_then(|s| s.value(text));
        match self {
            Test::Contains(finder) => finder.matches(text),
            Test::Lacks(finder) => !finder.matches(text),
            Test::Less(limit) => value().is_some_and(|v| v < *limit),
            Test::More(limit) => value().is_some_and(|v| v > *limit),
            Test::Between(from, to) => value().is_some_and(|v| (*from..=*to).contains(&v)),
            Test::Empty => text.trim().is_empty(),
            Test::Filled => !text.trim().is_empty(),
            Test::OneOf(list) => list.contains(text),
        }
    }
}

impl Document {
    /// Các dòng dữ liệu thoả mọi điều kiện, không kể dòng tên cột.
    pub fn filter(&self, filters: &[Filter]) -> Vec<usize> {
        let shapes: Vec<Option<Shape>> = filters.iter().map(|f| f.column.map(|c| self.shape(c))).collect();
        (self.first_row()..self.rows())
            .into_par_iter()
            .filter(|row| {
                let cells = self.row(*row);
                filters.iter().zip(&shapes).all(|(filter, shape)| match filter.column {
                    Some(column) => filter.test.holds(cells.get(column).map_or("", |c| c), shape.as_ref()),
                    None => cells.iter().any(|cell| filter.test.holds(cell, None)),
                })
            })
            .collect()
    }

    /// Ô khớp tiếp theo sau `from` trong các dòng này, đọc từ trái sang, hết bảng thì vòng lại.
    pub fn find(&self, finder: &Finder, rows: &[usize], from: (usize, usize), back: bool) -> Option<(usize, usize)> {
        let start = rows.partition_point(|r| *r < from.0);
        let count = rows.len();
        let hits = |index: usize| {
            let row = rows[index % count];
            self.row(row).iter().enumerate().filter(|(_, c)| finder.matches(c)).map(|(c, _)| (row, c)).collect::<Vec<_>>()
        };
        if count == 0 {
            return None;
        }
        // Ở dòng đang đứng chỉ xét các ô phía sau; đi hết một vòng thì xét nốt phần trước.
        let ahead = |at: &(usize, usize)| if back { *at < from } else { *at > from };
        let pick = |list: Vec<(usize, usize)>| if back { list.last().copied() } else { list.first().copied() };
        let here = if rows.get(start) == Some(&from.0) { hits(start) } else { Vec::new() };
        if let Some(found) = pick(here.iter().filter(|h| ahead(h)).copied().collect()) {
            return Some(found);
        }
        let skip = usize::from(rows.get(start) == Some(&from.0) && !back);
        let order = |step: usize| if back { (start + count * 2 - 1 - step) % count } else { (start + skip + step) % count };
        // Từng khúc một, để ô khớp nằm gần thì không phải đọc hết bảng.
        for from in (0..count).step_by(20_000) {
            if let Some(list) = (from..(from + 20_000).min(count)).into_par_iter().map(|step| hits(order(step))).find_first(|list| !list.is_empty()) {
                return pick(list);
            }
        }
        None
    }

    pub fn count(&self, finder: &Finder, rows: &[usize], columns: &[usize]) -> usize {
        rows.par_iter()
            .map(|row| {
                let cells = self.row(*row);
                columns.iter().filter(|c| cells.get(**c).is_some_and(|text| finder.matches(text))).count()
            })
            .sum()
    }
}
