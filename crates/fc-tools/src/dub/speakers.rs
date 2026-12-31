//! Ai nói lúc nào: Nemotron 3 Diarization, tối đa 8 người.
//!
//! File dài được nghe từng khúc 27 giây. Mỗi khúc nghe kèm một "trí nhớ" gồm những quãng tiêu biểu của từng người
//! đã gặp, nên người số 1 ở đầu phim vẫn là người số 1 ở cuối phim.

use anyhow::{Context, Result, ensure};

use super::sound::{Mel, Pcm};
use crate::neural::{Net, cores, numbers, tensor};
use crate::{Control, components};

pub const PEOPLE: usize = 8;
const WIDTH: usize = 512;
const BANDS: usize = 128;
/// Mỗi khung của mô hình gồm 8 khung phổ, tức 80 ms.
const GROUP: usize = 8;
pub const FRAME: f64 = 0.08;

// Các số trong config.json của mô hình, chế độ nghe cả file.
const CHUNK: usize = 340;
const AHEAD: usize = 40;
const QUEUE: usize = 40;
const UPDATE: usize = 300;
const CACHE: usize = 264;
const SILENT: usize = 1;
const THRESHOLD: f32 = 0.25;
const NEWEST: f32 = 0.05;

type Odds = [f32; PEOPLE];

/// Khả năng từng người đang nói trong mỗi 80 ms.
#[derive(Default)]
pub struct Turns(pub Vec<Odds>);

impl Turns {
    fn within(&self, start: f64, end: f64) -> &[Odds] {
        let at = |time: f64| ((time / FRAME).round().max(0.0) as usize).min(self.0.len());
        let from = at(start).min(self.0.len().saturating_sub(1));
        &self.0[from..at(end).max(from + 1).min(self.0.len())]
    }

    /// Người nói nhiều nhất trong quãng này.
    pub fn who(&self, start: f64, end: f64) -> Option<usize> {
        let frames = self.within(start, end);
        let total = |person: usize| frames.iter().map(|f| f[person]).sum::<f32>();
        let best = (0..PEOPLE).max_by(|a, b| total(*a).total_cmp(&total(*b)))?;
        (total(best) > 0.2 * frames.len().max(1) as f32).then_some(best)
    }

    /// Phần của quãng này mà chỉ một mình người ấy nói.
    pub fn alone(&self, person: usize, start: f64, end: f64) -> f32 {
        let frames = self.within(start, end);
        let clean = frames.iter().filter(|f| f[person] > 0.6 && f.iter().enumerate().all(|(p, v)| p == person || *v < 0.3)).count();
        clean as f32 / frames.len().max(1) as f32
    }
}

/// Một khung đã nhớ.
#[derive(Clone)]
struct Kept {
    embed: Vec<f32>,
    odds: Odds,
}

/// Bộ nhớ người nói, làm đúng theo bản gốc của tác giả mô hình.
#[derive(Default)]
struct Memory {
    cache: Vec<Kept>,
    queue: Vec<Vec<f32>>,
    /// Đã xếp lại theo người thì khả năng ghi kèm mới đúng; trước đó phải lấy theo lượt nghe mới nhất.
    compressed: bool,
}

impl Memory {
    fn embeds(&self) -> Vec<f32> {
        self.cache.iter().map(|k| &k.embed).chain(&self.queue).flatten().copied().collect()
    }

    fn len(&self) -> usize {
        self.cache.len() + self.queue.len()
    }

