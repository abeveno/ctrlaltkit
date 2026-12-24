//! Danh sách đoạn cắt và các phép biến đổi trên nó.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Segment {
    pub start: f64,
    /// `None` là mốc đánh dấu, không phải đoạn cắt.
    pub end: Option<f64>,
    pub name: String,
    pub tags: BTreeMap<String, String>,
    /// Đoạn không chọn thì không được xuất.
    pub selected: bool,
}

impl Segment {
    pub fn new(start: f64, end: f64) -> Segment {
        Segment { start, end: Some(end), name: String::new(), tags: BTreeMap::new(), selected: true }
    }

    pub fn marker(start: f64) -> Segment {
        Segment { end: None, ..Segment::new(start, start) }
    }

    pub fn named(mut self, name: impl Into<String>) -> Segment {
        self.name = name.into();
        self
    }

    pub fn length(&self) -> f64 {
        self.end.map_or(0.0, |e| e - self.start)
    }

    pub fn range(&self) -> Option<(f64, f64)> {
        self.end.map(|e| (self.start, e))
    }

    pub fn contains(&self, time: f64) -> bool {
        self.end.is_some_and(|e| (self.start..e).contains(&time))
    }
}

/// Đoạn ngắn hơn mức này coi như không có.
const SHORTEST: f64 = 0.001;

/// Bỏ đoạn hỏng và đưa mọi thời điểm vào trong file.
pub fn clean(segments: Vec<Segment>, duration: f64) -> Vec<Segment> {
    segments
        .into_iter()
        .filter_map(|mut s| {
            if !s.start.is_finite() || s.start >= duration {
                return None;
            }
            s.start = s.start.max(0.0);
            s.end = s.end.map(|e| e.min(duration));
            s.end.is_none_or(|e| e.is_finite() && e - s.start >= SHORTEST).then_some(s)
        })
        .collect()
}

pub fn sort(segments: &mut [Segment]) {
    segments.sort_by(|a, b| a.start.total_cmp(&b.start).then(a.end.unwrap_or(a.start).total_cmp(&b.end.unwrap_or(b.start))));
}

/// Các khoảng thời gian mà đoạn cắt phủ lên, đã gộp chỗ chồng nhau.
fn covered(segments: &[Segment]) -> Vec<(f64, f64)> {
    let mut ranges: Vec<(f64, f64)> = segments.iter().filter_map(Segment::range).collect();
    ranges.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut merged: Vec<(f64, f64)> = Vec::new();
    for (a, b) in ranges {
        match merged.last_mut() {
            Some(last) if a <= last.1 + SHORTEST => last.1 = last.1.max(b),
            _ => merged.push((a, b)),
        }
    }
    merged
}

fn gaps(segments: &[Segment], duration: f64) -> Vec<Segment> {
    let mut from = 0.0;
    let mut gaps = Vec::new();
    for (a, b) in covered(segments).into_iter().chain([(duration, duration)]) {
        if a - from >= SHORTEST {
            gaps.push(Segment::new(from, a));
        }
        from = b;
    }
    gaps
}

/// Đổi phần giữ thành phần bỏ và ngược lại. Mốc đánh dấu giữ nguyên.
pub fn invert(segments: &[Segment], duration: f64) -> Vec<Segment> {
    let mut result = gaps(segments, duration);
    result.extend(segments.iter().filter(|s| s.end.is_none()).cloned());
    result
}

/// Thêm đoạn vào những chỗ trống.
pub fn fill_gaps(segments: &[Segment], duration: f64) -> Vec<Segment> {
    let mut result = segments.to_vec();
    result.extend(gaps(segments, duration));
    sort(&mut result);
    result
}

/// Gộp các đoạn chồng hoặc chạm nhau; tên và thẻ lấy của đoạn đầu tiên.
pub fn combine_overlapping(segments: &[Segment]) -> Vec<Segment> {
    let mut result: Vec<Segment> = Vec::new();
    let mut sorted = segments.to_vec();
    sort(&mut sorted);
    for segment in sorted {
        let last = result.iter_mut().rev().find(|s| s.end.is_some());
        match (segment.end, last) {
            (Some(end), Some(last)) if last.end.is_some_and(|e| segment.start <= e + SHORTEST) => {
                last.end = last.end.map(|e| e.max(end));
                last.selected |= segment.selected;
            }
            _ => result.push(segment),
        }
    }
    result
}

