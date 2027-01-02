//! Hộp quản lý tài khoản: danh sách bên trái, chi tiết bên phải.

use std::sync::Arc;

use eframe::egui::{self, Key, RichText};
use fc_capture::tr;
use fc_remote::{Forward, Protocol, Server, Vault, forget, putty, shell};

use super::{Accounts, lock};
use crate::ui::{FAILURE, SUCCESS, primary_button};

#[derive(Clone, Copy, PartialEq)]
pub enum Wants {
    Files,
    Shell,
}

impl Wants {
    fn fits(self, protocol: Protocol) -> bool {
        match self {
            Wants::Files => protocol.has_files(),
            Wants::Shell => protocol.has_shell(),
        }
    }
}

pub enum Chosen {
    Connect(String),
    Close,
}

enum Asking {
    Remove,
    /// Đặt mật khẩu chính: gõ hai lần.
    Password { first: String, second: String },
    StartOver,
}

pub struct Editor {
    wants: Wants,
    draft: Option<Server>,
    quick: String,
    filter: String,
    visible: bool,
    asking: Option<Asking>,
    message: Option<(String, bool)>,
    ports: Vec<(String, String)>,
}

pub fn protocol_name(protocol: Protocol) -> &'static str {
    match protocol {
        Protocol::Ssh => tr("SSH / SFTP (encrypted)", "SSH / SFTP (có mã hoá)"),
        Protocol::Ftp => tr("FTP (not encrypted)", "FTP (không mã hoá)"),
        Protocol::Ftps => tr("FTP over TLS (encrypted)", "FTP qua TLS (có mã hoá)"),
        Protocol::FtpsImplicit => tr("FTP over TLS, old style (port 990)", "FTP qua TLS, kiểu cũ (cổng 990)"),
        Protocol::Telnet => tr("Telnet (not encrypted)", "Telnet (không mã hoá)"),
        Protocol::Raw => tr("Raw TCP (not encrypted)", "TCP thô (không mã hoá)"),
        Protocol::Serial => tr("Serial port (COM)", "Cổng nối tiếp (COM)"),
    }
}

const LABEL: f32 = 150.0;

fn row(ui: &mut egui::Ui, label: &str, add: impl FnOnce(&mut egui::Ui)) {
    ui.horizontal(|ui| {
        let size = egui::vec2(LABEL, ui.spacing().interact_size.y);
        ui.allocate_ui_with_layout(size, egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.set_min_width(LABEL);
            ui.add(egui::Label::new(label).truncate());
        });
        add(ui);
    });
}

fn line(ui: &mut egui::Ui, text: &mut String) -> egui::Response {
    ui.add(egui::TextEdit::singleline(text).desired_width(f32::INFINITY))
}

fn number(ui: &mut egui::Ui, value: &mut u16, hint: &str) {
    let mut text = if *value == 0 { String::new() } else { value.to_string() };
    if ui.add(egui::TextEdit::singleline(&mut text).desired_width(64.0).hint_text(hint)).changed() {
        let digits: String = text.chars().filter(char::is_ascii_digit).collect();
        *value = digits.parse().unwrap_or(if digits.is_empty() { 0 } else { *value });
    }
}

impl Editor {
    pub fn new(accounts: &Arc<Accounts>, wants: Wants) -> Editor {
        if let Ok(vault) = &mut *lock(&accounts.vault) {
            let _ = vault.refresh();
        }
        let editor = Editor { wants, draft: None, quick: String::new(), filter: String::new(), visible: false, asking: None, message: None, ports: Vec::new() };
        editor.unlock(accounts);
        editor
    }

    /// Mở sẵn một tài khoản để sửa.
    pub fn edit(accounts: &Arc<Accounts>, wants: Wants, id: &str) -> Editor {
        Editor { draft: accounts.known(id), ..Editor::new(accounts, wants) }
    }

    fn unlock(&self, accounts: &Arc<Accounts>) {
        if lock(&accounts.vault).as_ref().is_ok_and(Vault::is_locked) {
            let accounts = accounts.clone();
            std::thread::spawn(move || accounts.unlock());
        }
    }

    fn fail(&mut self, error: &anyhow::Error) {
        self.message = Some((format!("{error:#}"), true));
    }

