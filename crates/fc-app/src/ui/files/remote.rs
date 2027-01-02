//! Việc của khung đang xem máy chủ.

use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::Child;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, SystemTime};

use anyhow::Result;
use eframe::egui::{self, Key, Modifiers, RichText};
use fc_capture::{output, tr};
use fc_files::{Item, Progress, Report};
use fc_model::paths::extension_of;
use fc_remote::{Protocol, files, transfer};

use super::{Command, Manager, Place, Source, edit_text, is_video};
use crate::launch::{launch, start};
use crate::ui::tools::{finished, work};
use crate::ui::viewer::view::{inside_folder, keep_inside};
use crate::ui::{FAILURE, primary_button};

pub enum Dialog {
    NewFolder { server: String, folder: String, text: String },
    Rename { server: String, path: PathBuf, text: String },
    Delete { server: String, items: Vec<Item> },
    Permissions { server: String, items: Vec<Item>, mode: u32, text: String },
    SendBack(Edited),
    /// Đóng cửa sổ khi còn file đã sửa mà chưa gửi trả.
    Unsent(Vec<String>),
}

/// Kết quả của một việc ngắn.
pub enum Small {
    Done { select: Option<PathBuf> },
    Mode { server: String, items: Vec<Item>, mode: u32 },
}

/// File đã tải về để sửa; lưu lại thì hỏi có gửi trả không.
#[derive(Clone)]
pub struct Edited {
    server: String,
    path: String,
    local: PathBuf,
    /// Lần lưu gần nhất đã hỏi.
    seen: SystemTime,
    /// Lần lưu đang có trên máy chủ.
    sent: SystemTime,
    /// Dung lượng và giờ của bản trên máy chủ lúc lấy về; `None`: máy chủ không cho biết.
    base: Option<Version>,
    /// Bản trên máy chủ đã bị sửa ở nơi khác: phải hỏi rõ trước khi đè lên.
    conflict: bool,
    /// Không để lần dọn thư mục tạm nào xoá mất trong lúc còn sửa.
    _kept: Arc<Option<File>>,
}

/// Bản tải về chỉ để xem: trình xem đóng rồi thì xoá được.
pub struct Viewed {
    folder: PathBuf,
    viewer: Child,
}

type Version = (Option<u64>, Option<SystemTime>);

fn version(files: &mut dyn fc_remote::Files, path: &str) -> Option<Version> {
    files.stat(path).ok().flatten().map(|i| (i.size, i.modified))
}

impl Edited {
    fn is_unsent(&self) -> bool {
        changed_at(&self.local).is_some_and(|t| t != self.sent)
    }

    /// Lần lưu chưa hỏi tới; đợi trình sửa ghi xong hẳn rồi mới hỏi.
    fn is_ready(&self) -> Option<SystemTime> {
        changed_at(&self.local).filter(|t| *t != self.seen && *t != self.sent && t.elapsed().is_ok_and(|e| e > Duration::from_millis(1200)))
    }

    /// Gửi trả. `false`: máy chủ đang giữ một bản khác với bản đã lấy về, nên chưa gửi gì.
    fn send(&mut self, files: &mut dyn fc_remote::Files, progress: &Progress) -> Result<bool> {
        let metadata = self.local.metadata()?;
        progress.total.store(metadata.len(), Ordering::Relaxed);
        let there = version(files, &self.path);
        if !self.conflict && self.base.is_some() && there.is_some() && there != self.base {
            self.conflict = true;
            return Ok(false);
        }
        let time = metadata.modified()?;
        if let Err(error) = transfer::send(files, &self.local, &self.path, metadata.len(), Some(time), true, progress) {
            // Bản dở dang là do chính ta để lại, lần sau đừng báo là người khác sửa.
            self.base = version(files, &self.path).or(self.base);
            return Err(error);
        }
        (self.sent, self.base, self.conflict) = (time, version(files, &self.path), false);
        Ok(true)
    }
}

fn changed_at(path: &Path) -> Option<SystemTime> {
    path.metadata().and_then(|m| m.modified()).ok()
}

fn failed(error: &anyhow::Error) -> Report {
    Report { errors: vec![format!("{error:#}")], ..Report::default() }
}

fn edit(path: &Path) -> Result<()> {
    if ["png", "jpg", "jpeg", "webp", "bmp", "tif", "tiff"].contains(&extension_of(path).as_str()) {
        launch([Path::new("--edit"), path])
    } else if is_video(path) {
        launch([Path::new("--edit-video"), path])
    } else {
        edit_text(path)
    }
}

