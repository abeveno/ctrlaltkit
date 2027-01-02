//! Thứ còn sót sau khi gỡ: thư mục, lối tắt, khoá registry, mục tự chạy và dịch vụ.
//!
//! Mỗi thứ đều được xét lại ngay trước khi xoá, kể cả trong tiến trình có quyền quản trị.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use anyhow::{Context, Result, bail};
use fc_model::lang::tr;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, IPersistFile, STGM_READ};
use windows::Win32::System::Services::{CloseServiceHandle, DeleteService, OpenSCManagerW, OpenServiceW, SC_MANAGER_CONNECT};
use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
use windows::core::{HSTRING, Interface};

use crate::list::{Kind, Program, folder_size, list};
use crate::registry::{self, Hive, Key};
use crate::run::split;
use crate::safety::{Places, is_common, plain_name, same, same_name, within};

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Thing {
    Folder(PathBuf),
    Shortcut(PathBuf),
    Key(Hive, String),
    Value(Hive, String, String),
    Service(String),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Certainty {
    /// Ứng dụng đã khai chỗ này, hoặc nó trỏ tới file không còn.
    Sure,
    /// Trùng tên với ứng dụng; hay là nơi giữ cài đặt và dữ liệu riêng.
    Likely,
}

#[derive(Clone, Debug)]
pub struct Leftover {
    pub thing: Thing,
    pub certainty: Certainty,
    pub size: u64,
}

impl Thing {
    pub fn path(&self) -> String {
        match self {
            Thing::Folder(path) | Thing::Shortcut(path) => path.display().to_string(),
            Thing::Key(hive, path) => hive.full(path),
            Thing::Value(hive, path, name) => format!("{} [{name}]", hive.full(path)),
            Thing::Service(name) => name.clone(),
        }
    }

    fn is_there(&self) -> bool {
        match self {
            Thing::Folder(path) | Thing::Shortcut(path) => path.symlink_metadata().is_ok(),
            Thing::Key(hive, path) => registry::exists(*hive, path),
            Thing::Value(hive, path, name) => Key::open(*hive, path).is_some_and(|k| k.raw(name).is_some()),
            Thing::Service(name) => registry::exists(Hive::Machine, &format!("{SERVICES}\\{name}")),
        }
    }
}

const SERVICES: &str = "SYSTEM\\CurrentControlSet\\Services";
const RUN: [&str; 2] = ["Software\\Microsoft\\Windows\\CurrentVersion\\Run", "Software\\Microsoft\\Windows\\CurrentVersion\\RunOnce"];
const APP_PATHS: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\App Paths";

/// Tên các khoá con trong Software của Windows và của chung nhiều hãng.
fn is_shared_key(name: &str) -> bool {
    is_common(name)
}

/// Thư mục của ứng dụng theo lời khai của bộ cài.
fn homes(program: &Program, places: &Places) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = program.folder.iter().cloned().collect();
    // Không ghi thư mục cài thì lấy chỗ của bộ gỡ, nhưng chỉ ở những nơi ứng dụng hay nằm.
    for file in program.paths().iter().filter(|p| p.extension().is_some()) {
        found.extend(file.parent().map(Path::to_owned).filter(|f| places.is_usual(f) && fits(f, program)));
    }
    found.retain(|f| places.allows(f));
    let mut kept: Vec<PathBuf> = Vec::new();
    found.sort_by_key(|f| f.components().count());
    for folder in found {
        if !kept.iter().any(|k| within(&folder, k)) {
            kept.push(folder);
        }
    }
    kept
}

/// Tên thư mục hoặc thư mục chứa nó giống tên ứng dụng.
fn fits(folder: &Path, program: &Program) -> bool {
    folder.components().skip(2).any(|c| same_name(&c.as_os_str().to_string_lossy(), &program.name))
}

/// Ứng dụng khác còn cài có dùng thư mục này không.
fn is_used(folder: &Path, others: &[Program]) -> bool {
    others.iter().flat_map(Program::paths).any(|p| within(&p, folder))
}

/// Còn ứng dụng khác mang tên này, nên mọi thứ trùng tên có thể là của nó.
fn is_name_taken(name: &str, others: &[Program]) -> bool {
    others.iter().any(|o| same_name(name, &o.name))
}

