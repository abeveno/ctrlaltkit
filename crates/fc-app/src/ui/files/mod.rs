//! Trình quản lý file hai khung, theo thói quen phím của Total Commander.

mod jobs;
mod pane;
mod remote;
mod search;
mod sync;

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::{Result, bail};
use eframe::egui::{self, Key, Modifiers, RichText};
use fc_capture::{output, tr};
use fc_files::extract::extract;
use fc_files::system::{Drive, drives};
use fc_files::{Choice, Item, compare, transfer};
use fc_model::paths::extension_of;
use fc_tools::output::readable_size;
use fc_view::Kind;
use fc_view::kind::by_name;
use serde::{Deserialize, Serialize};

use super::editor::canvas::Icons;
use super::home::launch_with;
use super::paste::PasteKey;
use super::remote::accounts::{self, Wants};
use super::remote::Accounts;
use super::tools::{finished, open, work};
use super::viewer::thumbs::Thumbs;
use super::viewer::view::{View, clean_inside, extract_one};
use super::viewer::{self, Mode, date, file_tools, save_json};
use super::{FAILURE, SUCCESS, file_name, fonts, primary_button, show_in_folder};
use crate::launch::{composed, is_video, launch};
use crate::selection::{Asked, open_command};
use jobs::Job;
use pane::{Dragged, Happened, Order, Pane, Place};

/// Cách bày, được nhớ lại cho lần sau.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Look {
    order: Order,
    reversed: bool,
    hidden: bool,
    thumbnails: bool,
    favorites: Vec<PathBuf>,
    tabs: [Vec<Place>; 2],
    active: [usize; 2],
    /// Phần bề ngang của khung trái.
    split: f32,
}

impl Default for Look {
    fn default() -> Look {
        Look { order: Order::Name, reversed: false, hidden: false, thumbnails: false, favorites: Vec::new(), tabs: Default::default(), active: [0; 2], split: 0.5 }
    }
}

fn look_path() -> Option<PathBuf> {
    Some(fc_model::settings::user_settings_path()?.with_file_name("Files.json"))
}

#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    Open,
    View,
    QuickView,
    Edit,
    Copy,
    Move,
    /// Thả vào thư mục này.
    Into(PathBuf),
    NewFolder,
    Delete,
    DeleteForever,
    Rename,
    RenameMany,
    Search,
    Synchronize,
    Pack,
    Unpack,
    ToClipboard,
    CutToClipboard,
    Paste,
    CopyPaths,
    Refresh,
    Swap,
    SameFolder,
    MarkAll,
    UnmarkAll,
    Invert,
    MarkBy(bool),
    MarkDifferent,
    Up,
    Back,
    Forward,
    NewTab,
    CloseTab,
    Hidden,
    Thumbnails,
    Filter,
    Sizes,
    Sort(Order),
    Go(PathBuf),
    /// Tới ổ đĩa hay thư mục trên máy này, dù đang ở đâu.
    Drive(PathBuf),
    /// Danh sách máy chủ.
    Servers,
    Connect(String),
    Disconnect,
    /// Quyền đọc, ghi, chạy của file trên máy chủ.
    Permissions,
    Terminal,
    Explorer,
    #[cfg(windows)]
    Properties,
    OtherPane,
    TypePath,
    Keys,
}

/// Những gì sẽ được chép hay chuyển.
#[derive(Clone)]
enum Source {
    Files(Vec<PathBuf>),
    Archive { file: PathBuf, members: Vec<Vec<String>>, password: String },
    Remote { server: String, items: Vec<Item> },
}

enum Dialog {
    /// `to`: máy chủ nhận, nếu không phải máy này.
    Transfer { source: Source, moving: bool, target: String, count: usize, to: Option<String> },
    Servers(accounts::Editor),
    /// Tạo thư mục, đổi tên, xoá, đổi quyền trên máy chủ.
    Remote(remote::Dialog),
    NewFolder(String),
    Delete { paths: Vec<PathBuf>, forever: bool },
    Rename { path: PathBuf, text: String },
    MarkBy { on: bool, pattern: String },
    Errors(Vec<String>),
    Renamer(super::rename::Renamer),
    Search(search::Search),
    Sync(sync::Sync),
    Busy,
    Keys,
}

/// Mở trình quản lý file. `places`: thư mục cho khung trái và phải, hoặc một file cần chỉ vào.
pub fn run(places: Vec<PathBuf>) -> ExitCode {
    clean_inside();
    super::open_window(tr("Files - Ctrl-Alt-Kit", "Quản lý file - Ctrl-Alt-Kit"), [1280.0, 820.0], move |context| Box::new(Manager::new(context, places)))
}

