//! Thư mục tự làm việc: theo dõi các thư mục đã chọn, có file mới thì chạy quy trình hay preset của nó.
//!
//! Chạy trong chương trình nền. Mỗi việc là một tiến trình con để lỗi của một file không kéo theo cả chương trình.

use std::collections::{BTreeMap, HashMap};
use std::fs::{File, OpenOptions};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use fc_model::paths::extension_of;
use fc_model::settings::user_settings_path;
use fc_model::watch::{Watch, Work};
use fc_model::{Category, Settings, lang::tr};
use fc_tools::output;
use serde::{Deserialize, Serialize};

/// Nhịp xem thư mục. Hỏi định kỳ thay vì đợi Windows báo, vì ổ mạng và Google Drive thường không báo.
const EVERY: Duration = Duration::from_secs(2);
/// File phải đứng yên chừng này mới coi là đã chép xong.
const STILL: Duration = Duration::from_secs(3);
/// Ảnh làm mỗi lượt vài chục file để chỉ nạp mô hình AI một lần.
const PICTURES_AT_ONCE: usize = 20;
const RECENT: usize = 50;

static STOP: AtomicBool = AtomicBool::new(false);
static WORKER: Mutex<Option<JoinHandle<()>>> = Mutex::new(None);

/// Dấu vết của một file đã biết: đổi nội dung thì làm lại.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
struct Mark {
    size: u64,
    /// Mili giây tính từ 1970.
    modified: u64,
}

impl Mark {
    fn of(data: &std::fs::Metadata) -> Mark {
        Mark { size: data.len(), modified: milliseconds(data.modified().unwrap_or(UNIX_EPOCH)) }
    }
}

fn milliseconds(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

/// Một việc vừa làm, để người dùng xem lại.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Event {
    /// Mili giây tính từ 1970.
    pub time: u64,
    pub folder: String,
    /// Kết quả đã làm ra, hoặc file gốc khi hỏng.
    pub file: PathBuf,
    /// Rỗng nghĩa là xong.
    pub error: String,
}

/// `Watch.json`, cạnh file thiết lập.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Ledger {
    /// Thư mục rồi tới tên file đã biết.
    folders: BTreeMap<String, BTreeMap<String, Mark>>,
    /// Mới nhất đứng trước.
    pub recent: Vec<Event>,
}

/// Tiến trình con ghi lại việc nó đã làm (`--report`).
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Outcome {
    pub files: Vec<PathBuf>,
    pub failed: Vec<PathBuf>,
    pub errors: Vec<String>,
}

impl Outcome {
    pub fn save(&self, path: &Path) {
        if let Ok(text) = serde_json::to_vec(self) {
            let _ = std::fs::write(path, text);
        }
    }
}

fn beside_settings(name: &str) -> Option<PathBuf> {
    Some(user_settings_path()?.with_file_name(name))
}

impl Ledger {
    pub fn load() -> Ledger {
        beside_settings("Watch.json").and_then(|p| std::fs::read(p).ok()).and_then(|t| serde_json::from_slice(&t).ok()).unwrap_or_default()
    }

    fn save(&self) {
        let Some(path) = beside_settings("Watch.json") else { return };
        if let Ok(text) = serde_json::to_vec(self) {
            let temporary = path.with_extension("tmp");
            let _ = std::fs::write(&temporary, text).and_then(|_| std::fs::rename(&temporary, &path));
        }
    }

    fn add(&mut self, folder: &str, file: PathBuf, error: String) {
        self.recent.insert(0, Event { time: milliseconds(SystemTime::now()), folder: folder.to_owned(), file, error });
        self.recent.truncate(RECENT);
    }

    /// Bỏ các thư mục không còn theo dõi: bật lại sau này thì file đang có được coi là cũ.
    fn keep(&mut self, folders: &[&str]) -> bool {
        let before = self.folders.len();
        self.folders.retain(|f, _| folders.contains(&f.as_str()));
        self.folders.len() != before
    }

    /// File mới hoặc đã đổi trong lần xem này. Lần đầu thấy thư mục thì mọi file đều là cũ.
    fn compare(&mut self, folder: &str, listing: &BTreeMap<String, Mark>) -> Vec<String> {
        let Some(known) = self.folders.get_mut(folder) else {
            self.folders.insert(folder.to_owned(), listing.clone());
            return Vec::new();
        };
        let mut gone: Vec<Mark> = Vec::new();
        known.retain(|name, mark| {
            let here = listing.contains_key(name);
            if !here {
                gone.push(*mark);
            }
            here
        });
        let mut fresh = Vec::new();
        for (name, mark) in listing {
            if known.get(name) == Some(mark) {
                continue;
            }
            // Đổi tên một file đã biết thì nó vẫn là file cũ.
            if let Some(index) = gone.iter().position(|g| g == mark && !known.contains_key(name)) {
                gone.remove(index);
                known.insert(name.clone(), *mark);
                continue;
            }
            fresh.push(name.clone());
        }
        fresh
    }

