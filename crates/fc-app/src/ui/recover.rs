//! Cửa sổ khôi phục file đã xoá. Chỉ đọc ổ nguồn; kết quả luôn phải lưu sang ổ khác.

use std::collections::BTreeMap;
use std::os::windows::io::FromRawHandle;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::{Result, bail};
use eframe::egui::{self, RichText};
use fc_model::lang::tr;
use fc_recover::deep::{Deep, Kind, PROGRAM};
use fc_recover::{Denied, Disk, Drive, Found, Progress, Scan, State};
use fc_tools::components;
use fc_tools::output::readable_size;
use windows::Win32::Foundation::{ERROR_CANCELLED, HANDLE};
use windows::Win32::Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::Win32::UI::Shell::{SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, ShellExecuteExW};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{HSTRING, PCWSTR, w};

use super::components::Download;
use super::tools::{finished, work};
use super::viewer::view::date;
use super::{ACCENT, FAILURE, SUCCESS, fonts, primary_button};

#[derive(Clone, PartialEq)]
enum Source {
    Drive(Drive),
    Image(PathBuf),
}

impl Source {
    fn path(&self) -> PathBuf {
        match self {
            Source::Drive(drive) => drive.device(),
            Source::Image(path) => path.clone(),
        }
    }

    fn name(&self) -> String {
        match self {
            Source::Drive(drive) => {
                let label = if !drive.label.is_empty() {
                    drive.label.as_str()
                } else if drive.removable {
                    tr("Removable drive", "Ổ tháo rời")
                } else {
                    tr("Local drive", "Ổ trong máy")
                };
                format!("{}  {label}", drive.letter)
            }
            Source::Image(path) => super::file_name(path),
        }
    }

    /// Cách ghi lại nguồn này cho lần mở với quyền quản trị.
    fn argument(&self) -> String {
        match self {
            Source::Drive(drive) => drive.letter.clone(),
            Source::Image(path) => path.display().to_string(),
        }
    }

    /// Lưu vào đây có đè lên thứ đang cứu không.
    fn holds(&self, folder: &Path) -> bool {
        matches!(self, Source::Drive(drive) if fc_recover::same_volume(&drive.letter, folder))
    }
}

/// Kết quả quét nhanh, dùng chung với luồng lưu và luồng xem trước.
struct Contents {
    disk: Disk,
    scan: Scan,
}

#[derive(Clone, Copy, PartialEq)]
enum Order {
    Folder,
    Name,
    Size,
    Date,
}

struct List {
    result: Arc<Contents>,
    chosen: Vec<bool>,
    shown: Vec<usize>,
    filter: String,
    kind: Kind,
    usable: bool,
    order: Order,
    down: bool,
    current: Option<usize>,
    preview: Option<Preview>,
    loading: Option<JoinHandle<Result<Preview>>>,
    keep_folders: bool,
}

enum Look {
    Picture(egui::ColorImage),
    Text(String),
    Nothing,
}

struct Preview {
    look: Option<Look>,
    texture: Option<egui::TextureHandle>,
    /// Nội dung không giống loại file của nó.
    odd: bool,
}

struct Saved {
    done: usize,
    errors: Vec<String>,
    folder: PathBuf,
}

enum Stage {
    Choose,
    Scanning(Arc<Progress>, Option<JoinHandle<Result<Contents>>>),
    List(Box<List>),
    Saving(Arc<Progress>, Option<JoinHandle<Result<Saved>>>, Box<List>),
    Saved(Saved, Box<List>),
    /// Chưa tải PhotoRec.
    Missing(Download),
    DeepSetup,
    Deep(Box<Deep>, Instant, Tally),
    DeepDone { count: usize, folder: PathBuf, error: Option<String>, stopped: bool },
}

/// Số file theo đuôi, đếm lại mỗi giây.
struct Tally {
    at: Instant,
    kinds: BTreeMap<String, usize>,
    size: u64,
}

struct Recover {
    drives: Vec<Drive>,
    finding: Option<JoinHandle<Result<Vec<Drive>>>>,
    source: Option<Source>,
    stage: Stage,
    kinds: Vec<Kind>,
    all_space: bool,
    target: Option<PathBuf>,
    error: Option<String>,
    fonts: fonts::Fonts,
    allow_close: bool,
    asking_close: bool,
}

const COMPONENT: &str = "photorec";

/// `source`: "E:" hoặc file ảnh đĩa; có thì bắt đầu luôn. `deep`: quét sâu thay vì quét nhanh.
pub fn run(source: Option<PathBuf>, deep: bool) -> ExitCode {
    super::open_window(tr("Recover deleted files - Ctrl-Alt-Kit", "Khôi phục file đã xoá - Ctrl-Alt-Kit"), [1080.0, 720.0], move |context| {
        let drives = fc_recover::drives();
        let source = source.and_then(|path| {
            let letter = path.to_string_lossy().trim_end_matches('\\').to_ascii_uppercase();
            drives.iter().find(|d| d.letter == letter).map(|d| Source::Drive(d.clone())).or_else(|| path.is_file().then_some(Source::Image(path)))
        });
        let mut window = Recover {
            drives,
            finding: None,
            source,
            stage: Stage::Choose,
            kinds: vec![Kind::Pictures, Kind::Videos, Kind::Documents],
            all_space: false,
            target: None,
            error: None,
            fonts: fonts::Fonts::install(context),
            allow_close: false,
            asking_close: false,
        };
        if window.source.is_some() {
            if deep { window.deep(context) } else { window.quick(context) }
        }
        Box::new(window)
    })
}