fn home() -> PathBuf {
    let variable = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    std::env::var_os(variable).map(PathBuf::from).filter(|p| p.is_dir()).unwrap_or_else(|| if cfg!(windows) { r"C:\".into() } else { "/".into() })
}

/// Thư mục gần nhất còn tồn tại.
fn existing(path: &Path) -> PathBuf {
    path.ancestors().find(|p| p.is_dir()).map_or_else(home, Path::to_owned)
}

/// "server:mã" của tài khoản đã lưu, hoặc "sftp://ai@đâu/thư mục".
fn address(accounts: &Accounts, text: &str) -> Option<String> {
    if !text.starts_with("server:") && !(text.contains("://") && fc_remote::Server::parse(text).is_some_and(|s| s.protocol.has_files())) {
        return None;
    }
    accounts.from_link(text)
}

struct Manager {
    panes: [Pane; 2],
    active: usize,
    look: Look,
    saved: Look,
    drives: Vec<Drive>,
    finding: Option<JoinHandle<Result<Vec<Drive>>>>,
    fonts: fonts::Fonts,
    icons: Icons,
    thumbs: Thumbs,
    jobs: Vec<Job>,
    dialog: Option<Dialog>,
    message: Option<(String, bool, Instant)>,
    /// Lần đổi tên hàng loạt vừa xong, hoàn tác được khi lời báo của nó còn hiện.
    renamed: Option<fc_files::rename::Done>,
    /// Xem nhanh: nội dung của mục ở con trỏ, hiện ở khung bên kia.
    quick: Option<Box<View>>,
    preferences: viewer::Preferences,
    paste: PasteKey,
    /// Những mục đã "cắt", chờ dán.
    cut: Vec<PathBuf>,
    opening: Option<JoinHandle<Result<PathBuf>>>,
    /// Trả lời như nhau cho mọi lần trùng tên sau.
    always: bool,
    allow_close: bool,
    title: String,
    asked: Asked,
    accounts: Arc<Accounts>,
    /// Việc ngắn trên máy chủ: tạo thư mục, đổi tên, xem quyền.
    small: Option<JoinHandle<Result<remote::Small>>>,
    edits: Arc<Mutex<Vec<remote::Edited>>>,
    /// Bản tải về chỉ để xem, và trình xem đang mở nó.
    viewed: Arc<Mutex<Vec<remote::Viewed>>>,
}

fn item_button(ui: &mut egui::Ui, text: &str, key: &str) -> bool {
    let clicked = ui.add(egui::Button::new(text).shortcut_text(key)).clicked();
    if clicked {
        ui.close_menu();
    }
    clicked
}

/// Menu chuột phải của một khung.
fn context_menu(ui: &mut egui::Ui, pane: &Pane) -> Option<Command> {
    let chosen = pane.here().chosen();
    let (real, far) = (pane.folder().is_some(), pane.server().is_some());
    let mut command = None;
    let mut entry = |ui: &mut egui::Ui, text: &str, key: &str, value: Command| {
        if item_button(ui, text, key) {
            command = Some(value);
        }
    };
    if !chosen.is_empty() {
        entry(ui, tr("Open", "Mở"), "Enter", Command::Open);
        entry(ui, tr("View", "Xem"), "F3", Command::View);
        if far {
            entry(ui, tr("Edit", "Sửa"), "F4", Command::Edit);
        }
        if real {
            entry(ui, tr("Edit", "Sửa"), "F4", Command::Edit);
            let files: Vec<PathBuf> = chosen.iter().map(|i| i.path.clone()).collect();
            ui.menu_button(tr("Tools", "Công cụ"), |ui| file_tools(ui, &files));
        }
        ui.separator();
        entry(ui, tr("Copy to the other side", "Chép sang khung kia"), "F5", Command::Copy);
        if far {
            entry(ui, tr("Move to the other side", "Chuyển sang khung kia"), "F6", Command::Move);
            entry(ui, tr("Rename", "Đổi tên"), "F2", Command::Rename);
            entry(ui, tr("Permissions...", "Quyền truy cập..."), "", Command::Permissions);
            entry(ui, tr("Delete for good", "Xoá hẳn"), "F8", Command::Delete);
            entry(ui, tr("Copy as path", "Chép đường dẫn"), "", Command::CopyPaths);
        }
        if real {
            entry(ui, tr("Move to the other side", "Chuyển sang khung kia"), "F6", Command::Move);
            entry(ui, tr("Rename", "Đổi tên"), "F2", Command::Rename);
            entry(ui, tr("Delete", "Xoá"), "F8", Command::Delete);
            ui.separator();
            entry(ui, tr("Copy", "Chép"), "Ctrl+C", Command::ToClipboard);
            entry(ui, tr("Cut", "Cắt"), "Ctrl+X", Command::CutToClipboard);
            entry(ui, tr("Copy as path", "Chép đường dẫn"), "", Command::CopyPaths);
        }
    }
    if far {
        entry(ui, tr("Paste", "Dán"), "Ctrl+V", Command::Paste);
        entry(ui, tr("New folder", "Thư mục mới"), "F7", Command::NewFolder);
        entry(ui, tr("Open a terminal here", "Mở cửa sổ dòng lệnh ở đây"), "", Command::Terminal);
        entry(ui, tr("Disconnect", "Ngắt"), "", Command::Disconnect);
    }
    if real {
        entry(ui, tr("Paste", "Dán"), "Ctrl+V", Command::Paste);
        ui.separator();
        entry(ui, tr("New folder", "Thư mục mới"), "F7", Command::NewFolder);
        entry(ui, tr("Open a terminal here", "Mở cửa sổ dòng lệnh ở đây"), "", Command::Terminal);
        entry(ui, tr("Show in Explorer", "Hiện trong Explorer"), "", Command::Explorer);
        #[cfg(windows)]
        entry(ui, tr("Properties", "Thuộc tính"), "Alt+Enter", Command::Properties);
    }
    command
}

impl Manager {
    fn new(context: &egui::Context, places: Vec<PathBuf>) -> Manager {
        let text = look_path().and_then(|p| std::fs::read_to_string(p).ok());
        let mut look: Look = text.and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        look.split = look.split.clamp(0.15, 0.85);
        let accounts = Accounts::open(context);
        let fallback = look.tabs.clone();
        let mut panes = [0, 1].map(|side| {
            let mut places = fallback[side].clone();
            // Máy chủ thì không tự nối lại: nó có thể hỏi mật khẩu ngay khi vừa mở cửa sổ.
            places.iter_mut().for_each(|p| *p = Place::Folder(if matches!(p, Place::Remote { .. }) { home() } else { existing(&p.path()) }));
            if places.is_empty() {
                places.push(Place::Folder(home()));
            }
            Pane::new(context, places, look.active[side], look.order, look.reversed, &accounts)
        });
        for (pane, place) in panes.iter_mut().zip(places) {
            if let Some(server) = place.to_str().and_then(|p| address(&accounts, p)) {
                pane.tab().go(context, Place::Remote { server, path: String::new() }, None);
                continue;
            }
            let (folder, file) = if place.is_dir() { (place, None) } else { (existing(&place), Some(place).filter(|p| p.exists())) };
            if let Some(file) = &file {
                pane.tab().select(file);
            }
            pane.tab().go(context, Place::Folder(folder), file);
        }
        let mut manager = Manager {
            panes,
            active: 0,
            saved: look.clone(),
            look,
            drives: Vec::new(),
            finding: Some(work(context, || Ok(drives()))),
            fonts: fonts::Fonts::install_with_bold(context),
            icons: Icons::default(),
            thumbs: Thumbs::new(context),
            jobs: Vec::new(),
            dialog: None,
            message: None,
            renamed: None,
            quick: None,
            preferences: viewer::Preferences::load(),
            paste: PasteKey::default(),
            cut: Vec::new(),
            opening: None,
            always: false,
            allow_close: false,
            title: String::new(),
            asked: Asked::new(context),
            accounts,
            small: None,
            edits: Arc::default(),
            viewed: Arc::default(),
        };
        if let Some((text, good)) = super::rename::recovered() {
            manager.tell(text, !good);
        }
        manager
    }

    fn pane(&mut self) -> &mut Pane {
        &mut self.panes[self.active]
    }

    fn other(&self) -> &Pane {
        &self.panes[1 - self.active]
    }

    fn tell(&mut self, text: impl Into<String>, error: bool) {
        self.renamed = None;
        self.message = Some((text.into(), error, Instant::now()));
    }

    fn report(&mut self, result: Result<()>) {
        if let Err(error) = result {
            self.tell(format!("{error:#}"), true);
        }
    }

    fn refresh(&mut self, context: &egui::Context) {
        for pane in &mut self.panes {
            pane.tab().refresh(context);
        }
    }

    fn release(&mut self) {
        self.panes.iter_mut().flat_map(|p| &mut p.tabs).for_each(|t| t.release());
    }

    /// Đường dẫn của những mục được chọn; `None` và báo lỗi nếu đang ở trong file nén.
    fn chosen_paths(&mut self) -> Option<Vec<PathBuf>> {
        if self.pane().folder().is_none() {
            if self.pane().server().is_some() {
                self.tell(tr("This works with files on this computer. Copy them here first (F5).", "Việc này làm với file trên máy này. Hãy chép về trước (F5)."), true);
                return None;
            }
            self.tell(tr("Files inside an archive cannot be changed here. Copy them out first (F5).", "Không sửa được file ngay trong file nén. Hãy chép ra trước (F5)."), true);
            return None;
        }
        let paths: Vec<PathBuf> = self.pane().here().chosen().into_iter().map(|i| i.path).collect();
        (!paths.is_empty()).then_some(paths)
    }

    fn start(&mut self, context: &egui::Context, title: String, work: impl FnOnce(&transfer::Progress, transfer::Ask) -> transfer::Report + Send + 'static) {
        self.always = false;
        self.jobs.push(Job::start(context, title, work));
    }

    fn open(&mut self, context: &egui::Context) {
        let Some(item) = self.pane().here().current().cloned() else {
            self.pane().tab().up(context);
            return;
        };
        let place = self.pane().here().place.clone();
        match place {
            Place::Archive { file, mut inside } if item.folder => {
                inside.push(item.name);
                self.pane().tab().go(context, Place::Archive { file, inside }, None);
            }
            Place::Archive { .. } => self.extract_to_view(context, &item),
            Place::Remote { .. } => {}
            Place::Folder(_) if item.folder => self.pane().tab().go(context, Place::Folder(item.path), None),
            // Sách EPUB, CBZ cũng là file nén nhưng người ta muốn đọc chứ không muốn mở ruột ra.
            Place::Folder(_) if by_name(&item.path) == Some(Kind::Archive) => self.pane().tab().go(context, Place::Archive { file: item.path, inside: Vec::new() }, None),
            Place::Folder(_) => open(&item.path),
        }
    }

    fn extract_to_view(&mut self, context: &egui::Context, item: &Item) {
        let tab = self.panes[self.active].here();
        if let (Place::Archive { file, .. }, Some(member), None) = (&tab.place, tab.member(item), &self.opening) {
            let (file, password) = (file.clone(), tab.password.clone());
            self.opening = Some(work(context, move || extract_one(&file, &member, &password)));
        }
    }

    fn transfer(&mut self, context: &egui::Context, moving: bool, given: Option<Source>, into: Option<Place>) {
        let tab = self.panes[self.active].here();
        let source = match (&tab.place, given) {
            (_, Some(source)) => source,
            (Place::Remote { server, .. }, None) => Source::Remote { server: server.clone(), items: tab.chosen() },
            (Place::Folder(_), None) => Source::Files(tab.chosen().into_iter().map(|i| i.path).collect()),
            (Place::Archive { file, .. }, None) => {
                if moving {
                    self.chosen_paths();
                    return;
                }
                Source::Archive { file: file.clone(), members: tab.chosen().iter().filter_map(|i| tab.member(i)).collect(), password: tab.password.clone() }
            }
        };
        let count = match &source {
            Source::Files(files) => files.len(),
            Source::Archive { members, .. } => members.len(),
            Source::Remote { items, .. } => items.len(),
        };
        if count == 0 {
            return;
        }
        let place = into.unwrap_or_else(|| self.other().here().place.clone());
        if let Place::Remote { server, path } = place {
            if matches!(source, Source::Archive { .. }) {
                self.start_remote(context, source, moving, "/", count, Some(server));
                return;
            }
            let target = format!("{}/", path.trim_end_matches('/'));
            self.dialog = Some(Dialog::Transfer { source, moving, target, count, to: Some(server) });
            return;
        }
        let Place::Folder(folder) = place else {
            self.tell(tr("Files cannot be put into an archive here. Use Pack instead.", "Không bỏ được file vào file nén ở đây. Hãy dùng Nén."), true);
            return;
        };
        let end = if cfg!(windows) { "\\" } else { "/" };
        let mut target = folder.display().to_string();
        if !target.ends_with(end) {
            target += end;
        }
        self.dialog = Some(Dialog::Transfer { source, moving, target, count, to: None });
    }

    /// Hiểu đường dẫn đích: kết thúc bằng dấu gạch, hoặc là thư mục có sẵn, thì là thư mục; còn lại là tên mới của một mục.
    fn start_transfer(&mut self, context: &egui::Context, source: Source, moving: bool, target: &str, count: usize, to: Option<String>) {
        let target = target.trim().trim_matches('"');
        if to.is_some() || matches!(source, Source::Remote { .. }) {
            self.start_remote(context, source, moving, target, count, to);
            return;
        }
        let Some((folder, name)) = self.local_target(target, count) else { return };
        let verb = if moving { tr("Moving to", "Đang chuyển tới") } else { tr("Copying to", "Đang chép tới") };
        let title = format!("{verb} {}", folder.display());
        self.pane().tab().clear_marks();
        if moving {
            self.release();
        }
        self.start(context, title, move |progress, ask| match source {
            Source::Files(files) if moving => fc_files::move_to(&files, &folder, name.as_deref(), progress, ask),
            Source::Files(files) => fc_files::copy(&files, &folder, name.as_deref(), progress, ask),
            Source::Archive { file, members, password } => extract(&file, &members, &password, &folder, progress, ask),
            Source::Remote { .. } => transfer::Report::default(),
        });
    }

    /// Thư mục đích trên máy này, và tên mới nếu chỉ chép một mục.
    fn local_target(&mut self, target: &str, count: usize) -> Option<(PathBuf, Option<String>)> {
        let base = self.pane().folder().map(Path::to_owned).unwrap_or_default();
        let path = base.join(target);
        if target.is_empty() || !path.is_absolute() {
            self.tell(tr("Type the target folder.", "Hãy gõ thư mục đích."), true);
            return None;
        }
        let folder = target.ends_with(['\\', '/']) || count > 1 || path.is_dir();
        Some(match (folder, path.parent()) {
            (false, Some(parent)) => (parent.to_owned(), path.file_name().map(|n| n.to_string_lossy().into_owned())),
            _ => (path, None),
        })
    }

    fn paste(&mut self, context: &egui::Context) {
        let Some(folder) = self.pane().folder().map(Path::to_owned) else { return };
        let files = output::clipboard_files();
        if files.is_empty() {
            // Chỉ có ảnh trong clipboard: lưu thành file, như các trình quản lý file mới hay làm.
            if let Some(image) = output::clipboard_image() {
                let path = fc_tools::output::unused(folder.join(format!("{}.png", tr("Pasted picture", "Ảnh đã dán"))));
                let result = output::save(&image, &path, 92);
                self.pane().tab().select(&path);
                self.report(result);
                self.refresh(context);
            }
            return;
        }
        let moving = !self.cut.is_empty() && self.cut == files;
        self.cut.clear();
        self.start_transfer(context, Source::Files(files), moving, &format!("{}{}", folder.display(), std::path::MAIN_SEPARATOR), 2, None);
    }

    fn run(&mut self, context: &egui::Context, command: Command) {
        if self.run_remote(context, &command) {
            return;
        }
        match command {
            Command::Open => self.open(context),
            Command::View => {
                let tab = self.pane().here();
                let chosen = tab.chosen();
                if matches!(tab.place, Place::Archive { .. }) {
                    if let Some(item) = chosen.first().filter(|i| !i.folder) {
                        self.extract_to_view(context, item);
                    }
                } else if !chosen.is_empty() {
                    let paths: Vec<PathBuf> = chosen.into_iter().map(|i| i.path).collect();
                    // Một file thì trình xem tự lật qua cả thư mục.
                    self.report(launch_with(&["--view"], &paths));
                }
            }
            Command::QuickView => {
                self.quick = if self.quick.is_some() { None } else { Some(Box::new(View::new(context))) };
            }
            Command::Edit => {
                let Some(paths) = self.chosen_paths() else { return };
                for path in paths.iter().filter(|p| p.is_file()).take(8) {
                    let image = ["png", "jpg", "jpeg", "webp", "bmp", "tif", "tiff"].contains(&extension_of(path).as_str());
                    let result = if image {
                        launch([Path::new("--edit"), path])
                    } else if is_video(path) {
                        launch([Path::new("--edit-video"), path])
                    } else {
                        edit_text(path)
                    };
                    self.report(result);
                }
            }
            Command::Copy => self.transfer(context, false, None, None),
            Command::Move => self.transfer(context, true, None, None),
            Command::Into(_) => {}
            Command::NewFolder => {
                if self.pane().folder().is_some() {
                    self.dialog = Some(Dialog::NewFolder(String::new()));
                }
            }
            Command::Delete | Command::DeleteForever => {
                if let Some(paths) = self.chosen_paths() {
                    self.dialog = Some(Dialog::Delete { paths, forever: command == Command::DeleteForever });
                }
            }
            Command::Rename => {
                let marked = self.pane().here().chosen().len() > 1;
                if marked {
                    self.run(context, Command::RenameMany);
                } else if let Some(path) = self.chosen_paths().and_then(|mut p| p.pop()) {
                    self.dialog = Some(Dialog::Rename { text: file_name(&path), path });
                }
            }
            Command::RenameMany => {
                if let Some(paths) = self.chosen_paths() {
                    self.dialog = Some(Dialog::Renamer(super::rename::Renamer::new(paths)));
                }
            }
            Command::Search => {
                if let Some(folder) = self.pane().folder() {
                    self.dialog = Some(Dialog::Search(search::Search::new(folder)));
                }
            }
            Command::Synchronize => {
                let sides = [0, 1].map(|i| self.panes[i].folder().map(Path::to_owned));
                match sides {
                    [Some(left), Some(right)] if !transfer::same_place(&left, &right) => self.dialog = Some(Dialog::Sync(sync::Sync::new(&left, &right))),
                    _ => self.tell(tr("Open a different folder on each side first.", "Hãy mở hai thư mục khác nhau ở hai khung trước."), true),
                }
            }
            Command::Pack => {
                if let Some(paths) = self.chosen_paths() {
                    self.report(launch_with(&["--tool", "compress"], &paths));
                }
            }
            Command::Unpack => {
                let archives: Vec<PathBuf> = self.pane().here().chosen().into_iter().map(|i| i.path).filter(|p| by_name(p) == Some(Kind::Archive)).collect();
                match (archives.first().cloned(), self.pane().folder().is_some()) {
                    (Some(file), true) if archives.len() == 1 => {
                        let stem = file.file_stem().unwrap_or_default().to_string_lossy().into_owned();
                        let Some(folder) = self.other().folder().map(|f| f.join(stem)) else { return };
                        let target = format!("{}{}", folder.display(), std::path::MAIN_SEPARATOR);
                        self.dialog = Some(Dialog::Transfer { source: Source::Archive { file, members: Vec::new(), password: String::new() }, moving: false, target, count: 2, to: None });
                    }
                    (Some(_), true) => self.report(launch_with(&["--tool", "unpack"], &archives)),
                    _ => self.tell(tr("Choose an archive first.", "Hãy chọn một file nén trước."), true),
                }
            }
            Command::ToClipboard | Command::CutToClipboard => {
                if let Some(paths) = self.chosen_paths() {
                    let result = fc_engine::platform::copy_files_to_clipboard(&paths);
                    let count = paths.len();
                    self.cut = if command == Command::CutToClipboard { paths } else { Vec::new() };
                    match result {
                        Ok(()) if self.cut.is_empty() => self.tell(format!("{} {count}", tr("Copied:", "Đã chép:")), false),
                        Ok(()) => self.tell(tr("Cut. Press Ctrl+V in the target folder.", "Đã cắt. Bấm Ctrl+V ở thư mục đích."), false),
                        Err(error) => self.report(Err(error)),
                    }
                }
            }
            Command::Paste => self.paste(context),
            Command::CopyPaths => {
                let paths: Vec<String> = self.pane().here().chosen().iter().map(|i| i.path.display().to_string()).collect();
                self.report(output::copy_text(&paths.join("\r\n")));
                self.tell(tr("Copied", "Đã chép"), false);
            }
            Command::Refresh => {
                self.finding = Some(work(context, || Ok(drives())));
                self.thumbs.clear();
                self.release();
                self.refresh(context);
            }
            Command::Swap => self.panes.swap(0, 1),
            Command::SameFolder => {
                let place = self.pane().here().place.clone();
                self.panes[1 - self.active].tab().go(context, place, None);
            }
            Command::MarkAll => self.pane().tab().mark("", true, true),
            Command::UnmarkAll => self.pane().tab().clear_marks(),
            Command::Invert => self.pane().tab().invert(),
            Command::MarkBy(on) => self.dialog = Some(Dialog::MarkBy { on, pattern: "*.".into() }),
            Command::MarkDifferent => self.mark_different(),
            Command::Up => self.pane().tab().up(context),
            Command::Back => self.pane().tab().step(context, false),
            Command::Forward => self.pane().tab().step(context, true),
            Command::NewTab => self.pane().add_tab(context),
            Command::CloseTab => {
                let index = self.pane().active;
                self.pane().close_tab(index);
            }
            Command::Hidden => {
                self.look.hidden ^= true;
                let hidden = self.look.hidden;
                self.panes.iter_mut().for_each(|p| p.tab().arrange(hidden));
            }
            Command::Thumbnails => self.look.thumbnails ^= true,
            Command::Filter => self.pane().tab().filter = Some(String::new()),
            Command::Sizes => self.pane().tab().count_sizes(context, true),
            Command::Sort(order) => {
                (self.look.order, self.look.reversed) = (order, matches!(order, Order::Size | Order::Modified));
                let (reversed, hidden) = (self.look.reversed, self.look.hidden);
                let tab = self.pane().tab();
                (tab.order, tab.reversed) = (order, reversed);
                tab.arrange(hidden);
            }
            Command::Go(path) => self.go(context, path),
            Command::Drive(path) => self.pane().tab().go(context, Place::Folder(path), None),
            Command::Servers => self.dialog = Some(Dialog::Servers(accounts::Editor::new(&self.accounts, Wants::Files))),
            Command::Connect(server) => self.connect(context, server),
            Command::Disconnect => self.disconnect(context),
            Command::Permissions => {}
            Command::Terminal => {
                if let Some(folder) = self.pane().folder().map(Path::to_owned) {
                    self.report(open_terminal(&folder));
                }
            }
            Command::Explorer => {
                let path = self.pane().here().current().map(|i| i.path.clone()).or_else(|| self.pane().folder().map(Path::to_owned));
                path.inspect(|p| show_in_folder(p));
            }
            #[cfg(windows)]
            Command::Properties => {
                if let Some(path) = self.pane().here().current().map(|i| i.path.clone()) {
                    use windows::Win32::UI::Shell::{SHOP_FILEPATH, SHObjectProperties};
                    use windows::core::HSTRING;
                    let _ = unsafe { SHObjectProperties(None, SHOP_FILEPATH, &HSTRING::from(path.as_path()), None) };
                }
            }
            Command::OtherPane => self.active = 1 - self.active,
            Command::TypePath => {
                let path = self.pane().here().place.path().display().to_string();
                self.pane().typing = Some(path);
            }
            Command::Keys => self.dialog = Some(Dialog::Keys),
        }
    }

    fn go(&mut self, context: &egui::Context, path: PathBuf) {
        // Đường dẫn gõ vào có thể chứa biến như %APPDATA%.
        let text = path.display().to_string();
        if let Some(server) = address(&self.accounts, &text) {
            self.connect(context, server);
            return;
        }
        let expanded = text.split('%').enumerate().map(|(i, part)| if i % 2 == 1 { std::env::var(part).unwrap_or_else(|_| format!("%{part}%")) } else { part.to_owned() }).collect::<String>();
        let path = if text.matches('%').count() % 2 == 0 { PathBuf::from(expanded) } else { path };
        // Các phần của đường dẫn bên trong một file nén.
        let here = self.pane().here().place.clone();
        if let Place::Archive { file, .. } = here {
            if let Ok(inside) = path.strip_prefix(&file) {
                let inside = inside.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
                self.pane().tab().go(context, Place::Archive { file, inside }, None);
                return;
            }
        }
        if path.is_file() {
            let folder = existing(&path);
            self.pane().tab().go(context, Place::Folder(folder), Some(path));
        } else {
            self.pane().tab().go(context, Place::Folder(path), None);
        }
    }

    /// Đánh dấu ở mỗi khung những file mà khung kia không có hoặc có bản cũ hơn.
    fn mark_different(&mut self) {
        // Ổ của Linux coi "A.txt" và "a.txt" là hai file.
        let folds = self.panes.iter().any(|p| p.folder().is_none_or(transfer::folds_case));
        let items = [0, 1].map(|i| self.panes[i].here().items().filter(|i| !i.folder).cloned().collect::<Vec<Item>>());
        for side in 0..2 {
            let other = &items[1 - side];
            let twin = |a: &str, b: &str| if folds { a.eq_ignore_ascii_case(b) } else { a == b };
            let different = items[side].iter().filter(|a| {
                let twin = other.iter().find(|b| twin(&b.name, &a.name));
                twin.is_none_or(|b| a.modified.zip(b.modified).is_some_and(|(a, b)| a > b + Duration::from_secs(2)) || a.modified == b.modified && a.size != b.size)
            });
            let paths: Vec<PathBuf> = different.map(|i| i.path.clone()).collect();
            self.panes[side].tab().mark_only(paths);
        }
    }

    fn keys(&mut self, context: &egui::Context) {
        let (none, command, shift, alt) = (Modifiers::NONE, Modifiers::COMMAND, Modifiers::SHIFT, Modifiers::ALT);
        let table = [
            (alt, Key::F5, Command::Pack),
            (alt, Key::F9, Command::Unpack),
            (alt, Key::F7, Command::Search),
            (command, Key::F, Command::Servers),
            (alt, Key::ArrowLeft, Command::Back),
            (alt, Key::ArrowRight, Command::Forward),
            (alt, Key::ArrowUp, Command::Up),
            (command, Key::PageUp, Command::Up),
            #[cfg(windows)]
            (alt, Key::Enter, Command::Properties),
            (shift, Key::Delete, Command::DeleteForever),
            (shift, Key::F8, Command::DeleteForever),
            (shift, Key::F6, Command::Rename),
            (command, Key::Q, Command::QuickView),
            (command, Key::R, Command::Refresh),
            (command, Key::U, Command::Swap),
            (command, Key::E, Command::SameFolder),
            (command, Key::M, Command::RenameMany),
            (command, Key::A, Command::MarkAll),
            (command, Key::T, Command::NewTab),
            (command, Key::W, Command::CloseTab),
            (command, Key::H, Command::Hidden),
            (command, Key::S, Command::Filter),
            (command, Key::L, Command::TypePath),
            (command | shift, Key::F1, Command::Thumbnails),
            (command, Key::F3, Command::Sort(Order::Name)),
            (command, Key::F4, Command::Sort(Order::Extension)),
            (command, Key::F5, Command::Sort(Order::Modified)),
            (command, Key::F6, Command::Sort(Order::Size)),
            (none, Key::Enter, Command::Open),
            (none, Key::Tab, Command::OtherPane),
            (none, Key::F1, Command::Keys),
            (none, Key::F2, Command::Rename),
            (none, Key::F3, Command::View),
            (none, Key::F4, Command::Edit),
            (none, Key::F5, Command::Copy),
            (none, Key::F6, Command::Move),
            (none, Key::F7, Command::NewFolder),
            (none, Key::F8, Command::Delete),
            (none, Key::Delete, Command::Delete),
        ];
        // So phím bổ trợ đúng từng cái: F5 trần không được ăn mất Alt+F5.
        let pressed: Vec<Command> = table.into_iter().filter(|(modifiers, key, _)| context.input_mut(|i| i.modifiers.matches_exact(*modifiers) && i.consume_key(*modifiers, *key))).map(|(.., c)| c).collect();
        for command in pressed {
            self.run(context, command);
        }
        let events = context.input(|i| i.events.clone());
        for event in events {
            match event {
                egui::Event::Copy => self.run(context, Command::ToClipboard),
                egui::Event::Cut => self.run(context, Command::CutToClipboard),
                _ => {}
            }
        }
        if self.paste.pressed(context).is_some() {
            self.paste(context);
        }
    }

    fn poll(&mut self, context: &egui::Context) {
        if let Some(Ok(drives)) = finished(&mut self.finding) {
            self.drives = drives;
        }
        self.poll_remote(context);
        match finished(&mut self.opening) {
            Some(Ok(path)) => self.report(launch([Path::new("--view"), &path])),
            Some(Err(error)) => self.report(Err(error)),
            None => {}
        }
        let mut done = Vec::new();
        self.jobs.retain_mut(|job| match job.poll() {
            Some(report) => {
                done.push(report);
                false
            }
            None => true,
        });
        if !done.is_empty() {
            self.refresh(context);
            let mut errors = Vec::new();
            for report in done {
                let mut text = if report.canceled { tr("Stopped.", "Đã dừng.").to_owned() } else { format!("{} {}", tr("Done:", "Xong:"), report.done) };
                if report.skipped > 0 {
                    text += &format!(", {} {}", tr("skipped", "bỏ qua"), report.skipped);
                }
                self.tell(text, false);
                errors.extend(report.errors);
            }
            if !errors.is_empty() {
                self.dialog = Some(Dialog::Errors(errors));
            }
        }
        if !self.jobs.is_empty() {
            context.request_repaint_after(Duration::from_millis(100));
        }
        for pane in &mut self.panes {
            pane.keep_up(context);
        }
        context.request_repaint_after(Duration::from_millis(800));
    }

    fn menu(&mut self, ui: &mut egui::Ui) -> Option<Command> {
        let command = std::cell::Cell::new(None);
        let entry = |ui: &mut egui::Ui, text: &str, key: &str, value: Command| {
            if item_button(ui, text, key) {
                command.set(Some(value));
            }
        };
        egui::menu::bar(ui, |ui| {
            ui.menu_button(tr("File", "File"), |ui| {
                entry(ui, tr("View", "Xem"), "F3", Command::View);
                entry(ui, tr("Quick view in the other pane", "Xem nhanh ở khung kia"), "Ctrl+Q", Command::QuickView);
                entry(ui, tr("Edit", "Sửa"), "F4", Command::Edit);
                ui.separator();
                entry(ui, tr("Copy to the other side", "Chép sang khung kia"), "F5", Command::Copy);
                entry(ui, tr("Move to the other side", "Chuyển sang khung kia"), "F6", Command::Move);
                entry(ui, tr("New folder", "Thư mục mới"), "F7", Command::NewFolder);
                entry(ui, tr("Rename", "Đổi tên"), "F2", Command::Rename);
                entry(ui, tr("Rename many files", "Đổi tên hàng loạt"), "Ctrl+M", Command::RenameMany);
                entry(ui, tr("Delete", "Xoá"), "F8", Command::Delete);
                entry(ui, tr("Delete for good", "Xoá hẳn"), "Shift+Delete", Command::DeleteForever);
                ui.separator();
                entry(ui, tr("Pack...", "Nén..."), "Alt+F5", Command::Pack);
                entry(ui, tr("Unpack...", "Giải nén..."), "Alt+F9", Command::Unpack);
                #[cfg(windows)]
                entry(ui, tr("Properties", "Thuộc tính"), "Alt+Enter", Command::Properties);
            });
            ui.menu_button(tr("Mark", "Chọn"), |ui| {
                entry(ui, tr("Mark by name...", "Chọn theo tên..."), "+", Command::MarkBy(true));
                entry(ui, tr("Unmark by name...", "Bỏ chọn theo tên..."), "−", Command::MarkBy(false));
                entry(ui, tr("Mark everything", "Chọn hết"), "Ctrl+A", Command::MarkAll);
                entry(ui, tr("Unmark everything", "Bỏ chọn hết"), "", Command::UnmarkAll);
                entry(ui, tr("Invert the marks", "Đảo lựa chọn"), "*", Command::Invert);
                entry(ui, tr("Mark newer and missing files", "Chọn file mới hơn hoặc bên kia không có"), "", Command::MarkDifferent);
                ui.separator();
                entry(ui, tr("Copy as path", "Chép đường dẫn"), "", Command::CopyPaths);
            });
            ui.menu_button(tr("Commands", "Lệnh"), |ui| {
                entry(ui, tr("Find files...", "Tìm file..."), "Alt+F7", Command::Search);
                entry(ui, tr("Compare and synchronize folders", "So sánh và đồng bộ hai thư mục"), "", Command::Synchronize);
                entry(ui, tr("Count folder sizes", "Đếm dung lượng thư mục"), "", Command::Sizes);
                entry(ui, tr("Swap the panes", "Đổi chỗ hai khung"), "Ctrl+U", Command::Swap);
                entry(ui, tr("Same folder on the other side", "Mở cùng thư mục ở khung kia"), "Ctrl+E", Command::SameFolder);
                entry(ui, tr("Open a terminal here", "Mở cửa sổ dòng lệnh ở đây"), "", Command::Terminal);
                entry(ui, tr("Show in Explorer", "Hiện trong Explorer"), "", Command::Explorer);
                entry(ui, tr("Refresh", "Làm mới"), "Ctrl+R", Command::Refresh);
            });
            ui.menu_button(tr("Servers", "Máy chủ"), |ui| {
                entry(ui, tr("Servers and accounts...", "Máy chủ và tài khoản..."), "Ctrl+F", Command::Servers);
                let far = self.panes[self.active].server().is_some();
                if far {
                    entry(ui, tr("Permissions...", "Quyền truy cập..."), "", Command::Permissions);
                    entry(ui, tr("Disconnect", "Ngắt"), "", Command::Disconnect);
                }
                let saved: Vec<_> = self.accounts.saved().into_iter().filter(|s| s.protocol.has_files()).collect();
                if !saved.is_empty() {
                    ui.separator();
                }
                for server in saved.into_iter().take(20) {
                    entry(ui, &server.title(), "", Command::Connect(server.id.clone()));
                }
            });
            ui.menu_button(tr("View", "Xem"), |ui| {
                let (mut thumbnails, mut hidden) = (self.look.thumbnails, self.look.hidden);
                if ui.checkbox(&mut thumbnails, format!("{}  (Ctrl+Shift+F1)", tr("Thumbnails", "Ảnh thu nhỏ"))).clicked() {
                    self.look.thumbnails = thumbnails;
                }
                if ui.checkbox(&mut hidden, format!("{}  (Ctrl+H)", tr("Hidden files", "File ẩn"))).clicked() {
                    self.look.hidden = hidden;
                    self.panes.iter_mut().for_each(|p| p.tab().arrange(hidden));
                }
                entry(ui, tr("Filter", "Lọc"), "Ctrl+S", Command::Filter);
                ui.separator();
                entry(ui, tr("Sort by name", "Sắp theo tên"), "Ctrl+F3", Command::Sort(Order::Name));
                entry(ui, tr("Sort by type", "Sắp theo loại"), "Ctrl+F4", Command::Sort(Order::Extension));
                entry(ui, tr("Sort by date", "Sắp theo ngày"), "Ctrl+F5", Command::Sort(Order::Modified));
                entry(ui, tr("Sort by size", "Sắp theo dung lượng"), "Ctrl+F6", Command::Sort(Order::Size));
                ui.separator();
                entry(ui, tr("New tab", "Tab mới"), "Ctrl+T", Command::NewTab);
                entry(ui, tr("Close this tab", "Đóng tab này"), "Ctrl+W", Command::CloseTab);
            });
            ui.menu_button(format!("★ {}", tr("Favorites", "Hay dùng")), |ui| {
                let here = self.panes[self.active].folder().map(Path::to_owned);
                let mut removed = None;
                for (index, folder) in self.look.favorites.iter().enumerate() {
                    ui.horizontal(|ui| {
                        if ui.button(folder.display().to_string()).clicked() {
                            command.set(Some(Command::Drive(folder.clone())));
                            ui.close_menu();
                        }
                        if ui.small_button("×").on_hover_text(tr("Remove from the list", "Bỏ khỏi danh sách")).clicked() {
                            removed = Some(index);
                        }
                    });
                }
                if let Some(index) = removed {
                    self.look.favorites.remove(index);
                }
                if let Some(folder) = here.filter(|h| !self.look.favorites.contains(h)) {
                    if ui.button(format!("+ {}", tr("Add this folder", "Thêm thư mục này"))).clicked() {
                        self.look.favorites.push(folder);
                    }
                }
            });
            if ui.button(tr("Keys", "Phím tắt")).clicked() {
                command.set(Some(Command::Keys));
            }
        });
        command.into_inner()
    }

    /// Hàng nút phím chức năng ở đáy cửa sổ.
    fn function_bar(ui: &mut egui::Ui) -> Option<Command> {
        let buttons = [
            ("F3", tr("View", "Xem"), Command::View),
            ("F4", tr("Edit", "Sửa"), Command::Edit),
            ("F5", tr("Copy", "Chép"), Command::Copy),
            ("F6", tr("Move", "Chuyển"), Command::Move),
            ("F7", tr("New folder", "Thư mục mới"), Command::NewFolder),
            ("F8", tr("Delete", "Xoá"), Command::Delete),
            ("Ctrl+Q", tr("Quick view", "Xem nhanh"), Command::QuickView),
            ("Alt+F7", tr("Find", "Tìm"), Command::Search),
        ];
        let mut command = None;
        ui.columns(buttons.len(), |columns| {
            for (ui, (key, text, value)) in columns.iter_mut().zip(buttons) {
                let size = [ui.available_width(), 26.0];
                if ui.add_sized(size, egui::Button::new(format!("{key}  {text}")).truncate()).clicked() {
                    command = Some(value);
                }
            }
        });
        command
    }

    fn jobs_panel(&mut self, context: &egui::Context) {
        if self.jobs.is_empty() && self.message.is_none() {
            return;
        }
        egui::TopBottomPanel::bottom("jobs").show(context, |ui| {
            for job in &mut self.jobs {
                let share = job.progress.share();
                ui.horizontal(|ui| {
                    if ui.button(tr("Stop", "Dừng")).clicked() {
                        job.progress.cancel();
                        if let Some(question) = job.question.take() {
                            question.answer(Choice::Cancel, true);
                        }
                    }
                    let done = job.progress.done.load(std::sync::atomic::Ordering::Relaxed);
                    let total = job.progress.total.load(std::sync::atomic::Ordering::Relaxed);
                    let speed = done as f64 / job.started.elapsed().as_secs_f64().max(0.5);
                    let bar = egui::ProgressBar::new(share).desired_width(220.0).text(format!("{:.0}%", share * 100.0));
                    ui.add(bar);
                    // Việc xoá đếm theo số mục chứ không theo byte.
                    if total > 10_000 {
                        ui.label(format!("{} / {}, {}/s", readable_size(done), readable_size(total), readable_size(speed as u64)));
                    }
                    ui.label(&job.title);
                    ui.add(egui::Label::new(RichText::new(file_name(&job.progress.current())).weak()).truncate());
                });
            }
            let mut back = false;
            if let Some((text, error, since)) = &self.message {
                ui.horizontal(|ui| {
                    ui.colored_label(if *error { FAILURE } else { SUCCESS }, text);
                    back = self.renamed.is_some() && ui.button(tr("Undo", "Hoàn tác")).clicked();
                });
                // Còn nút hoàn tác thì để lâu hơn cho kịp bấm.
                if since.elapsed() > Duration::from_secs(if *error { 10 } else if self.renamed.is_some() { 20 } else { 4 }) {
                    self.message = None;
                    self.renamed = None;
                }
            }
            if let Some(done) = self.renamed.take_if(|_| back) {
                match fc_files::rename::undo(&done) {
                    Ok(()) => self.tell(tr("The old names are back.", "Đã trả lại tên cũ."), false),
                    Err(error) => self.tell(format!("{error:#}"), true),
                }
                self.refresh(context);
            }
        });
    }

    /// Hỏi khi trùng tên; mỗi lúc một câu.
    fn question(&mut self, context: &egui::Context) -> bool {
        let Some(job) = self.jobs.iter_mut().find(|j| j.question.is_some()) else { return false };
        let Some(question) = &job.question else { return false };
        let mut choice = None;
        let always = &mut self.always;
        egui::Modal::new(egui::Id::new("clash")).show(context, |ui| {
            ui.set_width(560.0);
            ui.heading(tr("There is already a file with this name.", "Đã có file mang tên này."));
            ui.add_space(6.0);
            for (title, path) in [(tr("New", "File mới"), &question.clash.from), (tr("Existing", "Đang có"), &question.clash.to)] {
                let item = Item::of(path).ok();
                ui.label(RichText::new(title).strong());
                ui.add(egui::Label::new(path.display().to_string()).wrap());
                ui.weak(item.map_or_else(String::new, |i| format!("{}   {}", readable_size(i.size.unwrap_or(0)), i.modified.map(date).unwrap_or_default())));
                ui.add_space(4.0);
            }
            ui.checkbox(always, tr("Do the same for the rest", "Làm như vậy với các file còn lại"));
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                for (value, text) in [
                    (Choice::Replace, tr("Replace", "Thay")),
                    (Choice::ReplaceOlder, tr("Replace if older", "Thay nếu bản đang có cũ hơn")),
                    (Choice::KeepBoth, tr("Keep both", "Giữ cả hai")),
                    (Choice::Skip, tr("Skip", "Bỏ qua")),
                    (Choice::Cancel, tr("Stop", "Dừng")),
                ] {
                    if ui.button(text).clicked() {
                        choice = Some(value);
                    }
                }
            });
            if ui.input(|i| i.key_pressed(Key::Escape)) {
                choice = Some(Choice::Cancel);
            }
        });
        if let Some(choice) = choice {
            question.answer(choice, *always);
            job.question = None;
        }
        true
    }

    fn dialogs(&mut self, context: &egui::Context) {
        let Some(mut dialog) = self.dialog.take() else { return };
        match &mut dialog {
            Dialog::Renamer(renamer) => {
                match renamer.modal(context) {
                    Some(Some(done)) => {
                        self.tell(format!("{} {}", tr("Renamed:", "Đã đổi tên:"), done.count), false);
                        self.pane().tab().mark_only(done.paths.clone());
                        self.renamed = Some(done);
                        self.refresh(context);
                    }
                    Some(None) => {}
                    None => self.dialog = Some(dialog),
                }
                return;
            }
            Dialog::Search(search) => {
                match search.show(context) {
                    Some(search::Chosen::Go(path)) => {
                        let folder = path.parent().map(Path::to_owned).unwrap_or_default();
                        self.pane().tab().go(context, Place::Folder(folder), Some(path));
                    }
                    Some(search::Chosen::View(path)) => {
                        self.report(launch([Path::new("--view"), &path]));
                        self.dialog = Some(dialog);
                    }
                    Some(search::Chosen::Close) => {}
                    None => self.dialog = Some(dialog),
                }
                return;
            }
            Dialog::Servers(editor) => {
                match editor.show(context, &self.accounts) {
                    Some(accounts::Chosen::Connect(server)) => self.connect(context, server),
                    Some(accounts::Chosen::Close) => {}
                    None => self.dialog = Some(dialog),
                }
                return;
            }
            Dialog::Sync(sync) => {
                match sync.show(context) {
                    Some(sync::Done::Start(work)) => {
                        let (left, right) = (sync.left.clone(), sync.right.clone());
                        self.start(context, tr("Synchronizing", "Đang đồng bộ").to_owned(), move |progress, _| compare::apply(&left, &right, &work, progress));
                    }
                    Some(sync::Done::Close) => {}
                    None => self.dialog = Some(dialog),
                }
                return;
            }
            _ => {}
        }
        let mut dialog = match dialog {
            Dialog::Remote(inside) => {
                self.dialog = self.remote_dialog(context, inside).map(Dialog::Remote);
                return;
            }
            dialog => dialog,
        };
        let (mut accept, mut cancel) = (false, context.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)));
        let enter = context.input(|i| i.key_pressed(Key::Enter));
        egui::Modal::new(egui::Id::new("dialog")).show(context, |ui| {
            ui.set_width(560.0);
            let (title, button) = match &dialog {
                Dialog::Transfer { moving: true, .. } => (tr("Move", "Chuyển"), tr("Move", "Chuyển")),
                Dialog::Transfer { source: Source::Archive { .. }, .. } => (tr("Unpack", "Giải nén"), tr("Unpack", "Giải nén")),
                Dialog::Transfer { .. } => (tr("Copy", "Chép"), tr("Copy", "Chép")),
                Dialog::NewFolder(_) => (tr("New folder", "Thư mục mới"), tr("Create", "Tạo")),
                Dialog::Delete { forever: true, .. } => (tr("Delete for good", "Xoá hẳn"), tr("Delete for good", "Xoá hẳn")),
                Dialog::Delete { .. } => (tr("Delete", "Xoá"), tr("Delete", "Xoá")),
                Dialog::Rename { .. } => (tr("Rename", "Đổi tên"), tr("Rename", "Đổi tên")),
                Dialog::MarkBy { on: true, .. } => (tr("Mark by name...", "Chọn theo tên..."), "OK"),
                Dialog::MarkBy { .. } => (tr("Unmark by name...", "Bỏ chọn theo tên..."), "OK"),
                Dialog::Errors(_) => (tr("Some items were not done", "Có mục không làm được"), ""),
                Dialog::Busy => (tr("Work is still running", "Vẫn còn việc đang chạy"), tr("Stop and close", "Dừng và đóng")),
                _ => (tr("Keys", "Phím tắt"), ""),
            };
            ui.heading(title);
            ui.add_space(6.0);
            let name_list = |ui: &mut egui::Ui, names: &mut dyn Iterator<Item = String>, count: usize| {
                for name in names.take(8) {
                    ui.add(egui::Label::new(RichText::new(name).weak()).truncate());
                }
                if count > 8 {
                    ui.weak(format!("... (+{})", count - 8));
                }
            };
            let field = |ui: &mut egui::Ui, text: &mut String, stem: bool| {
                let id = ui.id().with("field");
                let mut output = egui::TextEdit::singleline(text).id(id).desired_width(f32::INFINITY).show(ui);
                if !output.response.has_focus() && !output.response.lost_focus() {
                    output.response.request_focus();
                    // Bôi sẵn phần tên, chừa đuôi lại.
                    let end = if stem { text.rfind('.').filter(|at| *at > 0).map_or(text.chars().count(), |at| text[..at].chars().count()) } else { text.chars().count() };
                    let start = if stem { 0 } else { end };
                    let range = egui::text::CCursorRange::two(egui::text::CCursor::new(start), egui::text::CCursor::new(end));
                    output.state.cursor.set_char_range(Some(range));
                    output.state.store(ui.ctx(), id);
                }
            };
            match &mut dialog {
                Dialog::Transfer { source, target, count, to, .. } => {
                    match source {
                        Source::Files(files) => name_list(ui, &mut files.iter().map(|f| file_name(f)), *count),
                        Source::Archive { file, members, .. } if members.is_empty() => name_list(ui, &mut std::iter::once(file_name(file)), 1),
                        Source::Archive { members, .. } => name_list(ui, &mut members.iter().filter_map(|m| m.last().cloned()), *count),
                        Source::Remote { items, .. } => name_list(ui, &mut items.iter().map(|i| i.name.clone()), *count),
                    }
                    ui.add_space(4.0);
                    let server = to.as_ref().map(|id| format!(" {}", self.accounts.title(id))).unwrap_or_default();
                    ui.label(format!("{}{server}", tr("To", "Tới")));
                    field(ui, target, false);
                }
                Dialog::NewFolder(text) => {
                    field(ui, text, false);
                    ui.weak(tr("a\\b\\c makes folders inside folders, a|b makes several", "a\\b\\c tạo thư mục lồng nhau, a|b tạo nhiều thư mục"));
                }
                Dialog::Rename { text, .. } => field(ui, text, true),
                Dialog::MarkBy { pattern, .. } => {
                    field(ui, pattern, false);
                    ui.weak("*.jpg;*.png");
                }
                Dialog::Delete { paths, forever } => {
                    if *forever {
                        ui.colored_label(FAILURE, tr("These will be deleted for good and cannot be brought back:", "Những mục này bị xoá hẳn, không lấy lại được:"));
                    } else {
                        ui.label(tr("Move these to the Recycle Bin?", "Bỏ những mục này vào Thùng rác?"));
                    }
                    name_list(ui, &mut paths.iter().map(|f| file_name(f)), paths.len());
                }
                Dialog::Errors(errors) => {
                    egui::ScrollArea::vertical().max_height(300.0).show(ui, |ui| {
                        for error in errors.iter().take(300) {
                            ui.add(egui::Label::new(error).wrap());
                        }
                    });
                }
                Dialog::Busy => drop(ui.label(tr("Files already copied stay, the unfinished one is removed.", "File đã chép xong thì giữ, file đang dở thì bỏ."))),
                _ => key_list(ui),
            }
            ui.add_space(10.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if button.is_empty() {
                    cancel |= ui.button(tr("Close", "Đóng")).clicked() || enter;
                    return;
                }
                // Xoá hẳn thì không nhận phím Enter, phải bấm chuột.
                let careful = matches!(dialog, Dialog::Delete { forever: true, .. });
                accept = ui.add(primary_button(button)).clicked() || enter && !careful;
                cancel |= ui.button(tr("Cancel", "Huỷ")).clicked();
            });
        });
        if !accept {
            if !cancel {
                self.dialog = Some(dialog);
            }
            return;
        }
        match dialog {
            Dialog::Transfer { source, moving, target, count, to } => self.start_transfer(context, source, moving, &target, count, to),
            Dialog::NewFolder(text) => {
                let Some(folder) = self.pane().folder().map(Path::to_owned) else { return };
                match fc_files::create_folder(&folder, &text) {
                    Ok(path) => {
                        self.refresh(context);
                        self.pane().tab().select(&path);
                    }
                    Err(error) => self.report(Err(error)),
                }
            }
            Dialog::Rename { path, text } => {
                self.release();
                match transfer::rename(&path, &text) {
                    Ok(path) => {
                        self.refresh(context);
                        self.pane().tab().select(&path);
                    }
                    Err(error) => self.report(Err(error)),
                }
            }
            Dialog::MarkBy { on, pattern } => self.pane().tab().mark(&pattern, on, false),
            Dialog::Delete { paths, forever } => {
                self.release();
                self.start(context, tr("Deleting", "Đang xoá").to_owned(), move |progress, _| fc_files::delete(&paths, forever, progress));
            }
            Dialog::Busy => {
                self.accounts.close();
                self.jobs.iter_mut().for_each(Job::stop);
                self.jobs.clear();
                self.allow_close = true;
                context.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            _ => {}
        }
    }

    fn quick_view(&mut self, ui: &mut egui::Ui) {
        let item = self.panes[self.active].here().current().filter(|i| !i.folder).map(|i| i.path.clone());
        let real = self.panes[self.active].folder().is_some();
        let Some(view) = &mut self.quick else { return };
        match item.filter(|_| real) {
            Some(path) if view.path.as_deref() != Some(&path) => view.open(&path, Mode::Auto, None),
            None if view.path.is_some() => view.close(),
            _ => {}
        }
        ui.horizontal(|ui| {
            let name = view.path.as_deref().map(file_name).unwrap_or_default();
            ui.add(egui::Label::new(RichText::new(name).strong()).truncate());
            ui.weak(view.summary());
        });
        egui::Frame::new().fill(ui.visuals().extreme_bg_color).show(ui, |ui| {
            view.show(ui, &mut self.icons, &mut self.fonts, &mut self.preferences, false);
        });
    }
}

