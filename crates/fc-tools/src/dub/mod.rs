//! Dịch phụ đề và lồng tiếng: nghe, nhận ra người nói, dịch, đọc bằng giọng AI rồi ghép lại với nhạc và hình.
//!
//! Mọi bước chạy trên máy này. Giữa chừng có thể dừng để người dùng duyệt lời thoại; xem `Project`.

mod cues;
pub mod languages;
pub mod mix;
pub mod project;
mod sound;
mod speakers;
pub mod speech;
mod timbre;
mod translator;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use fc_capture::tr;
use fc_cut::Media;
use fc_engine::platform::KeepAwake;
use fc_model::paths::extension_of;
use serde::{Deserialize, Serialize};

use crate::captions;
use crate::listen::{self, LANGUAGES};
use crate::narrate::voices::{self, Language};
use crate::neural::Model;
use crate::output::{self, Draft, beside};
use crate::{Control, Field, Input, Report, Values, components, vocals};

pub use project::{Work, unfinished};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Line {
    pub start: f64,
    pub end: f64,
    pub text: String,
    pub translated: String,
    /// Số thứ tự trong `Project::people`.
    pub person: usize,
    /// Phần của câu mà chỉ một mình người ấy nói, từ 0 tới 1.
    pub alone: f32,
    /// Độ to của câu gốc.
    pub loud: f32,
    /// Người dùng đã sửa bản dịch, nên dịch lại cả file thì chừa câu này ra.
    pub edited: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Person {
    pub name: String,
    pub woman: bool,
    pub voice: String,
    /// Giọng AI bắt chước người nói gốc.
    pub own: bool,
    /// Cách người này xưng và gọi người khác, ví dụ "anh" và "em".
    pub me: String,
    pub you: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Project {
    pub file: PathBuf,
    pub duration: f64,
    pub target: String,
    pub values: BTreeMap<String, String>,
    pub people: Vec<Person>,
    pub lines: Vec<Line>,
    /// Dặn thêm cho mô hình dịch: bối cảnh, tên riêng.
    pub notes: String,
}

impl Project {
    fn options(&self) -> Values {
        Values(self.values.clone())
    }

    /// Các giọng đọc được thứ tiếng đích.
    pub fn voices(&self) -> Option<&'static Language> {
        Language::find(&self.target)
    }

    /// Thuyết minh: đọc đè lên tiếng gốc thay vì thay lời gốc.
    pub fn is_over(&self) -> bool {
        self.options().is("way", "over")
    }

    /// Chỉ mô hình tiếng Việt bắt chước được giọng, và chỉ khi lời đã tách khỏi nhạc.
    pub fn can_copy_voices(&self) -> bool {
        self.target == voices::VIETNAMESE && !self.is_over()
    }

    /// Người này đã nói đủ nhiều để bắt chước.
    pub fn is_heard_enough(&self, person: usize) -> bool {
        !timbre::ranges(&self.lines, person).is_empty()
    }

    /// Đoán câu này có đọc kịp không, khi chưa đọc thử.
    pub fn estimate(&self, line: &Line) -> f64 {
        // Số chữ đọc được trong một giây; tiếng Việt đo từ các câu VieNeu-TTS đã đọc.
        let speed = match self.target.split('-').next().unwrap_or_default() {
            "vi" => 22.0,
            "zh" => 4.6,
            "hi" | "id" => 13.0,
            "ja" => 5.0,
            "ko" => 6.3,
            _ => 15.0,
        };
        line.translated.chars().filter(|c| !c.is_whitespace() || self.target != "zh").count() as f64 / speed + 0.2
    }
}

pub fn is_subtitles(file: &Path) -> bool {
    ["srt", "vtt"].contains(&extension_of(file).as_str())
}

pub fn fields(tool: &str, files: &[PathBuf]) -> Vec<Field> {
    let dubbing = tool == "dub";
    let given = files.first().is_some_and(|f| is_subtitles(f));
    let mut fields = Vec::new();
    if !given {
        let mut source = captions::fields(files);
        source.retain_mut(|field| match field.key {
            "source" => {
                field.label = tr("What is said", "Lời gốc");
                if let Input::Choice(options) = &mut field.input {
                    options[0].1 = tr("Listen to the file and write it down", "Nghe trong file rồi tự chép").into();
                    options[1].1 = tr("The subtitle file with the same name next to it", "File phụ đề cùng tên nằm bên cạnh").into();
                }
                true
            }
            "file" => {
                (field.label, field.input) = (tr("Subtitle file (SRT, VTT)", "File phụ đề (SRT, VTT)"), Input::File(&["srt", "vtt"]));
                true
            }
            "language" | "engine" | "words" => true,
            _ => false,
        });
        if !files.first().is_some_and(|f| neighbour(f).is_some()) {
            source[0].default = "speech".into();
        }
        fields.extend(source);
    }
    if dubbing {
        let choices = Language::choices();
        let options: Vec<(&str, &str)> = choices.iter().map(|(id, name)| (*id, name.as_str())).collect();
        let usual = Language::of_book(languages::usual()).map_or(options[0].0, |l| l.id);
        fields.push(Field::choice("to", tr("Dub into", "Lồng tiếng sang"), &options, usual));
        fields.push(Field::switch("ready", tr("The subtitle file is already in this language", "File phụ đề đã là tiếng này, không cần dịch"), false).when("source", &["beside", "file"]).transient());
        fields.push(Field::choice(
            "way",
            tr("How", "Cách làm"),
            &[
                ("replace", tr("Dub: replace the voices, keep the music and effects", "Lồng tiếng: thay lời gốc, giữ nhạc và tiếng động")),
                ("over", tr("Voice-over: read on top of the quieter original sound", "Thuyết minh: đọc đè lên, tiếng gốc nhỏ lại")),
            ],
            "replace",
        ));
        fields.push(Field::switch("people", tr("Tell the speakers apart and give each one a voice (up to 8)", "Phân biệt từng người nói, mỗi người một giọng (tối đa 8 người)"), true));
        fields.push(Field::switch("subtitles", tr("Also write the translated subtitles (SRT)", "Ghi thêm file phụ đề đã dịch (SRT)"), false));
    } else {
        let options: Vec<(&str, String)> = languages::listed().iter().map(|t| (t.code, t.label())).collect();
        let options: Vec<(&str, &str)> = options.iter().map(|(code, label)| (*code, label.as_str())).collect();
        fields.push(Field::choice("to", tr("Translate into", "Dịch sang"), &options, languages::usual()));
        if !given {
            fields.push(Field::switch("people", tr("Tell the speakers apart, for better forms of address", "Phân biệt người nói, để xưng hô đúng hơn"), false).when("source", &["speech"]));
        }
        fields.push(Field::choice("format", tr("Format", "Định dạng"), &[("srt", "SRT"), ("vtt", "VTT")], "srt"));
        let longest = Field::number("line", tr("Longest subtitle (0 = whole sentences)", "Phụ đề dài nhất (0 = cả câu)"), (0.0, 200.0, 1.0), tr("characters", "ký tự"), 70.0);
        if !given {
            fields.push(longest.when("source", &["speech"]));
        }
        fields.push(Field::switch("both", tr("Show the original above the translation", "Song ngữ: lời gốc ở trên, bản dịch ở dưới"), false));
        if !given {
            fields.push(Field::switch("burn", tr("Also make a video with the subtitles in the picture", "Làm thêm video có sẵn phụ đề trên hình"), false));
        }
    }
    fields.push(Field::choice(
        "quality",
        tr("Translation model", "Mô hình dịch"),
        &[
            ("small", tr("Small: fast on most computers, 1.3 GB", "Nhỏ: nhanh trên hầu hết các máy, 1,3 GB")),
            ("large", tr("Large: more natural, 4.8 GB, needs a graphics card with 8 GB", "Lớn: tự nhiên hơn, 4,8 GB, cần card đồ hoạ 8 GB")),
        ],
        "small",
    ));
    fields.push(Field::new("notes", tr("What the translator should know (optional)", "Điều người dịch nên biết (không bắt buộc)"), Input::Lines, "").transient());
    fields
}

fn neighbour(file: &Path) -> Option<PathBuf> {
    ["srt", "vtt"].iter().map(|e| file.with_extension(e)).find(|p| p.is_file())
}

fn needs_translation(tool: &str, values: &Values) -> bool {
    let same = values.is("source", "speech") && languages::find(values.text("to")).is_some_and(|t| t.code == values.text("language"));
    tool != "dub" || !(values.on("ready") && !values.is("source", "speech") || same)
}

/// Các thành phần cần cho cách làm đã chọn.
pub fn components(tool: &str, values: &Values) -> Vec<&'static str> {
    let mut needed = Vec::new();
    if values.is("source", "speech") {
        needed.push(listen::component(values));
    }
    if values.on("people") && (tool == "dub" || values.is("source", "speech")) {
        needed.push("speakers");
    }
    if needs_translation(tool, values) {
        needed.push(translator::component(values.is("quality", "large")));
    }
    if tool == "dub" {
        if values.is("way", "replace") {
            needed.push("vocals");
        }
        needed.extend(Language::find(values.text("to")).map(Language::component));
    }
    needed
}

