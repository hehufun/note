//! 系统级打字特效 demo（Windows）
//! 低权限：WH_KEYBOARD_LL 低级键盘钩子，无需管理员、无需 DLL 注入。
//! 渲染：覆盖整个虚拟桌面（多屏）的透明分层窗口 + 32bpp DIB，空闲停帧。
//! 抛射物：GDI+ 用系统 emoji 字体栅格化的彩色 sprite，软件旋转贴图。
//! 晃动：不抓屏、不碰其他窗口，靠抖动叠层本身 + 边缘光晕制造视觉晃动错觉。
//! 退出：系统托盘右键菜单「退出」。

#![allow(non_snake_case, non_camel_case_types)]
#![windows_subsystem = "windows"]

use std::ffi::c_void;
use std::mem::{size_of, zeroed};
use std::ptr::{null, null_mut};
use std::time::{Duration, Instant};

// ---------- Win32 类型 ----------
type HWND = *mut c_void;
type HDC = *mut c_void;
type HINSTANCE = *mut c_void;
type HHOOK = *mut c_void;
type HBITMAP = *mut c_void;
type HBRUSH = *mut c_void;
type HMENU = *mut c_void;
type LRESULT = isize;
type WPARAM = usize;
type LPARAM = isize;
type ULONG_PTR = usize;

type WNDPROC = Option<unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT>;

#[repr(C)]
#[derive(Clone, Copy)]
struct POINT { x: i32, y: i32 }
#[repr(C)]
struct SIZE { cx: i32, cy: i32 }
#[repr(C)]
#[derive(Clone, Copy)]
struct RECT { left: i32, top: i32, right: i32, bottom: i32 }
#[repr(C)]
struct GUITHREADINFO {
    cbSize: u32, flags: u32,
    hwndActive: HWND, hwndFocus: HWND, hwndCapture: HWND,
    hwndMenuOwner: HWND, hwndMoveSize: HWND, hwndCaret: HWND,
    rcCaret: RECT,
}
#[repr(C)]
struct MSG {
    hwnd: HWND, message: u32, wParam: WPARAM, lParam: LPARAM,
    time: u32, pt: POINT, lPrivate: u32,
}
#[repr(C)]
struct WNDCLASSW {
    style: u32,
    lpfnWndProc: WNDPROC,
    cbClsExtra: i32,
    cbWndExtra: i32,
    hInstance: HINSTANCE,
    hIcon: *mut c_void,
    hCursor: *mut c_void,
    hbrBackground: HBRUSH,
    lpszMenuName: *const u16,
    lpszClassName: *const u16,
}
#[repr(C)]
struct BITMAPINFOHEADER {
    biSize: u32, biWidth: i32, biHeight: i32, biPlanes: u16, biBitCount: u16,
    biCompression: u32, biSizeImage: u32, biXPelsPerMeter: i32, biYPelsPerMeter: i32,
    biClrUsed: u32, biClrImportant: u32,
}
#[repr(C)]
struct BITMAPINFO { bmiHeader: BITMAPINFOHEADER, bmiColors: [u32; 1] }
#[repr(C)]
struct BLENDFUNCTION { BlendOp: u8, BlendFlags: u8, SourceConstantAlpha: u8, AlphaFormat: u8 }
#[repr(C)]
struct KBDLLHOOKSTRUCT {
    vkCode: u32, scanCode: u32, flags: u32, time: u32, dwExtraInfo: usize,
}
#[repr(C)]
struct NOTIFYICONDATAW {
    cbSize: u32,
    hWnd: HWND,
    uID: u32,
    uFlags: u32,
    uCallbackMessage: u32,
    hIcon: *mut c_void,
    szTip: [u16; 128],
    dwState: u32,
    dwStateMask: u32,
    szInfo: [u16; 256],
    uTimeoutOrVersion: u32,
    szInfoTitle: [u16; 64],
    dwInfoFlags: u32,
    guidItem: [u32; 4],
    hBalloonIcon: *mut c_void,
}
#[repr(C)]
struct ICONINFO {
    fIcon: i32,
    xHotspot: u32,
    yHotspot: u32,
    hbmMask: HBITMAP,
    hbmColor: HBITMAP,
}
#[repr(C)]
struct GpStartupInput {
    version: u32,
    debugEventCallback: *mut c_void,
    suppressBackgroundThread: i32,
    suppressExternalCodecs: i32,
}
#[repr(C)]
struct GpRectF { x: f32, y: f32, w: f32, h: f32 }

// ---------- 常量 ----------
const WH_KEYBOARD_LL: i32 = 13;
const HC_ACTION: i32 = 0;
const WM_KEYDOWN: u32 = 0x0100;
const WM_CLOSE: u32 = 0x0010;
const WM_DESTROY: u32 = 0x0002;
const WM_QUIT: u32 = 0x0012;
const WM_RBUTTONUP: u32 = 0x0205;
const WM_LBUTTONUP: u32 = 0x0202;
const WM_NULL: u32 = 0x0000;
const WM_APP_TRAY: u32 = 0x8001;
const PM_REMOVE: u32 = 0x0001;
const WS_POPUP: u32 = 0x8000_0000;
const WS_EX_LAYERED: u32 = 0x0008_0000;
const WS_EX_TOPMOST: u32 = 0x0000_0008;
const WS_EX_TRANSPARENT: u32 = 0x0000_0020;
const WS_EX_NOACTIVATE: u32 = 0x0800_0000;
const WS_EX_TOOLWINDOW: u32 = 0x0000_0080;
const SW_SHOWNOACTIVATE: i32 = 4;
const ULW_ALPHA: u32 = 0x0000_0002;
const AC_SRC_OVER: u8 = 0;
const AC_SRC_ALPHA: u8 = 1;
const BI_RGB: u32 = 0;
const DIB_RGB_COLORS: u32 = 0;
const SM_XVIRTUALSCREEN: i32 = 76;
const SM_YVIRTUALSCREEN: i32 = 77;
const SM_CXVIRTUALSCREEN: i32 = 78;
const SM_CYVIRTUALSCREEN: i32 = 79;
const VK_BACK: u32 = 0x08;
const VK_RETURN: u32 = 0x0D;
const VK_DELETE: u32 = 0x2E;
const LLKHF_UP: u32 = 0x80;
const NIM_ADD: u32 = 0;
const NIM_DELETE: u32 = 2;
const NIF_MESSAGE: u32 = 0x01;
const NIF_ICON: u32 = 0x02;
const NIF_TIP: u32 = 0x04;
const IDI_APPLICATION: usize = 32512;
const MF_STRING: u32 = 0;
const MF_SEPARATOR: u32 = 0x0000_0800;
const MF_DISABLED: u32 = 0x0000_0002;
const MF_GRAYED: u32 = 0x0000_0001;
const TPM_LEFTALIGN: u32 = 0x0000;
const TPM_RETURNCMD: u32 = 0x0100;
const IDM_EXIT: WPARAM = 1;
const PIXELFORMAT_32ARGB: i32 = 0x26200A;
const FONTSTYLE_REGULAR: i32 = 0;
const UNIT_PIXEL: i32 = 2;

