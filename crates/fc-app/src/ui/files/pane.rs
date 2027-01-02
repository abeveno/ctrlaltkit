//! Một khung: các tab, danh sách file và chỗ đang đứng.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::{Result, bail};
use eframe::egui::text::LayoutJob;
use eframe::egui::{self, Align2, Color32, FontId, Key, Rect, RichText, Sense, Stroke, pos2, vec2};
use fc_capture::tr;
use fc_files::extract::list_inside;
use fc_files::list::{self, Item, matches, sort};
use fc_files::system::{Drive, DriveKind, Watch};
use fc_files::{Progress, transfer};
use fc_remote::files;
use fc_tools::archive::{self, Listing};
use fc_tools::output::readable_size;
use fc_view::Kind;
use fc_view::kind::by_name;
use serde::{Deserialize, Serialize};

use super::{Command, Look};
use crate::ui::remote::Accounts;
use crate::ui::tools::{finished, work};
use crate::ui::viewer::date;
use crate::ui::viewer::scroll::{BAR, Scroller};
use crate::ui::viewer::thumbs::{Thumbs, tile};
use crate::ui::{ACCENT, FAILURE, fonts};

pub const MARKED: Color32 = Color32::from_rgb(0xe8, 0x7a, 0x3c);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Place {
    Folder(PathBuf),
    Archive { file: PathBuf, inside: Vec<String> },
    /// Thư mục trên một máy chủ. Đường dẫn trống: nơi máy chủ đưa tới khi đăng nhập.
    Remote { server: String, path: String },
}

impl Place {
    pub fn path(&self) -> PathBuf {
        match self {
            Place::Folder(folder) => folder.clone(),
            Place::Archive { file, inside } => inside.iter().fold(file.clone(), |path, part| path.join(part)),
            Place::Remote { path, .. } => PathBuf::from(path),
        }
    }

    /// Một thư mục khác cùng nơi với nó: cùng máy chủ, hay cùng máy này.
    pub fn at(&self, path: &Path) -> Place {
        match self {
            Place::Remote { server, .. } => Place::Remote { server: server.clone(), path: files::remote(path) },
            _ => Place::Folder(path.to_owned()),
        }
    }

    /// Nơi chứa nó, và mục mà con trỏ nên đứng vào khi lùi ra.
    fn parent(&self) -> Option<(Place, PathBuf)> {
        let path = self.path();
        match self {
            Place::Archive { file, inside } if !inside.is_empty() => Some((Place::Archive { file: file.clone(), inside: inside[..inside.len() - 1].to_vec() }, path)),
            Place::Remote { server, path: text } if text.len() > 1 => Some((Place::Remote { server: server.clone(), path: files::split(text).0.to_owned() }, path)),
            Place::Remote { .. } => None,
            _ => Some((Place::Folder(path.parent()?.to_owned()), path)),
        }
    }

    fn name(&self, accounts: &Accounts) -> String {
        let path = self.path();
        if let Place::Remote { server, path } = self {
            return if path.len() > 1 { files::split(path).1.to_owned() } else { accounts.title(server) };
        }
        path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned())
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum Order {
    #[default]
    Name,
    Extension,
    Size,
    Modified,
}

impl Order {
    fn key(self) -> list::Key {
        match self {
            Order::Name => list::Key::Name,
            Order::Extension => list::Key::Extension,
            Order::Size => list::Key::Size,
            Order::Modified => list::Key::Modified,
        }
    }
}

struct Loaded {
    place: Place,
    items: Vec<Item>,
    listing: Option<Arc<Listing>>,
    free: Option<u64>,
}

pub struct Tab {
    pub place: Place,
    accounts: Arc<Accounts>,
    items: Vec<Item>,
    /// Những mục đang hiện (đã lọc), theo thứ tự.
    shown: Vec<usize>,
    /// Hàng của con trỏ; hàng 0 là ".." nếu có.
    cursor: usize,
    marked: HashSet<PathBuf>,
    back: Vec<Place>,
    forward: Vec<Place>,
    pub order: Order,
    pub reversed: bool,
    pub filter: Option<String>,
    pub error: Option<String>,
    scroller: Scroller,
    follow: bool,
    wanted: Option<PathBuf>,
    loading: Option<JoinHandle<Result<Loaded>>>,
    since: Instant,
    again: bool,
    listing: Option<Arc<Listing>>,
    pub password: String,
    free: Option<u64>,
    watch: Option<Watch>,
    sizing: Option<JoinHandle<Result<Vec<(PathBuf, u64)>>>>,
}

fn load(place: Place, listing: Option<Arc<Listing>>, password: &str, accounts: &Arc<Accounts>) -> Result<Loaded> {
    let _com = fc_engine::platform::ComGuard::multithreaded();
    Ok(match &place {
        Place::Folder(folder) => Loaded { items: fc_files::list(folder)?, listing: None, free: fc_tools::system::free_space(folder), place },
        Place::Archive { file, inside } => {
            let listing = match listing {
                Some(listing) => listing,
                None => Arc::new(archive::list(file, password)?),
            };
            if listing.locked && listing.items.is_empty() {
                bail!("{}", tr("This archive is locked. Open it with F3 to type the password.", "File nén này bị khoá. Mở bằng F3 để gõ mật khẩu."));
            }
            Loaded { items: list_inside(file, &listing, inside), listing: Some(listing), free: None, place }
        }
        Place::Remote { server, path } => {
            let mut lease = accounts.lease(server)?;
            let result = (|| -> Result<Loaded> {
                let start = accounts.known(server).map(|s| s.folder.trim().to_owned()).unwrap_or_default();
                let path = match (path.is_empty(), start.starts_with('/')) {
                    (false, _) => path.clone(),
                    (true, true) => start,
                    (true, false) => lease.home()?,
                };
                let path = if path.len() > 1 { path.trim_end_matches('/').to_owned() } else { path };
                let items = lease.list(&path)?;
                let free = lease.free_space(&path);
                Ok(Loaded { items, listing: None, free, place: Place::Remote { server: server.clone(), path } })
            })();
            lease.doubt = result.is_err();
            result?
        }
    })
}

impl Tab {
    pub fn new(context: &egui::Context, place: Place, order: Order, reversed: bool, accounts: &Arc<Accounts>) -> Tab {
        let mut tab = Tab {
            place: place.clone(),
            accounts: accounts.clone(),
            items: Vec::new(),
            shown: Vec::new(),
            cursor: 0,
            marked: HashSet::new(),
            back: Vec::new(),
            forward: Vec::new(),
            order,
            reversed,
            filter: None,
            error: None,
            scroller: Scroller::default(),
            follow: true,
            wanted: None,
            loading: None,
            since: Instant::now(),
            again: false,
            listing: None,
            password: String::new(),
            free: None,
            watch: None,
            sizing: None,
        };
        tab.load(context, place);
        tab
    }