/// Bảng CSV có trình sửa riêng, còn lại mở bằng trình soạn thảo.
fn edit_text(path: &Path) -> Result<()> {
    let table = matches!(fc_model::paths::extension_of(path).as_str(), "csv" | "tsv" | "tab");
    launch([Path::new(if table { "--table" } else { "--text" }), path])
}

/// Windows Terminal nếu có, không thì PowerShell.
///
/// Windows Terminal tách dòng lệnh của nó ở mỗi dấu ";", kể cả trong ngoặc kép: thư mục tên "a; calc" viết ra đó sẽ chạy luôn
/// "calc". Vì vậy thư mục chỉ được đưa qua chỗ đứng của tiến trình.
#[cfg(windows)]
fn terminals(folder: &Path) -> Vec<std::process::Command> {
    use std::os::windows::process::CommandExt;
    const NEW_CONSOLE: u32 = 0x10;
    let mut found = Vec::new();
    if let Some(apps) = std::env::var_os("LOCALAPPDATA") {
        let mut terminal = std::process::Command::new(Path::new(&apps).join(r"Microsoft\WindowsApps\wt.exe"));
        terminal.args(["-d", "."]);
        found.push(terminal);
    }
    let mut shell = std::process::Command::new(super::windows_folder().join(r"System32\WindowsPowerShell\v1.0\powershell.exe"));
    shell.creation_flags(NEW_CONSOLE);
    found.push(shell);
    found.iter_mut().for_each(|c| _ = c.current_dir(folder));
    found
}

