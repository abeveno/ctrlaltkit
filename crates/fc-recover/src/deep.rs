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

/// Các file của bản 7.2 mà thành phần "photorec" của fc-tools tải về. Đổi bản ở đó thì đổi cả ở đây.
#[cfg(windows)]
const FILES: [(&str, &str); 9] = [
    (PROGRAM, "d75b9a6ff60f91479085a578aca518abb1cd7405f24506a61afa2f7e222147bf"),
    ("cygewf-2.dll", "e904b5a3f55572fec2d08d222a6c1a54dd768bbb72e666f8eebffa0c68c19214"),
    ("cyggcc_s-seh-1.dll", "38425ee608500b6808bcfe4569ea7f6387a436e8b779979c9c3c045201b87260"),
    ("cygiconv-2.dll", "b5674bb002302ab874521499ca07edc30ace5a6beded599591743a2d9656a9cf"),
    ("cygjpeg-8.dll", "49c02ebeeb3d02ae5ef7760aba80b07f070e27100b7ac48fd5cd3fc77323df04"),
    ("cygncursesw-10.dll", "b2f0f7b56356244a4530934d95de622c58772b66bd356963ab345741a21d41a9"),
    ("cygwin1.dll", "52062be7ef8f14445a81a5dff3b3ac3c7b74466159fffd542b22a83af8ac6b86"),
    ("cygz.dll", "78d499f1d956edf00dd988c95f7f76174425c0fb47e3ddb56ba6af447f18f4f1"),
    ("63/cygwin", "1a9b75481dba09d8f73b9b13f39d52db026bfc7ae8eb4de1d250388756445dbc"),
];

/// Chép từng file sang `to`, chỉ ghi nội dung đã khớp mã.
#[cfg(windows)]
fn copy_checked(files: &[(&str, &str)], from: &Path, to: &Path) -> Result<()> {
    use sha2::Digest;
    for (name, sum) in files {
        let mut data = Vec::new();
        std::fs::File::open(from.join(name)).with_context(|| (*name).to_owned())?.take(64 << 20).read_to_end(&mut data)?;
        if sha2::Sha256::digest(&data).iter().map(|b| format!("{b:02x}")).collect::<String>() != *sum {
            bail!("{} {name}", tr("This file was changed after it was downloaded:", "File này đã bị đổi sau khi tải:"));
        }
        let path = to.join(name);
        std::fs::create_dir_all(path.parent().unwrap_or(to))?;
        std::fs::write(path, data)?;
    }
    Ok(())
}

/// Thư mục tạm mà chỉ quản trị viên ghi được. Bản tải về nằm trong thư mục của người dùng, nơi chương trình thường cũng
/// sửa được, nên không được chạy thẳng bằng quyền quản trị.
#[cfg(windows)]
struct Vault(PathBuf);

#[cfg(windows)]
impl Vault {
    fn new() -> Result<Vault> {
        use std::os::windows::ffi::OsStringExt;
        use windows::Win32::Foundation::{HLOCAL, LocalFree};
        use windows::Win32::Security::Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1};
        use windows::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
        use windows::Win32::Storage::FileSystem::CreateDirectoryW;
        use windows::Win32::System::SystemInformation::GetSystemWindowsDirectoryW;
        use windows::core::{HSTRING, w};
        let mut buffer = [0u16; 260];
        let length = unsafe { GetSystemWindowsDirectoryW(Some(&mut buffer)) } as usize;
        let windows = PathBuf::from(std::ffi::OsString::from_wide(buffer.get(..length).filter(|b| !b.is_empty()).context("GetSystemWindowsDirectoryW")?));
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        unsafe { ConvertStringSecurityDescriptorToSecurityDescriptorW(w!("O:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)"), SDDL_REVISION_1, &mut descriptor, None)? };
        let attributes = SECURITY_ATTRIBUTES { nLength: size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: descriptor.0, bInheritHandle: false.into() };
        // Tên đã có sẵn thì bước tạo báo lỗi, nên không bao giờ dùng phải thư mục do người khác dựng trước.
        let made = (1..=100).find_map(|n| {
            let folder = windows.join("Temp").join(format!("CtrlAltKit-PhotoRec-{}-{n}", std::process::id()));
            unsafe { CreateDirectoryW(&HSTRING::from(folder.as_path()), Some(&attributes)) }.is_ok().then_some(folder)
        });
        unsafe { LocalFree(Some(HLOCAL(descriptor.0))) };
        Ok(Vault(made.context("CreateDirectoryW")?))
    }

    /// Cygwin coi thư mục ngoài "bin" là gốc và đọc cài đặt ở đó, nên chương trình nằm sâu thêm một bậc.
    fn program(&self, from: &Path) -> Result<PathBuf> {
        let folder = self.0.join("bin");
        std::fs::create_dir(&folder)?;
        copy_checked(&FILES, from, &folder)?;
        Ok(folder.join(PROGRAM))
    }
}

