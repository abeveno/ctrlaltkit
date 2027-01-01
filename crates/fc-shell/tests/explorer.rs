//! Đóng vai Explorer: nạp DLL, duyệt menu và bấm vào một mục. Chỉ thêm một khoá Registry tạm rồi xoá ngay.
#![cfg(windows)]

use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use fc_model::Settings;
use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoInitializeEx, CoRegisterClassObject, CoRevokeClassObject, CoTaskMemFree, IClassFactory, REGCLS_MULTIPLEUSE,
};
use windows::Win32::System::Registry::{HKEY, HKEY_CURRENT_USER, KEY_READ, REG_SZ, RegCloseKey, RegDeleteTreeW, RegOpenKeyExW, RegSetKeyValueW};
use windows::Win32::UI::WindowsAndMessaging::{CreatePopupMenu, DestroyMenu, GetMenuItemCount, GetMenuStringW, GetSubMenu, HMENU, MF_BYPOSITION, WM_INITMENUPOPUP};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::UI::Shell::{
    ECF_ISSEPARATOR, ECS_DISABLED, ECS_ENABLED, IExplorerCommand, ILCreateFromPathW, ILFree,
    DEFCONTEXTMENU, IContextMenu3, IShellFolder, IShellItemArray, SHBindToParent, SHCreateDefaultContextMenu, SHCreateShellItemArrayFromIDLists,
};
use windows::core::{BOOL, GUID, HRESULT, HSTRING, Interface, PCWSTR, PWSTR, s, w};

type GetClassObject = unsafe extern "system" fn(*const GUID, *const GUID, *mut *mut c_void) -> HRESULT;
type CanUnload = unsafe extern "system" fn() -> HRESULT;

fn build_folder() -> PathBuf {
    // target/<profile>/deps/explorer-xxxx.exe
    std::env::current_exe().unwrap().parent().unwrap().parent().unwrap().to_owned()
}

unsafe fn take(text: PWSTR) -> String {
    unsafe {
        let value = text.to_string().unwrap();
        CoTaskMemFree(Some(text.0.cast()));
        value
    }
}

unsafe fn select(files: &[PathBuf]) -> IShellItemArray {
    unsafe {
        let ids: Vec<_> = files.iter().map(|f| ILCreateFromPathW(&HSTRING::from(f.as_path())).cast_const()).collect();
        let array = SHCreateShellItemArrayFromIDLists(&ids).unwrap();
        ids.iter().for_each(|id| ILFree(Some(*id)));
        array
    }
}

unsafe fn children(command: &IExplorerCommand) -> Vec<IExplorerCommand> {
    unsafe {
        let list = command.EnumSubCommands().unwrap();
        let mut all = Vec::new();
        loop {
            let mut batch = [const { None }; 7];
            let mut fetched = 0;
            let more = list.Next(&mut batch, Some(&mut fetched));
            all.extend(batch.into_iter().flatten());
            if more != HRESULT(0) {
                return all;
            }
        }
    }
}

unsafe fn find(commands: Vec<IExplorerCommand>, items: &IShellItemArray, name: &str) -> IExplorerCommand {
    unsafe {
        commands
            .into_iter()
            .find(|c| c.GetTitle(items).is_ok_and(|t| take(t) == name))
            .unwrap_or_else(|| panic!("không thấy mục {name}"))
    }
}

