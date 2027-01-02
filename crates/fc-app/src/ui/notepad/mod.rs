//! Trình soạn thảo chữ và mã nguồn: nhiều tab, tô màu, tìm trong thư mục, macro, so sánh.

mod compare;
mod dialogs;
mod find;
mod keys;
mod menus;
mod pane;
mod session;
mod side;
mod theme;

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::mpsc::Receiver;
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime};

use anyhow::Result;
use eframe::egui::{self, RichText};
use fc_capture::tr;
use fc_text::{Caret, Coding, Command, Document, Language, Newline, Painter, Scene, Symbol, perform};
use serde::{Deserialize, Serialize};

use super::tools::{finished, work};
use super::viewer::{item, save_json};
use super::{FAILURE, file_name, fonts};
use crate::ipc::{self, Item};
use crate::launch::composed;
use crate::selection::{Asked, open_command};
use compare::Compare;
use dialogs::Dialog;
use find::{Ask, Scope, Search};
use pane::{Pane, Scenery};
use session::{Kept, Macro, Session};
use theme::Theme;

const WINDOW: &str = "CtrlAltKitNotepadInbox";
/// File nhỏ hơn mức này thì đọc ngay, khỏi nháy vòng chờ.
const QUICK: u64 = 4 << 20;
/// Chữ chưa lưu dài hơn mức này thì hỏi khi đóng, không giữ hộ.
const MOST_KEPT: usize = 64 << 20;

