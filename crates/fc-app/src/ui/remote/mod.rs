//! Tài khoản máy chủ dùng chung cho trình quản lý file và cửa sổ dòng lệnh, và những câu hỏi lúc đang nối.

pub mod accounts;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard};

use anyhow::{Context, Result, bail};
use eframe::egui::{self, Key, RichText};
use fc_capture::tr;
use fc_remote::{Answer, Around, Asker, Lease, Question, Secret, Server, Vault};

use super::{FAILURE, primary_button};

#[derive(Clone, PartialEq)]
enum Need {
    Question(Question),
    /// Mật khẩu chính của kho tài khoản.
    Unlock { again: bool },
}

struct Waiting {
    need: Need,
    answer: Sender<Answer>,
    texts: Vec<String>,
    keep: bool,
    visible: bool,
}

/// Những điều đã trả lời trong lần chạy này, để không hỏi lại ở mỗi đường nối mới.
#[derive(Default)]
struct Told {
    /// Theo nơi nhận (giao thức, máy, cổng, tên đăng nhập) hoặc theo file khoá.
    secrets: HashMap<String, String>,
    trusted: Vec<Question>,
}

pub struct Accounts {
    folder: PathBuf,
    vault: Mutex<Result<Vault, String>>,
    /// Máy chủ nối nhanh, không lưu lại.
    visitors: Mutex<Vec<Server>>,
    /// `None`: cửa sổ đã đóng, không còn ai trả lời.
    waiting: Mutex<Option<Vec<Waiting>>>,
    told: Mutex<Told>,
    context: egui::Context,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

fn stopped() -> anyhow::Error {
    anyhow::anyhow!("{}", tr("Signing in was canceled.", "Đã thôi đăng nhập."))
}

impl Asker for Accounts {
    fn ask(&self, question: Question) -> Answer {
        let secret = match &question {
            Question::Password { place, again, .. } => Some((place.clone(), *again)),
            Question::Passphrase { file, again } => Some((file.display().to_string(), *again)),
            _ => None,
        };
        if let Some((name, again)) = &secret {
            let mut told = lock(&self.told);
            if *again {
                told.secrets.remove(name);
            } else if let Some(text) = told.secrets.get(name) {
                return Answer::Text(vec![text.clone()], false);
            }
        } else if lock(&self.told).trusted.contains(&question) {
            return Answer::Once;
        }
        let answer = self.put(Need::Question(question.clone()));
        match (&answer, secret) {
            (Answer::Text(texts, _), Some((name, _))) => {
                if let Some(text) = texts.first() {
                    lock(&self.told).secrets.insert(name, text.clone());
                }
            }
            (Answer::Once, _) => lock(&self.told).trusted.push(question),
            _ => {}
        }
        answer
    }

    fn learned(&self, server: &str, secret: Secret) {
        let change = |server: &mut Server| match &secret {
            Secret::Password(text) => server.password = text.clone(),
            Secret::Passphrase(text) => server.passphrase = text.clone(),
        };
        if let Some(visitor) = lock(&self.visitors).iter_mut().find(|s| s.id == server) {
            change(visitor);
            return;
        }
        if let Ok(vault) = &mut *lock(&self.vault) {
            let _ = vault.change(|servers| servers.iter_mut().filter(|s| s.id == server).for_each(change));
        }
    }
}

impl Accounts {
    pub fn open(context: &egui::Context) -> Arc<Accounts> {
        let folder = fc_model::settings::user_settings_path().and_then(|p| p.parent().map(Into::into)).unwrap_or_else(std::env::temp_dir);
        let vault = Vault::open(&folder.join("Servers.json")).map_err(|e| format!("{e:#}"));
        let accounts = Accounts { folder, vault: Mutex::new(vault), visitors: Mutex::default(), waiting: Mutex::new(Some(Vec::new())), told: Mutex::default(), context: context.clone() };
        Arc::new(accounts)
    }

