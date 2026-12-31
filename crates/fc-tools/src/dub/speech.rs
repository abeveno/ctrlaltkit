//! Đọc các câu đã dịch, mỗi câu một file để sửa câu nào chỉ phải đọc lại câu ấy.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};

use anyhow::{Context, Result};
use fc_engine::platform::ComGuard;
use sha2::{Digest, Sha256};
use unicode_normalization::UnicodeNormalization;

use super::project::Work;
use super::sound::Pcm;
use super::{Project, timbre};
use crate::audiobook::{join, write_wav};
use crate::narrate::voices::{Language, Voice};
use crate::narrate::{Reader, Timbre};
use crate::neural::cores;
use crate::system::free_memory;
use crate::Control;

/// Đổi khi cách đọc thay đổi.
const VERSION: &str = "1";
const THREADS: usize = 2;

#[derive(Clone, Debug, PartialEq)]
pub struct Spoken {
    pub path: PathBuf,
    pub samples: usize,
    pub rate: u32,
}

impl Spoken {
    pub fn seconds(&self) -> f64 {
        self.samples as f64 / f64::from(self.rate)
    }

    pub fn sound(&self) -> Result<Vec<f32>> {
        let bytes = std::fs::read(&self.path)?;
        Ok(bytes.get(44..).unwrap_or_default().chunks_exact(2).map(|b| f32::from(i16::from_le_bytes([b[0], b[1]])) / 32768.0).collect())
    }
}

fn short(hash: Sha256) -> String {
    hash.finalize().iter().take(10).map(|b| format!("{b:02x}")).collect()
}

/// Giọng của một nhân vật: có sẵn, hoặc bắt chước người nói gốc.
struct Cast {
    voice: &'static Voice,
    timbre: Option<Timbre>,
    key: String,
}

