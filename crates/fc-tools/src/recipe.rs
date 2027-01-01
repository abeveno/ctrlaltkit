//! Chạy quy trình: đưa từng file qua các bước trong một thư mục tạm, chỉ để lại kết quả cuối cạnh file gốc.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use fc_capture::tr;
use fc_engine::platform::KeepAwake;
use fc_model::Recipe;
use fc_model::paths::extension_of;
use fc_model::recipe::Step;
use fc_model::tools::{Selection, Tool};

use crate::components::{self, Component};
use crate::output::{self, clean_name, stem, unused};
use crate::{Control, Field, Input, Report, Values};

/// Ảnh thì làm mỗi lượt vài chục file để tận dụng nhiều nhân và chỉ nạp mô hình AI một lần.
/// File khác làm từng file một, để kết quả ra dần và bản trung gian không chiếm nhiều ổ đĩa.
const PICTURES_AT_ONCE: usize = 24;

/// Các ô nhập của một bước. Bỏ những ô chỉ có nghĩa khi làm một file đang nhìn thấy.
pub fn step_fields(tool: &str) -> Result<Vec<Field>> {
    let mut fields = crate::fields(tool, &[])?;
    fields.retain(|f| !matches!((tool, f.key), ("strip-metadata", "target") | ("audiobook", "sample")));
    Ok(fields)
}

/// Lựa chọn của một bước, chỗ nào không ghi thì theo mặc định.
fn step_values(step: &Step, fields: &[Field]) -> Result<Values> {
    let mut values = Values::defaults(fields);
    for (key, value) in &step.options {
        // Bản khác của ứng dụng có thể đã có thêm hoặc bỏ bớt ô.
        if fields.iter().any(|f| f.key == key) {
            values.set(fields, key, value)?;
        }
    }
    Ok(values)
}

struct Ready {
    tool: &'static Tool,
    fields: Vec<Field>,
    values: Values,
}

fn prepare(recipe: &Recipe) -> Result<Vec<Ready>> {
    if recipe.steps.is_empty() {
        bail!(tr("This recipe has no steps yet.", "Quy trình này chưa có bước nào."));
    }
    let broken = recipe.broken_step();
    let steps = recipe.steps.iter().enumerate().map(|(index, step)| {
        let tool = step.tool().with_context(|| format!("{} \"{}\"", tr("Unknown tool", "Không có công cụ"), step.tool))?;
        if broken == Some(index) {
            bail!("{}. {}: {}", index + 1, tool.title(), tr("this step cannot work with what the step before it makes", "bước này không dùng được kết quả của bước trước"));
        }
        let fields = step_fields(tool.id)?;
        let values = step_values(step, &fields).with_context(|| format!("{}. {}", index + 1, tool.title()))?;
        Ok(Ready { tool, fields, values })
    });
    steps.collect()
}

/// Các ô còn phải điền trước khi chạy được: file chưa chọn, hoặc đã chọn nhưng nay không còn.
/// Mã của mỗi ô là số thứ tự của bước rồi tới mã ô trong công cụ.
pub fn questions(recipe: &Recipe) -> Result<Vec<Field>> {
    let mut questions = Vec::new();
    for (index, step) in prepare(recipe)?.into_iter().enumerate() {
        for mut field in step.fields {
            if !matches!(field.input, Input::File(_)) || !field.is_visible(&step.values) || step.values.path(field.key).is_some_and(|p| p.is_file()) {
                continue;
            }
            field.default = step.values.text(field.key).to_owned();
            // Chỉ vài ô, một lần cho mỗi cửa sổ.
            field.key = format!("{index}.{}", field.key).leak();
            field.label = format!("{}: {}", step.tool.title(), field.label).leak();
            field.when = None;
            questions.push(field);
        }
    }
    Ok(questions)
}

/// Ghi câu trả lời vào quy trình.
pub fn answer(recipe: &mut Recipe, values: &Values) {
    for (key, value) in &values.0 {
        let Some((index, key)) = key.split_once('.') else { continue };
        if let Some(step) = index.parse().ok().and_then(|i: usize| recipe.steps.get_mut(i)) {
            step.options.insert(key.to_owned(), value.clone());
        }
    }
}