fn is_elevated() -> bool {
    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
            return false;
        }
        let _token = std::os::windows::io::OwnedHandle::from_raw_handle(token.0);
        let (mut elevation, mut size) = (TOKEN_ELEVATION::default(), 0);
        GetTokenInformation(token, TokenElevation, Some((&raw mut elevation).cast()), size_of::<TOKEN_ELEVATION>() as u32, &mut size).is_ok() && elevation.TokenIsElevated != 0
    }
}

/// Mở lại cửa sổ này với quyền quản trị; Windows tự hỏi người dùng.
fn elevate(source: &Source, deep: bool) -> Result<()> {
    let exe = HSTRING::from(std::env::current_exe()?.as_path());
    let arguments = HSTRING::from(format!("--recover \"{}\"{}", source.argument(), if deep { " --deep" } else { "" }));
    let mut request = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOASYNC,
        lpVerb: w!("runas"),
        lpFile: PCWSTR(exe.as_ptr()),
        lpParameters: PCWSTR(arguments.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    unsafe { ShellExecuteExW(&mut request) }.map_err(|error| {
        if error.code() == ERROR_CANCELLED.to_hresult() {
            anyhow::anyhow!(tr("Administrator permission was not given.", "Bạn chưa cho phép quyền quản trị."))
        } else {
            error.into()
        }
    })
}

fn in_kind(kind: Kind, extension: &str) -> bool {
    let list: &[&str] = match kind {
        Kind::Everything => return true,
        Kind::Pictures => &["jpg", "jpeg", "png", "gif", "bmp", "webp", "tif", "tiff", "heic", "heif", "avif", "psd", "ai", "svg", "ico", "cr2", "cr3", "nef", "arw", "dng", "orf", "raf", "rw2"],
        Kind::Videos => &["mp4", "mov", "mkv", "avi", "wmv", "webm", "flv", "m4v", "mpg", "mpeg", "3gp", "ts", "mts", "m2ts", "vob"],
        Kind::Sounds => &["mp3", "wav", "flac", "m4a", "aac", "ogg", "opus", "wma", "amr", "aiff", "ape", "mid"],
        Kind::Documents => &["pdf", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "odt", "ods", "odp", "rtf", "txt", "csv", "md", "epub", "mobi", "azw3", "html", "htm", "srt"],
        Kind::Archives => &["zip", "rar", "7z", "gz", "tar", "tgz", "bz2", "xz", "iso", "cab"],
    };
    list.contains(&extension)
}

fn state_text(state: State) -> (String, egui::Color32) {
    match state {
        State::Good => (tr("Good", "Còn nguyên").to_owned(), SUCCESS),
        State::Partly(lost) => (format!("{} {lost}%", tr("Lost", "Mất")), ACCENT),
        State::Overwritten => (tr("Overwritten", "Đã bị ghi đè").to_owned(), FAILURE),
        State::Encrypted => (tr("Encrypted", "Bị mã hoá").to_owned(), FAILURE),
    }
}

impl List {
    fn new(result: Contents) -> List {
        let mut list = List {
            chosen: vec![false; result.scan.found.len()],
            result: Arc::new(result),
            shown: Vec::new(),
            filter: String::new(),
            kind: Kind::Everything,
            usable: true,
            order: Order::Folder,
            down: false,
            current: None,
            preview: None,
            loading: None,
            keep_folders: true,
        };
        list.sift();
        list
    }

    fn sift(&mut self) {
        let found = &self.result.scan.found;
        let wanted = self.filter.trim().to_lowercase();
        let fits = |f: &Found| (!self.usable || f.is_usable()) && in_kind(self.kind, &f.extension()) && (wanted.is_empty() || f.name.to_lowercase().contains(&wanted) || f.folder.to_lowercase().contains(&wanted));
        self.shown = (0..found.len()).filter(|i| fits(&found[*i])).collect();
        match self.order {
            // Danh sách đã xếp sẵn theo thư mục rồi tên.
            Order::Folder => {}
            Order::Name => self.shown.sort_by_cached_key(|i| found[*i].name.to_lowercase()),
            Order::Size => self.shown.sort_by_key(|i| found[*i].size),
            Order::Date => self.shown.sort_by_key(|i| found[*i].modified),
        }
        if self.down {
            self.shown.reverse();
        }
    }

    fn load(&mut self, context: &egui::Context, index: usize) {
        self.current = Some(index);
        self.preview = None;
        let result = self.result.clone();
        self.loading = Some(work(context, move || {
            let found = &result.scan.found[index];
            let extension = found.extension();
            let picture = in_kind(Kind::Pictures, &extension) && found.size < 60 << 20;
            let data = result.scan.read(&result.disk, found, if picture { u64::MAX } else { 64 << 10 })?;
            let odd = fc_recover::fits(&extension, &data) == Some(false);
            let image = || image::load_from_memory(&data).ok().map(|i| if i.width() > 900 || i.height() > 900 { i.thumbnail(900, 900) } else { i }.into_rgba8());
            // File hỏng có thể làm thư viện đọc ảnh sập.
            let image = if picture { std::panic::catch_unwind(std::panic::AssertUnwindSafe(image)).ok().flatten() } else { None };
            let text = !odd && matches!(extension.as_str(), "txt" | "csv" | "md" | "srt" | "json" | "xml" | "html" | "htm" | "ini" | "log");
            let look = match image {
                Some(image) => Look::Picture(egui::ColorImage::from_rgba_unmultiplied([image.width() as usize, image.height() as usize], image.as_raw())),
                None if text => Look::Text(fc_book::decode(&data).chars().take(3000).collect()),
                None => Look::Nothing,
            };
            Ok(Preview { look: Some(look), texture: None, odd })
        }));
    }

    /// Trả về `true` khi bấm lưu.
    fn show(&mut self, ui: &mut egui::Ui) -> bool {
        let context = ui.ctx().clone();
        if let Some(Ok(preview)) = finished(&mut self.loading) {
            self.preview = Some(preview);
        }
        let mut changed = false;
        ui.horizontal(|ui| {
            changed |= ui.add(egui::TextEdit::singleline(&mut self.filter).hint_text(tr("Name or folder", "Tên hoặc thư mục")).desired_width(220.0)).changed();
            egui::ComboBox::from_id_salt("kind").selected_text(if self.kind == Kind::Everything { tr("All types", "Mọi loại") } else { self.kind.name() }).show_ui(ui, |ui| {
                changed |= ui.selectable_value(&mut self.kind, Kind::Everything, tr("All types", "Mọi loại")).changed();
                for kind in Kind::ALL.into_iter().filter(|k| *k != Kind::Everything) {
                    changed |= ui.selectable_value(&mut self.kind, kind, kind.name()).changed();
                }
            });
            changed |= ui.checkbox(&mut self.usable, tr("Hide files that are lost", "Ẩn file không cứu được")).changed();
            if ui.button(tr("Choose all shown", "Chọn hết đang hiện")).clicked() {
                self.shown.iter().for_each(|i| self.chosen[*i] = true);
            }
            if ui.button(tr("None", "Bỏ hết")).clicked() {
                self.chosen.fill(false);
            }
        });
        ui.add_space(4.0);
        let bottom = 42.0;
        let height = (ui.available_height() - bottom).max(80.0);
        let side = (ui.available_width() * 0.32).clamp(220.0, 420.0);
        let mut picked = None;
        ui.horizontal_top(|ui| {
            ui.allocate_ui(egui::vec2(ui.available_width() - side - 10.0, height), |ui| {
                ui.vertical(|ui| {
                    // Chiều cao mỗi dòng phải đúng như khai với `show_rows`, không thì cuộn bị lệch.
                    ui.spacing_mut().interact_size.y = 20.0;
                    ui.spacing_mut().item_spacing.y = 4.0;
                    let wide = ui.available_width() - 26.0 - 80.0 - 120.0 - 100.0 - 60.0;
                    let widths = [26.0, wide * 0.52, wide * 0.48, 80.0, 120.0, 100.0];
                    let titles = [("", None), (tr("Name", "Tên"), Some(Order::Name)), (tr("Folder", "Thư mục"), Some(Order::Folder)), (tr("Size", "Dung lượng"), Some(Order::Size)), (tr("Date", "Ngày"), Some(Order::Date)), (tr("State", "Tình trạng"), None)];
                    ui.horizontal(|ui| {
                        for ((title, order), width) in titles.into_iter().zip(widths) {
                            let on = order == Some(self.order);
                            let title = if on { format!("{title} {}", if self.down { "⏷" } else { "⏶" }) } else { title.to_owned() };
                            let cell = ui.allocate_ui_with_layout(egui::vec2(width, 18.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                                ui.set_min_width(width);
                                ui.add(egui::Label::new(RichText::new(title).weak()).truncate().selectable(false).sense(egui::Sense::click()))
                            });
                            let response = cell.inner;
                            if let Some(order) = order.filter(|_| response.clicked()) {
                                self.down = on && !self.down;
                                self.order = order;
                                changed = true;
                            }
                        }
                    });
                    ui.separator();
                    let found = &self.result.scan.found;
                    let height = ui.available_height();
                    egui::ScrollArea::vertical().auto_shrink(false).max_height(height).min_scrolled_height(height).show_rows(ui, 20.0, self.shown.len(), |ui, rows| {
                        for index in self.shown[rows].iter().copied() {
                            let file = &found[index];
                            let (state, color) = state_text(file.state);
                            let folder = if file.folder.is_empty() { "/" } else { &file.folder };
                            let size = readable_size(file.size);
                            let time = file.modified.map(date).unwrap_or_default();
                            let row = ui.horizontal(|ui| {
                                if self.current == Some(index) {
                                    ui.painter().rect_filled(ui.max_rect(), 2.0, ui.visuals().selection.bg_fill.gamma_multiply(0.25));
                                }
                                ui.add_sized([widths[0], 18.0], egui::Checkbox::without_text(&mut self.chosen[index]));
                                let cells = [RichText::new(&file.name), RichText::new(folder).weak(), RichText::new(size).weak(), RichText::new(time).weak(), RichText::new(state).color(color)];
                                for (text, width) in cells.into_iter().zip(&widths[1..]) {
                                    ui.allocate_ui_with_layout(egui::vec2(*width, 18.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                                        ui.set_min_width(*width);
                                        ui.add(egui::Label::new(text).truncate().selectable(false));
                                    });
                                }
                            }).response;
                            let area = row.rect.with_min_x(row.rect.left() + widths[0] + 4.0);
                            let response = ui.interact(area, ui.id().with(("row", index)), egui::Sense::click());
                            if response.clicked() {
                                picked = Some(index);
                            }
                            if response.double_clicked() {
                                self.chosen[index] = !self.chosen[index];
                            }
                        }
                    });
                });
            });
            ui.separator();
            ui.allocate_ui(egui::vec2(side - 20.0, height), |ui| ui.vertical(|ui| self.side(ui)));
        });
        if let Some(index) = picked.filter(|i| self.current != Some(*i)) {
            self.load(&context, index);
        }
        if changed {
            self.sift();
        }
        ui.separator();
        let mut save = false;
        ui.horizontal(|ui| {
            let (count, size) = self.chosen.iter().zip(&self.result.scan.found).filter(|(on, _)| **on).fold((0, 0), |(n, s), (_, f)| (n + 1, s + f.size));
            ui.label(format!("{} {}", tr("Chosen:", "Đã chọn:"), count));
            if count > 0 {
                ui.weak(readable_size(size));
            }
            ui.weak(format!("· {} {}", tr("shown:", "đang hiện:"), self.shown.len()));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                save = ui.add_enabled(count > 0, primary_button(tr("Save to...", "Lưu vào..."))).clicked();
                ui.checkbox(&mut self.keep_folders, tr("Keep the folders", "Giữ cấu trúc thư mục"));
            });
        });
        save
    }

    fn side(&mut self, ui: &mut egui::Ui) {
        let Some(file) = self.current.map(|i| &self.result.scan.found[i]) else {
            ui.weak(tr("Click a file to see what is inside before saving.", "Bấm vào một file để xem trước nội dung."));
            return;
        };
        ui.add(egui::Label::new(RichText::new(&file.name).strong()).wrap());
        ui.weak(readable_size(file.size));
        if file.guess {
            ui.add(egui::Label::new(RichText::new(tr("This drive no longer records where the whole file was, so parts may be wrong.", "Ổ này không còn ghi đủ chỗ nằm của file, nên có phần có thể sai.")).weak()).wrap());
        }
        ui.add_space(6.0);
        let Some(preview) = &mut self.preview else {
            if self.loading.is_some() {
                ui.spinner();
            }
            return;
        };
        if preview.odd {
            ui.add(egui::Label::new(RichText::new(tr("The content does not look like this type of file. It was probably overwritten.", "Nội dung không giống loại file này, có lẽ đã bị ghi đè.")).color(FAILURE)).wrap());
        }
        if let Some(Look::Picture(_)) = &preview.look {
            if let Some(Look::Picture(image)) = preview.look.take() {
                preview.texture = Some(ui.ctx().load_texture("recovered", image, egui::TextureOptions::LINEAR));
            }
        }
        if let Some(texture) = &preview.texture {
            ui.add(egui::Image::new(texture).max_size(ui.available_size()).shrink_to_fit());
        } else if let Some(Look::Text(text)) = &preview.look {
            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| ui.add(egui::Label::new(RichText::new(text).monospace().size(12.0)).wrap()));
        } else if !preview.odd {
            ui.weak(tr("No preview for this type of file.", "Loại file này không xem trước được."));
        }
    }
}

