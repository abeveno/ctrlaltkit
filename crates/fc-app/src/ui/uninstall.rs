//! Cửa sổ gỡ ứng dụng: chọn, chạy bộ gỡ từng cái, rồi dọn thứ còn sót.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::thread::JoinHandle;
use std::time::Duration;

use anyhow::Result;
use eframe::egui::{self, Align, Layout, RichText, Sense, vec2};
use fc_model::lang::tr;
use fc_tools::output::readable_size;
use fc_uninstall::{Certainty, Leftover, Outcome, Program, Running, Thing};

use super::tools::{finished, work};
use super::viewer::view::date;
use super::{ACCENT, FAILURE, SUCCESS, fonts, primary_button};

/// Lấy trước ít biểu tượng cho nhẹ; cỡ này nét ở màn hình 150%.
const ICON: usize = 48;
const ROW: f32 = 30.0;

pub fn run(wanted: Option<PathBuf>) -> ExitCode {
    super::open_window(tr("Uninstall apps - Ctrl-Alt-Kit", "Gỡ ứng dụng - Ctrl-Alt-Kit"), [1060.0, 720.0], move |context| Box::new(Window::new(context, wanted)))
}

/// Điều luồng nền tìm được cho một ứng dụng.
enum News {
    Icon(usize, egui::ColorImage),
    Size(usize, u64),
}

#[derive(Clone, Copy, PartialEq)]
enum Order {
    Name,
    Publisher,
    Size,
    Date,
}

#[derive(Clone, Copy, PartialEq)]
enum Show {
    All,
    Desktop,
    Store,
}

enum Step {
    /// Chờ Windows mở bộ gỡ, kể cả lúc hỏi quyền quản trị.
    Starting(JoinHandle<Result<Running>>),
    Running(Running),
    Store(JoinHandle<Result<()>>),
}

#[derive(Clone, PartialEq)]
enum State {
    Removed,
    NeedsRestart,
    Stayed,
    Failed(String),
}

struct Work {
    waiting: VecDeque<Program>,
    now: Option<(Program, Step)>,
    done: Vec<(Program, State)>,
    silent: bool,
}

struct Trace {
    title: String,
    leftover: Leftover,
    chosen: bool,
}

struct Cleaned {
    backup: Option<PathBuf>,
    kept: Vec<String>,
    count: usize,
    size: u64,
}

enum Stage {
    List,
    /// Hỏi lại trước khi gỡ. `bool`: chỉ dọn tay, vì bộ gỡ đã mất.
    Ask(Vec<usize>),
    Working(Work),
    Looking(Option<JoinHandle<Result<Vec<Trace>>>>, Vec<(Program, State)>),
    Traces(Vec<Trace>, Vec<(Program, State)>),
    Cleaning(Option<JoinHandle<Result<Cleaned>>>, Vec<(Program, State)>),
    Done(Option<Cleaned>, Vec<(Program, State)>),
}

struct Window {
    programs: Vec<Program>,
    loading: Option<JoinHandle<Result<Vec<Program>>>>,
    news: Option<Receiver<News>>,
    stop: Arc<AtomicBool>,
    icons: HashMap<usize, egui::TextureHandle>,
    sizes: HashMap<usize, u64>,
    chosen: HashSet<usize>,
    shown: Vec<usize>,
    wanted: Option<PathBuf>,
    filter: String,
    show: Show,
    order: Order,
    down: bool,
    silent: bool,
    stage: Stage,
    error: Option<String>,
    fonts: fonts::Fonts,
}

impl Window {
    fn new(context: &egui::Context, wanted: Option<PathBuf>) -> Window {
        let mut window = Window {
            programs: Vec::new(),
            loading: None,
            news: None,
            stop: Default::default(),
            icons: HashMap::new(),
            sizes: HashMap::new(),
            chosen: HashSet::new(),
            shown: Vec::new(),
            wanted,
            filter: String::new(),
            show: Show::All,
            order: Order::Name,
            down: false,
            silent: false,
            stage: Stage::List,
            error: None,
            fonts: fonts::Fonts::install(context),
        };
        window.reload(context);
        window
    }

    fn reload(&mut self, context: &egui::Context) {
        self.stop.store(true, Ordering::Relaxed);
        self.chosen.clear();
        self.loading = Some(work(context, || Ok(fc_uninstall::list())));
    }

