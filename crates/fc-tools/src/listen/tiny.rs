//! Chép lời bằng tinyasr: mỗi nhóm tiếng một mô hình chừng 40 MB, chạy ngay trong ứng dụng.

use std::fs::File;
use std::io::Read;
use std::path::Path;

use anyhow::{Context, Result, anyhow, bail};
use fc_capture::tr;
use fc_model::lang::{self, Language};
use tinyasr::{DEFAULT_BEAM, Models, SAMPLE_RATE, Transcription, Word, lid};

use super::{Line, Who};
use crate::components::{self, State};
use crate::{Control, Values};

/// Thành phần có mô hình của từng tiếng.
const MODELS: &[(&str, &[&str])] = &[
    ("tinyasr-vi", &["vi"]),
    ("tinyasr-en", &["en", "es", "it", "pt"]),
    ("tinyasr-zh", &["zh"]),
    ("tinyasr-ja", &["ja"]),
    ("tinyasr-ko", &["ko"]),
    ("tinyasr-id", &["id", "ms"]),
    ("tinyasr-fr", &["fr", "de"]),
    ("tinyasr-ru", &["ru", "uk"]),
    ("tinyasr-th", &["th"]),
];

fn model_of(language: &str) -> Option<&'static str> {
    MODELS.iter().find(|(_, languages)| languages.contains(&language)).map(|(id, _)| *id)
}

fn is_ready(id: &str) -> bool {
    components::find(id).is_some_and(|c| components::state(c) == State::Ready)
}

pub fn any_ready() -> bool {
    MODELS.iter().any(|(id, _)| is_ready(id))
}

/// Mô hình cần có. Tiếng tự nhận ra thì chưa biết là tiếng nào, nên chỉ cần có sẵn một mô hình bất kỳ.
pub fn component(language: &str) -> &'static str {
    let own = || model_of(super::spoken_here()).unwrap_or("tinyasr-en");
    match model_of(language) {
        Some(id) => id,
        None => MODELS.iter().map(|(id, _)| *id).find(|id| is_ready(id)).unwrap_or_else(own),
    }
}

#[allow(clippy::too_many_arguments)]
/// `sound` là tiếng 16 kHz một kênh, mỗi mẫu 16 bit, không có phần đầu.
pub fn listen(sound: &Path, duration: f64, threads: usize, subtitles: bool, who: Option<Who>, values: &Values, progress: impl Fn(f64), control: &Control) -> Result<Vec<Line>> {
    let chosen = values.text("language");
    let folder = components::require(component(chosen))?;
    let shared = components::require(components::HEARING)?;
    let voice = shared.join("voice.onnx");
    let mut pieces = Pieces(File::open(sound)?);

    let mut start = Vec::new();
    let (language, folder) = if chosen == "auto" {
        // Nghe phần đầu là đủ biết tiếng gì; đoạn nhạc và im lặng không tính.
        for _ in 0..12 {
            start.extend(pieces.next()?);
        }
        let mut ears = lid::Model::from_file(shared.join("language.bin")).map_err(|e| anyhow!("tinylid: {e}"))?;
        ears.set_vad(&std::fs::read(&voice)?).map_err(|e| anyhow!("tinylid: {e}"))?;
        ears.set_threads(threads);
        let all: Vec<&str> = MODELS.iter().flat_map(|(_, languages)| languages.iter().copied()).collect();
        let Some((language, _)) = ears.detect(&start, &all) else {
            // Phần đầu không có ai nói thì không đoán bừa.
            bail!(tr("Could not tell which language is spoken. Choose it yourself.", "Không nhận ra đang nói tiếng gì. Hãy tự chọn ngôn ngữ."));
        };
        let id = model_of(&language).context("unknown language")?;
        if !is_ready(id) {
            let name = components::find(id).map_or(id, |c| c.name());
            let text = tr("This sounds like another language ({language}). Download \"{name}\" in Settings > Components, or choose the language yourself.", "Nghe như một tiếng khác ({language}). Hãy tải \"{name}\" trong Cài đặt > Thành phần, hoặc tự chọn ngôn ngữ.");
            let spoken = super::LANGUAGES.iter().find(|(code, _)| *code == language).map_or(language.as_str(), |(_, name)| *name);
            bail!(text.replace("{language}", spoken).replace("{name}", name));
        }
        (language, components::require(id)?)
    } else {
        (chosen.to_owned(), folder)
    };
    let language = match language.as_str() {
        "zh" if lang::current() == Language::TraditionalChinese => "zh-Hant".to_owned(),
        "zh" => "zh-Hans".to_owned(),
        _ => language,
    };
    control.check()?;

    let mut models = Models::load_file(folder.join("model.tzf"), &voice).map_err(|e| anyhow!("tinyasr: {e}"))?;
    models.set_threads(threads);
    if !subtitles {
        models.set_para_file(Some(&shared.join("paragraphs.tpar"))).map_err(|e| anyhow!("tinypar: {e}"))?;
    }
    let mut listener = Transcription::new(&models, &language, DEFAULT_BEAM).map_err(|e| anyhow!("tinyasr: {e}"))?;
    let hints: Vec<&str> = values.text("words").split([',', ';', '\n']).map(str::trim).filter(|w| !w.is_empty()).collect();
    listener.set_context_phrases(&hints, 0.0);

    let mut words = Vec::new();
    let mut piece = start;
    loop {
        if piece.is_empty() {
            piece = pieces.next()?;
        }
        let ended = piece.is_empty();
        if ended {
            listener.finish();
        } else {
            listener.push(&piece);
            piece.clear();
        }
        while let Some(heard) = listener.next() {
            control.check()?;
            words.extend(heard);
            progress((listener.position() as f64 / duration.max(0.1)).min(0.99));
        }
        control.check()?;
        if ended {
            break;
        }
    }
    let longest = values.number("line") as usize;
    Ok(lines(&words, if subtitles { longest } else { 0 }, subtitles, &who.map(|w| turns(&words, w)).unwrap_or_default()))
}

