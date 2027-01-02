#![windows_subsystem = "windows"]

#[cfg(windows)]
mod capture;
mod cli;
mod command;
#[cfg(windows)]
mod default_apps;
#[cfg(windows)]
mod elevate;
#[cfg(windows)]
mod group_menu;
mod i18n;
mod ipc;
mod launch;
#[cfg(windows)]
mod registry;
mod selection;
#[cfg(windows)]
mod service;
#[cfg(windows)]
mod vpn_tray;
#[cfg(windows)]
mod typing_view;
#[cfg_attr(target_os = "macos", path = "finder_menu.rs")]
#[cfg_attr(not(any(windows, target_os = "macos")), path = "linux_menu.rs")]
mod shell_menu;
#[cfg(windows)]
mod top_menu;
mod ui;
#[cfg(windows)]
mod watch;

use std::io::Write;
use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;

use fc_engine::{Engine, EngineOptions, Job, State};
use fc_cut::export::CutMode;
use fc_model::Settings;

use crate::cli::Action;
use crate::i18n::{T, t};

/// DLL gọi bằng tên chỉ lấy của Windows, không lấy file nằm cạnh ứng dụng: thư mục đó người dùng ghi được, mà ứng dụng
/// có lúc chạy bằng quyền quản trị. Thành phần tải về thì được nạp bằng đường dẫn đầy đủ nên không bị ảnh hưởng.
/// DLL gắn sẵn trong file exe được nạp trước cả dòng này; build.rs lo phần đó.
#[cfg(windows)]
fn trust_only_windows_libraries() {
    use windows::Win32::System::LibraryLoader::{LOAD_LIBRARY_SEARCH_SYSTEM32, LOAD_LIBRARY_SEARCH_USER_DIRS, SetDefaultDllDirectories};
    let _ = unsafe { SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32 | LOAD_LIBRARY_SEARCH_USER_DIRS) };
}