    /// Lấy biểu tượng và dung lượng ở luồng riêng, hiện dần.
    fn look_up(&mut self, context: &egui::Context) {
        self.stop = Arc::default();
        let (sender, receiver) = channel();
        let (programs, stop, context) = (self.programs.clone(), self.stop.clone(), context.clone());
        std::thread::spawn(move || {
            for (index, program) in programs.iter().enumerate() {
                if stop.load(Ordering::Relaxed) {
                    return;
                }
                if let Some(image) = program.icon.as_ref().and_then(|(path, number)| picture(path, *number)) {
                    let _ = sender.send(News::Icon(index, image));
                    context.request_repaint();
                }
            }
            for (index, program) in programs.iter().enumerate().filter(|(_, p)| p.size.is_none()) {
                let size = program.own_folder().map_or(0, |f| fc_uninstall::folder_size(&f, &stop));
                if stop.load(Ordering::Relaxed) || sender.send(News::Size(index, size)).is_err() {
                    return;
                }
                context.request_repaint();
            }
        });
        self.news = Some(receiver);
    }

    fn size(&self, index: usize) -> Option<u64> {
        self.programs[index].size.or_else(|| self.sizes.get(&index).copied()).filter(|s| *s > 0)
    }

    fn sift(&mut self) {
        let wanted = self.filter.trim().to_lowercase();
        let fits = |p: &Program| {
            (wanted.is_empty() || p.name.to_lowercase().contains(&wanted) || p.publisher.to_lowercase().contains(&wanted))
                && match self.show {
                    Show::All => true,
                    Show::Desktop => !p.is_store(),
                    Show::Store => p.is_store(),
                }
        };
        // Danh sách đã xếp sẵn theo tên.
        let mut shown: Vec<usize> = (0..self.programs.len()).filter(|i| fits(&self.programs[*i])).collect();
        match self.order {
            Order::Name => {}
            Order::Publisher => shown.sort_by_cached_key(|i| self.programs[*i].publisher.to_lowercase()),
            Order::Size => shown.sort_by_key(|i| self.size(*i)),
            Order::Date => shown.sort_by_key(|i| self.programs[*i].installed),
        }
        if self.down {
            shown.reverse();
        }
        self.shown = shown;
    }

    fn poll(&mut self, context: &egui::Context) {
        if let Some(result) = finished(&mut self.loading) {
            match result {
                Ok(programs) => {
                    self.fonts.ensure(context, programs.iter().map(|p| format!("{}{}", p.name, p.publisher)));
                    (self.programs, self.icons, self.sizes) = (programs, HashMap::new(), HashMap::new());
                    self.look_up(context);
                    self.point_out();
                    self.sift();
                }
                Err(error) => self.error = Some(format!("{error:#}")),
            }
        }
        let mut sized = false;
        for news in self.news.iter().flat_map(|n| n.try_iter().collect::<Vec<_>>()) {
            match news {
                News::Icon(index, image) => _ = self.icons.insert(index, context.load_texture(format!("icon{index}"), image, Default::default())),
                News::Size(index, size) => {
                    self.sizes.insert(index, size);
                    sized = true;
                }
            }
        }
        if sized && self.order == Order::Size {
            self.sift();
        }
        self.advance(context);
    }

    /// Mở từ một file hay một cái tên: chỉ sẵn vào ứng dụng đó.
    fn point_out(&mut self) {
        let Some(wanted) = self.wanted.take() else { return };
        let owner = std::path::absolute(&wanted).ok().filter(|p| p.exists()).and_then(|file| fc_uninstall::owner_of(&self.programs, &file));
        match owner {
            Some(index) => {
                self.filter = self.programs[index].name.clone();
                self.chosen.insert(index);
            }
            None => self.filter = wanted.file_stem().filter(|_| wanted.is_absolute()).unwrap_or(wanted.as_os_str()).to_string_lossy().into_owned(),
        }
    }