    fn put(&self, need: Need) -> Answer {
        let (answer, answers) = channel();
        let count = match &need {
            Need::Question(Question::Prompts { prompts, .. }) => prompts.len(),
            _ => 1,
        };
        {
            let mut waiting = lock(&self.waiting);
            let Some(waiting) = waiting.as_mut() else { return Answer::No };
            waiting.push(Waiting { need, answer, texts: vec![String::new(); count], keep: false, visible: false });
        }
        self.context.request_repaint();
        answers.recv().unwrap_or(Answer::No)
    }

    /// Mọi câu hỏi đang treo và sắp tới đều thành "không", để các luồng nền kết thúc được.
    pub fn close(&self) {
        *lock(&self.waiting) = None;
    }

    pub fn is_asking(&self) -> bool {
        lock(&self.waiting).as_ref().is_some_and(|w| !w.is_empty())
    }

    /// Chờ tới khi kho mở được. Gọi từ luồng nền.
    pub fn unlock(&self) -> Result<()> {
        let mut again = false;
        loop {
            match &*lock(&self.vault) {
                Err(error) => bail!("{error}"),
                Ok(vault) if !vault.is_locked() => return Ok(()),
                Ok(_) => {}
            }
            match self.put(Need::Unlock { again }) {
                Answer::Text(texts, _) => {
                    if let Ok(vault) = &mut *lock(&self.vault) {
                        again = vault.unlock(texts.first().map_or("", String::as_str)).is_err();
                    }
                }
                _ => return Err(stopped()),
            }
        }
    }

    /// Mọi tài khoản đã lưu; trống khi kho còn khoá.
    pub fn saved(&self) -> Vec<Server> {
        lock(&self.vault).as_ref().map_or_else(|_| Vec::new(), |v| v.servers().to_vec())
    }

    pub fn title(&self, id: &str) -> String {
        self.known(id).map_or_else(|| "?".into(), |s| s.title())
    }

    /// Tìm mà không hỏi gì.
    pub fn known(&self, id: &str) -> Option<Server> {
        let visitor = lock(&self.visitors).iter().find(|s| s.id == id).cloned();
        visitor.or_else(|| lock(&self.vault).as_ref().ok()?.find(id).cloned())
    }

    /// Gọi từ luồng nền: có thể phải hỏi mật khẩu chính.
    pub fn server(&self, id: &str) -> Result<Server> {
        if let Some(server) = self.known(id) {
            return Ok(server);
        }
        self.unlock()?;
        self.known(id).with_context(|| tr("This server is no longer in the list.", "Máy chủ này không còn trong danh sách."))
    }

    /// Nối nhanh tới địa chỉ gõ tay; trả về mã dùng trong lần chạy này.
    pub fn visit(&self, mut server: Server) -> String {
        let mut visitors = lock(&self.visitors);
        server.id = format!("visit-{}", visitors.len());
        let id = server.id.clone();
        visitors.push(server);
        id
    }

    /// Cách gọi tên máy chủ này cho một cửa sổ khác. Mật khẩu không bao giờ đi theo đường này.
    pub fn link(&self, id: &str) -> String {
        let Some(server) = self.known(id).filter(|_| id.starts_with("visit-")) else { return format!("server:{id}") };
        let scheme = match server.protocol {
            fc_remote::Protocol::Ssh => "ssh",
            fc_remote::Protocol::Ftp => "ftp",
            fc_remote::Protocol::Ftps => "ftpes",
            fc_remote::Protocol::FtpsImplicit => "ftps",
            fc_remote::Protocol::Telnet => "telnet",
            _ => "raw",
        };
        let user = if server.user.is_empty() { String::new() } else { format!("{}@", server.user) };
        let host = if server.host.contains(':') { format!("[{}]", server.host) } else { server.host.clone() };
        format!("{scheme}://{user}{host}:{}", server.port())
    }

    /// Hiểu điều `link` viết ra, hoặc địa chỉ người dùng gõ.
    pub fn from_link(&self, text: &str) -> Option<String> {
        match text.strip_prefix("server:") {
            Some(id) => Some(id.to_owned()),
            None => Some(self.visit(Server::parse(text)?)),
        }
    }

    pub fn around(self: &Arc<Self>) -> Around {
        let servers = self.saved().into_iter().chain(lock(&self.visitors).iter().cloned()).collect();
        Around { folder: self.folder.clone(), asker: self.clone(), servers }
    }