    fn learn(&mut self, folder: &str, path: &Path) {
        let Ok(data) = std::fs::metadata(path) else { return };
        if let Some(known) = self.folders.get_mut(folder) {
            known.insert(output::name(path), Mark::of(&data));
        }
    }
}

/// File đang tải dở, file tạm của Office, file ẩn.
fn is_temporary(name: &str) -> bool {
    let lower = name.to_lowercase();
    lower.starts_with('.') || lower.starts_with("~$") || [".crdownload", ".part", ".partial", ".tmp", ".download", ".opdownload", ".!ut"].iter().any(|e| lower.ends_with(e))
}

fn list(folder: &Path) -> std::io::Result<BTreeMap<String, Mark>> {
    let mut found = BTreeMap::new();
    for entry in std::fs::read_dir(folder)?.flatten() {
        let Ok(data) = entry.metadata() else { continue };
        let Ok(name) = entry.file_name().into_string() else { continue };
        if data.is_file() && !is_temporary(&name) {
            found.insert(name, Mark::of(&data));
        }
    }
    Ok(found)
}

/// Không còn ai đang ghi vào file.
fn is_finished(path: &Path) -> bool {
    const FILE_SHARE_READ: u32 = 1;
    OpenOptions::new().read(true).share_mode(FILE_SHARE_READ).open(path).is_ok()
}

pub fn output_folder(watch: &Watch) -> PathBuf {
    if watch.output.trim().is_empty() { Path::new(&watch.folder).join("Results") } else { PathBuf::from(&watch.output) }
}

/// Điều khiến thư mục này chưa chạy được.
pub fn problem(watch: &Watch, settings: &Settings) -> Option<String> {
    if !Path::new(&watch.folder).is_dir() {
        return Some(tr("This folder does not exist.", "Thư mục này không tồn tại.").to_owned());
    }
    match &watch.work {
        Work::Preset(_) if !watch.work.exists(settings) => Some(tr("This preset no longer exists.", "Preset này không còn nữa.").to_owned()),
        Work::Preset(_) => None,
        Work::Recipe(name) => {
            let Some(recipe) = fc_model::recipe::find(&settings.recipes, name) else {
                return Some(tr("This recipe no longer exists.", "Quy trình này không còn nữa.").to_owned());
            };
            match fc_tools::recipe::questions(recipe) {
                Err(error) => return Some(format!("{error:#}")),
                Ok(questions) if !questions.is_empty() => {
                    return Some(format!("{}: {}", questions[0].label, tr("choose this file in the Recipes tab first", "hãy chọn file này ở trang Quy trình trước")));
                }
                _ => {}
            }
            let missing = fc_tools::recipe::missing_components(recipe);
            let names: Vec<_> = missing.iter().map(|c| c.name()).collect();
            (!names.is_empty()).then(|| format!("{}: {}", tr("Download in the Components tab first", "Cần tải ở trang Thành phần trước"), names.join(", ")))
        }
    }
}

struct Watcher {
    settings: Settings,
    modified: Option<SystemTime>,
    ledger: Ledger,
    /// File đang chờ đứng yên.
    waiting: HashMap<PathBuf, (Mark, Instant)>,
}

impl Watcher {
    fn new() -> Watcher {
        Watcher { settings: Settings::defaults(), modified: None, ledger: Ledger::load(), waiting: HashMap::new() }
    }

    fn reload(&mut self) {
        let modified = user_settings_path().and_then(|p| std::fs::metadata(p).ok()).and_then(|d| d.modified().ok());
        if modified == self.modified {
            return;
        }
        // Đang được ghi dở thì giữ bản cũ, lượt sau đọc lại.
        if let Ok(settings) = Settings::load() {
            self.settings = settings;
            self.modified = modified;
        }
    }

    fn round(&mut self) {
        self.reload();
        let watches: Vec<Watch> = self.settings.watches.iter().filter(|w| w.enabled).cloned().collect();
        let folders: Vec<&str> = watches.iter().map(|w| w.folder.as_str()).collect();
        let mut changed = self.ledger.keep(&folders);
        for watch in &watches {
            if STOP.load(Ordering::Relaxed) {
                break;
            }
            let folder = Path::new(&watch.folder);
            // Ổ đĩa rời đang rút ra: để yên, cắm lại thì làm tiếp.
            let Ok(listing) = list(folder) else { continue };
            let before = self.ledger.folders.get(&watch.folder).cloned();
            let fresh = self.ledger.compare(&watch.folder, &listing);
            changed |= self.ledger.folders.get(&watch.folder) != before.as_ref();
            let usable: Vec<PathBuf> = fresh.iter().map(|n| folder.join(n)).filter(|p| watch.work.accepts(&self.settings, &extension_of(p))).collect();
            if usable.is_empty() || problem(watch, &self.settings).is_some() {
                continue;
            }
            let ready = self.ready(usable, &listing);
            for batch in batches(ready) {
                if STOP.load(Ordering::Relaxed) {
                    break;
                }
                self.work(watch, &batch);
                changed = false;
            }
        }
        if changed {
            self.ledger.save();
        }
    }