fn others_of<'a>(program: &Program, all: &'a [Program]) -> Vec<&'a Program> {
    all.iter().filter(|p| p.kind != program.kind).collect()
}

fn shortcut_target(path: &Path) -> Option<PathBuf> {
    unsafe {
        // Luồng đã mở COM theo kiểu khác thì vẫn dùng được.
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        link.cast::<IPersistFile>().ok()?.Load(&HSTRING::from(path), STGM_READ).ok()?;
        let mut buffer = [0u16; 1024];
        link.GetPath(&mut buffer, std::ptr::null_mut(), 0).ok()?;
        let end = buffer.iter().position(|c| *c == 0)?;
        (end > 0).then(|| PathBuf::from(registry::expand(&String::from_utf16_lossy(&buffer[..end]))))
    }
}

fn shortcut_folders() -> Vec<PathBuf> {
    let at = |name: &str, rest: &str| crate::safety::variable(name).map(|base| base.join(rest));
    let pinned = "Microsoft\\Internet Explorer\\Quick Launch\\User Pinned\\TaskBar";
    [at("APPDATA", "Microsoft\\Windows\\Start Menu"), at("ProgramData", "Microsoft\\Windows\\Start Menu"), at("USERPROFILE", "Desktop"), at("PUBLIC", "Desktop"), at("APPDATA", pinned)].into_iter().flatten().collect()
}

fn shortcuts() -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut waiting: Vec<(PathBuf, usize)> = shortcut_folders().into_iter().map(|f| (f, 0)).collect();
    while let Some((folder, depth)) = waiting.pop() {
        for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
            let path = entry.path();
            if entry.file_type().is_ok_and(|t| t.is_dir()) && depth < 4 && !path.ancestors().any(|a| a.file_name().is_some_and(|n| n.eq_ignore_ascii_case("desktop"))) {
                waiting.push((path, depth + 1));
            } else if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("lnk")) {
                found.push(path);
            }
        }
    }
    found
}