/// Đưa file cho cửa sổ đang mở, hoặc mở cửa sổ mới. `line`: dòng cần tới, tính từ 1.
pub fn run(files: Vec<PathBuf>, line: Option<usize>) -> ExitCode {
    let items: Vec<Item> = files.into_iter().map(|path| Item { path, captured: false, title: line.map(|l| l.to_string()).unwrap_or_default() }).collect();
    // Cửa sổ kia có thể vừa mở nên chưa nhận được file, hoặc đang đóng: chờ nó một lát.
    let start = Instant::now();
    let hold = loop {
        if ipc::send(WINDOW, &items) {
            return ExitCode::SUCCESS;
        }
        let hold = session::own();
        if hold.is_some() || start.elapsed() > Duration::from_secs(4) {
            break hold;
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    super::open_window(tr("Text editor - Ctrl-Alt-Kit", "Soạn thảo - Ctrl-Alt-Kit"), [1180.0, 780.0], move |context| Box::new(Notepad::new(context, items, hold)))
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Look {
    size: f32,
    theme: String,
    numbers: bool,
    wrap: bool,
    /// Hiện dấu cách, dấu tab, chỗ xuống dòng.
    marks: bool,
    map: bool,
    /// Vạch dọc ở cột này; 0 là không có.
    guide: usize,
    tab: usize,
    spaces: bool,
    pairs: bool,
    suggest: bool,
    /// Giữ các tab và chữ chưa lưu cho lần mở sau.
    keep: bool,
    functions: bool,
    folder: bool,
}

impl Default for Look {
    fn default() -> Look {
        Look { size: 15.0, theme: "Dark".into(), numbers: true, wrap: false, marks: false, map: true, guide: 0, tab: 4, spaces: true, pairs: true, suggest: true, keep: true, functions: false, folder: false }
    }
}

fn look_path() -> Option<PathBuf> {
    Some(fc_model::settings::user_settings_path()?.with_file_name("Notepad.json"))
}

fn load_look() -> Look {
    let text = look_path().and_then(|p| std::fs::read_to_string(p).ok());
    let mut look: Look = text.and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
    (look.size, look.tab, look.guide) = (look.size.clamp(8.0, 48.0), look.tab.clamp(1, 16), look.guide.min(500));
    look
}

/// Một bước của macro.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Step {
    Do(Command),
    Climb { by: isize, extend: bool },
    Find { text: String, back: bool },
}

struct Tab {
    id: u64,
    document: Document,
    path: Option<PathBuf>,
    /// Tên của tab chưa có file.
    name: String,
    stamp: Option<SystemTime>,
    language: Language,
    /// Người dùng đã tự chọn ngôn ngữ.
    fixed: bool,
    painter: Painter,
    tab: usize,
    spaces: bool,
    /// Một khung cho mỗi nửa của cửa sổ.
    panes: [Pane; 2],
    symbols: (u64, Vec<Symbol>),
    read_only: bool,
    /// Theo dõi file nhật ký: đọc lại và nhảy xuống cuối khi nó dài thêm.
    tail: bool,
    /// Chỉ đọc vì lưu lại sẽ làm hỏng file, không phải vì người dùng chọn.
    guarded: bool,
    /// Bảng mã người dùng đã chọn để đọc file này.
    coded: Option<Coding>,
    /// Vừa chọn bảng mã để lưu.
    picked: bool,
    /// File giữ hộ và bản sửa đã có trong đó.
    backup: Option<(String, u64)>,
    /// Đã hỏi về lần sửa này của chương trình khác.
    asked: Option<SystemTime>,
}

fn modified(path: &Path) -> Option<SystemTime> {
    // Phiên làm việc chỉ nhớ tới mili giây, nên so sánh cũng chỉ tới đó.
    path.metadata().ok()?.modified().ok().map(|t| session::from_millis(session::to_millis(t)))
}

type Loaded = (Document, Option<SystemTime>);

/// Xem giờ của file trước khi đọc: có ai ghi vào giữa chừng thì lần xem sau sẽ thấy giờ khác và đọc lại.
fn read(path: &Path, coding: Option<Coding>) -> Result<Loaded> {
    let stamp = modified(path);
    Ok((Document::open(path, coding)?, stamp))
}

/// File đang dùng dấu tab hay khoảng trắng để thụt, và mấy ô mỗi bậc.
fn indent_of(document: &Document, look: &Look) -> (usize, bool) {
    let (mut tabs, mut spaces, mut steps, mut last) = (0, 0, [0usize; 9], 0);
    for line in 0..document.lines().min(2000) {
        let (mut wide, mut first) = (0usize, None);
        for c in document.rope().line(line).chars().take(40) {
            match c {
                '\t' => {
                    first = Some(c);
                    break;
                }
                ' ' => wide += 1,
                _ => {
                    first = Some(c);
                    break;
                }
            }
        }
        match first {
            Some('\t') => tabs += 1,
            Some('\n') | None => {}
            Some(_) => {
                spaces += usize::from(wide > 1);
                let step = wide.abs_diff(last);
                if (2..=8).contains(&step) {
                    steps[step] += 1;
                }
                last = wide;
            }
        }
    }
    if tabs + spaces < 3 {
        return (look.tab, look.spaces);
    }
    let step = (2..=8).rev().max_by_key(|s| steps[*s]).filter(|s| steps[*s] > 0).unwrap_or(look.tab);
    if tabs > spaces { (look.tab, false) } else { (step, true) }
}

impl Tab {
    fn new(id: u64, document: Document, path: Option<PathBuf>, name: String, look: &Look) -> Tab {
        let language = Language::of(path.as_deref(), &document.line(0).chars().take(200).collect::<String>());
        let (tab, spaces) = if language.name() == "Makefile" { (look.tab, false) } else { indent_of(&document, look) };
        let shape = Look { tab, ..look.clone() };
        let panes = [Pane::new(&document, &shape), Pane::new(&document, &shape)];
        Tab { id, document, path, name, stamp: None, language, fixed: false, painter: Painter::new(language), tab, spaces, panes, symbols: (u64::MAX, Vec::new()), read_only: false, tail: false, guarded: false, coded: None, picked: false, backup: None, asked: None }
    }

    fn title(&self) -> String {
        self.path.as_deref().map_or_else(|| self.name.clone(), file_name)
    }

    fn scene(&self, look: &Look) -> Scene {
        Scene { tab: self.tab, spaces: self.spaces, pairs: look.pairs && !self.language.is_plain(), comments: self.language.comments() }
    }

    /// Báo cho phần tô màu và các khung biết chỗ vừa sửa.
    fn sync(&mut self) {
        let changes = self.document.take_changes();
        if !changes.is_empty() {
            self.painter.follow(&changes);
            self.panes.iter_mut().for_each(|p| p.follow(&self.document, &changes));
        }
    }

    fn set_language(&mut self, language: Language) {
        (self.language, self.painter, self.symbols) = (language, Painter::new(language), (u64::MAX, Vec::new()));
    }

    fn symbols(&mut self) -> &[Symbol] {
        if self.symbols.0 != self.document.revision() {
            let list = if self.document.len() < 5_000_000 { fc_text::symbols(&self.document.whole(), self.language) } else { Vec::new() };
            self.symbols = (self.document.revision(), list);
        }
        &self.symbols.1
    }

    /// Trang trắng chưa gõ gì: mở file khác thì thay luôn.
    fn is_blank(&self) -> bool {
        self.path.is_none() && self.document.is_empty() && !self.document.can_undo()
    }

    /// Khoá các file mà lưu lại dạng chữ sẽ làm hỏng. Trả về điều cần nói với người dùng.
    fn guard(&mut self) -> Option<&'static str> {
        let trouble = if self.document.is_binary() {
            Some(tr("This file is not text, so it is open for reading only.", "File này không phải chữ nên chỉ mở để đọc."))
        } else if self.document.broken {
            Some(tr("Some of this file does not fit its encoding, so it is open for reading only. Choose another encoding to read it again.", "Có chỗ trong file không hợp bảng mã nên chỉ mở để đọc. Hãy chọn bảng mã khác để đọc lại."))
        } else {
            None
        };
        if trouble.is_some() || self.guarded {
            self.read_only = trouble.is_some();
        }
        self.guarded = trouble.is_some();
        trouble.or_else(|| self.document.mixed.then(|| tr("This file mixes several kinds of line ends. Saving makes them all the same.", "File này lẫn nhiều kiểu xuống dòng. Khi lưu, tất cả sẽ thành một kiểu.")))
    }

    /// File trên đĩa giờ đúng là nội dung ở đây.
    fn saved(&mut self, path: &Path) {
        (self.stamp, self.path, self.backup, self.asked) = (modified(path), Some(path.to_owned()), None, None);
        if std::mem::take(&mut self.picked) || self.coded.is_some() {
            self.coded = Some(self.document.coding);
        }
        self.document.broken = false;
        if std::mem::take(&mut self.guarded) {
            self.read_only = false;
        }
    }
}

struct Suggestion {
    start: usize,
    list: Vec<String>,
    at: usize,
    revision: u64,
}

struct Notepad {
    tabs: Vec<Tab>,
    /// Tab ở mỗi nửa cửa sổ.
    shown: [usize; 2],
    side: usize,
    split: bool,
    look: Look,
    saved: Look,
    session: Session,
    /// Không có nghĩa là cửa sổ khác đang giữ phiên làm việc: ở đây không đọc cũng không ghi nó.
    hold: Option<session::Hold>,
    /// Đã báo là có chữ không giữ hộ được.
    warned: bool,
    kept_at: Instant,
    looked_at: Instant,
    search: Search,
    dialog: Option<Dialog>,
    message: Option<(String, bool, Instant)>,
    fonts: fonts::Fonts,
    icons: super::editor::canvas::Icons,
    asked: Asked,
    inbox: Receiver<Vec<Item>>,
    loading: Vec<(PathBuf, Option<usize>, Option<JoinHandle<Result<Loaded>>>)>,
    next: u64,
    closed: Vec<PathBuf>,
    suggestion: Option<Suggestion>,
    menu: Option<egui::Pos2>,
    recording: Option<Vec<Step>>,
    compare: Option<Compare>,
    tree: side::Tree,
    title: String,
    full: bool,
    allow_close: bool,
}

fn keys_id() -> egui::Id {
    egui::Id::new("notepad-keys")
}

impl Notepad {
    fn new(context: &egui::Context, items: Vec<Item>, hold: Option<session::Hold>) -> Notepad {
        // Ctrl+− và Ctrl++ đổi cỡ chữ của văn bản.
        context.options_mut(|o| o.zoom_with_keyboard = false);
        let (look, wake) = (load_look(), context.clone());
        let mut notepad = Notepad {
            tabs: Vec::new(),
            shown: [0, 0],
            side: 0,
            split: false,
            saved: look.clone(),
            look,
            session: if hold.is_some() { session::load() } else { Session::default() },
            warned: false,
            kept_at: Instant::now(),
            looked_at: Instant::now(),
            search: Search::default(),
            dialog: None,
            message: None,
            fonts: fonts::Fonts::install_for_terminal(context),
            icons: Default::default(),
            asked: Asked::new(context),
            // Cửa sổ giữ phiên làm việc mới là nơi nhận file.
            inbox: if hold.is_none() {
                std::sync::mpsc::channel().1
            } else {
                ipc::listen(WINDOW, move || {
                    wake.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                    wake.send_viewport_cmd(egui::ViewportCommand::Focus);
                    wake.request_repaint();
                })
            },
            hold,
            loading: Vec::new(),
            next: 1,
            closed: Vec::new(),
            suggestion: None,
            menu: None,
            recording: None,
            compare: None,
            tree: side::Tree::default(),
            title: String::new(),
            full: false,
            allow_close: false,
        };
        notepad.restore();
        if notepad.tabs.is_empty() && items.is_empty() {
            notepad.blank();
        }
        notepad.receive(context, items);
        if notepad.hold.is_none() {
            notepad.say(tr("Another text editor window is not answering, so this one does not keep unsaved text for you.", "Một cửa sổ soạn thảo khác đang không trả lời, nên cửa sổ này không giữ hộ chữ chưa lưu."), false);
        }
        notepad
    }

    fn restore(&mut self) {
        if !self.look.keep {
            return;
        }
        let shown = self.session.shown;
        let known = |name: &str| Coding::all().into_iter().find(|c| c.name() == name);
        let left = std::mem::take(&mut self.session.left);
        for (index, kept) in self.session.tabs.clone().into_iter().chain(left).enumerate() {
            let text = match kept.backup.as_deref().map(session::kept).transpose() {
                Ok(text) => text.flatten(),
                Err(error) => {
                    self.say(format!("{} {error}", tr("Some unsaved text could not be read. It will be tried again next time:", "Có chữ chưa lưu không đọc được, lần sau sẽ thử lại:")), false);
                    self.session.left.push(kept);
                    continue;
                }
            };
            let coded = kept.coded.as_deref().and_then(known);
            let mut stamp = None;
            let document = match (&text, &kept.path) {
                (Some(text), _) => {
                    let mut document = Document::from_text(text);
                    document.coding = known(&kept.coding).unwrap_or(Coding::Utf8);
                    document.newline = match kept.newline.as_str() {
                        "LF" => Newline::Unix,
                        "CR" => Newline::Mac,
                        _ => Newline::Windows,
                    };
                    document.mark_unsaved();
                    document
                }
                // File trên ổ mạng hay USB đã rút thì bỏ qua, đừng báo lỗi cho từng cái.
                (None, Some(path)) => match read(path, coded) {
                    Ok((document, time)) => {
                        stamp = time;
                        document
                    }
                    Err(_) => continue,
                },
                (None, None) => continue,
            };
            let mut tab = Tab::new(self.next, document, kept.path, kept.name, &self.look);
            self.next += 1;
            // Có chữ chưa lưu thì so với lúc mở lần trước, để biết file trên đĩa đã bị sửa ở giữa.
            tab.stamp = if text.is_some() { kept.stamp.map(session::from_millis) } else { stamp };
            tab.coded = coded;
            tab.guard();
            if let Some(language) = kept.language.as_deref().and_then(Language::named) {
                tab.set_language(language);
                tab.fixed = true;
            }
            tab.document.set_marks(kept.marks);
            tab.document.set_carets(vec![Caret::at(kept.caret)]);
            tab.panes.iter_mut().for_each(|p| p.scroller.top = kept.top as f64);
            tab.backup = kept.backup.filter(|_| text.is_some()).map(|name| (name, tab.document.revision()));
            if index <= shown {
                self.shown = [self.tabs.len(); 2];
            }
            self.tabs.push(tab);
        }
    }

    /// Ghi lại các tab đang mở. Trả về `false` khi có chữ chưa lưu mà không giữ hộ được.
    fn keep(&mut self) -> bool {
        self.kept_at = Instant::now();
        if self.hold.is_none() {
            return !self.tabs.iter().any(|t| t.document.is_changed() && !t.is_blank());
        }
        let mut safe = true;
        let mut tabs = Vec::new();
        for tab in &mut self.tabs {
            if tab.is_blank() {
                continue;
            }
            let changed = tab.document.is_changed();
            let now = tab.document.revision();
            if !changed {
                tab.backup = None;
            } else if self.look.keep && tab.backup.as_ref().is_none_or(|b| b.1 != now) {
                let name = tab.backup.as_ref().map_or_else(|| session::new_name(tab.id), |b| b.0.clone());
                if tab.document.len() < MOST_KEPT && session::keep(&name, &tab.document.whole()).is_ok() {
                    tab.backup = Some((name, now));
                } else {
                    // Bản giữ trước đó vẫn để lại: cũ một chút còn hơn không có gì.
                    safe = false;
                }
            }
            tabs.push(Kept {
                path: tab.path.clone(),
                name: tab.name.clone(),
                backup: tab.backup.as_ref().map(|b| b.0.clone()),
                coding: tab.document.coding.name().to_owned(),
                newline: newline_name(tab.document.newline).to_owned(),
                caret: tab.document.caret().head,
                top: tab.panes[0].scroller.top as usize,
                marks: tab.document.marks().iter().copied().collect(),
                language: tab.fixed.then(|| tab.language.name().to_owned()),
                stamp: tab.stamp.map(session::to_millis),
                coded: tab.coded.map(|c| c.name().to_owned()),
            });
        }
        let blank_before = self.tabs.iter().take(self.shown[self.side]).filter(|t| t.is_blank()).count();
        let next = Session { tabs: if self.look.keep { tabs } else { Vec::new() }, shown: self.shown[self.side].saturating_sub(blank_before), ..self.session.clone() };
        if next != self.session {
            match session::save(&next) {
                Ok(()) => self.session = next,
                Err(_) => safe = false,
            }
        }
        if !safe && !self.warned {
            self.say(tr("Your unsaved text could not be backed up. Save it yourself to be safe.", "Không giữ hộ được chữ chưa lưu. Hãy tự lưu cho chắc."), false);
        }
        self.warned = !safe;
        safe && (self.look.keep || !self.tabs.iter().any(|t| t.document.is_changed()))
    }

    fn say(&mut self, text: impl Into<String>, good: bool) {
        self.message = Some((text.into(), good, Instant::now()));
    }

    fn report<T>(&mut self, result: Result<T>) -> Option<T> {
        result.map_err(|error| self.say(format!("{error:#}"), false)).ok()
    }

    fn tab(&mut self) -> Option<&mut Tab> {
        self.tabs.get_mut(self.shown[self.side])
    }

    fn by_id(&self, id: u64) -> Option<usize> {
        self.tabs.iter().position(|t| t.id == id)
    }

    fn blank(&mut self) {
        let word = tr("New", "Mới");
        let number = (1..).find(|n| !self.tabs.iter().any(|t| t.path.is_none() && t.name == format!("{word} {n}"))).unwrap_or(1);
        self.add(Document::from_text(""), None, format!("{word} {number}"));
    }

    fn add(&mut self, document: Document, path: Option<PathBuf>, name: String) {
        let tab = Tab::new(self.next, document, path, name, &self.look);
        self.next += 1;
        let here = self.shown[self.side];
        if tab.path.is_some() && self.tabs.get(here).is_some_and(Tab::is_blank) {
            self.tabs[here] = tab;
            return;
        }
        self.tabs.push(tab);
        self.show(self.tabs.len() - 1);
    }

    fn show(&mut self, index: usize) {
        self.shown[self.side] = index;
        if !self.split {
            self.shown = [index; 2];
        }
        self.suggestion = None;
        self.compare = None;
    }

    fn receive(&mut self, context: &egui::Context, items: Vec<Item>) {
        for item in items {
            let line = item.title.parse::<usize>().ok().map(|l| l.max(1) - 1);
            self.open(context, item.path, line);
        }
    }

    fn open(&mut self, context: &egui::Context, path: PathBuf, line: Option<usize>) {
        let same = |t: &Tab| t.path.as_deref().is_some_and(|p| p == path || cfg!(windows) && p.to_string_lossy().eq_ignore_ascii_case(&path.to_string_lossy()));
        if let Some(index) = self.tabs.iter().position(same) {
            self.show(index);
            if let Some(line) = line {
                self.go(line);
            }
            return;
        }
        if self.loading.iter().any(|(p, ..)| *p == path) {
            return;
        }
        if path.is_dir() {
            self.session.folder = Some(path);
            self.look.folder = true;
        } else if path.metadata().is_ok_and(|m| m.len() > QUICK) {
            let target = path.clone();
            self.loading.push((path, line, Some(work(context, move || read(&target, None)))));
        } else {
            let result = read(&path, None);
            self.opened(path, line, result);
        }
    }

    fn opened(&mut self, path: PathBuf, line: Option<usize>, result: Result<Loaded>) {
        let Some((document, stamp)) = self.report(result) else { return };
        self.session.recent.retain(|p| *p != path);
        self.session.recent.insert(0, path.clone());
        self.session.recent.truncate(20);
        self.add(document, Some(path), String::new());
        let warning = self.tab().and_then(|tab| {
            tab.stamp = stamp;
            tab.guard()
        });
        if let Some(warning) = warning {
            self.say(warning, false);
        }
        if let Some(line) = line {
            self.go(line);
        }
    }

    /// Tới một dòng và cho con trỏ hiện ra.
    fn go(&mut self, line: usize) {
        let side = self.side;
        if let Some(tab) = self.tab() {
            let place = tab.document.line_start(line.min(tab.document.lines() - 1));
            tab.document.set_carets(vec![Caret::at(place)]);
            tab.panes[side].reveal(&tab.document);
        }
    }

    fn reveal(&mut self) {
        let side = self.side;
        if let Some(tab) = self.tab() {
            tab.sync();
            tab.panes[side].reveal(&tab.document);
        }
    }

    fn act(&mut self, command: Command) {
        let look = self.look.clone();
        let Some(tab) = self.tab() else { return };
        if command.edits() && tab.read_only {
            return self.say(tr("This file is open for reading only. Turn that off in the View menu.", "File này đang mở chỉ để đọc. Tắt ở menu Xem."), false);
        }
        let scene = tab.scene(&look);
        perform(&mut tab.document, &scene, &command);
        if let Some(steps) = self.recording.as_mut().filter(|s| s.len() < 10_000) {
            steps.push(Step::Do(command));
        }
        self.reveal();
    }

    fn climb(&mut self, by: isize, extend: bool) {
        let side = self.side;
        if let Some(tab) = self.tab() {
            tab.panes[side].rows.climb(&mut tab.document, by, extend);
        }
        if let Some(steps) = self.recording.as_mut().filter(|s| s.len() < 10_000) {
            steps.push(Step::Climb { by, extend });
        }
        self.reveal();
    }

    /// Chạy macro `times` lần; 0 là tới hết file.
    fn play(&mut self, steps: &[Step], times: usize) {
        let recording = self.recording.take();
        let most = if times == 0 { 100_000 } else { times };
        // Cả lần chạy là một bước hoàn tác, trừ khi chính macro có hoàn tác.
        let bundle = !steps.iter().any(|s| matches!(s, Step::Do(Command::Undo | Command::Redo)));
        if let Some(tab) = self.tab().filter(|_| bundle) {
            tab.document.bundle(true);
        }
        let start = Instant::now();
        'all: for _ in 0..most {
            let before = self.tab().map(|t| t.document.caret().head);
            for step in steps {
                if start.elapsed() > Duration::from_secs(10) {
                    self.say(tr("The macro was stopped because it ran for too long.", "Đã dừng macro vì nó chạy quá lâu."), false);
                    break 'all;
                }
                match step.clone() {
                    Step::Do(command) => self.act(command),
                    Step::Climb { by, extend } => self.climb(by, extend),
                    Step::Find { text, back } => {
                        let Ok(finder) = fc_text::Finder::new(&text, fc_text::Mode::Plain, false, false) else { break };
                        // Vòng lại từ đầu hoặc không thấy nữa là hết việc.
                        if self.tab().and_then(|t| t.document.find(&finder, back)).is_none_or(|turned| turned && times == 0) {
                            break 'all;
                        }
                    }
                }
            }
            let Some(tab) = self.tab() else { break };
            let head = tab.document.caret().head;
            if times == 0 && (head >= tab.document.len() || Some(head) == before) {
                break;
            }
        }
        if let Some(tab) = self.tab().filter(|_| bundle) {
            tab.document.bundle(false);
        }
        self.recording = recording;
        self.reveal();
    }

    fn seek(&mut self, back: bool) {
        let Some(finder) = self.search.finder.clone() else {
            return self.start_search(Scope::Here);
        };
        let Some(tab) = self.tab() else { return };
        match tab.document.find(&finder, back) {
            None => self.say(tr("Not found", "Không thấy"), false),
            Some(true) => self.say(tr("Went past the end and continued from the other side.", "Đã hết văn bản, tìm tiếp từ đầu kia."), true),
            Some(false) => self.message = None,
        }
        let plain = !self.search.is_regex();
        if let Some(steps) = self.recording.as_mut().filter(|_| plain) {
            steps.push(Step::Find { text: self.search.query.clone(), back });
        }
        self.reveal();
    }

    fn start_search(&mut self, scope: Scope) {
        let chosen = self.tab().map(|t| t.document.slice(t.document.caret().range()).into_owned()).unwrap_or_default();
        if scope == Scope::Folder && self.search.folder.is_empty() {
            let folder = self.session.folder.clone().or_else(|| self.tab().and_then(|t| t.path.as_deref()?.parent().map(Path::to_owned)));
            self.search.folder = folder.map(|f| f.display().to_string()).unwrap_or_default();
        }
        self.search.start(&chosen, scope);
    }

    fn answer(&mut self, context: &egui::Context, ask: Ask) {
        if let Ask::Go(hit) = ask {
            if hit.path.is_absolute() {
                self.open(context, hit.path.clone(), Some(hit.line));
            } else if let Some(index) = self.tabs.iter().position(|t| t.path.is_none() && Path::new(&t.name) == hit.path) {
                self.show(index);
            }
            let side = self.side;
            if let Some(tab) = self.tab().filter(|t| hit.line < t.document.lines()) {
                let start = tab.document.line_start(hit.line) + hit.start;
                tab.document.set_carets(vec![Caret { anchor: start, head: start + hit.length, column: None }]);
                tab.panes[side].reveal(&tab.document);
            }
            context.memory_mut(|m| m.request_focus(keys_id()));
            return;
        }
        let Some(finder) = self.search.finder.clone() else { return };
        let (with, scope) = (self.search.with().to_owned(), self.search.scope);
        let chosen_only = self.search.chosen_only;
        let side = self.side;
        let read_only = self.tab().is_some_and(|t| t.read_only);
        match ask {
            Ask::Next(back) => self.seek(back),
            Ask::Replace | Ask::ReplaceAll if read_only && scope == Scope::Here => self.say(tr("This file is open for reading only. Turn that off in the View menu.", "File này đang mở chỉ để đọc. Tắt ở menu Xem."), false),
            Ask::Replace => {
                if self.tab().is_some_and(|t| t.document.replace_one(&finder, &with).is_none()) {
                    self.say(tr("Not found", "Không thấy"), false);
                }
                self.reveal();
            }
            Ask::ReplaceAll => {
                let (mut count, mut trouble) = (0, None);
                let all = scope == Scope::Open;
                for (index, tab) in self.tabs.iter_mut().enumerate().filter(|(i, t)| if all { !t.read_only } else { *i == self.shown[side] }) {
                    let _ = index;
                    let within = (chosen_only && !all).then(|| tab.document.caret().range());
                    match tab.document.replace_all(&finder, &with, within) {
                        Ok(replaced) => count += replaced,
                        Err(error) => trouble = Some(error),
                    }
                    tab.sync();
                }
                match trouble {
                    Some(error) => self.say(format!("{error:#}"), false),
                    None => self.say(format!("{count} {}", tr("replaced", "chỗ đã thay")), count > 0),
                }
                self.reveal();
            }
            Ask::Count => {
                let count = self.tab().map_or(0, |t| finder.all(&t.document.whole()).count());
                self.say(format!("{count} {}", tr("matches", "chỗ khớp")), count > 0);
            }
            Ask::SelectAll => {
                if self.tab().is_some_and(|t| t.document.select_all_found(&finder) == 0) {
                    self.say(tr("Not found", "Không thấy"), false);
                }
                context.memory_mut(|m| m.request_focus(keys_id()));
                self.reveal();
            }
            Ask::Mark => {
                let count = self.tab().map_or(0, |t| t.document.mark_found(&finder));
                self.say(format!("{count} {}", tr("lines bookmarked", "dòng đã đánh dấu")), count > 0);
            }
            Ask::List => {
                let here = self.shown[side];
                let hits = self.tabs.iter_mut().enumerate().filter(|(i, _)| scope == Scope::Open || *i == here).flat_map(|(_, t)| {
                    let name = t.path.clone().unwrap_or_else(|| t.name.clone().into());
                    t.document.hits(&name, &finder)
                });
                let hits = hits.collect();
                self.search.list(hits);
            }
            Ask::Go(_) => {}
        }
    }

    fn save(&mut self, index: usize) -> bool {
        let Some(tab) = self.tabs.get(index) else { return false };
        match tab.path.clone() {
            // Nút "Lưu thành..." vẫn dùng được.
            Some(_) if tab.read_only => {
                self.say(tr("This file is open for reading only. Turn that off in the View menu.", "File này đang mở chỉ để đọc. Tắt ở menu Xem."), false);
                false
            }
            Some(path) if path.exists() && modified(&path) != tab.stamp => {
                self.dialog = Some(Dialog::Conflict(tab.id));
                false
            }
            Some(path) => self.save_to(index, path),
            None => self.save_as(index),
        }
    }

    fn save_to(&mut self, index: usize, path: PathBuf) -> bool {
        let Some(tab) = self.tabs.get_mut(index) else { return false };
        match tab.document.save(&path) {
            Ok(()) => {
                let new = tab.path.as_deref() != Some(&path);
                tab.saved(&path);
                if new && !tab.fixed {
                    let first: String = tab.document.line(0).chars().take(200).collect();
                    tab.set_language(Language::of(Some(&path), &first));
                }
                self.session.recent.retain(|p| *p != path);
                self.session.recent.insert(0, path.clone());
                self.session.recent.truncate(20);
                self.say(format!("{} {}", tr("Saved", "Đã lưu"), file_name(&path)), true);
                true
            }
            Err(error) => {
                let denied = error.chain().any(|e| e.downcast_ref::<std::io::Error>().is_some_and(|e| e.kind() == std::io::ErrorKind::PermissionDenied));
                if denied && cfg!(windows) {
                    self.dialog = Some(Dialog::Denied(tab.id, path));
                } else {
                    self.say(format!("{error:#}"), false);
                }
                false
            }
        }
    }

    /// Nhờ bản chạy bằng quyền quản trị chép nội dung vào file được bảo vệ.
    #[cfg(windows)]
    fn save_elevated(&mut self, id: u64, path: PathBuf) {
        let Some(index) = self.by_id(id) else { return };
        let result = (|| {
            let data = self.tabs[index].document.bytes()?;
            let temporary = std::env::temp_dir().join(format!("CtrlAltKit-{}-{id}.tmp", std::process::id()));
            std::fs::write(&temporary, &data)?;
            let done = crate::elevate::run(&["--put-file", &temporary.display().to_string(), &path.display().to_string(), &digest(&data)]);
            let _ = std::fs::remove_file(&temporary);
            anyhow::ensure!(done?, "{} {}", tr("The file could not be written:", "Không ghi được file:"), path.display());
            Ok(())
        })();
        if self.report(result).is_some() {
            let tab = &mut self.tabs[index];
            tab.document.mark_saved();
            tab.saved(&path);
            self.say(format!("{} {}", tr("Saved", "Đã lưu"), file_name(&path)), true);
        }
    }

    fn save_as(&mut self, index: usize) -> bool {
        let Some(tab) = self.tabs.get(index) else { return false };
        let mut dialog = rfd::FileDialog::new().add_filter("*.*", &["*"]).add_filter(tr("Text", "Chữ"), &["txt"]);
        match &tab.path {
            Some(path) => {
                dialog = dialog.set_file_name(file_name(path));
                if let Some(folder) = path.parent() {
                    dialog = dialog.set_directory(folder);
                }
            }
            None => {
                // Lấy chữ ở dòng đầu làm tên gợi ý.
                let line = tab.document.line(0);
                let name: String = line.trim().chars().filter(|c| !c.is_control() && !"\\/:*?\"<>|".contains(*c)).take(50).collect();
                dialog = dialog.set_file_name(format!("{}.txt", if name.trim().is_empty() { tab.name.clone() } else { name.trim().trim_end_matches('.').to_owned() }));
            }
        }
        dialog.save_file().is_some_and(|path| self.save_to(index, path))
    }

    fn save_all(&mut self) {
        for index in 0..self.tabs.len() {
            if self.tabs[index].document.is_changed() && !self.tabs[index].is_blank() && !self.save(index) {
                break;
            }
        }
    }

    /// Đóng các tab này; tab nào chưa lưu thì hỏi từng cái.
    fn close(&mut self, mut ids: Vec<u64>) {
        while let Some(id) = ids.first().copied() {
            let Some(index) = self.by_id(id) else {
                ids.remove(0);
                continue;
            };
            if self.tabs[index].document.is_changed() && !self.tabs[index].is_blank() {
                self.show(index);
                self.dialog = Some(Dialog::Unsaved(ids));
                return;
            }
            self.drop_tab(index);
            ids.remove(0);
        }
    }

    fn drop_tab(&mut self, index: usize) {
        let tab = self.tabs.remove(index);
        if let Some(path) = tab.path {
            self.closed.retain(|p| *p != path);
            self.closed.push(path);
        }
        for shown in &mut self.shown {
            if *shown > index || *shown >= self.tabs.len() {
                *shown = shown.saturating_sub(1);
            }
        }
        self.suggestion = None;
        self.compare = None;
        if self.tabs.is_empty() {
            self.split = false;
            self.side = 0;
            self.blank();
        }
    }

    /// `coding`: bảng mã người dùng vừa chọn. Không có thì theo lần chọn trước, chưa từng chọn thì đoán lại.
    fn reload(&mut self, index: usize, coding: Option<Coding>) {
        let Some((path, tail)) = self.tabs.get(index).and_then(|t| Some((t.path.clone()?, t.tail))) else { return };
        let coding = coding.or(self.tabs[index].coded);
        let Some((mut fresh, stamp)) = self.report(read(&path, coding)) else { return };
        let text = fresh.whole();
        let tab = &mut self.tabs[index];
        tab.document.set_text(&text);
        (tab.document.coding, tab.document.newline) = (fresh.coding, fresh.newline);
        tab.document.mark_saved();
        (tab.document.mixed, tab.document.broken) = (fresh.mixed, fresh.broken);
        (tab.stamp, tab.backup, tab.asked, tab.coded, tab.picked) = (stamp, None, None, coding, false);
        let warning = tab.guard();
        if tail {
            tab.document.set_carets(vec![Caret::at(tab.document.len())]);
        }
        tab.sync();
        if tail {
            let document = &tab.document;
            tab.panes.iter_mut().for_each(|p| p.reveal(document));
        }
        if let Some(warning) = warning {
            self.say(warning, false);
        }
    }

    /// Chương trình khác vừa ghi vào file đang mở.
    fn watch(&mut self, context: &egui::Context) {
        let pause = Duration::from_millis(if self.tabs.iter().any(|t| t.tail) { 500 } else { 2000 });
        if self.looked_at.elapsed() < pause {
            return context.request_repaint_after(pause);
        }
        self.looked_at = Instant::now();
        context.request_repaint_after(pause);
        for index in 0..self.tabs.len() {
            let tab = &mut self.tabs[index];
            let Some(now) = tab.path.as_deref().and_then(modified) else { continue };
            if Some(now) == tab.stamp {
                continue;
            }
            if !tab.document.is_changed() {
                let (name, quiet) = (tab.title(), tab.tail);
                self.reload(index, None);
                if !quiet && !self.tabs[index].guarded {
                    self.say(format!("{name}: {}", tr("changed on disk, so it was read again.", "đã đổi trên đĩa nên được đọc lại.")), true);
                }
            } else if tab.asked != Some(now) && self.dialog.is_none() && self.shown.contains(&index) {
                tab.asked = Some(now);
                self.dialog = Some(Dialog::Outside(tab.id));
            }
        }
    }

    fn suggest(&mut self, asked: bool) {
        self.suggestion = None;
        let wanted = asked || self.look.suggest;
        let Some(tab) = self.tab().filter(|_| wanted) else { return };
        if tab.document.carets().len() > 1 || !tab.document.caret().is_empty() || !asked && tab.language.is_plain() {
            return;
        }
        let (start, list) = fc_text::words(&tab.document, if asked { 1 } else { 3 }, 10);
        if !list.is_empty() {
            self.suggestion = Some(Suggestion { start, list, at: 0, revision: tab.document.revision() });
        }
    }

    fn accept(&mut self) {
        let Some(mut suggestion) = self.suggestion.take() else { return };
        let word = suggestion.list.swap_remove(suggestion.at);
        if let Some(tab) = self.tab() {
            let head = tab.document.caret().head;
            tab.document.set_carets(vec![Caret { anchor: suggestion.start, head, column: None }]);
        }
        self.act(Command::Paste(word));
    }

    fn suggestions(&mut self, context: &egui::Context) {
        let side = self.side;
        let fresh = self.suggestion.as_ref().map(|s| s.revision) == self.tab().map(|t| t.document.revision());
        let at = self.tab().and_then(|t| t.panes[side].caret_at);
        let (Some(suggestion), Some(at)) = (self.suggestion.as_mut().filter(|_| fresh), at) else {
            self.suggestion = None;
            return;
        };
        let mut chosen = None;
        egui::Area::new(egui::Id::new("suggestions")).order(egui::Order::Foreground).fixed_pos(at).constrain(true).show(context, |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                for (index, word) in suggestion.list.iter().enumerate() {
                    if ui.selectable_label(index == suggestion.at, RichText::new(word).monospace()).clicked() {
                        chosen = Some(index);
                    }
                }
            });
        });
        if let Some(index) = chosen {
            suggestion.at = index;
            self.accept();
        }
    }

    fn tab_bar(&mut self, ui: &mut egui::Ui) {
        let (mut show, mut close, mut drag) = (None, None, None);
        let current = self.shown[self.side];
        let other = self.split.then(|| self.shown[1 - self.side]);
        egui::ScrollArea::horizontal().id_salt("tabs").scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                for index in 0..self.tabs.len() {
                    let tab = &self.tabs[index];
                    let changed = tab.document.is_changed() && !tab.is_blank();
                    let mut text = RichText::new(format!("{}{}", if changed { "● " } else { "" }, tab.title()));
                    if Some(index) == other {
                        text = text.underline();
                    }
                    if index == current {
                        text = text.color(egui::Color32::WHITE);
                    }
                    let hint = tab.path.as_deref().map_or_else(|| tr("Not saved yet", "Chưa lưu").to_owned(), |p| p.display().to_string());
                    let response = ui.add(egui::Button::new(text).selected(index == current).sense(egui::Sense::click_and_drag())).on_hover_text(hint);
                    if index == current && ui.memory(|m| m.data.get_temp::<usize>(egui::Id::new("shown-tab"))) != Some(index) {
                        response.scroll_to_me(None);
                        ui.memory_mut(|m| m.data.insert_temp(egui::Id::new("shown-tab"), index));
                    }
                    if response.clicked() || response.drag_started() {
                        show = Some(index);
                    }
                    if response.middle_clicked() {
                        close = Some(vec![tab.id]);
                    }
                    if let Some(from) = ui.ctx().data(|d| d.get_temp::<usize>(egui::Id::new("dragged-tab"))).filter(|from| *from != index) {
                        if ui.input(|i| i.pointer.latest_pos().is_some_and(|p| response.rect.contains(p))) {
                            drag = Some((from, index));
                        }
                    }
                    if response.dragged() {
                        ui.ctx().data_mut(|d| d.insert_temp(egui::Id::new("dragged-tab"), index));
                    }
                    response.context_menu(|ui| {
                        let id = tab.id;
                        let rest = |keep: &dyn Fn(usize) -> bool| self.tabs.iter().enumerate().filter(|(i, _)| !keep(*i)).map(|(_, t)| t.id).collect::<Vec<_>>();
                        if item(ui, true, tr("Close", "Đóng"), "Ctrl+W") {
                            close = Some(vec![id]);
                        }
                        if item(ui, self.tabs.len() > 1, tr("Close the others", "Đóng các tab khác"), "") {
                            close = Some(rest(&|i| i == index));
                        }
                        if item(ui, index + 1 < self.tabs.len(), tr("Close the ones to the right", "Đóng các tab bên phải"), "") {
                            close = Some(rest(&|i| i <= index));
                        }
                        if let Some(path) = &tab.path {
                            ui.separator();
                            if item(ui, true, tr("Copy the path", "Chép đường dẫn"), "") {
                                ui.ctx().copy_text(path.display().to_string());
                            }
                            if item(ui, true, tr("Show in its folder", "Mở thư mục chứa"), "") {
                                super::show_in_folder(path);
                            }
                        }
                    });
                    if ui.add(egui::Button::new("×").small().frame(false)).clicked() {
                        close = Some(vec![self.tabs[index].id]);
                    }
                    ui.add_space(8.0);
                }
                if ui.add(egui::Button::new("+").small()).on_hover_text("Ctrl+N").clicked() {
                    close = Some(Vec::new());
                }
            });
        });
        if !ui.input(|i| i.pointer.any_down()) {
            ui.ctx().data_mut(|d| d.remove::<usize>(egui::Id::new("dragged-tab")));
        }
        if let Some(index) = show {
            self.show(index);
        }
        if let Some((from, to)) = drag.filter(|(from, to)| *from < self.tabs.len() && *to < self.tabs.len()) {
            let shown = self.shown.map(|i| self.tabs[i].id);
            let tab = self.tabs.remove(from);
            self.tabs.insert(to, tab);
            self.shown = shown.map(|id| self.by_id(id).unwrap_or(0));
            ui.ctx().data_mut(|d| d.insert_temp(egui::Id::new("dragged-tab"), to));
        }
        match close {
            Some(ids) if ids.is_empty() => self.blank(),
            Some(ids) => self.close(ids),
            None => {}
        }
    }

    fn editors(&mut self, context: &egui::Context, ui: &mut egui::Ui, active: bool) {
        let theme = Theme::named(&self.look.theme);
        if let Some(compare) = &mut self.compare {
            if !compare.show(ui, self.look.size, self.look.tab, theme) {
                self.compare = None;
            }
            return;
        }
        let whole = ui.available_rect_before_wrap();
        let middle = whole.center().x;
        let areas = if self.split { [egui::Rect::from_min_max(whole.min, egui::pos2(middle - 2.0, whole.bottom())), egui::Rect::from_min_max(egui::pos2(middle + 2.0, whole.top()), whole.max)] } else { [whole, egui::Rect::NOTHING] };
        let finder = self.search.finder.clone().filter(|_| self.search.open);
        let mut texts = Vec::new();
        for side in 0..if self.split { 2 } else { 1 } {
            let side = if self.split { side } else { self.side };
            let area = if self.split { areas[side] } else { whole };
            let Some(tab) = self.tabs.get_mut(self.shown[side]) else { continue };
            let look = Look { tab: tab.tab, ..self.look.clone() };
            let scenery = Scenery { look: &look, theme, painter: &mut tab.painter, finder: finder.as_ref(), active: active && side == self.side };
            let id = (tab.id, side);
            let shown = ui.push_id(id, |ui| tab.panes[side].show(ui, area, &mut tab.document, scenery)).inner;
            texts.extend(shown.texts);
            if shown.touched {
                self.side = side;
                self.suggestion = None;
                context.memory_mut(|m| m.request_focus(keys_id()));
            }
            if let Some(at) = shown.menu {
                self.menu = Some(at);
            }
            if shown.zoom != 1.0 && shown.zoom != 0.0 {
                self.look.size = (self.look.size * shown.zoom).clamp(8.0, 48.0);
            }
            if let Some(link) = shown.link {
                context.open_url(egui::OpenUrl::new_tab(link));
            }
        }
        if self.split {
            ui.painter().vline(middle, whole.y_range(), ui.visuals().widgets.noninteractive.bg_stroke);
        }
        self.fonts.ensure(context, texts.into_iter());
    }

    fn status(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let side = self.side;
            let recording = self.recording.is_some();
            let busy = !self.loading.is_empty();
            let Some(tab) = self.tabs.get(self.shown[side]) else { return };
            let (document, caret) = (&tab.document, tab.document.caret());
            let line = document.line_of(caret.head);
            let column = tab.panes[side].rows.column(document, caret.head);
            ui.label(format!("{} {}, {} {}", tr("Line", "Dòng"), line + 1, tr("column", "cột"), column + 1));
            let chosen: usize = document.carets().iter().map(|c| c.range().len()).sum();
            if document.carets().len() > 1 {
                ui.separator();
                ui.label(format!("{} {}", document.carets().len(), tr("carets", "con trỏ")));
            }
            if chosen > 0 {
                ui.separator();
                ui.label(format!("{} {chosen}", tr("Selected", "Đã chọn")));
            }
            ui.separator();
            ui.weak(format!("{} {}, {} {}", document.lines(), tr("lines", "dòng"), document.len(), tr("characters", "ký tự")));
            if busy {
                ui.spinner();
            }
            if recording {
                ui.colored_label(FAILURE, tr("● Recording a macro", "● Đang ghi macro"));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                self.formats(ui);
                if let Some((text, good, _)) = &self.message {
                    let color = if *good { ui.visuals().text_color() } else { FAILURE };
                    ui.add(egui::Label::new(RichText::new(text).color(color)).truncate());
                }
            });
        });
        if let Some((_, good, since)) = &self.message {
            let life = Duration::from_secs(if *good { 5 } else { 20 });
            if since.elapsed() > life {
                self.message = None;
            } else {
                ui.ctx().request_repaint_after(life - since.elapsed());
            }
        }
    }

    fn poll(&mut self, context: &egui::Context) {
        while let Ok(items) = self.inbox.try_recv() {
            self.receive(context, items);
        }
        for (path, line, mut thread) in std::mem::take(&mut self.loading) {
            match finished(&mut thread) {
                Some(result) => self.opened(path, line, result),
                None => self.loading.push((path, line, thread)),
            }
        }
        if let Some((text, good)) = self.search.poll(context) {
            self.say(text, good);
        }
        let dropped: Vec<PathBuf> = context.input(|i| i.raw.dropped_files.iter().filter_map(|f| f.path.as_deref().map(composed)).collect());
        for path in dropped {
            self.open(context, path, None);
        }
        self.watch(context);
        // Giữ hộ chữ chưa lưu đều đặn, để tắt máy đột ngột cũng không mất.
        if self.kept_at.elapsed() > Duration::from_secs(5) && !context.input(|i| i.pointer.any_down()) {
            self.keep();
        }
    }
}