// 连击分级：只改 LV1，LV2 与上限自动 +20 递推（与 fx.js 一致）
const LV1: u32 = 16;
const LV2: u32 = LV1 + 20;
const COMBO_CAP: u32 = LV2 + 20;
const COMBO_WINDOW_MS: u128 = 420;

const MARGIN: i32 = 80; // 叠层比虚拟桌面大一圈，抖动时不会露边

/// 虚拟桌面矩形（多屏时各屏可负坐标）
#[derive(Clone, Copy)]
struct Desktop { x: i32, y: i32, w: i32, h: i32 }

// ---------- FFI ----------
#[link(name = "user32")]
extern "system" {
    fn RegisterClassW(lpWndClass: *const WNDCLASSW) -> u16;
    fn CreateWindowExW(dwExStyle: u32, lpClassName: *const u16, lpWindowName: *const u16,
        dwStyle: u32, x: i32, y: i32, w: i32, h: i32, hWndParent: HWND, hMenu: HMENU,
        hInstance: HINSTANCE, lpParam: *mut c_void) -> HWND;
    fn DestroyWindow(hWnd: HWND) -> i32;
    fn DefWindowProcW(hWnd: HWND, Msg: u32, wParam: WPARAM, lParam: LPARAM) -> LRESULT;
    fn ShowWindow(hWnd: HWND, nCmdShow: i32) -> i32;
    fn PeekMessageW(lpMsg: *mut MSG, hWnd: HWND, wMsgFilterMin: u32, wMsgFilterMax: u32,
        wRemoveMsg: u32) -> i32;
    fn TranslateMessage(lpMsg: *const MSG) -> i32;
    fn DispatchMessageW(lpMsg: *const MSG) -> LRESULT;
    fn PostQuitMessage(nExitCode: i32);
    fn PostMessageW(hWnd: HWND, Msg: u32, wParam: WPARAM, lParam: LPARAM) -> i32;
    fn GetSystemMetrics(nIndex: i32) -> i32;
    fn GetCursorPos(lpPoint: *mut POINT) -> i32;
    fn GetForegroundWindow() -> HWND;
    fn GetWindowThreadProcessId(hWnd: HWND, lpdwProcessId: *mut u32) -> u32;
    fn GetGUIThreadInfo(idThread: u32, lpgui: *mut GUITHREADINFO) -> i32;
    fn GetDC(hWnd: HWND) -> HDC;
    fn ReleaseDC(hWnd: HWND, hDC: HDC) -> i32;
    fn UpdateLayeredWindow(hWnd: HWND, hdcDst: HDC, pptDst: *const POINT, psize: *const SIZE,
        hdcSrc: HDC, pptSrc: *const POINT, crKey: u32, pblend: *const BLENDFUNCTION,
        dwFlags: u32) -> i32;
    fn SetWindowsHookExW(idHook: i32, lpfn: Option<unsafe extern "system" fn(i32, WPARAM, LPARAM) -> LRESULT>,
        hMod: HINSTANCE, dwThreadId: u32) -> HHOOK;
    fn CallNextHookEx(hhk: HHOOK, nCode: i32, wParam: WPARAM, lParam: LPARAM) -> LRESULT;
    fn UnhookWindowsHookEx(hhk: HHOOK) -> i32;
    fn GetModuleHandleW(lpModuleName: *const u16) -> HINSTANCE;
    fn LoadIconW(hInstance: HINSTANCE, lpIconName: *const u16) -> *mut c_void;
    fn CreatePopupMenu() -> HMENU;
    fn AppendMenuW(hMenu: HMENU, uFlags: u32, uIDNewItem: WPARAM, lpNewItem: *const u16) -> i32;
    fn TrackPopupMenu(hMenu: HMENU, uFlags: u32, x: i32, y: i32, nReserved: i32,
        hWnd: HWND, prcRect: *const RECT) -> i32;
    fn DestroyMenu(hMenu: HMENU) -> i32;
    fn SetForegroundWindow(hWnd: HWND) -> i32;
    fn CreateIconIndirect(piconinfo: *const ICONINFO) -> *mut c_void;
    fn DestroyIcon(hIcon: *mut c_void) -> i32;
}

#[link(name = "shell32")]
extern "system" {
    fn Shell_NotifyIconW(dwMessage: u32, lpData: *const NOTIFYICONDATAW) -> i32;
}