/// Ghi các file đã chọn; một file lỗi không làm dừng những file còn lại.
fn save(result: &Contents, chosen: &[usize], folder: PathBuf, keep_folders: bool, progress: &Progress) -> Saved {
    let (mut done, mut errors) = (0, Vec::new());
    for index in chosen {
        let found = &result.scan.found[*index];
        match result.scan.save(&result.disk, found, &folder, keep_folders, progress) {
            Ok(_) => done += 1,
            Err(_) if progress.canceled.load(Ordering::Relaxed) => break,
            Err(error) => errors.push(format!("{}: {error:#}", found.name)),
        }
        progress.count.store(done as u64, Ordering::Relaxed);
    }
    Saved { done, errors, folder }
}

impl Recover {
    fn quick(&mut self, context: &egui::Context) {
        let Some(source) = self.source.clone() else { return };
        self.error = None;
        match Disk::open(&source.path()) {
            Ok(disk) => {
                let progress = Arc::new(Progress::default());
                let shared = progress.clone();
                let thread = work(context, move || {
                    let scan = fc_recover::scan(&disk, &shared)?;
                    Ok(Contents { disk, scan })
                });
                self.stage = Stage::Scanning(progress, Some(thread));
            }
            Err(error) => self.refused(context, error, &source, false),
        }
    }