fn main() -> ExitCode {
    #[cfg(windows)]
    trust_only_windows_libraries();
    // In được ra cửa sổ dòng lệnh đã gọi ứng dụng.
    #[cfg(windows)]
    unsafe {
        use windows::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
        let _ = AttachConsole(ATTACH_PARENT_PROCESS);
    }

    #[cfg(not(any(windows, target_os = "macos")))]
    {
        use fc_engine::platform;
        if std::env::args_os().nth(1).is_some_and(|a| a == platform::HOLD_CLIPBOARD) {
            return report(platform::hold_clipboard());
        }
        if let Ok(program) = launch::program() {
            platform::set_clipboard_holder(program);
        }
    }

    if let Some(folder) = std::env::current_exe().ok().as_deref().and_then(Path::parent) {
        fc_model::settings::set_program_folder(folder);
    }

    let options = match cli::parse(std::env::args_os().skip(1)) {
        Ok(options) => options,
        Err(error) => {
            print_error(&format!("{error:#}\n\n{}", cli::USAGE));
            return ExitCode::from(2);
        }
    };

    match options.action {
        Action::Help => return print(cli::USAGE),
        Action::Version => return print(env!("CARGO_PKG_VERSION")),
        #[cfg(not(windows))]
        Action::RegisterShell { .. } => return report(shell_menu::register()),
        #[cfg(windows)]
        Action::RegisterShell { top_level } => {
            // Menu cổ điển luôn được bật trước, để từ chối UAC thì vẫn còn menu.
            let result = shell_menu::register();
            return report(if top_level { result.and_then(|_| shell_menu::move_to_top_level()) } else { result });
        }
        #[cfg(windows)]
        Action::InstallMenuPackage => {
            // Mã lỗi HRESULT đi qua mã thoát của tiến trình.
            match top_menu::install_package() {
                Ok(()) => std::process::exit(0),
                Err(code) => std::process::exit(if code == 0 { 1 } else { code }),
            }
        }
        #[cfg(windows)]
        Action::ExitCapture => return if capture::exit_panel() { ExitCode::SUCCESS } else { ExitCode::FAILURE },
        #[cfg(windows)]
        Action::ExitVpn => return if vpn_tray::exit() { ExitCode::SUCCESS } else { ExitCode::FAILURE },
        #[cfg(windows)]
        Action::ExitService => return if service::exit() { ExitCode::SUCCESS } else { ExitCode::FAILURE },
        Action::UnregisterShell => return report(shell_menu::unregister()),
        #[cfg(windows)]
        Action::ForgetFileTypes => return report(default_apps::remove()),
        #[cfg(windows)]
        Action::PutFile { from, to, code } => return report(ui::notepad::put_file(&from, &to, &code)),
        #[cfg(windows)]
        Action::CleanLeftovers { list, code } => return report(fc_uninstall::clean_from_file(&list, &code)),
        #[cfg(windows)]
        Action::VpnService { sid, downloads, language } => {
            // Người cấp quyền có thể là tài khoản khác, nên không đọc thiết lập ở đây mà nhận từ cửa sổ.
            fc_model::lang::set(&language);
            return report(ui::vpn::serve(&sid, &downloads));
        }
        #[cfg(windows)]
        Action::VpnRemove => return report(fc_vpn::remove()),
        _ => {}
    }

    let (settings, settings_error) = match Settings::load() {
        Ok(settings) => (settings, None),
        Err(error) => (Settings::defaults(), Some(format!("{error:#}"))),
    };
    fc_model::lang::set(&settings.language);
    fc_tools::reading::serve_capture();

    #[cfg(windows)]
    let options = match options.action {
        // Chọn xong thì làm tiếp ngay trong tiến trình này như khi gọi thẳng việc đó.
        Action::Menu { group, files } => match group_menu::choose(&settings, group, files) {
            Some(action) => cli::Options { action, ..options },
            None => return ExitCode::SUCCESS,
        },
        action => cli::Options { action, ..options },
    };

    match options.action {
        #[cfg(windows)]
        Action::Capture { background } => capture::run_panel(background),
        #[cfg(windows)]
        Action::CaptureNow(mode) => capture::capture_now(mode),
        #[cfg(windows)]
        Action::CaptureSettings => ui::capture_settings::run(),
        #[cfg(not(any(windows, target_os = "macos")))]
        Action::Capture { .. } | Action::CaptureNow(_) => match fc_capture::tools::capture() {
            Ok(Some(file)) => ui::editor::run(vec![ipc::Item { path: file, captured: false, title: String::new() }]),
            Ok(None) => ExitCode::SUCCESS,
            Err(error) => report(Err(error)),
        },
        Action::Edit { files, captured, title } => {
            ui::editor::run(files.into_iter().map(|f| ipc::Item { path: absolute(f), captured, title: title.clone() }).collect())
        }
        Action::Command { files, ask } => ui::command::run(files.into_iter().map(absolute).collect(), ask),
        Action::View(files) => ui::viewer::run(files.into_iter().map(absolute).collect()),
        Action::Table(file) => ui::sheet::run(file.map(absolute)),
        Action::Text { files, line } => ui::notepad::run(files.into_iter().map(absolute).collect(), line),
        Action::Files(places) => ui::files::run(places.into_iter().map(absolute).collect()),
        #[cfg(windows)]
        Action::Recover { source, deep } => ui::recover::run(source, deep),
        #[cfg(windows)]
        Action::Uninstall(wanted) => ui::uninstall::run(wanted),
        #[cfg(windows)]
        Action::Vpn(files) => ui::vpn::run(files.into_iter().map(absolute).collect()),
        #[cfg(windows)]
        Action::VpnTray => vpn_tray::run(),
        Action::Ssh(link) => ui::terminal::run(link),
        Action::EditVideo(file) => ui::video::run(absolute(file)),
        Action::Cut { files, segments, mode, merge } if options.no_window => report_files(cut_without_window(&files[0], segments, mode, merge)),
        Action::Cut { files, segments, .. } => ui::cutter::run(files.into_iter().chain(segments).map(absolute).collect()),
        Action::Merge { files, output: Some(output) } if options.no_window => {
            let merged = files.iter().map(|f| fc_cut::Media::open(f)).collect::<anyhow::Result<Vec<_>>>();
            let choice = fc_cut::merge::MergeOptions { chapters: false, keep_metadata: true };
            let output = absolute(output);
            report_files(merged.and_then(|m| fc_cut::merge::merge(&m, choice, &output, &Default::default())).map(|()| vec![output]))
        }
        Action::Merge { files, .. } => ui::cutter::joiner::run(files.into_iter().map(absolute).collect()),
        Action::Tool { id, files, values } => {
            let files = files.into_iter().map(absolute).collect();
            if options.no_window { tool_without_window(&id, files, values) } else { ui::tools::run(&id, files, values) }
        }
        Action::Recipe { name, files, folder } => {
            let Some(recipe) = fc_model::recipe::find(&settings.recipes, &name) else {
                let close = fc_model::closest(&name, settings.recipes.iter().map(|r| r.title().to_owned()));
                print_error(&format!("Unknown recipe: {name}{}", cli::did_you_mean(&close, "--list-recipes")));
                return ExitCode::from(2);
            };
            let files: Vec<_> = files.into_iter().map(absolute).collect();
            if options.no_window {
                let result = fc_tools::recipe::run(recipe, &files, folder.map(absolute).as_deref(), &Default::default());
                #[cfg(windows)]
                if let Some(path) = &options.report {
                    match &result {
                        Ok(r) => watch::Outcome { files: r.files.clone(), failed: r.failed.clone(), errors: r.errors.clone() },
                        Err(error) => watch::Outcome { failed: files.clone(), errors: vec![format!("{error:#}")], ..Default::default() },
                    }
                    .save(path);
                }
                print_report(result)
            } else { ui::tools::run_recipe(recipe.clone(), files) }
        }
        Action::ListRecipes => {
            let line = |r: &fc_model::Recipe| format!("{}: {}", r.title(), r.steps.iter().map(|s| s.tool.as_str()).collect::<Vec<_>>().join(" > "));
            print(&settings.recipes.iter().map(line).collect::<Vec<_>>().join("\n"))
        }
        Action::Recipes => ui::run(settings, settings_error, ui::Start::Recipes),
        Action::CheckUpdate => match fc_tools::update::check() {
            Ok(version) => print(&version.to_string()),
            Err(error) => report(Err(error)),
        },
        Action::ListTools => list_tools(),
        Action::ListComponents => list_components(),
        Action::InstallComponent(id) => report(find_component(&id).and_then(|c| install_component(c))),
        Action::RemoveComponent(id) => report(find_component(&id).and_then(fc_tools::components::remove)),
        Action::Components => ui::run(settings, settings_error, ui::Start::Components),
        #[cfg(windows)]
        Action::Pin { file, title } => capture::pin(&file, title),
        #[cfg(windows)]
        Action::Recorder => ui::recorder::run(),
        #[cfg(windows)]
        Action::Record { start_at } => capture::record(start_at),
        Action::ListPresets => {
            print(&settings.presets.iter().map(|p| p.full_name()).collect::<Vec<_>>().join("\n"))
        }
        Action::Convert { preset, files, folder } => {
            let Some(preset) = settings.find_typed(&preset) else {
                let close = fc_model::closest(&preset, settings.presets.iter().map(|p| p.full_name()));
                print_error(&format!("Unknown preset: {preset}{}", cli::did_you_mean(&close, "--list-presets")));
                return ExitCode::from(2);
            };
            let preset = Arc::new(preset.clone());
            let jobs: Vec<_> = files.into_iter().map(|file| Job::into_folder(file, Arc::clone(&preset), folder.clone())).collect();
            if options.no_window {
                let code = convert_without_window(&settings, &jobs);
                #[cfg(windows)]
                if let Some(path) = &options.report {
                    let mut outcome = watch::Outcome::default();
                    for job in &jobs {
                        let status = job.status();
                        if status.state == State::Done {
                            outcome.files.extend(status.outputs);
                        } else {
                            outcome.failed.push(job.input.clone());
                            outcome.errors.push(format!("{}: {}", fc_tools::output::name(&job.input), status.error.as_ref().map(i18n::error).unwrap_or_default()));
                        }
                    }
                    outcome.save(path);
                }
                code
            } else {
                ui::run(settings, settings_error, ui::Start::Convert(jobs))
            }
        }
        Action::Settings => ui::run(settings, settings_error, ui::Start::Settings),
        #[cfg(windows)]
        Action::WatchFolders => ui::run(settings, settings_error, ui::Start::Automation),
        #[cfg(windows)]
        Action::Watch => watch::run_alone(),
        #[cfg(windows)]
        Action::Typing => ui::run(settings, settings_error, ui::Start::Typing),
        #[cfg(windows)]
        Action::Keyboard => ui::run(settings, settings_error, ui::Start::Keyboard),
        #[cfg(windows)]
        Action::Awake => ui::run(settings, settings_error, ui::Start::Awake),
        #[cfg(windows)]
        Action::KeepAwake(how) => service::keep_awake(&how),
        #[cfg(windows)]
        Action::Service => service::run(),
        Action::About => ui::run(settings, settings_error, ui::Start::About),
        Action::Rename(files) => ui::rename::run(files.into_iter().map(absolute).collect()),
        #[cfg(windows)]
        Action::DefaultApps => ui::run(settings, settings_error, ui::Start::DefaultApps),
        Action::Updated => ui::run(settings, settings_error, ui::Start::Updated),
        Action::Home(files) => ui::run(settings, settings_error, ui::Start::Home(files.into_iter().map(absolute).collect())),
        _ => {
            print_error("this option is only available on Windows");
            ExitCode::from(2)
        }
    }
}

