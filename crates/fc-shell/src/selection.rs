//! Đọc danh sách file đang chọn, nạp thiết lập và khởi chạy ứng dụng.

use std::ffi::OsString;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use fc_model::tools::Selection;
use fc_model::{Settings, settings};
use windows::Win32::Foundation::{E_FAIL, MAX_PATH};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::LibraryLoader::GetModuleFileNameW;
use windows::Win32::System::SystemServices::{SFGAO_FOLDER, SFGAO_STREAM};
use windows::Win32::UI::Shell::{IShellItem, IShellItemArray, SIGDN_FILESYSPATH};
use windows::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow;
use windows::core::{Error, Result};

/// Quá ngưỡng này thì truyền danh sách qua file (giới hạn dòng lệnh của Windows là 32767 ký tự).
const MAX_ARGUMENTS: usize = 8000;

pub fn paths(items: &IShellItemArray) -> Result<Vec<PathBuf>> {
    unsafe {
        let count = items.GetCount()?;
        let mut paths = Vec::with_capacity(count as usize);
        for index in 0..count {
            // Mục ảo (không có đường dẫn thật) được bỏ qua.
            paths.extend(path_of(&items.GetItemAt(index)?));
        }
        Ok(paths)
    }
}

/// Chọn cùng những thứ ấy thì kết quả như nhau, nên mỗi lần mở menu chỉ đọc danh sách một lần cho mọi mục.
#[derive(Default)]
pub struct Cache(Mutex<Option<(Mark, Selection)>>);

/// Số thứ được chọn cùng thứ đầu và thứ cuối: đủ để biết Explorer vừa hỏi với vùng chọn khác.
type Mark = (u32, Option<PathBuf>, Option<PathBuf>);

unsafe fn path_of(item: &IShellItem) -> Option<PathBuf> {
    unsafe {
        let name = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let path = PathBuf::from(OsString::from_wide(name.as_wide()));
        CoTaskMemFree(Some(name.0.cast()));
        Some(path)
    }
}

/// Explorer đã biết sẵn cái nào là thư mục; hỏi ổ đĩa thì ổ mạng chậm làm menu đứng lại. File nén cũng mang cờ thư mục, kèm cờ luồng dữ liệu.
unsafe fn is_folder(item: &IShellItem) -> bool {
    let flags = unsafe { item.GetAttributes(SFGAO_FOLDER | SFGAO_STREAM) }.unwrap_or_default();
    flags & SFGAO_FOLDER == SFGAO_FOLDER && flags & SFGAO_STREAM != SFGAO_STREAM
}

impl Cache {
    /// `fresh`: đọc lại từ đầu, dùng cho mục gốc vì mỗi lần mở menu nó được hỏi trước.
    pub fn read(&self, items: &IShellItemArray, fresh: bool) -> Result<Selection> {
        unsafe {
            let count = items.GetCount()?;
            let at = |index: u32| if index < count { items.GetItemAt(index).ok().and_then(|i| path_of(&i)) } else { None };
            let mark = (count, at(0), at(count.wrapping_sub(1)));
            let mut cache = self.0.lock().unwrap_or_else(|e| e.into_inner());
            if let Some((_, selection)) = cache.as_ref().filter(|(known, _)| !fresh && *known == mark) {
                return Ok(selection.clone());
            }
            let mut found = Vec::with_capacity(count as usize);
            for index in 0..count {
                let item = items.GetItemAt(index)?;
                if let Some(path) = path_of(&item) {
                    let folder = is_folder(&item);
                    found.push((path, folder));
                }
            }
            let selection = Selection::of_known(found);
            *cache = Some((mark, selection.clone()));
            Ok(selection)
        }
    }
}

type Key = Option<(PathBuf, SystemTime)>;

/// Chỉ đọc lại XML khi file thay đổi, nên mở menu lần sau gần như tức thì.
pub fn load_settings() -> Arc<Settings> {
    static CACHE: Mutex<Option<(Key, Arc<Settings>)>> = Mutex::new(None);

    if let Some(folder) = application_path().ok().as_deref().and_then(Path::parent) {
        settings::set_program_folder(folder);
    }
    let key: Key = [settings::user_settings_path(), settings::legacy_settings_path()]
        .into_iter()
        .flatten()
        .find_map(|path| {
            let modified = std::fs::metadata(&path).ok()?.modified().ok()?;
            Some((path, modified))
        });
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((cached_key, settings)) = &*cache {
        if *cached_key == key {
            return Arc::clone(settings);
        }
    }
    let settings = Arc::new(Settings::load().unwrap_or_else(|_| Settings::defaults()));
    *cache = Some((key, Arc::clone(&settings)));
    settings
}

/// `CtrlAltKit.exe` luôn nằm cạnh DLL này.
pub fn application_path() -> Result<PathBuf> {
    let mut buffer = vec![0u16; MAX_PATH as usize];
    loop {
        let length = unsafe { GetModuleFileNameW(Some(crate::module()), &mut buffer) } as usize;
        if length == 0 {
            return Err(Error::from_win32());
        }
        if length < buffer.len() {
            let dll = PathBuf::from(OsString::from_wide(&buffer[..length]));
            return Ok(dll.with_file_name("CtrlAltKit.exe"));
        }
        buffer.resize(buffer.len() * 2, 0);
    }
}

pub fn launch(arguments: &[OsString]) -> Result<()> {
    let child = Command::new(application_path()?)
        .args(arguments)
        .spawn()
        .map_err(|e| Error::new(E_FAIL, e.to_string()))?;
    // Cho phép cửa sổ mới hiện lên trên Explorer.
    unsafe {
        let _ = AllowSetForegroundWindow(child.id());
    }
    Ok(())
}

/// Thêm danh sách file vào sau `options`.
pub fn file_arguments(options: &[&str], files: &[PathBuf]) -> std::io::Result<Vec<OsString>> {
    let mut arguments: Vec<OsString> = options.iter().map(OsString::from).collect();
    let length: usize = files.iter().map(|f| f.as_os_str().encode_wide().count() + 3).sum();
    if length < MAX_ARGUMENTS {
        arguments.extend(files.iter().map(|f| f.clone().into_os_string()));
        return Ok(arguments);
    }
    let list = write_list(files)?;
    // Ứng dụng tự xoá file danh sách sau khi đọc.
    arguments.extend(["--input-files-once".into(), list.into_os_string()]);
    Ok(arguments)
}

fn write_list(files: &[PathBuf]) -> std::io::Result<PathBuf> {
    let mut content = String::new();
    for file in files {
        content.push_str(&file.to_string_lossy());
        content.push('\n');
    }
    let stamp = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let path = std::env::temp_dir().join(format!("fileconverter-list-{}-{stamp}.txt", std::process::id()));
    write_new(&path, &content)?;
    Ok(path)
}

fn write_new(path: &Path, content: &str) -> std::io::Result<()> {
    use std::io::Write;
    std::fs::File::options().write(true).create_new(true).open(path)?.write_all(content.as_bytes())
}