/// Đọc dần từng 10 giây để file dài cũng không tốn bộ nhớ.
struct Pieces(File);

impl Pieces {
    /// Rỗng khi đã hết.
    fn next(&mut self) -> Result<Vec<f32>> {
        let mut bytes = Vec::new();
        Read::by_ref(&mut self.0).take(SAMPLE_RATE as u64 * 2 * 10).read_to_end(&mut bytes)?;
        Ok(bytes.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0).collect())
    }
}

/// Những từ mở đầu lượt nói của người khác, theo thứ tự.
fn turns(words: &[Word], who: Who) -> Vec<usize> {
    // Nhìn rộng ra hai bên một chút: giờ của từng từ chỉ gần đúng.
    let owners: Vec<Option<usize>> = words.iter().map(|w| who(w.start as f64 - 0.1, w.end as f64 + 0.1)).collect();
    let mut result = Vec::new();
    let mut speaking: Option<usize> = None;
    let mut index = 0;
    while index < words.len() {
        let owner = owners[index];
        let end = (index..words.len()).find(|i| owners[*i] != owner).unwrap_or(words.len());
        let long = words[end - 1].end - words[index].start >= 0.5;
        if owner.is_some() && owner != speaking && (long || speaking.is_none()) {
            if speaking.is_some() {
                result.push(place(words, index));
            }
            speaking = owner;
        }
        index = end;
    }
    result.dedup();
    result
}

/// Lượt nói thường đổi ở chỗ ngừng hay hết câu, nên lệch một từ thì dời về đó.
fn place(words: &[Word], index: usize) -> usize {
    let natural = |i: usize| {
        let (before, after) = (&words[i - 1], &words[i]);
        let mark = before.text.ends_with(['.', '?', '!', ',', '…', '。', '？', '！', '，', '、']);
        f64::from(after.start - before.end).max(0.0) + if mark { 0.3 } else { 0.0 } - 0.1 * i.abs_diff(index) as f64
    };
    (index.saturating_sub(1).max(1)..=(index + 1).min(words.len() - 1)).max_by(|a, b| natural(*a).total_cmp(&natural(*b))).unwrap_or(index)
}