    fn load(&mut self, context: &egui::Context, place: Place) {
        let same = matches!((&self.place, &place), (Place::Archive { file: a, .. }, Place::Archive { file: b, .. }) if a == b);
        let listing = self.listing.clone().filter(|_| same && !self.again);
        let (password, accounts) = (self.password.clone(), self.accounts.clone());
        self.since = Instant::now();
        // Danh sách cũ vẫn hiện cho tới khi danh sách mới sẵn sàng.
        self.loading = Some(work(context, move || load(place, listing, &password, &accounts)));
        self.again = false;
    }

    pub fn go(&mut self, context: &egui::Context, place: Place, wanted: Option<PathBuf>) {
        if place != self.place {
            self.back.push(self.place.clone());
            self.forward.clear();
        }
        self.wanted = wanted;
        self.load(context, place);
    }

    /// Nhận danh sách vừa đọc xong; trả về tên các mục để nạp phông chữ.
    fn receive(&mut self, hidden: bool, fonts: &mut fonts::Fonts, context: &egui::Context) {
        if let Some(Ok(sizes)) = finished(&mut self.sizing) {
            for (path, size) in sizes {
                if let Some(item) = self.items.iter_mut().find(|i| i.path == path) {
                    item.size = Some(size);
                }
            }
        }
        let Some(result) = finished(&mut self.loading) else { return };
        match result {
            Ok(loaded) => {
                fonts.ensure(context, loaded.items.iter().map(|i| i.name.clone()));
                let moved = loaded.place != self.place;
                let stay = self.wanted.take().or_else(|| if moved { None } else { self.current().map(|i| i.path.clone()) });
                let row = self.cursor;
                // Đọc lại cùng chỗ thì giữ dung lượng thư mục đã đếm.
                let sizes: Vec<(PathBuf, u64)> = if moved { Vec::new() } else { self.items.iter().filter(|i| i.folder).filter_map(|i| Some((i.path.clone(), i.size?))).collect() };
                self.place = loaded.place;
                self.items = loaded.items;
                for (path, size) in sizes {
                    if let Some(item) = self.items.iter_mut().find(|i| i.path == path) {
                        item.size = Some(size);
                    }
                }
                self.listing = loaded.listing;
                self.free = loaded.free;
                self.error = None;
                if moved {
                    self.marked.clear();
                    self.filter = None;
                    self.watch = None;
                    self.scroller = Scroller::default();
                } else {
                    let there: HashSet<&PathBuf> = self.items.iter().map(|i| &i.path).collect();
                    self.marked.retain(|m| there.contains(m));
                }
                self.arrange(hidden);
                self.cursor = match stay.and_then(|path| self.row_of(&path)) {
                    Some(row) => row,
                    None if moved => 0,
                    None => row.min(self.rows().saturating_sub(1)),
                };
                self.follow = true;
                if self.watch.is_none() {
                    if let Place::Folder(folder) = &self.place {
                        self.watch = Watch::new(folder);
                    }
                }
            }
            Err(error) => {
                self.error = Some(format!("{error:#}"));
                self.back.pop_if_same(&self.place);
            }
        }
    }

    /// Sắp và lọc lại.
    pub fn arrange(&mut self, hidden: bool) {
        sort(&mut self.items, self.order.key(), self.reversed);
        let filter = self.filter.as_deref().unwrap_or("");
        self.shown = (0..self.items.len()).filter(|i| (hidden || !self.items[*i].hidden) && matches(&self.items[*i].name, filter)).collect();
        self.cursor = self.cursor.min(self.rows().saturating_sub(1));
    }

    fn has_up(&self) -> bool {
        self.place.parent().is_some()
    }

    fn rows(&self) -> usize {
        self.shown.len() + usize::from(self.has_up())
    }

    /// Mục ở hàng này; `None` là hàng "..".
    fn at(&self, row: usize) -> Option<&Item> {
        let row = row.checked_sub(usize::from(self.has_up()))?;
        self.items.get(*self.shown.get(row)?)
    }

    fn row_of(&self, path: &Path) -> Option<usize> {
        self.shown.iter().position(|i| self.items[*i].path == path).map(|r| r + usize::from(self.has_up()))
    }

