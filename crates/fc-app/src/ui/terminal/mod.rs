//! Cửa sổ dòng lệnh kiểu PuTTY: SSH, Telnet, nối thô và cổng COM, nhiều tab.

mod colors;
mod keys;
mod screen;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel, sync_channel};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::Result;
use eframe::egui::{self, Key, Modifiers, RichText};
use fc_capture::{output, tr};
use fc_remote::shell::{self, Event, Shell};
use fc_remote::{Protocol, Server};
use serde::{Deserialize, Serialize};

use super::remote::Accounts;
use super::remote::accounts::{Chosen, Editor, Wants};
use super::tools::{finished, work};
use super::viewer::save_json;
use super::{ACCENT, FAILURE, fonts, primary_button};
use crate::launch::launch;
use colors::{SCHEMES, Scheme};
use screen::{Manners, Out, Screen};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Look {
    size: f32,
    scheme: String,
    /// Số dòng cũ giữ lại để cuộn xem.
    history: usize,
    copy_on_select: bool,
    right_click_pastes: bool,
    /// Ctrl+V được gửi cho máy chủ; dán bằng Shift+Insert hay Ctrl+Shift+V.
    ctrl_v_sent: bool,
}

impl Default for Look {
    fn default() -> Look {
        Look { size: 15.0, scheme: SCHEMES[0].name.into(), history: 10_000, copy_on_select: false, right_click_pastes: false, ctrl_v_sent: false }
    }
}

fn look_path() -> Option<PathBuf> {
    Some(fc_model::settings::user_settings_path()?.with_file_name("Terminal.json"))
}

#[derive(PartialEq)]
enum State {
    Connecting,
    Open,
    Closed,
}

struct Tab {
    id: u64,
    server: String,
    name: String,
    title: Option<String>,
    screen: Screen,
    state: State,
    shell: Option<Shell>,
    opening: Option<JoinHandle<Result<(Server, Shell)>>>,
    events: Receiver<Event>,
    /// Có chữ mới khi tab không hiện.
    fresh: bool,
    bell: Option<Instant>,
    log: Option<std::fs::File>,
}

enum Dialog {
    Servers(Editor),
    /// Dán nhiều dòng: từng dòng sẽ chạy ngay.
    Paste(String),
    Close(Option<usize>),
}

struct Terminal {
    accounts: Arc<Accounts>,
    tabs: Vec<Tab>,
    active: usize,
    next: u64,
    look: Look,
    saved: Look,
    fonts: fonts::Fonts,
    dialog: Option<Dialog>,
    message: Option<(String, bool, Instant)>,
    find: Option<String>,
    menu: Option<egui::Pos2>,
    title: String,
    allow_close: bool,
}

/// Mở cửa sổ dòng lệnh. `link`: "server:mã" của tài khoản đã lưu hoặc địa chỉ gõ tay; không có thì hiện danh sách.
pub fn run(link: Option<String>) -> ExitCode {
    super::open_window(tr("Terminal - Ctrl-Alt-Kit", "Dòng lệnh - Ctrl-Alt-Kit"), [1040.0, 680.0], move |context| Box::new(Terminal::new(context, link)))
}

fn scheme(name: &str) -> &'static Scheme {
    SCHEMES.iter().find(|s| s.name == name).unwrap_or(&SCHEMES[0])
}

impl Tab {
    fn connect(&mut self, context: &egui::Context, accounts: &Arc<Accounts>) {
        // Có hạn: lệnh đổ chữ nhanh hơn ta vẽ kịp thì máy chủ phải chờ, không dồn hết vào bộ nhớ.
        let (sender, events) = sync_channel(256);
        let (accounts, id, size, context) = (accounts.clone(), self.server.clone(), self.screen.size(), context.clone());
        self.events = events;
        self.shell = None;
        self.state = State::Connecting;
        let wake = context.clone();
        self.opening = Some(work(&context, move || {
            let server = accounts.server(&id)?;
            let shell = shell::open(server.clone(), accounts.around(), size, move |event| {
                let _ = sender.send(event);
                wake.request_repaint();
            });
            Ok((server, shell))
        }));
    }

    fn label(&self) -> &str {
        self.title.as_deref().filter(|t| !t.trim().is_empty()).unwrap_or(&self.name)
    }
}

