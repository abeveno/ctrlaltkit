//! Cửa sổ VPN: Surfshark và các cấu hình OpenVPN, WireGuard tự thêm.
//!
//! Đóng cửa sổ này thì VPN vẫn nối; biểu tượng ở khay cho biết trạng thái và cho ngắt.

mod talk;

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::thread::JoinHandle;
use std::time::{Duration, SystemTime};

use anyhow::{Context, Result};
use eframe::egui::{self, Align, Layout, RichText, Sense, TextEdit, vec2};
use fc_model::lang::{self, Language, tr};
use fc_tools::components;
use fc_tools::output::readable_size;
use fc_vpn::plan::{Answer, Engine, Phase, Plan, Question, Request, Status};
use fc_vpn::profiles::{self, Kind, Profile, Store};
use fc_vpn::surfshark::{self, Place, Protocol};

use super::components::Download;
use super::tools::{finished, work};
use super::{ACCENT, FAILURE, SUCCESS, fonts, primary_button};
use talk::{Seen, Talk};

const ROW: f32 = 30.0;
/// Bộ cấu hình OpenVPN của Surfshark được tải lại sau chừng này ngày.
const STALE: Duration = Duration::from_secs(14 * 24 * 3600);
const SURFSHARK: &str = "surfshark:";

pub fn run(files: Vec<PathBuf>) -> ExitCode {
    super::open_window("VPN - Ctrl-Alt-Kit", [940.0, 720.0], move |context| Box::new(Window::new(context, files)))
}

#[derive(Clone, Copy, PartialEq)]
enum Page {
    Surfshark,
    Profiles,
    Log,
}

#[derive(Clone, PartialEq)]
enum Target {
    Profile(String),
    Place(Box<Place>),
}

impl Target {
    fn id(&self) -> String {
        match self {
            Target::Profile(id) => id.clone(),
            Target::Place(place) => format!("{SURFSHARK}{}", place.connection_name),
        }
    }
}

/// Câu trả lời đang gõ cho điều máy chủ hỏi.
#[derive(Default)]
struct Reply {
    question: Option<Question>,
    user: String,
    secret: String,
}

struct Window {
    store: Store,
    /// Không đọc được file cũ thì không ghi đè lên nó.
    broken: bool,
    page: Page,
    talk: Talk,
    places: Vec<Place>,
    loading: Option<JoinHandle<Result<Vec<Place>>>>,
    filter: String,
    by_load: bool,
    setup: bool,
    editing: Option<Profile>,
    removing: Option<String>,
    missing: Option<(Download, Target)>,
    reply: Reply,
    removal: Option<JoinHandle<Result<bool>>>,
    note: Option<String>,
    error: Option<String>,
    fonts: fonts::Fonts,
}

fn folder() -> Option<PathBuf> {
    profiles::path().map(|p| p.with_file_name("Vpn"))
}

fn places_file() -> Option<PathBuf> {
    Some(folder()?.join("Surfshark.json"))
}

fn profiles_file() -> Option<PathBuf> {
    Some(folder()?.join("Surfshark.zip"))
}

fn fetch_places() -> Result<Vec<Place>> {
    let places = surfshark::fetch_places()?;
    if let Some(file) = places_file() {
        std::fs::create_dir_all(file.parent().unwrap_or(&file))?;
        std::fs::write(file, serde_json::to_vec(&places)?)?;
    }
    Ok(places)
}

fn is_ready(store: &Store) -> bool {
    let account = &store.surfshark;
    match account.protocol {
        Protocol::WireGuard => account.registered && !account.private_key.is_empty(),
        _ => !account.user.is_empty() && !account.password.is_empty(),
    }
}

/// Nước của người dùng, đoán theo ngôn ngữ giao diện.
fn home_country() -> &'static str {
    match lang::current() {
        Language::Vietnamese => "VN",
        Language::Indonesian => "ID",
        Language::Portuguese => "BR",
        Language::Japanese => "JP",
        Language::Korean => "KR",
        Language::SimplifiedChinese => "HK",
        Language::TraditionalChinese => "TW",
        Language::English => "US",
    }
}

