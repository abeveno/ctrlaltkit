//! Hàng đợi chuyển đổi.
//!
//! Mỗi loại việc có số luồng riêng: ảnh dùng hết nhân CPU, ffmpeg theo giới hạn người dùng đặt
//! (bản thân nó đã đa luồng), còn Office phải chạy tuần tự.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Instant;

use fc_book::{Control, Format, PageOptions};
use fc_model::paths::{self, TemplateContext};
use fc_model::preset::{BOOK_PAGES, keys};
use fc_model::{Category, HardwareAcceleration, OutputType, PostAction, Preset};

use crate::error::JobError;
use crate::office::OfficeApp;
use crate::platform::{self, ComGuard, TemporaryFile};
use crate::{ffmpeg, image_io, office, pdf};

type Outcome<T> = Result<T, JobError>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Queued,
    Running,
    Done,
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Reading,
    Converting,
}

#[derive(Clone, Debug)]
pub struct Status {
    pub state: State,
    pub phase: Phase,
    /// Từ 0 đến 1.
    pub progress: f32,
    pub outputs: Vec<PathBuf>,
    pub error: Option<JobError>,
    pub started: Option<Instant>,
    pub finished: Option<Instant>,
}

pub struct Job {
    pub input: PathBuf,
    pub preset: Arc<Preset>,
    /// Ghi kết quả vào thư mục này, thay cho thư mục trong mẫu tên file.
    pub output_folder: Option<PathBuf>,
    status: Mutex<Status>,
    canceled: AtomicBool,
}

impl Job {
    pub fn new(input: PathBuf, preset: Arc<Preset>) -> Arc<Job> {
        Job::into_folder(input, preset, None)
    }

    pub fn into_folder(input: PathBuf, preset: Arc<Preset>, folder: Option<PathBuf>) -> Arc<Job> {
        Arc::new(Job {
            output_folder: folder.map(|f| std::path::absolute(&f).unwrap_or(f)),
            // Mẫu tên file cần đường dẫn đầy đủ (dòng lệnh có thể đưa vào đường dẫn tương đối).
            input: std::path::absolute(&input).unwrap_or(input),
            preset,
            status: Mutex::new(Status {
                state: State::Queued,
                phase: Phase::Reading,
                progress: 0.0,
                outputs: Vec::new(),
                error: None,
                started: None,
                finished: None,
            }),
            canceled: AtomicBool::new(false),
        })
    }

    pub fn status(&self) -> Status {
        self.lock().clone()
    }

    pub fn cancel(&self) {
        self.canceled.store(true, Ordering::Relaxed);
    }

    pub fn is_canceled(&self) -> bool {
        self.canceled.load(Ordering::Relaxed)
    }

    pub fn is_finished(&self) -> bool {
        matches!(self.lock().state, State::Done | State::Failed)
    }

    fn lock(&self) -> MutexGuard<'_, Status> {
        self.status.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn check_canceled(&self) -> Outcome<()> {
        if self.is_canceled() { Err(JobError::Canceled) } else { Ok(()) }
    }

    fn progress(&self, phase: Phase, progress: f32) {
        let mut status = self.lock();
        status.phase = phase;
        status.progress = progress.clamp(status.progress, 1.0);
    }
}

#[derive(Clone, Debug)]
pub struct EngineOptions {
    /// `0` là tự động.
    pub max_simultaneous: u32,
    pub hardware_acceleration: HardwareAcceleration,
    pub archive_folder: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Lane {
    Image,
    Media,
    Office,
}

pub struct Engine {
    options: EngineOptions,
    ffmpeg: Option<PathBuf>,
    context: TemplateContext,
    /// Đường dẫn đích đã được giữ chỗ, để hai file cùng tên không ghi đè nhau.
    reserved: Mutex<HashSet<String>>,
    notify: Box<dyn Fn() + Send + Sync>,
}

impl Engine {
    /// `notify` được gọi mỗi khi trạng thái của một lượt chuyển đổi thay đổi.
    pub fn new(options: EngineOptions, notify: impl Fn() + Send + Sync + 'static) -> Arc<Engine> {
        Arc::new(Engine {
            options,
            ffmpeg: ffmpeg::locate(),
            context: platform::template_context(),
            reserved: Mutex::new(HashSet::new()),
            notify: Box::new(notify),
        })
    }