/// Thành phần còn phải tải.
pub fn missing_components(recipe: &Recipe) -> Vec<&'static Component> {
    let mut missing: Vec<&'static Component> = Vec::new();
    for step in &recipe.steps {
        let Some(values) = step_fields(&step.tool).ok().and_then(|f| step_values(step, &f).ok()) else { continue };
        missing.extend(components::missing_for(&step.tool, &values).into_iter().filter(|c| !missing.iter().any(|m| m.id == c.id)).collect::<Vec<_>>());
    }
    missing
}

/// Thư mục tạm cạnh file gốc: cùng ổ đĩa nên đặt kết quả vào chỗ thật là tức thì.
struct Folder(PathBuf);

impl Folder {
    fn beside(source: &Path) -> Result<Folder> {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let folder = output::parent(source).join(format!(".ctrlaltkit-{}-r{}", std::process::id(), COUNTER.fetch_add(1, Ordering::Relaxed)));
        std::fs::create_dir(&folder).with_context(|| format!("{} {}", tr("Cannot create", "Không tạo được"), folder.display()))?;
        Ok(Folder(folder))
    }

    fn step(&self, index: usize) -> Result<PathBuf> {
        let folder = self.0.join(index.to_string());
        std::fs::create_dir_all(&folder)?;
        Ok(folder)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Đưa file gốc vào thư mục tạm mà không chép dữ liệu; ổ đĩa không có liên kết cứng (exFAT, Google Drive) thì mới chép.
fn bring(source: &Path, target: &Path, control: &Control) -> Result<()> {
    if std::fs::hard_link(source, target).is_ok() {
        return Ok(());
    }
    let mut from = File::open(source).with_context(|| source.display().to_string())?;
    let mut to = File::create(target)?;
    let mut buffer = vec![0; 1 << 20];
    loop {
        control.check()?;
        match from.read(&mut buffer)? {
            0 => return Ok(()),
            count => to.write_all(&buffer[..count])?,
        }
    }
}

/// Một file đang đi qua các bước.
struct Item<'a> {
    source: &'a Path,
    folder: Folder,
    /// Kết quả tới bước này. Rỗng khi file đã hỏng ở bước nào đó.
    files: Vec<PathBuf>,
    /// Có bước nào đã thật sự làm ra file mới chưa.
    changed: bool,
}

impl<'a> Item<'a> {
    fn new(source: &'a Path, control: &Control) -> Result<Item<'a>> {
        let folder = Folder::beside(source)?;
        let file = folder.step(0)?.join(output::name(source));
        bring(source, &file, control)?;
        Ok(Item { source, folder, files: vec![file], changed: false })
    }

    /// Chuyển kết quả của một bước sang thư mục của bước sau, bỏ phần đuôi mà công cụ thêm vào tên.
    fn collect(&mut self, index: usize, report: &Report, last: bool) -> Result<()> {
        let next = self.folder.step(index + 1)?;
        let made: Vec<PathBuf> = report.files.iter().filter(|f| f.starts_with(&self.folder.0)).cloned().collect();
        let mut files = Vec::new();
        // Tên dài hơn được nhận trước: "a_b_x" là của "a_b", không phải của "a".
        let mut inputs = std::mem::take(&mut self.files);
        inputs.sort_by_key(|f| std::cmp::Reverse(stem(f).len()));
        let mut owners: Vec<Vec<PathBuf>> = vec![Vec::new(); inputs.len()];
        for file in made {
            let name = output::name(&file);
            let owner = inputs.iter().position(|i| name.starts_with(&stem(i))).unwrap_or(0);
            owners[owner].push(file);
        }
        for (input, made) in inputs.into_iter().zip(owners) {
            if made.is_empty() {
                // Không có kết quả mà cũng không báo lỗi: file vốn đã đúng yêu cầu, đi tiếp như cũ.
                if !report.failed.contains(&input) {
                    let target = unused(next.join(output::name(&input)));
                    std::fs::rename(&input, &target)?;
                    files.push(target);
                }
                continue;
            }
            self.changed = true;
            let only = made.len() == 1;
            for path in made {
                if path.is_dir() && !last {
                    // Công cụ ghi ra cả thư mục: bước sau làm từng file trong đó.
                    let mut inside: Vec<PathBuf> = std::fs::read_dir(&path)?.flatten().map(|e| e.path()).filter(|p| p.is_file()).collect();
                    inside.sort_by(|a, b| crate::system::natural_order(a, b));
                    for file in inside {
                        let target = unused(next.join(output::name(&file)));
                        std::fs::rename(&file, &target)?;
                        files.push(target);
                    }
                    continue;
                }
                let extension = path.extension().filter(|_| !path.is_dir()).map_or_else(String::new, |e| format!(".{}", e.to_string_lossy()));
                let name = if only { format!("{}{extension}", stem(&input)) } else { output::name(&path) };
                let target = unused(next.join(name));
                std::fs::rename(&path, &target)?;
                files.push(target);
            }
        }
        // Bản trung gian của video rất lớn.
        let _ = std::fs::remove_dir_all(self.folder.0.join(index.to_string()));
        self.files = files;
        Ok(())
    }

    /// Đặt kết quả cuối cạnh file gốc hoặc vào `into`, mang tên file gốc và tên quy trình.
    fn deliver(self, suffix: &str, into: Option<&Path>) -> Result<Vec<PathBuf>> {
        let base = stem(self.source);
        let several = self.files.len() > 1;
        let mut delivered = Vec::new();
        for file in &self.files {
            let extension = file.extension().filter(|_| !file.is_dir()).map_or_else(String::new, |e| format!(".{}", e.to_string_lossy()));
            let name = if file.is_dir() { output::name(file) } else { stem(file) };
            // "bài hát_lời" thành "bài hát_Karaoke_lời".
            let part = match name.strip_prefix(&base) {
                Some(part) if several => part.to_owned(),
                None if several => format!("_{name}"),
                _ => String::new(),
            };
            let target = unused(into.unwrap_or(&output::parent(self.source)).join(format!("{base}_{suffix}{part}{extension}")));
            // Thư mục kết quả có thể ở ổ đĩa khác.
            move_to(file, &target).with_context(|| format!("cannot write {}", target.display()))?;
            delivered.push(target);
        }
        Ok(delivered)
    }
}

/// Đổi tên; khác ổ đĩa thì chép sang rồi xoá bản cũ.
fn move_to(file: &Path, target: &Path) -> std::io::Result<()> {
    if std::fs::rename(file, target).is_ok() {
        return Ok(());
    }
    if file.is_dir() {
        std::fs::create_dir_all(target)?;
        for entry in std::fs::read_dir(file)? {
            let path = entry?.path();
            move_to(&path, &target.join(output::name(&path)))?;
        }
        return std::fs::remove_dir(file);
    }
    std::fs::copy(file, target).inspect_err(|_| _ = std::fs::remove_file(target))?;
    std::fs::remove_file(file)
}

/// `into`: thư mục đặt kết quả; không có thì đặt cạnh file gốc.
pub fn run(recipe: &Recipe, files: &[PathBuf], into: Option<&Path>, control: &Control) -> Result<Report> {
    let steps = prepare(recipe)?;
    if let Some(question) = questions(recipe)?.first() {
        bail!("{}: {}", question.label, tr("choose this file first", "hãy chọn file này trước"));
    }
    if let Some(component) = missing_components(recipe).first() {
        components::require(component.id)?;
    }
    let files = files.iter().map(std::path::absolute).collect::<std::io::Result<Vec<_>>>()?;
    let mut report = Report::default();
    let (usable, others): (Vec<_>, Vec<_>) = files.into_iter().partition(|f| f.is_file() && recipe.works_with(&extension_of(f)));
    for file in others {
        let reason = if file.exists() { tr("this recipe does not work with this kind of file", "quy trình này không dùng được với loại file này") } else { tr("not found", "không tìm thấy") };
        report.errors.push(format!("{}: {reason}", output::name(&file)));
        report.failed.push(file);
    }
    if let Some(into) = into {
        std::fs::create_dir_all(into).with_context(|| format!("{} {}", tr("Cannot create", "Không tạo được"), into.display()))?;
    }
    let _awake = KeepAwake::new(false);
    let suffix = clean_name(recipe.title());
    let at_once = if usable.iter().all(|f| steps[0].tool.results(&extension_of(f)).contains(&"jpg")) { PICTURES_AT_ONCE } else { 1 };
    let mut done = 0;
    for sources in usable.chunks(at_once) {
        let share = |step: usize| (done as f64 + sources.len() as f64 * step as f64 / steps.len() as f64) / usable.len() as f64;
        batch(&steps, (&suffix, into), sources, &share, control, &mut report)?;
        done += sources.len();
        control.set_progress(done as f64 / usable.len() as f64);
    }
    Ok(report)
}

/// Đưa một nhóm file qua mọi bước.
fn batch(steps: &[Ready], (suffix, into): (&str, Option<&Path>), sources: &[PathBuf], share: &dyn Fn(usize) -> f64, control: &Control, report: &mut Report) -> Result<()> {
    let mut items = Vec::new();
    let fail = |report: &mut Report, source: &Path, reason: String| {
        report.errors.push(format!("{}: {reason}", output::name(source)));
        report.failed.push(source.to_owned());
    };
    for source in sources {
        control.check()?;
        match Item::new(source, control) {
            Ok(item) => items.push(item),
            Err(error) => {
                control.check()?;
                fail(report, source, format!("{error:#}"));
            }
        }
    }
    // Tên bản trung gian trong ghi chú không còn khi xong việc, nên đổi về tên file gốc.
    let mut names: BTreeMap<String, String> = BTreeMap::new();
    let mut notes: Vec<String> = Vec::new();
    for (index, step) in steps.iter().enumerate() {
        let last = index + 1 == steps.len();
        let mut inputs = Vec::new();
        for item in &mut items {
            let source = item.source;
            item.files.retain(|file| {
                let fits = step.tool.accepts(&Selection::of(&[file]));
                if !fits {
                    fail(report, source, format!("{}: {} (.{})", step.tool.title(), tr("this step does not work with this kind of file", "bước này không dùng được với loại file này"), extension_of(file)));
                }
                fits
            });
            inputs.extend(item.files.iter().cloned());
        }
        if inputs.is_empty() {
            return Ok(());
        }
        let result = watched(control, (share(index), share(index + 1)), |inner| crate::run(step.tool.id, &inputs, &step.values, inner));
        control.check()?;
        // Lỗi chung của cả bước, như thiếu mô hình, thì file nào cũng sẽ hỏng như nhau.
        let result = result.with_context(|| format!("{}. {}", index + 1, step.tool.title()))?;
        for item in &mut items {
            names.extend(result.files.iter().filter(|f| f.starts_with(&item.folder.0)).map(|f| (output::name(f), output::name(item.source))));
            item.collect(index, &result, last)?;
        }
        report.errors.extend(result.errors.iter().map(|e| format!("{e} ({})", step.tool.title())));
        for item in items.iter().filter(|i| i.files.is_empty()) {
            if !report.failed.iter().any(|f| f == item.source) {
                report.failed.push(item.source.to_owned());
            }
        }
        items.retain(|i| !i.files.is_empty());
        notes.extend(result.notes);
        if last {
            report.text = [std::mem::take(&mut report.text), result.text].iter().filter(|t| !t.is_empty()).cloned().collect::<Vec<_>>().join("\n\n");
        }
    }
    for note in notes {
        let shown = names.iter().rev().find(|(name, _)| note.starts_with(name.as_str())).map_or(note.clone(), |(name, source)| note.replacen(name.as_str(), source, 1));
        if !report.notes.contains(&shown) {
            report.notes.push(shown);
        }
    }
    for item in items {
        let source = item.source;
        if !item.changed {
            // File vốn đã đúng yêu cầu. Thư mục kết quả riêng thì vẫn phải đủ file; chép hẳn vì bản trong thư mục tạm chung dữ liệu với file gốc.
            if let Some(into) = into {
                let extension = source.extension().map_or_else(String::new, |e| format!(".{}", e.to_string_lossy()));
                let target = unused(into.join(format!("{}_{suffix}{extension}", stem(source))));
                match std::fs::copy(source, &target) {
                    Ok(_) => report.files.push(target),
                    Err(error) => fail(report, source, error.to_string()),
                }
            }
            continue;
        }
        match item.deliver(suffix, into) {
            Ok(files) => report.files.extend(files),
            Err(error) => fail(report, source, format!("{error:#}")),
        }
    }
    Ok(())
}

/// Chạy một bước với bộ điều khiển riêng: tiến độ của nó chỉ là một phần `share` của cả quy trình, còn huỷ thì huỷ theo.
fn watched<T>(control: &Control, share: (f64, f64), work: impl FnOnce(&Control) -> T) -> T {
    let inner = Control::default();
    let done = AtomicBool::new(false);
    std::thread::scope(|scope| {
        let watcher = scope.spawn(|| {
            while !done.load(Ordering::Relaxed) {
                if control.is_canceled() {
                    inner.cancel();
                }
                control.set_progress(share.0 + (share.1 - share.0) * inner.progress() as f64);
                std::thread::park_timeout(Duration::from_millis(100));
            }
        });
        let result = work(&inner);
        done.store(true, Ordering::Relaxed);
        watcher.thread().unpark();
        result
    })
}

#[cfg(test)]
mod tests {
    use fc_cut::{Media, run as ffmpeg};
    use image::{Rgba, RgbaImage};