pub fn run(tool: &str, files: &[PathBuf], values: &Values, control: &Control) -> Result<Report> {
    let _awake = KeepAwake::new(false);
    let mut results = Vec::new();
    for (index, file) in files.iter().enumerate() {
        control.check()?;
        let share = (index as f64 / files.len() as f64, (index + 1) as f64 / files.len() as f64);
        let middle = share.0 + (share.1 - share.0) * if tool == "dub" { 0.6 } else { 0.97 };
        let result = Work::open(tool, file).and_then(|work| {
            let project = analyze(tool, file, values, &work, (share.0, middle), control)?;
            export(tool, &project, &work, (middle, share.1), control)
        });
        control.check()?;
        results.push(result);
        control.set_progress(share.1);
    }
    Ok(Report::collect(files, results))
}

/// Từ file tới lời thoại đã dịch, sẵn sàng để duyệt.
pub fn analyze(tool: &str, file: &Path, values: &Values, work: &Work, share: (f64, f64), control: &Control) -> Result<Project> {
    let dubbing = tool == "dub";
    // Thiếu thành phần nào thì báo ngay, không để làm nửa chừng mới biết.
    components(tool, values).into_iter().try_for_each(|c| components::require(c).map(drop))?;
    let target = languages::find(values.text("to")).context("unknown language")?;
    let mut project = Project { file: file.to_owned(), target: values.text("to").to_owned(), values: values.0.clone(), notes: values.text("notes").trim().to_owned(), ..Project::default() };
    if is_subtitles(file) {
        project.lines = read_subtitles(file)?;
        project.people = vec![Person::default()];
        name_people(&mut project);
        project.values.insert("source".into(), "itself".into());
    } else {
        gather(&mut project, dubbing, values, work, (share.0, share.0 + (share.1 - share.0) * 0.75), control)?;
    }
    ensure!(!project.lines.is_empty(), tr("no speech was heard", "không nghe thấy tiếng nói"));
    if let Some(language) = Language::find(&project.target).filter(|_| dubbing) {
        assign(&mut project.people, language);
    }
    work.save(&project)?;
    if needs_translation(tool, values) {
        let all: Vec<usize> = (0..project.lines.len()).collect();
        let translated = translate(&project, target, &all, &mut |_, _| {}, (control.progress().into(), share.1), control)?;
        project.lines.iter_mut().zip(translated).for_each(|(line, text)| line.translated = text.unwrap_or_default());
    } else {
        project.lines.iter_mut().for_each(|l| l.translated.clone_from(&l.text));
    }
    work.save(&project)?;
    control.set_progress(share.1);
    Ok(project)
}