    pub fn current(&self) -> Option<&Item> {
        self.at(self.cursor)
    }

    pub fn select(&mut self, path: &Path) {
        if let Some(row) = self.row_of(path) {
            self.cursor = row;
            self.follow = true;
        } else {
            self.wanted = Some(path.to_owned());
        }
    }

    /// Các mục sẽ bị tác động: những mục đã đánh dấu, hoặc mục ở con trỏ.
    pub fn chosen(&self) -> Vec<Item> {
        let marked: Vec<Item> = self.shown.iter().map(|i| &self.items[*i]).filter(|i| self.marked.contains(&i.path)).cloned().collect();
        if marked.is_empty() { self.current().cloned().into_iter().collect() } else { marked }
    }

    /// Đường dẫn của một mục bên trong file nén.
    pub fn member(&self, item: &Item) -> Option<Vec<String>> {
        let Place::Archive { inside, .. } = &self.place else { return None };
        Some(inside.iter().cloned().chain([item.name.clone()]).collect())
    }

    fn toggle(&mut self, row: usize) {
        if let Some(path) = self.at(row).map(|i| i.path.clone()) {
            if !self.marked.remove(&path) {
                self.marked.insert(path);
            }
        }
    }

    pub fn mark(&mut self, pattern: &str, on: bool, folders: bool) {
        let paths: Vec<PathBuf> = self.shown.iter().map(|i| &self.items[*i]).filter(|i| (folders || !i.folder) && matches(&i.name, pattern)).map(|i| i.path.clone()).collect();
        for path in paths {
            if on { self.marked.insert(path) } else { self.marked.remove(&path) };
        }
    }

    pub fn mark_only(&mut self, paths: impl IntoIterator<Item = PathBuf>) {
        self.marked = paths.into_iter().collect();
    }

    pub fn invert(&mut self) {
        let paths: Vec<PathBuf> = self.shown.iter().map(|i| &self.items[*i]).filter(|i| !i.folder).map(|i| i.path.clone()).collect();
        for path in paths {
            if !self.marked.remove(&path) {
                self.marked.insert(path);
            }
        }
    }

    pub fn clear_marks(&mut self) {
        self.marked.clear();
    }

    pub fn items(&self) -> impl Iterator<Item = &Item> {
        self.shown.iter().map(|i| &self.items[*i])
    }

    /// Đếm dung lượng các thư mục này ở nền.
    pub fn count_sizes(&mut self, context: &egui::Context, all: bool) {
        if self.sizing.is_some() || matches!(self.place, Place::Archive { .. }) {
            return;
        }
        let folders: Vec<PathBuf> = if all { self.items.iter().cloned().collect() } else { self.chosen() }.into_iter().filter(|i| i.folder && !i.link).map(|i| i.path).collect();
        if !folders.is_empty() {
            if let Place::Remote { server, .. } = &self.place {
                let (server, accounts) = (server.clone(), self.accounts.clone());
                let items: Vec<Item> = self.items.iter().filter(|i| folders.contains(&i.path)).cloned().collect();
                self.sizing = Some(work(context, move || Ok(fc_remote::transfer::sizes(&mut *accounts.lease(&server)?, &items))));
                return;
            }
            self.sizing = Some(work(context, move || Ok(folders.into_iter().map(|f| (transfer::size_of(&f, &Progress::default()), f)).map(|(s, f)| (f, s)).collect())));
        }
    }

    pub fn refresh(&mut self, context: &egui::Context) {
        if self.loading.is_none() {
            self.again = true;
            self.load(context, self.place.clone());
        }
    }

    /// Thả thư mục ra, kẻo chính ta giữ nó làm không đổi tên hay xoá được.
    pub fn release(&mut self) {
        self.watch = None;
    }

    pub fn up(&mut self, context: &egui::Context) {
        if let Some((place, from)) = self.place.parent() {
            self.go(context, place, Some(from));
        }
    }

    /// Rời máy chủ, về thư mục gần nhất đã xem trên máy này.
    pub fn leave(&mut self, context: &egui::Context, home: PathBuf) {
        let last = self.back.iter().rev().find(|p| matches!(p, Place::Folder(_))).cloned();
        self.loading = None;
        self.load(context, last.unwrap_or(Place::Folder(home)));
    }

    pub fn step(&mut self, context: &egui::Context, forward: bool) {
        let (from, to) = if forward { (&mut self.forward, &mut self.back) } else { (&mut self.back, &mut self.forward) };
        if let Some(place) = from.pop() {
            to.push(self.place.clone());
            self.load(context, place);
        }
    }
}

trait PopIfSame {
    fn pop_if_same(&mut self, place: &Place);
}

impl PopIfSame for Vec<Place> {
    /// Không tới được nơi mới thì nơi cũ không phải là lịch sử.
    fn pop_if_same(&mut self, place: &Place) {
        if self.last() == Some(place) {
            self.pop();
        }
    }
}

pub struct Pane {
    pub tabs: Vec<Tab>,
    accounts: Arc<Accounts>,
    pub active: usize,
    /// Chữ đang gõ để nhảy tới tên.
    quick: Option<(String, Instant)>,
    /// Đường dẫn đang gõ.
    pub typing: Option<String>,
    anchor: usize,
    visible: usize,
    columns: usize,
}

/// Điều cửa sổ cần làm sau khi vẽ xong một khung.
#[derive(Default)]
pub struct Happened {
    pub focused: bool,
    pub command: Option<Command>,
    pub dropped: Option<Dragged>,
}

/// Những mục đang được kéo, và nơi chúng đang ở.
#[derive(Clone)]
pub struct Dragged {
    pub from: Place,
    pub items: Vec<Item>,
}

fn sign(item: &Item) -> &'static str {
    if item.folder {
        return if item.link { "🔗" } else { "📁" };
    }
    match by_name(&item.path) {
        Some(Kind::Picture) => "🖼",
        Some(Kind::Media) => "🎵",
        Some(Kind::Archive) => "📦",
        Some(Kind::Pdf | Kind::Book | Kind::Office) => "📖",
        Some(Kind::Table) => "📊",
        Some(Kind::Text) => "📝",
        _ => "📄",
    }
}

