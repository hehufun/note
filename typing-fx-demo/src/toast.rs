//! Win10/11 官方通知栏（Toast），纯 WinRT COM，零外部依赖。
#![allow(non_snake_case, dead_code)]

use std::ffi::c_void;
use std::mem::zeroed;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicUsize, Ordering};

type HRESULT = i32;
type HSTRING = *mut c_void;

#[repr(C)]
#[derive(Clone, Copy)]
struct GUID { a: u32, b: u16, c: u16, d: [u8; 8] }
#[repr(C)]
struct PROPERTYKEY { fmtid: GUID, pid: u32 }
#[repr(C)]
struct PropVariant {
    vt: u16, r1: u16, r2: u16, r3: u16,
    pwszVal: *const u16,
    pad: [u8; 8],
}

const IID_MANAGER: GUID = GUID { a: 0x50ac103f, b: 0xd235, c: 0x4598,
    d: [0xbb, 0xef, 0x98, 0xfe, 0x4d, 0x1a, 0x3a, 0xd4] };
const IID_NOTIFIER: GUID = GUID { a: 0x75927b93, b: 0x03f3, c: 0x41ec,
    d: [0x91, 0xd3, 0x6e, 0x5b, 0xac, 0x1b, 0x38, 0xe7] };
const IID_FACTORY: GUID = GUID { a: 0x04124b20, b: 0x82c6, c: 0x4229,
    d: [0xb1, 0x09, 0xfd, 0x9e, 0xd4, 0x66, 0x2b, 0x53] };
const IID_XMLIO: GUID = GUID { a: 0x6cd0e74e, b: 0xee65, c: 0x4489,
    d: [0x9e, 0xbf, 0xca, 0x43, 0xe8, 0x7b, 0xa6, 0x37] };
const CLSID_SHELLLINK: GUID = GUID { a: 0x00021401, b: 0, c: 0,
    d: [0xc0, 0, 0, 0, 0, 0, 0, 0x46] };
const IID_SHELLLINK: GUID = GUID { a: 0x000214f9, b: 0, c: 0,
    d: [0xc0, 0, 0, 0, 0, 0, 0, 0x46] };
const IID_PROPSTORE: GUID = GUID { a: 0x886d8eeb, b: 0x8cf2, c: 0x4446,
    d: [0x8d, 0x02, 0xcd, 0xba, 0x1d, 0xbd, 0xcf, 0x99] };
const IID_PERSISTFILE: GUID = GUID { a: 0x0000010b, b: 0, c: 0,
    d: [0xc0, 0, 0, 0, 0, 0, 0, 0x46] };
const PKEY_AUMI: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID { a: 0x9f4c2855, b: 0x9f79, c: 0x4b39,
        d: [0xa8, 0xd0, 0xe1, 0xd4, 0x2d, 0xe1, 0xd5, 0xf3] },
    pid: 5,
};

const AUMI: &str = "hehu.typingfx";
const INVALID_FILE_ATTRIBUTES: u32 = u32::MAX;

static ACTIVATION_CB: AtomicUsize = AtomicUsize::new(0);