#[link(name = "gdi32")]
extern "system" {
    fn CreateCompatibleDC(hdc: HDC) -> HDC;
    fn CreateDIBSection(hdc: HDC, pbmi: *const BITMAPINFO, usage: u32, ppvBits: *mut *mut c_void,
        hSection: *mut c_void, offset: u32) -> HBITMAP;
    fn SelectObject(hdc: HDC, hgdiobj: *mut c_void) -> *mut c_void;
    fn DeleteObject(hObject: *mut c_void) -> i32;
    fn DeleteDC(hdc: HDC) -> i32;
}

#[link(name = "gdiplus")]
extern "system" {
    fn GdiplusStartup(token: *mut ULONG_PTR, input: *const GpStartupInput, output: *mut c_void) -> i32;
    fn GdiplusShutdown(token: ULONG_PTR);
    fn GdipCreateBitmapFromScan0(width: i32, height: i32, stride: i32, format: i32,
        scan0: *mut u8, bitmap: *mut *mut c_void) -> i32;
    fn GdipGetImageGraphicsContext(image: *mut c_void, graphics: *mut *mut c_void) -> i32;
    fn GdipCreateFontFamilyFromName(name: *const u16, fontCollection: *mut c_void,
        family: *mut *mut c_void) -> i32;
    fn GdipCreateFont(family: *mut c_void, emSize: f32, style: i32, unit: i32,
        font: *mut *mut c_void) -> i32;
    fn GdipCreateSolidFill(color: u32, brush: *mut *mut c_void) -> i32;
    fn GdipCreateStringFormat(attributes: i32, language: u16, format: *mut *mut c_void) -> i32;
    fn GdipDrawString(graphics: *mut c_void, text: *const u16, length: i32, font: *mut c_void,
        layoutRect: *const GpRectF, format: *mut c_void, brush: *mut c_void) -> i32;
    fn GdipDeleteFont(font: *mut c_void) -> i32;
    fn GdipDeleteFontFamily(family: *mut c_void) -> i32;
    fn GdipDeleteBrush(brush: *mut c_void) -> i32;
    fn GdipDeleteStringFormat(format: *mut c_void) -> i32;
    fn GdipDeleteGraphics(graphics: *mut c_void) -> i32;
    fn GdipDisposeImage(image: *mut c_void) -> i32;
}

// ---------- 钩子 → 主线程通道 ----------
struct KeyEvt { vk: u32 }

unsafe extern "system" fn hook_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION && wparam == WM_KEYDOWN as usize {
        let kb = &*(lparam as *const KBDLLHOOKSTRUCT);
        // 不去抖：按住键的自动重复也逐次触发（与网页版每次输入一致）
        if (kb.flags & LLKHF_UP) == 0 && is_typing_key(kb.vkCode) {
            if let Some(tx) = TX.get() { let _ = tx.send(KeyEvt { vk: kb.vkCode }); }
        }
    }
    CallNextHookEx(null_mut(), code, wparam, lparam)
}

fn is_typing_key(vk: u32) -> bool {
    matches!(vk,
        0x08 | 0x09 | 0x0D | 0x20 |
        0x30..=0x39 | 0x41..=0x5A | 0xBA..=0xC0 | 0xDB..=0xDF | 0x2E)
}

use std::sync::mpsc::{self, Sender};
use std::sync::OnceLock;
static TX: OnceLock<Sender<KeyEvt>> = OnceLock::new();