const ROW: f32 = 22.0;
const CELL: egui::Vec2 = vec2(132.0, 140.0);

impl Pane {
    pub fn new(context: &egui::Context, places: Vec<Place>, active: usize, order: Order, reversed: bool, accounts: &Arc<Accounts>) -> Pane {
        let tabs: Vec<Tab> = places.into_iter().map(|p| Tab::new(context, p, order, reversed, accounts)).collect();
        Pane { active: active.min(tabs.len().saturating_sub(1)), tabs, accounts: accounts.clone(), quick: None, typing: None, anchor: 0, visible: 20, columns: 1 }
    }

    pub fn tab(&mut self) -> &mut Tab {
        &mut self.tabs[self.active]
    }

    pub fn here(&self) -> &Tab {
        &self.tabs[self.active]
    }

    /// Thư mục đang xem trên máy này; `None` khi đang ở trong file nén hay trên máy chủ.
    pub fn folder(&self) -> Option<&Path> {
        match &self.here().place {
            Place::Folder(folder) => Some(folder),
            Place::Archive { .. } | Place::Remote { .. } => None,
        }
    }

    /// Máy chủ đang xem.
    pub fn server(&self) -> Option<&str> {
        match &self.here().place {
            Place::Remote { server, .. } => Some(server),
            _ => None,
        }
    }

    pub fn keep_up(&mut self, context: &egui::Context) {
        let tab = self.tab();
        if tab.since.elapsed() > Duration::from_millis(700) && tab.loading.is_none() && tab.watch.as_ref().is_some_and(Watch::changed) {
            tab.load(context, tab.place.clone());
        }
    }

    fn move_to(&mut self, row: isize, marking: bool) {
        let tab = &mut self.tabs[self.active];
        let last = tab.rows().saturating_sub(1);
        let row = row.clamp(0, last as isize) as usize;
        if marking {
            let (from, to) = (tab.cursor.min(row), tab.cursor.max(row));
            // Như Total Commander: mục con trỏ vừa rời đi được đánh dấu.
            let range = if row > tab.cursor { from..to } else { from + 1..to + 1 };
            range.for_each(|r| tab.toggle(r));
            if row == last && tab.cursor != row {
                tab.toggle(row);
            }
        }
        tab.cursor = row;
        tab.follow = true;
        self.anchor = row;
    }

    fn keys(&mut self, context: &egui::Context, happened: &mut Happened, thumbnails: bool) {
        let columns = if thumbnails { self.columns as isize } else { 1 };
        let row = self.here().cursor as isize;
        let page = (self.visible.max(2) as isize - 1) * columns;
        let pressed = |modifiers: egui::Modifiers, key: Key| context.input_mut(|i| i.consume_key(modifiers, key));
        for (shift, modifiers) in [(true, egui::Modifiers::SHIFT), (false, egui::Modifiers::NONE)] {
            let moves = [(Key::ArrowDown, row + columns), (Key::ArrowUp, row - columns), (Key::PageDown, row + page), (Key::PageUp, row - page), (Key::Home, 0), (Key::End, isize::MAX)];
            for (key, to) in moves {
                if pressed(modifiers, key) {
                    self.quick = None;
                    self.move_to(to, shift);
                }
            }
            if thumbnails {
                for (key, to) in [(Key::ArrowLeft, row - 1), (Key::ArrowRight, row + 1)] {
                    if pressed(modifiers, key) {
                        self.move_to(to, shift);
                    }
                }
            }
        }
        if pressed(egui::Modifiers::NONE, Key::Insert) {
            let row = self.here().cursor;
            self.tab().toggle(row);
            self.move_to(row as isize + 1, false);
        }
        let quick = self.quick.as_ref().is_some_and(|(_, at)| at.elapsed() < Duration::from_millis(1500));
        if !quick {
            self.quick = None;
        }
        if pressed(egui::Modifiers::NONE, Key::Backspace) {
            match &mut self.quick {
                Some((text, at)) => {
                    text.pop();
                    *at = Instant::now();
                }
                None => self.tab().up(context),
            }
        }
        if self.quick.is_some() && pressed(egui::Modifiers::NONE, Key::Escape) {
            self.quick = None;
        }
        let typed: String = context.input(|i| {
            let plain = !i.modifiers.command && !i.modifiers.alt;
            i.events.iter().filter_map(|e| if let egui::Event::Text(t) = e { Some(t.as_str()) } else { None }).filter(|_| plain).collect()
        });
        for letter in typed.chars() {
            if self.quick.is_none() {
                match letter {
                    ' ' => {
                        let row = self.here().cursor;
                        self.tab().toggle(row);
                        if self.here().current().is_some_and(|i| i.folder && i.size.is_none()) {
                            let marked = std::mem::take(&mut self.tab().marked);
                            self.tab().count_sizes(context, false);
                            self.tab().marked = marked;
                        }
                        continue;
                    }
                    '+' => happened.command = Some(Command::MarkBy(true)),
                    '-' => happened.command = Some(Command::MarkBy(false)),
                    '*' => self.tab().invert(),
                    _ => {}
                }
                if "+-*".contains(letter) {
                    continue;
                }
            }
            let (text, at) = self.quick.get_or_insert_with(|| (String::new(), Instant::now()));
            text.push(letter);
            *at = Instant::now();
            let wanted = text.to_lowercase();
            let tab = &mut self.tabs[self.active];
            let found = |begins: bool| {
                (0..tab.rows()).find(|r| tab.at(*r).is_some_and(|i| { let name = i.name.to_lowercase(); if begins { name.starts_with(&wanted) } else { name.contains(&wanted) } }))
            };
            if let Some(row) = found(true).or_else(|| found(false)) {
                tab.cursor = row;
                tab.follow = true;
            }
        }
    }