/// Xếp các từ thành câu; câu dài hơn `longest` chữ (0 là không giới hạn) thì chia nhỏ cho đều.
fn lines(words: &[Word], longest: usize, linger: bool, turns: &[usize]) -> Vec<Line> {
    let mut result = Vec::new();
    let mut sentence: Vec<&Word> = Vec::new();
    let mut paragraph = false;
    let mut flush = |sentence: &mut Vec<&Word>, paragraph: &mut bool| {
        if !sentence.is_empty() {
            let from = result.len();
            split(sentence, longest, &mut result);
            result[from].paragraph = std::mem::take(paragraph);
            sentence.clear();
        }
    };
    for (index, word) in words.iter().enumerate() {
        if turns.contains(&index) {
            flush(&mut sentence, &mut paragraph);
        }
        // Chỗ xuống đoạn là một "từ" riêng, hoặc nằm đầu từ kế tiếp.
        if word.text.starts_with('\n') {
            flush(&mut sentence, &mut paragraph);
            paragraph |= word.text.starts_with("\n\n");
        }
        if word.text.trim().is_empty() {
            continue;
        }
        sentence.push(word);
        let ended = word.text.trim_end_matches(['"', '”', '’', '»', ')', '」', '』']).ends_with(['.', '?', '!', '…', '。', '？', '！', '।']);
        let paused = words.get(index + 1).is_some_and(|next| next.start - word.end > 1.5);
        if ended || paused {
            flush(&mut sentence, &mut paragraph);
        }
    }
    flush(&mut sentence, &mut paragraph);
    if linger {
        // Từ cuối vừa dứt mà chữ tắt ngay thì đọc không kịp.
        for index in 0..result.len() {
            let next = result.get(index + 1).map_or(f64::MAX, |l: &Line| l.start);
            let line = &mut result[index];
            line.end = (line.end + 0.6).min(next).max(line.end.min(next));
        }
    }
    result
}

fn text_of(words: &[&Word]) -> String {
    let mut text = String::new();
    for word in words {
        if !word.join && !text.is_empty() {
            text.push(' ');
        }
        text.push_str(word.text.trim());
    }
    text
}

/// Chữ Trung, Nhật, Hàn rộng gấp đôi chữ Latinh nên tính là hai.
pub fn width(text: &str) -> usize {
    text.chars().map(|c| if super::is_unspaced(c) || matches!(c, '\u{ac00}'..='\u{d7a3}') { 2 } else { 1 }).sum()
}

/// Có được ngắt dòng giữa hai "từ" này không, và ngắt thì tự nhiên đến đâu.
fn cut(before: &Word, after: &Word) -> Option<f64> {
    if before.text.ends_with(['，', '、', '；', '：']) {
        return Some(0.4);
    }
    if before.text.ends_with([',', ';', ':']) {
        return Some(0.2);
    }
    if !after.join {
        return Some(0.0);
    }
    // Viết liền: chỉ tiếng Trung, tiếng Nhật mới ngắt được ở giữa; tiếng Hàn phải chờ dấu cách.
    let (last, first) = (before.text.chars().next_back()?, after.text.chars().next()?);
    if !super::is_unspaced(last) || !super::is_unspaced(first) || "ぁぃぅぇぉっゃゅょァィゥェォッャュョーん々".contains(first) {
        return None;
    }
    // Tiếng Nhật: hết phần hiragana thường là hết một cụm từ.
    let hiragana = |c: char| matches!(c, '\u{3041}'..='\u{309f}');
    Some(if hiragana(last) && !hiragana(first) { 0.3 } else { 0.0 })
}