/// Cửa sổ nhận file có thể đang chạy ở thư mục khác.
fn absolute(path: std::path::PathBuf) -> std::path::PathBuf {
    // Địa chỉ máy chủ cho trình quản lý file, không phải đường dẫn.
    if path.to_str().is_some_and(|p| p.starts_with("server:") || p.contains("://")) {
        return path;
    }
    std::path::absolute(&path).unwrap_or(path)
}

pub fn engine_options(settings: &Settings) -> EngineOptions {
    EngineOptions {
        max_simultaneous: settings.max_simultaneous,
        hardware_acceleration: settings.hardware_acceleration,
        archive_folder: t(T::ArchiveFolder).to_owned(),
    }
}

/// Xuất các đoạn trong `segments` bằng thiết lập mặc định; không có danh sách thì ghi lại cả file.
fn cut_without_window(file: &Path, segments: Option<std::path::PathBuf>, mode: CutMode, merge: bool) -> anyhow::Result<Vec<std::path::PathBuf>> {
    use fc_cut::export::{Options, OutputMode, Project, export};
    let media = fc_cut::Media::open(&absolute(file.to_owned()))?;
    let segments = match segments {
        Some(list) => fc_cut::formats::import_file(&list, media.duration, media.fps())?,
        None => Vec::new(),
    };
    let project = Project {
        tracks: fc_cut::tracks::Track::of(0, &media),
        sources: vec![fc_cut::tracks::Source::new(media)],
        segments,
        keyframes: None,
        changes: Default::default(),
    };
    let options = Options { cut: mode, output: if merge { OutputMode::Merge } else { OutputMode::Separate }, ..Options::default() };
    let report = export(&project, &options, &Default::default())?;
    for notice in report.notices {
        print_error(&notice);
    }
    Ok(report.files)
}