    /// Chạy ở luồng nền; `on_finished` nhận kết quả "tất cả đều thành công".
    pub fn start(
        self: &Arc<Self>,
        jobs: Vec<Arc<Job>>,
        on_finished: impl FnOnce(bool) + Send + 'static,
    ) -> std::thread::JoinHandle<()> {
        let engine = Arc::clone(self);
        std::thread::spawn(move || {
            engine.run(&jobs);
            on_finished(jobs.iter().all(|j| j.status().state == State::Done));
        })
    }

    /// Chuyển đổi tất cả và chờ xong.
    pub fn run(&self, jobs: &[Arc<Job>]) {
        let _awake = platform::KeepAwake::new(false);
        let cores = std::thread::available_parallelism().map_or(4, |n| n.get());
        let media = match self.options.max_simultaneous {
            0 => (cores / 2).max(1),
            n => n as usize,
        };

        // Giữ chỗ tên file trước, theo thứ tự danh sách, để kết quả không phụ thuộc luồng nào chạy trước.
        let mut lanes: [(Lane, usize, Vec<Prepared>); 3] =
            // Giới hạn 8 để không tốn quá nhiều RAM với ảnh lớn.
            [(Lane::Image, cores.min(8), vec![]), (Lane::Media, media, vec![]), (Lane::Office, 1, vec![])];
        for job in jobs {
            let lane = lane_of(job);
            let targets = self.prepare(job);
            lanes.iter_mut().find(|l| l.0 == lane).expect("đủ mọi làn").2.push((job, targets));
        }

        std::thread::scope(|scope| {
            for (lane, workers, queue) in &lanes {
                let next = Arc::new(AtomicUsize::new(0));
                for _ in 0..(*workers).min(queue.len()) {
                    let next = Arc::clone(&next);
                    scope.spawn(move || {
                        let _com = if *lane == Lane::Office {
                            ComGuard::apartment()
                        } else {
                            ComGuard::multithreaded()
                        };
                        while let Some((job, targets)) = queue.get(next.fetch_add(1, Ordering::Relaxed)) {
                            self.execute(job, targets.clone());
                        }
                    });
                }
            }
        });
    }

    fn prepare(&self, job: &Job) -> Outcome<Vec<Target>> {
        let extension = paths::extension_of(&job.input);
        if !job.input.is_file() {
            return Err(JobError::InputNotFound);
        }
        // 32 và 33: chương trình khác đang mở mà không cho đọc chung.
        if std::fs::File::open(&job.input).is_err_and(|e| matches!(e.raw_os_error(), Some(32 | 33))) {
            return Err(JobError::InputInUse);
        }
        if extension == "cda" {
            return Err(JobError::CdaNotSupported);
        }
        if !job.preset.output().accepts(Category::of(&extension)) {
            return Err(JobError::IncompatibleInput);
        }
        if is_paged(job) {
            // Chưa biết số trang: giữ chỗ khi đã mở được tài liệu.
            return Ok(Vec::new());
        }
        Ok(vec![self.reserve(job, 1, 1)?])
    }

    fn reserve(&self, job: &Job, index: usize, count: usize) -> Outcome<Target> {
        let preset = &job.preset;
        let mut path = paths::expand_template(
            &preset.template,
            &job.input,
            preset.output().extension(),
            index,
            count,
            &self.context,
        );
        if let Some(folder) = &job.output_folder {
            let name = path.rsplit('\\').next().unwrap_or_default();
            path = format!("{}\\{name}", folder.display().to_string().trim_end_matches('\\'));
        }
        if !paths::is_valid_path(&path) {
            return Err(JobError::InvalidOutputPath(path));
        }
        if let Some(parent) = Path::new(&path).parent() {
            std::fs::create_dir_all(parent)
                .map_err(|_| JobError::CannotCreateFolder(parent.display().to_string()))?;
        }

        let mut reserved = self.reserved.lock().unwrap_or_else(|e| e.into_inner());
        let is_input = path.to_lowercase() == job.input.to_string_lossy().to_lowercase();
        let taken = |p: &str| reserved.contains(&p.to_lowercase()) || Path::new(p).exists();
        let unique = paths::unique_path(&path, taken);
        reserved.insert(unique.to_lowercase());

        // File gốc sẽ được chuyển đi hoặc xoá, nên kết quả có thể lấy lại đúng tên của nó.
        let rename_to = (is_input && preset.post_action != PostAction::None).then(|| job.input.clone());
        Ok(Target { path: unique.into(), rename_to })
    }