/// File mà lệnh này chạy, khi file đó không còn nữa.
fn gone(command: &str) -> Option<PathBuf> {
    let command = command.trim_start_matches(r"\??\");
    split(&registry::expand(command)).map(|(file, _)| file).filter(|f| f.is_absolute() && !f.exists())
}

/// Lệnh này chạy một file không còn nữa, nằm trong thư mục của ứng dụng.
fn points_to_gone(command: &str, homes: &[PathBuf]) -> bool {
    gone(command).is_some_and(|file| homes.iter().any(|h| within(&file, h)))
}

/// App Paths ghi đường dẫn có hoặc không có dấu nháy, nhưng không có tham số.
fn app_path(hive: Hive, key: &str) -> Option<String> {
    Key::open(hive, key).and_then(|k| k.text("")).map(|c| format!("\"{}\"", c.trim_matches('"')))
}

fn is_app_path(key: &str) -> bool {
    key.get(..APP_PATHS.len()).is_some_and(|p| p.eq_ignore_ascii_case(APP_PATHS))
}

fn push(found: &mut Vec<Leftover>, thing: Thing, certainty: Certainty) {
    if !found.iter().any(|f| f.thing == thing) && thing.is_there() {
        found.push(Leftover { thing, certainty, size: 0 });
    }
}

/// Tìm thứ còn sót của một ứng dụng đã gỡ, hoặc của mục hỏng không còn bộ gỡ.
pub fn scan(program: &Program, stop: &AtomicBool) -> Vec<Leftover> {
    scan_among(program, &list(), &Places::of_this_computer(), stop)
}

fn scan_among(program: &Program, all: &[Program], places: &Places, stop: &AtomicBool) -> Vec<Leftover> {
    let mut found = Vec::new();
    let Kind::Desktop { hive, key } = &program.kind else { return found };
    let others: Vec<Program> = others_of(program, all).into_iter().cloned().collect();
    let homes = homes(program, places);
    let plain = plain_name(&program.name);
    // Tên quá chung hoặc còn bản khác đang cài thì chỉ tin lời khai của bộ cài.
    let by_name = !is_common(&plain) && !is_name_taken(&program.name, &others);
    let publisher = plain_name(&program.publisher);

    for home in homes.iter().filter(|h| h.is_dir() && !is_used(h, &others)) {
        let certainty = if places.is_usual(home) && (fits(home, program) || home.components().count() > 3) { Certainty::Sure } else { Certainty::Likely };
        push(&mut found, Thing::Folder(home.clone()), certainty);
    }
    if by_name {
        for base in places.bases() {
            for entry in std::fs::read_dir(base).into_iter().flatten().flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_dir())) {
                let (path, name) = (entry.path(), entry.file_name().to_string_lossy().into_owned());
                let mut candidates = Vec::new();
                if same_name(&name, &program.name) {
                    candidates.push(path.clone());
                } else if !publisher.is_empty() && same_name(&name, &program.publisher) {
                    // Thư mục của hãng chứa nhiều ứng dụng: chỉ lấy thư mục con trùng tên.
                    candidates.extend(std::fs::read_dir(&path).into_iter().flatten().flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_dir()) && same_name(&e.file_name().to_string_lossy(), &program.name)).map(|e| e.path()));
                }
                for folder in candidates.into_iter().filter(|f| places.allows(f) && !is_used(f, &others)) {
                    if !found.iter().any(|l| matches!(&l.thing, Thing::Folder(f) if within(&folder, f))) {
                        push(&mut found, Thing::Folder(folder), Certainty::Likely);
                    }
                }
            }
        }
        for hive in Hive::ALL {
            let Some(software) = Key::open(hive, "Software") else { continue };
            for name in software.subkeys().into_iter().filter(|n| !is_shared_key(n)) {
                if same_name(&name, &program.name) {
                    push(&mut found, Thing::Key(hive, format!("Software\\{name}")), Certainty::Likely);
                }
            }
            for name in software.subkeys().into_iter().filter(|n| !publisher.is_empty() && same_name(n, &program.publisher)) {
                let path = format!("Software\\{name}");
                let children = Key::open(hive, &path).map(|k| k.subkeys()).unwrap_or_default();
                for child in children.into_iter().filter(|c| !is_common(c) && same_name(c, &program.name)) {
                    push(&mut found, Thing::Key(hive, format!("{path}\\{child}")), Certainty::Likely);
                }
            }
        }
    }

    // Từ đây trở đi chỉ xét thứ trỏ vào thư mục của ứng dụng mà file đã mất.
    for link in shortcuts() {
        if shortcut_target(&link).is_some_and(|t| !t.exists() && homes.iter().any(|h| within(&t, h))) {
            push(&mut found, Thing::Shortcut(link), Certainty::Sure);
        }
    }
    for hive in Hive::ALL {
        for path in RUN {
            let Some(run) = Key::open(hive, path) else { continue };
            for name in run.values() {
                if run.text(&name).is_some_and(|c| points_to_gone(&c, &homes)) {
                    push(&mut found, Thing::Value(hive, path.to_owned(), name), Certainty::Sure);
                }
            }
        }
        for name in Key::open(hive, APP_PATHS).map(|k| k.subkeys()).unwrap_or_default() {
            let path = format!("{APP_PATHS}\\{name}");
            if app_path(hive, &path).is_some_and(|c| points_to_gone(&c, &homes)) {
                push(&mut found, Thing::Key(hive, path), Certainty::Sure);
            }
        }
    }
    for name in Key::open(Hive::Machine, SERVICES).map(|k| k.subkeys()).unwrap_or_default() {
        if Key::open(Hive::Machine, &format!("{SERVICES}\\{name}")).and_then(|k| k.text("ImagePath")).is_some_and(|c| points_to_gone(&c, &homes)) {
            push(&mut found, Thing::Service(name), Certainty::Sure);
        }
    }
    // Mục trong danh sách của Windows: chỉ còn khi bộ gỡ đã mất.
    if program.is_broken() {
        push(&mut found, Thing::Key(*hive, key.clone()), Certainty::Sure);
    }
    for leftover in &mut found {
        if let Thing::Folder(path) = &leftover.thing {
            leftover.size = folder_size(path, stop);
        }
    }
    found.sort_by_key(|l| (l.certainty == Certainty::Likely, matches!(l.thing, Thing::Key(..) | Thing::Value(..) | Thing::Service(_))));
    found
}