/// Mở một cửa sổ thật trong chốc lát, nên chỉ chạy khi được yêu cầu:
/// `cargo build && cargo test -p fc-shell -- --ignored`
#[test]
#[ignore = "mở cửa sổ ứng dụng"]
fn browse_and_convert() {
    let folder = tempfile::tempdir().unwrap();
    let png = folder.path().join("ảnh đẹp & lạ.png");
    let second = folder.path().join("b.png");
    let text = folder.path().join("ghi chú.txt");
    // PNG 1x1 hợp lệ.
    let pixel: &[u8] = &[
        0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 13, b'I', b'H', b'D', b'R', 0, 0, 0, 1, 0, 0, 0,
        1, 8, 2, 0, 0, 0, 0x90, 0x77, 0x53, 0xde, 0, 0, 0, 12, b'I', b'D', b'A', b'T', 8, 0xd7, 0x63, 0xf8, 0xcf,
        0xc0, 0, 0, 3, 1, 1, 0, 0x18, 0xdd, 0x8d, 0xb0, 0, 0, 0, 0, b'I', b'E', b'N', b'D', 0xae, 0x42, 0x60, 0x82,
    ];
    std::fs::write(&png, pixel).unwrap();
    std::fs::write(&second, pixel).unwrap();
    std::fs::write(&text, "x").unwrap();

    let mut settings = Settings::defaults();
    settings.language = "en".into();
    settings.exit_when_finished = true;
    settings.exit_delay = 0.0;
    let settings_path = folder.path().join("settings.xml");
    settings.save_file(&settings_path).unwrap();
    // Tiến trình con cũng nhận biến này.
    unsafe { std::env::set_var(fc_model::settings::SETTINGS_ENV, &settings_path) };

    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap();
        let dll = build_folder().join(fc_model::shell::DLL_NAME);
        let module = LoadLibraryW(&HSTRING::from(dll.as_path())).unwrap();
        let get: GetClassObject = std::mem::transmute(GetProcAddress(module, s!("DllGetClassObject")).unwrap());
        let can_unload: CanUnload = std::mem::transmute(GetProcAddress(module, s!("DllCanUnloadNow")).unwrap());

        let clsid = GUID::from_u128(fc_model::shell::CLSID);
        assert_eq!(GUID::try_from(fc_model::shell::CLSID_TEXT.trim_matches(['{', '}'])).unwrap(), clsid);
        let mut factory = std::ptr::null_mut();
        get(&clsid, &IClassFactory::IID, &mut factory).ok().unwrap();
        let factory = IClassFactory::from_raw(factory);
        assert_ne!(can_unload(), HRESULT(0));

        {
            let root: IExplorerCommand = factory.CreateInstance(None).unwrap();
            let slow = BOOL(1);
            let only_text = select(&[text.clone()]);
            assert_eq!(root.GetState(&only_text, slow.as_bool()).unwrap(), ECS_ENABLED.0 as u32);
            let items = children(&root);
            let spelling = find(items.clone(), &only_text, "Check the spelling...");
            assert_eq!(spelling.GetState(&only_text, true).unwrap(), ECS_ENABLED.0 as u32);
            find(items, &only_text, "Compress, send, lock...");

            let directory = select(&[folder.path().to_owned()]);
            let root: IExplorerCommand = factory.CreateInstance(None).unwrap();
            assert_eq!(root.GetState(&directory, true).unwrap(), ECS_ENABLED.0 as u32);
            find(children(&root), &directory, "Find duplicate files...");
            let rename = find(children(&root), &directory, "Rename...");
            assert_eq!(rename.GetState(&directory, true).unwrap(), ECS_ENABLED.0 as u32);

            // Đổi ngôn ngữ trong thiết lập thì menu mở sau đó đổi theo, không cần khởi động lại Explorer.
            settings.language = "ja".into();
            settings.save_file(&settings_path).unwrap();
            let root: IExplorerCommand = factory.CreateInstance(None).unwrap();
            root.GetState(&directory, true).unwrap();
            find(children(&root), &directory, "重複ファイルを検索...");
            settings.language = "en".into();
            settings.save_file(&settings_path).unwrap();

            let root: IExplorerCommand = factory.CreateInstance(None).unwrap();
            let mixed = select(&[png.clone(), text.clone()]);
            assert_eq!(root.GetState(&mixed, true).unwrap(), ECS_ENABLED.0 as u32);
            let to_jpg = find(children(&root), &mixed, "To Jpg");
            assert_eq!(find(children(&root), &mixed, "Rename...").GetState(&mixed, true).unwrap(), ECS_ENABLED.0 as u32);
            assert_eq!(to_jpg.GetState(&mixed, true).unwrap(), ECS_DISABLED.0 as u32);

            let images = select(&[png.clone(), second.clone()]);
            let start = Instant::now();
            assert_eq!(root.GetState(&images, true).unwrap(), ECS_ENABLED.0 as u32);
            let items = children(&root);
            println!("mở menu: {:?}, {} mục", start.elapsed(), items.len());
            assert!(start.elapsed() < Duration::from_millis(100));
            assert_eq!(take(root.GetTitle(&images).unwrap()), "Ctrl-Alt-Kit");
            assert!(take(root.GetIcon(&images).unwrap()).ends_with("CtrlAltKit.exe,0"));
            assert!(items.iter().any(|c| c.GetFlags().unwrap() == ECF_ISSEPARATOR.0 as u32));
            find(items.clone(), &images, "Configure presets...");
            assert!(items.iter().all(|c| c.GetTitle(&images).map(|t| take(t) != "To Mp3").unwrap_or(true)));

            assert!(items.iter().all(|c| c.GetTitle(&images).map(|t| !take(t).starts_with("Cut without")).unwrap_or(true)));

            // Video và âm thanh có thêm mục cắt; mục ghép chỉ hiện khi chọn từ hai file.
            let videos: Vec<PathBuf> = ["a.mp4", "b.mts"].iter().map(|n| folder.path().join(n)).collect();
            videos.iter().for_each(|v| std::fs::write(v, "x").unwrap());
            for (files, merge) in [(&videos[..1], false), (&videos[1..], false), (&videos[..], true)] {
                let selected = select(files);
                let root: IExplorerCommand = factory.CreateInstance(None).unwrap();
                assert_eq!(root.GetState(&selected, true).unwrap(), ECS_ENABLED.0 as u32);
                let items = children(&root);
                let cut = find(items.clone(), &selected, "Cut without re-encoding...");
                assert_eq!(cut.GetState(&selected, true).unwrap(), ECS_ENABLED.0 as u32);
                assert_eq!(items.iter().any(|c| c.GetTitle(&selected).is_ok_and(|t| take(t) == "Merge into one file...")), merge);
            }

            // "View" đứng đầu, rồi thứ đã ghim, rồi quy trình; cái nào không hợp với file đang chọn thì không có mặt.
            settings.pin("loudness", true);
            settings.pin("strip-metadata", true);
            settings.save_file(&settings_path).unwrap();
            let titles = |selected: &IShellItemArray| -> Vec<String> {
                let root: IExplorerCommand = factory.CreateInstance(None).unwrap();
                root.GetState(selected, true).unwrap();
                children(&root).iter().filter_map(|c| c.GetTitle(selected).ok().map(|t| take(t))).collect()
            };
            assert_eq!(titles(&images)[..3], ["View", "Remove EXIF and GPS...", "Product picture"]);
            assert_eq!(titles(&select(&videos))[..3], ["View", "Normalize loudness (-14 LUFS)...", "Vertical video"]);
            assert!(!titles(&mixed).contains(&"Product picture".to_owned()));
            for number in 0..4 {
                settings.recipes.push(fc_model::Recipe { name: format!("R{number}"), ..settings.recipes[0].clone() });
            }
            settings.save_file(&settings_path).unwrap();
            assert_eq!(titles(&images)[1], "Recipes and pinned tools...");
            assert!(!titles(&images).contains(&"R2".to_owned()));

            classic_menu(&factory, &[&png, &text, &videos[0], &folder.path().to_owned()]);

            let command = find(items, &images, "To Jpg");
            assert_eq!(command.GetState(&images, true).unwrap(), ECS_ENABLED.0 as u32);
            command.Invoke(&images, None).unwrap();
        }

        for name in ["ảnh đẹp & lạ", "b"] {
            wait_for_output(folder.path(), name);
        }
        drop(factory);
        assert_eq!(can_unload(), HRESULT(0), "còn sót đối tượng COM");
    }
    // Chờ cửa sổ tự đóng trước khi thư mục tạm bị xoá.
    std::thread::sleep(Duration::from_millis(500));
}