#[cfg(windows)]
fn open_terminal(folder: &Path) -> Result<()> {
    if !terminals(folder).iter_mut().any(|c| c.spawn().is_ok()) {
        bail!("powershell.exe");
    }
    Ok(())
}

#[cfg(not(any(windows, target_os = "macos")))]
fn open_terminal(folder: &Path) -> Result<()> {
    // KDE có Konsole, GNOME và Bazzite có Ptyxis; mỗi chương trình nhận thư mục theo một cách.
    let known: [(&str, &[&str]); 7] = [("konsole", &["--workdir"]), ("ptyxis", &["--new-window", "-d"]), ("kgx", &["--working-directory"]), ("gnome-terminal", &["--working-directory"]), ("xdg-terminal-exec", &[]), ("xfce4-terminal", &[]), ("xterm", &[])];
    for (name, arguments) in known {
        let Some(program) = fc_model::programs::find(&[name]) else { continue };
        let mut command = std::process::Command::new(program);
        command.args(arguments).current_dir(folder);
        if !arguments.is_empty() {
            command.arg(folder);
        }
        if let Ok(mut child) = command.spawn() {
            std::thread::spawn(move || child.wait());
            return Ok(());
        }
    }
    bail!("Konsole, Ptyxis")
}

#[cfg(target_os = "macos")]
fn open_terminal(folder: &Path) -> Result<()> {
    if !std::process::Command::new("/usr/bin/open").args(["-a", "Terminal"]).arg(folder).status()?.success() {
        bail!("Terminal");
    }
    Ok(())
}