    use super::*;

    fn recipe(name: &str, steps: &[(&str, &[(&str, &str)])]) -> Recipe {
        Recipe { name: name.into(), steps: steps.iter().map(|(tool, options)| Step::new(tool, options)).collect() }
    }

    fn listing(folder: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(folder).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        names.sort();
        names
    }

    #[test]
    fn samples_can_be_prepared() {
        for sample in Recipe::samples() {
            let steps = prepare(&sample).unwrap();
            // Mọi lựa chọn ghi sẵn đều phải có thật trong công cụ.
            for (step, ready) in sample.steps.iter().zip(&steps) {
                assert!(step.options.keys().all(|k| ready.fields.iter().any(|f| f.key == k)), "{}", step.tool);
            }
        }
        for tool in Recipe::default().next_tools() {
            step_fields(tool.id).unwrap();
        }
        assert!(prepare(&Recipe::default()).is_err());
        assert!(prepare(&recipe("x", &[("crop-ratio", &[("ratio", "7")])])).is_err());
        assert!(prepare(&recipe("x", &[("crop-ratio", &[("bản khác", "7")])])).is_ok());
    }

    #[test]
    fn missing_files_are_asked_for() {
        let folder = tempfile::tempdir().unwrap();
        let logo = folder.path().join("logo.png");
        RgbaImage::from_pixel(8, 8, Rgba([255, 0, 0, 255])).save(&logo).unwrap();
        let mut recipe = recipe("x", &[("crop-ratio", &[]), ("add-logo", &[])]);
        let questions = questions(&recipe).unwrap();
        assert_eq!(questions.iter().map(|q| q.key).collect::<Vec<_>>(), ["1.logo"]);
        assert!(run(&recipe, std::slice::from_ref(&logo), None, &Control::default()).is_err());
        answer(&mut recipe, &Values([("1.logo".to_owned(), logo.display().to_string())].into()));
        assert!(super::questions(&recipe).unwrap().is_empty());
        assert_eq!(run(&recipe, &[logo], None, &Control::default()).unwrap().files.len(), 1);
    }