impl Manager {
    /// Làm lệnh này cho khung đang xem máy chủ; `false` nếu lệnh không có gì riêng ở đó.
    pub(super) fn run_remote(&mut self, context: &egui::Context, command: &Command) -> bool {
        let Place::Remote { server, path } = self.panes[self.active].here().place.clone() else { return false };
        let chosen = self.panes[self.active].here().chosen();
        match command {
            Command::Open => match self.panes[self.active].here().current().cloned() {
                None => return false,
                Some(item) if item.folder => self.pane().tab().go(context, Place::Remote { server, path: files::remote(&item.path) }, None),
                Some(item) => self.fetch(context, server, vec![item], false),
            },
            Command::View => self.fetch(context, server, chosen, false),
            Command::Edit => self.fetch(context, server, chosen, true),
            Command::NewFolder => self.dialog = Some(super::Dialog::Remote(Dialog::NewFolder { server, folder: path, text: String::new() })),
            Command::Rename if chosen.len() == 1 => {
                let item = &chosen[0];
                self.dialog = Some(super::Dialog::Remote(Dialog::Rename { server, path: item.path.clone(), text: item.name.clone() }));
            }
            Command::Delete | Command::DeleteForever => {
                if !chosen.is_empty() {
                    self.dialog = Some(super::Dialog::Remote(Dialog::Delete { server, items: chosen }));
                }
            }
            Command::Permissions => {
                let Some(first) = chosen.first().map(|i| files::remote(&i.path)) else { return true };
                self.small(context, server.clone(), move |files| {
                    let mode = files.mode(&first).ok_or_else(|| anyhow::anyhow!("{}", tr("This server does not tell the permissions.", "Máy chủ này không cho biết quyền.")))?;
                    Ok(Small::Mode { server, items: chosen, mode: mode & 0o777 })
                });
            }
            Command::Paste => {
                let files = output::clipboard_files();
                if !files.is_empty() {
                    let target = format!("{}/", path.trim_end_matches('/'));
                    self.cut.clear();
                    self.start_transfer(context, Source::Files(files), false, &target, 2, Some(server));
                }
            }
            Command::Go(to) if to.to_string_lossy().starts_with('/') => self.pane().tab().go(context, Place::Remote { server, path: files::remote(to) }, None),
            Command::Terminal => match self.accounts.known(&server) {
                Some(known) if known.protocol == Protocol::Ssh => self.report(launch(["--ssh".to_owned(), self.accounts.link(&server)])),
                _ => self.tell(tr("Only SSH servers have a terminal.", "Chỉ máy chủ SSH mới có cửa sổ dòng lệnh."), true),
            },
            Command::Rename | Command::RenameMany | Command::Search | Command::Synchronize | Command::Pack | Command::Unpack | Command::ToClipboard | Command::CutToClipboard | Command::Explorer => {
                self.tell(tr("This works with files on this computer. Copy them here first (F5).", "Việc này làm với file trên máy này. Hãy chép về trước (F5)."), true);
            }
            #[cfg(windows)]
            Command::Properties => return self.run_remote(context, &Command::Permissions),
            _ => return false,
        }
        true
    }

    /// Nối tới máy chủ ở khung đang dùng.
    pub(super) fn connect(&mut self, context: &egui::Context, server: String) {
        self.pane().tab().go(context, Place::Remote { server, path: String::new() }, None);
    }

    pub(super) fn disconnect(&mut self, context: &egui::Context) {
        let Some(server) = self.pane().server().map(str::to_owned) else { return };
        for pane in &mut self.panes {
            for tab in pane.tabs.iter_mut().filter(|t| matches!(&t.place, Place::Remote { server: s, .. } if *s == server)) {
                tab.leave(context, super::home());
            }
        }
        fc_remote::forget(&server);
    }

    /// Một việc ngắn trên máy chủ, mỗi lúc một việc.
    fn small(&mut self, context: &egui::Context, server: String, run: impl FnOnce(&mut dyn fc_remote::Files) -> Result<Small> + Send + 'static) {
        if self.small.is_some() {
            self.tell(tr("The server is still busy with the last request.", "Máy chủ còn đang làm việc trước."), true);
            return;
        }
        let accounts = self.accounts.clone();
        self.small = Some(work(context, move || {
            let mut lease = accounts.lease(&server)?;
            let result = run(&mut *lease);
            lease.doubt = result.is_err();
            result
        }));
    }

