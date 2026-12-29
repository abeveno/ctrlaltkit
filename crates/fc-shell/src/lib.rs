#![cfg(windows)]
#![allow(non_snake_case)] // Tên crate cũng là tên file DLL.

//! Menu chuột phải "Ctrl-Alt-Kit" cho Explorer.
//!
//! DLL này chạy bên trong `explorer.exe`, nên phải nhẹ và tuyệt đối không được panic ra ngoài:
//! mọi lời gọi từ Explorer đều đi qua [`guard`].

mod command;
mod selection;

use std::ffi::c_void;
use std::sync::atomic::{AtomicIsize, AtomicPtr, AtomicU32, Ordering};

use windows::Win32::Foundation::{
    CLASS_E_CLASSNOTAVAILABLE, CLASS_E_NOAGGREGATION, E_FAIL, E_POINTER, E_UNEXPECTED, HINSTANCE, HMODULE,
    S_FALSE, S_OK,
};
use windows::Win32::System::Com::{IClassFactory, IClassFactory_Impl};
use windows::Win32::System::SystemServices::DLL_PROCESS_ATTACH;
use windows::Win32::UI::Shell::IExplorerCommand;
use windows::core::{BOOL, GUID, HRESULT, IUnknown, Interface, Ref, Result, implement};

/// Phải khớp với `SHELL_CLSID` trong `fc-model`.
const CLSID: GUID = GUID::from_u128(fc_model::shell::CLSID);

static MODULE: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());
static LIVE_OBJECTS: AtomicU32 = AtomicU32::new(0);
static LOCKS: AtomicIsize = AtomicIsize::new(0);

pub(crate) fn module() -> HMODULE {
    HMODULE(MODULE.load(Ordering::Relaxed))
}

/// Đếm số đối tượng COM còn sống để Explorer biết khi nào có thể gỡ DLL.
pub(crate) struct LiveObject;

impl LiveObject {
    pub fn new() -> Self {
        LIVE_OBJECTS.fetch_add(1, Ordering::Relaxed);
        LiveObject
    }
}

impl Drop for LiveObject {
    fn drop(&mut self) {
        LIVE_OBJECTS.fetch_sub(1, Ordering::Relaxed);
    }
}

pub(crate) fn guard<T>(body: impl FnOnce() -> Result<T>) -> Result<T> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(body)).unwrap_or_else(|_| Err(E_UNEXPECTED.into()))
}

#[implement(IClassFactory)]
struct Factory(#[allow(dead_code)] LiveObject);

impl IClassFactory_Impl for Factory_Impl {
    fn CreateInstance(&self, outer: Ref<'_, IUnknown>, iid: *const GUID, object: *mut *mut c_void) -> Result<()> {
        guard(|| {
            if object.is_null() || iid.is_null() {
                return Err(E_POINTER.into());
            }
            unsafe { *object = std::ptr::null_mut() };
            if !outer.is_null() {
                return Err(CLASS_E_NOAGGREGATION.into());
            }
            let root: IExplorerCommand = command::root();
            unsafe { root.query(iid, object).ok() }
        })
    }

    fn LockServer(&self, lock: BOOL) -> Result<()> {
        LOCKS.fetch_add(if lock.as_bool() { 1 } else { -1 }, Ordering::Relaxed);
        Ok(())
    }
}

#[unsafe(no_mangle)]
extern "system" fn DllMain(module: HINSTANCE, reason: u32, _reserved: *mut c_void) -> BOOL {
    if reason == DLL_PROCESS_ATTACH {
        MODULE.store(module.0, Ordering::Relaxed);
    }
    true.into()
}

/// # Safety
/// Được COM gọi với các con trỏ hợp lệ.
#[unsafe(no_mangle)]
unsafe extern "system" fn DllGetClassObject(
    clsid: *const GUID,
    iid: *const GUID,
    object: *mut *mut c_void,
) -> HRESULT {
    if clsid.is_null() || iid.is_null() || object.is_null() {
        return E_POINTER;
    }
    unsafe {
        *object = std::ptr::null_mut();
        if *clsid != CLSID {
            return CLASS_E_CLASSNOTAVAILABLE;
        }
        guard(|| {
            let factory: IClassFactory = Factory(LiveObject::new()).into();
            factory.query(iid, object).ok()
        })
        .map_or_else(|e| if e.code().is_ok() { E_FAIL } else { e.code() }, |_| S_OK)
    }
}

#[unsafe(no_mangle)]
extern "system" fn DllCanUnloadNow() -> HRESULT {
    let idle = LIVE_OBJECTS.load(Ordering::Relaxed) == 0 && LOCKS.load(Ordering::Relaxed) <= 0;
    if idle { S_OK } else { S_FALSE }
}
