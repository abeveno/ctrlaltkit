//! Các mục menu, cài đặt giao diện `IExplorerCommand`.

use std::cell::RefCell;
use std::ffi::OsString;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use fc_model::lang::{self, tr};
use fc_model::menu::{self, Entry};
use fc_model::tools::Selection;
use windows::Win32::Foundation::{E_FAIL, E_NOTIMPL, S_FALSE, S_OK};
use windows::Win32::System::Com::IBindCtx;
use windows::Win32::UI::Shell::{
    ECF_DEFAULT, ECF_HASSUBCOMMANDS, ECF_ISSEPARATOR, ECS_DISABLED, ECS_ENABLED, ECS_HIDDEN, IEnumExplorerCommand,
    IEnumExplorerCommand_Impl, IExplorerCommand, IExplorerCommand_Impl, IShellItemArray, SHStrDupW,
};
use windows::core::{Error, GUID, HRESULT, HSTRING, PWSTR, Ref, Result, implement};

use crate::selection::{self, Cache};
use crate::{LiveObject, guard};

/// Windows chỉ mở được menu con của mục gốc: mục con mà lại có mục con nữa thì hiện ra trống. Vì vậy mọi thứ nằm trong một cấp,
/// nhóm nào không đủ chỗ thì ứng dụng mở bằng menu riêng của nó.
enum Kind {
    /// Mục gốc; nhớ vùng chọn vì `EnumSubCommands` không nhận được nó.
    Root { selection: RefCell<Option<Selection>> },
    Entry { entry: Entry, title: String },
}

#[implement(IExplorerCommand)]
struct Command {
    kind: Kind,
    /// Chung cho mục gốc và các mục con của nó.
    cache: Arc<Cache>,
    _live: LiveObject,
}

fn command(kind: Kind, cache: Arc<Cache>) -> IExplorerCommand {
    Command { kind, cache, _live: LiveObject::new() }.into()
}

pub fn root() -> IExplorerCommand {
    command(Kind::Root { selection: RefCell::new(None) }, Arc::default())
}

fn title(entry: &Entry, selection: Option<&Selection>) -> String {
    match entry {
        Entry::View => tr("View", "Xem").into(),
        Entry::FileManager => tr("Open in the file manager", "Mở trong trình quản lý file").into(),
        Entry::Tool(tool) => tool.name().into(),
        Entry::Recipe(recipe) => recipe.title().into(),
        Entry::Preset { name, .. } | Entry::Folder { name, .. } => name.clone(),
        Entry::Cut => tr("Cut without re-encoding...", "Cắt không mã hoá lại...").into(),
        Entry::Merge => tr("Merge into one file...", "Ghép thành một file...").into(),
        Entry::Group(group) => group.title(selection),
        Entry::Rename => tr("Rename...", "Đổi tên hàng loạt...").into(),
        Entry::Configure => tr("Configure presets...", "Cấu hình preset...").into(),
        Entry::Separator => String::new(),
    }
}

/// Mục được tạo cho một vùng chọn, nhưng Explorer có thể hỏi lại với vùng chọn khác.
fn state(entry: &Entry, selection: &Selection) -> u32 {
    let (files, folders) = (selection.files, selection.folders);
    let usable = match entry {
        Entry::View => folders == 0 && files > 0,
        // Trình quản lý file có hai khung nên nhận một hoặc hai thư mục.
        Entry::FileManager => files == 0 && (1..=2).contains(&folders),
        Entry::Tool(tool) => tool.accepts(selection),
        Entry::Recipe(recipe) => recipe.accepts(selection),
        Entry::Cut | Entry::Merge => {
            let least = if matches!(entry, Entry::Merge) { 2 } else { 1 };
            folders == 0 && files >= least && menu::can_cut(&selection.extensions)
        }
        Entry::Group(group) => !menu::inside(&selection::load_settings(), selection, *group).is_empty(),
        Entry::Rename => files + folders > 0,
        Entry::Preset { full_name, .. } => {
            let settings = selection::load_settings();
            let matching = settings.find(full_name).map_or(0, |p| selection.extensions.iter().filter(|e| p.input_types.contains(e)).count());
            if matching > 0 && (matching < selection.extensions.len() || folders > 0) {
                return ECS_DISABLED.0 as u32;
            }
            matching > 0
        }
        Entry::Folder { .. } | Entry::Configure | Entry::Separator => true,
    };
    (if usable { ECS_ENABLED } else { ECS_HIDDEN }).0 as u32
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
            Kind::Entry { entry: Entry::Separator, .. } => Err(E_NOTIMPL.into()),
            Kind::Entry { title, .. } => duplicate(title),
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
            let selection = items.as_ref().map(|items| self.cache.read(items, matches!(self.kind, Kind::Root { .. }))).transpose()?;
            match (&self.kind, selection) {
                (Kind::Entry { .. }, None) => Ok(ECS_ENABLED.0 as u32),
                (Kind::Entry { entry, .. }, Some(selection)) => Ok(state(entry, &selection)),
                (Kind::Root { .. }, None) => Ok(ECS_HIDDEN.0 as u32),
                (Kind::Root { selection: selected }, Some(selection)) => {
                    let visible = selection.files + selection.folders > 0;
                    selected.replace(Some(selection));
                    Ok((if visible { ECS_ENABLED } else { ECS_HIDDEN }).0 as u32)
                }
            }
        })
    }

    fn Invoke(&self, items: Ref<'_, IShellItemArray>, _context: Ref<'_, IBindCtx>) -> Result<()> {
        guard(|| {
            let Kind::Entry { entry, .. } = &self.kind else { return Ok(()) };
            let options = match entry {
                Entry::View => vec!["--view"],
                Entry::FileManager => vec!["--files"],
                Entry::Tool(tool) => vec!["--tool", tool.id],
                Entry::Recipe(recipe) => vec!["--recipe", &recipe.name],
                Entry::Preset { full_name, .. } => vec!["--conversion-preset", full_name],
                Entry::Cut => vec!["--cut"],
                Entry::Merge => vec!["--merge"],
                Entry::Group(group) => vec!["--menu", group.key()],
                Entry::Rename => vec!["--rename"],
                Entry::Configure => return selection::launch(&[OsString::from("--settings")]),
                Entry::Folder { .. } | Entry::Separator => return Ok(()),
            };
            let files = selection::paths(items.ok()?)?;
            if files.is_empty() {
                return Ok(());
            }
            selection::launch(&selection::file_arguments(&options, &files).map_err(failure)?)
        })
    }

    fn GetFlags(&self) -> Result<u32> {
        Ok(match &self.kind {
            Kind::Root { .. } => ECF_HASSUBCOMMANDS.0 as u32,
            Kind::Entry { entry: Entry::Separator, .. } => ECF_ISSEPARATOR.0 as u32,
            _ => ECF_DEFAULT.0 as u32,
        })
    }

    fn EnumSubCommands(&self) -> Result<IEnumExplorerCommand> {
        guard(|| {
            let Kind::Root { selection } = &self.kind else { return Err(E_NOTIMPL.into()) };
            let settings = selection::load_settings();
            lang::set(&settings.language);
            let selection = selection.borrow().clone();
            let entries = menu::explorer(&settings, selection.as_ref());
            let commands = entries.into_iter().map(|entry| command(Kind::Entry { title: title(&entry, selection.as_ref()), entry }, Arc::clone(&self.cache))).collect();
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