/// Xét lại ngay trước khi xoá: danh sách có thể đã cũ, hoặc bị chương trình khác sửa trên đường sang tiến trình quản trị.
fn check(thing: &Thing, places: &Places, installed: &[Program]) -> Result<()> {
    let fine = match thing {
        Thing::Folder(path) => places.allows(path) && !is_used(path, installed) && path.is_dir(),
        Thing::Shortcut(path) => path.extension().is_some_and(|e| e.eq_ignore_ascii_case("lnk")) && shortcut_folders().iter().any(|f| within(path, f)) && shortcut_target(path).is_some_and(|t| !t.exists()),
        // Ứng dụng có thể đã được cài lại từ lúc quét: mục tự chạy và App Paths phải vẫn trỏ tới file đã mất.
        Thing::Key(hive, path) => is_cleanable_key(path, *hive, installed) && (!is_app_path(path) || app_path(*hive, path).is_some_and(|c| gone(&c).is_some())),
        Thing::Value(hive, path, name) => !name.is_empty() && RUN.iter().any(|r| r.eq_ignore_ascii_case(path)) && Key::open(*hive, path).and_then(|k| k.text(name)).is_some_and(|c| gone(&c).is_some()),
        Thing::Service(name) => {
            let command = Key::open(Hive::Machine, &format!("{SERVICES}\\{name}")).and_then(|k| k.text("ImagePath"));
            !name.contains('\\') && command.is_some_and(|c| gone(&c).is_some())
        }
    };
    if !fine {
        bail!("{} {}", tr("Kept, it may be used by something else:", "Giữ lại, vì có thể thứ khác đang dùng:"), thing.path());
    }
    Ok(())
}

/// Chỉ ba dạng khoá mà `scan` có thể đưa ra.
fn is_cleanable_key(path: &str, hive: Hive, installed: &[Program]) -> bool {
    let parts: Vec<&str> = path.split('\\').collect();
    if parts.iter().any(|p| p.is_empty()) || !parts[0].eq_ignore_ascii_case("software") {
        return false;
    }
    let under = |root: &str| path.len() > root.len() + 1 && path[..root.len()].eq_ignore_ascii_case(root) && path.as_bytes()[root.len()] == b'\\' && !path[root.len() + 1..].contains('\\');
    if path.is_char_boundary(APP_PATHS.len().min(path.len())) && under(APP_PATHS) {
        return true;
    }
    if path.is_char_boundary(crate::list::ROOT.len().min(path.len())) && under(crate::list::ROOT) {
        // Chỉ mục hỏng: mục còn bộ gỡ thì phải đi qua bộ gỡ.
        return installed.iter().any(|p| matches!(&p.kind, Kind::Desktop { hive: h, key } if *h == hive && key.eq_ignore_ascii_case(path)) && p.is_broken());
    }
    match parts[1..] {
        [name] => !is_common(name) && !is_name_taken(name, installed),
        [publisher, name] => !is_common(name) && !is_name_taken(name, installed) && !matches!(publisher.to_lowercase().as_str(), "microsoft" | "classes" | "policies" | "wow6432node" | "clients"),
        _ => false,
    }
}

fn remove_service(name: &str) -> Result<()> {
    // Quyền DELETE chuẩn của Windows.
    const DELETE: u32 = 0x0001_0000;
    unsafe {
        let manager = OpenSCManagerW(None, None, SC_MANAGER_CONNECT)?;
        let result = OpenServiceW(manager, &HSTRING::from(name), DELETE).and_then(|service| {
            let result = DeleteService(service);
            let _ = CloseServiceHandle(service);
            result
        });
        let _ = CloseServiceHandle(manager);
        Ok(result?)
    }
}

fn remove(thing: &Thing) -> Result<()> {
    match thing {
        Thing::Folder(path) | Thing::Shortcut(path) => fc_engine::platform::recycle(path),
        Thing::Key(hive, path) => registry::delete(*hive, path),
        Thing::Value(hive, path, name) => registry::delete_value(*hive, path, name),
        Thing::Service(name) => remove_service(name),
    }
}