    fn advance(&mut self, context: &egui::Context) {
        let stage = std::mem::replace(&mut self.stage, Stage::List);
        self.stage = match stage {
            Stage::Working(mut job) => {
                context.request_repaint_after(Duration::from_millis(120));
                job.advance(context);
                if job.now.is_some() || !job.waiting.is_empty() {
                    Stage::Working(job)
                } else {
                    let removed: Vec<Program> = job.done.iter().filter(|(p, s)| !p.is_store() && (matches!(s, State::Removed | State::NeedsRestart) || p.is_broken())).map(|(p, _)| p.clone()).collect();
                    if removed.is_empty() {
                        Stage::Done(None, job.done)
                    } else {
                        Stage::Looking(Some(work(context, move || Ok(traces(&removed)))), job.done)
                    }
                }
            }
            Stage::Looking(mut thread, done) => match finished(&mut thread) {
                None => Stage::Looking(thread, done),
                Some(Ok(traces)) if traces.is_empty() => Stage::Done(None, done),
                Some(Ok(traces)) => {
                    self.fonts.ensure(context, traces.iter().map(|t| t.leftover.thing.path()));
                    Stage::Traces(traces, done)
                }
                Some(Err(error)) => {
                    self.error = Some(format!("{error:#}"));
                    Stage::Done(None, done)
                }
            },
            Stage::Cleaning(mut thread, done) => match finished(&mut thread) {
                None => Stage::Cleaning(thread, done),
                Some(Ok(cleaned)) => Stage::Done(Some(cleaned), done),
                Some(Err(error)) => {
                    self.error = Some(format!("{error:#}"));
                    Stage::Done(None, done)
                }
            },
            other => other,
        };
    }