pub fn voice_of(language: &'static Language, id: &str) -> &'static Voice {
    language.voices.iter().find(|v| v.id == id).unwrap_or(&language.voices[0])
}

fn casts(project: &Project, language: &'static Language, work: &Work, control: &Control) -> Result<Vec<Cast>> {
    let mut sounds: Option<(Pcm, Pcm)> = None;
    let mut casts = Vec::new();
    for (index, person) in project.people.iter().enumerate() {
        let voice = voice_of(language, &person.voice);
        let ranges = if person.own && project.can_copy_voices() { timbre::ranges(&project.lines, index) } else { Vec::new() };
        if ranges.is_empty() {
            casts.push(Cast { voice, timbre: None, key: voice.id.to_owned() });
            continue;
        }
        let mut hash = Sha256::new();
        hash.update(format!("{VERSION}{ranges:?}"));
        let key = short(hash);
        let kept = work.folder.join(format!("timbre-{key}.json"));
        let known = std::fs::read(&kept).ok().and_then(|bytes| serde_json::from_slice::<Timbre>(&bytes).ok());
        let timbre = match known {
            Some(timbre) => timbre,
            None => {
                let (low, high) = match &mut sounds {
                    Some(sounds) => sounds,
                    none => {
                        let open = |rate: u32| Pcm::decode(&work.voices(), rate, project.duration, (control.progress().into(), control.progress().into()), control);
                        none.insert((open(16_000)?, open(timbre::RATE)?))
                    }
                };
                let timbre = timbre::learn(low, high, &ranges)?;
                std::fs::write(&kept, serde_json::to_vec(&timbre)?)?;
                timbre
            }
        };
        casts.push(Cast { voice, timbre: Some(timbre), key });
    }
    Ok(casts)
}

fn key(cast: &Cast, text: &str) -> String {
    let mut hash = Sha256::new();
    hash.update(format!("{VERSION}\n{}\n{text}", cast.key));
    short(hash)
}

/// Những câu đã đọc sẵn trong thư mục: tên file ghi luôn số mẫu và tần số.
fn kept(folder: &Path) -> HashMap<String, Spoken> {
    let files = std::fs::read_dir(folder).into_iter().flatten().flatten().map(|e| e.path());
    files
        .filter_map(|path| {
            let name = path.file_name()?.to_str()?.strip_suffix(".wav")?.to_owned();
            let [key, samples, rate] = name.split('-').collect::<Vec<_>>()[..] else { return None };
            Some((key.to_owned(), Spoken { samples: samples.parse().ok()?, rate: rate.parse().ok()?, path: path.clone() }))
        })
        .collect()
}

fn say(reader: &mut dyn Reader, text: &str) -> Result<Vec<f32>> {
    let rate = reader.rate();
    let mut sound = Vec::new();
    let pieces = reader.pieces(&text.nfc().collect::<String>())?;
    for (index, piece) in pieces.iter().enumerate() {
        // Lời thoại phải kịp hình nên nghỉ ngắn hơn khi đọc sách.
        let pause = if index + 1 == pieces.len() { 0.0 } else { piece.gap.seconds() * 0.5 };
        join(&mut sound, &reader.say(&piece.sounds)?, pause, rate);
    }
    Ok(sound)
}

/// Đọc các câu trong `wanted`. Câu không có lời thì trả về `None`.
pub fn speak(project: &Project, work: &Work, wanted: &[usize], share: (f64, f64), control: &Control) -> Result<Vec<Option<Spoken>>> {
    let language = project.voices().context("unknown language")?;
    let casts = casts(project, language, work, control)?;
    let folder = work.folder.join("say");
    std::fs::create_dir_all(&folder)?;
    let ready = kept(&folder);
    let cast = |index: usize| project.lines[index].person.min(casts.len().saturating_sub(1));
    let keys: Vec<Option<String>> = wanted.iter().map(|i| Some(project.lines[*i].translated.trim()).filter(|t| t.chars().any(char::is_alphanumeric)).map(|t| key(&casts[cast(*i)], t))).collect();
    // Hai câu giống hệt nhau thì chỉ đọc một lần. Xếp theo người để đỡ phải đổi giọng.
    let mut missing: Vec<(usize, &String, &str)> = Vec::new();
    for (index, key) in wanted.iter().zip(&keys) {
        if let Some(key) = key.as_ref().filter(|k| !ready.contains_key(*k) && !missing.iter().any(|m| m.1 == *k)) {
            missing.push((cast(*index), key, project.lines[*index].translated.trim()));
        }
    }
    missing.sort_by_key(|m| m.0);
    read(&missing, &casts, &folder, share, control)?;
    control.set_progress(share.1);
    let ready = kept(&folder);
    Ok(keys.into_iter().map(|key| key.and_then(|k| ready.get(&k).cloned()).filter(|s| s.samples > 0)).collect())
}

fn read(missing: &[(usize, &String, &str)], casts: &[Cast], folder: &Path, share: (f64, f64), control: &Control) -> Result<()> {
    let total: usize = missing.iter().map(|m| m.2.len()).sum::<usize>().max(1);
    let done = AtomicUsize::new(0);
    let workers = (cores() / 2).min((free_memory() / 1_000_000_000) as usize).clamp(1, 3).min(missing.len());
    let (next, failed) = (AtomicUsize::new(0), AtomicBool::new(false));
    let error: Mutex<Option<anyhow::Error>> = Mutex::default();
    let work_through = || -> Result<()> {
        let _com = ComGuard::multithreaded();
        let mut open: Option<(usize, Box<dyn Reader>)> = None;
        loop {
            let Some((cast, key, text)) = missing.get(next.fetch_add(1, Ordering::Relaxed)) else { return Ok(()) };
            if control.is_canceled() || failed.load(Ordering::Relaxed) {
                return Ok(());
            }
            let wanted = &casts[*cast];
            let reader = match &mut open {
                Some((current, reader)) => {
                    if current != cast {
                        reader.change(wanted.voice.id, wanted.timbre.as_ref())?;
                        *current = *cast;
                    }
                    reader
                }
                none => {
                    let mut reader = wanted.voice.open(THREADS)?;
                    if wanted.timbre.is_some() {
                        reader.change(wanted.voice.id, wanted.timbre.as_ref())?;
                    }
                    &mut none.insert((*cast, reader)).1
                }
            };
            let sound = say(reader.as_mut(), text)?;
            let draft = folder.join(format!("{key}.part"));
            write_wav(&draft, &sound, reader.rate())?;
            std::fs::rename(&draft, folder.join(format!("{key}-{}-{}.wav", sound.len(), reader.rate())))?;
            let read = done.fetch_add(text.len(), Ordering::Relaxed) + text.len();
            control.set_progress(share.0 + (share.1 - share.0) * read as f64 / total as f64);
        }
    };
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| {
                if let Err(problem) = work_through() {
                    failed.store(true, Ordering::Relaxed);
                    error.lock().unwrap_or_else(PoisonError::into_inner).get_or_insert(problem);
                }
            });
        }
    });
    control.check()?;
    error.into_inner().unwrap_or_else(PoisonError::into_inner).map_or(Ok(()), Err)
}