    /// `odds` gồm cả phần nhớ lẫn khúc mới; `chunk` là các khung mới, không kể phần nghe trước.
    fn update(&mut self, odds: &[Odds], chunk: Vec<Vec<f32>>, silence: &[f32]) {
        let (cached, queued) = (self.cache.len(), self.queue.len());
        self.queue.extend(chunk);
        let waiting = self.queue.len();
        if waiting <= QUEUE {
            return;
        }
        if !self.compressed {
            self.cache.iter_mut().zip(odds).for_each(|(kept, odds)| kept.odds = *odds);
        }
        debug_assert!(odds.len() >= cached + queued.max(waiting));
        let popped = UPDATE.max(waiting - QUEUE).min(waiting);
        let moved = self.queue.drain(..popped).zip(&odds[cached..]).map(|(embed, odds)| Kept { embed, odds: *odds });
        self.cache.extend(moved);
        if self.cache.len() > CACHE {
            self.cache = compress(&self.cache, silence);
            self.compressed = true;
        }
    }
}

/// Điểm của một người trong từng khung: càng chắc chắn chỉ có mình người ấy nói thì càng cao.
fn scores(frames: &[Kept], person: usize) -> Vec<f32> {
    let budget = (CACHE / PEOPLE - SILENT) as f32;
    let log = |v: f32| v.max(THRESHOLD).ln();
    let mut scores: Vec<f32> = frames
        .iter()
        .map(|f| {
            let own = f.odds[person];
            if own <= 0.5 {
                return f32::NEG_INFINITY;
            }
            log(own) - log(1.0 - own) + f.odds.iter().map(|o| log(1.0 - o)).sum::<f32>() + 2f32.ln()
        })
        .collect();
    if scores.iter().filter(|s| **s > 0.0).count() >= (budget * 0.5) as usize {
        scores.iter_mut().filter(|s| **s <= 0.0).for_each(|s| *s = f32::NEG_INFINITY);
    }
    scores.iter_mut().skip(CACHE).for_each(|s| *s += NEWEST);
    // Ai cũng phải giữ được một phần chỗ, người nói nhiều không lấn hết.
    for (share, boost) in [(0.75, 2.0 * 2f32.ln()), (1.5, 2f32.ln())] {
        let mut order: Vec<usize> = (0..scores.len()).collect();
        order.sort_by(|a, b| scores[*b].total_cmp(&scores[*a]));
        order.iter().take((budget * share) as usize).for_each(|i| scores[*i] += boost);
    }
    scores
}

/// Giữ `CACHE` khung đáng nhớ nhất, xếp theo người rồi theo thời gian.
fn compress(frames: &[Kept], silence: &[f32]) -> Vec<Kept> {
    let quiet = Kept { embed: silence.to_vec(), odds: [0.0; PEOPLE] };
    let mut all: Vec<(f32, usize, usize)> = Vec::new();
    for person in 0..PEOPLE {
        all.extend(scores(frames, person).into_iter().enumerate().map(|(i, s)| (s, person, i)));
        all.extend((0..SILENT).map(|i| (f32::INFINITY, person, frames.len() + i)));
    }
    all.sort_by(|a, b| b.0.total_cmp(&a.0));
    all.truncate(CACHE);
    let mut chosen: Vec<(usize, usize)> = all.iter().filter(|(s, ..)| *s > f32::NEG_INFINITY).map(|(_, person, index)| (*person, *index)).collect();
    chosen.sort_unstable();
    let mut kept: Vec<Kept> = chosen.into_iter().map(|(_, index)| frames.get(index).unwrap_or(&quiet).clone()).collect();
    kept.resize(CACHE, quiet);
    kept
}

