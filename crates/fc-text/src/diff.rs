//! So hai văn bản, xếp các dòng khớp nhau vào cùng một hàng.

use std::ops::Range;
use std::time::Duration;

use similar::{ChangeTag, DiffOp, TextDiff};

/// Một dòng ở một bên: số dòng, chữ, và các đoạn khác với bên kia (tính bằng byte).
#[derive(Clone, Debug, PartialEq)]
pub struct Side {
    pub line: usize,
    pub text: String,
    pub differs: Vec<Range<usize>>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Pair {
    pub left: Option<Side>,
    pub right: Option<Side>,
    pub same: bool,
}

fn inline(a: &str, b: &str) -> (Vec<Range<usize>>, Vec<Range<usize>>) {
    let diff = TextDiff::configure().timeout(Duration::from_millis(50)).diff_words(a, b);
    let (mut left, mut right, mut at, mut to) = (Vec::new(), Vec::new(), 0, 0);
    for change in diff.iter_all_changes() {
        let length = change.value().len();
        match change.tag() {
            ChangeTag::Equal => (at, to) = (at + length, to + length),
            ChangeTag::Delete => {
                left.push(at..at + length);
                at += length;
            }
            ChangeTag::Insert => {
                right.push(to..to + length);
                to += length;
            }
        }
    }
    (left, right)
}

/// `loose`: bỏ qua khác biệt ở khoảng trắng đầu và cuối dòng.
pub fn compare(a: &str, b: &str, loose: bool) -> Vec<Pair> {
    let (left, right): (Vec<&str>, Vec<&str>) = (a.split('\n').collect(), b.split('\n').collect());
    let key = |lines: &[&str]| lines.iter().map(|l| if loose { l.split_whitespace().collect::<Vec<_>>().join(" ") } else { (*l).to_owned() }).collect::<Vec<_>>();
    let (left_keys, right_keys) = (key(&left), key(&right));
    let (left_keys, right_keys): (Vec<&str>, Vec<&str>) = (left_keys.iter().map(String::as_str).collect(), right_keys.iter().map(String::as_str).collect());
    let diff = TextDiff::configure().timeout(Duration::from_secs(10)).diff_slices(&left_keys, &right_keys);
    let side = |lines: &[&str], line: usize, differs| Side { line, text: lines[line].to_owned(), differs };
    let mut pairs = Vec::new();
    for op in diff.ops() {
        let (old, new) = (op.old_range(), op.new_range());
        let same = matches!(op, DiffOp::Equal { .. });
        for index in 0..old.len().max(new.len()) {
            let (l, r) = (old.clone().nth(index), new.clone().nth(index));
            let (first, second) = match (l, r) {
                (Some(l), Some(r)) if !same => inline(left[l], right[r]),
                _ => Default::default(),
            };
            pairs.push(Pair { left: l.map(|l| side(&left, l, first)), right: r.map(|r| side(&right, r, second)), same });
        }
    }
    pairs
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matching_lines_share_a_row() {
        let pairs = compare("một\nhai\nba bốn\nnăm", "một\nba  bốn sáu\nnăm\nthêm", false);
        let shown: Vec<_> = pairs.iter().map(|p| (p.left.as_ref().map(|s| s.text.as_str()), p.right.as_ref().map(|s| s.text.as_str()), p.same)).collect();
        assert_eq!(shown.first(), Some(&(Some("một"), Some("một"), true)));
        assert!(shown.contains(&(Some("năm"), Some("năm"), true)) && shown.contains(&(None, Some("thêm"), false)));
        assert_eq!(pairs.iter().filter(|p| !p.same).count(), 3);
        assert!(compare(" a\nb ", "a\nb", true).iter().all(|p| p.same));
        let pairs = compare("giá 100 đồng", "giá 250 đồng", false);
        assert_eq!(pairs[0].left.as_ref().unwrap().differs, std::slice::from_ref(&(5..8)));
    }
}