fn surfshark_plan(place: &Place, store: &Store) -> Result<Plan> {
    let account = &store.surfshark;
    let engine = match account.protocol {
        Protocol::WireGuard => Engine::WireGuard { text: surfshark::wireguard(place, &account.private_key).text(true) },
        protocol => {
            let file = profiles_file().context("settings folder")?;
            let fresh = file.metadata().and_then(|m| m.modified()).is_ok_and(|t| SystemTime::now().duration_since(t).is_ok_and(|age| age < STALE));
            if !fresh {
                // Tải không được mà còn bản cũ thì dùng tạm bản cũ.
                let result = surfshark::fetch_profiles(&file);
                if !file.exists() {
                    result?;
                }
            }
            let found = surfshark::openvpn(&file, place, protocol == Protocol::OpenVpnTcp)?;
            Engine::OpenVpn { text: found.text(), user: account.user.clone(), password: account.password.clone(), key_password: String::new() }
        }
    };
    Ok(Plan { id: format!("{SURFSHARK}{}", place.connection_name), name: format!("Surfshark: {}", place.title()), engine, protect: store.protect, local: store.local })
}

impl Window {
    fn new(context: &egui::Context, files: Vec<PathBuf>) -> Window {
        let loaded = profiles::path().map(|p| Store::load(&p)).unwrap_or_else(|| Ok(Store::default()));
        let (store, error) = match loaded {
            Ok(store) => (store, None),
            Err(error) => (Store::default(), Some(format!("{error:#}"))),
        };
        let places: Vec<Place> = places_file().and_then(|f| std::fs::read(f).ok()).and_then(|d| surfshark::parse(&d).ok()).unwrap_or_default();
        let mut window = Window {
            page: if store.profiles.is_empty() && files.is_empty() { Page::Surfshark } else { Page::Profiles },
            store,
            broken: error.is_some(),
            talk: Talk::new(context),
            places,
            loading: None,
            filter: String::new(),
            by_load: false,
            setup: false,
            editing: None,
            removing: None,
            missing: None,
            reply: Reply::default(),
            removal: None,
            note: None,
            error,
            fonts: fonts::Fonts::install(context),
        };
        window.import(&files);
        // Danh sách cũ hơn nửa ngày thì số liệu đông hay vắng không còn đúng.
        let old = places_file().and_then(|f| f.metadata().ok()?.modified().ok()).is_none_or(|t| SystemTime::now().duration_since(t).is_ok_and(|a| a > Duration::from_secs(12 * 3600)));
        if is_ready(&window.store) && old {
            window.reload(context);
        }
        window
    }

    fn reload(&mut self, context: &egui::Context) {
        if self.loading.is_none() {
            self.loading = Some(work(context, fetch_places));
        }
    }

    fn save(&mut self) {
        if self.broken {
            return;
        }
        let Some(path) = profiles::path() else { return };
        if let Err(error) = self.store.save(&path) {
            self.error = Some(format!("{error:#}"));
        }
    }

    fn import(&mut self, files: &[PathBuf]) {
        let (mut added, mut dropped) = (0, Vec::new());
        for file in files {
            match profiles::import(file) {
                Ok((profile, lines)) => {
                    // Cùng nội dung thì không thêm lần nữa.
                    if let Some(old) = self.store.profiles.iter().find(|p| p.text == profile.text) {
                        self.note = Some(format!("{} {}", tr("You already have this profile:", "Đã có cấu hình này:"), old.name));
                        continue;
                    }
                    self.store.profiles.push(profile);
                    dropped.extend(lines);
                    added += 1;
                }
                Err(error) => self.error = Some(format!("{}: {error:#}", super::file_name(file))),
            }
        }
        if added > 0 {
            self.page = Page::Profiles;
            dropped.sort();
            dropped.dedup();
            self.note = Some(if dropped.is_empty() {
                format!("{} {added}", tr("Profiles added:", "Đã thêm cấu hình:"))
            } else {
                format!("{} {added}. {} {}", tr("Profiles added:", "Đã thêm cấu hình:"), tr("Left out, because a profile should not run programs or change other things:", "Đã bỏ những dòng chạy chương trình hoặc đổi thứ khác trong máy:"), dropped.join(", "))
            });
            self.save();
        }
    }

