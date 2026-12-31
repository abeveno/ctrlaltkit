//! VieNeu-TTS v3 Turbo: đoán từng khung tiếng một, 48 kHz, đọc được cả tiếng Việt lẫn tiếng Anh.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use ort::session::SessionInputValue;
use ort::value::DynValue;
use serde_json::Value;

use super::random::Random;
use super::vietnamese::Phonemes;
use super::{Piece, Reader, Timbre, npz};
use crate::neural::{Net, numbers, tensor};

const RATE: u32 = 48_000;
const LIMIT: usize = 256;
const HIDDEN: usize = 768;
/// Số bảng mã trong mỗi khung tiếng, và số mã trong mỗi bảng.
const BOOKS: usize = 16;
const CODES: usize = 1024;
const LAYERS: usize = 12;
/// Khung tiếng mỗi giây là 12,5.
const LONGEST: usize = 300;
/// Nhiều hơn hai luồng gần như không nhanh thêm; muốn nhanh thì đọc nhiều phần cùng lúc.
pub const THREADS: usize = 2;
const TEMPERATURE: f32 = 0.8;
const TOP: usize = 25;
const NUCLEUS: f32 = 0.95;
/// Mã vừa dùng trong 64 khung gần nhất thì bớt khả năng được chọn lại, để không lặp mãi một âm.
const REPEAT: f32 = 1.2;
const MEMORY: usize = 64;

// Các mã đặc biệt trong config.json.
const PROMPT_START: usize = 3;
const PROMPT_END: usize = 4;
const SPEECH: usize = 5;
const SPEECH_END: usize = 6;
const REFERENCE: usize = 7;
const STYLE: usize = 16;

/// Mọi số trong một mảng JSON, kể cả mảng lồng nhau.
fn flatten(value: &Value) -> Vec<f32> {
    match value {
        Value::Array(items) => items.iter().flat_map(flatten).collect(),
        _ => value.as_f64().map(|n| n as f32).into_iter().collect(),
    }
}

fn preset(folder: &Path, name: &str) -> Result<Timbre> {
    let mut voices: Value = serde_json::from_slice(&std::fs::read(folder.join("voices.json"))?)?;
    let voice = match voices["presets"][name].take() {
        Value::Null => bail!("unknown voice {name}"),
        voice => voice,
    };
    let mut codes: Vec<usize> = flatten(&voice["codes"]).iter().map(|c| *c as usize).collect();
    // Khung cuối mang mã 455 là phần đệm của bộ mã hoá, nghe thành một tiếng lạ.
    if codes.len() > BOOKS && codes[codes.len() - BOOKS] == 455 {
        codes.truncate(codes.len() - BOOKS);
    }
    Ok(Timbre { speaker: flatten(&voice["speaker_emb"]), codes })
}

/// Đổi dấu ấn giọng thành một dòng của mô hình.
struct Projection {
    weights: Vec<f32>,
    bias: Vec<f32>,
    scale: Vec<f32>,
    shift: Vec<f32>,
    epsilon: f32,
}

pub struct Turbo {
    folder: PathBuf,
    projection: Projection,
    phonemes: Phonemes,
    tokenizer: Tokenizer,
    prefill: Net,
    step: Net,
    acoustic: Net,
    decoder: Net,
    text: Vec<f32>,
    audio: Vec<f32>,
    /// Dấu ấn của giọng, cộng vào mọi vị trí.
    voice: Vec<f32>,
    /// Vài giây tiếng mẫu của giọng, mỗi khung `BOOKS` mã.
    sample: Vec<usize>,
}

