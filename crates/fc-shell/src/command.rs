//! Các mục menu, cài đặt giao diện `IExplorerCommand`.

use std::cell::RefCell;
use std::ffi::OsString;
use std::sync::atomic::{AtomicUsize, Ordering};

use fc_model::lang::{self, tr};
use fc_model::Recipe;
use fc_model::menu::{self, MenuItem};
use fc_model::tools::{self, Selection, Tool};
use windows::Win32::Foundation::{E_FAIL, E_NOTIMPL, S_FALSE, S_OK};
use windows::Win32::System::Com::IBindCtx;
use windows::Win32::UI::Shell::{
    ECF_DEFAULT, ECF_HASSUBCOMMANDS, ECF_ISSEPARATOR, ECS_DISABLED, ECS_ENABLED, ECS_HIDDEN, IEnumExplorerCommand,
    IEnumExplorerCommand_Impl, IExplorerCommand, IExplorerCommand_Impl, IShellItemArray, SHStrDupW,
};
use windows::core::{Error, GUID, HRESULT, HSTRING, PWSTR, Ref, Result, implement};

use crate::{LiveObject, guard, selection};

enum Kind {
    /// Mục gốc; nhớ vùng chọn vì `EnumSubCommands` không nhận được nó.
    Root { selection: RefCell<Option<Selection>> },
    Folder { name: String, children: Vec<MenuItem> },
    Preset { name: String, full_name: String },
    Separator,
    Configure { title: &'static str },
    /// Mở cửa sổ cắt hoặc ghép với các file đang chọn.
    Cut { title: &'static str, option: &'static str, at_least: usize },
    /// Mở một cửa sổ của ứng dụng với những gì đang chọn.
    Show { title: &'static str, option: &'static str, takes: Takes },
    /// Nhóm công cụ theo loại file.
    Tools { title: &'static str, tools: Vec<&'static Tool> },
    Tool { tool: &'static Tool },
    /// Nhiều quy trình thì gom vào một nhóm.
    Recipes { recipes: Vec<Recipe> },
    Recipe { recipe: Recipe },
}

/// Quá số này thì các quy trình không đứng thẳng ở đầu menu nữa.
const RECIPES_IN_SIGHT: usize = 4;

#[implement(IExplorerCommand)]
struct Command {
    kind: Kind,
    _live: LiveObject,
}

fn command(kind: Kind) -> IExplorerCommand {
    Command { kind, _live: LiveObject::new() }.into()
}

pub fn root() -> IExplorerCommand {
    command(Kind::Root { selection: RefCell::new(None) })
}

fn from_menu(item: MenuItem) -> IExplorerCommand {
    command(match item {
        MenuItem::Folder { name, children } => Kind::Folder { name, children },
        MenuItem::Preset { name, full_name, .. } => Kind::Preset { name, full_name },
    })
}

#[derive(Clone, Copy)]
enum Takes {
    /// Xem thì cần toàn file.
    Files,
    /// Trình quản lý file có hai khung nên nhận một hoặc hai thư mục.
    Folders,
    Anything,
}

fn can_show(selection: &Selection, takes: Takes) -> bool {
    match takes {
        Takes::Files => selection.folders == 0 && selection.files > 0,
        Takes::Folders => selection.files == 0 && (1..=2).contains(&selection.folders),
        Takes::Anything => selection.files + selection.folders > 0,
    }
}

fn duplicate(text: &str) -> Result<PWSTR> {
    unsafe { SHStrDupW(&HSTRING::from(text)) }
}

fn failure(error: std::io::Error) -> Error {
    Error::new(E_FAIL, error.to_string())
}

impl IExplorerCommand_Impl for Command_Impl {
    fn GetTitle(&self, _items: Ref<'_, IShellItemArray>) -> Result<PWSTR> {
        guard(|| match &self.kind {
            Kind::Root { .. } => duplicate("Ctrl-Alt-Kit"),
            Kind::Folder { name, .. } | Kind::Preset { name, .. } => duplicate(name),
            Kind::Separator => Err(E_NOTIMPL.into()),
            Kind::Configure { title } | Kind::Show { title, .. } | Kind::Cut { title, .. } | Kind::Tools { title, .. } => duplicate(title),
            Kind::Tool { tool } => duplicate(tool.name()),
            Kind::Recipes { .. } => duplicate(tr("Recipes", "Quy trình")),
            Kind::Recipe { recipe } => duplicate(recipe.title()),
        })
    }

    fn GetIcon(&self, _items: Ref<'_, IShellItemArray>) -> Result<PWSTR> {
        guard(|| match &self.kind {
            Kind::Root { .. } => duplicate(&format!("{},0", selection::application_path()?.display())),
            _ => Err(E_NOTIMPL.into()),
        })
    }

    fn GetToolTip(&self, _items: Ref<'_, IShellItemArray>) -> Result<PWSTR> {
        Err(E_NOTIMPL.into())
    }

    fn GetCanonicalName(&self) -> Result<GUID> {
        Ok(GUID::zeroed())
    }

    fn GetState(&self, items: Ref<'_, IShellItemArray>, _slow: windows::core::BOOL) -> Result<u32> {
        guard(|| {
            let hidden = ECS_HIDDEN.0 as u32;
            let enabled = ECS_ENABLED.0 as u32;
            if let (Kind::Tool { tool, .. }, Some(items)) = (&self.kind, items.as_ref()) {
                let usable = tool.accepts(&Selection::of(&selection::paths(items)?));
                return Ok(if usable { enabled } else { hidden });
            }
            if let (Kind::Recipe { recipe }, Some(items)) = (&self.kind, items.as_ref()) {
                let usable = recipe.accepts(&Selection::of(&selection::paths(items)?));
                return Ok(if usable { enabled } else { hidden });
            }
            if let (Kind::Show { takes, .. }, Some(items)) = (&self.kind, items.as_ref()) {
                let usable = can_show(&Selection::of(&selection::paths(items)?), *takes);
                return Ok(if usable { enabled } else { hidden });
            }
            if let (Kind::Cut { at_least, .. }, Some(items)) = (&self.kind, items.as_ref()) {
                let files = selection::paths(items)?;
                let usable = files.len() >= *at_least && menu::can_cut(&selection::extensions(&files));
                return Ok(if usable { enabled } else { hidden });
            }
            let Kind::Root { selection: selected } = &self.kind else {
                // Mục con chỉ được tạo khi hợp với vùng chọn; riêng preset cần kiểm tra hợp với mọi file.
                let (Kind::Preset { full_name, .. }, Some(items)) = (&self.kind, items.as_ref()) else {
                    return Ok(enabled);
                };
                let settings = selection::load_settings();
                let Some(preset) = settings.find(full_name) else { return Ok(hidden) };
                let extensions = selection::extensions(&selection::paths(items)?);
                let matching = extensions.iter().filter(|e| preset.input_types.contains(e)).count();
                return Ok(match matching {
                    0 => hidden,
                    n if n < extensions.len() => ECS_DISABLED.0 as u32,
                    _ => enabled,
                });
            };

            let Some(items) = items.as_ref() else { return Ok(hidden) };
            let selection = Selection::of(&selection::paths(items)?);
            let visible = selection.files + selection.folders > 0;
            selected.replace(Some(selection));
            Ok(if visible { enabled } else { hidden })
        })
    }

    fn Invoke(&self, items: Ref<'_, IShellItemArray>, _context: Ref<'_, IBindCtx>) -> Result<()> {
        guard(|| match &self.kind {
            Kind::Preset { full_name, .. } => {
                let files = selection::paths(items.ok()?)?;
                if files.is_empty() {
                    return Ok(());
                }
                let arguments = selection::file_arguments(&["--conversion-preset", full_name], &files).map_err(failure)?;
                selection::launch(&arguments)
            }
            Kind::Tool { tool, .. } => {
                let files = selection::paths(items.ok()?)?;
                selection::launch(&selection::file_arguments(&["--tool", tool.id], &files).map_err(failure)?)
            }
            Kind::Recipe { recipe } => {
                let files = selection::paths(items.ok()?)?;
                selection::launch(&selection::file_arguments(&["--recipe", &recipe.name], &files).map_err(failure)?)
            }
            Kind::Cut { option, .. } | Kind::Show { option, .. } => {
                let files = selection::paths(items.ok()?)?;
                selection::launch(&selection::file_arguments(&[option], &files).map_err(failure)?)
            }
            Kind::Configure { .. } => selection::launch(&[OsString::from("--settings")]),
            _ => Ok(()),
        })
    }

    fn GetFlags(&self) -> Result<u32> {
        Ok(match &self.kind {
            Kind::Root { .. } | Kind::Folder { .. } | Kind::Tools { .. } | Kind::Recipes { .. } => ECF_HASSUBCOMMANDS.0 as u32,
            Kind::Separator => ECF_ISSEPARATOR.0 as u32,
            _ => ECF_DEFAULT.0 as u32,
        })
    }

    fn EnumSubCommands(&self) -> Result<IEnumExplorerCommand> {
        guard(|| {
            let commands: Vec<IExplorerCommand> = match &self.kind {
                Kind::Root { selection } => {
                    let settings = selection::load_settings();
                    let selection = selection.borrow().clone();
                    let known = selection.is_some();
                    let extensions = selection.as_ref().map(|s| s.extensions.clone()).unwrap_or_else(|| {
                        // Chưa biết vùng chọn: liệt kê hết, `GetState` của từng mục sẽ tự ẩn.
                        let mut all: Vec<String> =
                            settings.presets.iter().flat_map(|p| p.input_types.clone()).collect();
                        all.sort();
                        all.dedup();
                        all
                    });
                    // Có cả thư mục trong vùng chọn thì không chuyển đổi hay cắt được.
                    let only_files = selection.as_ref().is_none_or(|s| s.folders == 0);
                    let presets = if only_files { menu::build(&settings.presets, &extensions) } else { Vec::new() };
                    lang::set(&settings.language);
                    let show = [(tr("View", "Xem"), "--view", Takes::Files), (tr("Open in the file manager", "Mở trong trình quản lý file"), "--files", Takes::Folders)];
                    let show = show.into_iter().filter(|(.., takes)| selection.as_ref().is_none_or(|s| can_show(s, *takes)));
                    let show: Vec<_> = show.map(|(title, option, takes)| command(Kind::Show { title, option, takes })).collect();
                    // Rồi tới thứ người dùng tự chọn: công cụ đã ghim, quy trình.
                    let fits = |tool: &Tool| selection.as_ref().is_none_or(|s| tool.accepts(s));
                    let mut commands: Vec<_> = settings.pinned_tools().filter(|t| fits(t)).map(|tool| command(Kind::Tool { tool })).collect();
                    let recipes: Vec<Recipe> = settings.recipes.iter().filter(|r| selection.as_ref().is_none_or(|s| r.accepts(s))).cloned().collect();
                    if recipes.len() > RECIPES_IN_SIGHT {
                        commands.push(command(Kind::Recipes { recipes }));
                    } else {
                        commands.extend(recipes.into_iter().map(|recipe| command(Kind::Recipe { recipe })));
                    }
                    commands.splice(0..0, show);
                    if !commands.is_empty() && !presets.is_empty() {
                        commands.push(command(Kind::Separator));
                    }
                    commands.extend(presets.into_iter().map(from_menu));
                    // Vùng chọn chưa biết thì cứ thêm vào, `GetState` sẽ ẩn khi không hợp.
                    if !known || only_files && menu::can_cut(&extensions) {
                        let tools = [tr("Cut without re-encoding...", "Cắt không mã hoá lại..."), tr("Merge into one file...", "Ghép thành một file...")];
                        if !commands.is_empty() {
                            commands.push(command(Kind::Separator));
                        }
                        commands.push(command(Kind::Cut { title: tools[0], option: "--cut", at_least: 1 }));
                        commands.push(command(Kind::Cut { title: tools[1], option: "--merge", at_least: 2 }));
                    }
                    let (special, general) = selection.as_ref().map_or_else(|| tools::available().partition(|t| !t.is_general()), tools::matching);
                    let has_tools = !special.is_empty() || !general.is_empty();
                    if !commands.is_empty() && has_tools {
                        commands.push(command(Kind::Separator));
                    }
                    let special_title = selection.as_ref().map_or(tr("Tools", "Công cụ"), |s| s.group());
                    let general_title = tr("Compress, send, lock", "Nén, gửi, khoá, so sánh");
                    for (title, tools) in [(special_title, special), (general_title, general)] {
                        if !tools.is_empty() {
                            commands.push(command(Kind::Tools { title, tools }));
                        }
                    }
                    commands.push(command(Kind::Show { title: tr("Rename...", "Đổi tên hàng loạt..."), option: "--rename", takes: Takes::Anything }));
                    let title = tr("Configure presets...", "Cấu hình preset...");
                    commands.push(command(Kind::Separator));
                    commands.push(command(Kind::Configure { title }));
                    commands
                }
                Kind::Tools { tools, .. } => tools.iter().map(|tool| command(Kind::Tool { tool })).collect(),
                Kind::Recipes { recipes } => recipes.iter().map(|recipe| command(Kind::Recipe { recipe: recipe.clone() })).collect(),
                Kind::Folder { children, .. } => children.iter().cloned().map(from_menu).collect(),
                _ => return Err(E_NOTIMPL.into()),
            };
            Ok(Enumerator::create(commands, 0))
        })
    }
}

#[implement(IEnumExplorerCommand)]
struct Enumerator {
    commands: Vec<IExplorerCommand>,
    position: AtomicUsize,
    _live: LiveObject,
}

impl Enumerator {
    fn create(commands: Vec<IExplorerCommand>, position: usize) -> IEnumExplorerCommand {
        Enumerator { commands, position: AtomicUsize::new(position), _live: LiveObject::new() }.into()
    }
}

impl IEnumExplorerCommand_Impl for Enumerator_Impl {
    fn Next(&self, count: u32, commands: *mut Option<IExplorerCommand>, fetched: *mut u32) -> HRESULT {
        if commands.is_null() {
            return windows::Win32::Foundation::E_POINTER;
        }
        let start = self.position.load(Ordering::Relaxed).min(self.commands.len());
        let batch = &self.commands[start..(start + count as usize).min(self.commands.len())];
        for (index, command) in batch.iter().enumerate() {
            unsafe { commands.add(index).write(Some(command.clone())) };
        }
        self.position.store(start + batch.len(), Ordering::Relaxed);
        if !fetched.is_null() {
            unsafe { *fetched = batch.len() as u32 };
        }
        if batch.len() == count as usize { S_OK } else { S_FALSE }
    }

    fn Skip(&self, count: u32) -> Result<()> {
        self.position.fetch_add(count as usize, Ordering::Relaxed);
        Ok(())
    }

    fn Reset(&self) -> Result<()> {
        self.position.store(0, Ordering::Relaxed);
        Ok(())
    }

    fn Clone(&self) -> Result<IEnumExplorerCommand> {
        Ok(Enumerator::create(self.commands.clone(), self.position.load(Ordering::Relaxed)))
    }
}