    fn connect(&mut self, context: &egui::Context, target: Target) {
        (self.error, self.note) = (None, None);
        self.talk.forget_error();
        let needs_openvpn = match &target {
            Target::Profile(id) => self.store.profiles.iter().any(|p| p.id == *id && p.kind == Kind::OpenVpn),
            Target::Place(_) => self.store.surfshark.protocol != Protocol::WireGuard,
        };
        if matches!(target, Target::Place(_)) && !is_ready(&self.store) {
            (self.page, self.setup) = (Page::Surfshark, true);
            self.note = Some(tr("Set up your Surfshark account first.", "Hãy nhập tài khoản Surfshark trước.").to_owned());
            return;
        }
        let needed = components::find(if needs_openvpn { "openvpn" } else { "wireguard" }).filter(|c| components::state(c) != components::State::Ready);
        if let Some(component) = needed {
            self.missing = Some((Download::new(vec![component]), target));
            context.request_repaint();
            return;
        }
        let id = target.id();
        let store = self.store.clone();
        match target {
            Target::Profile(id) => {
                let Some(profile) = self.store.profiles.iter().find(|p| p.id == id).cloned() else { return };
                self.talk.connect(&id, move || profile.plan(&store));
            }
            Target::Place(place) => {
                self.store.surfshark.last.clone_from(&place.connection_name);
                self.save();
                self.talk.connect(&id, move || surfshark_plan(&place, &store));
            }
        }
    }

    /// Nơi dùng lần trước, không thì chỗ vắng nhất ở nước mình, không nữa thì chỗ vắng nhất.
    fn quick_place(&self) -> Option<&Place> {
        let last = self.places.iter().find(|p| p.connection_name == self.store.surfshark.last);
        let home = || self.places.iter().filter(|p| p.country_code == home_country()).min_by_key(|p| p.load);
        last.or_else(home).or_else(|| self.places.iter().min_by_key(|p| p.load))
    }