impl Terminal {
    fn new(context: &egui::Context, link: Option<String>) -> Terminal {
        // Ctrl+− và Ctrl++ là phím của chương trình trên máy chủ.
        context.options_mut(|o| o.zoom_with_keyboard = false);
        let text = look_path().and_then(|p| std::fs::read_to_string(p).ok());
        let mut look: Look = text.and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        look.size = look.size.clamp(8.0, 40.0);
        look.history = look.history.clamp(0, 200_000);
        let accounts = Accounts::open(context);
        let mut terminal = Terminal {
            accounts,
            tabs: Vec::new(),
            active: 0,
            next: 0,
            saved: look.clone(),
            look,
            fonts: fonts::Fonts::install_for_terminal(context),
            dialog: None,
            message: None,
            find: None,
            menu: None,
            title: String::new(),
            allow_close: false,
        };
        match link {
            Some(link) => match terminal.accounts.from_link(&link) {
                Some(server) => terminal.open(context, server),
                None => terminal.tell(tr("This address is not understood.", "Không hiểu địa chỉ này."), true),
            },
            None => terminal.choose(),
        }
        terminal
    }

    fn tell(&mut self, text: impl Into<String>, error: bool) {
        self.message = Some((text.into(), error, Instant::now()));
    }

    fn choose(&mut self) {
        self.dialog = Some(Dialog::Servers(Editor::new(&self.accounts, Wants::Shell)));
    }

    fn open(&mut self, context: &egui::Context, server: String) {
        self.next += 1;
        let mut tab = Tab {
            id: self.next,
            name: self.accounts.title(&server),
            server,
            title: None,
            screen: Screen::new(self.look.history),
            state: State::Connecting,
            shell: None,
            opening: None,
            events: channel().1,
            fresh: false,
            bell: None,
            log: None,
        };
        tab.connect(context, &self.accounts);
        let at = if self.tabs.is_empty() { 0 } else { self.active + 1 };
        self.tabs.insert(at, tab);
        self.active = at;
    }

    fn close(&mut self, index: usize) {
        if index < self.tabs.len() {
            self.tabs.remove(index);
            if self.active > index || self.active == self.tabs.len() {
                self.active = self.active.saturating_sub(1);
            }
        }
    }

    /// Đóng tab; còn đang nối thì hỏi đã, vì lệnh đang chạy ở đó sẽ dừng theo.
    fn ask_close(&mut self, index: usize) {
        if self.tabs.get(index).is_some_and(|t| t.state == State::Open) {
            self.dialog = Some(Dialog::Close(Some(index)));
        } else {
            self.close(index);
        }
    }

    fn poll(&mut self, context: &egui::Context) {
        let colors = scheme(&self.look.scheme);
        let mut letters = Vec::new();
        for index in 0..self.tabs.len() {
            let tab = &mut self.tabs[index];
            match finished(&mut tab.opening) {
                Some(Ok((server, shell))) => {
                    tab.name = server.title();
                    let (columns, lines) = tab.screen.size();
                    shell.resize(columns, lines);
                    tab.shell = Some(shell);
                }
                Some(Err(error)) => {
                    tab.state = State::Closed;
                    tab.screen.note(&format!("{error:#}\n{}", again()), colors);
                }
                None => {}
            }
            let mut out = Vec::new();
            let since = Instant::now();
            // Máy chủ đổ chữ rất nhanh thì vẫn phải nhường cho phím và chuột.
            while since.elapsed() < Duration::from_millis(12) {
                match tab.events.try_recv() {
                    Ok(Event::Open) => {
                        tab.state = State::Open;
                        // Cửa sổ có thể đã đổi cỡ trong lúc nối.
                        let (columns, lines) = tab.screen.size();
                        if let Some(shell) = &tab.shell {
                            shell.resize(columns, lines);
                        }
                    }
                    Ok(Event::Data(data)) => {
                        if let Some(log) = &mut tab.log {
                            if log.write_all(&data).is_err() {
                                tab.log = None;
                            }
                        }
                        letters.push(String::from_utf8_lossy(&data).into_owned());
                        out.extend(tab.screen.feed(&data, colors));
                        tab.fresh |= index != self.active;
                    }
                    Ok(Event::Note(text)) => tab.screen.note(&text, colors),
                    Ok(Event::Closed(result)) => {
                        tab.state = State::Closed;
                        tab.shell = None;
                        let text = match result {
                            Ok(None | Some(0)) => tr("The connection is closed.", "Đã ngắt kết nối.").to_owned(),
                            Ok(Some(code)) => format!("{} ({code})", tr("The connection is closed.", "Đã ngắt kết nối.")),
                            Err(error) => error,
                        };
                        tab.screen.note(&format!("{text}\n{}", again()), colors);
                    }
                    Err(_) => break,
                }
            }
            if since.elapsed() >= Duration::from_millis(12) {
                context.request_repaint();
            }
            tab.screen.settle(context);
            self.handle(context, index, out);
        }
        if !letters.is_empty() {
            self.fonts.ensure(context, letters.into_iter());
        }
    }

