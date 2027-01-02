//! Phân tích dòng lệnh, giữ tương thích với bản .NET.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use fc_capture::config::Mode;
use fc_cut::export::CutMode;
use fc_model::menu::Group;

pub const USAGE: &str = "\
Usage:
  CtrlAltKit.exe                                       open the main window
  CtrlAltKit.exe --open <files>                        open the main window with these files
  CtrlAltKit.exe --conversion-preset <name> <files>    convert files
  CtrlAltKit.exe --command [files]                     open the command box: type what to do
  CtrlAltKit.exe --menu <chosen|formats|tools|general> <files>
                                                       open that part of the right-click menu at the mouse pointer
  CtrlAltKit.exe --settings                            edit presets
  CtrlAltKit.exe --view <files or folder>              open the viewer
  CtrlAltKit.exe --table [file.csv]                    view and edit a CSV or TSV table
  CtrlAltKit.exe --text [files] [--line <n>]           edit text and code
  CtrlAltKit.exe --files [left] [right]                open the two-pane file manager
  CtrlAltKit.exe --files sftp://<user>@<host>          open a server in it (sftp, ftp, ftps, ftpes)
  CtrlAltKit.exe --ssh [<user>@<host>]                 open a terminal on a server (ssh, telnet://, raw://)
  CtrlAltKit.exe --recover [E: or disk image] [--deep] bring deleted files back
  CtrlAltKit.exe --uninstall [name or file]            remove apps and what they leave behind
  CtrlAltKit.exe --vpn [profile.ovpn|profile.conf]     connect through OpenVPN, WireGuard or Surfshark
  CtrlAltKit.exe --capture                             show the capture toolbar
  CtrlAltKit.exe --capture-now <mode>                  capture once (region, object, active-window,
                                                     full-screen, scrolling, freehand, fixed, text...)
  CtrlAltKit.exe --edit <pictures>                     open the image editor
  CtrlAltKit.exe --recorder                            open the screen recorder
  CtrlAltKit.exe --edit-video <file>                   open the video editor
  CtrlAltKit.exe --cut <files>                         cut without re-encoding (video, audio or .llc project)
  CtrlAltKit.exe --cut <file> --segments <list> --no-window
                                                     export the segments of a list (csv, llc, srt...)
  CtrlAltKit.exe --merge <files>                       merge files without re-encoding
  CtrlAltKit.exe --merge <files> --output <file> --no-window
  CtrlAltKit.exe --tool <id> <files or folders>        open a tool (see --list-tools)
  CtrlAltKit.exe --recipe <name> <files>               run a recipe: several tools, one after the other
  CtrlAltKit.exe --tool <id> <files> --option <name>=<value> --no-window
                                                     run it right away; repeat --option as needed

Options:
  --input-files <list.txt>      read input files from a UTF-8 text file, one per line
  --output-folder <folder>      with --conversion-preset: put the results in this folder
  --no-window                   convert without a window and print the results
  --cut-mode <mode>             with --cut --no-window: keyframe (default), normal or smart
  --merge-segments              with --cut --no-window: write one file with every segment
  --list-presets                print the preset names
  --list-recipes                print the recipes and their steps
  --recipes                     open Settings > Recipes
  --list-tools                  print the tools and their options
  --rename <files or folders>   rename many files at once, with a preview
  --typing                      typing tool: Vietnamese, Korean, Japanese, Chinese, accents
  --keyboard                    change keys and make your own shortcuts
  --awake                       keep the computer awake
  --keep-awake <how>            on, off, toggle or a number of minutes
  --service                     run the background program for typing, keys and keep-awake
  --about                       version, updates, project page
  --watch-folders               choose the folders that work by themselves
  --watch                       watch those folders without the capture toolbar
  --capture-settings            capture and recording settings
  --record [--start-at HH:MM]   record right away with the saved settings
  --default-apps                choose the file types that open in the viewer
  --forget-file-types           give those file types back
  --components                  open Settings > Components (AI models to download or remove)
  --list-components             print the components and whether they are installed
  --install-component <id>      download a component
  --remove-component <id>       delete a component
  --register-shell-extension    add the Explorer context menu for the current user
  --register-shell-extension --top-level
                                also show it in the first Windows 11 menu (asks for administrator)
  --exit-capture                close the capture toolbar
  --exit-service                close the background program for keys and keep-awake
  --exit-vpn                    disconnect the VPN and close its parts
  --unregister-shell-extension  remove the Explorer context menu
  --check-update                print the latest released version
  --version, --help";

#[derive(Debug, PartialEq)]
pub enum Action {
    /// Cửa sổ chính, có sẵn các file này.
    Home(Vec<PathBuf>),
    /// Cửa sổ chính, mở lại sau khi tự cập nhật.
    Updated,
    /// Ô gõ điều muốn làm. `ask`: lấy file đang chọn ở cửa sổ phía trước.
    Command { files: Vec<PathBuf>, ask: bool },
    /// Mở một nhóm của menu chuột phải ngay ở con trỏ.
    Menu { group: Group, files: Vec<PathBuf> },
    Settings,
    /// Thư mục tự làm việc, trong cài đặt.
    WatchFolders,
    /// Trang bộ gõ.
    Typing,
    /// Trang đổi phím và phím tắt.
    Keyboard,
    /// Trang giữ máy thức.
    Awake,
    /// Bật, tắt giữ máy thức mà không mở cửa sổ.
    KeepAwake(String),
    /// Chương trình nền của hai trang trên.
    Service,
    ExitService,
    About,
    /// Đổi tên hàng loạt. Không có file thì hỏi Explorer đang chọn gì.
    Rename(Vec<PathBuf>),
    /// Theo dõi các thư mục đó mà không có thanh chụp màn hình.
    Watch,
    /// Trang chọn loại file mở bằng trình xem khi bấm đúp.
    DefaultApps,
    /// Trả lại mọi loại file đã nhận, khi gỡ cài đặt.
    ForgetFileTypes,
    View(Vec<PathBuf>),
    /// Sửa bảng CSV; không có file thì bắt đầu bảng trống.
    Table(Option<PathBuf>),
    /// Soạn thảo chữ và mã; `line` là dòng cần tới, tính từ 1.
    Text { files: Vec<PathBuf>, line: Option<usize> },
    /// Phần ghi file cần quyền quản trị của trình soạn thảo.
    #[cfg(windows)]
    PutFile { from: PathBuf, to: PathBuf, code: String },
    /// Thư mục (hoặc file cần chỉ vào) của khung trái và khung phải.
    Files(Vec<PathBuf>),
    /// Cửa sổ dòng lệnh: "server:mã" của tài khoản đã lưu, địa chỉ, hoặc danh sách máy chủ.
    Ssh(Option<String>),
    /// Khôi phục file đã xoá; có ổ đĩa ("E:") hoặc file ảnh đĩa thì quét luôn.
    #[cfg(windows)]
    Recover { source: Option<PathBuf>, deep: bool },
    /// Gỡ ứng dụng; có tên hoặc file của ứng dụng thì chỉ sẵn vào nó.
    #[cfg(windows)]
    Uninstall(Option<PathBuf>),
    Vpn(Vec<PathBuf>),
    /// Ba việc nội bộ của VPN; hai việc đầu cần quyền quản trị.
    VpnService { sid: String, downloads: PathBuf, language: String },
    VpnRemove,
    VpnTray,
    ExitVpn,
    /// Phần dọn cần quyền quản trị: file danh sách và mã kiểm của nó.
    #[cfg(windows)]
    CleanLeftovers { list: PathBuf, code: String },
    Convert { preset: String, files: Vec<PathBuf>, folder: Option<PathBuf> },
    ListPresets,
    Capture { background: bool },
    CaptureNow(Mode),
    CaptureSettings,
    Edit { files: Vec<PathBuf>, captured: bool, title: String },
    EditVideo(PathBuf),
    /// Không có `segments` thì mở cửa sổ.
    Cut { files: Vec<PathBuf>, segments: Option<PathBuf>, mode: CutMode, merge: bool },
    Merge { files: Vec<PathBuf>, output: Option<PathBuf> },
    Tool { id: String, files: Vec<PathBuf>, values: Vec<(String, String)> },
    ListTools,
    Recipe { name: String, files: Vec<PathBuf>, folder: Option<PathBuf> },
    ListRecipes,
    /// Trang tạo và sửa quy trình.
    Recipes,
    Components,
    ListComponents,
    InstallComponent(String),
    RemoveComponent(String),
    Pin { file: PathBuf, title: String },
    Recorder,
    Record { start_at: Option<(u16, u16)> },
    RegisterShell { top_level: bool },
    UnregisterShell,
    InstallMenuPackage,
    ExitCapture,
    CheckUpdate,
    Version,
    Help,
}

#[derive(Debug, PartialEq)]
pub struct Options {
    pub action: Action,
    pub no_window: bool,
    /// Ghi kết quả ra file này, cho thư mục tự làm việc.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub report: Option<PathBuf>,
}

pub fn parse(arguments: impl IntoIterator<Item = OsString>) -> Result<Options> {
    let mut arguments = arguments.into_iter();
    let mut files = Vec::new();
    let mut preset = None;
    let mut no_window = false;
    let mut action = None;
    let mut title = String::new();
    let mut background = false;
    let mut start_at = None;
    let mut top_level = false;
    let mut text_line = None;
    #[cfg(windows)]
    let mut deep = false;
    let mut segments = None;
    let mut output = None;
    let mut folder = None;
    let mut cut_mode = CutMode::Keyframe;
    let mut merge_segments = false;
    let mut values = Vec::new();
    let mut ask = true;
    let mut report = None;

    while let Some(argument) = arguments.next() {
        let Some(option) = argument.to_str().and_then(|a| a.strip_prefix("--")) else {
            if !argument.is_empty() {
                files.push(crate::launch::composed(Path::new(&argument)));
            }
            continue;
        };
        let mut value = || arguments.next().with_context(|| format!("--{option} needs a value"));
        match option.to_ascii_lowercase().as_str() {
            "conversion-preset" => preset = Some(value()?.to_string_lossy().into_owned()),
            "input-files" => files.extend(read_list(Path::new(&value()?))?),
            // Menu chuột phải dùng khi chọn quá nhiều file; danh sách tạm được xoá sau khi đọc.
            "input-files-once" => {
                let list = PathBuf::from(value()?);
                files.extend(read_list(&list)?);
                let _ = std::fs::remove_file(list);
            }
            "no-window" => no_window = true,
            "title" => title = value()?.to_string_lossy().into_owned(),
            "background" => background = true,
            "start-at" => start_at = Some(parse_time(&value()?.to_string_lossy())?),
            "capture" => action = Some(Action::Capture { background: false }),
            "capture-now" => {
                let key = value()?;
                let mode = key.to_str().and_then(Mode::from_key).with_context(|| format!("unknown capture mode {}", key.to_string_lossy()))?;
                action = Some(Action::CaptureNow(mode));
            }
            "capture-settings" => action = Some(Action::CaptureSettings),
            "updated" => action = Some(Action::Updated),
            "open" => action = Some(Action::Home(Vec::new())),
            "command" => action = Some(Action::Command { files: Vec::new(), ask: true }),
            "menu" => {
                let key = value()?;
                let group = key.to_str().and_then(Group::from_key).with_context(|| format!("unknown menu {}", key.to_string_lossy()))?;
                action = Some(Action::Menu { group, files: Vec::new() });
            }
            // Chỉ dùng thứ đang có trong clipboard.
            "clipboard" => ask = false,
            "watch-folders" => action = Some(Action::WatchFolders),
            "watch" => action = Some(Action::Watch),
            "typing" => action = Some(Action::Typing),
            "keyboard" => action = Some(Action::Keyboard),
            "awake" => action = Some(Action::Awake),
            "keep-awake" => action = Some(Action::KeepAwake(value()?.to_string_lossy().to_ascii_lowercase())),
            "service" => action = Some(Action::Service),
            "exit-service" => action = Some(Action::ExitService),
            "about" => action = Some(Action::About),
            "rename" => action = Some(Action::Rename(Vec::new())),
            // Ghi lại kết quả để chương trình gọi nó đọc.
            "report" => report = Some(PathBuf::from(value()?)),
            "view" => action = Some(Action::View(Vec::new())),
            "table" => action = Some(Action::Table(None)),
            "text" => action = Some(Action::Text { files: Vec::new(), line: None }),
            "line" => text_line = value()?.to_string_lossy().parse().ok(),
            #[cfg(windows)]
            "put-file" => action = Some(Action::PutFile { from: value()?.into(), to: value()?.into(), code: value()?.to_string_lossy().into_owned() }),
            "files" => action = Some(Action::Files(Vec::new())),
            "ssh" => action = Some(Action::Ssh(None)),
            #[cfg(windows)]
            "recover" => action = Some(Action::Recover { source: None, deep: false }),
            #[cfg(windows)]
            "deep" => deep = true,
            #[cfg(windows)]
            "uninstall" => action = Some(Action::Uninstall(None)),
            "vpn" => action = Some(Action::Vpn(Vec::new())),
            "vpn-service" => action = Some(Action::VpnService { sid: value()?.to_string_lossy().into_owned(), downloads: value()?.into(), language: value()?.to_string_lossy().into_owned() }),
            "vpn-remove" => action = Some(Action::VpnRemove),
            "exit-vpn" => action = Some(Action::ExitVpn),
            "vpn-tray" => action = Some(Action::VpnTray),
            #[cfg(windows)]
            "clean-leftovers" => action = Some(Action::CleanLeftovers { list: value()?.into(), code: value()?.to_string_lossy().into_owned() }),
            "edit" | "edit-captured" => action = Some(Action::Edit { files: Vec::new(), captured: option == "edit-captured", title: String::new() }),
            "cut" => action = Some(Action::Cut { files: Vec::new(), segments: None, mode: cut_mode, merge: false }),
            "merge" => action = Some(Action::Merge { files: Vec::new(), output: None }),
            "tool" => action = Some(Action::Tool { id: value()?.to_string_lossy().into_owned(), files: Vec::new(), values: Vec::new() }),
            "recipe" => action = Some(Action::Recipe { name: value()?.to_string_lossy().into_owned(), files: Vec::new(), folder: None }),
            "list-recipes" => action = Some(Action::ListRecipes),
            "recipes" => action = Some(Action::Recipes),
            "option" => {
                let text = value()?.to_string_lossy().into_owned();
                let (name, value) = text.split_once('=').with_context(|| format!("--option {text} is not <name>=<value>"))?;
                values.push((name.trim().to_owned(), value.to_owned()));
            }
            "components" => action = Some(Action::Components),
            "list-components" => action = Some(Action::ListComponents),
            "install-component" => action = Some(Action::InstallComponent(value()?.to_string_lossy().into_owned())),
            "remove-component" => action = Some(Action::RemoveComponent(value()?.to_string_lossy().into_owned())),
            "list-tools" => action = Some(Action::ListTools),
            "segments" => segments = Some(PathBuf::from(value()?)),
            "output" => output = Some(PathBuf::from(value()?)),
            "output-folder" => folder = Some(PathBuf::from(value()?)),
            "merge-segments" => merge_segments = true,
            "cut-mode" => {
                cut_mode = match value()?.to_string_lossy().to_ascii_lowercase().as_str() {
                    "keyframe" => CutMode::Keyframe,
                    "normal" => CutMode::Normal,
                    "smart" => CutMode::Smart,
                    other => bail!("unknown cut mode {other}"),
                }
            }
            "edit-video" => action = Some(Action::EditVideo(value()?.into())),
            "pin" => action = Some(Action::Pin { file: value()?.into(), title: String::new() }),
            "recorder" => action = Some(Action::Recorder),
            "record" => action = Some(Action::Record { start_at: None }),
            "settings" => action = Some(Action::Settings),
            "default-apps" => action = Some(Action::DefaultApps),
            "forget-file-types" => action = Some(Action::ForgetFileTypes),
            "list-presets" => action = Some(Action::ListPresets),
            "register-shell-extension" => action = Some(Action::RegisterShell { top_level: false }),
            "top-level" => top_level = true,
            "install-menu-package" => action = Some(Action::InstallMenuPackage),
            "exit-capture" => action = Some(Action::ExitCapture),
            "unregister-shell-extension" => action = Some(Action::UnregisterShell),
            "check-update" => action = Some(Action::CheckUpdate),
            "version" => action = Some(Action::Version),
            "help" => action = Some(Action::Help),
            _ => bail!("unknown option --{option}"),
        }
    }

    let action = match (action, preset) {
        (Some(Action::RegisterShell { .. }), _) => Action::RegisterShell { top_level },
        (Some(Action::Capture { .. }), _) => Action::Capture { background },
        (Some(Action::Home(_)), _) => Action::Home(files),
        (Some(Action::Command { .. }), _) => Action::Command { files, ask },
        (Some(Action::Menu { .. }), _) if files.is_empty() => bail!("no input file"),
        (Some(Action::Menu { group, .. }), _) => Action::Menu { group, files },
        (Some(Action::View(_)), _) => Action::View(files),
        (Some(Action::Table(_)), _) => Action::Table(files.into_iter().next()),
        (Some(Action::Text { .. }), _) => Action::Text { files, line: text_line },
        (Some(Action::Files(_)), _) => Action::Files(files),
        #[cfg(windows)]
        (Some(Action::Recover { .. }), _) => Action::Recover { source: files.into_iter().next(), deep },
        #[cfg(windows)]
        (Some(Action::Uninstall(_)), _) => Action::Uninstall(files.into_iter().next()),
        (Some(Action::Vpn(_)), _) => Action::Vpn(files),
        (Some(Action::Ssh(_)), _) => Action::Ssh(files.into_iter().next().map(|f| f.to_string_lossy().into_owned())),
        (Some(Action::Rename(_)), _) => Action::Rename(files),
        (Some(Action::Edit { captured, .. }), _) => Action::Edit { files, captured, title },
        (Some(Action::Cut { .. }), _) if no_window && files.len() != 1 => bail!("--cut --no-window needs exactly one file"),
        (Some(Action::Cut { .. }), _) => Action::Cut { files, segments, mode: cut_mode, merge: merge_segments },
        (Some(Action::Merge { .. }), _) if no_window && (files.len() < 2 || output.is_none()) => bail!("--merge --no-window needs --output and at least two files"),
        (Some(Action::Merge { .. }), _) => Action::Merge { files, output },
        (Some(Action::Tool { id, .. }), _) if fc_model::tools::find(&id).is_none() => {
            let close = fc_model::closest(&id, fc_model::tools::available().map(|t| t.id.to_owned()));
            bail!("unknown tool {id}{}", did_you_mean(&close, "--list-tools"))
        }
        (Some(Action::Tool { .. } | Action::Recipe { .. }), _) if files.is_empty() => bail!("no input file"),
        (Some(Action::Recipe { name, .. }), _) => Action::Recipe { name, files, folder },
        (Some(Action::Tool { id, .. }), _) => Action::Tool { id, files, values },
        (Some(Action::Pin { file, .. }), _) => Action::Pin { file, title },
        (Some(Action::Record { .. }), _) => Action::Record { start_at },
        (Some(action), _) => action,
        (None, Some(_)) if files.is_empty() => bail!("no input file"),
        (None, Some(preset)) => Action::Convert { preset, files, folder },
        (None, None) if files.is_empty() => Action::Home(files),
        (None, None) => bail!("--conversion-preset is required to convert files"),
    };
    Ok(Options { action, no_window, report })
}

pub fn did_you_mean(names: &[String], list: &str) -> String {
    if names.is_empty() { format!(" (see {list})") } else { format!(". Did you mean: {}? (see {list})", names.join(", ")) }
}

fn parse_time(text: &str) -> Result<(u16, u16)> {
    let time = text.split_once(':').and_then(|(h, m)| Some((h.trim().parse().ok()?, m.trim().parse().ok()?)));
    time.filter(|(h, m)| *h < 24 && *m < 60).with_context(|| format!("{text} is not a time (HH:MM)"))
}

fn read_list(path: &Path) -> Result<Vec<PathBuf>> {
    let content = std::fs::read_to_string(path).with_context(|| format!("cannot read {}", path.display()))?;
    Ok(content
        .trim_start_matches('\u{feff}')
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(PathBuf::from)
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(arguments: &[&str]) -> Result<Options> {
        parse(arguments.iter().map(OsString::from))
    }

    #[test]
    fn conversions() {
        let options = run(&["--conversion-preset", "To Mp3", "a.wav", "--no-window", "b c.wav"]).unwrap();
        assert!(options.no_window);
        assert_eq!(
            options.action,
            Action::Convert { preset: "To Mp3".into(), files: vec!["a.wav".into(), "b c.wav".into()], folder: None }
        );
        let expected = Action::Convert { preset: "x".into(), files: vec!["a.wav".into()], folder: Some("D:\\ra".into()) };
        assert_eq!(run(&["--conversion-preset", "x", "a.wav", "--output-folder", "D:\\ra"]).unwrap().action, expected);
        assert_eq!(run(&[]).unwrap().action, Action::Home(vec![]));
        assert_eq!(run(&["--open", "a.wav", "b"]).unwrap().action, Action::Home(vec!["a.wav".into(), "b".into()]));
        assert_eq!(run(&["--view", "a.wav", "b"]).unwrap().action, Action::View(vec!["a.wav".into(), "b".into()]));
        assert_eq!(run(&["--command", "a.wav"]).unwrap().action, Action::Command { files: vec!["a.wav".into()], ask: true });
        assert_eq!(run(&["--menu", "tools", "a.wav"]).unwrap().action, Action::Menu { group: Group::Tools, files: vec!["a.wav".into()] });
        assert!(run(&["--menu", "tools"]).is_err() && run(&["--menu", "x", "a.wav"]).is_err());
        assert_eq!(run(&["--files"]).unwrap().action, Action::Files(vec![]));
        assert_eq!(run(&["--text", "a.rs", "--line", "12"]).unwrap().action, Action::Text { files: vec!["a.rs".into()], line: Some(12) });
        assert_eq!(run(&["--table"]).unwrap().action, Action::Table(None));
        assert_eq!(run(&["--table", "a.csv"]).unwrap().action, Action::Table(Some("a.csv".into())));
        assert_eq!(run(&["--ssh"]).unwrap().action, Action::Ssh(None));
        assert_eq!(run(&["--ssh", "a@b.vn"]).unwrap().action, Action::Ssh(Some("a@b.vn".into())));
        #[cfg(windows)]
        assert_eq!(run(&["--recover", "E:", "--deep"]).unwrap().action, Action::Recover { source: Some("E:".into()), deep: true });
        #[cfg(windows)]
        assert_eq!(run(&["--uninstall", "Zalo"]).unwrap().action, Action::Uninstall(Some("Zalo".into())));
        assert_eq!(run(&["--vpn", "a.ovpn"]).unwrap().action, Action::Vpn(vec!["a.ovpn".into()]));
        assert_eq!(run(&["--vpn-service", "S-1-5-21-1", r"C:\a b", "vi"]).unwrap().action, Action::VpnService { sid: "S-1-5-21-1".into(), downloads: r"C:\a b".into(), language: "vi".into() });
        assert_eq!(run(&["--default-apps"]).unwrap().action, Action::DefaultApps);
        assert_eq!(run(&["--rename", "a.wav"]).unwrap().action, Action::Rename(vec!["a.wav".into()]));
        assert_eq!(run(&["--keep-awake", "Toggle"]).unwrap().action, Action::KeepAwake("toggle".into()));
        assert_eq!(run(&["--forget-file-types"]).unwrap().action, Action::ForgetFileTypes);
        assert!(run(&["--conversion-preset"]).is_err());
        assert!(run(&["--conversion-preset", "To Mp3"]).is_err());
        assert!(run(&["a.wav"]).is_err());
        assert!(run(&["--nope"]).is_err());
    }

    #[test]
    fn capturing() {
        assert_eq!(run(&["--capture-now", "full-screen"]).unwrap().action, Action::CaptureNow(Mode::FullScreen));
        assert!(run(&["--capture-now", "nothing"]).is_err());
        assert_eq!(run(&["--capture", "--background"]).unwrap().action, Action::Capture { background: true });
        let expected = Action::Edit { files: vec!["a.png".into()], captured: true, title: "Tiêu đề".into() };
        assert_eq!(run(&["--edit-captured", "a.png", "--title", "Tiêu đề"]).unwrap().action, expected);
        assert_eq!(run(&["--record", "--start-at", "7:05"]).unwrap().action, Action::Record { start_at: Some((7, 5)) });
        assert!(run(&["--record", "--start-at", "25:00"]).is_err());
    }

    #[test]
    fn cutting() {
        let expected = Action::Cut { files: vec!["a.mp4".into(), "b.mp4".into()], segments: None, mode: CutMode::Keyframe, merge: false };
        assert_eq!(run(&["--cut", "a.mp4", "b.mp4"]).unwrap().action, expected);
        assert_eq!(run(&["--cut"]).unwrap().action, Action::Cut { files: vec![], segments: None, mode: CutMode::Keyframe, merge: false });
        let options = run(&["--cut", "a.mp4", "--segments", "a.csv", "--cut-mode", "Smart", "--merge-segments", "--no-window"]).unwrap();
        assert_eq!(options.action, Action::Cut { files: vec!["a.mp4".into()], segments: Some("a.csv".into()), mode: CutMode::Smart, merge: true });
        assert!(run(&["--cut", "--no-window"]).is_err());
        assert!(run(&["--cut", "a.mp4", "--cut-mode", "x"]).is_err());
        assert!(run(&["--merge", "a.mp4", "b.mp4", "--no-window"]).is_err());
        assert_eq!(run(&["--merge", "a.mp4", "--output", "c.mp4", "b.mp4", "--no-window"]).unwrap().action, Action::Merge { files: vec!["a.mp4".into(), "b.mp4".into()], output: Some("c.mp4".into()) });
    }

    #[test]
    fn tools() {
        let expected = Action::Tool { id: "qr".into(), files: vec!["a.txt".into()], values: vec![("text".into(), "a=b".into())] };
        assert_eq!(run(&["--tool", "qr", "a.txt", "--option", "text=a=b"]).unwrap().action, expected);
        assert!(run(&["--tool", "nope", "a.txt"]).is_err());
        assert!(run(&["--tool", "pdf-mege", "a.pdf"]).unwrap_err().to_string().contains("pdf-merge"));
        assert!(run(&["--tool", "qr"]).is_err());
        assert_eq!(run(&["--recipe", "Video dọc", "a.mp4"]).unwrap().action, Action::Recipe { name: "Video dọc".into(), files: vec!["a.mp4".into()], folder: None });
        assert!(run(&["--recipe", "Video dọc"]).is_err());
        assert!(run(&["--tool", "qr", "a.txt", "--option", "text"]).is_err());
    }

    #[test]
    fn temporary_list_is_deleted() {
        let list = std::env::temp_dir().join(format!("fileconverter-test-{}.txt", std::process::id()));
        std::fs::write(&list, "\u{feff}C:\\ả b.wav\r\n\r\nC:\\c.wav\n").unwrap();
        let path = list.to_str().unwrap();
        let expected = vec![PathBuf::from("C:\\ả b.wav"), PathBuf::from("C:\\c.wav")];
        for option in ["--input-files", "--input-files-once"] {
            let options = run(&["--conversion-preset", "x", option, path]).unwrap();
            assert_eq!(options.action, Action::Convert { preset: "x".into(), files: expected.clone(), folder: None });
        }
        assert!(!list.exists());
    }
}