    fn card(&mut self, ui: &mut egui::Ui, seen: &Seen) {
        let status = &seen.status;
        let busy = seen.preparing.is_some() || status.is_busy();
        egui::Frame::group(ui.style()).inner_margin(14.0).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let (color, title) = match &status.phase {
                    _ if seen.preparing.is_some() => (ACCENT, tr("Getting ready...", "Đang chuẩn bị...").to_owned()),
                    Phase::On => (SUCCESS, tr("Connected", "Đã nối").to_owned()),
                    Phase::Connecting(what) if what.is_empty() => (ACCENT, tr("Connecting...", "Đang nối...").to_owned()),
                    Phase::Connecting(what) => (ACCENT, what.clone()),
                    Phase::Asking(_) => (ACCENT, tr("The server is asking you something", "Máy chủ đang hỏi bạn").to_owned()),
                    Phase::Failed(_) if status.protected => (FAILURE, tr("The VPN stopped. The internet is blocked.", "VPN bị đứt. Đang chặn Internet.").to_owned()),
                    Phase::Failed(_) => (FAILURE, tr("Could not connect", "Không nối được").to_owned()),
                    Phase::Off => (ui.visuals().weak_text_color(), tr("Not connected", "Chưa nối").to_owned()),
                };
                let (dot, _) = ui.allocate_exact_size(vec2(18.0, 24.0), Sense::hover());
                ui.painter().circle_filled(dot.center(), 6.0, color);
                ui.label(RichText::new(title).size(19.0).strong());
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if busy {
                        let word = if status.phase == Phase::On { tr("Disconnect", "Ngắt") } else { tr("Cancel", "Huỷ") };
                        if ui.add_enabled(seen.preparing.is_none(), egui::Button::new(word)).clicked() {
                            self.talk.say(Request::Disconnect);
                        }
                    } else if status.protected {
                        if ui.add(primary_button(tr("Unblock the internet", "Bỏ chặn Internet"))).clicked() {
                            self.talk.say(Request::Disconnect);
                        }
                    } else if let Some(place) = self.quick_place().cloned().filter(|_| is_ready(&self.store)) {
                        if ui.add(primary_button(tr("Connect", "Nối"))).on_hover_text(place.title()).clicked() {
                            self.connect(ui.ctx(), Target::Place(Box::new(place.clone())));
                        }
                        ui.weak(place.title());
                    }
                });
            });
            if !status.name.is_empty() && busy {
                ui.horizontal_wrapped(|ui| {
                    ui.strong(&status.name);
                    if status.phase == Phase::On {
                        let seconds = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs()).saturating_sub(status.since);
                        ui.label(format!("{}:{:02}:{:02}", seconds / 3600, seconds / 60 % 60, seconds % 60));
                        ui.separator();
                        ui.label(format!("{} {}", tr("Received", "Nhận"), readable_size(status.received)));
                        ui.label(format!("{} {}", tr("Sent", "Gửi"), readable_size(status.sent)));
                        ui.separator();
                        ui.weak(format!("{} {}", tr("Server", "Máy chủ"), status.server));
                        ui.weak(format!("{} {}", tr("Your address in the VPN", "Địa chỉ của bạn trong VPN"), status.address));
                    }
                });
                if status.phase == Phase::On && status.protected {
                    ui.colored_label(SUCCESS, tr("Anything outside the VPN is blocked.", "Mọi thứ đi ngoài VPN đều bị chặn."));
                }
            }
            if let Phase::Failed(error) = &status.phase {
                ui.add(egui::Label::new(RichText::new(error).color(FAILURE)).wrap());
            }
            if let Phase::Asking(question) = &status.phase {
                self.question(ui, question);
            }
        });
    }

    fn question(&mut self, ui: &mut egui::Ui, question: &Question) {
        if self.reply.question.as_ref() != Some(question) {
            self.reply = Reply { question: Some(question.clone()), ..Reply::default() };
        }
        let mut send = None;
        ui.add_space(6.0);
        let (text, again, name) = match question {
            Question::Login { again } => (tr("This server needs your name and password.", "Máy chủ này cần tên và mật khẩu của bạn."), *again, true),
            Question::KeyPassword { again } => (tr("The key in this profile is locked with a password.", "Khoá trong cấu hình này có đặt mật khẩu."), *again, false),
            Question::Code { text, .. } => (text.as_str(), false, false),
        };
        if again {
            ui.colored_label(FAILURE, tr("The server refused it. Try again.", "Máy chủ không nhận. Hãy thử lại."));
        }
        ui.add(egui::Label::new(text).wrap());
        ui.horizontal(|ui| {
            if name {
                ui.add(TextEdit::singleline(&mut self.reply.user).hint_text(tr("Name", "Tên")).desired_width(200.0));
            }
            let shown = matches!(question, Question::Code { shown: true, .. });
            let hint = if matches!(question, Question::Code { .. }) { tr("Code", "Mã") } else { tr("Password", "Mật khẩu") };
            let field = ui.add(TextEdit::singleline(&mut self.reply.secret).password(!shown).hint_text(hint).desired_width(200.0));
            let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if ui.add_enabled(!self.reply.secret.is_empty(), primary_button(tr("Send", "Gửi"))).clicked() || enter && !self.reply.secret.is_empty() {
                let (user, secret) = (std::mem::take(&mut self.reply.user), std::mem::take(&mut self.reply.secret));
                send = Some(match question {
                    Question::Login { .. } => Answer::Login { user, password: secret },
                    Question::KeyPassword { .. } => Answer::KeyPassword(secret),
                    Question::Code { .. } => Answer::Code(secret),
                });
            }
        });
        if let Some(answer) = send {
            self.reply = Reply::default();
            self.talk.say(Request::Answer(answer));
        }
    }

    fn account(&mut self, ui: &mut egui::Ui) {
        let mut changed = false;
        ui.horizontal(|ui| {
            ui.label(tr("Protocol", "Giao thức"));
            for protocol in Protocol::ALL {
                changed |= ui.selectable_value(&mut self.store.surfshark.protocol, protocol, protocol.name()).changed();
            }
        });
        ui.weak(match self.store.surfshark.protocol {
            Protocol::WireGuard => tr("The fastest. Good for almost everyone.", "Nhanh nhất, hợp với hầu hết mọi người."),
            Protocol::OpenVpnUdp => tr("For networks where WireGuard does not get through.", "Dùng khi mạng không cho WireGuard đi qua."),
            Protocol::OpenVpnTcp => tr("The slowest, but gets through most firewalls.", "Chậm nhất nhưng qua được hầu hết tường lửa."),
        });
        ui.add_space(8.0);
        let account = &mut self.store.surfshark;
        ui.label(tr(
            "Surfshark lets other programs connect through its \"Manual setup\" page. You only do this once; your Surfshark password is not needed here.",
            "Surfshark cho chương trình khác nối qua trang \"Manual setup\". Chỉ làm một lần, không cần nhập mật khẩu tài khoản Surfshark vào đây.",
        ));
        ui.add_space(4.0);
        if account.protocol == Protocol::WireGuard {
            if account.private_key.is_empty() {
                match fc_vpn::wireguard::new_key() {
                    Ok(key) => (account.private_key, changed) = (key, true),
                    Err(error) => self.error = Some(format!("{error:#}")),
                }
            }
            let public = fc_vpn::wireguard::public_of(&account.private_key).unwrap_or_default();
            ui.label(format!("1.  {}", tr("Copy this key:", "Chép khoá này:")));
            ui.horizontal(|ui| {
                ui.add_space(20.0);
                let mut shown = public.as_str();
                ui.add(TextEdit::singleline(&mut shown).desired_width(380.0).font(egui::TextStyle::Monospace));
                if ui.button(tr("Copy", "Chép")).clicked() {
                    ui.ctx().copy_text(public.clone());
                    self.note = Some(tr("Copied.", "Đã chép.").to_owned());
                }
            });
            ui.horizontal(|ui| {
                ui.label(format!("2.  {}", tr("Open the page and sign in:", "Mở trang này rồi đăng nhập:")));
                ui.hyperlink_to("my.surfshark.com", surfshark::MANUAL_PAGE);
            });
            ui.label(format!("3.  {}", tr("Choose Desktop or mobile > WireGuard > I have a key pair, and paste the key.", "Chọn Desktop or mobile > WireGuard > I have a key pair rồi dán khoá vào.")));
            ui.horizontal(|ui| {
                ui.label("4.");
                changed |= ui.checkbox(&mut account.registered, tr("I have added the key there", "Tôi đã thêm khoá ở đó")).changed();
            });
        } else {
            ui.horizontal(|ui| {
                ui.label(format!("1.  {}", tr("Open the page and sign in:", "Mở trang này rồi đăng nhập:")));
                ui.hyperlink_to("my.surfshark.com", surfshark::MANUAL_PAGE);
            });
            ui.label(format!("2.  {}", tr("Choose Desktop or mobile > OpenVPN, and copy the name and password shown under Credentials.", "Chọn Desktop or mobile > OpenVPN rồi chép tên và mật khẩu ở mục Credentials.")));
            ui.horizontal(|ui| {
                ui.label("3.");
                changed |= ui.add(TextEdit::singleline(&mut account.user).hint_text(tr("Name", "Tên")).desired_width(240.0)).changed();
                changed |= ui.add(TextEdit::singleline(&mut account.password).password(true).hint_text(tr("Password", "Mật khẩu")).desired_width(240.0)).changed();
            });
        }
        ui.add_space(8.0);
        let ready = is_ready(&self.store);
        ui.horizontal(|ui| {
            if ui.add_enabled(ready, primary_button(tr("Done", "Xong"))).clicked() {
                self.setup = false;
                if self.places.is_empty() {
                    self.reload(ui.ctx());
                }
            }
            ui.weak(tr("Kept on this computer, encrypted by Windows for your account.", "Chỉ lưu trong máy này, được Windows mã hoá theo tài khoản của bạn."));
        });
        if changed {
            if let Protocol::WireGuard = self.store.surfshark.protocol {
            } else {
                let account = &mut self.store.surfshark;
                (account.user, account.password) = (account.user.trim().to_owned(), account.password.trim().to_owned());
            }
            self.save();
        }
    }

    fn surfshark(&mut self, ui: &mut egui::Ui, seen: &Seen) {
        // Ở lại tới khi bấm Xong, kẻo đang gõ dở mật khẩu đã bị đưa đi chỗ khác.
        self.setup |= !is_ready(&self.store);
        if self.setup {
            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| self.account(ui));
            return;
        }
        ui.horizontal(|ui| {
            ui.add(TextEdit::singleline(&mut self.filter).hint_text(tr("Find a country or city", "Tìm nước hoặc thành phố")).desired_width(240.0));
            ui.checkbox(&mut self.by_load, tr("Least busy first", "Vắng khách lên trước"));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button(format!("{}: {}", tr("Account", "Tài khoản"), self.store.surfshark.protocol.name())).clicked() {
                    self.setup = true;
                }
                if self.loading.is_some() {
                    ui.spinner();
                } else if ui.button(tr("Refresh", "Làm mới")).clicked() {
                    self.reload(ui.ctx());
                }
            });
        });
        ui.add_space(4.0);
        if self.places.is_empty() {
            ui.weak(if self.loading.is_some() { tr("Getting the list of servers...", "Đang tải danh sách máy chủ...") } else { tr("Press Refresh to get the list of servers.", "Bấm Làm mới để tải danh sách máy chủ.") });
            return;
        }
        let words = crate::command::fold(&self.filter);
        let favourites = self.store.surfshark.favourites.clone();
        let mut shown: Vec<&Place> = self.places.iter().filter(|p| words.is_empty() || crate::command::fold(&p.title()).contains(&words)).collect();
        shown.sort_by_key(|p| (!favourites.contains(&p.connection_name), if self.by_load { p.load } else { 0 }));
        let (mut wanted, mut starred) = (None, None);
        egui::ScrollArea::vertical().auto_shrink(false).show_rows(ui, ROW, shown.len(), |ui, rows| {
            for place in &shown[rows] {
                let id = format!("{SURFSHARK}{}", place.connection_name);
                ui.allocate_ui_with_layout(vec2(ui.available_width(), ROW), Layout::left_to_right(Align::Center), |ui| {
                    let star = favourites.contains(&place.connection_name);
                    if ui.add(egui::Button::new(RichText::new(if star { "★" } else { "☆" }).color(if star { ACCENT } else { ui.visuals().weak_text_color() })).frame(false)).on_hover_text(tr("Keep at the top", "Ghim lên đầu")).clicked() {
                        starred = Some(place.connection_name.clone());
                    }
                    let current = seen.status.is_busy() && seen.status.id == id;
                    let title = RichText::new(place.title());
                    ui.label(if current { title.strong().color(SUCCESS) } else { title });
                    if place.tags.iter().any(|t| t == "virtual") {
                        ui.weak(tr("virtual", "ảo")).on_hover_text(tr("The address belongs to this country, but the machine is somewhere else.", "Địa chỉ thuộc nước này nhưng máy chủ đặt ở nơi khác."));
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.add_enabled(!current && seen.preparing.is_none(), egui::Button::new(tr("Connect", "Nối"))).clicked() {
                            wanted = Some((*place).clone());
                        }
                        ui.allocate_ui_with_layout(vec2(44.0, ROW), Layout::right_to_left(Align::Center), |ui| ui.weak(format!("{}%", place.load)));
                        load_bar(ui, place.load);
                    });
                });
            }
        });
        if let Some(name) = starred {
            let list = &mut self.store.surfshark.favourites;
            match list.iter().position(|f| *f == name) {
                Some(index) => _ = list.remove(index),
                None => list.push(name),
            }
            self.save();
        }
        if let Some(place) = wanted {
            self.connect(ui.ctx(), Target::Place(Box::new(place)));
        }
    }

    fn my_profiles(&mut self, ui: &mut egui::Ui, seen: &Seen) {
        if let Some(profile) = self.editing.take() {
            self.editing = self.edit(ui, profile);
            return;
        }
        ui.horizontal(|ui| {
            if ui.add(primary_button(tr("Add a profile...", "Thêm cấu hình..."))).clicked() {
                if let Some(files) = rfd::FileDialog::new().add_filter("OpenVPN, WireGuard", &["ovpn", "conf"]).pick_files() {
                    self.import(&files);
                }
            }
            ui.weak(tr(".ovpn files from OpenVPN, .conf files from WireGuard. You can also drop them here.", "File .ovpn của OpenVPN, file .conf của WireGuard. Kéo thả vào đây cũng được."));
        });
        ui.add_space(6.0);
        let (mut wanted, mut edited) = (None, None);
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            for profile in &self.store.profiles {
                ui.horizontal(|ui| {
                    let current = seen.status.is_busy() && seen.status.id == profile.id;
                    ui.vertical(|ui| {
                        let name = RichText::new(&profile.name).strong();
                        ui.label(if current { name.color(SUCCESS) } else { name });
                        let kind = if profile.kind == Kind::OpenVpn { "OpenVPN" } else { "WireGuard" };
                        ui.weak(format!("{kind}  {}", profile.servers().into_iter().take(3).collect::<Vec<_>>().join(", ")));
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.add_enabled(!current && seen.preparing.is_none(), egui::Button::new(tr("Connect", "Nối"))).clicked() {
                            wanted = Some(profile.id.clone());
                        }
                        if ui.button(tr("Edit", "Sửa")).clicked() {
                            edited = Some(profile.clone());
                        }
                    });
                });
                ui.separator();
            }
            if self.store.profiles.is_empty() {
                ui.add_space(20.0);
                ui.weak(tr("No profiles yet.", "Chưa có cấu hình nào."));
            }
        });
        if let Some(profile) = edited {
            self.editing = Some(profile);
            self.removing = None;
        }
        if let Some(id) = wanted {
            self.connect(ui.ctx(), Target::Profile(id));
        }
    }

    fn edit(&mut self, ui: &mut egui::Ui, mut profile: Profile) -> Option<Profile> {
        egui::Grid::new("sửa").num_columns(2).spacing([14.0, 8.0]).show(ui, |ui| {
            ui.label(tr("Name", "Tên"));
            ui.add(TextEdit::singleline(&mut profile.name).desired_width(320.0));
            ui.end_row();
            if profile.kind == Kind::OpenVpn {
                ui.label(tr("Sign in as", "Tên đăng nhập"));
                ui.add(TextEdit::singleline(&mut profile.user).desired_width(320.0));
                ui.end_row();
                ui.label(tr("Password", "Mật khẩu"));
                ui.add(TextEdit::singleline(&mut profile.password).password(true).desired_width(320.0));
                ui.end_row();
                ui.label(tr("Password of the key", "Mật khẩu của khoá"));
                ui.add(TextEdit::singleline(&mut profile.key_password).password(true).desired_width(320.0));
                ui.end_row();
            }
        });
        if profile.kind == Kind::OpenVpn {
            ui.weak(tr("Leave these empty to be asked each time.", "Để trống thì mỗi lần nối sẽ hỏi."));
            ui.add_space(4.0);
            ui.checkbox(&mut profile.old, tr("Old server: allow old, weaker encryption", "Máy chủ cũ: cho phép kiểu mã hoá cũ, yếu hơn"));
        }
        ui.add_space(10.0);
        let (mut keep, mut remove) = (true, false);
        ui.horizontal(|ui| {
            if ui.add_enabled(!profile.name.trim().is_empty(), primary_button(tr("Save", "Lưu"))).clicked() {
                if let Some(old) = self.store.profiles.iter_mut().find(|p| p.id == profile.id) {
                    *old = profile.clone();
                }
                self.save();
                keep = false;
            }
            if ui.button(tr("Cancel", "Huỷ")).clicked() {
                keep = false;
            }
            ui.add_space(30.0);
            if self.removing.as_ref() == Some(&profile.id) {
                ui.label(tr("Remove this profile?", "Xoá cấu hình này?"));
                remove = ui.button(RichText::new(tr("Remove", "Xoá")).color(FAILURE)).clicked();
            } else if ui.button(tr("Remove...", "Xoá...")).clicked() {
                self.removing = Some(profile.id.clone());
            }
        });
        if remove {
            self.store.profiles.retain(|p| p.id != profile.id);
            self.removing = None;
            self.save();
            return None;
        }
        keep.then_some(profile)
    }

    fn log(&mut self, ui: &mut egui::Ui, status: &Status) {
        ui.horizontal(|ui| {
            ui.weak(tr("What OpenVPN says while it connects. Passwords are never shown here.", "Những gì OpenVPN báo lúc nối. Mật khẩu không bao giờ hiện ở đây."));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.add_enabled(!status.log.is_empty(), egui::Button::new(tr("Copy", "Chép"))).clicked() {
                    ui.ctx().copy_text(status.log.join("\r\n"));
                }
            });
        });
        let height = ui.available_height() - if fc_vpn::is_installed() { 40.0 } else { 0.0 };
        egui::ScrollArea::both().auto_shrink(false).max_height(height).stick_to_bottom(true).show(ui, |ui| {
            for line in &status.log {
                ui.add(egui::Label::new(RichText::new(line).monospace().size(12.0)).extend());
            }
        });
        if fc_vpn::is_installed() {
            ui.separator();
            ui.horizontal(|ui| {
                ui.weak(tr("The VPN parts live in Program Files so that other apps cannot change them.", "Phần VPN nằm trong Program Files để ứng dụng khác không sửa được."));
                let idle = !status.is_busy() && self.removal.is_none();
                if ui.add_enabled(idle, egui::Button::new(tr("Remove them", "Gỡ phần đó"))).clicked() {
                    self.removal = Some(work(ui.ctx(), || crate::elevate::run(&["--vpn-remove"])));
                }
            });
        }
    }
}