    fn handle(&mut self, context: &egui::Context, index: usize, out: Vec<Out>) {
        for out in out {
            let Some(tab) = self.tabs.get_mut(index) else { return };
            match out {
                Out::Send(data) => match &tab.shell {
                    Some(shell) => shell.send(data),
                    None if tab.state == State::Closed && data == b"\r" => tab.connect(context, &self.accounts),
                    None => {}
                },
                Out::Resize(columns, lines) => {
                    if let Some(shell) = &tab.shell {
                        shell.resize(columns, lines);
                    }
                }
                Out::Copied(text) => {
                    if let Err(error) = output::copy_text(&text) {
                        self.tell(format!("{error:#}"), true);
                    }
                }
                Out::Paste => self.paste(None),
                Out::Title(title) => tab.title = title,
                Out::Bell => tab.bell = Some(Instant::now()),
                Out::Open(link) => context.open_url(egui::OpenUrl::new_tab(link)),
                Out::Menu(at) => self.menu = Some(at),
            }
        }
    }

    fn paste(&mut self, text: Option<String>) {
        let text = text.or_else(|| output::clipboard_text()).filter(|t| !t.is_empty());
        let (Some(text), Some(tab)) = (text, self.tabs.get(self.active)) else { return };
        if tab.screen.runs_pasted_lines(&text) {
            self.dialog = Some(Dialog::Paste(text));
        } else {
            self.send_pasted(&text);
        }
    }

    fn send_pasted(&mut self, text: &str) {
        if let Some(tab) = self.tabs.get_mut(self.active) {
            let data = tab.screen.paste(text);
            if let Some(shell) = &tab.shell {
                shell.send(data);
            }
        }
    }

    /// Phím tắt của cửa sổ, lấy ra trước khi màn hình nhận phím.
    fn shortcuts(&mut self, context: &egui::Context) {
        let both = Modifiers::CTRL | Modifiers::SHIFT;
        let pressed = |modifiers: Modifiers, key: Key| context.input_mut(|i| i.modifiers.matches_exact(modifiers) && i.consume_key(modifiers, key));
        if pressed(both, Key::T) {
            self.choose();
        }
        if pressed(both, Key::W) {
            self.ask_close(self.active);
        }
        if pressed(both, Key::F) {
            self.find = Some(String::new());
        }
        if !self.tabs.is_empty() {
            let count = self.tabs.len();
            if pressed(Modifiers::CTRL, Key::Tab) {
                self.active = (self.active + 1) % count;
            }
            if pressed(both, Key::Tab) {
                self.active = (self.active + count - 1) % count;
            }
        }
        let wheel = context.input(|i| if i.modifiers.command { i.raw_scroll_delta.y } else { 0.0 });
        if wheel != 0.0 {
            self.look.size = (self.look.size + wheel.signum()).clamp(8.0, 40.0);
        }
        let (texts, modifiers) = context.input(|i| {
            let texts: Vec<String> = i.events.iter().filter_map(|e| if let egui::Event::Paste(t) = e { Some(t.clone()) } else { None }).collect();
            (texts, i.modifiers)
        });
        for text in texts {
            if self.look.ctrl_v_sent && modifiers.ctrl && !modifiers.shift {
                if let Some(shell) = self.tabs.get(self.active).and_then(|t| t.shell.as_ref()) {
                    shell.send([0x16]);
                }
            } else {
                self.paste(Some(text));
            }
        }
    }