    fn deep(&mut self, context: &egui::Context) {
        let Some(source) = self.source.clone() else { return };
        self.error = None;
        if let Err(error) = Disk::open(&source.path()) {
            return self.refused(context, error, &source, true);
        }
        self.stage = match components::find(COMPONENT).filter(|c| components::state(c) != components::State::Ready) {
            Some(component) => Stage::Missing(Download::new(vec![component])),
            None => Stage::DeepSetup,
        };
    }

    /// Thiếu quyền thì mở lại với quyền quản trị rồi đóng cửa sổ này.
    fn refused(&mut self, context: &egui::Context, error: anyhow::Error, source: &Source, deep: bool) {
        if error.is::<Denied>() && matches!(source, Source::Drive(_)) && !is_elevated() {
            match elevate(source, deep) {
                Ok(()) => {
                    self.allow_close = true;
                    context.send_viewport_cmd(egui::ViewportCommand::Close);
                }
                Err(error) => self.error = Some(format!("{error:#}")),
            }
        } else {
            self.error = Some(format!("{error:#}"));
        }
    }

    fn ask_target(&mut self) -> Option<PathBuf> {
        let folder = rfd::FileDialog::new().set_title(tr("Where to put the recovered files", "Chỗ để file cứu được")).pick_folder()?;
        self.accept(folder)
    }