/// Gộp mọi đoạn đang chọn thành một, từ đầu đoạn sớm nhất tới cuối đoạn muộn nhất.
pub fn combine_selected(segments: &[Segment]) -> Vec<Segment> {
    let chosen = |s: &Segment| s.selected && s.end.is_some();
    let Some(first) = segments.iter().position(chosen) else { return segments.to_vec() };
    let ranges: Vec<(f64, f64)> = segments.iter().filter(|s| chosen(s)).filter_map(Segment::range).collect();
    let mut merged = segments[first].clone();
    merged.start = ranges.iter().map(|r| r.0).fold(f64::INFINITY, f64::min);
    merged.end = Some(ranges.iter().map(|r| r.1).fold(0.0, f64::max));
    let mut result: Vec<Segment> = segments.iter().filter(|s| !chosen(s)).cloned().collect();
    result.insert(segments[..first].iter().filter(|s| !chosen(s)).count(), merged);
    result
}

/// Chia đôi đoạn tại `time`; `false` nếu thời điểm nằm ngoài đoạn.
pub fn split(segments: &mut Vec<Segment>, index: usize, time: f64) -> bool {
    let Some((start, end)) = segments.get(index).and_then(Segment::range) else { return false };
    if time - start < SHORTEST || end - time < SHORTEST {
        return false;
    }
    let mut second = segments[index].clone();
    second.start = time;
    segments[index].end = Some(time);
    segments.insert(index + 1, second);
    true
}

/// Chia khoảng `from..to` thành các đoạn dài `length` giây.
pub fn by_length(from: f64, to: f64, length: f64) -> Vec<Segment> {
    let length = length.max(0.1);
    let count = (((to - from) / length - 1e-6).ceil().max(0.0) as usize).min(10_000);
    (0..count).map(|i| Segment::new(from + i as f64 * length, (from + (i + 1) as f64 * length).min(to))).collect()
}

pub fn by_count(from: f64, to: f64, count: usize) -> Vec<Segment> {
    let count = count.clamp(1, 10_000);
    let length = (to - from) / count as f64;
    (0..count).map(|i| Segment::new(from + i as f64 * length, if i + 1 == count { to } else { from + (i + 1) as f64 * length })).collect()
}

/// Bộ sinh số ngẫu nhiên nhỏ gọn (xorshift), đủ cho việc xáo trộn.
pub struct Random(u64);

impl Random {
    pub fn new(seed: u64) -> Random {
        Random(seed | 1)
    }

    pub fn from_clock() -> Random {
        Random::new(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(7, |d| d.as_nanos() as u64))
    }

    /// Trong khoảng `from..to`.
    pub fn between(&mut self, from: f64, to: f64) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        from + (self.0 >> 11) as f64 / (1u64 << 53) as f64 * (to - from)
    }
}

/// Đoạn dài ngẫu nhiên, cách nhau ngẫu nhiên.
pub fn random(from: f64, to: f64, length: (f64, f64), gap: (f64, f64), random: &mut Random) -> Vec<Segment> {
    let mut result = Vec::new();
    let mut at = from + random.between(gap.0, gap.1);
    while at < to && result.len() < 10_000 {
        let end = at + random.between(length.0.max(0.1), length.1.max(length.0).max(0.1));
        result.push(Segment::new(at, end.min(to)));
        at = end + random.between(gap.0.max(0.0), gap.1.max(gap.0).max(0.0));
    }
    result
}

pub fn shuffle(segments: &mut [Segment], random: &mut Random) {
    for index in (1..segments.len()).rev() {
        let other = random.between(0.0, (index + 1) as f64) as usize;
        segments.swap(index, other.min(index));
    }
}