    /// Những file đã đứng yên đủ lâu.
    fn ready(&mut self, paths: Vec<PathBuf>, listing: &BTreeMap<String, Mark>) -> Vec<PathBuf> {
        let now = Instant::now();
        let mut ready = Vec::new();
        for path in paths {
            let Some(mark) = listing.get(&output::name(&path)).copied() else { continue };
            let since = match self.waiting.get(&path) {
                Some((known, since)) if *known == mark => *since,
                _ => {
                    self.waiting.insert(path.clone(), (mark, now));
                    now
                }
            };
            if mark.size > 0 && now - since >= STILL && is_finished(&path) {
                ready.push(path);
            }
        }
        ready
    }

    fn work(&mut self, watch: &Watch, files: &[PathBuf]) {
        let outcome = match run(watch, files) {
            Ok(Some(outcome)) => outcome,
            // Ứng dụng đang đóng: lần sau làm lại từ đầu.
            Ok(None) => return,
            Err(error) => Outcome { files: Vec::new(), failed: files.to_vec(), errors: vec![format!("{error:#}")] },
        };
        for file in files {
            self.waiting.remove(file);
            // Hỏng thì cũng coi như đã biết, không thử mãi một file lỗi.
            self.ledger.learn(&watch.folder, file);
            if let Some(index) = outcome.failed.iter().position(|f| f == file) {
                let name = output::name(file);
                let reason = outcome.errors.iter().find(|e| e.starts_with(&name)).or(outcome.errors.get(index)).or(outcome.errors.first());
                self.ledger.add(&watch.folder, file.clone(), reason.cloned().unwrap_or_else(|| tr("failed", "không làm được").to_owned()));
            } else if watch.move_originals && file.exists() {
                let folder = Path::new(&watch.folder).join(tr("Originals", "File gốc"));
                let target = output::unused(folder.join(output::name(file)));
                let _ = std::fs::create_dir_all(&folder).and_then(|_| std::fs::rename(file, target));
            }
        }
        // Kết quả rơi vào một thư mục đang theo dõi thì không phải là file mới, kẻo chạy vòng mãi.
        let folders: Vec<String> = self.ledger.folders.keys().cloned().collect();
        for made in &outcome.files {
            let parent = output::parent(made);
            if let Some(folder) = folders.iter().find(|f| Watch::same_folder(f, &parent.to_string_lossy())) {
                self.ledger.learn(folder, made);
            }
            self.ledger.add(&watch.folder, made.clone(), String::new());
        }
        self.ledger.save();
        let done = files.len() - outcome.failed.len().min(files.len());
        let mut text = format!("{}: {done} {}", watch.work.title(&self.settings), tr("files done", "file xong"));
        if !outcome.failed.is_empty() {
            text += &format!(", {} {}", outcome.failed.len(), tr("failed", "không làm được"));
        }
        fc_capture::tools::toast(&text, 3500);
    }
}

/// Ảnh đi cùng nhau; phim, nhạc, tài liệu đi từng file để có kết quả dần.
fn batches(files: Vec<PathBuf>) -> Vec<Vec<PathBuf>> {
    let (pictures, others): (Vec<_>, Vec<_>) = files.into_iter().partition(|f| matches!(Category::of(&extension_of(f)), Category::Image));
    pictures.chunks(PICTURES_AT_ONCE).map(<[_]>::to_vec).chain(others.into_iter().map(|f| vec![f])).collect()
}

