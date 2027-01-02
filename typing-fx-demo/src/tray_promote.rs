//! 仅首次运行时让自身托盘图标常驻显示，不落入 Win11 右下角「^」收起区。
//! Win11 通知区域按 exe 路径在 HKCU\Control Panel\NotifyIconSettings 下建立子项；
//! 首次创建的条目没有 IsPromoted，此时写 1。一旦用户自己改过（0 或 1）就不再干预。
#![allow(non_snake_case, dead_code)]

use std::ffi::c_void;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, Ordering};

#[link(name = "advapi32")]
extern "system" {
    fn RegOpenKeyExW(key: usize, sub: *const u16, options: u32, access: u32, out: *mut usize) -> i32;
    fn RegEnumKeyExW(
        key: usize, index: u32, name: *mut u16, len: *mut u32,
        reserved: *const u32, class: *mut u16, class_len: *mut u32, last_write: *mut u32,
    ) -> i32;
    fn RegQueryValueExW(
        key: usize, value: *const u16, reserved: *const u32,
        ty: *mut u32, data: *mut u8, len: *mut u32,
    ) -> i32;
    fn RegSetValueExW(
        key: usize, value: *const u16, reserved: u32,
        ty: u32, data: *const u8, len: u32,
    ) -> i32;
    fn RegCloseKey(key: usize) -> i32;
}

#[link(name = "kernel32")]
extern "system" {
    fn GetModuleFileNameW(module: *mut c_void, out: *mut u16, size: u32) -> u32;
}

const HKEY_CURRENT_USER: usize = 0x8000_0001;
const KEY_READ_WRITE: u32 = 0x0002_001F;
const REG_SZ: u32 = 1;
const REG_EXPAND_SZ: u32 = 2;
const REG_DWORD: u32 = 4;
const ERROR_SUCCESS: i32 = 0;

fn wide(s: &str) -> Vec<u16> { s.encode_utf16().chain(Some(0)).collect() }

fn self_path() -> Option<String> {
    let mut buf = vec![0u16; 32768];
    let n = unsafe { GetModuleFileNameW(null_mut(), buf.as_mut_ptr(), buf.len() as u32) } as usize;
    if n == 0 || n >= buf.len() { return None; }
    Some(String::from_utf16_lossy(&buf[..n]))
}

/// 返回 true 表示已找到自身条目并完成首次处理（或已有用户设置，无需再试）
unsafe fn promote_once() -> bool {
    let Some(mine) = self_path() else { return false; };
    let exec_key = wide("ExecutablePath");
    let promo_key = wide("IsPromoted");
    let root_name = wide("Control Panel\\NotifyIconSettings");
    let mut root = 0usize;
    if RegOpenKeyExW(HKEY_CURRENT_USER, root_name.as_ptr(), 0, KEY_READ_WRITE, &mut root) != ERROR_SUCCESS {
        return false;
    }

    let mut done = false;
    let mut idx = 0u32;
    loop {
        let mut name = [0u16; 256];
        let mut len = name.len() as u32;
        let r = RegEnumKeyExW(
            root, idx, name.as_mut_ptr(), &mut len,
            null(), null_mut(), null_mut(), null_mut(),
        );
        if r != ERROR_SUCCESS { break; }
        idx += 1;

        let mut sub = 0usize;
        if RegOpenKeyExW(root, name.as_ptr(), 0, KEY_READ_WRITE, &mut sub) != ERROR_SUCCESS {
            continue;
        }
        let mut data = vec![0u16; 32768];
        let mut bytes = (data.len() * 2) as u32;
        let mut ty = 0u32;
        let qr = RegQueryValueExW(
            sub, exec_key.as_ptr(), null(), &mut ty,
            data.as_mut_ptr() as *mut u8, &mut bytes,
        );
        if qr == ERROR_SUCCESS && (ty == REG_SZ || ty == REG_EXPAND_SZ) {
            let txt = String::from_utf16_lossy(&data[..(bytes as usize / 2)]);
            if txt.trim_end_matches('\0').eq_ignore_ascii_case(&mine) {
                // 已有 IsPromoted（用户自己开/关过）→ 尊重选择，不覆盖
                let mut val = 0u32;
                let mut vlen = 4u32;
                let mut vty = 0u32;
                let exists = RegQueryValueExW(
                    sub, promo_key.as_ptr(), null(), &mut vty,
                    &mut val as *mut u32 as *mut u8, &mut vlen,
                ) == ERROR_SUCCESS;
                if !exists {
                    let one: u32 = 1;
                    RegSetValueExW(
                        sub, promo_key.as_ptr(), 0, REG_DWORD,
                        &one as *const u32 as *const u8, 4,
                    );
                }
                done = true;
            }
        }
        RegCloseKey(sub);
        if done { break; }
    }
    RegCloseKey(root);
    done
}

/// 启动瞬间 Shell 可能尚未建条目，头几秒每秒试一次；处理完即停，后续不再干预
static DONE: AtomicBool = AtomicBool::new(false);

pub unsafe fn tick() {
    if DONE.load(Ordering::Relaxed) { return; }
    if promote_once() { DONE.store(true, Ordering::Relaxed); }
}