impl Turbo {
    pub fn open(folder: &Path, dictionary: &Path, voice: &str) -> Result<Turbo> {
        let mut heads = npz::read(&folder.join("vieneu_v3_heads.npz"))?;
        let mut head = |name: &str| heads.remove(name).with_context(|| format!("no {name}"));
        let projection = Projection { weights: head("xvec_w")?, bias: head("xvec_b")?, scale: head("xvec_ln_w")?, shift: head("xvec_ln_b")?, epsilon: head("xvec_ln_eps")?.first().copied().unwrap_or(1e-5) };
        let (text, audio) = (head("text_emb")?, head("audio_emb")?);
        ensure!(audio.len() == BOOKS * CODES * HIDDEN && text.len() % HIDDEN == 0, "unexpected model size");
        let open = |name: &str| Net::open(&folder.join(name), THREADS);
        let mut turbo = Turbo {
            folder: folder.to_owned(),
            projection,
            phonemes: Phonemes::open(dictionary)?,
            tokenizer: Tokenizer::open(&folder.join("tokenizer.json"))?,
            prefill: open("vieneu_prefill.onnx")?,
            step: open("vieneu_decode_step.onnx")?,
            acoustic: open("vieneu_acoustic_cached.onnx")?,
            decoder: open("moss_audio_tokenizer_decode_step.onnx")?,
            text,
            audio,
            voice: Vec::new(),
            sample: Vec::new(),
        };
        turbo.change(voice, None)?;
        Ok(turbo)
    }

    fn code(&self, book: usize, code: usize) -> &[f32] {
        let start = (book * CODES + code) * HIDDEN;
        &self.audio[start..start + HIDDEN]
    }

    /// Một dòng đầu vào: chữ, cộng các mã tiếng nếu có, cộng giọng.
    fn row(&self, token: usize, codes: &[usize], output: &mut Vec<f32>) {
        let start = output.len();
        output.extend_from_slice(&self.text[token * HIDDEN..(token + 1) * HIDDEN]);
        let row = &mut output[start..];
        for (book, code) in codes.iter().enumerate() {
            add(row, self.code(book, *code));
        }
        add(row, &self.voice);
    }

    /// Đoán lần lượt 16 mã của một khung. Trả về thêm: đã hết lời chưa.
    fn frame(&mut self, state: &[f32], history: &mut [History], random: &mut Random) -> Result<([usize; BOOKS], bool)> {
        let mut input = state.to_vec();
        input.extend_from_slice(&self.text[SPEECH * HIDDEN..(SPEECH + 1) * HIDDEN]);
        let mut keys = tensor::<f32>(&[1, 8, 0, 96], Vec::new())?;
        let mut values = tensor::<f32>(&[1, 8, 0, 96], Vec::new())?;
        let mut codes = [0; BOOKS];
        let mut ended = false;
        for book in 0..BOOKS {
            let rows = if book == 0 { 2 } else { 1 };
            let positions: Vec<i64> = if book == 0 { vec![0, 1] } else { vec![book as i64 + 1] };
            let outputs = self.acoustic.run(vec![
                ("token_emb", tensor(&[1, rows, HIDDEN as i64], std::mem::take(&mut input))?.into()),
                ("position_ids", tensor(&[1, rows], positions)?.into()),
                ("past_k_0", (&keys).into()),
                ("past_v_0", (&values).into()),
            ])?;
            let mut outputs = outputs.into_iter().map(|o| o.1);
            let hidden = outputs.next().context("no output")?;
            (keys, values) = (outputs.next().context("no keys")?, outputs.next().context("no values")?);
            let hidden = numbers::<f32>(&hidden)?.1;
            if book == 0 {
                let best = self.text.chunks_exact(HIDDEN).map(|w| dot(w, &hidden[..HIDDEN])).enumerate().max_by(|a, b| a.1.total_cmp(&b.1));
                ended = best.is_some_and(|b| b.0 == SPEECH_END);
            }
            let last = &hidden[hidden.len() - HIDDEN..];
            let mut scores: Vec<f32> = self.audio[book * CODES * HIDDEN..(book + 1) * CODES * HIDDEN].chunks_exact(HIDDEN).map(|w| dot(w, last)).collect();
            history[book].discourage(&mut scores);
            codes[book] = pick(&scores, random);
            history[book].add(codes[book]);
            input = self.code(book, codes[book]).to_vec();
        }
        Ok((codes, ended))
    }