/// Nhờ Windows dựng đúng menu cổ điển ("Show more options") với DLL này, rồi xem những gì người dùng thấy. Menu con của menu con và mục
/// thứ 17 là hai thứ Windows làm mất mà không báo.
unsafe fn classic_menu(factory: &IClassFactory, files: &[&PathBuf]) {
    unsafe {
        // Mã và khoá Registry tạm, chỉ dùng trong tiến trình này.
        const TRIAL: GUID = GUID::from_u128(0x0b9d3c52_7c1e_4a53_9a6e_2f6a1d7c9e11);
        let registered = CoRegisterClassObject(&TRIAL, factory, CLSCTX_INPROC_SERVER, REGCLS_MULTIPLEUSE).unwrap();
        let path = HSTRING::from(format!(r"Software\CtrlAltKitTest{}", std::process::id()));
        let verb = HSTRING::from(format!(r"{path}\shell\Trial"));
        let id = HSTRING::from(format!("{{{TRIAL:?}}}"));
        // Shell chỉ tạo lớp nào có trong Registry, nhưng COM sẽ dùng đối tượng vừa đăng ký ở trên.
        let class = HSTRING::from(format!(r"Software\Classes\CLSID\{id}"));
        let set = |key: &str, name: PCWSTR, value: &str| {
            let wide: Vec<u8> = value.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect();
            RegSetKeyValueW(HKEY_CURRENT_USER, &HSTRING::from(key), name, REG_SZ.0, Some(wide.as_ptr().cast()), wide.len() as u32).ok().unwrap();
        };
        let _cleanup = Cleanup(vec![path.clone(), class.clone()]);
        set(&verb.to_string(), w!("ExplorerCommandHandler"), &id.to_string());
        set(&format!(r"{class}\InprocServer32"), PCWSTR::null(), &build_folder().join(fc_model::shell::DLL_NAME).to_string_lossy());
        set(&format!(r"{class}\InprocServer32"), w!("ThreadingModel"), "Apartment");
        let mut key = HKEY::default();
        RegOpenKeyExW(HKEY_CURRENT_USER, &path, None, KEY_READ, &mut key).ok().unwrap();

        for file in files {
            let full = ILCreateFromPathW(&HSTRING::from(file.as_path()));
            let mut child = std::ptr::null_mut();
            let parent: IShellFolder = SHBindToParent(full, Some(&mut child)).unwrap();
            let children = [child.cast_const()];
            let keys = [key];
            let request = DEFCONTEXTMENU {
                psf: std::mem::ManuallyDrop::new(Some(parent)),
                cidl: 1,
                apidl: children.as_ptr() as _,
                cKeys: 1,
                aKeys: keys.as_ptr(),
                ..Default::default()
            };
            let handler: IContextMenu3 = SHCreateDefaultContextMenu(&request).unwrap();
            let menu = CreatePopupMenu().unwrap();
            handler.QueryContextMenu(menu, 0, 1, 0x7fff, 0).ok().unwrap();
            let (_, inside) = rows(menu).into_iter().find(|(title, _)| title == "Ctrl-Alt-Kit").expect("menu cổ điển không có mục gốc");
            let inside = inside.unwrap();
            handler.HandleMenuMsg2(WM_INITMENUPOPUP, WPARAM(inside.0 as usize), LPARAM(0), None).unwrap();
            let shown = rows(inside);
            println!("{}: {:?}", file.display(), shown.iter().map(|r| &r.0).collect::<Vec<_>>());
            assert!((5..=fc_model::menu::LIMIT).contains(&shown.len()));
            assert!(shown.iter().all(|(_, inner)| inner.is_none()), "mục con lại có mục con");
            // Mục cuối cùng còn nguyên nghĩa là không có gì bị cắt.
            assert_eq!(shown.last().unwrap().0, "Configure presets...");
            DestroyMenu(menu).unwrap();
            ILFree(Some(full));
        }
        let _ = RegCloseKey(key);
        CoRevokeClassObject(registered).unwrap();
    }
}

struct Cleanup(Vec<HSTRING>);

impl Drop for Cleanup {
    fn drop(&mut self) {
        self.0.iter().for_each(|key| _ = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, key) });
    }
}

unsafe fn rows(menu: HMENU) -> Vec<(String, Option<HMENU>)> {
    let row = |index: i32| unsafe {
        let mut text = [0u16; 200];
        let length = GetMenuStringW(menu, index as u32, Some(&mut text), MF_BYPOSITION);
        let inner = GetSubMenu(menu, index);
        (String::from_utf16_lossy(&text[..length as usize]), (!inner.is_invalid()).then_some(inner))
    };
    (0..unsafe { GetMenuItemCount(Some(menu)) }).map(row).collect()
}

fn wait_for_output(folder: &Path, name: &str) {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let found = std::fs::read_dir(folder).unwrap().flatten().any(|entry| {
            let file = entry.file_name().to_string_lossy().into_owned();
            file.starts_with(name) && file.ends_with(".jpg") && entry.metadata().is_ok_and(|m| m.len() > 0)
        });
        if found {
            return;
        }
        assert!(Instant::now() < deadline, "không thấy kết quả cho {name}");
        std::thread::sleep(Duration::from_millis(50));
    }
}