    fn list(&mut self, ui: &mut egui::Ui) {
        let mut changed = false;
        ui.horizontal(|ui| {
            let field = ui.add(egui::TextEdit::singleline(&mut self.filter).hint_text(tr("Find an app or a publisher", "Tìm ứng dụng hoặc hãng")).desired_width(260.0));
            changed |= field.changed();
            for (show, title) in [(Show::All, tr("All", "Tất cả")), (Show::Desktop, tr("Desktop apps", "Ứng dụng thường")), (Show::Store, "Microsoft Store")] {
                changed |= ui.selectable_value(&mut self.show, show, title).changed();
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.add_enabled(self.loading.is_none(), egui::Button::new(tr("Refresh", "Làm mới"))).clicked() {
                    self.reload(ui.ctx());
                }
                let size: u64 = self.shown.iter().filter_map(|i| self.size(*i)).sum();
                ui.weak(format!("{} {}, {}", self.shown.len(), tr("apps", "ứng dụng"), readable_size(size)));
            });
        });
        ui.add_space(4.0);
        if self.programs.is_empty() {
            ui.centered_and_justified(|ui| ui.spinner());
            return;
        }
        let mut ask = None;
        let height = ui.available_height() - 46.0;
        ui.allocate_ui(vec2(ui.available_width(), height), |ui| ui.vertical(|ui| changed |= self.table(ui, &mut ask)));
        ui.separator();
        ui.horizontal(|ui| {
            ui.label(format!("{} {}", tr("Chosen:", "Đã chọn:"), self.chosen.len()));
            let size: u64 = self.chosen.iter().filter_map(|i| self.size(*i)).sum();
            if size > 0 {
                ui.weak(readable_size(size));
            }
            if !self.chosen.is_empty() && ui.button(tr("None", "Bỏ hết")).clicked() {
                self.chosen.clear();
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.add_enabled(!self.chosen.is_empty(), primary_button(tr("Uninstall", "Gỡ cài đặt"))).clicked() {
                    let mut chosen: Vec<usize> = self.chosen.iter().copied().collect();
                    chosen.sort_unstable();
                    ask = Some(chosen);
                }
                ui.checkbox(&mut self.silent, tr("Do not ask at each step", "Không hỏi từng bước")).on_hover_text(tr(
                    "Runs the uninstallers quietly where they allow it. Windows may still ask for administrator permission.",
                    "Chạy bộ gỡ ở chế độ im lặng nếu nó cho phép. Windows vẫn có thể hỏi quyền quản trị.",
                ));
            });
        });
        if let Some(chosen) = ask {
            self.stage = Stage::Ask(chosen);
        }
        if changed {
            self.sift();
        }
    }

    /// Trả về `true` khi thứ tự xếp đã đổi.
    fn table(&mut self, ui: &mut egui::Ui, ask: &mut Option<Vec<usize>>) -> bool {
        let mut changed = false;
        ui.spacing_mut().interact_size.y = ROW - 6.0;
        ui.spacing_mut().item_spacing.y = 0.0;
        let gaps = ui.spacing().item_spacing.x * 6.0 + 14.0;
        let wide = (ui.available_width() - gaps - 22.0 - 26.0 - 130.0 - 90.0 - 90.0).max(200.0);
        let widths = [22.0, 26.0, wide * 0.58, wide * 0.42, 130.0, 90.0, 90.0];
        let titles = [("", None), ("", None), (tr("Name", "Tên"), Some(Order::Name)), (tr("Publisher", "Hãng"), Some(Order::Publisher)), (tr("Version", "Phiên bản"), None), (tr("Size", "Dung lượng"), Some(Order::Size)), (tr("Installed", "Ngày cài"), Some(Order::Date))];
        ui.horizontal(|ui| {
            for ((title, order), width) in titles.into_iter().zip(widths) {
                let on = order == Some(self.order);
                let title = if on { format!("{title} {}", if self.down { "⏷" } else { "⏶" }) } else { title.to_owned() };
                let response = cell(ui, width, egui::Label::new(RichText::new(title).weak()).truncate().selectable(false).sense(Sense::click()));
                if let Some(order) = order.filter(|_| response.clicked()) {
                    // Dung lượng và ngày: ai cũng muốn thấy lớn nhất, mới nhất trước.
                    self.down = if on { !self.down } else { matches!(order, Order::Size | Order::Date) };
                    self.order = order;
                    changed = true;
                }
            }
        });
        ui.separator();
        let height = ui.available_height();
        egui::ScrollArea::vertical().auto_shrink(false).max_height(height).min_scrolled_height(height).show_rows(ui, ROW, self.shown.len(), |ui, rows| {
            for index in self.shown[rows].to_vec() {
                let program = &self.programs[index];
                let size = self.size(index);
                let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::click());
                let on = self.chosen.contains(&index);
                if on || response.hovered() {
                    let color = if on { ui.visuals().selection.bg_fill.gamma_multiply(0.25) } else { ui.visuals().widgets.hovered.weak_bg_fill.gamma_multiply(0.5) };
                    ui.painter().rect_filled(rect, 3.0, color);
                }
                let mut line = ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(Layout::left_to_right(Align::Center)));
                let ui = &mut line;
                // Ô vuông chỉ để nhìn: bấm đâu trên dòng cũng là chọn.
                let mut ticked = on;
                ui.add_enabled_ui(true, |ui| {
                    if ui.add_sized([widths[0], ROW - 8.0], egui::Checkbox::without_text(&mut ticked)).clicked() {
                        toggle(&mut self.chosen, index);
                    }
                });
                let (spot, _) = ui.allocate_exact_size(vec2(widths[1], ROW - 6.0), Sense::hover());
                let spot = egui::Rect::from_center_size(spot.center(), vec2(22.0, 22.0));
                match self.icons.get(&index) {
                    Some(icon) => _ = egui::Image::new((icon.id(), spot.size())).paint_at(ui, spot),
                    None => letter(ui, spot, &program.name),
                }
                let name = RichText::new(&program.name).strong();
                let name = if program.is_broken() { name.color(FAILURE) } else { name };
                cell(ui, widths[2], egui::Label::new(name).truncate().selectable(false));
                for (text, width) in [
                    (program.publisher.clone(), widths[3]),
                    (program.version.clone(), widths[4]),
                    (size.map(readable_size).unwrap_or_default(), widths[5]),
                    (program.installed.map(|t| day(t)).unwrap_or_default(), widths[6]),
                ] {
                    cell(ui, width, egui::Label::new(RichText::new(text).weak()).truncate().selectable(false));
                }
                if response.double_clicked() {
                    *ask = Some(vec![index]);
                } else if response.clicked() {
                    toggle(&mut self.chosen, index);
                }
                let response = if program.is_broken() { response.on_hover_text(tr("Its uninstaller is gone. Uninstalling here removes what is left of it.", "Bộ gỡ của nó không còn. Gỡ ở đây sẽ dọn những gì còn lại.")) } else { response };
                response.context_menu(|ui| {
                    if ui.button(tr("Uninstall", "Gỡ cài đặt")).clicked() {
                        *ask = Some(vec![index]);
                        ui.close_menu();
                    }
                    if let Some(folder) = program.own_folder() {
                        if ui.button(tr("Open its folder", "Mở thư mục cài")).clicked() {
                            super::tools::open(&folder);
                            ui.close_menu();
                        }
                    }
                    if let Some(page) = &program.page {
                        if ui.button(tr("Web page", "Trang web")).clicked() {
                            ui.ctx().open_url(egui::OpenUrl::new_tab(page));
                            ui.close_menu();
                        }
                    }
                    if ui.button(tr("Copy the name", "Chép tên")).clicked() {
                        ui.ctx().copy_text(program.name.clone());
                        ui.close_menu();
                    }
                });
            }
        });
        changed
    }

    fn ask(&mut self, ui: &mut egui::Ui, chosen: &[usize]) -> Option<Stage> {
        let mut next = None;
        ui.strong(if chosen.len() == 1 { tr("Uninstall this app?", "Gỡ ứng dụng này?") } else { tr("Uninstall these apps?", "Gỡ các ứng dụng này?") });
        ui.add_space(6.0);
        egui::ScrollArea::vertical().max_height(ui.available_height() - 110.0).show(ui, |ui| {
            for index in chosen {
                let program = &self.programs[*index];
                ui.horizontal(|ui| {
                    let (spot, _) = ui.allocate_exact_size(vec2(26.0, 26.0), Sense::hover());
                    match self.icons.get(index) {
                        Some(icon) => _ = egui::Image::new((icon.id(), spot.size())).paint_at(ui, spot),
                        None => letter(ui, spot, &program.name),
                    }
                    ui.strong(&program.name);
                    ui.weak(&program.publisher);
                    if program.is_broken() {
                        ui.colored_label(FAILURE, tr("no uninstaller left", "không còn bộ gỡ"));
                    }
                    if program.is_ours() {
                        ui.colored_label(FAILURE, tr("this app itself", "chính ứng dụng này"));
                    }
                });
            }
        });
        ui.add_space(8.0);
        ui.weak(tr(
            "Each app's own uninstaller runs first. Then you see what it left behind and choose what to clean.",
            "Bộ gỡ riêng của từng ứng dụng chạy trước. Sau đó bạn sẽ thấy nó để sót gì và chọn thứ cần dọn.",
        ));
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if ui.add(primary_button(tr("Uninstall", "Gỡ cài đặt"))).clicked() {
                next = Some(Stage::Working(Work { waiting: chosen.iter().map(|i| self.programs[*i].clone()).collect(), now: None, done: Vec::new(), silent: self.silent }));
            }
            if ui.button(tr("Cancel", "Huỷ")).clicked() {
                next = Some(Stage::List);
            }
        });
        next
    }

    fn traces(ui: &mut egui::Ui, traces: &mut [Trace], done: &[(Program, State)]) -> Option<Option<Vec<usize>>> {
        let mut next = None;
        outcomes(ui, done);
        ui.add_space(6.0);
        ui.strong(tr("Left behind", "Còn sót lại"));
        ui.add(egui::Label::new(RichText::new(tr(
            "Ticked: places the app declared itself. Not ticked: same name, often your own settings and data, so look before choosing.",
            "Đã đánh dấu: chỗ do chính ứng dụng khai. Chưa đánh dấu: trùng tên, thường là cài đặt và dữ liệu của bạn, nên xem kỹ trước khi chọn.",
        )).weak()).wrap());
        ui.add_space(4.0);
        egui::ScrollArea::vertical().auto_shrink(false).max_height(ui.available_height() - 76.0).show(ui, |ui| {
            let mut title = None;
            for trace in traces.iter_mut() {
                if title != Some(trace.title.clone()) {
                    ui.add_space(4.0);
                    ui.strong(&trace.title);
                    title = Some(trace.title.clone());
                }
                ui.horizontal(|ui| {
                    ui.checkbox(&mut trace.chosen, kind_name(&trace.leftover.thing));
                    let path = trace.leftover.thing.path();
                    let room = ui.available_width() - 90.0;
                    let label = cell(ui, room, egui::Label::new(RichText::new(&path)).truncate().selectable(false).sense(Sense::click()));
                    if let Thing::Folder(folder) = &trace.leftover.thing {
                        if label.on_hover_text(tr("Click to open it", "Bấm để mở ra xem")).clicked() {
                            super::tools::open(folder);
                        }
                        if trace.leftover.size > 0 {
                            ui.weak(readable_size(trace.leftover.size));
                        }
                    }
                });
            }
        });
        ui.separator();
        ui.horizontal(|ui| {
            let chosen: Vec<usize> = (0..traces.len()).filter(|i| traces[*i].chosen).collect();
            let size: u64 = chosen.iter().map(|i| traces[*i].leftover.size).sum();
            ui.label(format!("{} {}", tr("Chosen:", "Đã chọn:"), chosen.len()));
            if size > 0 {
                ui.weak(readable_size(size));
            }
            if ui.button(tr("Choose all", "Chọn hết")).clicked() {
                traces.iter_mut().for_each(|t| t.chosen = true);
            }
            if ui.button(tr("None", "Bỏ hết")).clicked() {
                traces.iter_mut().for_each(|t| t.chosen = false);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.add_enabled(!chosen.is_empty(), primary_button(tr("Clean", "Dọn"))).clicked() {
                    next = Some(Some(chosen));
                }
                if ui.button(tr("Keep everything", "Giữ lại hết")).clicked() {
                    next = Some(None);
                }
            });
        });
        ui.weak(tr("Folders go to the Recycle Bin. Registry keys are saved to a .reg file first.", "Thư mục vào Thùng rác. Khoá registry được lưu ra file .reg trước khi xoá."));
        next
    }

    fn done(ui: &mut egui::Ui, cleaned: Option<&Cleaned>, done: &[(Program, State)]) -> bool {
        outcomes(ui, done);
        if let Some(cleaned) = cleaned {
            ui.add_space(8.0);
            ui.strong(format!("{} {} ({})", tr("Cleaned:", "Đã dọn:"), cleaned.count, readable_size(cleaned.size)));
            if let Some(backup) = &cleaned.backup {
                ui.horizontal(|ui| {
                    ui.label(tr("Registry keys were saved first. Double-click this file to bring them back:", "Khoá registry đã được lưu lại. Bấm đúp vào file này để trả lại:"));
                    if ui.link(super::file_name(backup)).clicked() {
                        super::tools::open(backup.parent().unwrap_or(backup));
                    }
                });
            }
            for line in &cleaned.kept {
                ui.add(egui::Label::new(RichText::new(line).color(FAILURE)).wrap());
            }
        }
        if done.iter().any(|(_, s)| *s == State::NeedsRestart) {
            ui.add_space(6.0);
            ui.label(tr("Restart the computer to finish.", "Khởi động lại máy để hoàn tất."));
        }
        ui.add_space(12.0);
        ui.add(primary_button(tr("Back to the list", "Về danh sách"))).clicked()
    }
}