    fn execute(&self, job: &Arc<Job>, targets: Outcome<Vec<Target>>) {
        {
            let mut status = job.lock();
            status.state = State::Running;
            status.started = Some(Instant::now());
            if let Ok(targets) = &targets {
                status.outputs = targets.iter().map(|t| t.path.clone()).collect();
            }
        }
        (self.notify)();

        let mut created = Vec::new();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let targets = targets?;
            job.check_canceled()?;
            created = targets;
            self.convert(job, &mut created)?;
            job.check_canceled()?;
            for target in &created {
                if !std::fs::metadata(&target.path).is_ok_and(|m| m.len() > 0) {
                    return Err(JobError::OutputMissing);
                }
            }
            Ok(())
        }))
        .unwrap_or_else(|_| Err(JobError::Other("internal error during conversion".into())));

        let result = match result {
            Ok(()) => self.finish_input(job, &mut created),
            Err(error) => {
                // Các đường dẫn này chưa tồn tại khi giữ chỗ, nên chỉ xoá file do chính lượt này tạo ra.
                for target in &created {
                    let _ = std::fs::remove_file(&target.path);
                }
                Err(error)
            }
        };

        {
            let mut status = job.lock();
            status.finished = Some(Instant::now());
            status.outputs = created.into_iter().map(|t| t.path).collect();
            match result {
                Ok(()) => {
                    status.state = State::Done;
                    status.progress = 1.0;
                }
                Err(error) => {
                    if !matches!(error, JobError::PostAction(_)) {
                        status.outputs.clear();
                    }
                    status.state = State::Failed;
                    status.error = Some(error);
                }
            }
        }
        (self.notify)();
    }

    fn convert(&self, job: &Job, targets: &mut Vec<Target>) -> Outcome<()> {
        let preset = &*job.preset;
        let extension = paths::extension_of(&job.input);
        let ffmpeg = self.ffmpeg.as_deref();
        let canceled = || job.is_canceled();

        if is_book(job) {
            return self.convert_book(job, &targets[0].path);
        }

        if let Some(app) = OfficeApp::for_extension(&extension) {
            job.progress(Phase::Reading, 0.0);
            if preset.output() == OutputType::Pdf {
                return Ok(office::export_pdf(app, &job.input, &targets[0].path)?);
            }
            let intermediate = TemporaryFile(platform::temporary_file("office.pdf"));
            office::export_pdf(app, &job.input, &intermediate.0)?;
            job.check_canceled()?;
            return self.convert_pages(job, &intermediate.0, targets);
        }

        if extension == "pdf" {
            if preset.output() == OutputType::Pdf {
                std::fs::copy(&job.input, &targets[0].path)?;
                return Ok(());
            }
            return self.convert_pages(job, &job.input, targets);
        }

        let output = &targets[0].path;
        let category = Category::of(&extension);
        let still_image = match preset.output() {
            OutputType::Gif => category == Category::Image,
            OutputType::Pdf => true,
            other => other.is_image(),
        };
        if !still_image {
            let ffmpeg = ffmpeg.ok_or(JobError::FfmpegNotFound)?;
            job.progress(Phase::Converting, 0.0);
            let run = |acceleration| {
                let passes = ffmpeg::build_passes(preset, &job.input, output, acceleration)?;
                ffmpeg::run(ffmpeg, &passes, &canceled, &|p| job.progress(Phase::Converting, p))
            };
            let acceleration = self.options.hardware_acceleration;
            let mut result = run(acceleration);
            if result.is_err() && !job.is_canceled() && acceleration != HardwareAcceleration::Off && preset.output().is_h264() {
                // Card đồ hoạ không có, driver cũ hay không đọc được loại video này: làm lại bằng CPU.
                let _ = std::fs::remove_file(output);
                result = run(HardwareAcceleration::Off);
            }
            return match result {
                // Video câm: nói thẳng, thay vì câu báo của ffmpeg.
                Err(error) if preset.output().is_audio() && ffmpeg::found_no_stream(&error) => Err(JobError::NoSound),
                other => Ok(other?),
            };
        }

        job.progress(Phase::Reading, 0.05);
        let (mut picture, scale) = image_io::decode(&job.input, image_io::scale_setting(preset), ffmpeg)?;
        job.check_canceled()?;
        job.progress(Phase::Converting, 0.4);
        image_io::transform(&mut picture, preset, scale)?;
        job.check_canceled()?;
        job.progress(Phase::Converting, 0.6);
        if preset.output() == OutputType::Pdf {
            pdf::write_image(Some(&job.input), &picture, output)?;
        } else {
            image_io::encode(&picture, preset, output, ffmpeg, &canceled)?;
        }
        Ok(())
    }

    /// Giữa các loại sách, và giữa sách với Word, PDF.
    fn convert_book(&self, job: &Job, output: &Path) -> Outcome<()> {
        let preset = &*job.preset;
        let control = Control {
            progress: &|p| job.progress(if p < 0.5 { Phase::Reading } else { Phase::Converting }, p),
            canceled: &|| job.is_canceled(),
        };
        let extension = paths::extension_of(&job.input);
        let name = job.input.file_stem().unwrap_or_default().to_string_lossy();
        job.progress(Phase::Reading, 0.0);
        let mut book = match OfficeApp::for_extension(&extension).filter(|_| !fc_book::can_read(&extension)) {
            Some(app) => {
                let intermediate = TemporaryFile(platform::temporary_file("office.pdf"));
                office::export_pdf(app, &job.input, &intermediate.0)?;
                job.check_canceled()?;
                fc_book::read_named(&intermediate.0, &name, &control)?
            }
            None => fc_book::read(&job.input, &control)?,
        };
        let format = match preset.output() {
            OutputType::Epub => Format::Epub,
            OutputType::Azw3 => Format::Azw3,
            OutputType::Mobi => Format::Mobi,
            OutputType::Fb2 => Format::Fb2,
            OutputType::Docx => Format::Docx,
            OutputType::Html => Format::Html,
            OutputType::Txt => Format::Txt,
            OutputType::Pdf => Format::Pdf,
            _ => return Err(JobError::IncompatibleInput),
        };
        if extension == "pdf" && book.cover.is_none() && matches!(format, Format::Epub | Format::Azw3 | Format::Mobi | Format::Fb2) {
            // Sách PDF nào cũng có trang đầu; tài liệu vài trang thì không cần bìa. Không vẽ được thì thôi.
            let cover = pdf::Document::open(&job.input).and_then(|d| if d.page_count()? < 10 { Ok(None) } else { d.render(0, 0.5).map(Some) });
            if let Ok(Some(page)) = cover {
                let mut data = std::io::Cursor::new(Vec::new());
                if page.image.write_to(&mut data, image::ImageFormat::Jpeg).is_ok() {
                    book.cover = book.add_resource(data.into_inner());
                }
            }
        }
        job.check_canceled()?;
        fc_book::write(&book, output, format, &page_options(preset), &control)?;
        Ok(())
    }

    /// Mỗi trang PDF thành một ảnh. Vẽ tuần tự nhưng mã hoá song song theo từng lô.
    fn convert_pages(&self, job: &Job, document: &Path, targets: &mut Vec<Target>) -> Outcome<()> {
        let preset = &*job.preset;
        let document = pdf::Document::open(document)?;
        let count = document.page_count()?;
        for index in 0..count {
            targets.push(self.reserve(job, index + 1, count)?);
        }
        job.lock().outputs = targets.iter().map(|t| t.path.clone()).collect();

        let scale = image_io::scale_setting(preset);
        let done = AtomicUsize::new(0);
        let batch = std::thread::available_parallelism().map_or(4, |n| n.get()).min(8);
        for (batch_index, batch_targets) in targets.chunks(batch).enumerate() {
            let results: Vec<Outcome<()>> = std::thread::scope(|scope| {
                let mut workers = Vec::new();
                for (offset, target) in batch_targets.iter().enumerate() {
                    let page = job
                        .check_canceled()
                        .and_then(|_| Ok(document.render(batch_index * batch + offset, scale)?));
                    let mut page = match page {
                        Ok(page) => page,
                        Err(error) => return vec![Err(error)],
                    };
                    let done = &done;
                    workers.push(scope.spawn(move || -> Outcome<()> {
                        job.check_canceled()?;
                        image_io::transform(&mut page, preset, 1.0)?;
                        let canceled = || job.is_canceled();
                        image_io::encode(&page, preset, &target.path, self.ffmpeg.as_deref(), &canceled)?;
                        let finished = done.fetch_add(1, Ordering::Relaxed) + 1;
                        job.progress(Phase::Converting, finished as f32 / count as f32);
                        Ok(())
                    }));
                }
                workers
                    .into_iter()
                    .map(|w| w.join().unwrap_or_else(|_| Err(JobError::Other("internal error".into()))))
                    .collect()
            });
            results.into_iter().collect::<Outcome<()>>()?;
        }
        Ok(())
    }

    /// Chép ngày giờ rồi xử lý file gốc. Chỉ chạy khi mọi file đích đã tồn tại và không rỗng.
    fn finish_input(&self, job: &Job, targets: &mut [Target]) -> Outcome<()> {
        if let Ok(metadata) = std::fs::metadata(&job.input) {
            for target in targets.iter() {
                let _ = platform::copy_timestamps(&metadata, &target.path);
            }
        }

        let failed = |e: String| JobError::PostAction(e);
        match job.preset.post_action {
            PostAction::None => return Ok(()),
            PostAction::Delete => platform::recycle(&job.input).map_err(|e| failed(e.to_string()))?,
            PostAction::MoveInArchiveFolder => {
                let parent = job.input.parent().unwrap_or(Path::new(""));
                let archive = parent.join(&self.options.archive_folder);
                std::fs::create_dir_all(&archive).map_err(|e| failed(e.to_string()))?;
                let name = job.input.file_name().unwrap_or_default();
                let wanted = archive.join(name).to_string_lossy().into_owned();
                let target = paths::unique_path(&wanted, |p| Path::new(p).exists());
                std::fs::rename(&job.input, target).map_err(|e| failed(e.to_string()))?;
            }
        }

        for target in targets {
            if let Some(wanted) = target.rename_to.take() {
                if !wanted.exists() && std::fs::rename(&target.path, &wanted).is_ok() {
                    target.path = wanted;
                }
            }
        }
        Ok(())
    }
}