fn read_subtitles(file: &Path) -> Result<Vec<Line>> {
    let lines = captions::parse(&crate::text::read(file).with_context(|| file.display().to_string())?);
    ensure!(!lines.is_empty(), "{}: {}", output::name(file), tr("no subtitles in this file", "không có phụ đề nào trong file này"));
    Ok(lines.into_iter().map(|l| Line { start: l.start, end: l.end, text: l.text.split_whitespace().collect::<Vec<_>>().join(" "), ..Line::default() }).collect())
}

/// Nghe file: tách lời, nhận ra người nói, chép lời.
fn gather(project: &mut Project, dubbing: bool, values: &Values, work: &Work, share: (f64, f64), control: &Control) -> Result<()> {
    let media = Media::open(&project.file)?;
    if media.audio().next().is_none() {
        bail!(tr("There is no sound in this file.", "File này không có tiếng."));
    }
    project.duration = media.duration;
    let at = |part: f64| share.0 + (share.1 - share.0) * part;
    let separated = dubbing && values.is("way", "replace");
    let mut heard = at(0.0);
    if separated {
        heard = at(0.6);
        // Lần trước đã tách rồi thì dùng lại.
        if !work.voices().is_file() || !work.music().is_file() {
            let (voices, music) = (work.folder.join("voices.part.flac"), work.folder.join("music.part.flac"));
            vocals::write(&media, &mut Model::open("vocals")?, &[(true, &voices), (false, &music)], &["-c:a", "flac", "-sample_fmt", "s16"], (at(0.0), heard), control)?;
            std::fs::rename(voices, work.voices())?;
            std::fs::rename(music, work.music())?;
        }
    }
    let source = if separated { work.voices() } else { project.file.clone() };
    let step = |part: f64| heard + (at(1.0) - heard) * part;
    let several = values.on("people") && (dubbing || values.is("source", "speech"));
    let mut sound = if dubbing || several { Some(sound::Pcm::decode(&source, 16_000, media.duration, (step(0.0), step(0.1)), control)?) } else { None };
    let turns = match &mut sound {
        Some(sound) if several => speakers::listen(sound, (step(0.1), step(0.35)), control)?,
        _ => speakers::Turns::default(),
    };

    project.lines = match values.text("source") {
        "beside" => read_subtitles(&neighbour(&project.file).context(tr("There is no subtitle file with the same name next to this file.", "Không có file phụ đề cùng tên nằm cạnh file này."))?)?,
        "file" => read_subtitles(&values.path("file").context(tr("Choose the subtitle file first.", "Hãy chọn file phụ đề trước."))?)?,
        _ => {
            let who = |start: f64, end: f64| turns.who(start, end);
            let who: Option<listen::Who> = if several { Some(&who) } else { None };
            // Luôn chép cả câu: dịch từng mẩu câu thì sai nghĩa.
            let mut values = values.clone();
            values.0.insert("line".into(), "0".into());
            let lines = listen::hear(&source, false, who, &values, (step(0.35), step(1.0)), control)?;
            lines.into_iter().map(|l| Line { start: l.start, end: l.end, text: l.text, ..Line::default() }).collect()
        }
    };
    fit(&mut project.lines, project.duration);

    if several {
        settle(&mut project.lines, |start, end| turns.who(start, end));
        // Người nào không nói câu nào thì bỏ; đánh số lại theo thứ tự xuất hiện.
        let mut order: Vec<usize> = Vec::new();
        for line in &mut project.lines {
            line.alone = turns.alone(line.person, line.start, line.end);
            let place = order.iter().position(|p| *p == line.person).unwrap_or_else(|| {
                order.push(line.person);
                order.len() - 1
            });
            line.person = place;
        }
        project.people = vec![Person::default(); order.len()];
    } else {
        project.people = vec![Person::default()];
        project.lines.iter_mut().for_each(|l| l.alone = 1.0);
    }
    if let Some(sound) = &mut sound {
        for line in &mut project.lines {
            line.loud = sound::loudness(&sound.seconds(line.start, line.end)?, sound.rate);
        }
        for index in 0..project.people.len() {
            project.people[index].woman = is_woman(&project.lines, index, sound)?;
        }
    }
    name_people(project);
    Ok(())
}