    /// Tải về thư mục tạm rồi mở để xem hay sửa.
    fn fetch(&mut self, context: &egui::Context, server: String, items: Vec<Item>, editing: bool) {
        let items: Vec<Item> = items.into_iter().filter(|i| !i.folder).take(8).collect();
        let Some(first) = items.first() else { return };
        let title = format!("{} {}", tr("Fetching", "Đang lấy"), first.name);
        let (accounts, edits, viewed) = (self.accounts.clone(), self.edits.clone(), self.viewed.clone());
        self.start(context, title, move |progress: &Progress, _| {
            let mut report = Report::default();
            progress.total.store(items.iter().filter_map(|i| i.size).sum(), Ordering::Relaxed);
            let mut lease = match accounts.lease(&server) {
                Ok(lease) => lease,
                Err(error) => return failed(&error),
            };
            for item in &items {
                let path = files::remote(&item.path);
                let mut get = || -> Result<()> {
                    let folder = inside_folder()?;
                    let target = folder.join(files::local_name(&item.name));
                    // Xem trước khi tải: ai sửa trong lúc đang tải cũng phải biết.
                    let base = if editing { version(&mut *lease, &path) } else { None };
                    if let Err(error) = transfer::fetch(&mut *lease, item, &target, progress) {
                        let _ = std::fs::remove_dir_all(&folder);
                        return Err(error);
                    }
                    if !editing {
                        let viewer = start([Path::new("--view"), &target])?;
                        viewed.lock().unwrap_or_else(|e| e.into_inner()).push(Viewed { folder, viewer });
                        return Ok(());
                    }
                    if let Some(seen) = changed_at(&target) {
                        let kept = Arc::new(keep_inside(&folder));
                        let edited = Edited { server: server.clone(), path: path.clone(), local: target.clone(), seen, sent: seen, base, conflict: false, _kept: kept };
                        edits.lock().unwrap_or_else(|e| e.into_inner()).push(edited);
                    }
                    edit(&target)
                };
                match get() {
                    Ok(()) => report.done += 1,
                    Err(_) if progress.is_canceled() => break,
                    Err(error) => report.errors.push(format!("{}: {error:#}", item.name)),
                }
            }
            report.canceled = progress.is_canceled();
            if report.canceled {
                lease.close();
            } else {
                lease.doubt = !report.errors.is_empty();
            }
            report
        });
    }

    pub(super) fn poll_remote(&mut self, context: &egui::Context) {
        match finished(&mut self.small) {
            Some(Ok(Small::Done { select })) => {
                self.refresh(context);
                if let Some(path) = select {
                    self.pane().tab().select(&path);
                }
            }
            Some(Ok(Small::Mode { server, items, mode })) => self.dialog = Some(super::Dialog::Remote(Dialog::Permissions { server, items, mode, text: format!("{mode:03o}") })),
            Some(Err(error)) => self.report(Err(error)),
            None => {}
        }
        if self.dialog.is_some() {
            return;
        }
        let mut edits = self.edits.lock().unwrap_or_else(|e| e.into_inner());
        let ready = edits.iter_mut().find_map(|e| {
            e.seen = e.is_ready()?;
            Some(e.clone())
        });
        drop(edits);
        if let Some(edited) = ready {
            self.dialog = Some(super::Dialog::Remote(Dialog::SendBack(edited)));
        }
    }

    /// Những file đã sửa mà máy chủ chưa có.
    pub(super) fn unsent(&self) -> Vec<String> {
        self.edits.lock().unwrap_or_else(|e| e.into_inner()).iter().filter(|e| e.is_unsent()).map(|e| e.path.clone()).collect()
    }

    /// Xoá bản tải về để xem. Trình xem nào còn mở thì để đó, lần sau dọn.
    pub(super) fn forget_viewed(&mut self) {
        for viewed in self.viewed.lock().unwrap_or_else(|e| e.into_inner()).iter_mut() {
            if matches!(viewed.viewer.try_wait(), Ok(Some(_))) {
                let _ = std::fs::remove_dir_all(&viewed.folder);
            }
        }
    }