/// Đặt các giá trị từ dòng lệnh. Ô nhiều dòng nhận tuỳ chọn lặp lại, mỗi lần một dòng.
fn set_values(fields: &[fc_tools::Field], values: &mut fc_tools::Values, given: Vec<(String, String)>) -> anyhow::Result<()> {
    let mut joined: Vec<(String, String)> = Vec::new();
    for (key, value) in given {
        let many = fields.iter().any(|f| f.key == key && matches!(f.input, fc_tools::Input::Many(_) | fc_tools::Input::Lines | fc_tools::Input::Mask));
        match joined.iter_mut().find(|(k, _)| *k == key) {
            Some((_, text)) if many => *text = format!("{text}\n{value}"),
            Some((_, text)) => *text = value,
            None => joined.push((key, value)),
        }
    }
    // Ô "nhập lại" chỉ để tránh gõ nhầm trong cửa sổ.
    let password = joined.iter().find(|(k, _)| k == "password").map(|(_, v)| v.clone());
    if let Some(password) = password.filter(|_| fields.iter().any(|f| f.key == "again") && !joined.iter().any(|(k, _)| k == "again")) {
        joined.push(("again".into(), password));
    }
    joined.iter().try_for_each(|(key, value)| values.set(fields, key, value))
}

fn tool_without_window(id: &str, files: Vec<std::path::PathBuf>, given: Vec<(String, String)>) -> ExitCode {
    print_report(fc_tools::fields(id, &files).and_then(|fields| {
        let mut values = fc_tools::Values::defaults(&fields);
        set_values(&fields, &mut values, given)?;
        fc_tools::run(id, &files, &values, &Default::default())
    }))
}

fn print_report(result: anyhow::Result<fc_tools::Report>) -> ExitCode {
    let done = match result {
        Ok(done) => done,
        Err(error) => return report(Err(error)),
    };
    if !done.text.is_empty() {
        print(&done.text);
    }
    done.files.iter().for_each(|f| _ = print(&format!("OK\t{}", f.display())));
    done.notes.iter().for_each(|n| print_error(n));
    done.errors.iter().for_each(|e| print_error(&format!("FAILED\t{e}")));
    if done.errors.is_empty() { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}

fn list_tools() -> ExitCode {
    use fc_tools::Input;
    let mut text = String::new();
    for tool in fc_model::tools::available() {
        text += &format!("{:<16} {}\n", tool.id, tool.title());
        // Công cụ bảng tính phải mở file mới biết có những cột nào.
        for field in fc_tools::fields(tool.id, &[]).unwrap_or_default() {
            let hint = match &field.input {
                Input::Choice(options) => options.iter().map(|(v, _)| if v.is_empty() { "\"\"" } else { v }).collect::<Vec<_>>().join("|"),
                Input::Number { min, max, .. } => format!("{min}..{max}"),
                Input::Switch => "true|false".into(),
                Input::Grid => "0..8".into(),
                Input::Mask => "\"brush <radius> x,y x,y...\" | \"box x,y x,y\" (0..1)".into(),
                Input::File(_) | Input::Folder => "<path>".into(),
                _ => "<text>".into(),
            };
            text += &format!("    {}={hint}  {}\n", field.key, field.label);
        }
    }
    print(text.trim_end())
}

fn find_component(id: &str) -> anyhow::Result<&'static fc_tools::components::Component> {
    fc_tools::components::find(id).ok_or_else(|| anyhow::anyhow!("unknown component {id}"))
}