    #[test]
    fn pictures_go_through_every_step() {
        let folder = tempfile::tempdir().unwrap();
        let at = |name: &str| folder.path().join(name);
        let noise = |x: u32, y: u32| Rgba([(x * 37 ^ y * 91) as u8, (x * y) as u8, (x + y * 3) as u8, 255]);
        RgbaImage::from_fn(900, 600, noise).save(at("ảnh.png")).unwrap();
        RgbaImage::from_fn(600, 900, noise).save(at("ảnh_crop.png")).unwrap();
        std::fs::write(at("hỏng.png"), "không phải ảnh").unwrap();
        std::fs::write(at("a.txt"), "x").unwrap();
        // File chỉ đọc vẫn làm được và vẫn chỉ đọc.
        let mut permissions = std::fs::metadata(at("ảnh.png")).unwrap().permissions();
        permissions.set_readonly(true);
        std::fs::set_permissions(at("ảnh.png"), permissions.clone()).unwrap();
        let before = std::fs::read(at("ảnh.png")).unwrap();

        let recipe = recipe("Ảnh: vuông?", &[("crop-ratio", &[("width", "400")]), ("compress-image", &[("size", "30"), ("format", "webp")])]);
        let files = ["ảnh.png", "ảnh_crop.png", "hỏng.png", "a.txt", "không có.png"].map(at);
        let control = Control::default();
        let report = run(&recipe, &files, None, &control).unwrap();
        assert_eq!(report.files, [at("ảnh_Ảnh_ vuông_.webp"), at("ảnh_crop_Ảnh_ vuông_.webp")], "{:?}", report.errors);
        assert_eq!((report.errors.len(), report.failed.len()), (3, 3), "{:?}", report.errors);
        assert!(report.errors.iter().any(|e| e.starts_with("hỏng.png: ")));
        assert!(report.notes.iter().all(|n| n.starts_with("ảnh.png: ") || n.starts_with("ảnh_crop.png: ")), "{:?}", report.notes);
        for file in &report.files {
            let image = crate::picture::decode(file).unwrap().image;
            assert_eq!(image.width(), image.height());
            assert!(output::size_of(file) <= 30 * 1024);
        }
        assert_eq!(control.progress(), 1.0);
        assert_eq!(listing(folder.path()).len(), 6);
        assert_eq!(std::fs::read(at("ảnh.png")).unwrap(), before);
        assert!(std::fs::metadata(at("ảnh.png")).unwrap().permissions().readonly());

        // Bước nào cũng thấy file đã đúng yêu cầu thì không chép thêm bản nào.
        let small = super::tests::recipe("x", &[("strip-metadata", &[])]);
        let report = run(&small, &[at("ảnh_crop.png")], None, &Control::default()).unwrap();
        // Thư mục kết quả chưa có thì tự tạo, và cạnh file gốc không có gì mới.
        let into = folder.path().join("Kết quả/nữa");
        let before = std::fs::read_dir(folder.path()).unwrap().count();
        let placed = run(&small, &[at("ảnh.png")], Some(&into), &Control::default()).unwrap();
        assert!(placed.errors.is_empty() && placed.files.len() == 1 && placed.files[0].starts_with(&into) && placed.files[0].is_file(), "{placed:?}");
        assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), before + 1);
        std::fs::remove_dir_all(folder.path().join("Kết quả")).unwrap();
        assert!(report.files.is_empty() && report.errors.is_empty() && report.notes.len() == 1);