    /// Chép hay chuyển mà ít nhất một đầu là máy chủ.
    pub(super) fn start_remote(&mut self, context: &egui::Context, source: Source, moving: bool, target: &str, count: usize, to: Option<String>) {
        let verb = if moving { tr("Moving to", "Đang chuyển tới") } else { tr("Copying to", "Đang chép tới") };
        let accounts = self.accounts.clone();
        let Some(to) = to else {
            let Source::Remote { server, items } = source else { return };
            let Some((folder, name)) = self.local_target(target, count) else { return };
            self.pane().tab().clear_marks();
            self.start(context, format!("{verb} {}", folder.display()), move |progress, ask| match accounts.lease(&server) {
                Ok(lease) => transfer::download(lease, &items, &folder, name.as_deref(), moving, progress, ask),
                Err(error) => failed(&error),
            });
            return;
        };
        if !target.starts_with('/') {
            self.tell(tr("Type a folder on the server, starting with /.", "Hãy gõ thư mục trên máy chủ, bắt đầu bằng /."), true);
            return;
        }
        let (folder, name) = match target.trim_end_matches('/') {
            "" => ("/".to_owned(), None),
            whole if target.ends_with('/') || count > 1 => (whole.to_owned(), None),
            whole => {
                let (folder, name) = files::split(whole);
                (folder.to_owned(), Some(name.to_owned()))
            }
        };
        let title = format!("{verb} {}:{folder}", accounts.title(&to));
        match source {
            Source::Files(paths) => {
                self.pane().tab().clear_marks();
                if moving {
                    self.release();
                }
                self.start(context, title, move |progress, ask| match accounts.lease(&to) {
                    Ok(lease) => transfer::upload(lease, &paths, &folder, name.as_deref(), moving, progress, ask),
                    Err(error) => failed(&error),
                });
            }
            Source::Remote { server, items } => {
                self.pane().tab().clear_marks();
                self.start(context, title, move |progress, ask| {
                    let leases = accounts.lease(&server).and_then(|from| Ok((from, accounts.lease(&to)?)));
                    match leases {
                        Ok((from, into)) => transfer::between(from, into, &items, &folder, name.as_deref(), moving, server == to, progress, ask),
                        Err(error) => failed(&error),
                    }
                });
            }
            Source::Archive { .. } => self.tell(tr("Copy these files to this computer first, then to the server.", "Hãy chép những file này ra máy này trước, rồi mới lên máy chủ."), true),
        }
    }