    fn change(&mut self, accounts: &Accounts, change: impl FnOnce(&mut Vec<Server>)) -> bool {
        let result = match &mut *lock(&accounts.vault) {
            Ok(vault) => vault.change(change),
            Err(error) => Err(anyhow::anyhow!("{error}")),
        };
        match result {
            Ok(()) => true,
            Err(error) => {
                self.fail(&error);
                false
            }
        }
    }

    fn is_changed(&self, accounts: &Accounts) -> bool {
        self.draft.as_ref().is_some_and(|d| accounts.known(&d.id).as_ref() != Some(d))
    }

    /// Ghi bản đang sửa nếu nó đủ dùng; `None` là chưa đủ hoặc không ghi được.
    fn save(&mut self, accounts: &Accounts) -> Option<String> {
        let mut draft = self.draft.clone()?;
        draft.host = draft.host.trim().to_owned();
        draft.user = draft.user.trim().to_owned();
        if draft.host.is_empty() {
            self.message = Some((tr("Type the server's address first.", "Hãy gõ địa chỉ máy chủ trước.").into(), true));
            return None;
        }
        if draft.id.is_empty() {
            draft.id = new_id(&accounts.saved());
        }
        let (id, saved) = (draft.id.clone(), draft.clone());
        let done = self.change(accounts, move |servers| match servers.iter_mut().find(|s| s.id == saved.id) {
            Some(server) => *server = saved,
            None => servers.push(saved),
        });
        if !done {
            return None;
        }
        // Mật khẩu hay địa chỉ vừa đổi thì đường nối cũ không còn đúng.
        forget(&id);
        self.draft = Some(draft);
        self.message = None;
        Some(id)
    }

    /// Chuyển sang tài khoản khác; bản đang sửa dở mà dùng được thì giữ lại.
    fn switch(&mut self, accounts: &Accounts, to: Option<Server>) {
        let worth = self.draft.as_ref().is_some_and(|d| !d.host.trim().is_empty());
        if worth && self.is_changed(accounts) && self.save(accounts).is_none() {
            return;
        }
        self.draft = to;
        self.visible = false;
        self.message = None;
    }