        let canceled = Control::default();
        canceled.cancel();
        assert!(run(&recipe, &[at("ảnh.png")], None, &canceled).is_err());
        assert_eq!(listing(folder.path()).len(), 6);
        #[allow(clippy::permissions_set_readonly_false)]
        permissions.set_readonly(false);
        std::fs::set_permissions(at("ảnh.png"), permissions).unwrap();
    }

    #[test]
    fn videos_go_through_every_step() {
        let folder = tempfile::tempdir().unwrap();
        let video = folder.path().join("phim.mkv");
        let mut command = ffmpeg::command(&ffmpeg::ffmpeg().unwrap());
        command.args(["-loglevel", "error", "-f", "lavfi", "-i", "testsrc2=s=320x180:r=25:d=4", "-f", "lavfi", "-i", "aevalsrc='if(between(t,1,3),0,0.2*sin(2764*t))':d=4"]);
        assert!(command.args(["-c:v", "libx264", "-c:a", "aac"]).arg(&video).status().unwrap().success());
        std::fs::write(folder.path().join("lời.srt"), "1\n00:00:00,000 --> 00:00:02,000\nXin chào\n").unwrap();
        let words = folder.path().join("lời.srt").display().to_string();

        let steps: &[(&str, &[(&str, &str)])] =
            &[("cut-silence", &[]), ("vertical", &[("width", "720")]), ("burn-subtitles", &[("source", "file"), ("file", &words)]), ("loudness", &[])];
        let report = run(&recipe("Dọc", steps), std::slice::from_ref(&video), None, &Control::default()).unwrap();
        assert_eq!(report.files, [folder.path().join("phim_Dọc.mp4")], "{:?}", report.errors);
        let written = Media::open(&report.files[0]).unwrap();
        assert_eq!(written.video().unwrap().display_size(), (720, 1280));
        assert!((2.0..3.0).contains(&written.duration), "{}", written.duration);
        assert!(report.notes.len() == 2 && report.notes.iter().all(|n| n.starts_with("phim.mkv: ")), "{:?}", report.notes);

        // Kết quả là thư mục thì đứng cuối được.
        let report = run(&recipe("Ảnh", &[("proxy", &[("height", "540")]), ("thumbnails", &[("count", "2")])]), std::slice::from_ref(&video), None, &Control::default()).unwrap();
        assert_eq!(report.files, [folder.path().join("phim_Ảnh")], "{:?}", report.errors);
        assert_eq!(listing(&report.files[0]), ["phim-01.jpg", "phim-02.jpg"]);
        assert_eq!(listing(folder.path()), ["lời.srt", "phim.mkv", "phim_Dọc.mp4", "phim_Ảnh"]);
    }
}