    /// Vẽ hộp thoại; trả lại nó nếu còn phải hiện tiếp.
    pub(super) fn remote_dialog(&mut self, context: &egui::Context, mut dialog: Dialog) -> Option<Dialog> {
        let (mut accept, mut cancel) = (false, context.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)));
        let enter = context.input(|i| i.key_pressed(Key::Enter));
        egui::Modal::new(egui::Id::new("remote-dialog")).show(context, |ui| {
            ui.set_width(520.0);
            let (title, button) = match &dialog {
                Dialog::NewFolder { .. } => (tr("New folder", "Thư mục mới"), tr("Create", "Tạo")),
                Dialog::Rename { .. } => (tr("Rename", "Đổi tên"), tr("Rename", "Đổi tên")),
                Dialog::Delete { .. } => (tr("Delete from the server", "Xoá trên máy chủ"), tr("Delete for good", "Xoá hẳn")),
                Dialog::Permissions { .. } => (tr("Permissions", "Quyền truy cập"), tr("Change", "Đổi")),
                Dialog::SendBack(_) => (tr("Send the changed file back?", "Gửi trả file vừa sửa?"), tr("Send", "Gửi")),
                Dialog::Unsent(_) => (tr("Some changed files were not sent back", "Có file đã sửa chưa được gửi trả"), tr("Close anyway", "Vẫn đóng")),
            };
            ui.heading(title);
            ui.add_space(6.0);
            match &mut dialog {
                Dialog::NewFolder { text, .. } | Dialog::Rename { text, .. } => {
                    let edit = ui.add(egui::TextEdit::singleline(text).desired_width(f32::INFINITY));
                    if !edit.has_focus() && !edit.lost_focus() {
                        edit.request_focus();
                    }
                }
                Dialog::Delete { items, .. } => {
                    ui.colored_label(FAILURE, tr("Servers have no Recycle Bin. These cannot be brought back:", "Máy chủ không có Thùng rác. Những mục này không lấy lại được:"));
                    for item in items.iter().take(8) {
                        ui.add(egui::Label::new(RichText::new(files::remote(&item.path)).weak()).truncate());
                    }
                    if items.len() > 8 {
                        ui.weak(format!("... (+{})", items.len() - 8));
                    }
                }
                Dialog::Permissions { items, mode, text, .. } => {
                    for item in items.iter().take(4) {
                        ui.add(egui::Label::new(RichText::new(files::remote(&item.path)).weak()).truncate());
                    }
                    permissions(ui, mode, text);
                }
                Dialog::SendBack(edited) => {
                    ui.label(RichText::new(&edited.path).strong());
                    if edited.conflict {
                        ui.add(egui::Label::new(RichText::new(tr("The file on the server was changed after you opened it. Sending yours throws those changes away.", "File trên máy chủ đã bị sửa sau khi bạn mở. Gửi bản của bạn sẽ làm mất những thay đổi đó.")).color(FAILURE)).wrap());
                        ui.add_space(4.0);
                    }
                    ui.add(egui::Label::new(tr("You saved your copy of this file. Sending it replaces the one on the server.", "Bạn vừa lưu bản sao của file này. Gửi đi sẽ thay bản trên máy chủ.")).wrap());
                }
                Dialog::Unsent(paths) => {
                    for path in paths.iter().take(8) {
                        ui.add(egui::Label::new(RichText::new(path).strong()).truncate());
                    }
                    if paths.len() > 8 {
                        ui.weak(format!("... (+{})", paths.len() - 8));
                    }
                    ui.add_space(4.0);
                    ui.add(egui::Label::new(tr("The server still has the old version. Once this window is closed, the app no longer offers to send yours, and deletes it after a day.", "Máy chủ vẫn giữ bản cũ. Đóng cửa sổ này rồi thì ứng dụng không hỏi gửi bản của bạn nữa, và sẽ xoá nó sau một ngày.")).wrap());
                }
            }
            ui.add_space(10.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                // Việc làm mất dữ liệu thì phải bấm chuột, không nhận phím Enter.
                let careful = matches!(&dialog, Dialog::Delete { .. } | Dialog::Unsent(_)) || matches!(&dialog, Dialog::SendBack(e) if e.conflict);
                accept = ui.add(primary_button(button)).clicked() || enter && !careful;
                cancel |= ui.button(tr("Cancel", "Huỷ")).clicked();
            });
        });
        if !accept {
            return (!cancel).then_some(dialog);
        }
        match dialog {
            Dialog::NewFolder { server, folder, text } => self.small(context, server, move |files| {
                let path = transfer::create_folder(files, &folder, &text)?;
                Ok(Small::Done { select: Some(path.into()) })
            }),
            Dialog::Rename { server, path, text } => self.small(context, server, move |files| {
                let path = transfer::rename(files, &files::remote(&path), &text)?;
                Ok(Small::Done { select: Some(path.into()) })
            }),
            Dialog::Permissions { server, items, mode, .. } => self.small(context, server, move |files| {
                for item in &items {
                    files.set_mode(&files::remote(&item.path), mode)?;
                }
                Ok(Small::Done { select: None })
            }),
            Dialog::Delete { server, items } => {
                let accounts = self.accounts.clone();
                self.start(context, tr("Deleting", "Đang xoá").to_owned(), move |progress, _| match accounts.lease(&server) {
                    Ok(lease) => transfer::delete(lease, &items, progress),
                    Err(error) => failed(&error),
                });
            }
            Dialog::Unsent(_) => {
                self.edits.lock().unwrap_or_else(|e| e.into_inner()).clear();
                context.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            Dialog::SendBack(mut edited) => {
                let (accounts, edits) = (self.accounts.clone(), self.edits.clone());
                let title = format!("{} {}", tr("Sending", "Đang gửi"), edited.path);
                self.start(context, title, move |progress, _| {
                    let result = accounts.lease(&edited.server).and_then(|mut lease| {
                        let result = edited.send(&mut *lease, progress);
                        lease.doubt = result.is_err();
                        result
                    });
                    if let Some(kept) = edits.lock().unwrap_or_else(|e| e.into_inner()).iter_mut().find(|e| e.local == edited.local) {
                        (kept.sent, kept.base, kept.conflict) = (edited.sent, edited.base, edited.conflict);
                        // Chưa gửi được thì hỏi lại.
                        if !matches!(result, Ok(true)) && !progress.is_canceled() {
                            kept.seen = kept.sent;
                        }
                    }
                    match result {
                        Ok(sent) => Report { done: usize::from(sent), skipped: usize::from(!sent), ..Report::default() },
                        Err(_) if progress.is_canceled() => Report { canceled: true, ..Report::default() },
                        Err(error) => failed(&error),
                    }
                });
            }
        }
        None
    }
}