    /// Không nhận chỗ lưu nằm trên chính ổ đang cứu.
    fn accept(&mut self, folder: PathBuf) -> Option<PathBuf> {
        if self.source.as_ref().is_some_and(|s| s.holds(&folder)) {
            self.error = Some(tr("Choose another drive. Writing to the drive being recovered could destroy the files you want back.", "Hãy chọn ổ khác. Ghi vào chính ổ đang cứu có thể đè mất file bạn cần.").to_owned());
            return None;
        }
        self.error = None;
        Some(folder)
    }

    fn start_deep(&mut self) -> Result<()> {
        let (Some(source), Some(target)) = (&self.source, &self.target) else { bail!(tr("Choose where to save first.", "Hãy chọn chỗ lưu trước.")) };
        let program = components::require(COMPONENT)?.join(PROGRAM);
        let [year, month, day, hour, minute] = fc_tools::system::local_time(std::time::SystemTime::now());
        let name = format!("{} {year}-{month:02}-{day:02} {hour:02}.{minute:02}", tr("Recovered files", "File khôi phục"));
        let folder = (1..).map(|n| target.join(if n == 1 { name.clone() } else { format!("{name} ({n})") })).find(|f| !f.exists()).unwrap_or_default();
        let deep = Deep::start(&program, &source.path(), &folder, &self.kinds, self.all_space)?;
        self.stage = Stage::Deep(Box::new(deep), Instant::now(), Tally { at: Instant::now(), kinds: BTreeMap::new(), size: 0 });
        self.target = Some(folder);
        Ok(())
    }

    fn poll(&mut self, context: &egui::Context) {
        if let Some(Ok(drives)) = finished(&mut self.finding) {
            self.drives = drives;
            let lost = matches!(&self.source, Some(Source::Drive(drive)) if !self.drives.contains(drive));
            if lost {
                self.source = None;
            }
        }
        let stage = std::mem::replace(&mut self.stage, Stage::Choose);
        self.stage = match stage {
            Stage::Scanning(progress, mut thread) => match finished(&mut thread) {
                Some(Ok(result)) => {
                    self.fonts.ensure(context, result.scan.found.iter().map(|f| f.name.clone()));
                    Stage::List(Box::new(List::new(result)))
                }
                Some(Err(error)) => {
                    if !progress.canceled.load(Ordering::Relaxed) {
                        self.error = Some(format!("{error:#}"));
                    }
                    Stage::Choose
                }
                None => Stage::Scanning(progress, thread),
            },
            Stage::Saving(progress, mut thread, list) => match finished(&mut thread) {
                Some(Ok(saved)) => Stage::Saved(saved, list),
                Some(Err(error)) => {
                    self.error = Some(format!("{error:#}"));
                    Stage::List(list)
                }
                None => Stage::Saving(progress, thread, list),
            },
            Stage::Missing(mut download) => if download.poll(context) { Stage::DeepSetup } else { Stage::Missing(download) },
            Stage::Deep(mut deep, started, mut tally) => match deep.finished() {
                Some(result) => {
                    let count = deep.arrange();
                    Stage::DeepDone { count, folder: self.target.clone().unwrap_or_default(), error: result.err().map(|e| format!("{e:#}")), stopped: false }
                }
                None => {
                    if tally.at.elapsed() > Duration::from_secs(1) {
                        tally = Tally { at: Instant::now(), kinds: BTreeMap::new(), size: 0 };
                        for file in deep.files() {
                            *tally.kinds.entry(fc_model::paths::extension_of(&file)).or_default() += 1;
                            tally.size += file.metadata().map_or(0, |m| m.len());
                        }
                    }
                    Stage::Deep(deep, started, tally)
                }
            },
            other => other,
        };
        if self.is_busy() {
            context.request_repaint_after(Duration::from_millis(200));
        }
    }

    fn is_busy(&self) -> bool {
        match &self.stage {
            Stage::Scanning(..) | Stage::Saving(..) | Stage::Deep(..) => true,
            Stage::Missing(download) => download.is_running(),
            _ => false,
        }
    }

