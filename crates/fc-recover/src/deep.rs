//! Quét sâu: PhotoRec đọc từng khối của ổ đĩa và nhận ra file theo nội dung. Nó là chương trình rời, tải riêng.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, PoisonError};

use alacritty_terminal::event::VoidListener;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::test::TermSize;
use alacritty_terminal::term::{Config, Term};
use alacritty_terminal::vte::ansi::Processor;
use anyhow::{Context, Result, bail};
use fc_model::lang::tr;

pub const PROGRAM: &str = if cfg!(windows) { "photorec_win.exe" } else { "photorec" };

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Pictures,
    Videos,
    Sounds,
    Documents,
    Archives,
    Everything,
}

impl Kind {
    pub const ALL: [Kind; 6] = [Kind::Pictures, Kind::Videos, Kind::Sounds, Kind::Documents, Kind::Archives, Kind::Everything];

    pub fn name(self) -> &'static str {
        match self {
            Kind::Pictures => tr("Pictures", "Ảnh"),
            Kind::Videos => tr("Videos", "Video"),
            Kind::Sounds => tr("Audio", "Âm thanh"),
            Kind::Documents => tr("Documents", "Tài liệu"),
            Kind::Archives => tr("Archives", "File nén"),
            Kind::Everything => tr("Every type PhotoRec knows", "Mọi loại PhotoRec biết"),
        }
    }

    /// Tên nhóm của PhotoRec. Một nhóm gồm nhiều đuôi: `tif` có cả DNG và CR2, `mov` có MP4 và HEIC, `zip` có DOCX.
    fn families(self) -> &'static [&'static str] {
        match self {
            Kind::Pictures => &["jpg", "png", "gif", "bmp", "tif", "psd", "mov", "riff", "raf", "crw", "orf", "rw2", "x3f", "mrw", "ico"],
            Kind::Videos => &["mov", "riff", "mkv", "mpg", "asf", "flv", "swf"],
            Kind::Sounds => &["mp3", "flac", "ogg", "mov", "riff", "asf", "au", "mid", "ape", "aif", "amr"],
            Kind::Documents => &["pdf", "zip", "doc", "txt"],
            Kind::Archives => &["zip", "rar", "7z", "gz", "bz2", "xz", "tar"],
            Kind::Everything => &[],
        }
    }
}

/// Câu lệnh cho PhotoRec. `all_space`: đọc cả chỗ đang có file, cho ổ hỏng hay vừa mất định dạng.
fn orders(kinds: &[Kind], all_space: bool) -> String {
    let mut orders = vec!["partition_none", "options", "paranoid", "keep_corrupted_file_no", "fileopt", "everything"];
    if kinds.contains(&Kind::Everything) {
        orders.push("enable");
    } else {
        orders.push("disable");
        let mut families: Vec<&str> = kinds.iter().flat_map(|k| k.families()).copied().collect();
        families.sort_unstable();
        families.dedup();
        orders.extend(families.into_iter().flat_map(|f| [f, "enable"]));
    }
    orders.push(if all_space { "wholespace" } else { "freespace" });
    orders.push("search");
    orders.join(",")
}

/// PhotoRec trên Windows chạy bằng Cygwin, không mở được tên vừa có dấu cách vừa có chữ có dấu.
/// Vì vậy file ảnh đĩa được mở sẵn ở đây rồi đưa qua đường nhập chuẩn. Ổ đĩa thật thì gọi thẳng tên.
fn source(device: &Path) -> Result<(PathBuf, Stdio)> {
    if !cfg!(windows) || device.to_string_lossy().starts_with(r"\\.\") {
        return Ok((device.to_owned(), Stdio::null()));
    }
    let image = std::fs::File::open(device).with_context(|| device.display().to_string())?;
    Ok(("/proc/self/fd/0".into(), image.into()))
}

pub struct Deep {
    child: Child,
    _tied: Option<fc_engine::platform::KillOnClose>,
    screen: Arc<Mutex<Term<VoidListener>>>,
    /// PhotoRec ghi vào `<tên>.1`, `<tên>.2`…
    target: PathBuf,
}

impl Deep {
    /// `folder`: nơi nhận file, chưa được có trước để không lẫn với lần quét khác.
    pub fn start(program: &Path, device: &Path, folder: &Path, kinds: &[Kind], all_space: bool) -> Result<Deep> {
        if kinds.is_empty() {
            bail!(tr("Choose at least one kind of file.", "Hãy chọn ít nhất một loại file."));
        }
        let (device, input) = source(device)?;
        std::fs::create_dir(folder).with_context(|| folder.display().to_string())?;
        let target = folder.join("photorec");
        let mut command = Command::new(program);
        // Tên tương đối với `folder`: PhotoRec không mở được đường dẫn đầy đủ có chữ có dấu.
        command.args(["/log", "/logname", "photorec.log", "/d", "photorec", "/cmd"]).arg(device).arg(orders(kinds, all_space));
        // Bảng mô tả màn hình nằm cạnh chương trình.
        command.env("TERM", "cygwin").env("TERMINFO", program.parent().unwrap_or(Path::new("."))).env("LINES", "25").env("COLUMNS", "80");
        // Khi không có quyền quản trị (đọc file ảnh đĩa) thì vẫn cứ chạy thay vì đòi quyền.
        command.env("__COMPAT_LAYER", "RunAsInvoker");
        command.current_dir(folder).stdin(input).stdout(Stdio::piped()).stderr(Stdio::null());
        let mut child = fc_engine::platform::run_quietly(&mut command).spawn().with_context(|| program.display().to_string())?;
        let tied = fc_engine::platform::KillOnClose::attach(&child);
        let screen = Arc::new(Mutex::new(Term::new(Config { scrolling_history: 0, ..Config::default() }, &TermSize::new(80, 25), VoidListener)));
        let mut output = child.stdout.take().context("stdout")?;
        let shared = screen.clone();
        std::thread::spawn(move || {
            let mut parser: Processor = Processor::new();
            let mut buffer = [0; 4096];
            while let Ok(read) = output.read(&mut buffer) {
                if read == 0 {
                    break;
                }
                parser.advance(&mut *shared.lock().unwrap_or_else(PoisonError::into_inner), &buffer[..read]);
            }
        });
        Ok(Deep { child, _tied: tied, screen, target })
    }