/// Bản chép các khoá registry sắp xoá; bấm đúp vào file là trả lại.
pub struct Backup(pub PathBuf);

fn back_up(things: &[Thing], folder: &Path, title: &str) -> Result<Option<Backup>> {
    let mut text = registry::HEADER.to_owned();
    for thing in things {
        match thing {
            Thing::Key(hive, path) => registry::export(&mut text, *hive, path, None)?,
            Thing::Value(hive, path, name) => registry::export(&mut text, *hive, path, Some(name))?,
            Thing::Service(name) => registry::export(&mut text, Hive::Machine, &format!("{SERVICES}\\{name}"), None)?,
            Thing::Folder(_) | Thing::Shortcut(_) => {}
        }
    }
    if text.len() == registry::HEADER.len() {
        return Ok(None);
    }
    std::fs::create_dir_all(folder).with_context(|| folder.display().to_string())?;
    let title: String = title.chars().map(|c| if c.is_alphanumeric() || matches!(c, ' ' | '.' | '-' | '+') { c } else { '_' }).take(80).collect();
    let path = (1..).map(|n| folder.join(if n == 1 { format!("{}.reg", title.trim()) } else { format!("{} ({n}).reg", title.trim()) })).find(|p| !p.exists()).context("name")?;
    std::fs::write(&path, [0xff, 0xfe].into_iter().chain(text.encode_utf16().flat_map(u16::to_le_bytes)).collect::<Vec<u8>>()).with_context(|| path.display().to_string())?;
    Ok(Some(Backup(path)))
}

/// Dọn những thứ đã chọn. Trả về file .reg đã lưu, những thứ cần quyền quản trị, và lời báo lỗi.
pub fn clean(things: &[Thing], backup: &Path, title: &str) -> Result<(Option<Backup>, Vec<Thing>, Vec<String>)> {
    clean_among(things, backup, title, &list(), &Places::of_this_computer())
}

fn clean_among(things: &[Thing], backup: &Path, title: &str, installed: &[Program], places: &Places) -> Result<(Option<Backup>, Vec<Thing>, Vec<String>)> {
    let (mut errors, mut denied) = (Vec::new(), Vec::new());
    let mut wanted = Vec::new();
    for thing in things {
        match check(thing, places, installed) {
            Ok(()) => wanted.push(thing.clone()),
            Err(error) => errors.push(format!("{error:#}")),
        }
    }
    // Không chép lại được thì không xoá gì.
    let saved = back_up(&wanted, backup, title)?;
    for thing in wanted {
        if remove(&thing).is_err() && thing.is_there() {
            denied.push(thing);
        }
    }
    Ok((saved, denied, errors))
}

/// Ghi danh sách cho tiến trình có quyền quản trị. Trả về file và mã kiểm của nó; mã đi theo dòng lệnh nên không ai tráo file được.
pub fn hand_over(things: &[Thing], file: &Path) -> Result<String> {
    let data = serde_json::to_vec(things)?;
    std::fs::write(file, &data).with_context(|| file.display().to_string())?;
    Ok(digest(&data))
}

fn digest(data: &[u8]) -> String {
    Sha256::digest(data).iter().map(|b| format!("{b:02x}")).collect()
}

/// Phần chạy với quyền quản trị.
pub fn clean_from_file(file: &Path, expected: &str) -> Result<()> {
    let data = std::fs::read(file).with_context(|| file.display().to_string())?;
    if digest(&data) != expected.to_ascii_lowercase() {
        bail!("the list was changed");
    }
    let things: Vec<Thing> = serde_json::from_slice(&data)?;
    let (places, installed) = (Places::of_this_computer(), list());
    let mut seen = HashSet::new();
    let mut failed = None;
    for thing in things.iter().filter(|t| seen.insert((*t).clone())) {
        // Phần của người dùng thì tiến trình thường đã làm được; ở đây "người dùng" có thể là tài khoản quản trị khác.
        if matches!(thing, Thing::Key(Hive::User, _) | Thing::Value(Hive::User, ..)) {
            continue;
        }
        if let Err(error) = check(thing, &places, &installed).and_then(|()| remove(thing)) {
            failed = Some(error);
        }
    }
    failed.map_or(Ok(()), Err)
}