/// `None` khi phải dừng giữa chừng.
fn run(watch: &Watch, files: &[PathBuf]) -> Result<Option<Outcome>> {
    const BELOW_NORMAL_PRIORITY_CLASS: u32 = 0x4000;
    let (kind, name) = match &watch.work {
        Work::Recipe(name) => ("--recipe", name),
        Work::Preset(name) => ("--conversion-preset", name),
    };
    let into = output_folder(watch);
    std::fs::create_dir_all(&into).with_context(|| format!("{} {}", tr("Cannot create", "Không tạo được"), into.display()))?;
    let temporary = |end: &str| std::env::temp_dir().join(format!("ctrlaltkit-watch-{}.{end}", std::process::id()));
    let (inputs, report) = (temporary("txt"), temporary("json"));
    let _ = std::fs::remove_file(&report);
    std::fs::write(&inputs, files.iter().map(|f| f.to_string_lossy()).collect::<Vec<_>>().join("\n"))?;
    let mut command = Command::new(std::env::current_exe()?);
    command.args([kind, name, "--no-window", "--output-folder"]).arg(&into).arg("--report").arg(&report).arg("--input-files-once").arg(&inputs);
    command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).creation_flags(BELOW_NORMAL_PRIORITY_CLASS);
    let mut child = command.spawn().context("cannot start Ctrl-Alt-Kit")?;
    while child.try_wait()?.is_none() {
        if STOP.load(Ordering::Relaxed) {
            abandon(&mut child, Path::new(&watch.folder));
            return Ok(None);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let text = std::fs::read(&report).context(tr("The work stopped unexpectedly.", "Việc bị dừng đột ngột."))?;
    let _ = std::fs::remove_file(&report);
    Ok(Some(serde_json::from_slice(&text)?))
}

/// Dừng tiến trình con và dọn thư mục tạm mà nó chưa kịp xoá.
fn abandon(child: &mut Child, folder: &Path) {
    let _ = child.kill();
    let _ = child.wait();
    let start = format!(".ctrlaltkit-{}-", child.id());
    for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        if entry.file_name().to_string_lossy().starts_with(&start) {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

/// Chỉ một tiến trình theo dõi cho mỗi bộ thiết lập. Windows tự xoá file khi tiến trình giữ nó kết thúc.
fn lock() -> Option<File> {
    const FILE_FLAG_DELETE_ON_CLOSE: u32 = 0x0400_0000;
    let path = beside_settings("Watch.lock")?;
    let _ = path.parent().map(std::fs::create_dir_all);
    OpenOptions::new().write(true).create(true).truncate(true).share_mode(0).custom_flags(FILE_FLAG_DELETE_ON_CLOSE).open(path).ok()
}

fn watch_until_stopped() {
    let mut held = None;
    let mut watcher = Watcher::new();
    while !STOP.load(Ordering::Relaxed) {
        if held.is_none() {
            held = lock();
            watcher.ledger = Ledger::load();
        }
        if held.is_some() {
            watcher.round();
        }
        let started = Instant::now();
        while started.elapsed() < EVERY && !STOP.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

/// Theo dõi ở luồng riêng của chương trình nền.
pub fn start() {
    if let Ok(mut worker) = WORKER.lock() {
        *worker = Some(std::thread::spawn(watch_until_stopped));
    }
}

/// Dừng hẳn trước khi chương trình nền thoát.
pub fn stop() {
    STOP.store(true, Ordering::Relaxed);
    if let Some(worker) = WORKER.lock().ok().and_then(|mut w| w.take()) {
        let _ = worker.join();
    }
}

/// `--watch`: theo dõi mà không có thanh chụp màn hình, cho tới khi bị đóng.
pub fn run_alone() -> std::process::ExitCode {
    watch_until_stopped();
    std::process::ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listing(files: &[(&str, u64)]) -> BTreeMap<String, Mark> {
        files.iter().map(|(name, size)| (name.to_string(), Mark { size: *size, modified: 7 })).collect()
    }

    #[test]
    fn only_new_files_are_fresh() {
        let mut ledger = Ledger::default();
        assert!(ledger.compare("d", &listing(&[("a.jpg", 1), ("b.jpg", 2)])).is_empty());
        assert_eq!(ledger.compare("d", &listing(&[("a.jpg", 1), ("b.jpg", 2), ("c.jpg", 3)])), ["c.jpg"]);
        // Chưa làm xong thì lần sau vẫn là file mới.
        assert_eq!(ledger.compare("d", &listing(&[("a.jpg", 1), ("b.jpg", 9), ("c.jpg", 3)])), ["b.jpg", "c.jpg"]);
        // Đổi tên file cũ thì không làm lại.
        assert_eq!(ledger.compare("d", &listing(&[("z.jpg", 1), ("c.jpg", 3)])), ["c.jpg"]);
        assert!(ledger.keep(&[]) && ledger.folders.is_empty());
    }

    #[test]
    fn unfinished_downloads_wait() {
        assert!(is_temporary("a.jpg.crdownload") && is_temporary("~$a.docx") && is_temporary(".x") && !is_temporary("a.jpg"));
        let files = ["a.jpg", "b.mp4", "c.png", "d.mp4"].map(PathBuf::from).to_vec();
        assert_eq!(batches(files), [vec![PathBuf::from("a.jpg"), "c.png".into()], vec!["b.mp4".into()], vec!["d.mp4".into()]]);
    }
}