fn permissions(ui: &mut egui::Ui, mode: &mut u32, text: &mut String) {
    let people = [(tr("Owner", "Chủ sở hữu"), 6), (tr("Group", "Nhóm"), 3), (tr("Everyone else", "Người khác"), 0)];
    let rights = [(tr("read", "đọc"), 4), (tr("write", "ghi"), 2), (tr("run or enter", "chạy hoặc vào"), 1)];
    egui::Grid::new("mode").num_columns(4).spacing([18.0, 6.0]).show(ui, |ui| {
        for (who, shift) in people {
            ui.label(who);
            for (what, bit) in rights {
                let mut on = *mode >> shift & bit != 0;
                if ui.checkbox(&mut on, what).changed() {
                    *mode ^= bit << shift;
                    *text = format!("{mode:03o}");
                }
            }
            ui.end_row();
        }
    });
    ui.horizontal(|ui| {
        ui.label("chmod");
        if ui.add(egui::TextEdit::singleline(text).desired_width(60.0).char_limit(3)).changed() {
            if let Ok(value) = u32::from_str_radix(text, 8) {
                *mode = value & 0o777;
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};

    use super::*;

    /// Máy chủ chỉ có một file.
    struct One {
        data: Vec<u8>,
        time: SystemTime,
        refuses: bool,
    }

    impl fc_remote::Files for One {
        fn home(&mut self) -> Result<String> {
            Ok("/".into())
        }
        fn list(&mut self, _: &str) -> Result<Vec<Item>> {
            Ok(self.stat("/a.txt")?.into_iter().collect())
        }
        fn stat(&mut self, _: &str) -> Result<Option<Item>> {
            Ok(Some(Item { path: "/a.txt".into(), name: "a.txt".into(), folder: false, link: false, hidden: false, size: Some(self.data.len() as u64), modified: Some(self.time) }))
        }
        fn read(&mut self, _: &str, out: &mut dyn Write, _: files::Tick) -> Result<()> {
            Ok(out.write_all(&self.data)?)
        }
        fn write(&mut self, _: &str, from: &mut dyn Read, _: files::Tick) -> Result<()> {
            anyhow::ensure!(!self.refuses, "552");
            self.data.clear();
            from.read_to_end(&mut self.data)?;
            Ok(())
        }
        fn create_folder(&mut self, _: &str) -> Result<()> {
            unreachable!()
        }
        fn remove(&mut self, _: &str, _: bool) -> Result<()> {
            unreachable!()
        }
        fn rename(&mut self, _: &str, _: &str) -> Result<()> {
            unreachable!()
        }
        fn set_time(&mut self, _: &str, time: SystemTime) -> Result<()> {
            self.time = time;
            Ok(())
        }
        fn check(&mut self) -> Result<()> {
            Ok(())
        }
    }

    #[test]
    fn an_edited_file_is_sent_back_without_hiding_other_changes() {
        let folder = std::env::temp_dir().join(format!("ctrlaltkit-edited-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let local = folder.join("a.txt");
        let at = |seconds: u64| SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000 + seconds);
        let save = |text: &str, time| {
            std::fs::write(&local, text).unwrap();
            File::options().write(true).open(&local).unwrap().set_modified(time).unwrap();
        };
        let mut server = One { data: b"cu".to_vec(), time: at(0), refuses: false };
        save("cu", at(0));
        let mut edited = Edited { server: String::new(), path: "/a.txt".into(), local: local.clone(), seen: at(0), sent: at(0), base: version(&mut server, "/a.txt"), conflict: false, _kept: Arc::new(None) };
        assert!(!edited.is_unsent() && edited.is_ready().is_none());
        save("ban moi", at(10));
        assert!(edited.is_unsent());
        assert_eq!(edited.is_ready(), Some(at(10)));
        // Gửi hỏng thì vẫn còn nợ.
        server.refuses = true;
        assert!(edited.send(&mut server, &Progress::default()).is_err() && edited.is_unsent());
        server.refuses = false;
        assert!(edited.send(&mut server, &Progress::default()).unwrap() && !edited.is_unsent());
        assert_eq!(server.data, b"ban moi");
        // Người khác sửa trên máy chủ: lần đầu chỉ báo, đồng ý rồi mới đè.
        (server.data, server.time) = (b"cua nguoi khac".to_vec(), at(20));
        save("lan hai", at(30));
        assert!(!edited.send(&mut server, &Progress::default()).unwrap());
        assert!(edited.conflict && edited.is_unsent() && server.data == b"cua nguoi khac");
        assert!(edited.send(&mut server, &Progress::default()).unwrap());
        assert!(!edited.conflict && server.data == b"lan hai");
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