    fn choose(&mut self, ui: &mut egui::Ui) {
        ui.add(egui::Label::new(tr(
            "Stop using the drive that lost files: everything new written to it may replace them. This tool only reads that drive.",
            "Ngừng dùng ổ bị mất file: mọi thứ ghi thêm vào đó đều có thể đè lên chúng. Công cụ này chỉ đọc ổ đó, không ghi gì.",
        )).wrap());
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.strong(tr("Where were the files?", "File bị mất nằm ở đâu?"));
            if ui.button(tr("Refresh", "Làm mới")).clicked() && self.finding.is_none() {
                self.finding = Some(work(ui.ctx(), || Ok(fc_recover::drives())));
            }
        });
        egui::ScrollArea::vertical().max_height((ui.available_height() - 250.0).max(120.0)).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            for drive in &self.drives {
                let source = Source::Drive(drive.clone());
                let on = self.source.as_ref() == Some(&source);
                ui.horizontal(|ui| {
                    if ui.radio(on, source.name()).clicked() {
                        self.source = Some(source.clone());
                    }
                    let system = if drive.system.is_empty() { tr("unknown format", "không rõ định dạng") } else { &drive.system };
                    ui.weak(if drive.size > 0 { format!("{system}, {}", readable_size(drive.size)) } else { system.to_owned() });
                });
            }
            ui.horizontal(|ui| {
                let image = match &self.source {
                    Some(Source::Image(path)) => Some(path.clone()),
                    _ => None,
                };
                let chosen = ui.radio(image.is_some(), image.as_ref().map_or_else(|| tr("A disk image file...", "File ảnh đĩa...").to_owned(), |p| super::file_name(p)));
                if chosen.clicked() {
                    if let Some(path) = rfd::FileDialog::new().add_filter(tr("Disk images", "Ảnh đĩa"), &["dd", "img", "raw", "bin", "vhd", "001"]).add_filter("*.*", &["*"]).pick_file() {
                        self.source = Some(Source::Image(path));
                    }
                }
                if let Some(path) = image {
                    ui.weak(path.parent().map(|p| p.display().to_string()).unwrap_or_default());
                }
            });
        });
        ui.add_space(8.0);
        if matches!(&self.source, Some(Source::Drive(drive)) if drive.trims) {
            ui.add(egui::Label::new(RichText::new(tr(
                "This is an SSD that wipes deleted data by itself. Files deleted more than a few minutes ago are often gone for good.",
                "Đây là ổ SSD tự xoá sạch dữ liệu đã bỏ. File xoá từ vài phút trước thường đã mất hẳn.",
            )).color(ACCENT)).wrap());
            ui.add_space(6.0);
        }
        let ready = self.source.is_some();
        let context = ui.ctx().clone();
        let (mut quick, mut deep) = (false, false);
        ui.horizontal(|ui| {
            quick = ui.add_enabled(ready, primary_button(tr("Quick scan", "Quét nhanh"))).clicked();
            ui.add(egui::Label::new(tr("Seconds to minutes. Finds recently deleted files with their names and folders. Try this first.", "Vài giây tới vài phút. Tìm file mới xoá, còn nguyên tên và thư mục. Nên thử trước.")).wrap());
        });
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            deep = ui.add_enabled(ready, egui::Button::new(tr("Deep scan", "Quét sâu"))).clicked();
            ui.add(egui::Label::new(tr("Hours on a big drive. PhotoRec recognizes files by their content, also after formatting. Names are lost.", "Ổ lớn mất vài giờ. PhotoRec nhận ra file theo nội dung, kể cả sau khi format. Không còn tên cũ.")).wrap());
        });
        if !is_elevated() && matches!(self.source, Some(Source::Drive(_))) {
            ui.add_space(4.0);
            ui.weak(tr("Windows will ask for administrator permission, needed to read a drive directly.", "Windows sẽ hỏi quyền quản trị, vì phải đọc thẳng từ ổ đĩa."));
        }
        if quick {
            self.quick(&context);
        }
        if deep {
            self.deep(&context);
        }
    }

    fn deep_setup(&mut self, ui: &mut egui::Ui) {
        ui.strong(tr("What to look for", "Cần tìm loại nào"));
        ui.horizontal_wrapped(|ui| {
            for kind in Kind::ALL {
                let mut on = self.kinds.contains(&kind);
                if ui.checkbox(&mut on, kind.name()).changed() {
                    if on { self.kinds.push(kind) } else { self.kinds.retain(|k| *k != kind) }
                }
            }
        });
        ui.add_space(8.0);
        ui.checkbox(&mut self.all_space, tr("Also read the space used by existing files, for a damaged or formatted drive", "Đọc cả chỗ đang có file, dùng khi ổ bị hỏng hoặc đã format"));
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.strong(tr("Save to", "Lưu vào"));
            if ui.button(tr("Choose a folder...", "Chọn thư mục...")).clicked() {
                if let Some(folder) = self.ask_target() {
                    self.target = Some(folder);
                }
            }
            if let Some(target) = &self.target {
                ui.label(target.display().to_string());
                if let Some(free) = fc_tools::system::free_space(target) {
                    ui.weak(format!("{} {}", tr("free:", "còn trống:"), readable_size(free)));
                }
            }
        });
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            if ui.add_enabled(self.target.is_some() && !self.kinds.is_empty(), primary_button(tr("Start", "Bắt đầu"))).clicked() {
                self.error = self.start_deep().err().map(|e| format!("{e:#}"));
            }
            if ui.button(tr("Back", "Quay lại")).clicked() {
                self.stage = Stage::Choose;
            }
        });
    }
}