/// 当前输入焦点的插入符屏幕坐标（真实打字位置）；拿不到回退鼠标。
fn caret_screen_pos() -> POINT {
    unsafe {
        let fg = GetForegroundWindow();
        if !fg.is_null() {
            let tid = GetWindowThreadProcessId(fg, null_mut());
            if tid != 0 {
                let mut gti: GUITHREADINFO = zeroed();
                gti.cbSize = size_of::<GUITHREADINFO>() as u32;
                if GetGUIThreadInfo(tid, &mut gti) != 0 && !gti.hwndCaret.is_null() {
                    let r = gti.rcCaret;
                    return POINT { x: r.right, y: r.bottom };
                }
            }
        }
    }
    let mut p = POINT { x: 0, y: 0 };
    unsafe { GetCursorPos(&mut p); }
    p
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_DESTROY => { PostQuitMessage(0); return 0; }
        WM_CLOSE => { DestroyWindow(hwnd); return 0; }
        WM_APP_TRAY => {
            if lparam as u32 == WM_RBUTTONUP || lparam as u32 == WM_LBUTTONUP {
                let mut pt = POINT { x: 0, y: 0 };
                GetCursorPos(&mut pt);
                let menu = CreatePopupMenu();
                if !menu.is_null() {
                    // 标题（禁用）+ 分隔线 + 退出
                    let title: Vec<u16> = "打字特效 · Typing FX\0".encode_utf16().collect();
                    AppendMenuW(menu, MF_STRING | MF_DISABLED | MF_GRAYED, 0, title.as_ptr());
                    AppendMenuW(menu, MF_SEPARATOR, 0, null());
                    let label: Vec<u16> = "退出\0".encode_utf16().collect();
                    AppendMenuW(menu, MF_STRING, IDM_EXIT, label.as_ptr());
                    SetForegroundWindow(hwnd); // 让菜单点击后能正常关闭
                    let cmd = TrackPopupMenu(menu, TPM_LEFTALIGN | TPM_RETURNCMD,
                                             pt.x, pt.y, 0, hwnd, null());
                    PostMessageW(hwnd, WM_NULL, 0, 0);
                    DestroyMenu(menu);
                    if cmd == IDM_EXIT as i32 { DestroyWindow(hwnd); }
                }
            }
            return 0;
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

// ---------- Emoji sprite（GDI+ 栅格化系统字体 + 官方 CPAL 配色染色） ----------
struct EmojiSprite { data: Vec<u8>, w: usize, h: usize }

/// Segoe UI Emoji 官方调色板（CPAL 实测值）；每项至少两色用于渐变（单色 emoji 补提亮色）。
const EMOJI_PAL: [&[[u8; 3]]; 12] = [
    &[[255, 103, 35], [255, 176, 46]],                                   // 🔥
    &[[249, 194, 60], [255, 240, 150]],                                  // ✨
    &[[249, 194, 60], [63, 95, 255], [109, 69, 52], [247, 10, 141]],     // 🎉
    &[[248, 49, 47], [252, 213, 63]],                                    // 💥
    &[[252, 213, 63], [255, 245, 180]],                                  // 🌟
    &[[202, 11, 74], [244, 244, 244], [131, 203, 255], [255, 130, 87]],  // 🚀
    &[[255, 130, 45], [255, 214, 90]],                                   // ⚡
    &[[248, 49, 47], [255, 176, 46], [255, 244, 120], [0, 210, 106], [63, 95, 255], [141, 101, 197]], // 🌈
    &[[255, 176, 46], [187, 29, 128], [64, 42, 50]],                     // 😀
    &[[249, 194, 60], [255, 176, 46]],                                   // 💫
    &[[249, 194, 60], [109, 69, 52]],                                    // 🎊
    &[[252, 213, 63], [255, 245, 180]],                                  // ⭐
];

/// 用 Segoe UI Emoji 画到 64x64 ARGB DIB（白色蒙版），按官方色垂直渐变染色，裁掉透明边。
unsafe fn make_emoji_sprite(token: ULONG_PTR, ch: &str, px: f32, pal: &[[u8; 3]]) -> Option<EmojiSprite> {
    const SS: usize = 64;
    let family_name: Vec<u16> = "Segoe UI Emoji\0".encode_utf16().collect();
    let fallback_name: Vec<u16> = "Segoe UI Symbol\0".encode_utf16().collect();
    let mut family = null_mut();
    if GdipCreateFontFamilyFromName(family_name.as_ptr(), null_mut(), &mut family) != 0 {
        if GdipCreateFontFamilyFromName(fallback_name.as_ptr(), null_mut(), &mut family) != 0 {
            return None;
        }
    }
    let mut font = null_mut();
    let mut brush = null_mut();
    let mut format = null_mut();
    if GdipCreateFont(family, px, FONTSTYLE_REGULAR, UNIT_PIXEL, &mut font) != 0
        || GdipCreateSolidFill(0xFFFF_FFFF, &mut brush) != 0
        || GdipCreateStringFormat(0, 0, &mut format) != 0 {
        if !font.is_null() { GdipDeleteFont(font); }
        if !brush.is_null() { GdipDeleteBrush(brush); }
        if !format.is_null() { GdipDeleteStringFormat(format); }
        GdipDeleteFontFamily(family);
        return None;
    }

    let mut data = vec![0u8; SS * SS * 4];
    let mut bmp = null_mut();
    let mut gfx = null_mut();
    let ok = GdipCreateBitmapFromScan0(SS as i32, SS as i32, (SS * 4) as i32,
                PIXELFORMAT_32ARGB, data.as_mut_ptr(), &mut bmp) == 0
        && GdipGetImageGraphicsContext(bmp, &mut gfx) == 0;
    if ok {
        let rect = GpRectF { x: 0.0, y: 0.0, w: SS as f32, h: SS as f32 };
        let text: Vec<u16> = ch.encode_utf16().collect();
        GdipDrawString(gfx, text.as_ptr(), text.len() as i32, font,
                       &rect, format, brush);
    }
    GdipDeleteGraphics(gfx);
    GdipDisposeImage(bmp);
    GdipDeleteFont(font);
    GdipDeleteFontFamily(family);
    GdipDeleteBrush(brush);
    GdipDeleteStringFormat(format);
    let _ = token;
    if !ok { return None; }

    // 白色蒙版 → 按官方色垂直渐变染色（预乘 alpha）
    for y in 0..SS {
        let fy = (y as f32 / SS as f32) * (pal.len() as f32 - 1.0);
        let k = (fy as usize).min(pal.len() - 2);
        let t = fy - k as f32;
        let c0 = pal[k]; let c1 = pal[k + 1];
        let cr = c0[0] as f32 * (1.0 - t) + c1[0] as f32 * t;
        let cg = c0[1] as f32 * (1.0 - t) + c1[1] as f32 * t;
        let cb = c0[2] as f32 * (1.0 - t) + c1[2] as f32 * t;
        for x in 0..SS {
            let idx = (y * SS + x) * 4;
            let a = data[idx + 3] as u16;
            if a == 0 { continue; }
            data[idx]     = (cb * a as f32 / 255.0) as u8; // B
            data[idx + 1] = (cg * a as f32 / 255.0) as u8; // G
            data[idx + 2] = (cr * a as f32 / 255.0) as u8; // R
        }
    }

    // 裁掉全透明边（alpha > 6 视为有效）
    let mut x0 = SS; let mut y0 = SS; let mut x1 = 0usize; let mut y1 = 0usize;
    for y in 0..SS {
        for x in 0..SS {
            if data[(y * SS + x) * 4 + 3] > 6 {
                if x < x0 { x0 = x; } if x > x1 { x1 = x; }
                if y < y0 { y0 = y; } if y > y1 { y1 = y; }
            }
        }
    }
    if x1 < x0 || y1 < y0 { return None; }
    let w = x1 - x0 + 1; let h = y1 - y0 + 1;
    let mut cropped = Vec::with_capacity(w * h * 4);
    for y in y0..=y1 {
        let row = &data[(y * SS + x0) * 4..(y * SS + x1 + 1) * 4];
        cropped.extend_from_slice(row);
    }
    Some(EmojiSprite { data: cropped, w, h })
}

/// 托盘图标 + 其依赖的位图（位图必须活到图标销毁，否则图标失效/托盘闪烁）。
struct TrayIcon { hicon: *mut c_void, hbm_color: HBITMAP, hbm_mask: HBITMAP }

impl TrayIcon {
    fn destroy(&self) {
        unsafe {
            DestroyIcon(self.hicon);
            DeleteObject(self.hbm_color);
            DeleteObject(self.hbm_mask);
        }
    }
}

/// 用彩色 emoji sprite 生成 32x32 托盘图标（透明底、预乘 ARGB → HICON）。
unsafe fn make_tray_icon(sp: &EmojiSprite) -> Option<TrayIcon> {
    if sp.w == 0 || sp.h == 0 { return None; }
    const S: i32 = 32;
    let hdc = CreateCompatibleDC(null_mut());
    // 自底向上 DIB（biHeight 正值，GDI 图标惯例）
    let mut bi: BITMAPINFO = zeroed();
    bi.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
    bi.bmiHeader.biWidth = S; bi.bmiHeader.biHeight = S;
    bi.bmiHeader.biPlanes = 1; bi.bmiHeader.biBitCount = 32;
    bi.bmiHeader.biCompression = BI_RGB;
    let mut cb_bits: *mut c_void = null_mut();
    let hbm_color = CreateDIBSection(hdc, &bi, DIB_RGB_COLORS, &mut cb_bits, null_mut(), 0);
    if hbm_color.is_null() || cb_bits.is_null() { DeleteDC(hdc); return None; }
    let dst = std::slice::from_raw_parts_mut(cb_bits as *mut u8, (S as usize) * (S as usize) * 4);
    std::ptr::write_bytes(dst.as_mut_ptr(), 0, dst.len());
    // 等比缩放居中（sprite 是 top-down，写到自底向上 DIB 时翻转 Y）
    let scale = ((S - 4) as f32 / sp.w as f32).min((S - 4) as f32 / sp.h as f32);
    let dw = sp.w as f32 * scale; let dh = sp.h as f32 * scale;
    let ox = (S as f32 - dw) * 0.5; let oy = (S as f32 - dh) * 0.5;
    for y in 0..dh as i32 {
        for x in 0..dw as i32 {
            let sx = (x as f32 / scale) as usize;
            let sy = (y as f32 / scale) as usize;
            if sx >= sp.w || sy >= sp.h { continue; }
            let si = (sy * sp.w + sx) * 4;
            // 自底向上：第 0 行在缓冲区底部
            let dy = S - 1 - (y + oy as i32);
            let di = ((dy * S + x + ox as i32) * 4) as usize;
            if dy >= 0 && di + 3 < dst.len() {
                dst[di] = sp.data[si]; dst[di + 1] = sp.data[si + 1];
                dst[di + 2] = sp.data[si + 2]; dst[di + 3] = sp.data[si + 3];
            }
        }
    }
    // 掩码位图（全 0 = 用 alpha 通道）
    bi.bmiHeader.biBitCount = 1;
    let mut mb_bits: *mut c_void = null_mut();
    let hbm_mask = CreateDIBSection(hdc, &bi, DIB_RGB_COLORS, &mut mb_bits, null_mut(), 0);
    DeleteDC(hdc);
    if hbm_mask.is_null() { DeleteObject(hbm_color); return None; }
    let mlen = (((S + 31) / 32) * 4 * S) as usize;
    if !mb_bits.is_null() { std::ptr::write_bytes(mb_bits as *mut u8, 0, mlen); }
    let ii = ICONINFO {
        fIcon: 1, xHotspot: 0, yHotspot: 0, hbmMask: hbm_mask, hbmColor: hbm_color,
    };
    let hicon = CreateIconIndirect(&ii);
    if hicon.is_null() { DeleteObject(hbm_color); DeleteObject(hbm_mask); return None; }
    // 位图必须保留到图标销毁（不能提前删）
    Some(TrayIcon { hicon, hbm_color, hbm_mask })
}

/// 旋转 + 缩放 + alpha 贴图（sprite 为预乘 ARGB，buf 同样预乘）。
unsafe fn blit_emoji(buf: &mut [u8], bw: usize, bh: usize, sp: &EmojiSprite,
                     cx: f32, cy: f32, size: f32, ang: f32, alpha: f32) {
    if alpha <= 0.01 || sp.w == 0 || sp.h == 0 { return; }
    let scale = size / sp.h as f32;
    if scale <= 0.0 { return; }
    let cs = ang.cos(); let sn = ang.sin();
    let reach = (size * 0.82) as i32 + 2;
    let x0 = (cx - reach as f32) as i32; let x1 = (cx + reach as f32) as i32;
    let y0 = (cy - reach as f32) as i32; let y1 = (cy + reach as f32) as i32;
    let hw = sp.w as f32 * 0.5; let hh = sp.h as f32 * 0.5;
    for y in y0.max(0)..y1.min(bh as i32) {
        for x in x0.max(0)..x1.min(bw as i32) {
            let dx = x as f32 + 0.5 - cx; let dy = y as f32 + 0.5 - cy;
            let lx = dx * cs + dy * sn; let ly = -dx * sn + dy * cs;
            let sx = (lx / scale + hw) as i32;
            let sy = (ly / scale + hh) as i32;
            if sx < 0 || sy < 0 || sx >= sp.w as i32 || sy >= sp.h as i32 { continue; }
            let si = (sy as usize * sp.w + sx as usize) * 4;
            let sa = sp.data[si + 3] as f32 / 255.0 * alpha;
            if sa <= 0.004 { continue; }
            let bi = (y as usize * bw + x as usize) * 4;
            if bi + 3 >= buf.len() { continue; }
            let inv = 1.0 - sa;
            for c in 0..3 {
                let src = sp.data[si + c] as f32 * alpha; // sprite 已预乘，再乘动画 alpha
                buf[bi + c] = (src + buf[bi + c] as f32 * inv).min(255.0) as u8;
            }
            buf[bi + 3] = (sa * 255.0 + buf[bi + 3] as f32 * inv).min(255.0) as u8;
        }
    }
}

// ---------- 特效状态 ----------
struct Particle {
    x: f32, y: f32, px: f32, py: f32, vx: f32, vy: f32,
    life: f32, decay: f32, size: f32, angle: f32, spin: f32,
    emoji: usize, trail: [u8; 3],
}
struct Wave { x: f32, y: f32, r: f32, vr: f32, life: f32, color: [u8; 3] }

struct FxState {
    last: Instant,
    combo: u32,
    tier: u8,
    particles: Vec<Particle>, // x/y 相对当前原点
    waves: Vec<Wave>,
    origin: (f32, f32),       // buffer 坐标，每帧跟随 caret
    fixed_origin: Option<(f32, f32)>, // 自检用：固定原点
    desk: Desktop,
    rng: u64,
    clean: bool,
}

impl FxState {
    fn new(desk: Desktop) -> Self {
        Self {
            last: Instant::now() - Duration::from_secs(10),
            combo: 0, tier: 0, particles: Vec::new(), waves: Vec::new(),
            origin: (-1000.0, -1000.0), fixed_origin: None,
            desk, rng: 0x9E37_79B9_7F4A_7C15, clean: true,
        }
    }
    fn rand(&mut self) -> u64 {
        let mut x = self.rng;
        x ^= x << 13; x ^= x >> 7; x ^= x << 17;
        self.rng = x;
        x
    }
    fn f01(&mut self) -> f32 { (self.rand() & 0xFFFF) as f32 / 65535.0 }

    /// 屏幕坐标 → buffer 坐标：减去虚拟桌面原点，加上外扩边距。
    fn update_origin(&mut self) {
        if let Some(o) = self.fixed_origin { self.origin = o; return; }
        let p = caret_screen_pos();
        self.origin = ((p.x - self.desk.x + MARGIN) as f32,
                       (p.y - self.desk.y + MARGIN) as f32);
    }

    fn on_key(&mut self, ev: &KeyEvt, n_emoji: usize) {
        self.clean = false;
        self.update_origin();
        let now = Instant::now();
        self.combo = if now.duration_since(self.last).as_millis() < COMBO_WINDOW_MS {
            (self.combo + 1).min(COMBO_CAP)
        } else { 1 };
        self.last = now;
        self.tier = if self.combo >= LV2 { 2 } else if self.combo >= LV1 { 1 } else { 0 };

        let del = ev.vk == VK_BACK || ev.vk == VK_DELETE;
        let enter = ev.vk == VK_RETURN;
        if self.tier > 0 {
            // Lv1+ 每次按键加一圈扩散冲击波
            let wc = if del { [255, 80, 70] } else if enter { [255, 220, 80] } else { [120, 210, 255] };
            self.waves.push(Wave { x: 0.0, y: 0.0, r: 4.0,
                vr: 3.2 + self.combo as f32 * 0.12, life: 1.0, color: wc });
            if self.waves.len() > 24 { self.waves.remove(0); }
        }

        // 抛射彩色 emoji：删除偏向「爆/火」子集，插入用全集
        let n = ((3 + self.combo / 5) as usize).min(16);
        let trail: [u8; 3] = if del { [255, 110, 80] } else if enter { [255, 220, 100] } else { [180, 220, 255] };
        for _ in 0..n {
            let a = self.f01() * std::f32::consts::TAU;
            let d = 16.0 + self.f01() * (62.0 + self.combo as f32 * 3.0);
            let ei = if del {
                [9usize, 10, 11, 12][(self.rand() as usize) % 4].min(n_emoji.saturating_sub(1))
            } else {
                (self.rand() as usize) % n_emoji.max(1)
            };
            let size = (26.0 + self.combo as f32 * 0.30 + self.f01() * 7.0).min(46.0);
            let decay = 0.016 + self.f01() * 0.012;
            let angle = self.f01() * std::f32::consts::TAU;
            let spin = (self.f01() - 0.5) * 0.14;
            self.particles.push(Particle {
                x: 0.0, y: 0.0, px: 0.0, py: 0.0,
                vx: a.cos() * d,
                vy: a.sin() * d - if del { 0.0 } else { 22.0 },
                life: 1.0, decay,
                size, angle,
                spin, emoji: ei, trail,
            });
        }
        if self.particles.len() > 360 { self.particles.drain(0..self.particles.len() - 360); }
    }
}

// ---------- 像素绘制（预乘 alpha，BGRA） ----------
unsafe fn add_px(buf: &mut [u8], w: usize, h: usize, x: i32, y: i32, c: [u8; 3], a: f32) {
    if x < 0 || y < 0 || x >= w as i32 || y >= h as i32 || a <= 0.0 { return; }
    let idx = ((y as usize) * w + x as usize) * 4;
    if idx + 3 >= buf.len() { return; }
    let av = (a.clamp(0.0, 1.0) * 255.0) as u16;
    buf[idx]     = buf[idx].saturating_add((c[2] as u16 * av / 255) as u8);
    buf[idx + 1] = buf[idx + 1].saturating_add((c[1] as u16 * av / 255) as u8);
    buf[idx + 2] = buf[idx + 2].saturating_add((c[0] as u16 * av / 255) as u8);
    buf[idx + 3] = buf[idx + 3].saturating_add(av as u8);
}

unsafe fn draw_rect(buf: &mut [u8], w: usize, h: usize, x0: i32, y0: i32, x1: i32, y1: i32,
                    c: [u8; 3], a: f32) {
    for y in y0.max(0)..y1.min(h as i32) {
        for x in x0.max(0)..x1.min(w as i32) { add_px(buf, w, h, x, y, c, a); }
    }
}

// 扩散圆环冲击波
unsafe fn draw_wave(buf: &mut [u8], w: usize, h: usize, cx: f32, cy: f32, r: f32,
                    thick: f32, c: [u8; 3], a: f32) {
    let reach = r + thick + 2.0;
    let x0 = (cx - reach) as i32; let x1 = (cx + reach) as i32;
    let y0 = (cy - reach) as i32; let y1 = (cy + reach) as i32;
    for y in y0.max(0)..y1.min(h as i32) {
        for x in x0.max(0)..x1.min(w as i32) {
            let dx = x as f32 + 0.5 - cx; let dy = y as f32 + 0.5 - cy;
            let d = (dx * dx + dy * dy).sqrt();
            let diff = (d - r).abs();
            if diff <= thick * 0.5 { add_px(buf, w, h, x, y, c, a * (1.0 - diff / (thick * 0.5))); }
        }
    }
}

fn render_frame(
    buf: &mut [u8], bw: usize, bh: usize, state: &mut FxState, emojis: &[EmojiSprite],
    hdc_mem: HDC, hdc_screen: HDC, hwnd: HWND,
) {
    let desk = state.desk;
    let now = Instant::now();
    if now.duration_since(state.last).as_millis() > COMBO_WINDOW_MS as u128 {
        state.combo = 0; state.tier = 0;
    }

    // 静止：提交一帧全透明并回正窗口位置，避免定格在抖动偏移上
    if state.particles.is_empty() && state.waves.is_empty() && state.tier == 0 {
        if !state.clean {
            unsafe {
                std::ptr::write_bytes(buf.as_mut_ptr(), 0, buf.len());
                let dst = POINT { x: desk.x - MARGIN, y: desk.y - MARGIN };
                let sz = SIZE { cx: bw as i32, cy: bh as i32 };
                let src = POINT { x: 0, y: 0 };
                let blend = BLENDFUNCTION {
                    BlendOp: AC_SRC_OVER, BlendFlags: 0, SourceConstantAlpha: 0, AlphaFormat: AC_SRC_ALPHA,
                };
                UpdateLayeredWindow(hwnd, hdc_screen, &dst, &sz, hdc_mem, &src, 0, &blend, ULW_ALPHA);
            }
            state.clean = true;
        }
        return;
    }

    state.clean = false;
    unsafe { std::ptr::write_bytes(buf.as_mut_ptr(), 0, buf.len()); }
    state.update_origin();
    let (ox, oy) = state.origin;

    // 晃动：Lv1 微晃，Lv2 明显晃，随连击加重
    let amp: i32 = match state.tier {
        2 => (2 + ((state.combo - LV2).min(24) as f32 * 0.28) as i32).min(9),
        1 => 2,
        _ => 0,
    };
    let sx = if amp > 0 { (state.rand() % (2 * amp as u64 + 1)) as i32 - amp } else { 0 };
    let sy = if amp > 0 { (state.rand() % (2 * amp as u64 + 1)) as i32 - amp } else { 0 };

    // 边缘光晕（整个虚拟桌面的四边，随叠层一起抖 = 视觉晃动）
    if state.tier > 0 {
        let edge: [u8; 3] = if state.tier == 2 { [255, 70, 70] } else { [90, 190, 255] };
        let base = if state.tier == 2 { 0.22 } else { 0.10 };
        let band = 12;
        for d in 0..band {
            let a = base * (1.0 - d as f32 / band as f32);
            let l = MARGIN + d; let r = MARGIN + desk.w - d;
            let t = MARGIN + d; let b = MARGIN + desk.h - d;
            unsafe {
                draw_rect(buf, bw, bh, l, t, r, t + 1, edge, a);
                draw_rect(buf, bw, bh, l, b - 1, r, b, edge, a);
                draw_rect(buf, bw, bh, l, t, l + 1, b, edge, a);
                draw_rect(buf, bw, bh, r - 1, t, r, b, edge, a);
            }
        }
    }

    // 冲击波
    let mut wi = 0;
    while wi < state.waves.len() {
        let v = &mut state.waves[wi];
        v.r += v.vr; v.vr *= 0.97; v.life -= 0.045;
        if v.life <= 0.0 { state.waves.remove(wi); continue; }
        unsafe {
            draw_wave(buf, bw, bh, ox + v.x + sx as f32, oy + v.y + sy as f32,
                      v.r, 3.0 + v.life * 2.0, v.color, v.life * 0.55);
        }
        wi += 1;
    }

    // 彩色 emoji 抛射物：拖尾 + 旋转贴图
    let mut i = 0;
    while i < state.particles.len() {
        let p = &mut state.particles[i];
        p.px = p.x; p.py = p.y;
        p.x += p.vx; p.y += p.vy;
        p.vy += 0.42; p.vx *= 0.985;
        p.angle += p.spin;
        p.life -= p.decay;
        if p.life <= 0.0 { state.particles.remove(i); continue; }
        let x = ox + p.x + sx as f32; let y = oy + p.y + sy as f32;
        let dx = x - (ox + p.px); let dy = y - (oy + p.py);
        // 实体感：前 65% 寿命满不透明，末段才快速淡出；尺寸恒定不缩小
        let draw_alpha = if p.life > 0.35 { 1.0 } else { (p.life / 0.35).min(1.0) };
        unsafe {
            for k in 1..=2 {
                let t = k as f32 / 2.0;
                add_px(buf, bw, bh, (x - dx * t) as i32, (y - dy * t) as i32,
                       p.trail, draw_alpha * (1.0 - t) * 0.22);
            }
            if let Some(sp) = emojis.get(p.emoji) {
                blit_emoji(buf, bw, bh, sp, x, y, p.size, p.angle, draw_alpha);
            }
        }
        i += 1;
    }

    // 提交到分层窗口（位置带抖动）
    let dst = POINT { x: desk.x - MARGIN + sx, y: desk.y - MARGIN + sy };
    let sz = SIZE { cx: bw as i32, cy: bh as i32 };
    let src = POINT { x: 0, y: 0 };
    let blend = BLENDFUNCTION {
        BlendOp: AC_SRC_OVER, BlendFlags: 0, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA,
    };
    unsafe { UpdateLayeredWindow(hwnd, hdc_screen, &dst, &sz, hdc_mem, &src, 0, &blend, ULW_ALPHA); }
}

fn main() {
    let (tx, rx) = mpsc::channel::<KeyEvt>();
    let _ = TX.set(tx);

    unsafe {
        // 虚拟桌面（多屏）：可能为负坐标，叠层覆盖所有屏幕
        let desk = Desktop {
            x: GetSystemMetrics(SM_XVIRTUALSCREEN),
            y: GetSystemMetrics(SM_YVIRTUALSCREEN),
            w: GetSystemMetrics(SM_CXVIRTUALSCREEN),
            h: GetSystemMetrics(SM_CYVIRTUALSCREEN),
        };
        let bw = (desk.w + MARGIN * 2) as usize;
        let bh = (desk.h + MARGIN * 2) as usize;

        // GDI+ 初始化：栅格化系统 emoji 字体
        let mut token: ULONG_PTR = 0;
        let input = GpStartupInput { version: 1, debugEventCallback: null_mut(),
            suppressBackgroundThread: 0, suppressExternalCodecs: 0 };
        let gp_ok = GdiplusStartup(&mut token, &input, null_mut()) == 0;
        let emojis_chars = ["✨", "🎉", "💥", "🔥", "🌟", "🚀", "💫", "⭐", "🎊", "⚡", "🌈", "😀"];
        let mut emojis: Vec<EmojiSprite> = Vec::new();
        if gp_ok {
            for (ch, pal) in emojis_chars.iter().zip(EMOJI_PAL.iter()) {
                if let Some(sp) = make_emoji_sprite(token, ch, 46.0, pal) { emojis.push(sp); }
            }
        }

        // 自定义托盘图标：用 🔥 emoji sprite
        let fallback_icon = LoadIconW(null_mut(), IDI_APPLICATION as *const u16);
        let tray_icon = emojis.first().and_then(|sp| make_tray_icon(sp));
        let icon_handle = tray_icon.as_ref().map(|t| t.hicon).unwrap_or(fallback_icon);

        // 分层窗口：透明、点击穿透、不激活、工具窗口（不出现在任务栏，只在托盘）
        let cls: Vec<u16> = "TypingFxDemo\0".encode_utf16().collect();
        let hinst = GetModuleHandleW(null());
        let mut wc: WNDCLASSW = zeroed();
        wc.lpfnWndProc = Some(wnd_proc);
        wc.hInstance = hinst;
        wc.hIcon = icon_handle;
        wc.lpszClassName = cls.as_ptr();
        RegisterClassW(&wc);

        let hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
            cls.as_ptr(), null(), WS_POPUP, desk.x - MARGIN, desk.y - MARGIN,
            bw as i32, bh as i32, null_mut(), null_mut(), hinst, null_mut(),
        );
        if hwnd.is_null() { return; }
        ShowWindow(hwnd, SW_SHOWNOACTIVATE);

        // 托盘图标
        let mut nid: NOTIFYICONDATAW = zeroed();
        nid.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
        nid.hWnd = hwnd;
        nid.uID = 1;
        nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
        nid.uCallbackMessage = WM_APP_TRAY;
        nid.hIcon = icon_handle;
        let tip: Vec<u16> = "打字特效 · 右键退出\0".encode_utf16().collect();
        for (d, s) in nid.szTip.iter_mut().zip(tip.iter()) { *d = *s; }
        Shell_NotifyIconW(NIM_ADD, &nid);

        // DIB 32bpp，负高度 = top-down
        let hdc_mem = CreateCompatibleDC(null_mut());
        let mut bi: BITMAPINFO = zeroed();
        bi.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
        bi.bmiHeader.biWidth = bw as i32;
        bi.bmiHeader.biHeight = -(bh as i32);
        bi.bmiHeader.biPlanes = 1;
        bi.bmiHeader.biBitCount = 32;
        bi.bmiHeader.biCompression = BI_RGB;
        let mut bits: *mut c_void = null_mut();
        let hbmp = CreateDIBSection(hdc_mem, &bi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        if hbmp.is_null() || bits.is_null() {
            Shell_NotifyIconW(NIM_DELETE, &nid);
            if let Some(t) = &tray_icon { t.destroy(); }
            DestroyWindow(hwnd);
            if gp_ok { GdiplusShutdown(token); }
            return;
        }
        SelectObject(hdc_mem, hbmp);
        let buf = std::slice::from_raw_parts_mut(bits as *mut u8, bw * bh * 4);
        let hdc_screen = GetDC(null_mut());

        // 全局低级键盘钩子（无需管理员）
        let hook = SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook_proc), hinst, 0);
        if hook.is_null() {
            ReleaseDC(null_mut(), hdc_screen);
            DeleteObject(hbmp); DeleteDC(hdc_mem);
            Shell_NotifyIconW(NIM_DELETE, &nid);
            if let Some(t) = &tray_icon { t.destroy(); }
            DestroyWindow(hwnd);
            if gp_ok { GdiplusShutdown(token); }
            return;
        }

        let mut state = FxState::new(desk);
        let mut msg: MSG = zeroed();
        loop {
            while PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
                if msg.message == WM_QUIT { break; }
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            if msg.message == WM_QUIT { break; }

            while let Ok(ev) = rx.try_recv() { state.on_key(&ev, emojis.len()); }
            render_frame(buf, bw, bh, &mut state, &emojis, hdc_mem, hdc_screen, hwnd);
            std::thread::sleep(Duration::from_millis(8));
        }

        UnhookWindowsHookEx(hook);
        ReleaseDC(null_mut(), hdc_screen);
        DeleteObject(hbmp);
        DeleteDC(hdc_mem);
        Shell_NotifyIconW(NIM_DELETE, &nid);
        if let Some(t) = &tray_icon { t.destroy(); }
        DestroyWindow(hwnd);
        if gp_ok { GdiplusShutdown(token); }
    }
}