#[repr(C)]
struct HandlerVtbl {
    qi: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    addref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    invoke: unsafe extern "system" fn(*mut c_void, *mut c_void, *mut c_void) -> HRESULT,
}
#[repr(C)]
struct ActivatedHandler { vtbl: &'static HandlerVtbl }

unsafe extern "system" fn handler_qi(_this: *mut c_void, _riid: *const GUID, out: *mut *mut c_void) -> HRESULT {
    // 静态单例代理：对委托 IID 直接返回自身（不释放）
    *out = &HANDLER as *const _ as *mut c_void;
    0
}
unsafe extern "system" fn handler_addref(_this: *mut c_void) -> u32 { 2 }
unsafe extern "system" fn handler_release(_this: *mut c_void) -> u32 { 1 }
unsafe extern "system" fn handler_invoke(_this: *mut c_void, _sender: *mut c_void, _args: *mut c_void) -> HRESULT {
    let cb = ACTIVATION_CB.load(Ordering::Relaxed);
    if cb != 0 {
        let f: extern "C" fn() = std::mem::transmute(cb);
        f();
    }
    0
}
static HANDLER_VTBL: HandlerVtbl = HandlerVtbl {
    qi: handler_qi, addref: handler_addref,
    release: handler_release, invoke: handler_invoke,
};
static HANDLER: ActivatedHandler = ActivatedHandler { vtbl: &HANDLER_VTBL };

#[link(name = "ole32")]
extern "system" {
    fn CoCreateInstance(rclsid: *const GUID, outer: *mut c_void, clsctx: u32,
        riid: *const GUID, ppv: *mut *mut c_void) -> HRESULT;
}
#[link(name = "runtimeobject")]
extern "system" {
    fn RoGetActivationFactory(class: HSTRING, iid: *const GUID, out: *mut *mut c_void) -> HRESULT;
    fn RoActivateInstance(class: HSTRING, out: *mut *mut c_void) -> HRESULT;
    fn WindowsCreateString(src: *const u16, len: u32, out: *mut HSTRING) -> HRESULT;
    fn WindowsDeleteString(s: HSTRING) -> HRESULT;
}
#[link(name = "shell32")]
extern "system" {
    fn SetCurrentProcessExplicitAppUserModelID(appid: *const u16) -> HRESULT;
    fn GetEnvironmentVariableW(name: *const u16, out: *mut u16, size: u32) -> u32;
    fn GetFileAttributesW(path: *const u16) -> u32;
}
#[link(name = "kernel32")]
extern "system" {
    fn GetModuleFileNameW(module: *mut c_void, out: *mut u16, size: u32) -> u32;
}

fn wide(s: &str) -> Vec<u16> { s.encode_utf16().chain(Some(0)).collect() }

unsafe fn hstr(s: &str) -> HSTRING {
    let w = wide(s);
    let mut h = null_mut();
    if WindowsCreateString(w.as_ptr(), (w.len() - 1) as u32, &mut h) != 0 { return null_mut(); }
    h
}

unsafe fn vcall<T>(obj: *mut c_void, idx: usize) -> T {
    assert_eq!(std::mem::size_of::<T>(), std::mem::size_of::<usize>());
    let p = (*(obj as *const *const *const c_void)).add(idx);
    std::ptr::read(p as *const T)
}

unsafe fn qi(obj: *mut c_void, iid: *const GUID) -> *mut c_void {
    let f: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT = vcall(obj, 0);
    let mut out = null_mut();
    if f(obj, iid, &mut out) == 0 { out } else { null_mut() }
}

unsafe fn rel(obj: *mut c_void) {
    if obj.is_null() { return; }
    let f: unsafe extern "system" fn(*mut c_void) -> u32 = vcall(obj, 2);
    f(obj);
}

/// 在开始菜单安装带 AUMI 的快捷方式（桌面应用发 Toast 的必要条件），并绑定当前进程
pub unsafe fn init(activated: extern "C" fn()) {
    ACTIVATION_CB.store(activated as usize, Ordering::Relaxed);
    let mut appdata = [0u16; 260];
    let n = GetEnvironmentVariableW(wide("APPDATA").as_ptr(), appdata.as_mut_ptr(), 260) as usize;
    if n > 0 && n < 260 {
        let dir: String = appdata[..n].iter().map(|&u| char::from_u32(u as u32).unwrap_or('?')).collect();
        let lnk = format!("{}\\Microsoft\\Windows\\Start Menu\\Programs\\打字特效.lnk", dir);
        if GetFileAttributesW(wide(&lnk).as_ptr()) == INVALID_FILE_ATTRIBUTES {
            let mut exe = [0u16; 260];
            let m = GetModuleFileNameW(null_mut(), exe.as_mut_ptr(), 260) as usize;
            if m > 0 && m < 260 {
                let exe_str: String = exe[..m].iter().map(|&u| char::from_u32(u as u32).unwrap_or('?')).collect();
                let work = exe_str.rsplit_once('\\').map(|(d, _)| d).unwrap_or("");
                let mut sl = null_mut();
                if CoCreateInstance(&CLSID_SHELLLINK, null_mut(), 1, &IID_SHELLLINK, &mut sl) == 0 && !sl.is_null() {
                    let set_path: unsafe extern "system" fn(*mut c_void, *const u16) -> HRESULT = vcall(sl, 20);
                    let set_args: unsafe extern "system" fn(*mut c_void, *const u16) -> HRESULT = vcall(sl, 11);
                    let set_dir: unsafe extern "system" fn(*mut c_void, *const u16) -> HRESULT = vcall(sl, 9);
                    set_path(sl, exe.as_ptr());
                    set_args(sl, wide("").as_ptr());
                    set_dir(sl, wide(work).as_ptr());
                    let store = qi(sl, &IID_PROPSTORE);
                    if !store.is_null() {
                        let aumi_w = wide(AUMI);
                        let mut pv: PropVariant = zeroed();
                        pv.vt = 31; // VT_LPWSTR
                        pv.pwszVal = aumi_w.as_ptr();
                        let set_value: unsafe extern "system" fn(*mut c_void, *const PROPERTYKEY, *const PropVariant) -> HRESULT = vcall(store, 6);
                        let commit: unsafe extern "system" fn(*mut c_void) -> HRESULT = vcall(store, 7);
                        if set_value(store, &PKEY_AUMI, &pv) == 0 { commit(store); }
                        rel(store);
                    }
                    let pf = qi(sl, &IID_PERSISTFILE);
                    if !pf.is_null() {
                        let save: unsafe extern "system" fn(*mut c_void, *const u16, i32) -> HRESULT = vcall(pf, 6);
                        save(pf, wide(&lnk).as_ptr(), 1);
                        rel(pf);
                    }
                    rel(sl);
                }
            }
        }
    }
    SetCurrentProcessExplicitAppUserModelID(wide(AUMI).as_ptr());
}

/// 发送一条纯 emoji 系统通知；tag 固定使通知中心只保留最新一条
pub unsafe fn show(emoji: &str) {
    let hc = hstr("Windows.UI.Notifications.ToastNotificationManager");
    let mut mgr = null_mut();
    let ok = RoGetActivationFactory(hc, &IID_MANAGER, &mut mgr) == 0;
    WindowsDeleteString(hc);
    if !ok || mgr.is_null() { return; }

    let ha = hstr(AUMI);
    let create_notifier: unsafe extern "system" fn(*mut c_void, HSTRING, *mut *mut c_void) -> HRESULT = vcall(mgr, 7);
    let mut notifier = null_mut();
    let hr = create_notifier(mgr, ha, &mut notifier);
    WindowsDeleteString(ha);
    rel(mgr);
    if hr != 0 || notifier.is_null() { return; }

    let hx = hstr("Windows.Data.Xml.Dom.XmlDocument");
    let mut xml = null_mut();
    let ok = RoActivateInstance(hx, &mut xml) == 0;
    WindowsDeleteString(hx);
    if !ok || xml.is_null() { rel(notifier); return; }
    let xmlio = qi(xml, &IID_XMLIO);
    if xmlio.is_null() { rel(xml); rel(notifier); return; }
    let body = format!("<toast tag=\"typingfx\"><visual><binding template=\"ToastGeneric\"><text>{}</text></binding></visual><duration>short</duration></toast>", emoji);
    let hb = hstr(&body);
    let load_xml: unsafe extern "system" fn(*mut c_void, HSTRING) -> HRESULT = vcall(xmlio, 6);
    let hr = load_xml(xmlio, hb);
    WindowsDeleteString(hb);
    rel(xmlio);
    if hr != 0 { rel(xml); rel(notifier); return; }

    let hf = hstr("Windows.UI.Notifications.ToastNotification");
    let mut factory = null_mut();
    let ok = RoGetActivationFactory(hf, &IID_FACTORY, &mut factory) == 0;
    WindowsDeleteString(hf);
    if !ok || factory.is_null() { rel(xml); rel(notifier); return; }
    let create_toast: unsafe extern "system" fn(*mut c_void, *mut c_void, *mut *mut c_void) -> HRESULT = vcall(factory, 6);
    let mut toast = null_mut();
    let hr = create_toast(factory, xml, &mut toast);
    rel(factory);
    rel(xml);
    if hr != 0 || toast.is_null() { rel(notifier); return; }

    // IToastNotification::add_Activated（ABI 槽 11），点击通知时触发空回调（改用托盘右键菜单）
    let add_activated: unsafe extern "system" fn(*mut c_void, *mut c_void, *mut u64) -> HRESULT =
        vcall(toast, 11);
    let mut token = 0u64;
    add_activated(toast, &HANDLER as *const _ as *mut c_void, &mut token);

    let show_fn: unsafe extern "system" fn(*mut c_void, *mut c_void) -> HRESULT = vcall(notifier, 6);
    show_fn(notifier, toast);
    rel(toast);
    rel(notifier);
}