    fn toolbar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            if ui.button(format!("+ {}", tr("Connect", "Nối"))).on_hover_text("Ctrl+Shift+T").clicked() {
                self.choose();
            }
            let context = ui.ctx().clone();
            let Some(tab) = self.tabs.get_mut(self.active) else { return };
            let server = tab.server.clone();
            if tab.state == State::Closed && ui.button(tr("Connect again", "Nối lại")).clicked() {
                tab.connect(&context, &self.accounts);
            }
            let known = self.accounts.known(&server);
            if tab.state == State::Closed && known.is_some() && !server.starts_with("visit-") && ui.button(tr("Change the server's settings", "Sửa máy chủ này")).clicked() {
                self.dialog = Some(Dialog::Servers(Editor::edit(&self.accounts, Wants::Shell, &server)));
            }
            let secure = known.as_ref().is_some_and(|s| s.protocol == Protocol::Ssh);
            let (mut double, mut files) = (false, false);
            double |= ui.button(tr("Duplicate the tab", "Nhân đôi tab")).clicked();
            if secure {
                files = ui.button(tr("Files on this server", "File trên máy chủ này")).on_hover_text("SFTP").clicked();
            }
            if ui.button(tr("Find", "Tìm")).on_hover_text("Ctrl+Shift+F").clicked() {
                self.find = Some(String::new());
            }
            let logging = tab.log.is_some();
            let text = if logging { tr("Stop saving the output", "Thôi ghi lại") } else { tr("Save the output to a file...", "Ghi lại vào file...") };
            if ui.selectable_label(logging, text).clicked() {
                tab.log = None;
                if !logging {
                    if let Some(path) = rfd::FileDialog::new().set_file_name("terminal.log").save_file() {
                        match std::fs::File::create(path) {
                            Ok(file) => tab.log = Some(file),
                            Err(error) => self.message = Some((error.to_string(), true, Instant::now())),
                        }
                    }
                }
            }
            if known.is_some_and(|s| matches!(s.protocol, Protocol::Serial | Protocol::Telnet | Protocol::Ssh)) {
                if let Some(shell) = &tab.shell {
                    if ui.button("Break").on_hover_text(tr("Send a break signal, used to enter the boot loader of devices", "Gửi tín hiệu ngắt, dùng để vào bộ nạp của thiết bị")).clicked() {
                        shell.send_break();
                    }
                }
            }
            self.settings(ui);
            if double {
                self.open(&context, server.clone());
            }
            if files {
                let result = launch([Path::new("--files"), Path::new(&self.accounts.link(&server))]);
                if let Err(error) = result {
                    self.tell(format!("{error:#}"), true);
                }
            }
        });
    }

    fn settings(&mut self, ui: &mut egui::Ui) {
        ui.menu_button(tr("Settings", "Cài đặt"), |ui| {
            let look = &mut self.look;
            ui.horizontal(|ui| {
                ui.label(tr("Letter size", "Cỡ chữ"));
                ui.add(egui::DragValue::new(&mut look.size).range(8.0..=40.0).speed(0.2));
            });
            ui.horizontal(|ui| {
                ui.label(tr("Lines kept for scrolling back", "Số dòng giữ để cuộn lại"));
                ui.add(egui::DragValue::new(&mut look.history).range(0..=200_000).speed(100.0));
            });
            ui.separator();
            for scheme in &SCHEMES {
                ui.radio_value(&mut look.scheme, scheme.name.to_owned(), scheme.name);
            }
            ui.separator();
            ui.checkbox(&mut look.copy_on_select, tr("Copy as soon as text is selected, as in PuTTY", "Chọn chữ là chép luôn, như PuTTY"));
            ui.checkbox(&mut look.right_click_pastes, tr("Right click pastes, as in PuTTY", "Bấm chuột phải là dán, như PuTTY"));
            ui.checkbox(&mut look.ctrl_v_sent, tr("Send Ctrl+V to the server (paste with Shift+Insert)", "Gửi Ctrl+V cho máy chủ (dán bằng Shift+Insert)"));
        });
    }

    fn tab_bar(&mut self, ui: &mut egui::Ui) {
        let (mut open, mut close) = (None, None);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 3.0;
            for (index, tab) in self.tabs.iter().enumerate() {
                let sign = match tab.state {
                    State::Connecting => "…",
                    State::Closed => "×",
                    State::Open if tab.bell.is_some_and(|b| b.elapsed() < Duration::from_secs(2)) => "🔔",
                    State::Open if tab.fresh => "•",
                    State::Open => "",
                };
                let mut label: String = tab.label().chars().take(32).collect();
                if !sign.is_empty() {
                    label = format!("{sign} {label}");
                }
                let text = if tab.fresh { RichText::new(label).color(ACCENT) } else { RichText::new(label) };
                let response = ui.push_id(tab.id, |ui| ui.selectable_label(index == self.active, text)).inner.on_hover_text(&tab.name);
                if response.clicked() {
                    open = Some(index);
                }
                if response.middle_clicked() {
                    close = Some(index);
                }
            }
            if !self.tabs.is_empty() && ui.small_button("×").on_hover_text(format!("{} (Ctrl+Shift+W)", tr("Close this tab", "Đóng tab này"))).clicked() {
                close = Some(self.active);
            }
        });
        if let Some(index) = open {
            self.active = index;
        }
        if let Some(index) = close {
            self.ask_close(index);
        }
    }

    fn find_bar(&mut self, ui: &mut egui::Ui) {
        let Some(text) = &mut self.find else { return };
        let mut way = None;
        let mut close = false;
        ui.horizontal(|ui| {
            ui.label(tr("Find", "Tìm"));
            let edit = ui.add(egui::TextEdit::singleline(text).id_salt("find").desired_width(260.0));
            let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            if enter || !edit.has_focus() && text.is_empty() && !edit.lost_focus() {
                edit.request_focus();
            }
            if ui.button(tr("Previous", "Trước")).clicked() || enter {
                way = Some(true);
            }
            if ui.button(tr("Next", "Sau")).clicked() {
                way = Some(false);
            }
            close = ui.small_button("×").clicked() || ui.input(|i| i.key_pressed(Key::Escape));
        });
        if let (Some(back), Some(tab)) = (way.filter(|_| !text.is_empty()), self.tabs.get_mut(self.active)) {
            if !tab.screen.find(text, back) {
                self.message = Some((tr("Not found", "Không thấy").into(), true, Instant::now()));
            }
        }
        if close {
            self.find = None;
        }
    }

    fn context_menu(&mut self, context: &egui::Context) {
        let Some(at) = self.menu else { return };
        let Some(tab) = self.tabs.get_mut(self.active) else { return };
        let (mut done, mut paste, mut copied) = (false, false, None);
        let response = egui::Area::new(egui::Id::new("terminal-menu")).order(egui::Order::Foreground).fixed_pos(at).constrain(true).show(context, |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.set_max_width(240.0);
                ui.with_layout(egui::Layout::top_down_justified(egui::Align::Min), |ui| {
                    let selected = tab.screen.selected();
                    if ui.add_enabled(selected.is_some(), egui::Button::new(tr("Copy", "Chép")).frame(false)).clicked() {
                        copied = selected;
                        done = true;
                    }
                    if ui.add(egui::Button::new(tr("Paste", "Dán")).frame(false)).clicked() {
                        (paste, done) = (true, true);
                    }
                    if ui.add(egui::Button::new(tr("Select everything", "Chọn hết")).frame(false)).clicked() {
                        tab.screen.select_all();
                        done = true;
                    }
                    if ui.add(egui::Button::new(tr("Forget the lines above", "Xoá các dòng đã trôi")).frame(false)).clicked() {
                        tab.screen.clear_history();
                        done = true;
                    }
                });
            });
        });
        let away = context.input(|i| i.pointer.any_pressed() && i.pointer.interact_pos().is_some_and(|p| !response.response.rect.contains(p)));
        if done || away || context.input(|i| i.key_pressed(Key::Escape)) {
            self.menu = None;
        }
        if let Some(text) = copied {
            let _ = output::copy_text(&text);
        }
        if paste {
            self.paste(None);
        }
    }

    fn dialogs(&mut self, context: &egui::Context) {
        let Some(mut dialog) = self.dialog.take() else { return };
        if let Dialog::Servers(editor) = &mut dialog {
            match editor.show(context, &self.accounts) {
                Some(Chosen::Connect(server)) => self.open(context, server),
                Some(Chosen::Close) => {}
                None => self.dialog = Some(dialog),
            }
            return;
        }
        let (mut yes, mut no) = (false, context.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)));
        egui::Modal::new(egui::Id::new("terminal-dialog")).show(context, |ui| {
            ui.set_width(520.0);
            let button = match &dialog {
                Dialog::Paste(text) => {
                    ui.heading(tr("Paste several lines?", "Dán nhiều dòng?"));
                    ui.add(egui::Label::new(tr("Each line runs at once as a command on the server.", "Mỗi dòng sẽ chạy ngay như một lệnh trên máy chủ.")).wrap());
                    ui.add_space(6.0);
                    egui::ScrollArea::vertical().max_height(240.0).show(ui, |ui| {
                        let shown: String = text.chars().take(4000).collect();
                        ui.add(egui::Label::new(RichText::new(shown).monospace()).wrap());
                    });
                    tr("Paste", "Dán")
                }
                Dialog::Close(Some(_)) => {
                    ui.heading(tr("Close this connection?", "Đóng kết nối này?"));
                    ui.label(tr("Commands still running there may be stopped.", "Lệnh còn đang chạy ở đó có thể bị dừng."));
                    tr("Close", "Đóng")
                }
                _ => {
                    let count = self.tabs.iter().filter(|t| t.state == State::Open).count();
                    ui.heading(tr("Close all connections?", "Đóng mọi kết nối?"));
                    ui.label(format!("{} {count}", tr("Still connected:", "Đang còn nối:")));
                    tr("Close", "Đóng")
                }
            };
            ui.add_space(10.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                yes = ui.add(primary_button(button)).clicked();
                no |= ui.button(tr("Cancel", "Huỷ")).clicked();
            });
        });
        if !yes {
            if !no {
                self.dialog = Some(dialog);
            }
            return;
        }
        match dialog {
            Dialog::Paste(text) => self.send_pasted(&text),
            Dialog::Close(Some(index)) => self.close(index),
            _ => {
                self.allow_close = true;
                context.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }
}