impl Work {
    fn advance(&mut self, context: &egui::Context) {
        if let Some((program, step)) = self.now.take() {
            let state = match step {
                Step::Starting(thread) => {
                    let mut thread = Some(thread);
                    match finished(&mut thread) {
                        None => return self.now = thread.map(|t| (program, Step::Starting(t))),
                        Some(Ok(running)) => return self.now = Some((program, Step::Running(running))),
                        Some(Err(error)) => State::Failed(format!("{error:#}")),
                    }
                }
                Step::Running(mut running) => match running.poll() {
                    None => return self.now = Some((program, Step::Running(running))),
                    Some(Outcome::Removed) => State::Removed,
                    Some(Outcome::NeedsRestart) => State::NeedsRestart,
                    Some(Outcome::Stayed) => State::Stayed,
                },
                Step::Store(thread) => {
                    let mut thread = Some(thread);
                    match finished(&mut thread) {
                        None => return self.now = thread.map(|t| (program, Step::Store(t))),
                        Some(Ok(())) => State::Removed,
                        Some(Err(error)) => State::Failed(format!("{error:#}")),
                    }
                }
            };
            self.done.push((program, state));
        }
        let Some(program) = self.waiting.pop_front() else { return };
        let (silent, copy) = (self.silent, program.clone());
        if program.is_broken() {
            // Không có gì để chạy: chuyển thẳng sang phần dọn.
            self.done.push((program, State::Stayed));
            return;
        }
        let step = if program.is_store() { Step::Store(work(context, move || fc_uninstall::remove_store_app(&copy))) } else { Step::Starting(work(context, move || fc_uninstall::start(&copy, silent))) };
        self.now = Some((program, step));
    }
}