    fn frames(&mut self, sounds: &str, longest: usize, random: &mut Random) -> Result<Vec<[usize; BOOKS]>> {
        let mut prompt = Vec::new();
        for token in [STYLE, PROMPT_START].into_iter().chain(self.tokenizer.encode(sounds)).chain([PROMPT_END]) {
            self.row(token, &[], &mut prompt);
        }
        for codes in self.sample.chunks_exact(BOOKS) {
            self.row(REFERENCE, codes, &mut prompt);
        }
        let length = (prompt.len() / HIDDEN) as i64;
        let outputs = self.prefill.run(vec![("inputs_embeds", tensor(&[1, length, HIDDEN as i64], prompt)?.into())])?;
        let mut outputs = outputs.into_iter().map(|o| o.1);
        let hidden = outputs.next().context("no output")?;
        let hidden = numbers::<f32>(&hidden)?.1;
        let mut state = hidden[hidden.len() - HIDDEN..].to_vec();
        let mut past: Vec<DynValue> = outputs.collect();
        let names: Vec<String> = ["k", "v"].iter().flat_map(|kind| (0..LAYERS).map(move |i| format!("past_{kind}_{i}"))).collect();

        let mut history: Vec<History> = (0..BOOKS).map(|_| History::default()).collect();
        let mut frames = Vec::new();
        for index in 0..longest {
            let (codes, ended) = self.frame(&state, &mut history, random)?;
            frames.push(codes);
            if ended {
                break;
            }
            let mut row = Vec::with_capacity(HIDDEN);
            self.row(SPEECH, &codes, &mut row);
            let mut inputs: Vec<(&str, SessionInputValue)> = vec![
                ("inputs_embeds", tensor(&[1, 1, HIDDEN as i64], row)?.into()),
                ("position_ids", tensor(&[1, 1], vec![length + index as i64])?.into()),
            ];
            inputs.extend(names.iter().map(String::as_str).zip(past.iter().map(SessionInputValue::from)));
            let mut outputs = self.step.run(inputs)?.into_iter().map(|o| o.1);
            let hidden = outputs.next().context("no output")?;
            state = numbers::<f32>(&hidden)?.1.to_vec();
            past = outputs.collect();
        }
        Ok(frames)
    }

    /// Đổi mã thành tiếng, mỗi lần 25 khung: giải mã cả đoạn dài một lượt tốn bộ nhớ gấp nhiều lần.
    fn decode(&mut self, frames: &[[usize; BOOKS]]) -> Result<Vec<f32>> {
        let mut state: HashMap<String, DynValue> = HashMap::new();
        for (name, shape) in self.decoder.inputs() {
            let count = shape.iter().product::<i64>().unsigned_abs() as usize;
            let value = if name.starts_with("attn_cached_positions") {
                tensor(&shape, vec![-1i32; count])?
            } else if name.starts_with("attn_cached") {
                tensor(&shape, vec![0f32; count])?
            } else if name.contains("offset") {
                tensor(&shape, vec![0i32; count])?
            } else {
                continue;
            };
            state.insert(name.to_owned(), value);
        }
        let mut sound = Vec::new();
        for window in frames.chunks(25) {
            let count = window.len() as i64;
            let codes: Vec<i32> = window.iter().flatten().map(|c| *c as i32).collect();
            let mut inputs: Vec<(&str, SessionInputValue)> = vec![("audio_codes", tensor(&[1, count, BOOKS as i64], codes)?.into()), ("audio_code_lengths", tensor(&[1], vec![count as i32])?.into())];
            inputs.extend(state.iter().map(|(name, value)| (name.as_str(), value.into())));
            let outputs = self.decoder.run(inputs)?;
            for (name, value) in outputs {
                if name == "audio" {
                    let (shape, samples) = numbers::<f32>(&value)?;
                    // Hai kênh giống nhau, lấy trung bình.
                    let length = *shape.last().context("no sound")? as usize;
                    let channels = samples.len() / length.max(1);
                    sound.extend((0..length).map(|i| (0..channels).map(|c| samples[c * length + i]).sum::<f32>() / channels as f32));
                } else if let Some((before, index)) = name.rsplit_once("_out_") {
                    state.insert(format!("{before}_{index}"), value);
                }
            }
        }
        Ok(sound)
    }
}

impl Reader for Turbo {
    fn rate(&self) -> u32 {
        RATE
    }