impl Leftover {
    /// Chỗ này còn không, để xem lần dọn có tác dụng.
    pub fn is_there(&self) -> bool {
        self.thing.is_there()
    }

    pub fn is_same_place(&self, path: &Path) -> bool {
        matches!(&self.thing, Thing::Folder(f) | Thing::Shortcut(f) if same(f, path))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::list::desktop;
    use crate::registry::trial::Trial;

    /// Một thư mục đóng vai Program Files.
    struct Scene {
        folder: tempfile::TempDir,
        trial: Trial,
    }

    impl Scene {
        fn new(name: &str) -> Scene {
            Scene { folder: tempfile::Builder::new().prefix("CtrlAltKit-test-").tempdir_in(std::env::var("ProgramData").unwrap()).unwrap(), trial: Trial::new(name) }
        }

        fn app(&self, id: &str, name: &str, folder: &str) -> PathBuf {
            let path = self.folder.path().join(folder);
            std::fs::create_dir_all(&path).unwrap();
            std::fs::write(path.join("dữ liệu.txt"), vec![b'x'; 1000]).unwrap();
            self.trial.text(&format!("\\{id}"), "DisplayName", name);
            self.trial.text(&format!("\\{id}"), "UninstallString", path.join("uninstall.exe").to_str().unwrap());
            self.trial.text(&format!("\\{id}"), "InstallLocation", path.to_str().unwrap());
            path
        }

        fn programs(&self) -> Vec<Program> {
            desktop(&[(Hive::User, &self.trial.0)])
        }

        fn scan(&self, name: &str) -> Vec<Leftover> {
            let all = self.programs();
            let program = all.iter().find(|p| p.name == name).unwrap();
            scan_among(program, &all, &Places::of_this_computer(), &AtomicBool::new(false))
        }
    }

    fn folders(found: &[Leftover]) -> Vec<PathBuf> {
        found.iter().filter_map(|l| if let Thing::Folder(f) = &l.thing { Some(f.clone()) } else { None }).collect()
    }

    #[test]
    fn finds_what_is_left_and_spares_the_neighbours() {
        let scene = Scene::new("leftover");
        let mine = scene.app("a", "Máy Ghi Nhớ 2.5", "Máy Ghi Nhớ");
        let neighbour = scene.app("b", "Hàng xóm", "Hàng xóm");
        // Ứng dụng này khai cả thư mục chung có chứa ứng dụng khác.
        scene.app("c", "Tham lam", ".");
        assert_eq!(folders(&scene.scan("Máy Ghi Nhớ 2.5")), std::slice::from_ref(&mine));
        assert!(folders(&scene.scan("Tham lam")).is_empty());

        let found = scene.scan("Máy Ghi Nhớ 2.5");
        assert!(found[0].certainty == Certainty::Sure && found[0].size == 1000);
        assert!(found.iter().any(|l| matches!(&l.thing, Thing::Key(Hive::User, k) if k.ends_with("\\a"))));
        assert!(neighbour.is_dir());
    }

    #[test]
    fn dangerous_claims_are_ignored() {
        let scene = Scene::new("danger");
        scene.app("a", "Hoá đơn điện tử", "x");
        for place in [std::env::var("PUBLIC").unwrap() + "\\Documents\\", std::env::var("LOCALAPPDATA").unwrap() + "\\Temp\\", std::env::var("ProgramFiles").unwrap(), "C:\\".into(), std::env::var("SystemRoot").unwrap() + "\\System32"] {
            scene.trial.text("\\a", "InstallLocation", &place);
            scene.trial.text("\\a", "UninstallString", &format!("{place}\\u.exe"));
            assert!(folders(&scene.scan("Hoá đơn điện tử")).is_empty(), "{place}");
        }
    }

    #[test]
    fn cleaning_keeps_a_way_back() {
        let scene = Scene::new("clean");
        let mine = scene.app("a", "Sổ tay thử nghiệm", "Sổ tay thử nghiệm");
        let run = RUN[0];
        let all = scene.programs();
        let things: Vec<Thing> = scene.scan("Sổ tay thử nghiệm").into_iter().map(|l| l.thing).filter(|t| matches!(t, Thing::Folder(_))).collect();
        let places = Places::of_this_computer();
        let backup = tempfile::tempdir().unwrap();
        // Còn nằm trong danh sách thì thư mục của nó là của một ứng dụng đang cài.
        let (_, _, errors) = clean_among(&things, backup.path(), "x", &all, &places).unwrap();
        assert!(mine.is_dir() && errors.len() == 1);
        let (saved, denied, errors) = clean_among(&things, backup.path(), "x", &[], &places).unwrap();
        assert!(!mine.exists() && saved.is_none() && denied.is_empty() && errors.is_empty(), "{errors:?}");

        let refused = [Thing::Key(Hive::User, "Software\\Microsoft".into()), Thing::Key(Hive::User, "Software".into()), Thing::Key(Hive::Machine, format!("{SERVICES}\\Tcpip")), Thing::Key(Hive::User, "Software\\Microsoft\\Windows".into()), Thing::Service("Tcpip".into()), Thing::Folder("C:\\Windows".into()), Thing::Value(Hive::User, "Software".into(), "x".into()), Thing::Value(Hive::User, run.into(), String::new()), Thing::Shortcut("C:\\Windows\\x.lnk".into())];
        for thing in refused {
            assert!(check(&thing, &places, &[]).is_err(), "{thing:?}");
        }
    }

    #[test]
    fn registry_keys_are_saved_before_they_go() {
        let trial = Trial::new("backup");
        trial.text("", "tên", "giá trị");
        let name = trial.0.clone();
        let backup = tempfile::tempdir().unwrap();
        let (saved, denied, errors) = clean_among(&[Thing::Key(Hive::User, name.clone())], backup.path(), "A/B: thử", &[], &Places::of_this_computer()).unwrap();
        assert!(!registry::exists(Hive::User, &name) && denied.is_empty() && errors.is_empty(), "{errors:?}");
        let file = saved.unwrap().0;
        assert_eq!(file.file_name().unwrap(), "A_B_ thử.reg");
        assert!(std::process::Command::new("reg").arg("import").arg(&file).output().unwrap().status.success());
        assert_eq!(Key::open(Hive::User, &name).unwrap().text("tên").as_deref(), Some("giá trị"));
    }

    #[test]
    fn only_entries_whose_program_is_gone_are_cleaned() {
        assert!(gone(r"%SystemRoot%\System32\cmd.exe /c x").is_none() && gone(r"\??\C:\Windows\explorer.exe").is_none());
        assert!(gone("explorer.exe").is_none());
        let missing = tempfile::tempdir().unwrap().path().join("a b").join("x.exe");
        assert_eq!(gone(&format!("\"{}\" /tray", missing.display())), Some(missing));
        // Không còn mục đó, hoặc nó trỏ tới file vẫn có: danh sách đã cũ.
        let (places, all) = (Places::of_this_computer(), []);
        assert!(check(&Thing::Value(Hive::User, RUN[0].into(), "CtrlAltKit không có mục này".into()), &places, &all).is_err());
        for hive in Hive::ALL {
            for name in Key::open(hive, APP_PATHS).map(|k| k.subkeys()).unwrap_or_default() {
                let key = format!("{APP_PATHS}\\{name}");
                let there = app_path(hive, &key).is_none_or(|c| gone(&c).is_none());
                assert_eq!(check(&Thing::Key(hive, key.clone()), &places, &all).is_err(), there, "{key}");
            }
        }
    }

    #[test]
    fn a_changed_list_is_refused() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("a.json");
        let code = hand_over(&[Thing::Folder("C:\\Windows".into())], &file).unwrap();
        // Đúng mã nhưng chỗ không được phép.
        assert!(clean_from_file(&file, &code).is_err() && Path::new("C:\\Windows").is_dir());
        std::fs::write(&file, "[]").unwrap();
        assert!(clean_from_file(&file, &code).unwrap_err().to_string().contains("changed"));
        assert!(clean_from_file(&file, &digest(b"[]")).is_ok());
    }
}