    /// `active`: khung này đang nhận phím.
    #[allow(clippy::too_many_arguments)]
    pub fn show(&mut self, ui: &mut egui::Ui, active: bool, keys: bool, look: &mut Look, drives: &[Drive], fonts: &mut fonts::Fonts, thumbs: &mut Thumbs) -> Happened {
        let mut happened = Happened::default();
        let context = ui.ctx().clone();
        for tab in &mut self.tabs {
            tab.receive(look.hidden, fonts, &context);
        }
        if keys {
            self.keys(&context, &mut happened, look.thumbnails);
        }
        self.drives(ui, drives, &mut happened);
        self.tab_bar(ui, look);
        self.path_bar(ui, active, look, &mut happened);
        egui::TopBottomPanel::bottom(ui.id().with("foot")).show_separator_line(false).show_inside(ui, |ui| self.foot(ui));
        let area = ui.available_rect_before_wrap();
        let response = ui.allocate_rect(area, Sense::click_and_drag());
        let painter = ui.painter_at(area);
        painter.rect_filled(area, 0.0, ui.visuals().extreme_bg_color);
        let clicked = if look.thumbnails { self.grid(ui, area, active, thumbs) } else { self.rows(ui, area, active, look) };
        self.pointer(ui, &response, clicked, &mut happened);
        response.context_menu(|ui| {
            if let Some(command) = super::context_menu(ui, self) {
                happened.command = Some(command);
            }
        });
        if let Some((text, _)) = &self.quick {
            let at = area.left_bottom() + vec2(10.0, -10.0);
            let galley = ui.painter().layout_no_wrap(format!("🔍 {text}"), FontId::proportional(16.0), ui.visuals().strong_text_color());
            let frame = Rect::from_min_size(at - vec2(0.0, galley.size().y + 10.0), galley.size() + vec2(20.0, 10.0));
            painter.rect(frame, 4.0, ui.visuals().window_fill, Stroke::new(1.0, ACCENT), egui::StrokeKind::Inside);
            painter.galley(frame.min + vec2(10.0, 5.0), galley, Color32::WHITE);
            context.request_repaint_after(Duration::from_millis(300));
        }
        let tab = self.here();
        if tab.loading.is_some() && tab.since.elapsed() > Duration::from_millis(300) {
            ui.put(Rect::from_center_size(area.right_top() + vec2(-30.0, 40.0), vec2(24.0, 24.0)), egui::Spinner::new());
        } else if tab.loading.is_some() {
            context.request_repaint_after(Duration::from_millis(100));
        }
        if let Some(error) = &tab.error {
            // Lỗi của máy chủ có khi dài mấy câu.
            let galley = painter.layout(error.clone(), FontId::proportional(15.0), FAILURE, area.width() - 40.0);
            let frame = Rect::from_center_size(area.center(), galley.size() + vec2(24.0, 16.0));
            painter.rect_filled(frame, 4.0, ui.visuals().window_fill);
            painter.galley(frame.min + vec2(12.0, 8.0), galley, FAILURE);
        }
        happened
    }