/// Mã kiểm của nội dung, để bản chạy bằng quyền quản trị biết đúng là nó.
#[cfg(windows)]
fn digest(data: &[u8]) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(data).iter().map(|b| format!("{b:02x}")).collect()
}

/// Phần chạy bằng quyền quản trị: chép nội dung từ file tạm vào đúng file người dùng đang lưu.
#[cfg(windows)]
pub fn put_file(from: &Path, to: &Path, code: &str) -> Result<()> {
    let data = std::fs::read(from)?;
    anyhow::ensure!(digest(&data) == code, "{}", tr("The data changed on the way.", "Dữ liệu đã bị đổi giữa chừng."));
    anyhow::ensure!(to.is_absolute() && !to.is_dir(), "{}", to.display());
    std::fs::write(to, data)?;
    Ok(())
}

fn newline_name(newline: Newline) -> &'static str {
    match newline {
        Newline::Windows => "CRLF",
        Newline::Unix => "LF",
        Newline::Mac => "CR",
    }
}

impl eframe::App for Notepad {
    fn update(&mut self, context: &egui::Context, _frame: &mut eframe::Frame) {
        if self.asked.now(context) {
            let file = self.tab().and_then(|t| t.path.clone()).filter(|p| p.exists());
            self.report(open_command(file.as_slice()));
        }
        self.poll(context);
        if context.input(|i| i.viewport().close_requested()) && !self.allow_close && !self.keep() {
            context.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.dialog = Some(Dialog::Leave);
        }
        let here = keys_id();
        let other = context.memory(|m| m.focused().is_some_and(|f| f != here));
        let idle = self.dialog.is_none() && self.compare.is_none();
        let active = idle && !other && self.menu.is_none() && !context.memory(|m| m.any_popup_open());
        if idle {
            self.keys(context, active);
        }
        if active {
            super::hold_keys(context, here);
        }
        let title = self.tab().map(|t| format!("{}{} - Ctrl-Alt-Kit", if t.document.is_changed() && !t.is_blank() { "● " } else { "" }, t.title())).unwrap_or_default();
        if title != self.title {
            context.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.title = title;
        }
        egui::TopBottomPanel::top("menu").show(context, |ui| {
            ui.add_space(2.0);
            self.menus(context, ui);
            self.tab_bar(ui);
            if self.search.open {
                ui.separator();
                if let Some(ask) = self.search.bar(context, ui) {
                    self.answer(context, ask);
                }
            }
            ui.add_space(2.0);
        });
        egui::TopBottomPanel::bottom("status").show(context, |ui| {
            ui.add_space(2.0);
            self.status(ui);
            ui.add_space(1.0);
        });
        if self.search.hits.is_some() {
            egui::TopBottomPanel::bottom("results").resizable(true).default_height(200.0).show(context, |ui| {
                ui.add_space(4.0);
                if let Some(ask) = self.search.results(ui) {
                    self.answer(context, ask);
                }
            });
        }
        if self.look.functions || self.look.folder {
            egui::SidePanel::left("side").resizable(true).default_width(240.0).show(context, |ui| self.side_panel(context, ui));
        }
        egui::CentralPanel::default().frame(egui::Frame::new()).show(context, |ui| self.editors(context, ui, active));
        self.suggestions(context);
        self.context_menu(context);
        self.dialogs(context);
        if self.look != self.saved && !context.input(|i| i.pointer.any_down()) {
            self.saved = self.look.clone();
            let _ = save_json(look_path(), &self.look);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn indentation_is_read_from_the_file() {
        let look = Look::default();
        let of = |text: &str| indent_of(&Document::from_text(text), &look);
        assert_eq!(of("a\n  b\n    c\n  d\n  e"), (2, true));
        assert_eq!(of("a\n\tb\n\t\tc\n\td"), (4, false));
        assert_eq!(of("a\n    b\n        c\n    d\n\n    e"), (4, true));
        assert_eq!(of("một dòng"), (4, true));
    }

    #[test]
    fn files_that_saving_would_damage_are_locked() {
        let folder = tempfile::tempdir().unwrap();
        let look = Look::default();
        let open = |name: &str, data: &[u8], coding| {
            let path = folder.path().join(name);
            std::fs::write(&path, data).unwrap();
            Tab::new(1, read(&path, coding).unwrap().0, Some(path), String::new(), &look)
        };
        let mut tab = open("ảnh.bin", b"MZ\x90\0\x03\0\0\0\x04\0\0\0\xff\xff", None);
        assert!(tab.guard().is_some() && tab.read_only);
        let mut tab = open("hỏng.txt", b"abc \xff\xfe\x80 d", Some(Coding::Utf8));
        assert!(tab.guard().is_some() && tab.read_only);
        // Đã lưu thành file khác thì nội dung ở đây là nội dung của file ấy.
        tab.saved(&folder.path().join("khác.txt"));
        assert!(!tab.read_only && tab.guard().is_none());
        let mut tab = open("chữ.txt", "chữ".as_bytes(), None);
        assert!(tab.guard().is_none() && !tab.read_only);
        // Người dùng tự khoá thì không tự mở.
        tab.read_only = true;
        tab.saved(&folder.path().join("chữ.txt"));
        assert!(tab.guard().is_none() && tab.read_only);
    }

    #[cfg(windows)]
    #[test]
    fn only_the_right_data_is_put_in_place() {
        let folder = tempfile::tempdir().unwrap();
        let (from, to) = (folder.path().join("a"), folder.path().join("b"));
        std::fs::write(&from, "mới").unwrap();
        std::fs::write(&to, "cũ").unwrap();
        assert!(put_file(&from, &to, "sai").is_err());
        assert!(put_file(&from, Path::new("b"), &digest("mới".as_bytes())).is_err());
        assert_eq!(std::fs::read_to_string(&to).unwrap(), "cũ");
        put_file(&from, &to, &digest("mới".as_bytes())).unwrap();
        assert_eq!(std::fs::read_to_string(&to).unwrap(), "mới");
    }
}