    /// Một đường nối để xem và chép file. Gọi từ luồng nền.
    pub fn lease(self: &Arc<Self>, id: &str) -> Result<Lease> {
        let server = self.server(id)?;
        fc_remote::connect(&server, &self.around())
    }

    /// Hiện câu hỏi đang chờ; `false` là không có câu nào.
    pub fn show(&self, context: &egui::Context) -> bool {
        let mut all = lock(&self.waiting);
        let Some(waiting) = all.as_mut().and_then(|w| w.first_mut()) else { return false };
        let mut answer = None;
        egui::Modal::new(egui::Id::new("remote-question")).show(context, |ui| {
            ui.set_width(540.0);
            answer = question(ui, waiting);
        });
        if let (Some(answer), Some(all)) = (answer, all.as_mut()) {
            let need = all[0].need.clone();
            // Hai đường nối cùng hỏi một điều thì một lời đáp là đủ.
            all.retain(|w| {
                if w.need == need {
                    let _ = w.answer.send(answer.clone());
                }
                w.need != need
            });
        }
        true
    }
}

fn paragraph(ui: &mut egui::Ui, text: &str) {
    ui.add(egui::Label::new(text).wrap());
    ui.add_space(6.0);
}

fn fact(ui: &mut egui::Ui, name: &str, value: &str) {
    ui.weak(name);
    ui.add(egui::Label::new(RichText::new(value).monospace()).wrap());
    ui.add_space(4.0);
}

fn question(ui: &mut egui::Ui, waiting: &mut Waiting) -> Option<Answer> {
    let Waiting { need, texts, keep, visible, .. } = waiting;
    let mut answer = ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape)).then_some(Answer::No);
    let (title, prompts): (String, Vec<(String, bool)>) = match &*need {
        Need::Question(Question::NewHost { host, kind, fingerprint }) => {
            ui.heading(tr("First time connecting to this server", "Lần đầu nối tới máy chủ này"));
            ui.add_space(6.0);
            fact(ui, tr("Server", "Máy chủ"), host);
            fact(ui, &format!("{} ({kind})", tr("Its key fingerprint", "Dấu vân tay khoá của nó")), fingerprint);
            paragraph(ui, tr("If the server's owner gave you a fingerprint, check that it is the same. From next time the app compares it by itself.", "Nếu chủ máy chủ có cho bạn dấu vân tay, hãy so xem có giống không. Từ lần sau ứng dụng tự so."));
            return trust(ui, false).or(answer);
        }
        Need::Question(Question::Certificate { host, fingerprint, changed: true, .. }) => {
            ui.heading(RichText::new(tr("Warning: the server's certificate has changed", "Cảnh báo: chứng chỉ của máy chủ đã thay đổi")).color(FAILURE));
            ui.add_space(6.0);
            fact(ui, tr("Server", "Máy chủ"), host);
            fact(ui, "SHA-256", fingerprint);
            paragraph(ui, tr("Either the server was installed again, or someone is standing between you and it to read your password. Ask its owner before going on.", "Hoặc máy chủ vừa được cài lại, hoặc có người đứng giữa để đọc mật khẩu của bạn. Hãy hỏi chủ máy chủ trước khi tiếp tục."));
            return trust(ui, true).or(answer);
        }
        Need::Question(Question::Certificate { host, fingerprint, reason, .. }) => {
            ui.heading(tr("This server's certificate is not trusted", "Chứng chỉ của máy chủ này không được tin cậy"));
            ui.add_space(6.0);
            fact(ui, tr("Server", "Máy chủ"), host);
            fact(ui, tr("Reason", "Lý do"), reason);
            fact(ui, "SHA-256", fingerprint);
            paragraph(ui, tr("Many small servers make their own certificate. Continue only if you know this server.", "Nhiều máy chủ nhỏ tự làm chứng chỉ. Chỉ tiếp tục nếu bạn biết máy chủ này."));
            return trust(ui, false).or(answer);
        }
        Need::Question(Question::ChangedHost { host, kind, fingerprint }) => {
            ui.heading(RichText::new(tr("Warning: the server's key has changed", "Cảnh báo: khoá của máy chủ đã thay đổi")).color(FAILURE));
            ui.add_space(6.0);
            fact(ui, tr("Server", "Máy chủ"), host);
            fact(ui, &format!("{} ({kind})", tr("The new key fingerprint", "Dấu vân tay khoá mới")), fingerprint);
            paragraph(ui, tr("Either the server was installed again, or someone is standing between you and it to read your password. Ask its owner before going on.", "Hoặc máy chủ vừa được cài lại, hoặc có người đứng giữa để đọc mật khẩu của bạn. Hãy hỏi chủ máy chủ trước khi tiếp tục."));
            return trust(ui, true).or(answer);
        }
        Need::Question(Question::Password { who, again, .. }) => {
            if *again {
                ui.colored_label(FAILURE, tr("That password was not accepted.", "Mật khẩu đó không đúng."));
            }
            (who.clone(), vec![(tr("Password", "Mật khẩu").into(), false)])
        }
        Need::Question(Question::Passphrase { file, again }) => {
            if *again {
                ui.colored_label(FAILURE, tr("That passphrase does not open the key.", "Cụm mật khẩu đó không mở được khoá."));
            }
            (super::file_name(file), vec![(tr("Passphrase of the key", "Cụm mật khẩu của khoá").into(), false)])
        }
        Need::Question(Question::Prompts { title, text, prompts }) => {
            if !text.trim().is_empty() {
                paragraph(ui, text.trim());
            }
            (title.clone(), prompts.clone())
        }
        Need::Unlock { again } => {
            if *again {
                ui.colored_label(FAILURE, tr("That is not the master password.", "Không đúng mật khẩu chính."));
            }
            (tr("The saved accounts are locked", "Kho tài khoản đang khoá").into(), vec![(tr("Master password", "Mật khẩu chính").into(), false)])
        }
    };
    ui.heading(title);
    ui.add_space(6.0);
    let mut enter = false;
    for (index, ((prompt, shown), text)) in prompts.iter().zip(texts.iter_mut()).enumerate() {
        ui.label(prompt.trim());
        let edit = ui.add(egui::TextEdit::singleline(text).password(!*shown && !*visible).desired_width(f32::INFINITY));
        if index == 0 && ui.memory(|m| m.focused().is_none()) && !edit.lost_focus() {
            edit.request_focus();
        }
        enter |= edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
    }
    if prompts.iter().any(|(_, shown)| !shown) {
        ui.checkbox(visible, tr("Show what I type", "Hiện chữ đang gõ"));
    }
    let can_keep = matches!(need, Need::Question(Question::Password { .. } | Question::Passphrase { .. }));
    if can_keep {
        ui.checkbox(keep, tr("Remember it (stored encrypted)", "Nhớ lại (lưu có mã hoá)"));
    }
    ui.add_space(10.0);
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        if ui.add(primary_button("OK")).clicked() || enter {
            answer = Some(Answer::Text(std::mem::take(texts), *keep));
        }
        if ui.button(tr("Cancel", "Huỷ")).clicked() {
            answer = Some(Answer::No);
        }
    });
    answer
}

fn trust(ui: &mut egui::Ui, changed: bool) -> Option<Answer> {
    let mut answer = None;
    ui.add_space(6.0);
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        if changed {
            // Nút nổi bật là nút an toàn.
            if ui.add(primary_button(tr("Do not connect", "Không nối"))).clicked() {
                answer = Some(Answer::No);
            }
            if ui.button(tr("I know why, trust the new key", "Tôi biết lý do, tin khoá mới")).clicked() {
                answer = Some(Answer::Always);
            }
            return;
        }
        if ui.add(primary_button(tr("Trust and remember", "Tin và nhớ"))).clicked() {
            answer = Some(Answer::Always);
        }
        if ui.button(tr("Only this time", "Chỉ lần này")).clicked() {
            answer = Some(Answer::Once);
        }
        if ui.button(tr("Cancel", "Huỷ")).clicked() {
            answer = Some(Answer::No);
        }
    });
    answer
}