    pub fn show(&mut self, context: &egui::Context, accounts: &Arc<Accounts>) -> Option<Chosen> {
        let mut chosen = None;
        let screen = context.screen_rect().size();
        let size = egui::vec2((screen.x - 60.0).clamp(440.0, 900.0), (screen.y - 90.0).clamp(260.0, 620.0));
        egui::Modal::new(egui::Id::new("accounts")).show(context, |ui| {
            ui.set_width(size.x);
            ui.set_height(size.y);
            let (locked, broken) = match &*lock(&accounts.vault) {
                Ok(vault) => (vault.is_locked(), None),
                Err(error) => (false, Some(error.clone())),
            };
            ui.horizontal(|ui| {
                ui.heading(tr("Servers", "Máy chủ"));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button(tr("Close", "Đóng")).clicked() {
                        chosen = Some(Chosen::Close);
                    }
                    if !locked && broken.is_none() {
                        self.safety(ui, accounts);
                    }
                });
            });
            ui.add_space(4.0);
            self.quick(ui, accounts, &mut chosen);
            ui.separator();
            if let Some(error) = broken {
                self.broken(ui, accounts, &error);
                return;
            }
            if locked {
                ui.label(tr("The saved accounts are locked", "Kho tài khoản đang khoá"));
                if ui.button(tr("Unlock", "Mở khoá")).clicked() {
                    self.unlock(accounts);
                }
                return;
            }
            let height = ui.available_height();
            ui.horizontal_top(|ui| {
                ui.allocate_ui_with_layout(egui::vec2(240.0, height), egui::Layout::top_down_justified(egui::Align::Min), |ui| {
                    ui.set_min_height(height);
                    self.list(ui, accounts, &mut chosen);
                });
                ui.separator();
                ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), height), egui::Layout::top_down(egui::Align::Min), |ui| self.details(ui, accounts, &mut chosen));
            });
        });
        self.ask(context, accounts);
        let escape = self.asking.is_none() && context.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape));
        if escape {
            chosen = Some(Chosen::Close);
        }
        if matches!(chosen, Some(Chosen::Close)) {
            self.switch(accounts, None);
            if self.draft.is_some() {
                // Chưa ghi được: để người dùng thấy lý do.
                return None;
            }
        }
        chosen
    }

    fn safety(&mut self, ui: &mut egui::Ui, accounts: &Accounts) {
        let has = lock(&accounts.vault).as_ref().is_ok_and(Vault::has_password);
        ui.menu_button(tr("Protection", "Bảo vệ"), |ui| {
            ui.set_max_width(340.0);
            let text = if has {
                tr("The accounts are encrypted and open only with your master password.", "Tài khoản được mã hoá và chỉ mở được bằng mật khẩu chính của bạn.")
            } else {
                tr("The accounts are encrypted and open only while you are signed in to this computer. A master password protects them even from someone using your session.", "Tài khoản được mã hoá và chỉ mở được khi bạn đăng nhập máy này. Đặt mật khẩu chính thì người ngồi vào máy bạn cũng không mở được.")
            };
            ui.add(egui::Label::new(text).wrap());
            ui.separator();
            let set = if has { tr("Change the master password...", "Đổi mật khẩu chính...") } else { tr("Set a master password...", "Đặt mật khẩu chính...") };
            if ui.button(set).clicked() {
                self.asking = Some(Asking::Password { first: String::new(), second: String::new() });
                ui.close_menu();
            }
            if has && ui.button(tr("Remove the master password", "Bỏ mật khẩu chính")).clicked() {
                self.set_password(accounts, None);
                ui.close_menu();
            }
        });
    }

    fn set_password(&mut self, accounts: &Accounts, password: Option<&str>) {
        let result = match &mut *lock(&accounts.vault) {
            Ok(vault) => vault.set_password(password),
            Err(error) => Err(anyhow::anyhow!("{error}")),
        };
        match result {
            Ok(()) if password.is_some() => self.message = Some((tr("The master password is set. It cannot be recovered if you forget it.", "Đã đặt mật khẩu chính. Nếu quên thì không lấy lại được.").into(), false)),
            Ok(()) => self.message = Some((tr("The master password is removed.", "Đã bỏ mật khẩu chính.").into(), false)),
            Err(error) => self.fail(&error),
        }
    }

    fn quick(&mut self, ui: &mut egui::Ui, accounts: &Accounts, chosen: &mut Option<Chosen>) {
        ui.horizontal(|ui| {
            ui.label(tr("Quick connect", "Nối nhanh"));
            let hint = if self.wants == Wants::Files { "sftp://user@example.com/folder" } else { "user@example.com:22" };
            let edit = ui.add(egui::TextEdit::singleline(&mut self.quick).desired_width(ui.available_width() - 110.0).hint_text(hint));
            let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            if (ui.button(tr("Connect", "Nối")).clicked() || enter) && !self.quick.trim().is_empty() {
                match Server::parse(&self.quick).filter(|s| self.wants.fits(s.protocol)) {
                    Some(server) => *chosen = Some(Chosen::Connect(accounts.visit(server))),
                    None => self.message = Some((tr("This address is not understood.", "Không hiểu địa chỉ này.").into(), true)),
                }
            }
        });
    }

    fn broken(&mut self, ui: &mut egui::Ui, accounts: &Accounts, error: &str) {
        ui.colored_label(FAILURE, error);
        ui.add(egui::Label::new(tr("The saved accounts belong to another Windows account or computer, or the file is damaged. You can still use quick connect.", "Kho tài khoản thuộc về tài khoản Windows hay máy khác, hoặc file bị hỏng. Bạn vẫn nối nhanh được.")).wrap());
        if ui.button(tr("Put the old file aside and start a new list", "Cất file cũ sang bên và lập danh sách mới")).clicked() {
            self.asking = Some(Asking::StartOver);
        }
        let _ = accounts;
    }

    fn list(&mut self, ui: &mut egui::Ui, accounts: &Accounts, chosen: &mut Option<Chosen>) {
        let all = accounts.saved();
        ui.horizontal(|ui| {
            if ui.button(format!("+ {}", tr("New", "Thêm"))).clicked() {
                let protocol = Protocol::Ssh;
                self.switch(accounts, Some(Server { protocol, ..Server::default() }));
            }
            let current = self.draft.clone().filter(|d| !d.id.is_empty());
            if ui.add_enabled(current.is_some(), egui::Button::new(tr("Duplicate", "Nhân đôi"))).clicked() {
                if let Some(mut copy) = current.clone() {
                    copy.id = String::new();
                    copy.name = format!("{} (2)", copy.title());
                    self.switch(accounts, Some(copy));
                }
            }
            if ui.add_enabled(current.is_some(), egui::Button::new(tr("Delete", "Xoá"))).clicked() {
                self.asking = Some(Asking::Remove);
            }
        });
        if all.len() > 8 {
            ui.add(egui::TextEdit::singleline(&mut self.filter).hint_text(tr("Filter", "Lọc")));
        }
        let wanted = self.filter.to_lowercase();
        let mut shown: Vec<&Server> = all.iter().filter(|s| self.wants.fits(s.protocol)).filter(|s| wanted.is_empty() || format!("{} {} {}", s.title(), s.address(), s.group).to_lowercase().contains(&wanted)).collect();
        shown.sort_by_key(|s| (s.group.to_lowercase(), s.title().to_lowercase()));
        let mut next = None;
        let bottom = if cfg!(windows) { 34.0 } else { 0.0 };
        egui::ScrollArea::vertical().max_height(ui.available_height() - bottom).auto_shrink([false, false]).show(ui, |ui| {
            if shown.is_empty() {
                ui.weak(tr("No servers saved yet.", "Chưa lưu máy chủ nào."));
            }
            let mut group = "";
            for server in shown {
                if server.group != group {
                    group = &server.group;
                    ui.add_space(4.0);
                    ui.label(RichText::new(group).strong().small());
                }
                let on = self.draft.as_ref().is_some_and(|d| d.id == server.id);
                let response = ui.selectable_label(on, server.title()).on_hover_text(server.address());
                if response.clicked() && !on {
                    next = Some(server.clone());
                }
                if response.double_clicked() {
                    *chosen = Some(Chosen::Connect(server.id.clone()));
                }
            }
        });
        if let Some(server) = next {
            self.switch(accounts, Some(server));
        }
        if cfg!(windows) && ui.button(tr("Import from PuTTY", "Lấy từ PuTTY")).clicked() {
            self.import(accounts);
        }
    }

    fn import(&mut self, accounts: &Accounts) {
        let all = accounts.saved();
        let mut fresh: Vec<Server> = putty::sessions().into_iter().filter(|s| !all.iter().any(|a| a.title() == s.title() && a.address() == s.address())).collect();
        let count = fresh.len();
        for index in 0..count {
            let id = new_id(all.iter().chain(&fresh[..index]));
            fresh[index].id = id;
        }
        if count == 0 {
            self.message = Some((tr("PuTTY has no sessions that are not here yet.", "PuTTY không có phiên nào mà ở đây chưa có.").into(), false));
        } else if self.change(accounts, move |servers| servers.extend(fresh)) {
            self.message = Some((format!("{} {count}", tr("Sessions imported:", "Đã lấy số phiên:")), false));
        }
    }

    fn details(&mut self, ui: &mut egui::Ui, accounts: &Accounts, chosen: &mut Option<Chosen>) {
        let changed = self.is_changed(accounts);
        egui::TopBottomPanel::bottom("account-buttons").show_separator_line(false).frame(egui::Frame::new()).show_inside(ui, |ui| {
            ui.add_space(6.0);
            if let Some((text, error)) = &self.message {
                ui.add(egui::Label::new(RichText::new(text).color(if *error { FAILURE } else { SUCCESS })).wrap());
            }
            if self.draft.is_none() {
                return;
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add(primary_button(tr("Connect", "Nối"))).clicked() {
                    *chosen = self.save(accounts).map(Chosen::Connect);
                }
                if ui.add_enabled(changed, egui::Button::new(tr("Save", "Lưu"))).clicked() && self.save(accounts).is_some() {
                    self.message = Some((tr("Saved", "Đã lưu").into(), false));
                }
                if ui.add_enabled(changed, egui::Button::new(tr("Undo the changes", "Bỏ thay đổi"))).clicked() {
                    self.draft = self.draft.take().and_then(|d| accounts.known(&d.id));
                }
            });
        });
        let all = accounts.saved();
        let (wants, visible, ports) = (self.wants, &mut self.visible, &mut self.ports);
        let Some(draft) = &mut self.draft else {
            ui.add(egui::Label::new(tr("Choose a server on the left, or add a new one.", "Chọn một máy chủ bên trái, hoặc thêm máy mới.")).wrap());
            ui.add_space(6.0);
            ui.add(egui::Label::new(RichText::new(tr("Addresses, user names and passwords are stored encrypted on this computer only.", "Địa chỉ, tên đăng nhập và mật khẩu chỉ lưu trên máy này và được mã hoá.")).weak()).wrap());
            return;
        };
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            form(ui, draft, wants, visible, ports, &all);
        });
    }

    fn ask(&mut self, context: &egui::Context, accounts: &Accounts) {
        let Some(mut asking) = self.asking.take() else { return };
        let (mut yes, mut no) = (false, context.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape)));
        egui::Modal::new(egui::Id::new("accounts-ask")).show(context, |ui| {
            ui.set_width(420.0);
            let (mut ready, button) = (true, match &mut asking {
                Asking::Remove => {
                    ui.heading(tr("Delete this server from the list?", "Xoá máy chủ này khỏi danh sách?"));
                    ui.label(self.draft.as_ref().map(Server::title).unwrap_or_default());
                    tr("Delete", "Xoá")
                }
                Asking::StartOver => {
                    ui.heading(tr("Start a new list?", "Lập danh sách mới?"));
                    ui.add(egui::Label::new(tr("The old file is kept next to the new one with the ending .old.", "File cũ được giữ cạnh file mới, thêm đuôi .old.")).wrap());
                    tr("Start", "Bắt đầu")
                }
                Asking::Password { first, second } => {
                    ui.heading(tr("Master password", "Mật khẩu chính"));
                    for (label, text) in [(tr("New password", "Mật khẩu mới"), first), (tr("Once more", "Gõ lại lần nữa"), second)] {
                        ui.label(label);
                        ui.add(egui::TextEdit::singleline(text).password(true).desired_width(f32::INFINITY));
                    }
                    ui.add(egui::Label::new(RichText::new(tr("It is asked each time the app first needs the accounts. Nobody can recover it for you.", "Mỗi lần mở ứng dụng và cần tới tài khoản sẽ hỏi. Không ai lấy lại giúp bạn được.")).weak()).wrap());
                    tr("Set", "Đặt")
                }
            });
            if let Asking::Password { first, second } = &asking {
                ready = first.chars().count() >= 6 && first == second;
                if !first.is_empty() && !ready {
                    ui.weak(if first.chars().count() < 6 { tr("At least 6 characters.", "Ít nhất 6 ký tự.") } else { tr("The two are not the same.", "Hai lần gõ chưa giống nhau.") });
                }
            }
            ui.add_space(8.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                yes = ui.add_enabled(ready, primary_button(button)).clicked();
                no |= ui.button(tr("Cancel", "Huỷ")).clicked();
            });
        });
        if !yes {
            self.asking = (!no).then_some(asking);
            return;
        }
        match asking {
            Asking::Remove => {
                let Some(id) = self.draft.as_ref().map(|d| d.id.clone()) else { return };
                let gone = id.clone();
                if self.change(accounts, move |servers| servers.retain(|s| s.id != gone)) {
                    forget(&id);
                    self.draft = None;
                }
            }
            Asking::Password { first, .. } => self.set_password(accounts, Some(&first)),
            Asking::StartOver => {
                let path = accounts.folder.join("Servers.json");
                let old = fc_tools::output::unused(path.with_extension("json.old"));
                let result = std::fs::rename(&path, old).map_err(Into::into).and_then(|()| Vault::open(&path));
                match result {
                    Ok(vault) => *lock(&accounts.vault) = Ok(vault),
                    Err(error) => self.fail(&error),
                }
            }
        }
    }
}