fn toggle(chosen: &mut HashSet<usize>, index: usize) {
    if !chosen.remove(&index) {
        chosen.insert(index);
    }
}

fn cell(ui: &mut egui::Ui, width: f32, widget: impl egui::Widget) -> egui::Response {
    ui.allocate_ui_with_layout(vec2(width, 20.0), Layout::left_to_right(Align::Center), |ui| {
        ui.set_min_width(width);
        ui.add(widget)
    })
    .inner
}

/// Ô màu với chữ cái đầu, cho ứng dụng không có biểu tượng.
fn letter(ui: &egui::Ui, rect: egui::Rect, name: &str) {
    ui.painter().rect_filled(rect.shrink(1.0), 4.0, ui.visuals().widgets.inactive.bg_fill);
    let first = name.chars().find(|c| c.is_alphanumeric()).map(|c| c.to_uppercase().collect::<String>()).unwrap_or_default();
    ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, first, egui::FontId::proportional(13.0), ui.visuals().weak_text_color());
}

fn day(time: u64) -> String {
    let text = date(std::time::UNIX_EPOCH + Duration::from_secs(time));
    text.split(' ').next().unwrap_or_default().to_owned()
}

fn picture(path: &Path, number: i32) -> Option<egui::ColorImage> {
    if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("png")) {
        let image = image::open(path).ok()?.thumbnail(ICON as u32, ICON as u32).into_rgba8();
        return Some(egui::ColorImage::from_rgba_unmultiplied([image.width() as usize, image.height() as usize], image.as_raw()));
    }
    let icon = fc_uninstall::icon(path, number, ICON)?;
    Some(egui::ColorImage::from_rgba_unmultiplied([icon.side, icon.side], &icon.pixels))
}