/// Chia ở gần các mốc đều nhau, ưu tiên sau dấu phẩy và chỗ ngừng.
fn split(words: &[&Word], longest: usize, result: &mut Vec<Line>) {
    let text = text_of(words);
    let length = width(&text);
    let (Some(first), Some(last)) = (words.first(), words.last()) else { return };
    if longest == 0 || length <= longest || words.len() < 2 {
        result.push(Line { start: first.start as f64, end: last.end as f64, text, paragraph: false });
        return;
    }
    let parts = length.div_ceil(longest);
    let target = (length * (parts / 2) / parts) as f64;
    let mut best = (f64::MAX, 0);
    let mut place = 0;
    for index in 1..words.len() {
        place += width(words[index - 1].text.trim()) + usize::from(index > 1 && !words[index - 1].join);
        let Some(natural) = cut(words[index - 1], words[index]) else { continue };
        let paused = words[index].start - words[index - 1].end > 0.25;
        let gain = longest as f64 * (natural + if paused { 0.12 } else { 0.0 });
        let cost = (place as f64 - target).abs() - gain;
        if cost < best.0 {
            best = (cost, index);
        }
    }
    if best.1 == 0 {
        result.push(Line { start: first.start as f64, end: last.end as f64, text, paragraph: false });
        return;
    }
    split(&words[..best.1], longest, result);
    split(&words[best.1..], longest, result);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(text: &str) -> Vec<Word> {
        text.split(' ').enumerate().map(|(i, t)| Word { text: t.into(), start: i as f32, end: i as f32 + 0.9, join: false }).collect()
    }

    #[test]
    fn every_language_has_a_model() {
        for (id, _) in MODELS {
            assert!(components::find(id).is_some(), "{id}");
        }
        for (language, _) in super::super::LANGUAGES {
            assert!(*language == "auto" || model_of(language).is_some(), "{language}");
        }
        assert_eq!(component("pt"), "tinyasr-en");
    }

    #[test]
    fn words_become_sentences() {
        let mut heard = words("Xin chào. Hôm nay \n\n trời đẹp quá!");
        heard[2].text = "Hôm".into();
        let found = lines(&heard, 0, false, &[]);
        assert_eq!(found.iter().map(|l| (l.text.as_str(), l.paragraph)).collect::<Vec<_>>(), [("Xin chào.", false), ("Hôm nay", false), ("trời đẹp quá!", true)]);
        assert_eq!((found[0].start, found[2].start), (0.0, 5.0));
        // Chữ còn ở lại một chút nhưng không đè lên câu sau.
        let shown = lines(&heard, 0, true, &[]);
        assert!(shown[0].end <= shown[1].start && shown[2].end > found[2].end);
        assert!(lines(&[], 0, true, &[]).is_empty());
    }

    #[test]
    fn people_do_not_share_a_sentence() {
        let heard = words("Anh thấy sao, An, chừng mười phút nữa. Tốt quá.");
        let at = |index: f64| if index < 3.6 { Some(0) } else { Some(4) };
        let found = lines(&heard, 0, false, &turns(&heard, &|start, end| at((start + end) / 2.0)));
        assert_eq!(found.iter().map(|l| l.text.as_str()).collect::<Vec<_>>(), ["Anh thấy sao, An,", "chừng mười phút nữa.", "Tốt quá."]);
        // Một từ nhận nhầm người thì bỏ qua.
        let short = |start: f64, _: f64| Some(usize::from((1.8..2.2).contains(&start)));
        let mut quick = heard.clone();
        quick.iter_mut().for_each(|w| w.end = w.start + 0.3);
        assert!(turns(&quick, &short).is_empty() && turns(&heard, &|_, _| None).is_empty());
    }

    #[test]
    fn long_sentences_are_split_evenly() {
        let text = "Hôm nay chúng ta cùng xem ba chiếc tủ lạnh mới, loại nào cũng rất tiết kiệm điện và chạy êm.";
        let found = lines(&words(text), 40, false, &[]);
        assert!(found.iter().all(|l| (15..=40).contains(&l.text.chars().count())), "{found:?}");
        assert_eq!(found.iter().map(|l| l.text.as_str()).collect::<Vec<_>>().join(" "), text);
        let halves = lines(&words(text), 60, false, &[]);
        assert!(halves.len() == 2 && halves[0].text.ends_with("mới,"), "{halves:?}");
        // Tiếng Trung viết liền; một từ dài quá mức thì đành để nguyên.
        let chinese: Vec<Word> = "今天天气很好。".chars().enumerate().map(|(i, c)| Word { text: c.into(), start: i as f32, end: i as f32 + 1.0, join: i > 0 }).collect();
        assert_eq!(lines(&chinese, 0, false, &[])[0].text, "今天天气很好。");
        let units = |text: &str| -> Vec<Word> {
            let mut join = false;
            text.chars().enumerate().filter_map(|(i, c)| { let word = (c != ' ').then(|| Word { text: c.into(), start: i as f32, end: i as f32 + 1.0, join }); join = c != ' '; word }).collect()
        };
        // Chữ rộng tính là hai; tiếng Nhật ngắt sau trợ từ, tiếng Hàn chỉ ngắt ở dấu cách.
        let japanese = lines(&units("私は妹やその友人とはぐれてしまった"), 24, false, &[]);
        assert_eq!(japanese.iter().map(|l| l.text.as_str()).collect::<Vec<_>>(), ["私は妹やその", "友人とはぐれてしまった"]);
        let korean = lines(&units("과학적데이터가 거대한규모의 탄소경제는"), 20, false, &[]);
        assert_eq!(korean.iter().map(|l| l.text.as_str()).collect::<Vec<_>>(), ["과학적데이터가", "거대한규모의", "탄소경제는"]);
        assert_eq!(lines(&words("Donaudampfschifffahrt"), 5, false, &[]).len(), 1);
    }
}