fn new_id<'a>(all: impl IntoIterator<Item = &'a Server>) -> String {
    let taken: Vec<&str> = all.into_iter().map(|s| s.id.as_str()).collect();
    let start = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_micros() as u64);
    (start..).map(|n| format!("{n:x}")).find(|id| !taken.contains(&id.as_str())).unwrap_or_default()
}

fn form(ui: &mut egui::Ui, server: &mut Server, wants: Wants, visible: &mut bool, ports: &mut Vec<(String, String)>, all: &[Server]) {
    row(ui, tr("Name", "Tên"), |ui| {
        let hint = server.address();
        ui.add(egui::TextEdit::singleline(&mut server.name).desired_width(f32::INFINITY).hint_text(hint));
    });
    row(ui, tr("Group", "Nhóm"), |ui| drop(line(ui, &mut server.group)));
    row(ui, tr("Connection", "Kiểu kết nối"), |ui| {
        egui::ComboBox::from_id_salt("protocol").width(300.0).selected_text(protocol_name(server.protocol)).show_ui(ui, |ui| {
            for protocol in Protocol::ALL.into_iter().filter(|p| wants.fits(*p)) {
                ui.selectable_value(&mut server.protocol, protocol, protocol_name(protocol));
            }
        });
    });
    if server.protocol == Protocol::Serial {
        serial(ui, server, ports);
    } else {
        row(ui, tr("Server address", "Địa chỉ máy chủ"), |ui| {
            let wide = ui.available_width() - 130.0;
            ui.add(egui::TextEdit::singleline(&mut server.host).desired_width(wide).hint_text("example.com"));
            ui.label(tr("Port", "Cổng"));
            number(ui, &mut server.port, &server.protocol.port().to_string());
        });
    }
    if server.protocol.is_open() {
        ui.colored_label(egui::Color32::from_rgb(0xd9, 0x8a, 0x2b), tr("Everything, the password too, crosses the network unencrypted.", "Mọi thứ, cả mật khẩu, đi qua mạng mà không mã hoá."));
    }
    if server.protocol.has_files() {
        row(ui, tr("User name", "Tên đăng nhập"), |ui| {
            let hint = if server.protocol == Protocol::Ssh { "" } else { "anonymous" };
            ui.add(egui::TextEdit::singleline(&mut server.user).desired_width(f32::INFINITY).hint_text(hint));
        });
        row(ui, tr("Password", "Mật khẩu"), |ui| {
            let wide = ui.available_width() - 90.0;
            let hint = tr("empty: ask when connecting", "trống: hỏi lúc nối");
            ui.add(egui::TextEdit::singleline(&mut server.password).password(!*visible).desired_width(wide).hint_text(hint));
            ui.checkbox(visible, tr("Show", "Hiện"));
        });
        if wants == Wants::Files {
            row(ui, tr("Start folder", "Thư mục mở đầu"), |ui| {
                ui.add(egui::TextEdit::singleline(&mut server.folder).desired_width(f32::INFINITY).hint_text("/"));
            });
        }
    }
    if server.protocol == Protocol::Ssh {
        secure_shell(ui, server, wants, *visible, all);
    }
    row(ui, tr("Note", "Ghi chú"), |ui| {
        ui.add(egui::TextEdit::multiline(&mut server.note).desired_rows(2).desired_width(f32::INFINITY));
    });
}