    fn pieces(&mut self, paragraph: &str) -> Result<Vec<Piece>> {
        Ok(self.phonemes.pieces(paragraph, LIMIT))
    }

    fn say(&mut self, sounds: &str) -> Result<Vec<f32>> {
        let longest = most_frames(sounds);
        let mut best: Option<(bool, usize, Vec<f32>)> = None;
        for attempt in 0..3 {
            let frames = self.frames(sounds, longest, &mut Random::new(sounds, attempt))?;
            let sound = self.decode(&frames)?;
            // Phần một, hai tiếng đôi khi không dừng đúng chỗ mà bịa thêm lời: đọc lại, giữ bản ngắn nhất.
            let suspect = babbles(&sound, sounds, frames.len(), longest);
            if best.as_ref().is_none_or(|b| (suspect, frames.len()) < (b.0, b.1)) {
                best = Some((suspect, frames.len(), sound));
            }
            if !suspect {
                break;
            }
        }
        Ok(best.map(|b| b.2).unwrap_or_default())
    }

    fn change(&mut self, voice: &str, timbre: Option<&Timbre>) -> Result<()> {
        let timbre = match timbre {
            Some(timbre) => timbre.clone(),
            None => preset(&self.folder, voice)?,
        };
        ensure!(!timbre.speaker.is_empty() && timbre.speaker.len() * self.projection.bias.len() == self.projection.weights.len(), "unexpected voice size");
        ensure!(timbre.codes.len() % BOOKS == 0 && timbre.codes.iter().all(|c| *c < CODES), "unexpected voice sample");
        self.voice = anchor(&timbre.speaker, &self.projection);
        self.sample = timbre.codes;
        Ok(())
    }
}

fn dot(a: &[f32], b: &[f32]) -> f32 {
    // Cộng theo 8 làn để trình biên dịch dùng lệnh vector.
    let mut lanes = [0f32; 8];
    for (a, b) in a.chunks_exact(8).zip(b.chunks_exact(8)) {
        for i in 0..8 {
            lanes[i] += a[i] * b[i];
        }
    }
    lanes.iter().sum()
}

fn add(to: &mut [f32], from: &[f32]) {
    for (a, b) in to.iter_mut().zip(from) {
        *a += b;
    }
}

/// Đổi 192 số đặc trưng của giọng thành một dòng của mô hình.
fn anchor(speaker: &[f32], Projection { weights, bias, scale, shift, epsilon }: &Projection) -> Vec<f32> {
    let row: Vec<f32> = weights.chunks_exact(speaker.len()).zip(bias).map(|(w, b)| w.iter().zip(speaker).map(|(a, b)| a * b).sum::<f32>() + b).collect();
    let mean = row.iter().sum::<f32>() / row.len() as f32;
    let variance = row.iter().map(|v| (v - mean).powi(2)).sum::<f32>() / row.len() as f32;
    row.iter().zip(scale).zip(shift).map(|((v, scale), shift)| (v - mean) / (variance + epsilon).sqrt() * scale + shift).collect()
}

#[derive(Default)]
struct History(VecDeque<usize>);

impl History {
    fn add(&mut self, code: usize) {
        self.0.push_back(code);
        if self.0.len() > MEMORY {
            self.0.pop_front();
        }
    }

    fn discourage(&self, scores: &mut [f32]) {
        let mut seen = [false; CODES];
        for code in &self.0 {
            if !std::mem::replace(&mut seen[*code], true) {
                scores[*code] = if scores[*code] < 0.0 { scores[*code] * REPEAT } else { scores[*code] / REPEAT };
            }
        }
    }
}

/// Chọn ngẫu nhiên trong những mã có điểm cao nhất.
fn pick(scores: &[f32], random: &mut Random) -> usize {
    let mut order: Vec<usize> = (0..scores.len()).collect();
    order.select_nth_unstable_by(TOP, |a, b| scores[*b].total_cmp(&scores[*a]));
    order.truncate(TOP);
    order.sort_unstable_by(|a, b| scores[*b].total_cmp(&scores[*a]));
    let top = scores[order[0]];
    let weights: Vec<f32> = order.iter().map(|i| ((scores[*i] - top) / TEMPERATURE).exp()).collect();
    let total: f32 = weights.iter().sum();
    let mut kept = 0;
    let mut sum = 0.0;
    while kept < weights.len() && sum < NUCLEUS * total {
        sum += weights[kept];
        kept += 1;
    }
    let mut left = random.unit() as f32 * sum;
    for (index, weight) in order.iter().zip(&weights).take(kept) {
        left -= weight;
        if left <= 0.0 {
            return *index;
        }
    }
    order[0]
}