/// Một lượt chuyển đổi cùng các tên file đích đã giữ chỗ.
type Prepared<'a> = (&'a Arc<Job>, Outcome<Vec<Target>>);

#[derive(Clone, Debug)]
struct Target {
    path: PathBuf,
    rename_to: Option<PathBuf>,
}

/// Khổ trang và cỡ chữ của PDF làm từ sách.
fn page_options(preset: &Preset) -> PageOptions {
    let default = PageOptions::default();
    let name = preset.get(keys::BOOK_PAGE_SIZE).unwrap_or_default();
    let size = BOOK_PAGES.iter().find(|p| p.0 == name).map_or(default.size, |p| (p.1, p.2));
    let text_size = preset.get_f32(keys::BOOK_TEXT_SIZE);
    // Lề khoảng một phần mười bề rộng, như sách in; màn hình nhỏ thì chỉ cần rất ít.
    let margin = if size.0 < 100.0 { 4.0 } else { size.0 * 0.1 };
    PageOptions { size, margin, text_size: if text_size > 0.0 { text_size.clamp(5.0, 40.0) } else { default.text_size } }
}

fn is_book(job: &Job) -> bool {
    let output = job.preset.output();
    output.is_book() || output == OutputType::Pdf && Category::of(&paths::extension_of(&job.input)) == Category::Book
}

fn is_paged(job: &Job) -> bool {
    let extension = paths::extension_of(&job.input);
    !is_book(job)
        && job.preset.output() != OutputType::Pdf
        && (extension == "pdf" || OfficeApp::for_extension(&extension).is_some())
}

fn lane_of(job: &Job) -> Lane {
    let extension = paths::extension_of(&job.input);
    // Word đọc thẳng được khi làm sách, không phải mở Office.
    if OfficeApp::for_extension(&extension).is_some() && !(is_book(job) && fc_book::can_read(&extension)) {
        return Lane::Office;
    }
    if is_book(job) {
        // Dàn trang PDF chạy cả một trình duyệt.
        return if job.preset.output() == OutputType::Pdf { Lane::Media } else { Lane::Image };
    }
    match job.preset.output() {
        // Các loại này dùng ffmpeg đa luồng.
        OutputType::Avif | OutputType::Heic | OutputType::Jxl => Lane::Media,
        OutputType::Gif if Category::of(&extension) != Category::Image => Lane::Media,
        OutputType::Gif | OutputType::Pdf => Lane::Image,
        output if output.is_image() => Lane::Image,
        _ => Lane::Media,
    }
}
