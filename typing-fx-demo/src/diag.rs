//! 统一诊断日志：%APPDATA%\TypingFx\crash.log
//! 覆盖 Rust panic、Win32 未处理异常、关键操作与错误，并附带崩溃前的最近事件轨迹。
//! 日志轻量：平时只在低频事件写盘；按键等高频轨迹只进内存环形缓冲，异常时才落盘。

use std::collections::VecDeque;
use std::ffi::c_void;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::ptr::null_mut;
use std::sync::Mutex;

const MAX_LOG: u64 = 256 * 1024;
const KEEP_TAIL: usize = 128 * 1024;
const RING_CAP: usize = 48;

static RING: Mutex<VecDeque<String>> = Mutex::new(VecDeque::new());

#[repr(C)]
struct SYSTEMTIME {
    year: u16, month: u16, dow: u16, day: u16,
    hour: u16, minute: u16, second: u16, ms: u16,
}

#[repr(C)]
struct EXCEPTION_RECORD {
    code: u32,
    flags: u32,
    next: *mut EXCEPTION_RECORD,
    address: *mut c_void,
    num_params: u32,
    _pad: u32,
    params: [usize; 15],
}
#[repr(C)]
struct EXCEPTION_POINTERS {
    record: *mut EXCEPTION_RECORD,
    context: *mut c_void,
}

extern "system" {
    fn SetUnhandledExceptionFilter(
        filter: Option<unsafe extern "system" fn(*mut EXCEPTION_POINTERS) -> i32>,
    ) -> usize;
    fn GetLocalTime(time: *mut SYSTEMTIME);
    fn GetModuleHandleExW(flags: u32, name: *const u16, module: *mut *mut c_void) -> i32;
    fn GetModuleFileNameW(module: *mut c_void, buf: *mut u16, size: u32) -> u32;
    fn RegOpenKeyExW(key: usize, sub: *const u16, opt: u32, access: u32, out: *mut usize) -> i32;
    fn RegQueryValueExW(key: usize, name: *const u16, reserved: *const u32,
                        ty: *mut u32, data: *mut u8, len: *mut u32) -> i32;
    fn RegCloseKey(key: usize) -> i32;
}

fn path() -> Option<PathBuf> {
    std::env::var("APPDATA").ok().map(|a| PathBuf::from(a).join("TypingFx").join("crash.log"))
}

fn now() -> String {
    let mut st: SYSTEMTIME = unsafe { std::mem::zeroed() };
    unsafe { GetLocalTime(&mut st); }
    format!("{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        st.year, st.month, st.day, st.hour, st.minute, st.second)
}

fn append(text: &str) {
    let Some(p) = path() else { return; };
    if let Some(dir) = p.parent() { let _ = fs::create_dir_all(dir); }
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&p) {
        let _ = writeln!(f, "{}", text);
    }
}

fn rotate() {
    let Some(p) = path() else { return; };
    let Ok(meta) = fs::metadata(&p) else { return; };
    if meta.len() <= MAX_LOG { return; }
    if let Ok(bytes) = fs::read(&p) {
        let start = bytes.len().saturating_sub(KEEP_TAIL);
        let tail = &bytes[start..];
        let _ = fs::write(&p, tail);
    }
}

fn ring_push(line: String) {
    let mut r = RING.lock().unwrap_or_else(|e| e.into_inner());
    if r.len() >= RING_CAP { r.pop_front(); }
    r.push_back(line);
}

/// 只进内存轨迹，不写盘（高频事件）
pub fn note(msg: &str) {
    ring_push(format!("{} {}", now(), msg));
}

/// 低频事件与错误：立即写盘（附带最近 8 条轨迹），同时进轨迹
pub fn log(msg: &str) {
    let line = format!("{} {}", now(), msg);
    let prev: Vec<String> = {
        let r = RING.lock().unwrap_or_else(|e| e.into_inner());
        r.iter().rev().take(8).rev().cloned().collect()
    };
    ring_push(line.clone());
    append(&line);
    for p in prev { append(&format!("  | {}", p)); }
}