pub fn listen(sound: &mut Pcm, share: (f64, f64), control: &Control) -> Result<Turns> {
    let mut net = Net::open(&components::require("speakers")?.join("model_q4.onnx"), cores())?;
    let mel = Mel::slaney();
    let total = sound.samples / super::sound::HOP / GROUP;
    let mut memory = Memory::default();
    let mut turns = Vec::with_capacity(total);
    for start in (0..total).step_by(CHUNK) {
        control.check()?;
        let end = (start + CHUNK).min(total);
        let heard = (end + AHEAD).min(total) - start;
        let known = memory.len();
        let features = mel.centered(sound, start * GROUP, heard * GROUP)?;
        let outputs = net.run(vec![
            ("input_features", tensor(&[1, (heard * GROUP) as i64, BANDS as i64], features)?.into()),
            ("cached_embeds", tensor(&[1, known as i64, WIDTH as i64], memory.embeds())?.into()),
            ("attention_mask", tensor(&[1, (known + heard) as i64], vec![1i64; known + heard])?.into()),
        ])?;
        let output = |name: &str| -> Result<&[f32]> { Ok(numbers::<f32>(&outputs.iter().find(|(n, _)| n == name).with_context(|| format!("no {name}"))?.1)?.1) };
        let (logits, embeds, silence) = (output("logits")?, output("chunk_embeds")?, output("silence_embeds")?);
        ensure!(logits.len() == (known + heard) * GROUP * PEOPLE && embeds.len() == heard * WIDTH && silence.len() == WIDTH, "unexpected model output");
        let odds: Vec<Odds> = logits
            .chunks_exact(GROUP * PEOPLE)
            .map(|group| std::array::from_fn(|p| group.chunks_exact(PEOPLE).map(|f| 1.0 / (1.0 + (-f[p]).exp())).sum::<f32>() / GROUP as f32))
            .collect();
        turns.extend_from_slice(&odds[known..known + end - start]);
        memory.update(&odds, embeds.chunks_exact(WIDTH).take(end - start).map(<[f32]>::to_vec).collect(), silence);
        control.set_progress(share.0 + (share.1 - share.0) * end as f64 / total as f64);
    }
    Ok(Turns(turns))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn odds(person: usize, value: f32) -> Odds {
        std::array::from_fn(|p| if p == person { value } else { 0.02 })
    }

    #[test]
    fn everyone_is_remembered() {
        let mut memory = Memory::default();
        let silence = [9.0f32; 2];
        // Người 0 nói suốt, người 3 chỉ nói 20 khung ở đầu.
        let mut heard = 0;
        for chunk in 0..6 {
            let new: Vec<Odds> = (0..CHUNK).map(|i| odds(if chunk == 0 && i < 20 { 3 } else { 0 }, 0.95)).collect();
            let mut all: Vec<Odds> = memory.cache.iter().map(|k| k.odds).collect();
            all.extend(memory.queue.iter().map(|_| odds(0, 0.95)));
            all.extend(&new);
            all.extend([odds(1, 0.9); AHEAD]);
            memory.update(&all, new.iter().map(|_| { heard += 1; vec![heard as f32; 2] }).collect(), &silence);
            assert!(memory.cache.len() <= CACHE && memory.queue.len() <= QUEUE, "{} {}", memory.cache.len(), memory.queue.len());
        }
        let count = |person: usize| memory.cache.iter().filter(|k| k.odds[person] > 0.5).count();
        assert!(memory.compressed && memory.cache.len() == CACHE);
        assert_eq!((count(3), count(1)), (20, 0));
        assert!(count(0) > 100);
        // Mỗi người có một chỗ im lặng ngăn cách.
        assert!(memory.cache.iter().filter(|k| k.embed == silence).count() >= PEOPLE * SILENT);
        assert_eq!(memory.embeds().len(), memory.len() * 2);
    }

    #[test]
    fn the_loudest_talker_wins() {
        let turns = Turns((0..50).map(|i| odds(if i < 20 { 2 } else { 5 }, 0.9)).collect());
        assert_eq!((turns.who(0.0, 1.0), turns.who(1.2, 4.0), turns.who(3.0, 99.0)), (Some(2), Some(5), Some(5)));
        assert_eq!((turns.alone(2, 0.0, 1.6), turns.alone(2, 1.6, 4.0)), (1.0, 0.0));
        assert_eq!((Turns(vec![[0.1; PEOPLE]; 9]).who(0.0, 0.5), Turns::default().who(0.0, 1.0)), (None, None));
    }
}