fn open_folder(folder: &Path) {
    let _ = std::process::Command::new("explorer.exe").arg(folder).spawn();
}

impl eframe::App for Recover {
    fn update(&mut self, context: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll(context);
        if context.input(|i| i.viewport().close_requested()) && !self.allow_close && self.is_busy() {
            context.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.asking_close = true;
        }
        // Kéo thả: file ảnh đĩa ở bước đầu, thư mục để lưu ở bước sau.
        if let Some(path) = context.input(|i| i.raw.dropped_files.first().and_then(|f| f.path.clone())) {
            match &self.stage {
                Stage::Choose if path.is_file() => self.source = Some(Source::Image(path)),
                Stage::DeepSetup if path.is_dir() => self.target = self.accept(path),
                Stage::List(list) if path.is_dir() && list.chosen.contains(&true) => {
                    if let Some(folder) = self.accept(path) {
                        self.save(context, folder);
                    }
                }
                _ => {}
            }
        }
        egui::CentralPanel::default().show(context, |ui| {
            ui.horizontal(|ui| {
                ui.heading(tr("Recover deleted files", "Khôi phục file đã xoá"));
                if let (Some(source), false) = (&self.source, matches!(self.stage, Stage::Choose)) {
                    ui.weak(source.name());
                }
                if let Stage::List(list) = &self.stage {
                    ui.weak(format!("{}, {} {}", list.result.scan.system, list.result.scan.found.len(), tr("deleted files found", "file đã xoá")));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button(tr("Another drive", "Ổ khác")).clicked() {
                            self.stage = Stage::Choose;
                        }
                    });
                }
            });
            if let Some(error) = &self.error {
                ui.add(egui::Label::new(RichText::new(error).color(FAILURE)).wrap());
            }
            ui.add_space(6.0);
            let mut next = None;
            let mut start_saving = false;
            match &mut self.stage {
                Stage::Choose => return self.choose(ui),
                Stage::DeepSetup => return self.deep_setup(ui),
                Stage::Scanning(progress, _) => {
                    let (done, total) = (progress.done.load(Ordering::Relaxed), progress.total.load(Ordering::Relaxed).max(1));
                    ui.label(tr("Reading the list of files of the drive...", "Đang đọc danh mục file của ổ đĩa..."));
                    ui.add(egui::ProgressBar::new(done as f32 / total as f32).fill(ACCENT).text(format!("{} {}", tr("found:", "đã thấy:"), progress.count.load(Ordering::Relaxed))));
                    if ui.button(tr("Cancel", "Huỷ")).clicked() {
                        progress.cancel();
                    }
                }
                Stage::List(list) => start_saving = list.show(ui),
                Stage::Saving(progress, ..) => {
                    let (done, total) = (progress.done.load(Ordering::Relaxed), progress.total.load(Ordering::Relaxed).max(1));
                    ui.label(tr("Saving...", "Đang lưu..."));
                    ui.add(egui::ProgressBar::new(done as f32 / total as f32).fill(ACCENT).text(format!("{} / {}", readable_size(done), readable_size(total))));
                    if ui.button(tr("Cancel", "Huỷ")).clicked() {
                        progress.cancel();
                    }
                }
                Stage::Saved(saved, _) => {
                    ui.label(RichText::new(format!("{} {}", tr("Files saved:", "Số file đã lưu:"), saved.done)).color(SUCCESS).strong());
                    ui.label(saved.folder.display().to_string());
                    if !saved.errors.is_empty() {
                        ui.colored_label(FAILURE, format!("{} {}", tr("Not saved:", "Không lưu được:"), saved.errors.len()));
                        egui::ScrollArea::vertical().max_height(ui.available_height() - 60.0).show(ui, |ui| saved.errors.iter().for_each(|e| drop(ui.add(egui::Label::new(e).wrap()))));
                    }
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.add(primary_button(tr("Open folder", "Mở thư mục"))).clicked() {
                            open_folder(&saved.folder);
                        }
                        if ui.button(tr("Back to the list", "Về danh sách")).clicked() {
                            next = Some(true);
                        }
                    });
                }
                Stage::Missing(download) => {
                    download.show(ui, tr("The deep scan needs", "Quét sâu cần"));
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if download.is_running() {
                            download.cancel_button(ui);
                        } else {
                            if ui.add(primary_button(tr("Download", "Tải về"))).clicked() {
                                download.start(context);
                            }
                            if ui.button(tr("Back", "Quay lại")).clicked() {
                                next = Some(false);
                            }
                        }
                    });
                }
                Stage::Deep(deep, started, tally) => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        let seconds = started.elapsed().as_secs();
                        ui.label(format!("{} {}:{:02}:{:02}", tr("PhotoRec is reading the drive.", "PhotoRec đang đọc ổ đĩa."), seconds / 3600, seconds / 60 % 60, seconds % 60));
                    });
                    ui.weak(format!("{} {}", tr("Read so far:", "Đã đọc:"), readable_size(deep.read_bytes())));
                    ui.add_space(6.0);
                    let count: usize = tally.kinds.values().sum();
                    ui.label(format!("{} {count}, {}", tr("Files found:", "Số file đã thấy:"), readable_size(tally.size)));
                    ui.horizontal_wrapped(|ui| tally.kinds.iter().for_each(|(kind, count)| drop(ui.label(format!("{kind}: {count}")))));
                    ui.add_space(8.0);
                    if ui.button(tr("Stop and keep what was found", "Dừng và giữ file đã thấy")).clicked() {
                        deep.stop();
                        let count = deep.arrange();
                        self.stage = Stage::DeepDone { count, folder: self.target.clone().unwrap_or_default(), error: None, stopped: true };
                    }
                }
                Stage::DeepDone { count, folder, error, stopped } => {
                    let title = if *stopped { tr("Stopped. Files found:", "Đã dừng. Số file đã thấy:") } else { tr("Finished. Files found:", "Xong. Số file đã thấy:") };
                    ui.label(RichText::new(format!("{title} {count}")).strong().color(if error.is_some() { FAILURE } else { SUCCESS }));
                    if let Some(error) = error {
                        ui.add(egui::Label::new(RichText::new(error.as_str()).color(FAILURE)).wrap());
                    }
                    ui.label(folder.display().to_string());
                    ui.add(egui::Label::new(RichText::new(tr("Files are sorted into folders by type. The names are numbers because the old names are gone.", "File được xếp vào thư mục theo loại. Tên là số vì tên cũ không còn.")).weak()).wrap());
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.add(primary_button(tr("Open folder", "Mở thư mục"))).clicked() {
                            open_folder(folder);
                        }
                        if ui.button(tr("Back", "Quay lại")).clicked() {
                            next = Some(false);
                        }
                    });
                }
            }
            if let Some(list) = next {
                self.target = None;
                self.stage = match std::mem::replace(&mut self.stage, Stage::Choose) {
                    Stage::Saved(_, old) if list => Stage::List(old),
                    _ => Stage::Choose,
                };
            }
            if start_saving {
                if let Some(folder) = self.ask_target() {
                    self.save(context, folder);
                }
            }
        });
        if self.asking_close {
            let (mut yes, mut no) = (false, false);
            egui::Modal::new(egui::Id::new("recover-close")).show(context, |ui| {
                ui.set_width(420.0);
                ui.heading(tr("Work is still running", "Vẫn còn việc đang chạy"));
                ui.label(tr("Files already saved are kept.", "Những file đã lưu vẫn còn."));
                ui.add_space(10.0);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    yes = ui.add(primary_button(tr("Stop and close", "Dừng và đóng"))).clicked();
                    no = ui.button(tr("Cancel", "Huỷ")).clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape));
                });
            });
            if yes {
                match &self.stage {
                    Stage::Scanning(progress, _) | Stage::Saving(progress, ..) => progress.cancel(),
                    _ => {}
                }
                self.allow_close = true;
                context.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            self.asking_close = !yes && !no;
        }
    }
}