fn key_list(ui: &mut egui::Ui) {
    let keys = [
        ("Tab", tr("The other pane", "Sang khung kia")),
        ("Enter  Backspace", tr("Open, go up", "Mở, lên thư mục trên")),
        ("Insert  Space", tr("Mark (Space also counts a folder's size)", "Chọn (Space còn đếm dung lượng thư mục)")),
        ("+  −  *", tr("Mark by name, unmark, invert", "Chọn theo tên, bỏ chọn, đảo")),
        ("F2  Ctrl+M", tr("Rename, rename many", "Đổi tên, đổi tên hàng loạt")),
        ("F3  Ctrl+Q", tr("View, quick view in the other pane", "Xem, xem nhanh ở khung kia")),
        ("F4", tr("Edit", "Sửa")),
        ("F5  F6", tr("Copy, move to the other side", "Chép, chuyển sang khung kia")),
        ("F7", tr("New folder", "Thư mục mới")),
        ("F8  Delete", tr("To the Recycle Bin", "Bỏ vào Thùng rác")),
        ("Shift+Delete", tr("Delete for good", "Xoá hẳn")),
        ("Alt+F5  Alt+F9", tr("Pack, unpack", "Nén, giải nén")),
        ("Alt+F7", tr("Find files", "Tìm file")),
        ("Ctrl+F", tr("Servers: FTP, SFTP", "Máy chủ: FTP, SFTP")),
        ("Alt+←  Alt+→", tr("Back, forward", "Lùi, tới")),
        ("Ctrl+T  Ctrl+W", tr("New tab, close the tab", "Tab mới, đóng tab")),
        ("Ctrl+L", tr("Type a path", "Gõ đường dẫn")),
        ("Ctrl+S", tr("Filter", "Lọc")),
        ("Ctrl+U  Ctrl+E", tr("Swap the panes, same folder on both", "Đổi chỗ hai khung, mở cùng thư mục")),
        ("Ctrl+H  Ctrl+R", tr("Hidden files, refresh", "File ẩn, làm mới")),
        ("A-Z", tr("Jump to a name", "Nhảy tới tên")),
    ];
    egui::Grid::new("keys").num_columns(2).spacing([24.0, 5.0]).show(ui, |ui| {
        for (key, text) in keys {
            ui.monospace(key);
            ui.label(text);
            ui.end_row();
        }
    });
}