/// Mỗi đoạn kéo dài từ một mốc tới mốc kế tiếp.
pub fn between_times(times: &[f64], duration: f64) -> Vec<Segment> {
    let mut times: Vec<f64> = times.iter().copied().filter(|t| (SHORTEST..duration).contains(t)).collect();
    times.push(0.0);
    times.push(duration);
    times.sort_by(f64::total_cmp);
    times.windows(2).filter(|w| w[1] - w[0] >= SHORTEST).map(|w| Segment::new(w[0], w[1])).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ranges(segments: &[Segment]) -> Vec<(f64, f64)> {
        segments.iter().filter_map(Segment::range).collect()
    }

    fn list(ranges: &[(f64, f64)]) -> Vec<Segment> {
        ranges.iter().map(|(a, b)| Segment::new(*a, *b)).collect()
    }

    #[test]
    fn inverting_and_filling() {
        let mut segments = list(&[(5.0, 7.0), (0.0, 2.0), (6.0, 8.0)]);
        segments.push(Segment::marker(3.0));
        assert_eq!(ranges(&invert(&segments, 10.0)), [(2.0, 5.0), (8.0, 10.0)]);
        assert_eq!(invert(&segments, 10.0).len(), 3);
        assert_eq!(ranges(&invert(&[], 10.0)), [(0.0, 10.0)]);
        assert!(invert(&list(&[(0.0, 10.0)]), 10.0).is_empty());
        assert_eq!(ranges(&fill_gaps(&segments, 10.0)), [(0.0, 2.0), (2.0, 5.0), (5.0, 7.0), (6.0, 8.0), (8.0, 10.0)]);
    }

    #[test]
    fn combining_and_splitting() {
        let mut segments = list(&[(4.0, 6.0), (1.0, 2.0), (2.0, 3.0), (8.0, 9.0)]);
        segments[1].name = "đầu".into();
        assert_eq!(ranges(&combine_overlapping(&segments)), [(1.0, 3.0), (4.0, 6.0), (8.0, 9.0)]);
        assert_eq!(combine_overlapping(&segments)[0].name, "đầu");
        segments[0].selected = false;
        assert_eq!(ranges(&combine_selected(&segments)), [(4.0, 6.0), (1.0, 9.0)]);
        assert!(split(&mut segments, 3, 8.25));
        assert_eq!(ranges(&segments)[3..], [(8.0, 8.25), (8.25, 9.0)]);
        assert!(!split(&mut segments, 0, 6.0) && !split(&mut segments, 99, 1.0));
    }

    #[test]
    fn dividing() {
        assert_eq!(ranges(&by_length(0.0, 10.0, 4.0)), [(0.0, 4.0), (4.0, 8.0), (8.0, 10.0)]);
        assert_eq!(by_length(0.0, 9.0, 3.0).len(), 3);
        assert_eq!(ranges(&by_count(2.0, 5.0, 3)), [(2.0, 3.0), (3.0, 4.0), (4.0, 5.0)]);
        assert_eq!(ranges(&between_times(&[6.0, 3.0, 0.0, 99.0], 10.0)), [(0.0, 3.0), (3.0, 6.0), (6.0, 10.0)]);
        let mut source = Random::new(42);
        let parts = random(0.0, 100.0, (2.0, 5.0), (1.0, 3.0), &mut source);
        assert!(parts.len() > 10 && parts.iter().all(|s| s.start >= 1.0 && s.length() <= 5.0 && s.end.unwrap() <= 100.0));
        assert!(parts.windows(2).all(|w| w[1].start - w[0].end.unwrap() >= 1.0));
        let mut mixed = parts.clone();
        shuffle(&mut mixed, &mut source);
        assert_ne!(mixed, parts);
        sort(&mut mixed);
        assert_eq!(mixed, parts);
    }

    #[test]
    fn cleaning() {
        let segments = clean(vec![Segment::new(-1.0, 3.0), Segment::new(5.0, 5.0), Segment::new(9.0, 99.0), Segment::new(20.0, 30.0), Segment::marker(4.0)], 10.0);
        assert_eq!(ranges(&segments), [(0.0, 3.0), (9.0, 10.0)]);
        assert_eq!(segments.len(), 3);
    }
}