fn again() -> &'static str {
    tr("Press Enter to connect again.", "Bấm Enter để nối lại.")
}

impl eframe::App for Terminal {
    fn update(&mut self, context: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll(context);
        let open = self.tabs.iter().any(|t| t.state == State::Open);
        if context.input(|i| i.viewport().close_requested()) && !self.allow_close && open {
            context.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.dialog = Some(Dialog::Close(None));
        }
        let idle = self.dialog.is_none() && !self.accounts.is_asking() && self.menu.is_none();
        let here = egui::Id::new("terminal-keys");
        let typing = self.find.is_some() && context.memory(|m| m.focused().is_some_and(|f| f != here));
        if idle && !typing {
            super::hold_keys(context, here);
        }
        let keys = idle && !typing && !context.memory(|m| m.any_popup_open());
        if keys {
            self.shortcuts(context);
        }
        let title = self.tabs.get(self.active).map_or_else(|| tr("Terminal - Ctrl-Alt-Kit", "Dòng lệnh - Ctrl-Alt-Kit").to_owned(), |t| format!("{} - Ctrl-Alt-Kit", t.label()));
        if title != self.title {
            context.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.title = title;
        }

        egui::TopBottomPanel::top("terminal-top").show(context, |ui| {
            ui.add_space(3.0);
            self.toolbar(ui);
            self.tab_bar(ui);
            self.find_bar(ui);
            ui.add_space(2.0);
        });
        if let Some((text, error, since)) = &self.message {
            let old = since.elapsed() > Duration::from_secs(8);
            egui::TopBottomPanel::bottom("terminal-message").show(context, |ui| ui.colored_label(if *error { FAILURE } else { ACCENT }, text));
            if old {
                self.message = None;
            } else {
                context.request_repaint_after(Duration::from_secs(1));
            }
        }
        let colors = scheme(&self.look.scheme);
        let manners = Manners { copy_on_select: self.look.copy_on_select, right_click_pastes: self.look.right_click_pastes };
        let mut out = Vec::new();
        egui::CentralPanel::default().frame(egui::Frame::new()).show(context, |ui| match self.tabs.get_mut(self.active) {
            Some(tab) => {
                tab.fresh = false;
                let area = ui.available_rect_before_wrap();
                // Hộp thoại đang mở thì chuột và phím là của nó.
                out = ui.push_id(tab.id, |ui| tab.screen.show(ui, area, keys, self.look.size, colors, manners)).inner;
                if tab.state == State::Connecting {
                    ui.put(egui::Rect::from_center_size(area.center(), egui::vec2(32.0, 32.0)), egui::Spinner::new());
                }
                if tab.bell.is_some_and(|b| b.elapsed() < Duration::from_millis(120)) {
                    ui.painter().rect_filled(area, 0.0, egui::Color32::from_white_alpha(28));
                    context.request_repaint_after(Duration::from_millis(130));
                }
            }
            None => {
                ui.centered_and_justified(|ui| ui.weak(tr("Not connected to any server.", "Chưa nối tới máy chủ nào.")));
            }
        });
        self.handle(context, self.active, out);
        self.context_menu(context);
        if !self.accounts.clone().show(context) {
            self.dialogs(context);
        }
        if self.look != self.saved && !context.input(|i| i.pointer.any_down()) {
            self.saved = self.look.clone();
            let _ = save_json(look_path(), &self.look);
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.accounts.close();
    }
}