fn secure_shell(ui: &mut egui::Ui, server: &mut Server, wants: Wants, visible: bool, all: &[Server]) {
    row(ui, tr("Key file", "File khoá"), |ui| {
        let name = server.key.as_ref().map_or_else(|| tr("none", "không có").to_owned(), |k| k.display().to_string());
        if ui.button(tr("Choose...", "Chọn...")).on_hover_text("OpenSSH, PEM, PuTTY .ppk").clicked() {
            if let Some(path) = rfd::FileDialog::new().pick_file() {
                server.key = Some(path);
            }
        }
        if server.key.is_some() && ui.button("×").clicked() {
            server.key = None;
        }
        ui.add(egui::Label::new(RichText::new(name).weak()).truncate());
    });
    if server.key.is_some() {
        row(ui, tr("Passphrase of the key", "Cụm mật khẩu của khoá"), |ui| {
            ui.add(egui::TextEdit::singleline(&mut server.passphrase).password(!visible).desired_width(f32::INFINITY).hint_text(tr("empty: ask when connecting", "trống: hỏi lúc nối")));
        });
    }
    ui.checkbox(&mut server.agent, tr("Also use the keys in Pageant or ssh-agent", "Dùng cả khoá đang có trong Pageant hay ssh-agent"));
    egui::CollapsingHeader::new(tr("More SSH settings", "Cài đặt SSH khác")).id_salt("more-ssh").show(ui, |ui| {
        row(ui, tr("Go through", "Đi qua máy"), |ui| {
            let hops: Vec<&Server> = all.iter().filter(|s| s.protocol == Protocol::Ssh && s.id != server.id).collect();
            let current = server.through.as_ref().and_then(|id| hops.iter().find(|s| s.id == *id)).map_or_else(|| tr("connect directly", "nối thẳng").to_owned(), |s| s.title());
            egui::ComboBox::from_id_salt("through").width(260.0).selected_text(current).show_ui(ui, |ui| {
                ui.selectable_value(&mut server.through, None, tr("connect directly", "nối thẳng"));
                for hop in hops {
                    ui.selectable_value(&mut server.through, Some(hop.id.clone()), hop.title());
                }
            });
        });
        row(ui, tr("Keep the connection alive", "Giữ kết nối"), |ui| {
            ui.add(egui::DragValue::new(&mut server.keep_alive).range(0..=3600).suffix(" s"));
            ui.weak(tr("0: never ask the server", "0: không hỏi thăm máy chủ"));
        });
        ui.checkbox(&mut server.compress, tr("Compress (for slow networks)", "Nén dữ liệu (cho mạng chậm)"));
        ui.checkbox(&mut server.old, tr("Old device: allow weak encryption", "Thiết bị đời cũ: cho phép mã hoá yếu"));
        if wants == Wants::Files {
            return;
        }
        row(ui, tr("Run this command", "Chạy lệnh này"), |ui| {
            ui.add(egui::TextEdit::singleline(&mut server.command).desired_width(f32::INFINITY).hint_text(tr("empty: open the shell", "trống: mở shell")));
        });
        ui.label(tr("Ports of this computer that lead through the server", "Các cổng của máy này dẫn qua máy chủ"));
        let mut removed = None;
        for (index, forward) in server.forwards.iter_mut().enumerate() {
            ui.horizontal(|ui| {
                ui.label("localhost:");
                number(ui, &mut forward.port, "8080");
                ui.label("→");
                ui.add(egui::TextEdit::singleline(&mut forward.host).desired_width(170.0).hint_text(tr("empty: SOCKS5 proxy", "trống: proxy SOCKS5")));
                if !forward.host.is_empty() {
                    ui.label(":");
                    number(ui, &mut forward.to, "80");
                }
                if ui.button("×").clicked() {
                    removed = Some(index);
                }
            });
        }
        if let Some(index) = removed {
            server.forwards.remove(index);
        }
        if ui.button(format!("+ {}", tr("Add a port", "Thêm cổng"))).clicked() {
            server.forwards.push(Forward::default());
        }
    });
}