/// Phụ đề lấy từ nơi khác có thể dài hơn file; giờ kết thúc viết sai hàng nghìn giờ thì đọc quãng tiếng ấy là hết bộ nhớ.
fn fit(lines: &mut Vec<Line>, duration: f64) {
    lines.retain_mut(|line| {
        (line.start, line.end) = (line.start.max(0.0), line.end.min(duration));
        line.start < duration && line.end > line.start
    });
}

/// Câu không rõ ai nói thì cho là của người vừa nói trước đó.
fn settle(lines: &mut [Line], who: impl Fn(f64, f64) -> Option<usize>) {
    let owners: Vec<Option<usize>> = lines.iter().map(|l| who(l.start, l.end)).collect();
    let mut last = owners.iter().flatten().next().copied().unwrap_or(0);
    for (line, owner) in lines.iter_mut().zip(owners) {
        last = owner.unwrap_or(last);
        line.person = last;
    }
}

/// Đoán theo cao độ của vài câu rõ nhất.
fn is_woman(lines: &[Line], person: usize, sound: &mut sound::Pcm) -> Result<bool> {
    let mut own: Vec<&Line> = lines.iter().filter(|l| l.person == person).collect();
    own.sort_by(|a, b| (f64::from(b.alone) * (b.end - b.start).min(5.0)).total_cmp(&(f64::from(a.alone) * (a.end - a.start).min(5.0))));
    let mut found = Vec::new();
    for line in own.iter().take(6) {
        found.extend(sound::pitch(&sound.seconds(line.start, line.end.min(line.start + 6.0))?, sound.rate));
    }
    found.sort_by(f32::total_cmp);
    Ok(found.get(found.len() / 2).is_some_and(|hertz| *hertz > 165.0))
}