    fn drives(&mut self, ui: &mut egui::Ui, drives: &[Drive], happened: &mut Happened) {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 3.0;
            let here = self.folder().map_or_else(PathBuf::new, Path::to_owned);
            for drive in drives {
                let sign = match drive.kind {
                    DriveKind::Fixed => "🖴",
                    DriveKind::Removable => "💾",
                    DriveKind::Network => "🖧",
                    DriveKind::Disc => "💿",
                };
                let response = ui.selectable_label(here.starts_with(&drive.path) && drives.len() > 1, format!("{sign} {}", drive.name));
                if response.clicked() {
                    happened.command = Some(Command::Drive(drive.path.clone()));
                    happened.focused = true;
                }
                if !drive.label.is_empty() {
                    response.on_hover_text(&drive.label);
                }
            }
            let server = self.server().map(str::to_owned);
            if ui.selectable_label(server.is_some(), "🌐").on_hover_text(format!("{} (Ctrl+F)", tr("Servers: FTP, SFTP", "Máy chủ: FTP, SFTP"))).clicked() {
                happened.command = Some(Command::Servers);
                happened.focused = true;
            }
            if let Some(server) = server.and_then(|id| self.accounts.known(&id)) {
                let sign = if server.protocol.is_open() { "🔓" } else { "🔒" };
                let about = if server.protocol.is_open() { tr("This connection is not encrypted.", "Kết nối này không mã hoá.") } else { tr("This connection is encrypted.", "Kết nối này được mã hoá.") };
                ui.label(format!("{sign} {}", server.title())).on_hover_text(format!("{}\n{about}", server.address()));
                if ui.small_button(tr("Disconnect", "Ngắt")).clicked() {
                    happened.command = Some(Command::Disconnect);
                    happened.focused = true;
                }
            }
            if let Some(free) = self.here().free {
                ui.weak(format!("{} {}", tr("free", "trống"), readable_size(free)));
            }
        });
    }

    fn tab_bar(&mut self, ui: &mut egui::Ui, look: &Look) {
        let (mut open, mut close, mut add) = (None, None, false);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            for (index, tab) in self.tabs.iter().enumerate() {
                let response = ui.selectable_label(index == self.active, tab.place.name(&self.accounts)).on_hover_text(tab.place.path().display().to_string());
                if response.clicked() {
                    open = Some(index);
                }
                if response.middle_clicked() {
                    close = Some(index);
                }
            }
            add = ui.small_button("+").on_hover_text(format!("{} (Ctrl+T)", tr("New tab", "Tab mới"))).clicked();
            if self.tabs.len() > 1 && ui.small_button("×").on_hover_text(format!("{} (Ctrl+W)", tr("Close this tab", "Đóng tab này"))).clicked() {
                close = Some(self.active);
            }
        });
        if let Some(index) = open {
            self.active = index;
            self.tab().arrange(look.hidden);
        }
        if let Some(index) = close {
            self.close_tab(index);
        }
        if add {
            self.add_tab(ui.ctx());
        }
    }

    pub fn add_tab(&mut self, context: &egui::Context) {
        let tab = self.here();
        let new = Tab::new(context, tab.place.clone(), tab.order, tab.reversed, &self.accounts);
        self.tabs.insert(self.active + 1, new);
        self.active += 1;
    }

    pub fn close_tab(&mut self, index: usize) {
        if self.tabs.len() > 1 && index < self.tabs.len() {
            self.tabs.remove(index);
            if self.active > index || self.active == self.tabs.len() {
                self.active -= 1;
            }
        }
    }

    fn path_bar(&mut self, ui: &mut egui::Ui, active: bool, look: &Look, happened: &mut Happened) {
        let fill = if active { ACCENT.gamma_multiply(0.35) } else { ui.visuals().faint_bg_color };
        egui::Frame::new().fill(fill).inner_margin(egui::Margin::symmetric(6, 3)).show(ui, |ui| {
            ui.horizontal(|ui| {
                if let Some(text) = &mut self.typing {
                    let edit = ui.add(egui::TextEdit::singleline(text).desired_width(f32::INFINITY));
                    if !edit.has_focus() && !edit.lost_focus() {
                        edit.request_focus();
                    }
                    if edit.lost_focus() {
                        if ui.input(|i| i.key_pressed(Key::Enter)) {
                            happened.command = Some(Command::Go(PathBuf::from(text.trim().trim_matches('"'))));
                        }
                        self.typing = None;
                    }
                    return;
                }
                let place = self.here().place.clone();
                let path = place.path();
                let mut parents: Vec<&Path> = path.ancestors().collect();
                parents.reverse();
                // Đường dẫn dài thì bỏ bớt phần đầu.
                let room = (ui.available_width() / 75.0).max(2.0) as usize;
                let skipped = parents.len().saturating_sub(room);
                ui.spacing_mut().item_spacing.x = 1.0;
                if skipped > 0 {
                    ui.weak("… ");
                }
                for parent in &parents[skipped..] {
                    let name = parent.file_name().map_or_else(|| parent.display().to_string(), |n| n.to_string_lossy().into_owned());
                    if ui.add(egui::Button::new(name).frame(false)).clicked() {
                        happened.command = Some(Command::Go(parent.to_path_buf()));
                        happened.focused = true;
                    }
                    if parent.file_name().is_some() && *parent != path {
                        ui.weak("›");
                    }
                }
                let rest = ui.available_rect_before_wrap();
                let response = ui.allocate_rect(rest, Sense::click()).on_hover_text(tr("Click to type a path", "Bấm để gõ đường dẫn"));
                if response.clicked() {
                    self.typing = Some(path.display().to_string());
                    happened.focused = true;
                }
            });
        });
        let tab = self.tab();
        if let Some(filter) = &mut tab.filter {
            let mut close = false;
            ui.horizontal(|ui| {
                ui.label(tr("Filter", "Lọc"));
                let edit = ui.add(egui::TextEdit::singleline(filter).desired_width(200.0).hint_text("*.jpg;*.png"));
                if edit.changed() || (!edit.has_focus() && filter.is_empty() && !edit.lost_focus()) {
                    edit.request_focus();
                }
                close = ui.small_button("×").clicked() || edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Escape));
            });
            if close {
                tab.filter = None;
            }
            tab.arrange(look.hidden);
        }
    }

    fn foot(&mut self, ui: &mut egui::Ui) {
        let tab = self.here();
        let (mut files, mut folders, mut bytes, mut marked, mut marked_bytes) = (0, 0, 0, 0, 0);
        for item in tab.items() {
            if item.folder { folders += 1 } else { files += 1 }
            bytes += item.size.unwrap_or(0);
            if tab.marked.contains(&item.path) {
                marked += 1;
                marked_bytes += item.size.unwrap_or(0);
            }
        }
        let all = format!("{files} {}, {folders} {}, {}", tr("files", "file"), tr("folders", "thư mục"), readable_size(bytes));
        ui.horizontal(|ui| {
            if marked > 0 {
                ui.label(RichText::new(format!("{} {marked}, {}", tr("marked", "đã chọn"), readable_size(marked_bytes))).color(MARKED));
                ui.weak("/");
            }
            ui.weak(all);
            if tab.sizing.is_some() {
                ui.spinner();
            }
        });
    }

    /// Hàng đang ở dưới con trỏ chuột.
    fn rows(&mut self, ui: &mut egui::Ui, area: Rect, active: bool, look: &mut Look) -> Option<usize> {
        let head = Rect::from_min_size(area.min, vec2(area.width(), ROW));
        let body = Rect::from_min_max(pos2(area.left(), head.bottom()), area.max);
        let wide = area.width() - BAR;
        let (ends, sizes, dates) = (if wide > 440.0 { 56.0 } else { 0.0 }, 78.0, if wide > 350.0 { 124.0 } else { 0.0 });
        let names = wide - ends - sizes - dates;
        let edges = [0.0, names, names + ends, names + ends + sizes].map(|x| area.left() + x);
        let columns = [
            (Order::Name, tr("Name", "Tên"), edges[0], names),
            (Order::Extension, tr("Type", "Loại"), edges[1], ends),
            (Order::Size, tr("Size", "Dung lượng"), edges[2], sizes),
            (Order::Modified, tr("Date", "Ngày"), edges[3], dates),
        ];
        let small = FontId::proportional(13.0);
        let weak = ui.visuals().weak_text_color();
        for (order, title, left, width) in columns {
            if width == 0.0 {
                continue;
            }
            let cell = Rect::from_min_size(pos2(left, head.top()), vec2(width, ROW));
            let response = ui.interact(cell, ui.id().with(title), Sense::click());
            if response.hovered() {
                ui.painter().rect_filled(cell, 0.0, ui.visuals().widgets.hovered.weak_bg_fill);
            }
            let tab = self.tab();
            let arrow = if tab.order != order { "" } else if tab.reversed { " ⏷" } else { " ⏶" };
            ui.painter().text(cell.left_center() + vec2(6.0, 0.0), Align2::LEFT_CENTER, format!("{title}{arrow}"), small.clone(), weak);
            if response.clicked() {
                // Ngày và dung lượng thì cái lớn nhất, mới nhất thường là cái cần tìm.
                tab.reversed = if tab.order == order { !tab.reversed } else { matches!(order, Order::Size | Order::Modified) };
                tab.order = order;
                (look.order, look.reversed) = (tab.order, tab.reversed);
                tab.arrange(look.hidden);
            }
        }
        let tab = &mut self.tabs[self.active];
        let rows = tab.rows();
        self.visible = (body.height() / ROW) as usize;
        if std::mem::take(&mut tab.follow) {
            let top = tab.scroller.top as usize;
            if tab.cursor < top {
                tab.scroller.top = tab.cursor as f64;
            } else if tab.cursor + 1 > top + self.visible {
                tab.scroller.top = (tab.cursor + 1).saturating_sub(self.visible) as f64;
            }
        }
        let visible = tab.scroller.show(ui, body, rows as u64, ROW, false);
        let top = tab.scroller.top as usize;
        let painter = ui.painter_at(body);
        let hover = ui.input(|i| i.pointer.hover_pos()).filter(|p| body.contains(*p) && p.x < body.right() - BAR && ui.rect_contains_pointer(body)).map(|p| top + ((p.y - body.top()) / ROW) as usize);
        let font = FontId::proportional(14.5);
        for row in top..(top + visible + 1).min(rows) {
            let line = Rect::from_min_size(pos2(body.left(), body.top() + (row - top) as f32 * ROW), vec2(wide, ROW));
            let item = tab.at(row);
            let marked = item.is_some_and(|i| tab.marked.contains(&i.path));
            if row % 2 == 1 {
                painter.rect_filled(line, 0.0, ui.visuals().faint_bg_color);
            }
            if row == tab.cursor {
                if active {
                    painter.rect_filled(line, 2.0, ACCENT.gamma_multiply(0.45));
                } else {
                    painter.rect_stroke(line.shrink(0.5), 2.0, Stroke::new(1.0, weak), egui::StrokeKind::Inside);
                }
            } else if hover == Some(row) {
                painter.rect_filled(line, 0.0, ui.visuals().widgets.hovered.weak_bg_fill.gamma_multiply(0.6));
            }
            let color = if marked { MARKED } else if item.is_some_and(|i| i.hidden) { weak } else { ui.visuals().text_color() };
            let write = |text: String, left: f32, width: f32, right: bool, font: &FontId, color: Color32| {
                let mut job = LayoutJob::simple_singleline(text, font.clone(), color);
                job.wrap = egui::text::TextWrapping::truncate_at_width(width - 10.0);
                let galley = ui.fonts(|f| f.layout_job(job));
                let x = if right { left + width - galley.size().x - 6.0 } else { left + 6.0 };
                painter.galley(pos2(x, line.center().y - galley.size().y / 2.0), galley, color);
            };
            let Some(item) = item else {
                write("⬆  ..".into(), edges[0], names, false, &font, color);
                continue;
            };
            write(sign(item).into(), edges[0], 28.0, false, &font, if item.folder { Color32::from_rgb(0xe0, 0xb0, 0x4a) } else { weak });
            let extension = if ends > 0.0 { item.extension() } else { String::new() };
            let name = item.name.rfind('.').filter(|_| !extension.is_empty()).map_or(item.name.as_str(), |at| &item.name[..at]);
            write(name.to_owned(), edges[0] + 22.0, names - 22.0, false, &font, color);
            if ends > 0.0 {
                write(extension, edges[1], ends, false, &small, color);
            }
            let size = item.size.map_or_else(|| if item.folder { tr("<folder>", "<thư mục>").to_owned() } else { String::new() }, readable_size);
            write(size, edges[2], sizes, true, &small, if item.folder && item.size.is_none() { weak } else { color });
            if let Some(time) = item.modified.filter(|_| dates > 0.0) {
                write(date(time), edges[3], dates, true, &small, color);
            }
        }
        hover
    }

    fn grid(&mut self, ui: &mut egui::Ui, area: Rect, active: bool, thumbs: &mut Thumbs) -> Option<usize> {
        let wide = area.width() - BAR;
        let columns = ((wide / CELL.x) as usize).max(1);
        let cell = vec2(wide / columns as f32, CELL.y);
        (self.columns, self.visible) = (columns, (area.height() / cell.y) as usize);
        let tab = &mut self.tabs[self.active];
        let lines = tab.rows().div_ceil(columns);
        if std::mem::take(&mut tab.follow) {
            let (line, top) = (tab.cursor / columns, tab.scroller.top as usize);
            if line < top {
                tab.scroller.top = line as f64;
            } else if line + 1 > top + self.visible {
                tab.scroller.top = (line + 1).saturating_sub(self.visible.max(1)) as f64;
            }
        }
        let visible = tab.scroller.show(ui, area, lines as u64, cell.y, false);
        let first = tab.scroller.top as usize * columns;
        let shown = first..(first + (visible + 1) * columns).min(tab.rows());
        let real = matches!(tab.place, Place::Folder(_));
        thumbs.want(ui.ctx(), shown.clone().filter_map(|r| tab.at(r)).filter(|i| real && !i.folder).map(|i| i.path.as_path()));
        let pointer = ui.input(|i| i.pointer.hover_pos()).filter(|p| area.contains(*p) && ui.rect_contains_pointer(area));
        let mut hover = None;
        ui.scope_builder(egui::UiBuilder::new().max_rect(area), |ui| {
            ui.set_clip_rect(area);
            for row in shown {
                let at = row - first;
                let rect = Rect::from_min_size(area.min + vec2((at % columns) as f32 * cell.x, (at / columns) as f32 * cell.y), cell);
                let over = pointer.is_some_and(|p| rect.contains(p));
                if over {
                    hover = Some(row);
                }
                let on = row == tab.cursor;
                match tab.at(row) {
                    Some(item) => {
                        tile(ui, rect, &item.path, thumbs.get(&item.path), item.folder, on && active, over);
                        if tab.marked.contains(&item.path) {
                            ui.painter().rect_stroke(rect.shrink(3.0), 6.0, Stroke::new(2.5, MARKED), egui::StrokeKind::Inside);
                        } else if on && !active {
                            ui.painter().rect_stroke(rect.shrink(3.0), 6.0, Stroke::new(1.0, ui.visuals().weak_text_color()), egui::StrokeKind::Inside);
                        }
                    }
                    None => tile(ui, rect, Path::new(".."), None, true, on && active, over),
                }
            }
        });
        hover
    }

    fn pointer(&mut self, ui: &egui::Ui, response: &egui::Response, row: Option<usize>, happened: &mut Happened) {
        let rows = self.here().rows();
        let row = row.filter(|r| *r < rows);
        let modifiers = ui.input(|i| i.modifiers);
        let pressed = response.contains_pointer() && ui.input(|i| i.pointer.any_pressed());
        if pressed {
            happened.focused = true;
            self.quick = None;
        }
        if let Some(dragged) = response.dnd_release_payload::<Dragged>() {
            // Thả vào thư mục nào trong danh sách thì vào thư mục đó.
            let here = &self.here().place;
            let same = std::mem::discriminant(here) == std::mem::discriminant(&dragged.from);
            let into = row.and_then(|r| self.here().at(r)).filter(|i| i.folder && !(same && dragged.items.iter().any(|d| d.path == i.path))).map(|i| i.path.clone());
            if into.is_some() || *here != dragged.from {
                happened.dropped = Some(Dragged::clone(&dragged));
                happened.command = into.map(Command::Into);
            }
            return;
        }
        let Some(row) = row else { return };
        let anchor = self.anchor;
        let tab = &mut self.tabs[self.active];
        if pressed {
            let right = ui.input(|i| i.pointer.secondary_pressed());
            if modifiers.command && !right {
                tab.toggle(row);
            } else if modifiers.shift && !right {
                for row in anchor.min(row)..=anchor.max(row) {
                    if let Some(path) = tab.at(row).map(|i| i.path.clone()) {
                        tab.marked.insert(path);
                    }
                }
            }
            tab.cursor = row;
            if !modifiers.shift {
                self.anchor = row;
            }
            return;
        }
        if response.double_clicked() && modifiers.is_none() {
            happened.command = Some(Command::Open);
        }
        if response.drag_started_by(egui::PointerButton::Primary) && matches!(tab.place, Place::Folder(_) | Place::Remote { .. }) {
            let item = tab.current().cloned();
            let chosen = if item.as_ref().is_some_and(|i| tab.marked.contains(&i.path)) { tab.chosen() } else { item.into_iter().collect::<Vec<_>>() };
            if !chosen.is_empty() {
                response.dnd_set_drag_payload(Dragged { from: tab.place.clone(), items: chosen });
            }
        }
    }
}