impl Recover {
    fn save(&mut self, context: &egui::Context, folder: PathBuf) {
        let Stage::List(list) = std::mem::replace(&mut self.stage, Stage::Choose) else { return };
        let chosen: Vec<usize> = (0..list.chosen.len()).filter(|i| list.chosen[*i]).collect();
        let size: u64 = chosen.iter().map(|i| list.result.scan.found[*i].size).sum();
        if let Some(free) = fc_tools::system::free_space(&folder).filter(|free| *free < size) {
            self.error = Some(format!("{} {} / {}", tr("Not enough free space:", "Không đủ chỗ trống:"), readable_size(free), readable_size(size)));
            self.stage = Stage::List(list);
            return;
        }
        let progress = Arc::new(Progress::default());
        progress.total.store(size, Ordering::Relaxed);
        let (shared, result, keep) = (progress.clone(), list.result.clone(), list.keep_folders);
        let thread = work(context, move || Ok(save(&result, &chosen, folder, keep, &shared)));
        self.stage = Stage::Saving(progress, Some(thread), list);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_cover_the_usual_files() {
        assert!(in_kind(Kind::Pictures, "heic") && in_kind(Kind::Documents, "docx") && in_kind(Kind::Everything, "xyz") && !in_kind(Kind::Sounds, "mp4"));
    }

    #[test]
    fn the_source_drive_is_never_a_target() {
        let drive = |letter: &str| Source::Drive(Drive { letter: letter.into(), label: String::new(), system: String::new(), size: 0, removable: false, trims: false });
        let here = std::env::temp_dir();
        let letter = here.to_string_lossy()[..2].to_ascii_uppercase();
        assert!(drive(&letter).holds(&here) && drive(&letter).holds(&here.join("chưa có")));
        assert!(!Source::Image("a.dd".into()).holds(&here));
        assert!(!drive(&letter).holds(Path::new(r"\\may-khac\chung")));
    }
}