fn name_people(project: &mut Project) {
    for (index, person) in project.people.iter_mut().enumerate() {
        person.name = format!("{} {}", tr("Person", "Người"), index + 1);
    }
}

/// Mỗi người một giọng cùng giới, giọng nói tự nhiên trước.
pub fn assign(people: &mut [Person], language: &'static Language) {
    let mut used: BTreeMap<bool, usize> = BTreeMap::new();
    for person in people {
        let fitting = |woman: bool| {
            let mut own: Vec<_> = language.voices.iter().filter(|v| v.woman == woman).collect();
            own.sort_by_key(|v| !v.is_talk());
            own
        };
        let mut own = fitting(person.woman);
        if own.is_empty() {
            own = fitting(!person.woman);
        }
        let count = used.entry(person.woman).or_default();
        person.voice = own[*count % own.len()].id.to_owned();
        *count += 1;
    }
}

/// Dịch các dòng `wanted`; `write` được gọi ngay khi có từng dòng. Dòng không dịch thì trả về `None`.
pub fn translate(project: &Project, target: &languages::Target, wanted: &[usize], write: &mut dyn FnMut(usize, &str), share: (f64, f64), control: &Control) -> Result<Vec<Option<String>>> {
    let mut results: Vec<Option<String>> = vec![None; project.lines.len()];
    let mut translator = translator::Translator::open(project.options().is("quality", "large"), control)?;
    let mut keep = |index: usize, text: String| {
        write(index, &text);
        results[index] = Some(text);
    };
    let report = |done: f64| control.set_progress(share.0 + (share.1 - share.0) * done);
    translator.translate(&project.lines, &project.people, &project.notes, target, wanted, &mut keep, &report, control)?;
    Ok(results)
}

/// Ghi kết quả cạnh file gốc.
pub fn export(tool: &str, project: &Project, work: &Work, share: (f64, f64), control: &Control) -> Result<Report> {
    let _awake = KeepAwake::new(false);
    if tool == "dub" { export_sound(project, work, share, control) } else { export_subtitles(project, share, control) }
}

/// Phụ đề từ các dòng đã dịch.
fn captions_of(project: &Project, values: &Values) -> Vec<listen::Line> {
    let longest = if values.is("source", "speech") { values.number("line") as usize } else { 0 };
    let mut lines: Vec<listen::Line> = Vec::new();
    for line in &project.lines {
        let original = Some(line.text.as_str()).filter(|_| values.on("both"));
        lines.extend(cues::cues(&line.translated, original, (line.start, line.end), longest));
    }
    // Phụ đề có sẵn thì giữ đúng giờ của người làm ra nó.
    if values.is("source", "speech") {
        cues::linger(&mut lines);
    }
    lines
}

fn write_subtitles(project: &Project, lines: &[listen::Line], format: &str) -> Result<PathBuf> {
    let draft = Draft::new(beside(&project.file, &format!("_{}", project.target), format));
    cues::write(&draft.temporary, lines, format)?;
    draft.keep()
}

fn export_subtitles(project: &Project, share: (f64, f64), control: &Control) -> Result<Report> {
    let values = project.options();
    let lines = captions_of(project, &values);
    let format = if values.is("format", "vtt") { "vtt" } else { "srt" };
    let mut report = Report { files: vec![write_subtitles(project, &lines, format)?], text: listen::subtitle(&lines, format).0, ..Report::default() };
    if values.on("burn") && !is_subtitles(&project.file) {
        let media = Media::open(&project.file)?;
        if media.video().is_some() {
            report.files.push(captions::draw(&media, &lines, share, control)?);
        }
    }
    Ok(report)
}