const VOWELS: &str = "aeiouyæɐɑɒɔəɘɛɜɤɯɵøœʉʊʌɪɨɚɝᵻᵿ";

/// Số tiếng trong chuỗi âm vị; từ tiếng Anh có thể có nhiều tiếng.
fn syllables(sounds: &str) -> usize {
    let mut total = 0;
    for word in sounds.split_whitespace() {
        let (mut groups, mut in_vowel, mut consonant) = (0, false, true);
        for c in word.chars() {
            if VOWELS.contains(c) {
                if !in_vowel && consonant {
                    groups += 1;
                }
                (in_vowel, consonant) = (true, false);
            } else if "ˈˌ".contains(c) && groups > 0 {
                (in_vowel, consonant) = (false, true);
            } else if "ːˈˌ".contains(c) || c.is_ascii_digit() {
                in_vowel = false;
            } else {
                (in_vowel, consonant) = (false, true);
            }
        }
        if word.chars().any(char::is_alphabetic) {
            total += groups.max(1);
        }
    }
    total
}

/// Số khung nhiều nhất mà lời này có thể cần.
fn most_frames(sounds: &str) -> usize {
    let length = sounds.chars().count();
    let most = 24 + 2 * length;
    let syllables = syllables(sounds).max(1);
    let most = if syllables <= 4 && length <= 24 * syllables { most.min(13 + 5 * (syllables - 1)) } else { most };
    most.min(LONGEST)
}

/// Phần rất ngắn mà có nhiều cụm tiếng hơn số tiếng cần đọc, hoặc chạy tới sát trần, là đã nói thêm.
fn babbles(sound: &[f32], sounds: &str, frames: usize, longest: usize) -> bool {
    let syllables = syllables(sounds);
    (1..=3).contains(&syllables) && (bursts(sound) > syllables || (syllables <= 2 && frames + 1 >= longest))
}

fn bursts(sound: &[f32]) -> usize {
    let levels: Vec<f32> = sound.chunks_exact(RATE as usize / 100).map(|w| (w.iter().map(|v| v * v).sum::<f32>() / w.len() as f32).sqrt()).collect();
    let peak = levels.iter().copied().fold(0.0, f32::max);
    if peak <= 1e-6 {
        return 0;
    }
    let threshold = peak * 10f32.powf(-18.0 / 20.0);
    let mut spans: Vec<(usize, usize)> = Vec::new();
    for (index, _) in levels.iter().enumerate().filter(|(_, level)| **level > threshold) {
        match spans.last_mut() {
            Some(span) if index - span.1 <= 6 => span.1 = index,
            _ => spans.push((index, index)),
        }
    }
    spans.iter().filter(|(start, end)| end - start + 1 >= 3).count()
}

/// Bộ chia âm vị thành mã (BPE theo byte, kiểu GPT-2) với một từ điển rất nhỏ.
struct Tokenizer {
    ids: HashMap<String, usize>,
    ranks: HashMap<(String, String), usize>,
    letters: [char; 256],
}

impl Tokenizer {
    fn open(path: &Path) -> Result<Tokenizer> {
        let model = serde_json::from_slice::<Value>(&std::fs::read(path)?)?["model"].take();
        let ids = model["vocab"].as_object().context("no vocabulary")?.iter().filter_map(|(k, v)| Some((k.clone(), v.as_u64()? as usize))).collect();
        let pair = |v: &Value| match v {
            Value::String(text) => text.split_once(' ').map(|(a, b)| (a.to_owned(), b.to_owned())),
            _ => Some((v[0].as_str()?.to_owned(), v[1].as_str()?.to_owned())),
        };
        let ranks = model["merges"].as_array().context("no merges")?.iter().filter_map(pair).enumerate().map(|(i, p)| (p, i)).collect();
        // Byte in được giữ nguyên, byte còn lại dời lên từ U+0100.
        let mut letters = ['\0'; 256];
        let mut next = 0x100;
        for byte in 0..=255u8 {
            letters[usize::from(byte)] = if matches!(byte, 33..=126 | 161..=172 | 174..=255) {
                char::from(byte)
            } else {
                next += 1;
                char::from_u32(next - 1).context("bad character")?
            };
        }
        Ok(Tokenizer { ids, ranks, letters })
    }