impl eframe::App for Manager {
    fn update(&mut self, context: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll(context);
        if self.asked.now(context) {
            // File trong file nén chưa có trên ổ đĩa nên không đưa cho công cụ được.
            let inside = self.pane().folder().is_none();
            let paths: Vec<PathBuf> = if inside { Vec::new() } else { self.pane().here().chosen().into_iter().map(|i| i.path).collect() };
            self.report(open_command(&paths));
        }
        if context.input(|i| i.viewport().close_requested()) && !self.allow_close {
            let unsent = self.unsent();
            if !unsent.is_empty() || !self.jobs.is_empty() {
                context.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.dialog = Some(if unsent.is_empty() { Dialog::Busy } else { Dialog::Remote(remote::Dialog::Unsent(unsent)) });
            }
        }
        let dropped: Vec<PathBuf> = context.input(|i| i.raw.dropped_files.iter().filter_map(|f| f.path.as_deref().map(composed)).collect());
        if !dropped.is_empty() {
            let into = self.pane().here().place.clone();
            self.transfer(context, false, Some(Source::Files(transfer::outermost(&dropped))), Some(into));
        }
        let asking = self.accounts.is_asking() || self.jobs.iter().any(|j| j.question.is_some());
        // Tab là của trình này chứ không phải để egui chuyển giữa các nút.
        let list = egui::Id::new("list");
        let idle = self.dialog.is_none() && !asking;
        let typing = context.memory(|m| m.focused().is_some_and(|f| f != list));
        if idle && !typing {
            super::hold_keys(context, list);
        }
        let keys = idle && !typing && !context.memory(|m| m.any_popup_open());
        if keys {
            self.keys(context);
        }
        let title = format!("{} - Ctrl-Alt-Kit", self.pane().here().place.path().display());
        if title != self.title {
            context.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.title = title;
        }

        let mut command = None;
        egui::TopBottomPanel::top("menu").show(context, |ui| command = self.menu(ui));
        egui::TopBottomPanel::bottom("functions").show(context, |ui| {
            ui.add_space(3.0);
            command = Self::function_bar(ui).or(command.take());
            ui.add_space(3.0);
        });
        self.jobs_panel(context);
        let mut happened = [Happened::default(), Happened::default()];
        egui::CentralPanel::default().frame(egui::Frame::new().fill(context.style().visuals.panel_fill).inner_margin(4.0)).show(context, |ui| {
            let area = ui.available_rect_before_wrap();
            let middle = area.left() + area.width() * self.look.split;
            let bar = egui::Rect::from_min_max(egui::pos2(middle - 3.0, area.top()), egui::pos2(middle + 3.0, area.bottom()));
            let response = ui.interact(bar, ui.id().with("split"), egui::Sense::click_and_drag()).on_hover_cursor(egui::CursorIcon::ResizeHorizontal);
            if let Some(at) = response.interact_pointer_pos() {
                self.look.split = ((at.x - area.left()) / area.width()).clamp(0.15, 0.85);
            }
            if response.double_clicked() {
                self.look.split = 0.5;
            }
            let sides = [egui::Rect::from_min_max(area.min, egui::pos2(bar.left(), area.bottom())), egui::Rect::from_min_max(egui::pos2(bar.right(), area.top()), area.max)];
            for (side, rect) in sides.into_iter().enumerate() {
                let active = side == self.active;
                ui.scope_builder(egui::UiBuilder::new().max_rect(rect).id_salt(("pane", side)), |ui| {
                    ui.set_clip_rect(rect);
                    ui.spacing_mut().item_spacing.y = 3.0;
                    if self.quick.is_some() && !active {
                        self.quick_view(ui);
                    } else {
                        happened[side] = self.panes[side].show(ui, active, active && keys, &mut self.look, &self.drives, &mut self.fonts, &mut self.thumbs);
                    }
                });
            }
        });
        for (side, happened) in happened.into_iter().enumerate() {
            if let Some(Dragged { from, items }) = happened.dropped {
                let here = &self.panes[side].here().place;
                let into = match happened.command {
                    Some(Command::Into(folder)) => here.at(&folder),
                    _ => here.clone(),
                };
                let source = match from {
                    Place::Remote { server, .. } => Source::Remote { server, items },
                    _ => Source::Files(items.into_iter().map(|i| i.path).collect()),
                };
                let moving = context.input(|i| i.modifiers.shift);
                self.transfer(context, moving, Some(source), Some(into));
                continue;
            }
            if happened.focused || happened.command.is_some() {
                self.active = side;
            }
            command = happened.command.or(command);
        }
        if let Some(dragged) = egui::DragAndDrop::payload::<Dragged>(context) {
            if let Some(at) = context.pointer_latest_pos() {
                let text = match &dragged.items[..] {
                    [one] => one.name.clone(),
                    many => format!("{} {}", many.len(), tr("items", "mục")),
                };
                let painter = context.layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::new("dragged")));
                painter.text(at + egui::vec2(14.0, 8.0), egui::Align2::LEFT_TOP, text, egui::FontId::proportional(14.0), pane::MARKED);
            }
        }
        if let Some(command) = command {
            self.run(context, command);
        }
        if !self.accounts.clone().show(context) && !self.question(context) {
            self.dialogs(context);
        }
        self.look.tabs = [0, 1].map(|i| self.panes[i].tabs.iter().map(|t| t.place.clone()).collect());
        self.look.active = [0, 1].map(|i| self.panes[i].active);
        if self.look != self.saved && !context.input(|i| i.pointer.any_down()) {
            self.saved = self.look.clone();
            let _ = save_json(look_path(), &self.look);
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.accounts.close();
        self.jobs.iter_mut().for_each(Job::stop);
        self.forget_viewed();
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn a_folder_name_cannot_become_a_command() {
        let folder = Path::new(r"C:\a; calc.exe");
        for command in terminals(folder) {
            assert!(Path::new(command.get_program()).is_absolute());
            assert_eq!(command.get_current_dir(), Some(folder));
            assert!(command.get_args().all(|a| !a.to_string_lossy().contains("calc")));
        }
    }
}