fn kind_name(thing: &Thing) -> &'static str {
    match thing {
        Thing::Folder(_) => tr("Folder", "Thư mục"),
        Thing::Shortcut(_) => tr("Shortcut", "Lối tắt"),
        Thing::Key(..) => tr("Registry key", "Khoá registry"),
        Thing::Value(..) => tr("Starts with Windows", "Tự chạy cùng Windows"),
        Thing::Service(_) => tr("Service", "Dịch vụ"),
    }
}

fn outcomes(ui: &mut egui::Ui, done: &[(Program, State)]) {
    for (program, state) in done {
        let (text, color) = match state {
            State::Removed => (tr("removed", "đã gỡ").to_owned(), SUCCESS),
            State::NeedsRestart => (tr("removed, needs a restart", "đã gỡ, cần khởi động lại").to_owned(), SUCCESS),
            State::Stayed if program.is_broken() => (tr("no uninstaller left", "không còn bộ gỡ").to_owned(), ACCENT),
            State::Stayed => (tr("still installed: its uninstaller was closed or failed", "vẫn còn: bộ gỡ đã bị đóng hoặc báo lỗi").to_owned(), FAILURE),
            State::Failed(error) => (error.clone(), FAILURE),
        };
        ui.horizontal_wrapped(|ui| {
            ui.strong(&program.name);
            ui.colored_label(color, text);
        });
    }
}

fn traces(programs: &[Program]) -> Vec<Trace> {
    let mut list: Vec<Trace> = Vec::new();
    for program in programs {
        for leftover in fc_uninstall::scan(program, &AtomicBool::new(false)) {
            if !list.iter().any(|t| t.leftover.thing == leftover.thing) {
                list.push(Trace { title: program.name.clone(), chosen: leftover.certainty == Certainty::Sure, leftover });
            }
        }
    }
    list
}

/// Dọn phần làm được ngay; phần cần quyền quản trị giao cho một tiến trình khác, hỏi người dùng một lần.
fn clean(traces: Vec<Trace>) -> Result<Cleaned> {
    let folder = fc_model::settings::user_settings_path().and_then(|p| p.parent().map(|p| p.join("Uninstalled"))).unwrap_or_else(std::env::temp_dir);
    let title = traces.first().map(|t| t.title.clone()).unwrap_or_default();
    let things: Vec<Thing> = traces.iter().map(|t| t.leftover.thing.clone()).collect();
    let (backup, denied, mut kept) = fc_uninstall::clean(&things, &folder, &title)?;
    if !denied.is_empty() {
        let list = std::env::temp_dir().join(format!("ctrl-alt-kit-clean-{}.json", std::process::id()));
        let code = fc_uninstall::hand_over(&denied, &list)?;
        let result = crate::elevate::run(&["--clean-leftovers", &list.to_string_lossy(), &code]);
        let _ = std::fs::remove_file(&list);
        kept.extend(result.err().map(|e| format!("{e:#}")));
    }
    let gone: Vec<&Trace> = traces.iter().filter(|t| !t.leftover.is_there()).collect();
    let refused = kept.clone();
    kept.extend(traces.iter().filter(|t| t.leftover.is_there()).map(|t| t.leftover.thing.path()).filter(|p| !refused.iter().any(|k| k.contains(p.as_str()))).map(|p| format!("{} {p}", tr("Still there, something may be using it:", "Chưa xoá được, có thể đang được dùng:"))));
    Ok(Cleaned { backup: backup.map(|b| b.0), kept, count: gone.len(), size: gone.iter().map(|t| t.leftover.size).sum() })
}