    fn encode(&self, text: &str) -> Vec<usize> {
        words(text).into_iter().flat_map(|w| self.word(w)).collect()
    }

    fn word(&self, word: &str) -> Vec<usize> {
        let mut parts: Vec<String> = word.bytes().map(|b| self.letters[usize::from(b)].to_string()).collect();
        while let Some((_, at)) = (1..parts.len()).filter_map(|i| Some((*self.ranks.get(&(parts[i - 1].clone(), parts[i].clone()))?, i - 1))).min() {
            let next = parts.remove(at + 1);
            parts[at].push_str(&next);
        }
        parts.iter().map(|p| self.ids.get(p).copied().unwrap_or(43)).collect()
    }
}

/// Chia trước khi ghép: chữ số đứng riêng, khoảng trắng đi với chữ hoặc dấu câu theo sau.
fn words(text: &str) -> Vec<&str> {
    let kind = |c: char| if c.is_numeric() { 0 } else if c.is_whitespace() { 1 } else if c.is_alphabetic() { 2 } else { 3 };
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let end_of = |i: usize| chars.get(i).map_or(text.len(), |c| c.0);
    let mut words = Vec::new();
    let mut at = 0;
    while at < chars.len() {
        let start = at;
        let here = kind(chars[at].1);
        let next = chars.get(at + 1).map(|c| kind(c.1));
        if here == 2 || ((here == 1 || here == 3) && next == Some(2)) {
            at += 1;
            while at < chars.len() && kind(chars[at].1) == 2 {
                at += 1;
            }
        } else if here == 0 {
            at += 1;
        } else if here == 3 || (chars[at].1 == ' ' && next == Some(3)) {
            at += 1;
            while at < chars.len() && kind(chars[at].1) == 3 {
                at += 1;
            }
        } else {
            while at < chars.len() && kind(chars[at].1) == 1 {
                at += 1;
            }
            // Khoảng trắng cuối cùng thuộc về từ theo sau.
            if at - start > 1 && at < chars.len() {
                at -= 1;
            }
        }
        words.push(&text[end_of(start)..end_of(at)]);
    }
    words
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_answers_have_a_limit() {
        assert_eq!((syllables("kwˈaːɜ"), syllables("kəmpjˈuːɾɚ"), syllables("ɹˈeɪdɪˌoʊ")), (1, 3, 3));
        assert_eq!(most_frames("vˈəŋ."), 13);
        assert_eq!(most_frames(&"a b c ".repeat(100)), LONGEST);
        let beep = |on: usize, off: usize| (0..on * 480).map(|i| (i as f32 * 0.1).sin()).chain(std::iter::repeat_n(0.0, off * 480)).collect::<Vec<f32>>();
        assert_eq!(bursts(&[beep(20, 10), beep(20, 3), beep(20, 0)].concat()), 2);
    }

    #[test]
    fn words_split_like_the_tokenizer() {
        assert_eq!(words("sˈin tʃˈaːw, ba2 1 ?"), ["sˈin", " tʃˈaːw", ",", " ba", "2", " ", "1", " ?"]);
    }

    #[test]
    fn picks_among_the_best() {
        let mut scores = vec![0.0; CODES];
        (scores[7], scores[9]) = (20.0, 20.0);
        let mut random = Random::new("x", 0);
        let picked: Vec<usize> = (0..50).map(|_| pick(&scores, &mut random)).collect();
        assert!(picked.iter().all(|p| [7, 9].contains(p)) && picked.contains(&7) && picked.contains(&9));
    }
}
