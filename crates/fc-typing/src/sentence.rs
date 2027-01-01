//! Chọn dãy từ hợp nhất cho cả câu, như mọi bộ gõ chuyển đổi: cộng điểm của từng từ với điểm của hai từ đứng cạnh nhau.

use std::collections::HashMap;

use crate::dictionary::Dictionary;

/// Một từ có thể đứng ở một chỗ trong câu.
#[derive(Clone, Debug, PartialEq)]
pub struct Piece {
    pub start: usize,
    pub end: usize,
    pub text: String,
    pub left: u16,
    pub right: u16,
    pub cost: i32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Path {
    pub cost: i32,
    pub pieces: Vec<Piece>,
}

impl Path {
    pub fn text(&self) -> String {
        self.pieces.iter().map(|p| p.text.as_str()).collect()
    }
}

/// Các dãy từ tốt nhất phủ kín từ `start` tới `end`, mỗi cách viết một lần. `before`: loại của từ đứng trước câu.
pub fn best(dictionary: &Dictionary, pieces: &[Piece], start: usize, end: usize, before: u16, most: usize) -> Vec<Path> {
    // Mỗi chỗ giữ vài dãy tốt nhất; (điểm, dãy trước, từ).
    let mut reached: Vec<Vec<(i32, usize, usize)>> = vec![Vec::new(); end + 1];
    let mut by_start: HashMap<usize, Vec<usize>> = HashMap::new();
    for (index, piece) in pieces.iter().enumerate().filter(|(_, p)| p.start >= start && p.end <= end) {
        by_start.entry(piece.start).or_default().push(index);
    }
    let keep = most.max(1) * 3;
    for place in start..end {
        let mut here = std::mem::take(&mut reached[place]);
        here.sort_by_key(|h| h.0);
        // Điểm về sau chỉ phụ thuộc loại của từ cuối, nên mỗi loại phải còn đại diện; cắt theo điểm chung sẽ mất câu hay nhất.
        let mut kinds: HashMap<u16, usize> = HashMap::new();
        here.retain(|h| {
            let count = kinds.entry(pieces[h.2].right).or_default();
            *count += 1;
            *count <= keep
        });
        for index in by_start.get(&place).into_iter().flatten() {
            let piece = &pieces[*index];
            if place == start {
                reached[piece.end].push((piece.cost + dictionary.connection(before, piece.left), usize::MAX, *index));
            }
            for (from, (cost, _, last)) in here.iter().enumerate() {
                reached[piece.end].push((cost + piece.cost + dictionary.connection(pieces[*last].right, piece.left), from, *index));
            }
        }
        reached[place] = here;
    }
    let mut last: Vec<(i32, usize, usize)> = std::mem::take(&mut reached[end]);
    last.iter_mut().for_each(|l| l.0 += dictionary.connection(pieces[l.2].right, 0));
    last.sort_by_key(|l| l.0);
    let mut paths: Vec<Path> = Vec::new();
    for (cost, mut from, index) in last {
        let mut chain = vec![pieces[index].clone()];
        while from != usize::MAX {
            let (_, earlier, index) = reached[chain[0].start][from];
            chain.insert(0, pieces[index].clone());
            from = earlier;
        }
        let path = Path { cost, pieces: chain };
        if !paths.iter().any(|p| p.text() == path.text()) {
            paths.push(path);
            if paths.len() == most {
                break;
            }
        }
    }
    paths
}

/// Những lựa chọn trước đây của người dùng, để lần sau đứng đầu.
#[derive(Clone, Debug, Default)]
pub struct Learned {
    words: HashMap<String, Vec<(String, u16, u16)>>,
    /// Tăng mỗi khi học thêm, để biết lúc nào cần lưu.
    pub changes: usize,
}

impl Learned {
    /// Nhiều hơn nữa thì file không còn nhỏ, mà từ cũ cũng ít khi cần.
    const MOST: usize = 5000;

    pub fn add(&mut self, reading: &str, text: &str, left: u16, right: u16) {
        if self.words.len() >= Self::MOST && !self.words.contains_key(reading) {
            return;
        }
        self.changes += 1;
        let list = self.words.entry(reading.to_owned()).or_default();
        list.retain(|(t, _, _)| t != text);
        list.insert(0, (text.to_owned(), left, right));
        list.truncate(4);
    }

    pub fn of(&self, reading: &str) -> &[(String, u16, u16)] {
        self.words.get(reading).map_or(&[], |l| l)
    }

    /// Điểm cho từ đã chọn: hơn hẳn mọi từ cùng cách đọc trong từ điển.
    pub fn cost(dictionary: &Dictionary, reading: &str, usual: i32) -> i32 {
        dictionary.find(reading).next().map_or(usual, |e| usual.min(e.cost - 500))
    }

    /// Mỗi dòng: cách đọc, chữ, hai loại từ. Chữ chọn sau cùng đứng đầu.
    pub fn to_text(&self) -> String {
        let mut lines: Vec<String> = self.words.iter().flat_map(|(r, l)| l.iter().rev().map(move |(t, a, b)| format!("{r}\t{t}\t{a}\t{b}\n"))).collect();
        lines.sort_by(|a, b| a.split('\t').next().cmp(&b.split('\t').next()));
        lines.concat()
    }

    pub fn from_text(text: &str) -> Learned {
        let mut learned = Learned::default();
        for line in text.lines() {
            if let [reading, text, left, right] = line.split('\t').collect::<Vec<_>>()[..] {
                learned.add(reading, text, left.parse().unwrap_or(0), right.parse().unwrap_or(0));
            }
        }
        learned
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dictionary::built;

    #[test]
    fn best_paths_in_order() {
        let dictionary = built(&[("a", "a", 0)]);
        let piece = |start, end, text: &str, cost| Piece { start, end, text: text.into(), left: 0, right: 0, cost };
        let pieces = [piece(0, 1, "a", 10), piece(1, 2, "b", 10), piece(0, 2, "AB", 15), piece(1, 2, "c", 50), piece(1, 3, "x", 0)];
        let paths = best(&dictionary, &pieces, 0, 2, 0, 5);
        assert_eq!(paths.iter().map(|p| (p.text(), p.cost)).collect::<Vec<_>>(), [("AB".into(), 15), ("ab".into(), 20), ("ac".into(), 60)]);
        assert!(best(&dictionary, &pieces, 0, 4, 0, 5).is_empty());
    }

    #[test]
    fn learned_choices_survive_a_file() {
        let mut learned = Learned::default();
        learned.add("はし", "橋", 1, 2);
        learned.add("はし", "箸", 1, 2);
        assert_eq!(learned.of("はし")[0].0, "箸");
        assert_eq!(Learned::from_text(&learned.to_text()).words, learned.words);
    }
}