fn serial(ui: &mut egui::Ui, server: &mut Server, ports: &mut Vec<(String, String)>) {
    row(ui, tr("Port", "Cổng"), |ui| {
        ui.add(egui::TextEdit::singleline(&mut server.host).desired_width(110.0).hint_text("COM3"));
        ui.menu_button(tr("Find", "Tìm"), |ui| {
            if ports.is_empty() {
                *ports = shell::serial_ports();
            }
            if ports.is_empty() {
                ui.weak(tr("No serial port found.", "Không thấy cổng nối tiếp nào."));
            }
            for (name, about) in ports.iter() {
                if ui.button(format!("{name}  {about}")).clicked() {
                    server.host = name.clone();
                    ui.close_menu();
                }
            }
            if ui.button(tr("Look again", "Tìm lại")).clicked() {
                ports.clear();
            }
        });
    });
    let serial = &mut server.serial;
    row(ui, tr("Speed", "Tốc độ"), |ui| {
        egui::ComboBox::from_id_salt("speed").selected_text(serial.speed.to_string()).show_ui(ui, |ui| {
            for speed in [1200, 2400, 4800, 9600, 19200, 38400, 57600, 115_200, 230_400, 460_800, 921_600] {
                ui.selectable_value(&mut serial.speed, speed, speed.to_string());
            }
        });
        ui.add(egui::DragValue::new(&mut serial.speed).range(50..=4_000_000));
    });
    row(ui, tr("Data, parity, stop", "Dữ liệu, chẵn lẻ, dừng"), |ui| {
        for bits in [7, 8] {
            ui.selectable_value(&mut serial.bits, bits, bits.to_string());
        }
        ui.separator();
        for parity in ['N', 'E', 'O'] {
            ui.selectable_value(&mut serial.parity, parity, parity.to_string());
        }
        ui.separator();
        for stops in [1, 2] {
            ui.selectable_value(&mut serial.stops, stops, stops.to_string());
        }
    });
    row(ui, tr("Flow control", "Điều khiển luồng"), |ui| {
        for (flow, name) in [('N', tr("none", "không có")), ('X', "XON/XOFF"), ('R', "RTS/CTS")] {
            ui.selectable_value(&mut serial.flow, flow, name);
        }
    });
}