fn dump_fatal(kind: &str, detail: &str) {
    append("------------------------------------------------------------");
    append(&format!("!!! {} !!!", kind));
    for line in detail.lines() { append(line); }
    append("--- recent events ---");
    let r = RING.lock().unwrap_or_else(|e| e.into_inner());
    for line in r.iter() { append(line); }
    drop(r);
    append("--- end ---");
}

fn os_build() -> String {
    const HKEY_LOCAL_MACHINE: usize = 0x8000_0002;
    let w = |s: &str| -> Vec<u16> { s.encode_utf16().chain(Some(0)).collect() };
    unsafe {
        let mut key: usize = 0;
        let sub = w("SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion");
        if RegOpenKeyExW(HKEY_LOCAL_MACHINE, sub.as_ptr(), 0, 0x20019, &mut key) != 0 {
            return "unknown".into();
        }
        let mut buf = [0u16; 128];
        let mut sz = (buf.len() * 2) as u32;
        let mut ty = 0u32;
        let name = w("CurrentBuild");
        let ok = RegQueryValueExW(key, name.as_ptr(), null_mut(), &mut ty,
                                  buf.as_mut_ptr() as *mut u8, &mut sz);
        RegCloseKey(key);
        if ok == 0 {
            String::from_utf16_lossy(&buf[..(sz as usize / 2).min(buf.len())])
                .trim_end_matches('\0').to_string()
        } else { "unknown".into() }
    }
}

unsafe extern "system" fn unhandled_filter(info: *mut EXCEPTION_POINTERS) -> i32 {
    if info.is_null() { return 0; }
    let rec = &*(*info).record;
    let addr = rec.address as usize;
    let mut detail = format!(
        "code=0x{:08X} flags=0x{:X} addr=0x{:X} params={:X} {:X}\n",
        rec.code, rec.flags, addr,
        rec.params.first().copied().unwrap_or(0),
        rec.params.get(1).copied().unwrap_or(0)
    );
    let mut hmod = null_mut();
    if GetModuleHandleExW(0x4 | 0x2, rec.address as *const u16, &mut hmod) != 0 {
        let mut buf = [0u16; 260];
        let n = GetModuleFileNameW(hmod, buf.as_mut_ptr(), buf.len() as u32);
        let m = String::from_utf16_lossy(&buf[..(n as usize).min(buf.len())]);
        detail.push_str(&format!("module={} rva=0x{:X}\n", m, addr.wrapping_sub(hmod as usize)));
    }
    if !(*info).context.is_null() {
        let ctx = (*info).context as *const u8;
        let rip = std::ptr::read_unaligned(ctx.add(0xF8) as *const u64);
        let rsp = std::ptr::read_unaligned(ctx.add(0x98) as *const u64);
        let rbp = std::ptr::read_unaligned(ctx.add(0xA0) as *const u64);
        detail.push_str(&format!("RIP=0x{:X} RSP=0x{:X} RBP=0x{:X}\n", rip, rsp, rbp));
    }
    dump_fatal("UNHANDLED EXCEPTION", &detail);
    0 // EXCEPTION_CONTINUE_SEARCH：仍交给系统 WER，保留 dump
}

/// 在 main 最开头调用一次
pub fn init(version: &str) {
    rotate();
    std::panic::set_hook(Box::new(|info| {
        let loc = info.location().map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
            .unwrap_or_default();
        let detail = format!("PANIC: {}\n@ {}\n{}", info, loc,
            std::backtrace::Backtrace::force_capture());
        dump_fatal("RUST PANIC", &detail);
    }));
    unsafe { SetUnhandledExceptionFilter(Some(unhandled_filter)); }
    let exe = std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_default();
    let pid = std::process::id();
    log(&format!("=== START {} | pid={} | os build={} | exe={} ===",
        version, pid, os_build(), exe));
}

pub fn shutdown() {
    log("=== EXIT ===");
}
