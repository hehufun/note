//! 开机自动启动：在 Startup 目录创建/删除指向当前 exe 的快捷方式。
#![allow(non_snake_case, dead_code)]

use std::ffi::c_void;
use std::ptr::null_mut;

#[repr(C)]
#[derive(Clone, Copy)]
struct GUID { d1: u32, d2: u16, d3: u16, d4: [u8; 8] }

const CLSID_SHELL_LINK: GUID = GUID {
    d1: 0x0002_1401, d2: 0x0000, d3: 0x0000,
    d4: [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46],
};
const IID_ISHELL_LINK_W: GUID = GUID {
    d1: 0x0002_14F9, d2: 0x0000, d3: 0x0000,
    d4: [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46],
};
const IID_IPERSIST_FILE: GUID = GUID {
    d1: 0x0000_010B, d2: 0x0000, d3: 0x0000,
    d4: [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46],
};

/// IShellLinkW vtable：严格按 Windows SDK 声明顺序（IUnknown 3 + 17 个方法）
#[repr(C)]
struct IShellLinkWVtbl {
    qi: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> i32,
    add_ref: usize,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    _get_path: usize,                 // 3
    _get_id_list: usize,              // 4
    _set_id_list: usize,              // 5
    _get_description: usize,          // 6
    _set_description: usize,          // 7
    _get_working_directory: usize,    // 8
    set_working_directory: unsafe extern "system" fn(*mut c_void, *const u16) -> i32, // 9
    _get_arguments: usize,            // 10
    _set_arguments: usize,            // 11
    _get_hotkey: usize,               // 12
    _set_hotkey: usize,               // 13
    _get_show_cmd: usize,             // 14
    _set_show_cmd: usize,             // 15
    _get_icon_location: usize,        // 16
    set_icon_location: unsafe extern "system" fn(*mut c_void, *const u16, i32) -> i32, // 17
    _set_relative_path: usize,        // 18
    _resolve: usize,                  // 19
    set_path: unsafe extern "system" fn(*mut c_void, *const u16) -> i32, // 20
}

#[repr(C)]
struct IPersistFileVtbl {
    qi: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> i32,
    add_ref: usize,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    _get_class_id: usize,
    _is_dirty: usize,
    _load: usize,
    save: unsafe extern "system" fn(*mut c_void, *const u16, i32) -> i32,
}

#[link(name = "kernel32")]
extern "system" {
    fn GetModuleFileNameW(module: *mut c_void, out: *mut u16, size: u32) -> u32;
    fn GetEnvironmentVariableW(name: *const u16, out: *mut u16, size: u32) -> u32;
    fn DeleteFileW(path: *const u16) -> i32;
    fn GetFileAttributesW(path: *const u16) -> u32;
}
#[link(name = "ole32")]
extern "system" {
    fn CoCreateInstance(
        clsid: *const GUID, outer: *mut c_void, clsctx: u32,
        iid: *const GUID, out: *mut *mut c_void,
    ) -> i32;
}

const INVALID_FILE_ATTRIBUTES: u32 = u32::MAX;
const CLSCTX_INPROC_SERVER: u32 = 0x0001;
const STARTUP_LNK: &str = "打字特效.lnk";

fn wide(s: &str) -> Vec<u16> { s.encode_utf16().chain(Some(0)).collect() }

fn from_wide(buf: &[u16]) -> String {
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..len])
}

fn env_dir(name: &str) -> Option<String> {
    let mut buf = vec![0u16; 32768];
    let n = unsafe { GetEnvironmentVariableW(wide(name).as_ptr(), buf.as_mut_ptr(), buf.len() as u32) } as usize;
    if n == 0 || n >= buf.len() { None } else { Some(from_wide(&buf[..n])) }
}

unsafe fn exists(path: &str) -> bool {
    GetFileAttributesW(wide(path).as_ptr()) != INVALID_FILE_ATTRIBUTES
}

/// 创建指向当前 exe 的 .lnk
unsafe fn create_shortcut(lnk: &str, exe: &str, dir: &str) -> bool {
    let mut obj: *mut c_void = null_mut();
    if CoCreateInstance(&CLSID_SHELL_LINK, null_mut(), CLSCTX_INPROC_SERVER,
                        &IID_ISHELL_LINK_W, &mut obj) != 0 || obj.is_null() {
        return false;
    }
    let sl = &**(obj as *const *const IShellLinkWVtbl);
    (sl.set_path)(obj, wide(exe).as_ptr());
    (sl.set_working_directory)(obj, wide(dir).as_ptr());
    (sl.set_icon_location)(obj, wide(exe).as_ptr(), 0);
    let mut pf: *mut c_void = null_mut();
    let ok = (sl.qi)(obj, &IID_IPERSIST_FILE, &mut pf) == 0 && !pf.is_null();
    let saved = if ok {
        let p = &**(pf as *const *const IPersistFileVtbl);
        let r = (p.save)(pf, wide(lnk).as_ptr(), 1);
        (p.release)(pf);
        r == 0
    } else { false };
    (sl.release)(obj);
    saved
}

fn startup_lnk() -> Option<(String, String)> {
    let appdata = env_dir("APPDATA")?;
    let dir = format!("{}\\Microsoft\\Windows\\Start Menu\\Programs\\Startup", appdata);
    Some((dir.clone(), format!("{}\\{}", dir, STARTUP_LNK)))
}

/// 勾选状态：Startup 目录存在本软件的开机自启项
pub unsafe fn is_autostart() -> bool {
    startup_lnk().map(|(_, lnk)| exists(&lnk)).unwrap_or(false)
}

/// 切换开机自启，返回切换后的状态（true = 已自启）
pub unsafe fn toggle_autostart() -> bool {
    let Some((dir, lnk)) = startup_lnk() else { return false; };
    if exists(&lnk) {
        // 删除失败时仍显示已自启，避免托盘提示与勾选状态不一致
        return DeleteFileW(wide(&lnk).as_ptr()) == 0;
    }
    let mut exe = vec![0u16; 32768];
    let n = GetModuleFileNameW(null_mut(), exe.as_mut_ptr(), exe.len() as u32) as usize;
    if n == 0 || n >= exe.len() { return false; }
    create_shortcut(&lnk, &from_wide(&exe[..n]), &dir)
}