impl eframe::App for Window {
    fn update(&mut self, context: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll(context);
        if let Some(path) = context.input(|i| i.raw.dropped_files.first().and_then(|f| f.path.clone())).filter(|_| matches!(self.stage, Stage::List)) {
            self.wanted = Some(path);
            self.chosen.clear();
            self.point_out();
            self.sift();
        }
        egui::CentralPanel::default().show(context, |ui| {
            ui.heading(tr("Uninstall apps", "Gỡ ứng dụng"));
            if let Some(error) = &self.error {
                ui.add(egui::Label::new(RichText::new(error).color(FAILURE)).wrap());
            }
            ui.add_space(6.0);
            let mut stage = std::mem::replace(&mut self.stage, Stage::List);
            let mut next = None;
            match &mut stage {
                Stage::List => {
                    self.list(ui);
                    // `list` có thể đã đổi sang bước hỏi.
                    stage = std::mem::replace(&mut self.stage, Stage::List);
                }
                Stage::Ask(chosen) => next = self.ask(ui, chosen),
                Stage::Working(job) => {
                    outcomes(ui, &job.done);
                    if let Some((program, step)) = &job.now {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.strong(&program.name);
                            ui.label(match step {
                                Step::Starting(_) => tr("opening its uninstaller...", "đang mở bộ gỡ..."),
                                Step::Running(_) if job.silent => tr("removing it...", "đang gỡ..."),
                                Step::Running(_) => tr("follow the steps in its own window", "làm theo các bước trong cửa sổ của nó"),
                                Step::Store(_) => tr("Windows is removing it...", "Windows đang gỡ..."),
                            });
                        });
                    }
                    for program in &job.waiting {
                        ui.horizontal(|ui| {
                            ui.add_space(24.0);
                            ui.weak(&program.name);
                        });
                    }
                    if !job.waiting.is_empty() {
                        ui.add_space(8.0);
                        if ui.button(tr("Skip the rest", "Bỏ qua phần còn lại")).clicked() {
                            job.waiting.clear();
                        }
                    }
                }
                Stage::Looking(_, done) => {
                    outcomes(ui, done);
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(tr("Looking for what is left...", "Đang tìm thứ còn sót..."));
                    });
                }
                Stage::Traces(traces, done) => match Window::traces(ui, traces, done) {
                    Some(None) => next = Some(Stage::Done(None, std::mem::take(done))),
                    Some(Some(_)) => {
                        let chosen: Vec<Trace> = std::mem::take(traces).into_iter().filter(|t| t.chosen).collect();
                        next = Some(Stage::Cleaning(Some(work(ui.ctx(), move || clean(chosen))), std::mem::take(done)));
                    }
                    None => {}
                },
                Stage::Cleaning(_, done) => {
                    outcomes(ui, done);
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(tr("Cleaning...", "Đang dọn..."));
                    });
                }
                Stage::Done(cleaned, done) => {
                    if Window::done(ui, cleaned.as_ref(), done) {
                        self.error = None;
                        self.reload(ui.ctx());
                        next = Some(Stage::List);
                    }
                }
            }
            self.stage = next.unwrap_or(stage);
        });
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn choosing_twice_is_not_choosing() {
        let mut chosen = HashSet::new();
        toggle(&mut chosen, 3);
        assert!(chosen.contains(&3));
        toggle(&mut chosen, 3);
        assert!(chosen.is_empty());
    }

    #[test]
    fn days_are_local() {
        assert_eq!(day(1_769_860_800), "31/01/2026");
    }
}