/// Thanh nhỏ cho biết máy chủ đông tới đâu.
fn load_bar(ui: &mut egui::Ui, load: u32) {
    let (rect, _) = ui.allocate_exact_size(vec2(60.0, 6.0), Sense::hover());
    ui.painter().rect_filled(rect, 3.0, ui.visuals().widgets.inactive.bg_fill);
    let color = if load > 80 { FAILURE } else { SUCCESS };
    ui.painter().rect_filled(egui::Rect::from_min_size(rect.min, vec2(rect.width() * load.min(100) as f32 / 100.0, rect.height())), 3.0, color);
}

impl eframe::App for Window {
    fn update(&mut self, context: &egui::Context, _: &mut eframe::Frame) {
        let seen = self.talk.seen();
        match finished(&mut self.loading) {
            Some(Ok(places)) => self.places = places,
            Some(Err(error)) => self.error = Some(format!("{error:#}")),
            None => {}
        }
        match finished(&mut self.removal) {
            Some(Ok(true)) => self.note = Some(tr("Removed from this computer.", "Đã gỡ khỏi máy.").to_owned()),
            Some(Ok(false)) => self.error = Some(tr("Could not remove everything. Disconnect, then try again.", "Chưa gỡ hết được. Hãy ngắt VPN rồi thử lại.").to_owned()),
            Some(Err(error)) => self.error = Some(format!("{error:#}")),
            None => {}
        }
        if let Some((download, _)) = &mut self.missing {
            if download.poll(context) {
                if let Some((_, target)) = self.missing.take() {
                    self.connect(context, target);
                }
            }
        }
        let dropped: Vec<PathBuf> = context.input(|i| i.raw.dropped_files.iter().filter_map(|f| f.path.clone()).collect());
        if !dropped.is_empty() {
            self.import(&dropped);
        }
        self.fonts.ensure(context, self.store.profiles.iter().map(|p| p.name.clone()).chain([seen.status.name.clone()]));
        if seen.status.phase == Phase::On {
            context.request_repaint_after(Duration::from_secs(1));
        }

        egui::CentralPanel::default().show(context, |ui| {
            self.card(ui, &seen);
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                let mut changed = ui.checkbox(&mut self.store.protect, tr("Block the internet if the VPN drops", "Chặn Internet nếu VPN bị đứt")).on_hover_text(tr("Everything that does not go through the VPN is blocked while it is connected, and stays blocked if it drops, until you press Unblock.", "Lúc đang nối, mọi thứ không đi qua VPN đều bị chặn; VPN đứt thì vẫn chặn cho tới khi bạn bấm Bỏ chặn.")).changed();
                changed |= ui.add_enabled(self.store.protect, egui::Checkbox::new(&mut self.store.local, tr("Still allow printers and devices at home", "Vẫn cho dùng máy in, thiết bị trong nhà"))).changed();
                if changed {
                    self.save();
                }
                if changed && seen.status.is_busy() {
                    self.note = Some(tr("This takes effect the next time you connect.", "Có hiệu lực từ lần nối sau.").to_owned());
                }
            });
            for (text, color) in [(&seen.error, FAILURE), (&self.error, FAILURE), (&self.note, SUCCESS)] {
                if let Some(text) = text {
                    ui.add(egui::Label::new(RichText::new(text).color(color)).wrap());
                }
            }
            ui.add_space(4.0);
            if let Some((download, target)) = &mut self.missing {
                download.show(ui, tr("To connect, this is needed:", "Để nối, cần có:"));
                let _ = target;
                let mut cancel = false;
                ui.horizontal(|ui| {
                    if download.is_running() {
                        download.cancel_button(ui);
                    } else {
                        if ui.add(primary_button(tr("Download", "Tải về"))).clicked() {
                            download.start(ui.ctx());
                        }
                        cancel = ui.button(tr("Cancel", "Huỷ")).clicked();
                    }
                });
                if cancel {
                    self.missing = None;
                }
                return;
            }
            ui.horizontal(|ui| {
                for (page, name) in [(Page::Surfshark, "Surfshark"), (Page::Profiles, tr("My profiles", "Cấu hình của tôi")), (Page::Log, tr("Log", "Nhật ký"))] {
                    if ui.selectable_label(self.page == page, name).clicked() {
                        (self.page, self.note) = (page, None);
                    }
                }
            });
            ui.separator();
            match self.page {
                Page::Surfshark => self.surfshark(ui, &seen),
                Page::Profiles => self.my_profiles(ui, &seen),
                Page::Log => self.log(ui, &seen.status),
            }
        });
    }
}

/// Phần chạy bằng quyền quản trị.
pub fn serve(sid: &str, downloads: &Path) -> Result<()> {
    fc_vpn::serve(sid, downloads.to_owned())
}