fn list_components() -> ExitCode {
    use fc_tools::components::{self, State};
    use fc_tools::output::readable_size;
    let line = |c: &components::Component| {
        let state = match components::state(c) {
            State::Ready => format!("installed, {}", readable_size(components::disk_size(c))),
            State::Outdated => "outdated".into(),
            State::Missing => format!("not installed, {} to download", readable_size(components::missing_size(c))),
        };
        format!("{:<16} {} ({state})", c.id, c.name())
    };
    print(&components::offered().into_iter().map(line).collect::<Vec<_>>().join("\n"))
}

fn install_component(component: &fc_tools::components::Component) -> anyhow::Result<()> {
    let control = fc_tools::Control::default();
    std::thread::scope(|scope| {
        let work = scope.spawn(|| fc_tools::components::install(component, &control));
        let mut shown = 0;
        while !work.is_finished() {
            std::thread::sleep(std::time::Duration::from_millis(200));
            let percent = (control.progress() * 100.0) as u32;
            if percent >= shown + 10 {
                shown = percent;
                print(&format!("{percent}%"));
            }
        }
        let result = work.join().unwrap_or_else(|_| anyhow::bail!("the download stopped unexpectedly"));
        if result.is_ok() && shown < 100 {
            print("100%");
        }
        result
    })
}

fn report_files(result: anyhow::Result<Vec<std::path::PathBuf>>) -> ExitCode {
    match result {
        Ok(files) => print(&files.iter().map(|f| format!("OK\t{}", f.display())).collect::<Vec<_>>().join("\n")),
        Err(error) => report(Err(error)),
    }
}

fn convert_without_window(settings: &Settings, jobs: &[Arc<Job>]) -> ExitCode {
    let engine = Engine::new(engine_options(settings), || {});
    let mut waiting: Vec<_> = jobs.iter().collect();
    let mut all_done = true;
    // In từng file ngay khi xong, để đợt dài không im lặng tới cuối.
    let mut show = |job: &Job| {
        let status = job.status();
        let seconds = status.started.zip(status.finished).map_or(0.0, |(a, b)| (b - a).as_secs_f32());
        if status.state == State::Done {
            for output in &status.outputs {
                print(&format!("OK\t{seconds:.2}s\t{}", output.display()));
            }
        } else {
            all_done = false;
            let message = status.error.as_ref().map(i18n::error).unwrap_or_default();
            print_error(&format!("FAILED\t{}\t{message}", job.input.display()));
        }
    };
    std::thread::scope(|scope| {
        let work = scope.spawn(|| engine.run(jobs));
        while !waiting.is_empty() && !work.is_finished() {
            waiting.retain(|job| {
                let finished = job.is_finished();
                if finished {
                    show(job);
                }
                !finished
            });
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    });
    waiting.into_iter().for_each(|job| show(job));
    if all_done { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}

// Không dùng println!: nó panic khi không có cửa sổ dòng lệnh.
fn print(text: &str) -> ExitCode {
    let _ = writeln!(std::io::stdout(), "{text}");
    ExitCode::SUCCESS
}

fn print_error(text: &str) {
    let _ = writeln!(std::io::stderr(), "{text}");
}

fn report(result: anyhow::Result<()>) -> ExitCode {
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            print_error(&format!("{error:#}"));
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn password_is_given_once_on_the_command_line() {
        let file = std::env::temp_dir().join("a.txt");
        let fields = fc_tools::fields("lock", &[file]).unwrap();
        let set = |given: &[(&str, &str)]| {
            let mut values = fc_tools::Values::defaults(&fields);
            super::set_values(&fields, &mut values, given.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()).unwrap();
            values.text("again").to_owned()
        };
        assert_eq!(set(&[("password", "x")]), "x");
        assert_eq!(set(&[("password", "x"), ("again", "y")]), "y");
        assert_eq!(set(&[]), "");
    }
}