#[cfg(windows)]
impl Drop for Vault {
    fn drop(&mut self) {
        // File của chương trình vừa dừng có thể còn bị giữ một chốc.
        for _ in 0..20 {
            if std::fs::remove_dir_all(&self.0).is_ok() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }
}

pub struct Deep {
    child: Child,
    /// Xoá sau khi `child` đã dừng.
    #[cfg(windows)]
    _vault: Option<Vault>,
    _tied: Option<fc_engine::platform::KillOnClose>,
    screen: Arc<Mutex<Term<VoidListener>>>,
    /// PhotoRec ghi vào `<tên>.1`, `<tên>.2`…
    target: PathBuf,
}

impl Deep {
    /// `folder`: nơi nhận file, chưa được có trước để không lẫn với lần quét khác. `elevated`: đang có quyền quản trị.
    pub fn start(program: &Path, device: &Path, folder: &Path, kinds: &[Kind], all_space: bool, elevated: bool) -> Result<Deep> {
        if kinds.is_empty() {
            bail!(tr("Choose at least one kind of file.", "Hãy chọn ít nhất một loại file."));
        }
        #[cfg(windows)]
        let vault = if elevated { Some(Vault::new()?) } else { None };
        #[cfg(windows)]
        let program = &match &vault {
            Some(vault) => vault.program(program.parent().context("photorec")?)?,
            None => program.to_owned(),
        };
        #[cfg(not(windows))]
        let _ = elevated;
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
        Ok(Deep { child, #[cfg(windows)] _vault: vault, _tied: tied, screen, target })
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

    #[cfg(windows)]
    #[test]
    fn only_untouched_files_are_copied() {
        let (from, to) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        std::fs::create_dir(from.path().join("63")).unwrap();
        std::fs::write(from.path().join("a.exe"), "abc").unwrap();
        std::fs::write(from.path().join("63").join("b"), "đổi").unwrap();
        let sum = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        copy_checked(&[("a.exe", sum)], from.path(), to.path()).unwrap();
        assert_eq!(std::fs::read(to.path().join("a.exe")).unwrap(), b"abc");
        assert!(copy_checked(&[("63/b", sum)], from.path(), to.path()).is_err() && !to.path().join("63").exists());
        // Bản thật, nếu có sẵn.
        if let Some(folder) = std::env::var_os("FC_PHOTOREC") {
            copy_checked(&FILES, Path::new(&folder), to.path()).unwrap();
            assert!(to.path().join("63").join("cygwin").is_file());
        }
    }

    #[test]
    fn orders_and_paths() {
        assert_eq!(orders(&[Kind::Archives, Kind::Documents], false), "partition_none,options,paranoid,keep_corrupted_file_no,fileopt,everything,disable,7z,enable,bz2,enable,doc,enable,gz,enable,pdf,enable,rar,enable,tar,enable,txt,enable,xz,enable,zip,enable,freespace,search");
        assert!(orders(&[Kind::Pictures, Kind::Everything], true).ends_with("everything,enable,wholespace,search"));
        #[cfg(windows)]
        assert_eq!(source(Path::new(r"\\.\E:")).unwrap().0, Path::new(r"\\.\E:"));
    }
}