fn export_sound(project: &Project, work: &Work, share: (f64, f64), control: &Control) -> Result<Report> {
    let values = project.options();
    let middle = share.0 + (share.1 - share.0) * 0.8;
    let all: Vec<usize> = (0..project.lines.len()).collect();
    let spoken = speech::speak(project, work, &all, (share.0, middle), control)?;
    let (path, places) = mix::write(project, work, &spoken, (middle, share.1), control)?;
    let mut report = Report { files: vec![path], ..Report::default() };
    if values.on("subtitles") {
        let mut subtitles = values.clone();
        subtitles.0.extend([("line".to_owned(), "70".to_owned()), ("source".to_owned(), "speech".to_owned())]);
        report.files.push(write_subtitles(project, &captions_of(project, &subtitles), "srt")?);
    }
    let hurried = places.iter().flatten().filter(|p| p.speed >= mix::NATURAL - 0.001).count();
    if hurried > 0 {
        report.notes.push(format!("{} {hurried}. {}", tr("Lines read very fast to keep up:", "Số câu phải đọc rất nhanh cho kịp hình:"), tr("Shorten them for a better result.", "Rút ngắn các câu này thì nghe hay hơn.")));
    }
    if project.people.len() > 1 {
        report.notes.push(format!("{} {}", tr("Speakers:", "Số người nói:"), project.people.len()));
    }
    Ok(report)
}

/// Tên thứ tiếng đang nói, để hiện trong cửa sổ.
pub fn spoken_name(code: &str) -> &str {
    LANGUAGES.iter().find(|(c, _)| *c == code).map_or(code, |(_, name)| *name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn everyone_gets_a_voice() {
        let person = |woman| Person { woman, ..Person::default() };
        let mut people = vec![person(true), person(false), person(false), person(true)];
        assign(&mut people, Language::find("vi").unwrap());
        assert_eq!(people.iter().map(|p| p.voice.as_str()).collect::<Vec<_>>(), ["Trúc Ly", "Hải Đăng", "Phạm Tuyên", "Ngọc Huyền"]);
        // Tiếng Pháp chỉ có một giọng nữ.
        assign(&mut people, Language::find("fr").unwrap());
        assert!(people.iter().all(|p| p.voice == "ff_siwis"));
    }

    #[test]
    fn only_the_needed_parts_are_asked_for() {
        let of = |tool: &str, changes: &[(&str, &str)]| {
            let fields = fields(tool, &[]);
            let mut values = Values::defaults(&fields);
            // Đặt thẳng: danh sách tiếng được đưa ra tuỳ máy đã tải giọng nào và giao diện tiếng gì.
            changes.iter().for_each(|(k, v)| drop(values.0.insert((*k).into(), (*v).into())));
            components(tool, &values)
        };
        assert_eq!(of("translate", &[("language", "en")]), ["tinyasr-en", "translate"]);
        assert_eq!(of("translate", &[("language", "en"), ("quality", "large"), ("people", "true")]), ["tinyasr-en", "speakers", "translate-large"]);
        assert_eq!(of("dub", &[("language", "en"), ("to", "vi")]), ["tinyasr-en", "speakers", "translate", "vocals", "vieneu"]);
        assert_eq!(of("dub", &[("source", "beside"), ("ready", "true"), ("to", "en-us"), ("way", "over"), ("people", "false")]), ["kokoro"]);
        assert_eq!(of("dub", &[("language", "vi"), ("to", "vi"), ("people", "false")]), ["tinyasr-vi", "vocals", "vieneu"]);
        let subtitles = fields("translate", &[PathBuf::from("a.srt")]);
        assert_eq!(components("translate", &Values::defaults(&subtitles)), ["translate"]);
        assert!(!subtitles.iter().any(|f| ["source", "language", "burn", "people"].contains(&f.key)));
    }

    #[test]
    fn lines_stay_inside_the_file() {
        let line = |start: f64, end: f64| Line { start, end, ..Line::default() };
        let mut lines = vec![line(1.0, 2.0), line(3.0, 9e12), line(20.0, 21.0), line(4.0, 4.0), line(-5.0, 1.0)];
        fit(&mut lines, 10.0);
        assert_eq!(lines, [line(1.0, 2.0), line(3.0, 10.0), line(0.0, 1.0)]);
    }

    #[test]
    fn unclear_lines_follow_the_last_speaker() {
        let mut lines: Vec<Line> = (0..4).map(|i| Line { start: f64::from(i), end: f64::from(i) + 1.0, ..Line::default() }).collect();
        settle(&mut lines, |start, _| if start == 1.0 { Some(3) } else if start == 3.0 { Some(0) } else { None });
        assert_eq!(lines.iter().map(|l| l.person).collect::<Vec<_>>(), [3, 3, 3, 0]);
    }
}