    /// Màn hình của PhotoRec, để lấy câu báo lỗi.
    fn lines(&self) -> Vec<String> {
        let screen = self.screen.lock().unwrap_or_else(PoisonError::into_inner);
        let grid = screen.grid();
        (0..grid.screen_lines()).map(|l| (0..grid.columns()).map(|c| grid[Line(l as i32)][Column(c)].c).collect::<String>().trim_end().to_owned()).collect()
    }

    /// Số byte nó đã đọc. Chữ báo tiến độ của PhotoRec nằm trong bộ đệm tới lúc xong nên không dùng được.
    #[cfg(windows)]
    pub fn read_bytes(&self) -> u64 {
        use std::os::windows::io::AsRawHandle;
        use windows::Win32::Foundation::HANDLE;
        use windows::Win32::System::Threading::{GetProcessIoCounters, IO_COUNTERS};
        let mut counters = IO_COUNTERS::default();
        let known = unsafe { GetProcessIoCounters(HANDLE(self.child.as_raw_handle()), &mut counters) };
        known.map_or(0, |()| counters.ReadTransferCount)
    }

    #[cfg(not(windows))]
    pub fn read_bytes(&self) -> u64 {
        0
    }

    /// Xong thì cho biết có chạy trọn hay không.
    pub fn finished(&mut self) -> Option<Result<()>> {
        match self.child.try_wait() {
            Ok(None) => None,
            Ok(Some(status)) if status.success() => Some(Ok(())),
            Ok(Some(status)) => {
                let said = self.lines().into_iter().filter(|l| !l.trim().is_empty()).next_back().unwrap_or_default();
                Some(Err(anyhow::anyhow!("PhotoRec: {} ({status})", said.trim())))
            }
            Err(error) => Some(Err(error.into())),
        }
    }

    /// Dừng; những file đã tìm thấy vẫn còn.
    pub fn stop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }

    /// Các file đã cứu được tới lúc này.
    pub fn files(&self) -> Vec<PathBuf> {
        rescued(&self.target)
    }

    /// Xếp file theo đuôi rồi bỏ các thư mục trống của PhotoRec; trả về số file.
    pub fn arrange(&mut self) -> usize {
        let files = self.files();
        let Some(root) = self.target.parent() else { return 0 };
        for file in &files {
            let kind = file.extension().map_or("other".into(), |e| e.to_string_lossy().to_ascii_lowercase());
            let folder = root.join(kind);
            let _ = std::fs::create_dir_all(&folder);
            let _ = std::fs::rename(file, crate::free_name(&folder.join(file.file_name().unwrap_or_default())));
        }
        for part in parts(&self.target) {
            // Báo cáo của PhotoRec, cho phần mềm điều tra số.
            let _ = std::fs::remove_file(part.join("report.xml"));
            let _ = std::fs::remove_dir(part);
        }
        files.len()
    }
}

impl Drop for Deep {
    fn drop(&mut self) {
        self.stop();
    }
}

fn parts(target: &Path) -> impl Iterator<Item = PathBuf> {
    (1..).map(move |n| PathBuf::from(format!("{}.{n}", target.display()))).take_while(|f| f.is_dir())
}

fn rescued(target: &Path) -> Vec<PathBuf> {
    let files = parts(target).filter_map(|f| std::fs::read_dir(f).ok()).flat_map(|f| f.flatten());
    files.filter(|f| f.file_type().is_ok_and(|t| t.is_file()) && f.file_name() != "report.xml").map(|f| f.path()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn orders_and_paths() {
        assert_eq!(orders(&[Kind::Archives, Kind::Documents], false), "partition_none,options,paranoid,keep_corrupted_file_no,fileopt,everything,disable,7z,enable,bz2,enable,doc,enable,gz,enable,pdf,enable,rar,enable,tar,enable,txt,enable,xz,enable,zip,enable,freespace,search");
        assert!(orders(&[Kind::Pictures, Kind::Everything], true).ends_with("everything,enable,wholespace,search"));
        #[cfg(windows)]
        assert_eq!(source(Path::new(r"\\.\E:")).unwrap().0, Path::new(r"\\.\E:"));
    }
}
