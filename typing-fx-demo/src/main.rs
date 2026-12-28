//! 系统级打字特效 demo（Windows）
//! 低权限：WH_KEYBOARD_LL 低级键盘钩子，无需管理员、无需 DLL 注入。
//! 渲染：Windows Composition API（DesktopWindowTarget），无全屏 DIB；空闲停帧。
//! 清晰度：Direct2D + DirectWrite（ENABLE_COLOR_FONT）栅格化系统 COLRv1 原生彩色 emoji；
//!         双线性插值旋转贴图；PerMonitorV2 DPI 感知。
//! 光标定位：GetGUIThreadInfo + MapWindowPoints → MSAA OBJID_CARET → 鼠标兜底。
//! 退出：系统托盘右键菜单「退出」。

#![allow(non_snake_case, non_camel_case_types)]
#![windows_subsystem = "windows"]


// ---------- C++/WinRT Composition 后端 ----------
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct FxItem {
    kind: u32,
    x: f32, y: f32,
    x2: f32, y2: f32,
    r: f32, w: f32, angle: f32, alpha: f32,
    color: u32, sprite: u32,
}
extern "C" {
    fn fx_comp_init(hwnd: HWND, desk_x: i32, desk_y: i32, desk_w: i32, desk_h: i32) -> i32;
    fn fx_comp_shutdown();
    fn fx_comp_upload_begin() -> i32;
    fn fx_comp_upload_sprite(idx: u32, w: i32, h: i32, bgra: *const u8) -> i32;
    fn fx_comp_upload_end();
    fn fx_comp_clear();
    fn fx_comp_frame(items: *const FxItem, count: i32) -> i32;
}

use std::collections::VecDeque;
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
type HMONITOR = *mut c_void;
type LRESULT = isize;
type WPARAM = usize;
type LPARAM = isize;

type WNDPROC = Option<unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT>;

#[repr(C)]
#[derive(Clone, Copy)]
struct POINT { x: i32, y: i32 }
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
struct KBDLLHOOKSTRUCT {
    vkCode: u32, scanCode: u32, flags: u32, time: u32, dwExtraInfo: usize,
}
#[repr(C)]
struct MSLLHOOKSTRUCT {
    pt: POINT, mouseData: u32, flags: u32, time: u32, dwExtraInfo: usize,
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
struct MONITORINFO {
    cbSize: u32, rcMonitor: RECT, rcWork: RECT, dwFlags: u32,
}
#[repr(C)]
struct APPBARDATA {
    cbSize: u32, hWnd: HWND, uCallbackMessage: u32, uEdge: u32,
    rc: RECT, lParam: LPARAM,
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
struct GUID { a: u32, b: u16, c: u16, d: [u8; 8] }
#[repr(C)]
struct VARIANT { vt: u16, r1: u16, r2: u16, r3: u16, lVal: i32, r4: i32 }
#[repr(C)]
struct D2D1_PIXEL_FORMAT { format: u32, alpha_mode: u32 }
#[repr(C)]
struct D2D1_RENDER_TARGET_PROPERTIES {
    rt_type: u32, pixel_format: D2D1_PIXEL_FORMAT,
    dpi_x: f32, dpi_y: f32, usage: u32, min_level: u32,
}
#[repr(C)]
#[derive(Clone, Copy)]
struct D2D1_RECT_F { left: f32, top: f32, right: f32, bottom: f32 }
#[repr(C)]
struct D2D1_COLOR_F { r: f32, g: f32, b: f32, a: f32 }

// ---------- COM 最小虚表（索引对齐 Windows SDK 头文件） ----------
type Fn1 = unsafe extern "system" fn(*mut c_void) -> i32;
type Fn2 = unsafe extern "system" fn(*mut c_void, *mut u64, *mut u64) -> i32;

#[repr(C)]
struct IDWriteFactoryV {
    _u: [usize; 3],
    get_system_font_collection: unsafe extern "system" fn(*mut c_void, *mut *mut c_void, i32) -> i32,
    _skip: [usize; 11],
    create_text_format: unsafe extern "system" fn(*mut c_void, *const u16, *mut c_void,
        u32, u32, u32, f32, *const u16, *mut *mut c_void) -> i32,
}
#[repr(C)]
struct ID2D1FactoryV {
    _u: [usize; 3],
    _skip: [usize; 13],
    create_dc_render_target: unsafe extern "system" fn(*mut c_void,
        *const D2D1_RENDER_TARGET_PROPERTIES, *mut *mut c_void) -> i32,
}
#[repr(C)]
struct ID2D1RenderTargetV {
    _u: [usize; 3],
    _s1: [usize; 5],
    create_solid_color_brush: unsafe extern "system" fn(*mut c_void,
        *const D2D1_COLOR_F, *mut c_void, *mut *mut c_void) -> i32,
    _s2: [usize; 18],
    draw_text: unsafe extern "system" fn(*mut c_void, *const u16, u32,
        *mut c_void, *const D2D1_RECT_F, *mut c_void, u32, u32),
    _s3: [usize; 6],
    set_text_antialias_mode: unsafe extern "system" fn(*mut c_void, u32),
    _s4: [usize; 12],
    clear: unsafe extern "system" fn(*mut c_void, *const D2D1_COLOR_F),
    begin_draw: Fn1,
    end_draw: Fn2,
}
#[repr(C)]
struct ID2D1DCRenderTargetV {
    _u: [usize; 3],
    _rt: [usize; 54],
    bind_dc: unsafe extern "system" fn(*mut c_void, HDC, *const RECT) -> i32,
}
#[repr(C)]
struct IAccessibleV {
    _u: [usize; 7], // IUnknown + IDispatch
    _skip: [usize; 15],
    acc_location: unsafe extern "system" fn(*mut c_void, *mut i32, *mut i32,
        *mut i32, *mut i32, *const VARIANT) -> i32,
}

unsafe fn vtbl<T>(obj: *mut c_void) -> &'static T {
    &*(*(obj as *const *const c_void) as *const T)
}

unsafe fn release(obj: *mut c_void) {
    let f: unsafe extern "system" fn(*mut c_void) -> u32 =
        std::mem::transmute(vtbl::<[usize; 3]>(obj)[2]);
    f(obj);
}

// ---------- 常量 ----------
const WH_KEYBOARD_LL: i32 = 13;
const WH_MOUSE_LL: i32 = 14;
const HC_ACTION: i32 = 0;
const WM_KEYDOWN: u32 = 0x0100;
const WM_MOUSEMOVE: u32 = 0x0200;
const WM_LBUTTONDOWN: u32 = 0x0201;
const WM_MOUSEWHEEL: u32 = 0x020A;
const WM_TIMER: u32 = 0x0113;
const WM_RBUTTONDOWN: u32 = 0x0204;
const WM_NCHITTEST: u32 = 0x0084;
const HTTRANSPARENT: isize = -1;
const WM_SETCURSOR: u32 = 0x0020;
const IDC_ARROW: usize = 32512;
const IDC_SIZEALL: usize = 32646;
const WM_CLOSE: u32 = 0x0010;
const WM_DESTROY: u32 = 0x0002;
const WM_QUIT: u32 = 0x0012;
const WM_RBUTTONUP: u32 = 0x0205;
const WM_LBUTTONUP: u32 = 0x0202;
const WM_NULL: u32 = 0x0000;
const WM_APP_TRAY: u32 = 0x8001;
const WM_APP_KEY: u32 = 0x8002;
const WM_APP_TOGGLE: u32 = 0x8003;
const WM_APP_PILE: u32 = 0x8004;
const WM_APP_SIZE: u32 = 0x8005;
const WM_APP_FONT: u32 = 0x8006;
const WM_APP_SOUND: u32 = 0x8007;
const WM_APP_MOUSE: u32 = 0x8008;
const WM_APP_WPM: u32 = 0x8009;
const WM_APP_MENUCMD: u32 = 0x800A;
const PM_REMOVE: u32 = 0x0001;
const WS_POPUP: u32 = 0x8000_0000;
const WS_EX_LAYERED: u32 = 0x0008_0000;
const WS_EX_TOPMOST: u32 = 0x0000_0008;
const WS_EX_TRANSPARENT: u32 = 0x0000_0020;
const WS_EX_NOACTIVATE: u32 = 0x0800_0000;
const WS_EX_TOOLWINDOW: u32 = 0x0000_0080;
const SW_SHOWNOACTIVATE: i32 = 4;
const SW_HIDE: i32 = 0;
const ULW_ALPHA: u32 = 2;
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
const NIM_MODIFY: u32 = 1;
const NIM_DELETE: u32 = 2;
const NIF_MESSAGE: u32 = 0x01;
const NIF_ICON: u32 = 0x02;
const NIF_TIP: u32 = 0x04;
const IDI_APPLICATION: usize = 32512;
const MF_STRING: u32 = 0;
const MF_SEPARATOR: u32 = 0x0000_0800;
const MF_DISABLED: u32 = 0x0000_0002;
const MF_GRAYED: u32 = 0x0000_0001;
const MF_CHECKED: u32 = 0x0000_0008;
const MF_POPUP: u32 = 0x0000_0010;
const TPM_LEFTALIGN: u32 = 0x0000;
const TPM_RETURNCMD: u32 = 0x0100;
const APP_VERSION: &str = concat!(env!("CARGO_PKG_VERSION_MAJOR"), ".", env!("CARGO_PKG_VERSION_MINOR"));
const IDM_EXIT: WPARAM = 1;
const IDM_PILE: WPARAM = 2;
const IDM_SIZE_1: WPARAM = 3;
const IDM_SIZE_5: WPARAM = 7;
const IDM_CAP_1: WPARAM = 8;
const IDM_CAP_5: WPARAM = 12;
const IDM_FONT_EMOJI: WPARAM = 13;
const IDM_MILESTONE: WPARAM = 15;
const IDM_THEME_AUTO: WPARAM = 16;
const IDM_THEME_LIGHT: WPARAM = 18;
const IDM_FONT_1: WPARAM = 20;
const IDM_FEEL_1: WPARAM = 80;
const IDM_FEEL_4: WPARAM = 83;
const IDM_PIPA: WPARAM = 84;
const IDM_WPM: WPARAM = 85;
const IDM_BADGE_RESET: WPARAM = 88;
const IDM_BADGE_LOCK: WPARAM = 92;
const IDM_MOUSE_OFF: WPARAM = 93;
const IDM_MOUSE_HALO: WPARAM = 95;
const IDM_MODE_1: WPARAM = 89;
const IDM_MODE_3: WPARAM = 91;
const WM_COMMAND: u32 = 0x0111;
const SWP_NOSIZE: u32 = 0x0001;
const SWP_NOMOVE: u32 = 0x0002;
const SWP_NOZORDER: u32 = 0x0004;
const SWP_NOACTIVATE: u32 = 0x0010;
const SWP_FRAMECHANGED: u32 = 0x0020;
const MAX_FONT_MENU: usize = 60;
const OBJID_CARET: u32 = 0xFFFF_FFF8;
const CHILDID_SELF: i32 = 0;
const VT_I4: u16 = 3;
const DXGI_FORMAT_B8G8R8A8_UNORM: u32 = 87;
const D2D1_ALPHA_MODE_PREMULTIPLIED: u32 = 1;
const D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE: u32 = 2;
const D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT: u32 = 4;
const DWRITE_MEASURING_MODE_NATURAL: u32 = 1;

const LV1: u32 = 16;
const LV2: u32 = LV1 + 20;
const COMBO_CAP: u32 = LV2 + 20;
const PIPA_LV1: u32 = 32; // 琵琶音门槛（连击 32 / 56 触发，里程碑仍是 16 / 36 / 56）
const COMBO_WINDOW_MS: u128 = 420;

// IID_IDWriteFactory / IID_ID2D1Factory / IID_IAccessible（bytes_le）
const IID_WRITE_FACTORY: GUID = GUID { a: 0xB859EE5A, b: 0xD838, c: 0x4B5B,
    d: [0xA2, 0xE8, 0x1A, 0xDC, 0x7D, 0x93, 0xDB, 0x48] };
const IID_D2D_FACTORY: GUID = GUID { a: 0x06152247, b: 0x6F50, c: 0x465A,
    d: [0x92, 0x45, 0x11, 0x8B, 0xFD, 0x3B, 0x60, 0x07] };
const IID_IACCESSIBLE: GUID = GUID { a: 0x618736E0, b: 0x3C3D, c: 0x11CF,
    d: [0x81, 0x0C, 0x00, 0xAA, 0x00, 0x38, 0x9B, 0x71] };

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
    fn GetMessageW(lpMsg: *mut MSG, hWnd: HWND, wMsgFilterMin: u32, wMsgFilterMax: u32) -> i32;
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
    fn MapWindowPoints(hWndFrom: HWND, hWndTo: HWND, lpPoints: *mut POINT, cPoints: u32) -> i32;
    fn SetProcessDpiAwarenessContext(value: isize) -> i32;
    fn SetProcessDPIAware() -> i32;
    fn SetWindowPos(hWnd: HWND, hWndInsertAfter: isize, X: i32, Y: i32,
        cx: i32, cy: i32, uFlags: u32) -> i32;
    fn SetWindowsHookExW(idHook: i32, lpfn: Option<unsafe extern "system" fn(i32, WPARAM, LPARAM) -> LRESULT>,
        hMod: HINSTANCE, dwThreadId: u32) -> HHOOK;
    fn CallNextHookEx(hhk: HHOOK, nCode: i32, wParam: WPARAM, lParam: LPARAM) -> LRESULT;
    fn UnhookWindowsHookEx(hhk: HHOOK) -> i32;
    fn GetModuleHandleW(lpModuleName: *const u16) -> HINSTANCE;
    fn LoadLibraryW(lpLibName: *const u16) -> HINSTANCE;
    fn GetProcAddress(hModule: HINSTANCE, lpProcName: *const u8) -> *mut c_void;
    fn LoadIconW(hInstance: HINSTANCE, lpIconName: *const u16) -> *mut c_void;
    fn LoadCursorW(hInstance: HINSTANCE, lpCursorName: *const u16) -> *mut c_void;
    fn SetCursor(hCursor: *mut c_void) -> *mut c_void;
    fn CreatePopupMenu() -> HMENU;
    fn AppendMenuW(hMenu: HMENU, uFlags: u32, uIDNewItem: WPARAM, lpNewItem: *const u16) -> i32;
    fn TrackPopupMenu(hMenu: HMENU, uFlags: u32, x: i32, y: i32, nReserved: i32,
        hWnd: HWND, prcRect: *const RECT) -> i32;
    fn DestroyMenu(hMenu: HMENU) -> i32;
    fn SetForegroundWindow(hWnd: HWND) -> i32;
    fn CreateIconIndirect(piconinfo: *const ICONINFO) -> *mut c_void;
    fn DestroyIcon(hIcon: *mut c_void) -> i32;
    fn MessageBoxW(hWnd: HWND, lpText: *const u16, lpCaption: *const u16, uType: u32) -> i32;
    fn MonitorFromWindow(hWnd: HWND, dwFlags: u32) -> HMONITOR;
    fn GetMonitorInfoW(hMonitor: HMONITOR, lpmi: *mut MONITORINFO) -> i32;
    fn GetDC(hWnd: HWND) -> HDC;
    fn ReleaseDC(hWnd: HWND, hDC: HDC) -> i32;
    fn UpdateLayeredWindow(hWnd: HWND, hdcDst: HDC, pptDst: *const POINT,
        pSize: *const SIZE, hdcSrc: HDC, pptSrc: *const POINT, crKey: u32,
        pblend: *const BLENDFUNCTION, dwFlags: u32) -> i32;
    fn GetWindowRect(hWnd: HWND, lpRect: *mut RECT) -> i32;
    fn GetWindowLongW(hWnd: HWND, nIndex: i32) -> i32;
    fn SetWindowLongW(hWnd: HWND, nIndex: i32, dwNewLong: i32) -> i32;
    fn SetCapture(hWnd: HWND) -> HWND;
    fn ReleaseCapture() -> i32;
    fn SetTimer(hWnd: HWND, nIDEvent: usize, uElapse: u32, lpTimerFunc: *mut c_void) -> usize;
    fn KillTimer(hWnd: HWND, nIDEvent: usize) -> i32;
    fn EnumWindows(lpEnumFunc: Option<unsafe extern "system" fn(HWND, LPARAM) -> i32>,
        lParam: LPARAM) -> i32;
    fn IsWindow(hWnd: HWND) -> i32;
    fn GetCurrentProcessId() -> u32;
    fn OpenProcess(dwDesiredAccess: u32, bInheritHandle: i32, dwProcessId: u32) -> *mut c_void;
    fn TerminateProcess(hProcess: *mut c_void, uExitCode: u32) -> i32;
    fn CloseHandle(hObject: *mut c_void) -> i32;
    fn GetClassNameW(hWnd: HWND, lpClassName: *mut u16, nMaxCount: i32) -> i32;
}

#[repr(C)]
struct SIZE { cx: i32, cy: i32 }
#[repr(C)]
struct BLENDFUNCTION {
    blend_op: u8, blend_flags: u8, source_constant_alpha: u8, alpha_format: u8,
}

#[link(name = "shell32")]
extern "system" {
    fn Shell_NotifyIconW(dwMessage: u32, lpData: *const NOTIFYICONDATAW) -> i32;
    fn SHAppBarMessage(dwMessage: u32, pData: *mut APPBARDATA) -> usize;
}

#[link(name = "advapi32")]
extern "system" {
    fn RegOpenKeyExW(hKey: usize, lpSubKey: *const u16, ulOptions: u32,
        samDesired: u32, phkResult: *mut usize) -> i32;
    fn RegQueryValueExW(hKey: usize, lpValueName: *const u16, lpReserved: *const u32,
        lpType: *mut u32, lpData: *mut u8, lpcbData: *mut u32) -> i32;
    fn RegCloseKey(hKey: usize) -> i32;
}

#[link(name = "gdi32")]
extern "system" {
    fn CreateCompatibleDC(hdc: HDC) -> HDC;
    fn CreateDIBSection(hdc: HDC, pbmi: *const BITMAPINFO, usage: u32, ppvBits: *mut *mut c_void,
        hSection: *mut c_void, offset: u32) -> HBITMAP;
    fn SelectObject(hdc: HDC, hgdiobj: *mut c_void) -> *mut c_void;
    fn DeleteObject(hObject: *mut c_void) -> i32;
    fn DeleteDC(hdc: HDC) -> i32;
    fn CreateFontW(cHeight: i32, cWidth: i32, cEscapement: i32, cOrientation: i32,
        cWeight: u32, bItalic: u32, bUnderline: u32, bStrikeOut: u32,
        iCharSet: u32, iOutPrecision: u32, iClipPrecision: u32,
        iQuality: u32, iPitchAndFamily: u32, pszFaceName: *const u16) -> *mut c_void;
    fn GetGlyphIndicesW(hdc: HDC, lpstr: *const u16, cStr: i32,
        pgi: *mut u16, iFlags: u32) -> u32;
    fn EnumFontFamiliesExW(hdc: HDC, lpLogfont: *const LOGFONTW,
        lpProc: *const c_void, lParam: LPARAM, dwFlags: u32) -> i32;
}

#[repr(C)]
struct LOGFONTW {
    lfHeight: i32, lfWidth: i32, lfEscapement: i32, lfOrientation: i32,
    lfWeight: i32, lfItalic: u8, lfUnderline: u8, lfStrikeOut: u8,
    lfCharSet: u8, lfOutPrecision: u8, lfClipPrecision: u8,
    lfQuality: u8, lfPitchAndFamily: u8, lfFaceName: [u16; 32],
}

#[link(name = "dwrite")]
extern "system" {
    fn DWriteCreateFactory(factoryType: u32, iid: *const GUID, factory: *mut *mut c_void) -> i32;
}

#[link(name = "d2d1")]
extern "system" {
    fn D2D1CreateFactory(factoryType: u32, iid: *const GUID,
        options: *mut c_void, factory: *mut *mut c_void) -> i32;
}

#[link(name = "ole32")]
extern "system" {
    fn CoInitializeEx(pvReserved: *mut c_void, dwCoInit: u32) -> i32;
}

#[link(name = "oleacc")]
extern "system" {
    fn AccessibleObjectFromWindow(hwnd: HWND, dwObjectID: u32,
        riid: *const GUID, ppvObject: *mut *mut c_void) -> i32;
}

#[link(name = "kernel32")]
extern "system" {
    fn Sleep(dwMilliseconds: u32);
}

#[repr(C)]
struct WAVEFORMATEX {
    wFormatTag: u16, nChannels: u16, nSamplesPerSec: u32,
    nAvgBytesPerSec: u32, nBlockAlign: u16, wBitsPerSample: u16, cbSize: u16,
}
#[repr(C)]
struct WAVEHDR {
    lpData: *mut u8, dwBufferLength: u32, dwBytesRecorded: u32, dwUser: usize,
    dwFlags: u32, dwLoops: u32, lpNext: *mut c_void, reserved: usize,
}

#[link(name = "winmm")]
extern "system" {
    fn waveOutOpen(hWaveOut: *mut *mut c_void, uDeviceID: u32, pwfx: *const WAVEFORMATEX,
        dwCallback: usize, dwInstance: usize, fdwOpen: u32) -> u32;
    fn waveOutPrepareHeader(hWaveOut: *mut c_void, pwh: *mut WAVEHDR, cbwh: u32) -> u32;
    fn waveOutWrite(hWaveOut: *mut c_void, pwh: *mut WAVEHDR, cbwh: u32) -> u32;
    fn waveOutUnprepareHeader(hWaveOut: *mut c_void, pwh: *mut WAVEHDR, cbwh: u32) -> u32;
    fn waveOutReset(hWaveOut: *mut c_void) -> u32;
    fn waveOutClose(hWaveOut: *mut c_void) -> u32;
}

const WHDR_DONE: u32 = 0x00000001;
const AUDIO_PAUSE: u32 = u32::MAX;
const AUDIO_RESUME: u32 = u32::MAX - 1;
const AUDIO_CHORD: u32 = 0xFFFFE; // 连击里程碑专属轻和弦（占 vk 字段，不占 combo 位）
const AUDIO_SQUEAK: u32 = 0xFFFFD; // 打地鼠模式：充气锤「叽」橡胶挤压音

// ---------- 层次化敲击音效（对齐网页 fx.js：滤波噪声瞬态 + 低频体感 + 中频点击 + 连击五声泛音） ----------
// 纯整数相位/滤波，零外部资源；空闲时 waveOut 复位并阻塞 recv，CPU≈0。
use std::sync::mpsc;
const AUDIO_SR: u32 = 22050;
const AUDIO_CHUNK: usize = 256;  // ~11.6ms / 缓冲
const AUDIO_BUFS: usize = 4;     // ~46ms 队列
const MAX_VOICES: usize = 16;
const SHIMMER_FROM: u32 = 8;     // 连击到此开始叠加五声音阶泛音
const SCALE_X16: [u32; 5] = [8372, 9398, 10548, 12544, 14080]; // C5 D5 E5 G5 A5 (Hz×16)
const FEEL_NAMES: [&str; 4] = ["柔润", "清脆", "复古", "无声音"];

#[inline]
fn sine_lut() -> [i16; 256] {
    let mut t = [0i16; 256];
    for (i, v) in t.iter_mut().enumerate() {
        *v = ((i as f32 * std::f32::consts::TAU / 256.0).sin() * 32760.0) as i16;
    }
    t
}

#[inline]
fn env_q(age: u32, dur: u32) -> i32 {
    // 0.7ms 线性起音 + 二次衰减，0..65536（乘法不超 i32）
    let att = (age * 16).min(256) as i32;
    let d = ((dur - age) * 256 / dur) as i32;
    att * ((d * d) >> 8)
}

#[inline]
fn osc_sine(phase: u32, lut: &[i16; 256]) -> i32 {
    lut[((phase >> 24) & 255) as usize] as i32
}

#[inline]
fn osc_tri(phase: u32) -> i32 {
    // 四分之一周期相位偏移，使 age=0 时为 0 而非 -32768（避免直流偏置）
    let p = (phase.wrapping_add(1 << 30) >> 23) & 511;
    let v = if p < 256 { p } else { 511 - p };
    ((v as i32) << 8) - 32768
}

#[inline]
fn phase_inc(freq_x16: u32) -> u32 {
    // 频率 Hz×16，相位 0..2^32 为一周
    (((freq_x16 as u64) << 28) / AUDIO_SR as u64) as u32
}

#[inline]
fn env_pluck(age: u32, dur: u32) -> i32 {
    // 琵琶拨弦：0.3ms 极快起音 + 指数衰减，高次泛音衰减更快
    let att = (age * 32).min(256) as i32;
    let dec = 65536i32 >> ((age * 13 / dur) as u32);
    (att * dec) >> 8
}

#[inline]
fn feel_params() -> (i32, i32, i32, i32, i32, bool) {
    // (低通系数%, 去直流%, 体感%, 中频%, 噪声%, 复古三角体感)
    match FEEL.load(Ordering::Relaxed).min(2) {
        1 => (150, 140, 72, 135, 105, false),  // 清脆：高频更亮、低频更轻
        2 => (65, 0, 120, 85, 80, true),       // 复古：低通木质敲击、短促
        _ => (100, 100, 100, 100, 100, false), // 柔润：默认分层手感
    }
}

#[inline]
fn pct(v: i32, k: i32) -> i32 { (v as i64 * k as i64 / 100) as i32 }

struct Voice {
    age: u32,
    delay: u32,                 // 起音延迟（琶音逐音拨响）
    n_dur: u32, b_dur: u32, m_dur: u32, s_dur: u32,
    f0: u32, f1: u32, mf0: u32, mf1: u32, sf: u32,   // Hz×16：体感 / 中频 / 泛音
    phase: u32, m_phase: u32, s_phase: u32,
    lp: i32, dc: i32, lp_a: i32, dc_a: i32,           // 噪声低通 + 去直流带通
    gn: i32, gb: i32, gm: i32, gs: i32,               // 四层增益 0..65536
    pluck: bool, p_f: u32, p_dur: u32, p_ph: [u32; 4], p_g: i32, // 琵琶拨弦层
    squeak: bool, sq_f0: u32, sq_f1: u32, sq_dur: u32, sq_g: i32, // 充气锤橡胶挤压「叽」
    sq_phase: u32, sq_h2: u32, sq_vib: u32,
    tri_body: bool,
    rng: u32,
}

#[inline]
fn base_voice(rng: u32) -> Voice {
    Voice { age: 0, delay: 0, n_dur: 0, b_dur: 0, m_dur: 0, s_dur: 0,
        f0: 0, f1: 0, mf0: 0, mf1: 0, sf: 0,
        phase: 0, m_phase: 0, s_phase: 0,
        lp: 0, dc: 0, lp_a: 0, dc_a: 0, gn: 0, gb: 0, gm: 0, gs: 0,
        pluck: false, p_f: 0, p_dur: 0, p_ph: [0; 4], p_g: 0,
        squeak: false, sq_f0: 0, sq_f1: 0, sq_dur: 0, sq_g: 0,
        sq_phase: 0, sq_h2: 0, sq_vib: 0,
        tri_body: false, rng }
}

/// 充气锤击打：短软"噗"底噪 + 低频撞击 + 上扬带颤音的橡胶"叽"声
fn make_squeak(seed: u32) -> Voice {
    let mut rng = seed.wrapping_mul(0x45D9_3B5) ^ 0x9E37_79B9;
    rng ^= rng >> 15;
    let j = ((rng & 15) as i32 - 7) as i32;
    Voice {
        n_dur: 520, b_dur: 780, m_dur: 0, s_dur: 0,
        f0: (2600 + j * 40).max(320) as u32, f1: 1360,
        mf0: 0, mf1: 0, sf: 0,
        lp_a: 6200, dc_a: 0,
        gn: 8200, gb: 9800, gm: 0, gs: 0,
        squeak: true,
        sq_f0: (11200 + j * 220).max(8000) as u32, // 700Hz 起
        sq_f1: (24800 + j * 360).max(18000) as u32, // 1550Hz 上扬
        sq_dur: 2600, // ~118ms
        sq_g: 15500,
        tri_body: false, rng,
        ..base_voice(rng)
    }
}

/// 连击里程碑：五声音阶上行琵琶轮指（C5→D5→E5→G5→A5）
fn make_pipa_arpeggio() -> Vec<Voice> {
    SCALE_X16.iter().enumerate().map(|(i, &f)| Voice {
        delay: (i as u32) * 720,   // 约 33ms 一音
        pluck: true, p_f: f, p_dur: 5200 + i as u32 * 320, p_g: 11500 - i as i32 * 400,
        rng: 0x243F_6A88 ^ (i as u32 * 0x9E37_79B9),
        ..base_voice(0)
    }).collect()
}

fn push_audio_ev(voices: &mut Vec<Voice>, ev: u32) {
    if ev == AUDIO_CHORD {
        if PIP_A.load(Ordering::Relaxed) {
            for v in make_pipa_arpeggio() {
                if voices.len() >= MAX_VOICES { voices.remove(0); }
                voices.push(v);
            }
        }
    } else if ev == AUDIO_SQUEAK {
        if voices.len() >= MAX_VOICES { voices.remove(0); }
        voices.push(make_squeak(0x7A1F_3C9B ^ (voices.len() as u32 + 1)));
    } else {
        if voices.len() >= MAX_VOICES { voices.remove(0); }
        voices.push(make_voice(ev));
    }
}

#[inline]
fn make_voice(ev: u32) -> Voice {
    let vk = ev & 0xFFFFF;
    let combo = (ev >> 20).min(56);
    let cb = combo.min(40) as i32;
    let mut rng = 0x9E37_79B9u32.wrapping_mul(vk ^ 0x45D9_3B5).wrapping_add(combo + 1);
    rng ^= rng >> 16;
    let j = ((rng & 15) as i64 - 7) as i32; // ±7 抖动，避免连打机械重复
    let (lp_k, dc_k, body_k, mid_k, noise_k, retro) = feel_params();
    let dur_k = if retro { 75 } else { 100 };

    // 系数 ≈ 1-exp(-2πfc/SR) 定点 16bit
    if vk == VK_BACK || vk == VK_DELETE {
        // 删除：低通噪声 + 三角波 100→45Hz 低沉回弹，另有下行木质"嗒"
        Voice { n_dur: 1800, b_dur: pct(2000, dur_k) as u32, m_dur: 650, s_dur: 0,
            f0: (1600 + cb * 10 + j * 40).max(320) as u32, f1: (720 + j * 20).max(320) as u32,
            mf0: (7680 + j * 180) as u32, mf1: 3840, sf: 0,
            lp_a: pct(5280, lp_k), dc_a: pct(0, dc_k),
            gn: pct(27525 + cb * 60, noise_k), gb: pct(14418 + cb * 50, body_k),
            gm: pct(6554, mid_k), gs: 0,
            tri_body: true, ..base_voice(rng) }
    } else if vk == VK_RETURN {
        // 回车：清脆带通瞬态 + 上扬正弦 320→480Hz + 一缕泛音
        Voice { n_dur: 1000, b_dur: pct(1900, dur_k) as u32, m_dur: 420, s_dur: 2400,
            f0: (5120 + cb * 20 + j * 120).max(320) as u32, f1: (7680 + j * 160).max(320) as u32,
            mf0: (22400 + j * 320) as u32, mf1: 15200, sf: SCALE_X16[combo as usize % 5],
            lp_a: pct(16250, lp_k), dc_a: pct(8720, dc_k),
            gn: pct(17039 + cb * 90, noise_k), gb: pct(11796 + cb * 60, body_k),
            gm: pct(5243, mid_k), gs: 2800,
            tri_body: retro, ..base_voice(rng) }
    } else if vk == 0x20 {
        // 空格：低通软噪声 + 100→52Hz 闷响，不抢高频
        Voice { n_dur: 1500, b_dur: pct(1700, dur_k) as u32, m_dur: 0, s_dur: 0,
            f0: (1600 + cb * 8 + j * 30).max(320) as u32, f1: (832 + j * 20).max(480) as u32,
            mf0: 0, mf1: 0, sf: 0,
            lp_a: pct(9050, lp_k), dc_a: 0,
            gn: pct(20972 + cb * 80, noise_k), gb: pct(15729 + cb * 60, body_k),
            gm: 0, gs: 0,
            tri_body: retro, ..base_voice(rng) }
    } else {
        // 普通键：280~1500Hz 带通噪声"嗒" + 175→95Hz 正弦体感"咚" + 极短 1150→760Hz 中频点击
        // 连击≥8 时叠五声音阶泛音（越打越亮，但不刺耳）
        let shimmer = if combo >= SHIMMER_FROM {
            let s = SCALE_X16[combo as usize % 5];
            (s, ((1800 + (combo - SHIMMER_FROM) as i32 * 110).min(6000)) as i32)
        } else { (0, 0) };
        Voice { n_dur: 1100, b_dur: pct(1300, dur_k) as u32, m_dur: 330, s_dur: 2200,
            f0: (2800 + cb * 22 + j * 50).max(320) as u32, f1: (1520 + j * 30).max(960) as u32,
            mf0: (18400 + j * 320) as u32, mf1: 12160, sf: shimmer.0,
            lp_a: pct(22800, lp_k), dc_a: pct(4960, dc_k),
            gn: pct(19661 + cb * 100, noise_k), gb: pct(14418 + cb * 70, body_k),
            gm: pct(5898, mid_k), gs: shimmer.1,
            tri_body: retro, ..base_voice(rng) }
    }
}

fn audio_thread(rx: mpsc::Receiver<u32>) {
    let lut = sine_lut();
    let wfx = WAVEFORMATEX {
        wFormatTag: 1, nChannels: 1, nSamplesPerSec: AUDIO_SR,
        nAvgBytesPerSec: AUDIO_SR * 2, nBlockAlign: 2, wBitsPerSample: 16, cbSize: 0,
    };
    unsafe {
        let mut hwo = null_mut();
        if waveOutOpen(&mut hwo, 0xFFFF_FFFF, &wfx, 0, 0, 0) != 0 { return; }
        let mut bufs: Vec<Vec<u8>> = Vec::with_capacity(AUDIO_BUFS);
        let mut hdrs: Vec<WAVEHDR> = Vec::with_capacity(AUDIO_BUFS);
        for _ in 0..AUDIO_BUFS {
            let b = vec![0u8; AUDIO_CHUNK * 2];
            hdrs.push(WAVEHDR {
                lpData: b.as_ptr() as *mut u8,
                dwBufferLength: (AUDIO_CHUNK * 2) as u32,
                dwBytesRecorded: 0, dwUser: 0, dwFlags: 0, dwLoops: 0,
                lpNext: null_mut(), reserved: 0,
            });
            bufs.push(b);
            if waveOutPrepareHeader(hwo, hdrs.last_mut().unwrap(), size_of::<WAVEHDR>() as u32) != 0 {
                waveOutClose(hwo); return;
            }
        }
        let mut slot = 0usize;
        let mut in_flight = [false; AUDIO_BUFS];
        let mut voices: Vec<Voice> = Vec::new();
        let mut streaming = false;
        let mut paused = false;
        loop {
            if paused {
                // 软件暂停：阻塞等待恢复，音频设备不提交任何缓冲
                match rx.recv() {
                    Ok(AUDIO_RESUME) => {
                        paused = false;
                        in_flight = [false; AUDIO_BUFS];
                        for h in &mut hdrs { h.dwFlags |= WHDR_DONE; }
                    }
                    Ok(_) => {}
                    Err(_) => break,
                }
                continue;
            }
            if voices.is_empty() {
                // 静止时不写静音流：复位设备并阻塞在 recv，CPU≈0
                if streaming {
                    waveOutReset(hwo);
                    in_flight = [false; AUDIO_BUFS];
                    for h in &mut hdrs { h.dwFlags |= WHDR_DONE; }
                    streaming = false;
                }
                match rx.recv() {
                    Ok(AUDIO_PAUSE) => {
                        paused = true;
                        continue;
                    }
                    Ok(AUDIO_RESUME) => continue,
                    Ok(ev) => push_audio_ev(&mut voices, ev),
                    Err(_) => break,
                }
            } else {
                loop {
                    match rx.try_recv() {
                        Ok(AUDIO_PAUSE) => {
                            waveOutReset(hwo);
                            voices.clear();
                            in_flight = [false; AUDIO_BUFS];
                            streaming = false;
                            paused = true;
                            break;
                        }
                        Ok(AUDIO_RESUME) => {}
                        Ok(ev) => push_audio_ev(&mut voices, ev),
                        Err(mpsc::TryRecvError::Empty) => break,
                        Err(mpsc::TryRecvError::Disconnected) => {
                            waveOutReset(hwo);
                            for i in 0..AUDIO_BUFS {
                                waveOutUnprepareHeader(hwo, &mut hdrs[i], size_of::<WAVEHDR>() as u32);
                            }
                            waveOutClose(hwo);
                            return;
                        }
                    }
                }
                if paused { continue; }
            }
            while in_flight[slot] && (hdrs[slot].dwFlags & WHDR_DONE) == 0 { Sleep(1); }
            if in_flight[slot] {
                hdrs[slot].dwFlags &= !WHDR_DONE;
                in_flight[slot] = false;
            }
            for i in 0..AUDIO_CHUNK {
                let mut s = 0i32;
                for v in &mut voices {
                    if v.delay > 0 { v.delay -= 1; continue; }
                    // 层 1：滤波噪声瞬态（低通 / 带通），决定敲击材质
                    if v.age < v.n_dur {
                        v.rng ^= v.rng << 13; v.rng ^= v.rng >> 17; v.rng ^= v.rng << 5;
                        let x = ((v.rng & 0xFFFF) as i32) - 32768;
                        v.lp += ((x - v.lp) as i64 * v.lp_a as i64 >> 16) as i32;
                        let filtered = if v.dc_a > 0 {
                            v.dc += ((x - v.dc) as i64 * v.dc_a as i64 >> 16) as i32;
                            v.lp - v.dc
                        } else { v.lp };
                        let e = env_q(v.age, v.n_dur);
                        s += (((filtered * e) >> 16) * v.gn) >> 16;
                    }
                    // 层 2：低频体感（正弦/三角，带轻微下滑或上扬）
                    if v.age < v.b_dur {
                        let f = (v.f0 as i64 + (v.f1 as i64 - v.f0 as i64) * v.age as i64 / v.b_dur as i64) as u32;
                        v.phase = v.phase.wrapping_add(phase_inc(f));
                        let w = if v.tri_body { osc_tri(v.phase) } else { osc_sine(v.phase, &lut) };
                        let e = env_q(v.age, v.b_dur);
                        s += (((w * e) >> 16) * v.gb) >> 16;
                    }
                    // 层 3：极短中频点击，补清晰轮廓（空格无此层）
                    if v.age < v.m_dur {
                        let f = (v.mf0 as i64 + (v.mf1 as i64 - v.mf0 as i64) * v.age as i64 / v.m_dur as i64) as u32;
                        v.m_phase = v.m_phase.wrapping_add(phase_inc(f));
                        let e = env_q(v.age, v.m_dur);
                        s += (((osc_sine(v.m_phase, &lut) * e) >> 16) * v.gm) >> 16;
                    }
                    // 层 4：连击五声音阶泛音尾音
                    if v.age < v.s_dur && v.sf > 0 {
                        v.s_phase = v.s_phase.wrapping_add(phase_inc(v.sf));
                        let e = env_q(v.age, v.s_dur);
                        s += (((osc_sine(v.s_phase, &lut) * e) >> 16) * v.gs) >> 16;
                    }
                    // 层 5：琵琶拨弦（4 次谐波，高次衰减更快，模拟拨片音色）
                    if v.pluck && v.age < v.p_dur {
                        let e = env_pluck(v.age, v.p_dur);
                        let mut sp = 0i32;
                        for (k, ph) in v.p_ph.iter_mut().enumerate() {
                            *ph = ph.wrapping_add(phase_inc(v.p_f * (k as u32 + 1)));
                            let ek = e >> (k * 2);
                            sp += (osc_sine(*ph, &lut) * ek) >> 16;
                        }
                        s += (sp * v.p_g) >> 16;
                    }
                    // 层 6：充气锤橡胶挤压「叽」——快速上滑 + 32Hz 颤音 + 二次谐波鼻音
                    if v.squeak && v.age < v.sq_dur {
                        let k = ((v.age * 1024 / v.sq_dur).min(1023)) as i32; // 0..1023
                        let glide = if k < 300 { k * 341 / 300 } else { 1023 - (k - 300) * 120 / 723 };
                        let base = v.sq_f0 as i64 + (v.sq_f1 as i64 - v.sq_f0 as i64) * glide as i64 / 1023;
                        v.sq_vib = v.sq_vib.wrapping_add(phase_inc(512)); // 32Hz
                        let vib = 1024i64 + (osc_sine(v.sq_vib, &lut) as i64 * 96 >> 16);
                        let f = (base * vib / 1024) as u32;
                        v.sq_phase = v.sq_phase.wrapping_add(phase_inc(f));
                        v.sq_h2 = v.sq_h2.wrapping_add(phase_inc(f * 2));
                        // 2ms 起音后饱满，尾段迅速收掉（短促「叽」而非长鸣）
                        let e = env_q(v.age, v.sq_dur);
                        let w = osc_sine(v.sq_phase, &lut) + (osc_sine(v.sq_h2, &lut) >> 2);
                        s += (((w * e) >> 16) * v.sq_g) >> 16;
                    }
                    v.age += 1;
                }
                let s = s * 3 / 2;
                let a = s.abs();
                let lim = if a > 26000 { s.signum() * (26000 + (a - 26000) / 6) } else { s };
                let val = lim.clamp(-32767, 32767) as i16;
                bufs[slot][i * 2..i * 2 + 2].copy_from_slice(&val.to_le_bytes());
            }
            voices.retain(|v| {
                v.delay > 0 || v.age < v.n_dur.max(v.b_dur).max(v.m_dur).max(v.s_dur)
                    .max(if v.pluck { v.p_dur } else { 0 })
                    .max(if v.squeak { v.sq_dur } else { 0 })
            });
            hdrs[slot].dwBytesRecorded = 0;
            if waveOutWrite(hwo, &mut hdrs[slot], size_of::<WAVEHDR>() as u32) == 0 {
                in_flight[slot] = true;
                streaming = true;
            }
            slot = (slot + 1) % AUDIO_BUFS;
        }
        waveOutReset(hwo);
        for i in 0..AUDIO_BUFS {
            waveOutUnprepareHeader(hwo, &mut hdrs[i], size_of::<WAVEHDR>() as u32);
        }
        waveOutClose(hwo);
    }
}

// ---------- 钩子 → 主线程通道 ----------
struct KeyEvt { vk: u32 }

unsafe extern "system" fn hook_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if ACTIVE.load(std::sync::atomic::Ordering::Relaxed)
        && code == HC_ACTION && wparam == WM_KEYDOWN as usize {
        let kb = &*(lparam as *const KBDLLHOOKSTRUCT);
        if (kb.flags & LLKHF_UP) == 0 && is_typing_key(kb.vkCode) {
            let h = HW.load(std::sync::atomic::Ordering::Relaxed) as HWND;
            if !h.is_null() { PostMessageW(h, WM_APP_KEY, kb.vkCode as WPARAM, 0); }
        }
    }
    CallNextHookEx(null_mut(), code, wparam, lparam)
}

static MOUSE_WATCH_HW: AtomicUsize = AtomicUsize::new(0);

/// PowerToys Mouse Highlighter 式监听：低级鼠标钩子装在**独立线程**，回调只做一次
/// PostMessage 并立即 CallNextHookEx，不拦截、不绘图、不等主线程 → 动画与菜单都不卡鼠标。
unsafe extern "system" fn mouse_watch_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION {
        let ms = &*(lparam as *const MSLLHOOKSTRUCT);
        if wparam == WM_LBUTTONDOWN as usize || wparam == WM_RBUTTONDOWN as usize {
            let main = HW.load(Ordering::Relaxed) as HWND;
            if !main.is_null() && ACTIVE.load(Ordering::Relaxed)
                && MOUSE_FX.load(Ordering::Relaxed) != 0 {
                let btn = if wparam == WM_RBUTTONDOWN as usize { 1usize } else { 0 };
                let wp = ((btn << 16) | ((ms.pt.x as usize) & 0xFFFF)) as WPARAM;
                PostMessageW(main, WM_APP_MOUSE, wp, ms.pt.y as LPARAM);
            }
        } else if wparam == WM_MOUSEWHEEL as usize
            && WPM_ON.load(Ordering::Relaxed) && !BADGE_LOCK.load(Ordering::Relaxed) {
            let bh = BADGE_HW.load(Ordering::Relaxed) as HWND;
            if !bh.is_null() {
                let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
                if GetWindowRect(bh, &mut r) != 0
                    && ms.pt.x >= r.left && ms.pt.x < r.right
                    && ms.pt.y >= r.top && ms.pt.y < r.bottom {
                    PostMessageW(bh, WM_MOUSEWHEEL,
                        (ms.mouseData & 0xFFFF0000) as WPARAM, 0);
                }
            }
        }
    }
    CallNextHookEx(null_mut(), code, wparam, lparam)
}

unsafe extern "system" fn mouse_watch_wndproc(
    hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM,
) -> LRESULT {
    DefWindowProcW(hwnd, msg, wp, lp)
}

/// 独立消息线程：始终 pump 消息，保证 WH_MOUSE_LL 回调即时返回系统
unsafe fn mouse_watch_thread(hinst: HINSTANCE) {
    let cls: Vec<u16> = "TypingFxMouseWatch\0".encode_utf16().collect();
    let mut wc: WNDCLASSW = zeroed();
    wc.lpfnWndProc = Some(mouse_watch_wndproc);
    wc.hInstance = hinst;
    wc.lpszClassName = cls.as_ptr();
    RegisterClassW(&wc);
    let hwnd = CreateWindowExW(0, cls.as_ptr(), null(), WS_POPUP,
        0, 0, 1, 1, null_mut(), null_mut(), hinst, null_mut());
    MOUSE_WATCH_HW.store(hwnd as usize, Ordering::Relaxed);
    let hook = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_watch_proc), hinst, 0);
    let mut msg: MSG = zeroed();
    while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
        TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }
    if !hook.is_null() { UnhookWindowsHookEx(hook); }
    DestroyWindow(hwnd);
    MOUSE_WATCH_HW.store(0, Ordering::Relaxed);
}

/// 除纯修饰键/锁键/Esc/F 键外，所有按键都可能产生输入（含小键盘、IME 组合键、方向键、符号）
fn is_typing_key(vk: u32) -> bool {
    !matches!(vk,
        0x00 | 0x1B | 0x10..=0x12 | 0x14..=0x15 | 0x5B..=0x5D |
        0x70..=0x7F | 0x90..=0x91 | 0xA0..=0xA5)
}

use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicUsize, Ordering};
use std::sync::Mutex;
static HW: AtomicUsize = AtomicUsize::new(0);
static ACTIVE: AtomicBool = AtomicBool::new(true);
static PILE: AtomicBool = AtomicBool::new(false);
static MILESTONE: AtomicBool = AtomicBool::new(true);  // 连击里程碑托盘闪示
static PIP_A: AtomicBool = AtomicBool::new(true);      // 里程碑琵琶上行琶音
static WPM_ON: AtomicBool = AtomicBool::new(true);     // 键速标徽
static MOUSE_FX: AtomicU32 = AtomicU32::new(2); // 鼠标点击特效：0=关闭，1=四射，2=光圈
static FEEL: AtomicU32 = AtomicU32::new(0);            // 0=柔润 1=清脆 2=复古 3=无声音
fn sound_on() -> bool { FEEL.load(Ordering::Relaxed) != 3 }
static THEME: AtomicU32 = AtomicU32::new(0);      // 0=自动，1=深色，2=浅色（黑白适配）
static SIZE_LEVEL: AtomicU32 = AtomicU32::new(0); // 0=自动，1..5=小/中/大/超大/极大
static CAP_LEVEL: AtomicU32 = AtomicU32::new(3);  // 1..5=少/中/多/超多/非常多
static DESK_H: AtomicI32 = AtomicI32::new(1080);
// 标徽拖动定位（常驻穿透，未锁定时按住标徽即可拖动）
static BADGE_X: AtomicI32 = AtomicI32::new(i32::MIN); // 自定义左上角，i32::MIN=自动锚点
static BADGE_Y: AtomicI32 = AtomicI32::new(i32::MIN);
static BADGE_LOCK: AtomicBool = AtomicBool::new(false);
static BADGE_SIZE: AtomicI32 = AtomicI32::new(48); // 标徽字号 10..220，滚轮调节
static BADGE_DRAG: Mutex<Option<(i32, i32, i32, i32)>> = Mutex::new(None);
static BADGE_HW: AtomicUsize = AtomicUsize::new(0);
static MODE: AtomicU32 = AtomicU32::new(0); // 0=光环 1=打地鼠 2=对线
const MODE_NAMES: [&str; 3] = ["光环", "打地鼠", "对线"];

const SIZE_SCALES: [f32; 6] = [0.0, 0.75, 1.0, 1.5, 2.0, 3.0];
const CAP_VALUES: [usize; 6] = [0, 120, 220, 360, 560, 900];

fn auto_size_level(desk_h: i32) -> u32 {
    if desk_h > 1800 { 5 } else if desk_h > 1200 { 3 } else { 2 }
}
fn effective_size_level() -> u32 {
    let l = SIZE_LEVEL.load(Ordering::Relaxed);
    if l == 0 { auto_size_level(DESK_H.load(Ordering::Relaxed)) } else { l }
}
fn size_scale() -> f32 { SIZE_SCALES[effective_size_level() as usize] }
fn cap_total() -> usize { CAP_VALUES[CAP_LEVEL.load(Ordering::Relaxed) as usize] }

fn settings_path() -> Option<std::path::PathBuf> {
    let dir = std::env::var_os("APPDATA")?;
    Some(std::path::PathBuf::from(dir).join("TypingFx").join("settings.txt"))
}
struct Settings { pile: bool, size: u32, cap: u32, font: u32,
    theme: u32, milestone: bool, pipa: bool, wpm: bool, mouse_fx: u32, feel: u32,
    mode: u32, badge_lock: bool, badge_size: i32, badge_pos: Option<(i32, i32)> }

fn load_settings() -> Settings {
    let s = settings_path().and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default();
    let get = |key: &str| s.lines().find_map(|l| l.trim().strip_prefix(key))
        .and_then(|v| v.parse::<u32>().ok());
    let get_i = |key: &str| s.lines().find_map(|l| l.trim().strip_prefix(key))
        .and_then(|v| v.parse::<i32>().ok());
    let flag = |key: &str| s.lines().any(|l| l.trim() == format!("{}=1", key));
    let on = |key: &str| !s.lines().any(|l| l.trim() == format!("{}=0", key));
    // 旧版 sound=0 迁移为「无声音」
    let old_muted = s.lines().any(|l| l.trim() == "sound=0");
    Settings {
        pile: flag("pile"),
        milestone: on("milestone"),
        pipa: on("pipa"),
        wpm: on("wpm"),
        // 旧版 mouse=1 迁移为「光圈」，mouse=0 为关闭
        mouse_fx: get("mfx=").filter(|&v| v <= 2).unwrap_or_else(|| if on("mouse") { 2 } else { 0 }),
        size: get("size=").filter(|&v| (1..=5).contains(&v)).unwrap_or(0),
        cap: get("cap=").filter(|&v| (1..=5).contains(&v)).unwrap_or(3),
        font: get("font=").unwrap_or(0),
        feel: match get("feel=") {
            Some(v) if v <= 3 => v,
            _ => if old_muted { 3 } else { 0 },
        },
        theme: get("theme=").filter(|&v| v <= 2).unwrap_or(0),
        mode: get("mode=").filter(|&v| v <= 2).unwrap_or(0),
        badge_lock: flag("lock"),
        badge_size: get_i("bsize=").filter(|&v| (10..=220).contains(&v)).unwrap_or(48),
        badge_pos: get_i("bx=").zip(get_i("by=")),
    }
}
fn save_settings() {
    if let Some(p) = settings_path() {
        if let Some(dir) = p.parent() { let _ = std::fs::create_dir_all(dir); }
        let b = |v: bool| if v { 1 } else { 0 };
        let bx = BADGE_X.load(Ordering::Relaxed);
        let by = BADGE_Y.load(Ordering::Relaxed);
        let pos = if bx != i32::MIN && by != i32::MIN {
            format!("bx={}\nby={}\n", bx, by)
        } else { String::new() };
        let _ = std::fs::write(p, format!(
            "pile={}\nsize={}\ncap={}\nfont={}\ntheme={}\nmilestone={}\npipa={}\nwpm={}\nmouse={}\nmfx={}\nfeel={}\nmode={}\nlock={}\nbsize={}\n{}",
            b(PILE.load(Ordering::Relaxed)),
            SIZE_LEVEL.load(Ordering::Relaxed), CAP_LEVEL.load(Ordering::Relaxed),
            FONT_LEVEL.load(Ordering::Relaxed),
            THEME.load(Ordering::Relaxed),
            b(MILESTONE.load(Ordering::Relaxed)),
            b(PIP_A.load(Ordering::Relaxed)),
            b(WPM_ON.load(Ordering::Relaxed)),
            b(MOUSE_FX.load(Ordering::Relaxed) != 0), MOUSE_FX.load(Ordering::Relaxed),
            FEEL.load(Ordering::Relaxed), MODE.load(Ordering::Relaxed),
            b(BADGE_LOCK.load(Ordering::Relaxed)), BADGE_SIZE.load(Ordering::Relaxed), pos));
    }
}

/// 跟随 Windows 深浅色：AppsUseLightTheme 0=深色 1=浅色
fn system_dark() -> bool {
    let path: Vec<u16> = "Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize\0"
        .encode_utf16().collect();
    let val: Vec<u16> = "AppsUseLightTheme\0".encode_utf16().collect();
    unsafe {
        let mut h = 0usize;
        if RegOpenKeyExW(0x8000_0001, path.as_ptr(), 0, 1, &mut h) == 0 {
            let mut v = 1u32; let mut len = 4u32; let mut ty = 4u32;
            let ok = RegQueryValueExW(h, val.as_ptr(), null(), &mut ty,
                &mut v as *mut u32 as *mut u8, &mut len) == 0;
            RegCloseKey(h);
            if ok { return v == 0; }
        }
    }
    true
}
fn is_dark() -> bool {
    match THEME.load(Ordering::Relaxed) { 1 => true, 2 => false, _ => system_dark() }
}

/// 原生菜单跟随进程深浅色策略（uxtheme 导出序号 104/135/136，Win10 1903+）
unsafe fn apply_menu_theme(dark: bool) {
    static UXTHEME: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    let h = *UXTHEME.get_or_init(|| {
        let name: Vec<u16> = "uxtheme.dll\0".encode_utf16().collect();
        LoadLibraryW(name.as_ptr()) as usize
    });
    if h == 0 { return; }
    let set_pref: Option<unsafe extern "system" fn(u32) -> u32> =
        std::mem::transmute(GetProcAddress(h as HINSTANCE, 135 as *const u8));
    let refresh: Option<unsafe extern "system" fn()> =
        std::mem::transmute(GetProcAddress(h as HINSTANCE, 104 as *const u8));
    let flush: Option<unsafe extern "system" fn()> =
        std::mem::transmute(GetProcAddress(h as HINSTANCE, 136 as *const u8));
    // 0=默认 1=允许深色 2=强制深色 3=强制浅色
    if let Some(f) = set_pref { f(if dark { 2 } else { 3 }); }
    if let Some(f) = refresh { f(); }
    if let Some(f) = flush { f(); }
}

/// 深浅背景两套特效配色：深色用亮霓虹，浅色用高饱和深色，白底上也清晰
fn fx_palette(del: bool, enter: bool, wave: bool) -> [u8; 3] {
    if is_dark() {
        if del { [255, 90, 90] } else if enter { [255, 220, 100] }
        else if wave { [140, 225, 255] } else { [150, 230, 255] }
    } else {
        if del { [205, 35, 40] } else if enter { [210, 125, 0] }
        else if wave { [0, 120, 215] } else { [0, 135, 225] }
    }
}
fn trail_palette(del: bool) -> [[u8; 3]; 6] {
    if is_dark() {
        if del { [[255, 90, 80], [255, 150, 90], [255, 210, 110], [255, 120, 140], [255, 180, 120], [255, 240, 200]] }
        else { [[255, 235, 160], [130, 235, 255], [255, 140, 210], [180, 255, 170], [190, 190, 255], [255, 255, 255]] }
    } else {
        if del { [[200, 30, 35], [215, 85, 0], [185, 120, 0], [195, 30, 90], [150, 55, 40], [110, 40, 40]] }
        else { [[225, 140, 0], [0, 130, 220], [205, 45, 145], [25, 150, 60], [105, 85, 215], [70, 75, 90]] }
    }
}
/// 鼠标火花配色：左键冷色，右键暖色，便于区分
fn mouse_palette(right: bool) -> [u8; 3] {
    if is_dark() {
        if right { [255, 175, 110] } else { [150, 230, 255] }
    } else {
        if right { [220, 95, 20] } else { [0, 135, 225] }
    }
}
static FONT_LEVEL: AtomicU32 = AtomicU32::new(0); // 0=emoji，1..=60=系统字体序号
static MSAA_CACHE: Mutex<(usize, u128, POINT)> = Mutex::new((0, 0, POINT { x: 0, y: 0 }));

/// 当前输入焦点的插入符屏幕坐标（真实打字位置）
fn msaa_caret(focus: HWND) -> Option<POINT> {
    unsafe {
        let mut acc = null_mut();
        if AccessibleObjectFromWindow(focus, OBJID_CARET, &IID_IACCESSIBLE, &mut acc) != 0
            || acc.is_null() { return None; }
        let mut x = 0; let mut y = 0; let mut cx = 0; let mut cy = 0;
        let v = VARIANT { vt: VT_I4, r1: 0, r2: 0, r3: 0, lVal: CHILDID_SELF, r4: 0 };
        let hr = (vtbl::<IAccessibleV>(acc).acc_location)(acc, &mut x, &mut y, &mut cx, &mut cy, &v);
        release(acc); // Release
        if hr == 0 && cx >= 0 && cy >= 0 && cx <= 80 && cy <= 80 {
            return Some(POINT { x: x + cx, y: y + cy });
        }
    }
    None
}

fn caret_screen_pos(desk: &Desktop) -> POINT {
    unsafe {
        let fg = GetForegroundWindow();
        if !fg.is_null() {
            let tid = GetWindowThreadProcessId(fg, null_mut());
            if tid != 0 {
                let mut gti: GUITHREADINFO = zeroed();
                gti.cbSize = size_of::<GUITHREADINFO>() as u32;
                if GetGUIThreadInfo(tid, &mut gti) != 0 {
                    if !gti.hwndCaret.is_null() {
                        // rcCaret 相对 hwndCaret 客户区，必须映射到屏幕坐标
                        let mut p = POINT { x: gti.rcCaret.right, y: gti.rcCaret.bottom };
                        MapWindowPoints(gti.hwndCaret, null_mut(), &mut p, 1);
                        if p.x >= desk.x - 20 && p.x <= desk.x + desk.w + 20
                            && p.y >= desk.y - 20 && p.y <= desk.y + desk.h + 20 {
                            return p;
                        }
                    }
                    // 同一焦点窗口 90ms 内复用 MSAA 结果，避免连打时每次跨进程 COM 查询
                    let now_ms = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_millis();
                    let key = gti.hwndFocus as usize;
                    let cached = MSAA_CACHE.lock().ok().and_then(|g| {
                        if g.0 == key && now_ms.saturating_sub(g.1) < 90 {
                            Some(POINT { x: g.2.x, y: g.2.y })
                        } else { None }
                    });
                    let p = match cached {
                        Some(p) => Some(p),
                        None => {
                            let r = msaa_caret(gti.hwndFocus);
                            if let Some(q) = r {
                                if let Ok(mut g) = MSAA_CACHE.lock() { *g = (key, now_ms, POINT { x: q.x, y: q.y }); }
                            }
                            r
                        }
                    };
                    if let Some(p) = p {
                        if p.x >= desk.x - 20 && p.x <= desk.x + desk.w + 20
                            && p.y >= desk.y - 20 && p.y <= desk.y + desk.h + 20 {
                            return p;
                        }
                    }
                }
            }
        }
    }
    let mut p = POINT { x: 0, y: 0 };
    unsafe { GetCursorPos(&mut p); }
    p
}

unsafe fn menu_item(menu: HMENU, flags: u32, id: WPARAM, text: &str) {
    let t: Vec<u16> = format!("{}\0", text).encode_utf16().collect();
    AppendMenuW(menu, flags, id, t.as_ptr());
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        // 明确把鼠标命中测试交给下层窗口：缺了它全屏置顶层会吞掉任务栏点击
        WM_NCHITTEST => { return HTTRANSPARENT; }
        WM_DESTROY => { PostQuitMessage(0); return 0; }
        WM_CLOSE => { DestroyWindow(hwnd); return 0; }
        WM_APP_TRAY => {
            if lparam as u32 == WM_LBUTTONUP {
                PostMessageW(hwnd, WM_APP_TOGGLE, 0, 0);
                return 0;
            }
            if lparam as u32 == WM_RBUTTONUP {
                let mut pt = POINT { x: 0, y: 0 };
                GetCursorPos(&mut pt);
                let h = hwnd as usize;
                std::thread::spawn(move || unsafe { show_tray_menu(h as HWND, pt); });
                return 0;
            }
            return 0;
        }
        WM_COMMAND => { handle_menu_cmd(hwnd, wparam & 0xFFFF); return 0; }
        WM_APP_MENUCMD => { handle_menu_cmd(hwnd, wparam); return 0; }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

/// 托盘菜单在独立线程显示：TrackPopupMenu 是模态阻塞调用，放主线程会冻结特效渲染
unsafe fn show_tray_menu(hwnd: HWND, pt: POINT) {
    // TrackPopupMenu 要求所属窗口属于调用线程；在菜单线程建一个隐藏宿主窗口
    static CLS: std::sync::OnceLock<u16> = std::sync::OnceLock::new();
    let atom = *CLS.get_or_init(|| {
        let name: Vec<u16> = "TypingFxMenuHelper\0".encode_utf16().collect();
        let mut wc: WNDCLASSW = zeroed();
        wc.lpfnWndProc = Some(DefWindowProcW);
        wc.hInstance = GetModuleHandleW(null());
        wc.lpszClassName = name.as_ptr();
        RegisterClassW(&wc)
    });
    let helper = CreateWindowExW(0, atom as usize as *const u16, null(),
        0, 0, 0, 0, 0, null_mut(), null_mut(), GetModuleHandleW(null()), null_mut());
    if !helper.is_null() { SetForegroundWindow(helper); }
    apply_menu_theme(is_dark());
    let menu = CreatePopupMenu();
    if !menu.is_null() {
        let chk = |on: bool| if on { MF_CHECKED } else { 0 };
        menu_item(menu, MF_STRING | MF_DISABLED | MF_GRAYED, 0,
                  &format!("打字特效 {}", APP_VERSION));
        AppendMenuW(menu, MF_SEPARATOR, 0, null());
        let mode_sub = CreatePopupMenu();
        if !mode_sub.is_null() {
            let cur = MODE.load(Ordering::Relaxed);
            for (i, label) in MODE_NAMES.iter().enumerate() {
                let lv = i as u32;
                menu_item(mode_sub, MF_STRING | chk(lv == cur),
                          IDM_MODE_1 + i as WPARAM, label);
            }
            menu_item(menu, MF_STRING | MF_POPUP, mode_sub as WPARAM, "模式");
        }
        let feel_sub = CreatePopupMenu();
        if !feel_sub.is_null() {
            let cur = FEEL.load(Ordering::Relaxed);
            for (i, label) in FEEL_NAMES.iter().enumerate() {
                let lv = i as u32;
                menu_item(feel_sub, MF_STRING | chk(lv == cur),
                          IDM_FEEL_1 + i as WPARAM, label);
            }
            menu_item(menu, MF_STRING | MF_POPUP, feel_sub as WPARAM, "声效");
        }
        menu_item(menu, MF_STRING | chk(PIP_A.load(Ordering::Relaxed)),
                  IDM_PIPA, "琵琶音");
        menu_item(menu, MF_STRING | chk(MILESTONE.load(Ordering::Relaxed)),
                  IDM_MILESTONE, "连击里程碑");
        menu_item(menu, MF_STRING | chk(WPM_ON.load(Ordering::Relaxed)),
                  IDM_WPM, "键速标徽");
        menu_item(menu, MF_STRING | chk(BADGE_LOCK.load(Ordering::Relaxed)),
                  IDM_BADGE_LOCK, "锁定标徽");
        menu_item(menu, MF_STRING, IDM_BADGE_RESET, "重置标徽");
        let mouse_sub = CreatePopupMenu();
        if !mouse_sub.is_null() {
            let cur = MOUSE_FX.load(Ordering::Relaxed);
            for (i, label) in ["关闭", "四射", "光圈"].iter().enumerate() {
                let lv = i as u32;
                menu_item(mouse_sub, MF_STRING | chk(lv == cur),
                          IDM_MOUSE_OFF + i as WPARAM, label);
            }
            menu_item(menu, MF_STRING | MF_POPUP, mouse_sub as WPARAM, "鼠标点击特效");
        }
        menu_item(menu, MF_STRING | chk(PILE.load(Ordering::Relaxed)),
                  IDM_PILE, "底部 emoji 堆叠");
        AppendMenuW(menu, MF_SEPARATOR, 0, null());
        let sub = CreatePopupMenu();
        if !sub.is_null() {
            let cur = effective_size_level();
            for (i, label) in ["小", "中", "大", "超大", "极大"].iter().enumerate() {
                let lv = (i + 1) as u32;
                menu_item(sub, MF_STRING | chk(lv == cur),
                          IDM_SIZE_1 + i as WPARAM, label);
            }
            menu_item(menu, MF_STRING | MF_POPUP, sub as WPARAM, "emoji 大小");
        }
        let sub2 = CreatePopupMenu();
        if !sub2.is_null() {
            let cur = CAP_LEVEL.load(Ordering::Relaxed);
            for (i, label) in ["少", "中", "多", "超多", "非常多"].iter().enumerate() {
                let lv = (i + 1) as u32;
                menu_item(sub2, MF_STRING | chk(lv == cur),
                          IDM_CAP_1 + i as WPARAM, label);
            }
            menu_item(menu, MF_STRING | MF_POPUP, sub2 as WPARAM, "粒子上限");
        }
        let sub3 = CreatePopupMenu();
        if !sub3.is_null() {
            let cur = FONT_LEVEL.load(Ordering::Relaxed);
            menu_item(sub3, MF_STRING | chk(cur == 0),
                      IDM_FONT_EMOJI, "emoji（默认）");
            AppendMenuW(sub3, MF_SEPARATOR, 0, null());
            for (i, name) in system_font_names().iter().take(MAX_FONT_MENU).enumerate() {
                let lv = (i + 1) as u32;
                menu_item(sub3, MF_STRING | chk(lv == cur),
                          IDM_FONT_1 + i as WPARAM, name);
            }
            menu_item(menu, MF_STRING | MF_POPUP, sub3 as WPARAM, "字体");
        }
        let sub4 = CreatePopupMenu();
        if !sub4.is_null() {
            let cur = THEME.load(Ordering::Relaxed);
            for (i, label) in ["自动", "深色", "浅色"].iter().enumerate() {
                let lv = i as u32;
                menu_item(sub4, MF_STRING | chk(lv == cur),
                          IDM_THEME_AUTO + i as WPARAM, label);
            }
            menu_item(menu, MF_STRING | MF_POPUP, sub4 as WPARAM, "黑白主题");
        }
        AppendMenuW(menu, MF_SEPARATOR, 0, null());
        menu_item(menu, MF_STRING, IDM_EXIT, "退出");
        let cmd = TrackPopupMenu(menu, TPM_LEFTALIGN | TPM_RETURNCMD,
                                 pt.x, pt.y, 0, helper, null());
        DestroyMenu(menu);
        if !helper.is_null() { DestroyWindow(helper); }
        if cmd != 0 { PostMessageW(hwnd, WM_APP_MENUCMD, cmd as WPARAM, 0); }
    }
}

unsafe fn handle_menu_cmd(hwnd: HWND, c: WPARAM) {
    if c == IDM_EXIT {
        DestroyWindow(hwnd);
    } else if c == IDM_PILE {
        PILE.store(!PILE.load(Ordering::Relaxed), Ordering::Relaxed);
        save_settings();
        PostMessageW(hwnd, WM_APP_PILE, 0, 0);
    } else if c == IDM_MILESTONE {
        MILESTONE.store(!MILESTONE.load(Ordering::Relaxed), Ordering::Relaxed);
        save_settings();
    } else if c == IDM_PIPA {
        PIP_A.store(!PIP_A.load(Ordering::Relaxed), Ordering::Relaxed);
        save_settings();
    } else if c == IDM_WPM {
        WPM_ON.store(!WPM_ON.load(Ordering::Relaxed), Ordering::Relaxed);
        save_settings();
        PostMessageW(hwnd, WM_APP_WPM, 0, 0);
    } else if c == IDM_BADGE_LOCK {
        let lock = !BADGE_LOCK.load(Ordering::Relaxed);
        BADGE_LOCK.store(lock, Ordering::Relaxed);
        *BADGE_DRAG.lock().unwrap() = None;
        ReleaseCapture();
        let bh = BADGE_HW.load(Ordering::Relaxed) as HWND;
        if !bh.is_null() { set_badge_hit(bh, lock); }
        save_settings();
    } else if c == IDM_BADGE_RESET {
        BADGE_SIZE.store(48, Ordering::Relaxed);
        BADGE_X.store(i32::MIN, Ordering::Relaxed);
        BADGE_Y.store(i32::MIN, Ordering::Relaxed);
        save_settings();
        PostMessageW(hwnd, WM_NULL, 0, 0);
    } else if (IDM_MOUSE_OFF..=IDM_MOUSE_HALO).contains(&c) {
        MOUSE_FX.store((c - IDM_MOUSE_OFF) as u32, Ordering::Relaxed);
        save_settings();
    } else if (IDM_MODE_1..=IDM_MODE_3).contains(&c) {
        MODE.store((c - IDM_MODE_1) as u32, Ordering::Relaxed);
        save_settings();
        PostMessageW(hwnd, WM_NULL, 0, 0);
    } else if (IDM_FEEL_1..=IDM_FEEL_4).contains(&c) {
        FEEL.store((c - IDM_FEEL_1) as u32, Ordering::Relaxed);
        save_settings();
        PostMessageW(hwnd, WM_APP_SOUND, 0, 0);
    } else if (IDM_THEME_AUTO..=IDM_THEME_LIGHT).contains(&c) {
        THEME.store((c - IDM_THEME_AUTO) as u32, Ordering::Relaxed);
        save_settings();
    } else if (IDM_SIZE_1..=IDM_SIZE_5).contains(&c) {
        SIZE_LEVEL.store((c - IDM_SIZE_1 + 1) as u32, Ordering::Relaxed);
        save_settings();
        PostMessageW(hwnd, WM_APP_SIZE, 0, 0);
    } else if (IDM_CAP_1..=IDM_CAP_5).contains(&c) {
        CAP_LEVEL.store((c - IDM_CAP_1 + 1) as u32, Ordering::Relaxed);
        save_settings();
    } else if c == IDM_FONT_EMOJI
        || (IDM_FONT_1..=IDM_FONT_1 + MAX_FONT_MENU as WPARAM - 1).contains(&c) {
        FONT_LEVEL.store(if c == IDM_FONT_EMOJI { 0 } else { (c - IDM_FONT_1 + 1) as u32 }, Ordering::Relaxed);
        save_settings();
        PostMessageW(hwnd, WM_APP_FONT, 0, 0);
    }
}

// ---------- 系统字体按需栅格化（Direct2D COLRv1，预乘 BGRA） ----------
const EMOJI_CHARS: [&str; 36] = [
    "🔥", "🎉", "💥", "✨", "🌟", "🚀", "💫", "⭐", "🎊", "⚡", "🌸", "😀",
    "😂", "🥳", "😎", "🤩", "😍", "🤗", "🍀", "🌈", "🌻", "🍓", "🍒", "🍉",
    "🐱", "🐶", "🦊", "🐼", "🐧", "🦄", "🎵", "🎨", "💎", "🏆", "🎁", "🛸",
];
const PALETTE: [[u8; 3]; 6] = [
    [255, 235, 160], [130, 235, 255], [255, 140, 210],
    [180, 255, 170], [190, 190, 255], [255, 255, 255],
];
const GLYPH_SLOTS: usize = 120;

// 参考图抠图生成的预乘 BGRA 精灵（编译期内嵌，零运行时解码）
include!("hammer_data.rs");
include!("mole_data.rs");

struct EmojiSprite { data: Vec<u8>, w: usize, h: usize }

struct GlyphRaster {
    tf: *mut c_void, rt: *mut c_void,
    hdc: HDC, hbm: HBITMAP, bits: *mut c_void,
    cw: usize, ch: usize,
}

impl GlyphRaster {
    /// 临时 DWrite 工厂只用来创建 TextFormat，创建后立即释放：
    /// 避免常驻 IDWriteFontCollection（约 270MB 私有内存）
    unsafe fn make_tf(family: &str, size: f32) -> *mut c_void {
        let mut wf = null_mut();
        if DWriteCreateFactory(0, &IID_WRITE_FACTORY, &mut wf) != 0 || wf.is_null() { return null_mut(); }
        let name: Vec<u16> = format!("{}\0", family).encode_utf16().collect();
        let locale: Vec<u16> = "en-US\0".encode_utf16().collect();
        let mut tf = null_mut();
        let hr = (vtbl::<IDWriteFactoryV>(wf).create_text_format)(
            wf, name.as_ptr(), null_mut(), 400, 0, 5, size, locale.as_ptr(), &mut tf);
        release(wf);
        if hr != 0 { null_mut() } else { tf }
    }

    unsafe fn new(size: f32, family: &str) -> Option<Self> {
        Self::new_ex(size, family, 256, 256)
    }
    unsafe fn new_ex(size: f32, family: &str, cw: usize, ch: usize) -> Option<Self> {
        let tf = Self::make_tf(family, size);
        if tf.is_null() { return None; }

        let mut df = null_mut();
        if D2D1CreateFactory(0, &IID_D2D_FACTORY, null_mut(), &mut df) != 0 || df.is_null() {
            release(tf); return None;
        }
        let props = D2D1_RENDER_TARGET_PROPERTIES {
            rt_type: 0,
            pixel_format: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM,
                                               alpha_mode: D2D1_ALPHA_MODE_PREMULTIPLIED },
            dpi_x: 96.0, dpi_y: 96.0, usage: 0, min_level: 0,
        };
        let mut rt = null_mut();
        if (vtbl::<ID2D1FactoryV>(df).create_dc_render_target)(df, &props, &mut rt) != 0 || rt.is_null() {
            release(df); release(tf); return None;
        }
        release(df);

        let hdc = CreateCompatibleDC(null_mut());
        let mut bi: BITMAPINFO = zeroed();
        bi.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
        bi.bmiHeader.biWidth = cw as i32; bi.bmiHeader.biHeight = -(ch as i32);
        bi.bmiHeader.biPlanes = 1; bi.bmiHeader.biBitCount = 32;
        bi.bmiHeader.biCompression = BI_RGB;
        let mut bits: *mut c_void = null_mut();
        let hbm = CreateDIBSection(hdc, &bi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        if hbm.is_null() || bits.is_null() {
            DeleteDC(hdc); release(rt); release(tf); return None;
        }
        SelectObject(hdc, hbm);
        let rc = RECT { left: 0, top: 0, right: cw as i32, bottom: ch as i32 };
        let rv = vtbl::<ID2D1RenderTargetV>(rt);
        (vtbl::<ID2D1DCRenderTargetV>(rt).bind_dc)(rt, hdc, &rc);
        (rv.set_text_antialias_mode)(rt, D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
        Some(Self { tf, rt, hdc, hbm, bits, cw, ch })
    }

    unsafe fn render_inner(&self, ch: &str, color: [u8; 3], shadow: Option<[u8; 3]>) -> Option<EmojiSprite> {
        let (cw, ch_px) = (self.cw, self.ch);
        let rv = vtbl::<ID2D1RenderTargetV>(self.rt);
        let boxf = D2D1_RECT_F { left: 0.0, top: 0.0, right: cw as f32, bottom: ch_px as f32 };
        let text: Vec<u16> = ch.encode_utf16().collect();
        let c = D2D1_COLOR_F { r: color[0] as f32 / 255.0, g: color[1] as f32 / 255.0,
                               b: color[2] as f32 / 255.0, a: 1.0 };
        let mut brush = null_mut();
        (rv.create_solid_color_brush)(self.rt, &c, null_mut(), &mut brush);
        let mut sbrush = null_mut();
        if let Some(sc) = shadow {
            let sc = D2D1_COLOR_F { r: sc[0] as f32 / 255.0, g: sc[1] as f32 / 255.0,
                                    b: sc[2] as f32 / 255.0, a: 0.75 };
            (rv.create_solid_color_brush)(self.rt, &sc, null_mut(), &mut sbrush);
        }
        (rv.begin_draw)(self.rt);
        (rv.clear)(self.rt, &D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 0.0 });
        if !sbrush.is_null() {
            let sh = D2D1_RECT_F { left: 1.2, top: 1.2, right: cw as f32, bottom: ch_px as f32 };
            (rv.draw_text)(self.rt, text.as_ptr(), text.len() as u32, self.tf, &sh, sbrush,
                           D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT, DWRITE_MEASURING_MODE_NATURAL);
        }
        (rv.draw_text)(self.rt, text.as_ptr(), text.len() as u32, self.tf, &boxf, brush,
                       D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT, DWRITE_MEASURING_MODE_NATURAL);
        (rv.end_draw)(self.rt, null_mut(), null_mut());
        if !brush.is_null() { release(brush); }
        if !sbrush.is_null() { release(sbrush); }

        let data = std::slice::from_raw_parts(self.bits as *const u8, cw * ch_px * 4);
        let mut x0 = cw; let mut y0 = ch_px; let mut x1 = 0usize; let mut y1 = 0usize;
        for y in 0..ch_px {
            for x in 0..cw {
                if data[(y * cw + x) * 4 + 3] > 6 {
                    if x < x0 { x0 = x; } if x > x1 { x1 = x; }
                    if y < y0 { y0 = y; } if y > y1 { y1 = y; }
                }
            }
        }
        if x1 < x0 || y1 < y0 { return None; }
        let x0 = x0.saturating_sub(2); let y0 = y0.saturating_sub(2);
        let x1 = (x1 + 2).min(cw - 1); let y1 = (y1 + 2).min(ch_px - 1);
        let w = x1 - x0 + 1; let h = y1 - y0 + 1;
        let mut cropped = Vec::with_capacity(w * h * 4);
        for y in y0..=y1 {
            let row = &data[(y * cw + x0) * 4..(y * cw + x1 + 1) * 4];
            cropped.extend_from_slice(row);
        }
        Some(EmojiSprite { data: cropped, w, h })
    }

    unsafe fn render(&self, ch: &str, color: [u8; 3]) -> Option<EmojiSprite> {
        self.render_inner(ch, color, None)
    }
}

impl Drop for GlyphRaster {
    fn drop(&mut self) {
        unsafe {
            DeleteObject(self.hbm); DeleteDC(self.hdc);
            if !self.rt.is_null() { release(self.rt); }
            if !self.tf.is_null() { release(self.tf); }
        }
    }
}

fn system_font_names() -> &'static [String] {
    static CACHE: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
    CACHE.get_or_init(|| unsafe {
        unsafe extern "system" fn enum_cb(lf: *const LOGFONTW, _tm: *const c_void,
                                          _ft: u32, lp: LPARAM) -> i32 {
            if lf.is_null() { return 0; }
            let f = &*lf;
            let names = &mut *(lp as *mut Vec<String>);
            let n = f.lfFaceName.iter().position(|&c| c == 0).unwrap_or(32);
            if n == 0 { return 1; }
            let s = String::from_utf16_lossy(&f.lfFaceName[..n]);
            if !s.starts_with('@') && !names.contains(&s) { names.push(s); }
            1
        }
        let hdc = CreateCompatibleDC(null_mut());
        let mut lf: LOGFONTW = zeroed();
        lf.lfCharSet = 1; // DEFAULT_CHARSET
        let mut names: Vec<String> = Vec::new();
        EnumFontFamiliesExW(hdc, &lf, enum_cb as *const c_void,
                            &mut names as *mut Vec<String> as LPARAM, 0);
        DeleteDC(hdc);
        names.sort(); names.dedup();
        let priority = ["Segoe UI Emoji", "Microsoft YaHei", "SimSun", "SimHei", "KaiTi", "FangSong",
            "Consolas", "Arial", "Segoe UI", "Segoe UI Symbol", "Times New Roman", "Georgia",
            "Verdana", "Courier New", "Impact", "Trebuchet MS", "Lucida Console", "Calibri",
            "Cambria", "Comic Sans MS", "MS Gothic", "Yu Gothic", "宋体", "黑体", "楷体", "仿宋",
            "等线", "幼圆", "Wingdings", "Webdings", "华文彩云", "华文琥珀"];
        let mut out: Vec<String> = Vec::new();
        for p in priority {
            if let Some(pos) = names.iter().position(|x| x.eq_ignore_ascii_case(p)) {
                out.push(names.remove(pos));
            }
        }
        out.extend(names);
        out.truncate(MAX_FONT_MENU);
        out
    })
}

unsafe fn font_char_pool(family: &str) -> Vec<String> {
    let name: Vec<u16> = format!("{}\0", family).encode_utf16().collect();
    let hf = CreateFontW(128, 0, 0, 0, 400, 0, 0, 0, 1, 0, 0, 0, 0, name.as_ptr());
    if hf.is_null() { return vec![]; }
    let hdc = CreateCompatibleDC(null_mut());
    let old = SelectObject(hdc, hf);
    let mut cps: Vec<u32> = Vec::new();
    for cp in 0x21..=0x7E { cps.push(cp); }
    for cp in 0x4E00..=0x9FA5 { if cp % 5 == 0 { cps.push(cp); } }
    for cp in 0x3041..=0x3096 { cps.push(cp); }
    for cp in 0x30A1..=0x30F6 { cps.push(cp); }
    for cp in 0x391..=0x3C9 { cps.push(cp); }
    for cp in 0x410..=0x44F { cps.push(cp); }
    for cp in 0xFF01..=0xFF5E { if cp % 2 == 0 { cps.push(cp); } }
    let mut out = Vec::new();
    for cp in cps {
        let w = [cp as u16];
        let mut gi = [0u16; 1];
        if GetGlyphIndicesW(hdc, w.as_ptr(), 1, gi.as_mut_ptr(), 1) == 1 && gi[0] != 0xFFFF {
            if let Some(ch) = char::from_u32(cp) { out.push(ch.to_string()); }
        }
    }
    SelectObject(hdc, old);
    DeleteDC(hdc); DeleteObject(hf);
    out
}

/// 按需栅格化 + 槽位缓存：启动只渲染 1 个图标，其余随用随画
struct GlyphCache {
    raster: Option<GlyphRaster>,
    family: String,
    emoji_mode: bool,
    pool: Vec<String>,
    remaining: Vec<String>,
    chars: Vec<Option<String>>,
    pending: VecDeque<(usize, String, [u8; 3])>,
    next: usize,
    rng: u64,
}

impl GlyphCache {
    unsafe fn new() -> Self {
        Self {
            raster: None,
            family: "Segoe UI Emoji".to_string(),
            emoji_mode: true,
            pool: EMOJI_CHARS.iter().map(|s| s.to_string()).collect(),
            remaining: EMOJI_CHARS[1..].iter().map(|s| s.to_string()).collect(),
            chars: vec![None; GLYPH_SLOTS], pending: VecDeque::new(),
            next: 0, rng: 0x9E37_79B9_7F4A_7C15,
        }
    }
    /// 仅在有待栅格化字符时持有 D2D/DWrite；渲染完立即释放（每个彩色字形约 5.6MB 缓存）
    unsafe fn ensure_raster(&mut self) -> bool {
        if self.raster.is_none() {
            self.raster = GlyphRaster::new(128.0, &self.family);
        }
        self.raster.is_some()
    }
    unsafe fn maybe_drop_raster(&mut self) {
        if self.pending.is_empty() { self.raster = None; }
    }
    unsafe fn render_tray(&mut self, ch: &str) -> Option<EmojiSprite> {
        if !self.ensure_raster() { return None; }
        let sp = self.raster.as_ref().and_then(|r| r.render(ch, [255, 255, 255]));
        self.maybe_drop_raster();
        sp
    }
    unsafe fn init_tray_sprite(&mut self, tray: Option<EmojiSprite>) {
        // 启动只上传托盘 1 个字形，其余 35 个在空闲帧分摊，避免一次性占用 DWM 合成线程
        fx_comp_upload_begin();
        if let Some(sp) = &tray {
            fx_comp_upload_sprite(0, sp.w as i32, sp.h as i32, sp.data.as_ptr());
            self.chars[0] = Some("🔥".to_string());
            self.next = 1;
        }
        fx_comp_upload_end();
        self.enqueue(EMOJI_CHARS.len() - 1);
    }
    fn rand(&mut self) -> u64 {
        self.rng ^= self.rng << 13; self.rng ^= self.rng >> 7; self.rng ^= self.rng << 17;
        self.rng
    }
    fn enqueue(&mut self, n: usize) {
        if self.pool.is_empty() { return; }
        for _ in 0..n {
            if self.pending.len() >= 64 { break; }
            let idx = self.next;
            self.next = (self.next + 1) % GLYPH_SLOTS;
            let r = self.rand() as usize;
            let ch = if self.emoji_mode && !self.remaining.is_empty() {
                self.remaining.remove(r % self.remaining.len())
            } else {
                // 同批不重复字符，避免一次按键弹出相同的字
                let mut ch = self.pool[r % self.pool.len()].clone();
                for _ in 0..8 {
                    if !self.pending.iter().any(|(_, c, _)| *c == ch) { break; }
                    let k = self.rand() as usize;
                    ch = self.pool[k % self.pool.len()].clone();
                }
                ch
            };
            let color = if self.emoji_mode { [255, 255, 255] }
                else { PALETTE[(self.rand() as usize) % PALETTE.len()] };
            self.chars[idx] = None;
            self.pending.push_back((idx, ch, color));
        }
    }
    /// 同一次按键取不重复的已就绪槽位，避免几个相同 emoji 挤在一起
    fn picks(&mut self, n: usize) -> Vec<usize> {
        let mut ready: Vec<usize> = self.chars.iter().enumerate()
            .filter_map(|(i, c)| c.as_ref().map(|_| i)).collect();
        for i in (1..ready.len()).rev() {
            let j = (self.rand() as usize) % (i + 1);
            ready.swap(i, j);
        }
        ready.truncate(n);
        ready
    }
    unsafe fn tick_inner(&mut self, max: usize) {
        if self.pending.is_empty() || !self.ensure_raster() { return; }
        let mut done = 0;
        while done < max {
            let Some((idx, ch, color)) = self.pending.pop_front() else { break; };
            if let Some(sp) = self.raster.as_ref().and_then(|r| r.render(&ch, color)) {
                fx_comp_upload_sprite(idx as u32, sp.w as i32, sp.h as i32, sp.data.as_ptr());
                self.chars[idx] = Some(ch);
                done += 1;
            } else {
                self.chars[idx] = None;
            }
        }
        self.maybe_drop_raster();
    }
    unsafe fn tick(&mut self, max: usize) {
        if self.pending.is_empty() { return; }
        fx_comp_upload_begin();
        self.tick_inner(max);
        fx_comp_upload_end();
    }
    unsafe fn set_font_level(&mut self, lv: u32) {
        let family = if lv == 0 { None } else {
            system_font_names().get((lv - 1) as usize).cloned()
        };
        self.raster = None;
        self.family = family.clone().unwrap_or_else(|| "Segoe UI Emoji".to_string());
        if !self.ensure_raster() { return; }
        self.emoji_mode = family.is_none();
        self.pool = if let Some(name) = &family {
            font_char_pool(name)
        } else {
            EMOJI_CHARS.iter().map(|s| s.to_string()).collect()
        };
        self.chars = vec![None; GLYPH_SLOTS];
        self.pending.clear();
        self.next = 0;
        self.remaining = if self.emoji_mode {
            EMOJI_CHARS[1..].iter().map(|s| s.to_string()).collect()
        } else { vec![] };
        self.enqueue(6);
        self.tick_inner(6);
        self.maybe_drop_raster();
    }
    fn has_pending(&self) -> bool { !self.pending.is_empty() }
}

/// 托盘图标 + 其依赖的位图
struct TrayIcon { hicon: *mut c_void, hbm_color: HBITMAP, hbm_mask: HBITMAP }

impl TrayIcon {
    fn destroy(&self) {
        unsafe { DestroyIcon(self.hicon); DeleteObject(self.hbm_color); DeleteObject(self.hbm_mask); }
    }
}

unsafe fn make_tray_icon(sp: &EmojiSprite, paused: bool) -> Option<TrayIcon> {
    if sp.w == 0 || sp.h == 0 { return None; }
    const S: i32 = 32;
    let hdc = CreateCompatibleDC(null_mut());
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
    let scale = ((S - 4) as f32 / sp.w as f32).min((S - 4) as f32 / sp.h as f32);
    let dw = sp.w as f32 * scale; let dh = sp.h as f32 * scale;
    let ox = (S as f32 - dw) * 0.5; let oy = (S as f32 - dh) * 0.5;
    for y in 0..dh as i32 {
        for x in 0..dw as i32 {
            let sx = (x as f32 / scale) as usize;
            let sy = (y as f32 / scale) as usize;
            if sx >= sp.w || sy >= sp.h { continue; }
            let si = (sy * sp.w + sx) * 4;
            let dy = S - 1 - (y + oy as i32);
            let di = ((dy * S + x + ox as i32) * 4) as usize;
            if dy >= 0 && di + 3 < dst.len() {
                dst[di] = sp.data[si]; dst[di + 1] = sp.data[si + 1];
                dst[di + 2] = sp.data[si + 2]; dst[di + 3] = sp.data[si + 3];
            }
        }
    }
    if paused {
        // 暂停态：灰化降亮原图标 + 右下角暂停徽标
        for i in (0..dst.len()).step_by(4) {
            let a = dst[i + 3];
            if a == 0 { continue; }
            let lum = (0.299 * dst[i + 2] as f32 + 0.587 * dst[i + 1] as f32
                       + 0.114 * dst[i] as f32) * 0.55;
            dst[i] = lum as u8; dst[i + 1] = lum as u8; dst[i + 2] = lum as u8;
            dst[i + 3] = (a as f32 * 0.8) as u8;
        }
        let blend = |dst: &mut [u8], x: i32, y: i32, b: u8, g: u8, r: u8, a: u8| {
            if x < 0 || y < 0 || x >= S || y >= S { return; }
            let i = ((y * S + x) * 4) as usize;
            let af = a as f32 / 255.0; let ia = 1.0 - af;
            dst[i] = (b as f32 * af + dst[i] as f32 * ia) as u8;
            dst[i + 1] = (g as f32 * af + dst[i + 1] as f32 * ia) as u8;
            dst[i + 2] = (r as f32 * af + dst[i + 2] as f32 * ia) as u8;
            dst[i + 3] = (a as f32 + dst[i + 3] as f32 * ia) as u8;
        };
        for y in 17..31 {
            for x in 17..31 {
                blend(dst, x, y, 35, 35, 35, 225);
            }
        }
        for y in 20..28 {
            for x in 20..23 { blend(dst, x, y, 240, 240, 240, 255); }
            for x in 25..28 { blend(dst, x, y, 240, 240, 240, 255); }
        }
    }
    bi.bmiHeader.biBitCount = 1;
    let mut mb_bits: *mut c_void = null_mut();
    let hbm_mask = CreateDIBSection(hdc, &bi, DIB_RGB_COLORS, &mut mb_bits, null_mut(), 0);
    DeleteDC(hdc);
    if hbm_mask.is_null() { DeleteObject(hbm_color); return None; }
    let mlen = (((S + 31) / 32) * 4 * S) as usize;
    if !mb_bits.is_null() { std::ptr::write_bytes(mb_bits as *mut u8, 0, mlen); }
    let ii = ICONINFO { fIcon: 1, xHotspot: 0, yHotspot: 0, hbmMask: hbm_mask, hbmColor: hbm_color };
    let hicon = CreateIconIndirect(&ii);
    if hicon.is_null() { DeleteObject(hbm_color); DeleteObject(hbm_mask); return None; }
    Some(TrayIcon { hicon, hbm_color, hbm_mask })
}

unsafe fn set_tray_state(nid: &mut NOTIFYICONDATAW, on: bool, icons: (*mut c_void, *mut c_void)) {
    nid.hIcon = if on { icons.0 } else { icons.1 };
    let tip: Vec<u16> = if on {
        "打字特效 · 已启用\0"
    } else {
        "打字特效 · 已暂停\0"
    }.encode_utf16().collect();
    for (d, s) in nid.szTip.iter_mut().zip(tip.iter()) { *d = *s; }
    Shell_NotifyIconW(NIM_MODIFY, nid);
}

/// 连击里程碑：只切换托盘图标与悬停提示，不发系统通知
unsafe fn show_milestone(nid: &mut NOTIFYICONDATAW, ms_icons: &[Option<TrayIcon>; 3], combo: u32) {
    let idx = if combo >= COMBO_CAP { 2 } else if combo >= LV2 { 1 } else { 0 };
    let Some(ic) = &ms_icons[idx] else { return; };
    nid.hIcon = ic.hicon;
    let emoji = ["✨", "🔥", "🏆"][idx];
    let tip: Vec<u16> = format!("打字特效 · 连击 {} {}\0", combo, emoji).encode_utf16().collect();
    for (d, s) in nid.szTip.iter_mut().zip(tip.iter()) { *d = *s; }
    Shell_NotifyIconW(NIM_MODIFY, nid);
}

// ---------- 特效状态 ----------
struct PileMeta {
    hold: f32,     // 接触后停留帧数，之后开始淡出
    touched: bool, // 是否接触过底部或其他 emoji
}
struct Particle {
    bx: f32, by: f32,          // 发射时锚定的虚拟屏幕坐标
    x: f32, y: f32, px: f32, py: f32,
    vx: f32, vy: f32,
    life: f32, decay: f32, size: f32, angle: f32, spin: f32,
    emoji: usize, trail: [u8; 3],
    pile: Option<PileMeta>,
}
struct Wave { bx: f32, by: f32, r: f32, vr: f32, life: f32, color: [u8; 3] }
struct Spark { bx: f32, by: f32, life: f32, color: [u8; 3], rad: f32, mouse: bool }
struct Mole { bx: f32, by: f32, ch: String, life: f32 }
struct Taunt { bx: f32, by: f32, vx: f32, vy: f32, ch: &'static str,
               angle: f32, spin: f32, life: f32, ci: u8 }

// 手绘涂鸦风「对线符号」：# ! ? * § ※ 等
const CURSE_MARKS: [&str; 8] = ["#", "!", "?", "*", "§", "※", "@", "%"];

fn vk_to_char(vk: u32) -> String {
    match vk {
        0x41..=0x5A | 0x30..=0x39 => char::from(vk as u8).to_string(),
        0x60..=0x69 => char::from((vk - 0x60 + b'0' as u32) as u8).to_string(),
        0x20 => "␣".into(), 0x08 => "⌫".into(), 0x0D => "↵".into(), 0x2E => "✕".into(),
        0xBA => ";".into(), 0xBB => "+".into(), 0xBC => ",".into(), 0xBD => "-".into(),
        0xBE => ".".into(), 0xBF => "/".into(), 0xC0 => "`".into(),
        0xDB => "[".into(), 0xDC => "\\".into(), 0xDD => "]".into(), 0xDE => "'".into(),
        _ => "?".into(),
    }
}

/// 对线符号 6 色：橙黄 / 朱红 / 天蓝 / 浅紫 / 嫩绿 / 粉红
const CURSE_COLORS: [[u8; 3]; 6] = [
    [255, 174, 38], [255, 92, 92], [72, 204, 250],
    [186, 140, 255], [116, 226, 148], [255, 138, 202],
];

/// 打地鼠/对线模式的自定义文字纹理缓存，占用 120..211 独立槽段，不与 emoji 池冲突
const TEXT_SLOT_BASE: u32 = 120;
const TEXT_SLOTS: u32 = 90;
const HAMMER_SLOT: u32 = TEXT_SLOT_BASE + TEXT_SLOTS;
const MOLE_SLOT: u32 = HAMMER_SLOT + 1;
struct TextSprites {
    cn: Option<GlyphRaster>,
    emoji: Option<GlyphRaster>,
    curse: [Option<GlyphRaster>; 6],
    hammer: Option<u32>,
    mole: Option<u32>,
    map: std::collections::HashMap<String, u32>,
    next: u32,
}
/// LZNT1 解压精灵数据（省约 40% 二进制体积，仅首次用到时解压一次）
fn lznt1_decompress(src: &[u8], expected: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(expected);
    let mut i = 0;
    while i + 2 <= src.len() {
        let hdr = u16::from_le_bytes([src[i], src[i + 1]]) as usize;
        i += 2;
        let end = (i + (hdr & 0xFFF) + 1 - 2).min(src.len());
        while i < end {
            let flag = src[i]; i += 1;
            for b in 0..8 {
                if i >= end { break; }
                if flag & (1 << b) != 0 {
                    if i + 2 > end { return out; }
                    let t = u16::from_le_bytes([src[i], src[i + 1]]) as usize;
                    i += 2;
                    let len = ((t >> 12) & 0xF) + 3;
                    let off = (t & 0xFFF) + 1;
                    if off > out.len() { return out; }
                    for _ in 0..len {
                        let v = out[out.len() - off];
                        out.push(v);
                    }
                } else {
                    out.push(src[i]); i += 1;
                }
            }
        }
    }
    out
}

impl TextSprites {
    fn new() -> Self {
        Self { cn: None, emoji: None, curse: [None, None, None, None, None, None],
               hammer: None, mole: None,
               map: std::collections::HashMap::new(), next: 0 }
    }
    unsafe fn upload_ref(&mut self, slot: u32, w: i32, h: i32, bgra: &[u8]) -> u32 {
        fx_comp_upload_begin();
        fx_comp_upload_sprite(slot, w, h, bgra.as_ptr());
        fx_comp_upload_end();
        slot
    }
    unsafe fn hammer_slot(&mut self) -> u32 {
        if self.hammer.is_none() {
            let raw = lznt1_decompress(HAMMER_BGRA, HAMMER_RAW_LEN);
            self.hammer = Some(self.upload_ref(HAMMER_SLOT, HAMMER_W, HAMMER_H, &raw));
        }
        HAMMER_SLOT
    }
    unsafe fn mole_slot(&mut self) -> u32 {
        if self.mole.is_none() {
            let raw = lznt1_decompress(MOLE_BGRA, MOLE_RAW_LEN);
            self.mole = Some(self.upload_ref(MOLE_SLOT, MOLE_W, MOLE_H, &raw));
        }
        MOLE_SLOT
    }
    unsafe fn get(&mut self, text: &str, kind: u8) -> Option<u32> {
        let key = format!("{}:{}", kind, text);
        if let Some(&s) = self.map.get(&key) { return Some(s); }
        let ci = (kind.saturating_sub(2) as usize) % 6;
        let (raster, size, family, color, shadow) = match kind {
            1 => (&mut self.emoji, 96.0, "Segoe UI Emoji", [255, 255, 255], None),
            2..=7 => {
                let c = CURSE_COLORS[ci];
                let sh = [c[0] * 45 / 100, c[1] * 35 / 100, c[2] * 30 / 100];
                (&mut self.curse[ci], 84.0, "Comic Sans MS", c, Some(sh))
            }
            _ => (&mut self.cn, 48.0, "Microsoft YaHei", [255, 250, 225], Some([22, 16, 12])),
        };
        if raster.is_none() { *raster = GlyphRaster::new(size, family); }
        let sp = match shadow {
            Some(sh) => raster.as_ref()?.render_inner(text, color, Some(sh))?,
            None => raster.as_ref()?.render(text, color)?,
        };
        let slot = TEXT_SLOT_BASE + self.next % TEXT_SLOTS;
        self.next += 1;
        fx_comp_upload_begin();
        fx_comp_upload_sprite(slot, sp.w as i32, sp.h as i32, sp.data.as_ptr());
        fx_comp_upload_end();
        self.map.insert(key, slot);
        Some(slot)
    }
}

struct FxState {
    last: Instant,
    last_frame: Instant,
    combo: u32,
    last_ms: u32,   // 已播报过的连击里程碑，避免封顶后每键重复
    wpm_times: VecDeque<Instant>, // 近 3 秒按键时间戳
    cps: f32,                     // 每秒字数（3 秒窗口折算）
    wpm_last: Option<Instant>,
    tier: u8,
    particles: Vec<Particle>,
    waves: Vec<Wave>,
    sparks: Vec<Spark>,
    moles: Vec<Mole>,
    taunts: Vec<Taunt>,
    origin: (f32, f32),  // 平滑跟随当前 caret（虚拟屏幕坐标）
    win: (i32, i32),     // 当前小画布窗口左上角（虚拟屏幕坐标）
    desk: Desktop,
    rng: u64,
    clean: bool,
    dirty: Option<(i32, i32, i32, i32)>, // 上一帧在画布坐标内的绘制范围
}

impl FxState {
    fn new(desk: Desktop) -> Self {
        Self {
            last: Instant::now() - Duration::from_secs(10),
            last_frame: Instant::now(),
            combo: 0, last_ms: 0, tier: 0,
            wpm_times: VecDeque::new(), cps: 0.0, wpm_last: None,
            particles: Vec::new(), waves: Vec::new(), sparks: Vec::new(),
            moles: Vec::new(), taunts: Vec::new(),
            origin: (-100000.0, -100000.0), win: (desk.x, desk.y), desk,
            rng: 0x9E37_79B9_7F4A_7C15,
            clean: true, dirty: None,
        }
    }
    fn drop_particle(&mut self, idx: usize) { self.particles.remove(idx); }
    fn clear_pile(&mut self) {
        for i in (0..self.particles.len()).rev() {
            if self.particles[i].pile.is_some() { self.particles.remove(i); }
        }
    }
    fn rand(&mut self) -> u64 {
        let mut x = self.rng;
        x ^= x << 13; x ^= x >> 7; x ^= x << 17;
        self.rng = x; x
    }
    fn f01(&mut self) -> f32 { (self.rand() & 0xFFFF) as f32 / 65535.0 }

    fn target_origin(&self) -> (f32, f32) {
        let p = caret_screen_pos(&self.desk);
        (p.x as f32, p.y as f32)
    }

    /// 鼠标点击反馈：1=四射（光丝向四周飞溅），2=光圈（PowerToys 式柔光盘 + 涟漪）
    fn on_mouse(&mut self, x: f32, y: f32, right: bool) {
        self.clean = false;
        let col = mouse_palette(right);
        if MOUSE_FX.load(Ordering::Relaxed) == 1 {
            let n = 16;
            for k in 0..n {
                let a = k as f32 * std::f32::consts::TAU / n as f32
                      + (self.f01() - 0.5) * 0.30;
                let d = 8.0 + self.f01() * 14.0;
                let decay = 0.018 + self.f01() * 0.010;
                let size = 2.4 + self.f01() * 2.4;
                self.particles.push(Particle {
                    bx: x, by: y, x: 0.0, y: 0.0, px: 0.0, py: 0.0,
                    vx: a.cos() * d, vy: a.sin() * d,
                    life: 1.0, decay, size, angle: 0.0, spin: 0.0,
                    emoji: usize::MAX, trail: col, pile: None,
                });
            }
            while self.particles.len() > cap_total() { self.drop_particle(0); }
            self.sparks.push(Spark { bx: x, by: y, life: 0.65,
                color: [255, 255, 255], rad: 10.0, mouse: false });
            self.waves.push(Wave { bx: x, by: y, r: 5.0,
                vr: 2.6, life: 0.75, color: col });
        } else {
            self.sparks.push(Spark { bx: x, by: y, life: 0.9, color: col,
                rad: if right { 62.0 } else { 52.0 }, mouse: true });
        }
        if self.sparks.len() > 6 { self.sparks.remove(0); }
        if self.waves.len() > 6 { self.waves.remove(0); }
    }

    fn on_key(&mut self, ev: &KeyEvt, cache: &mut GlyphCache) {
        self.clean = false;
        let (tx, ty) = self.target_origin();
        // 首次或跨屏大跳跃时直接就位，否则平滑跟随
        if self.origin.0 < -500.0 || (tx - self.origin.0).abs() > 240.0
            || (ty - self.origin.1).abs() > 240.0 {
            self.origin = (tx, ty);
        } else {
            self.origin = (self.origin.0 * 0.35 + tx * 0.65, self.origin.1 * 0.35 + ty * 0.65);
        }
        let (ox, oy) = self.origin;

        let now = Instant::now();
        self.combo = if now.duration_since(self.last).as_millis() < COMBO_WINDOW_MS {
            (self.combo + 1).min(COMBO_CAP)
        } else { 1 };
        if self.combo == 1 { self.last_ms = 0; }
        self.last = now;
        // 键速：3 秒滑动窗口折算每秒字数（显示「字/秒」）
        self.wpm_times.push_back(now);
        let cutoff = now - Duration::from_secs(3);
        while self.wpm_times.front().map_or(false, |t| *t < cutoff) { self.wpm_times.pop_front(); }
        self.cps = (self.wpm_times.len() as f32 / 3.0).min(99.9);
        self.wpm_last = Some(now);
        self.tier = if self.combo >= LV2 { 2 } else if self.combo >= LV1 { 1 } else { 0 };

        let del = ev.vk == VK_BACK || ev.vk == VK_DELETE;
        let enter = ev.vk == VK_RETURN;
        let accent = fx_palette(del, enter, false);

        // 光标处清亮光核：每次按键在真实位置炸开
        self.sparks.push(Spark { bx: tx, by: ty, life: 1.0, color: accent,
            rad: 24.0 + (self.combo.min(30) as f32) * 0.50, mouse: false });
        if self.sparks.len() > 6 { self.sparks.remove(0); }

        if self.tier > 0 {
            let wc = fx_palette(del, enter, true);
            self.waves.push(Wave { bx: tx, by: ty, r: 5.0,
                vr: 3.2 + self.combo as f32 * 0.08, life: 1.0, color: wc });
            if self.waves.len() > 6 { self.waves.remove(0); }
        }

        let mode = MODE.load(Ordering::Relaxed);
        if mode == 1 {
            // 打地鼠：一字一只地鼠，脑袋就是刚打的字，锤子敲下
            let ch = vk_to_char(ev.vk);
            let jx = (self.f01() - 0.5) * 72.0;
            let jy = (self.f01() - 0.5) * 36.0 + 28.0;
            self.moles.push(Mole { bx: tx + jx, by: ty + jy, ch, life: 1.0 });
            if self.moles.len() > 7 { self.moles.remove(0); }
            return;
        } else if mode == 2 {
            // 对线：手绘涂鸦符号（# ! ? * § ※）沿圆周均匀向四周炸散，不聚团、不弹文字/emoji
            let n = if self.combo >= 16 { 3 } else { 2 };
            let base_a = self.f01() * std::f32::consts::TAU;
            for k in 0..n {
                let ch = CURSE_MARKS[(self.rand() as usize) % CURSE_MARKS.len()];
                let a = base_a + k as f32 * std::f32::consts::TAU / n as f32
                      + (self.f01() - 0.5) * 0.5;
                let r0 = 42.0 + self.f01() * 28.0;
                let spd = 4.6 + self.f01() * 3.0;
                let angle = a * 180.0 / std::f32::consts::PI;
                let spin = (self.f01() - 0.5) * 1.4;
                let ci = ((self.rand() as usize + k * 2) % CURSE_COLORS.len()) as u8;
                self.taunts.push(Taunt {
                    bx: tx + a.cos() * r0, by: ty + a.sin() * r0, ch,
                    vx: a.cos() * spd, vy: a.sin() * spd - 0.25,
                    angle, spin, life: 1.0, ci,
                });
            }
            if self.taunts.len() > 20 {
                let over = self.taunts.len() - 20;
                self.taunts.drain(0..over);
            }
            return;
        }

        // 光环模式：3~6 个原生彩色 emoji（可落底堆叠）+ 清亮光丝火花
        let cols = trail_palette(del);
        let pile_on = PILE.load(Ordering::Relaxed);
        let n_emoji = (3 + self.combo / 12).min(6) as usize;
        let n_spark = (4 + self.combo / 8).min(10) as usize;
        if !cache.emoji_mode { cache.enqueue(n_emoji); }
        let picks = cache.picks(n_emoji);
        for k in 0..(n_emoji + n_spark) {
            let is_emoji = k < n_emoji;
            let a = self.f01() * std::f32::consts::TAU;
            let ei = picks.get(k).copied().unwrap_or(usize::MAX);
            let size = if is_emoji { (30.0 + self.f01() * 12.0) * size_scale() }
                       else { 2.4 + self.f01() * 2.6 };
            let angle = (self.f01() - 0.5) * 0.5;
            let spin = (self.f01() - 0.5) * 0.035;
            let cidx = (self.rand() as usize) % 6;
            let trail = cols[cidx];
            let vx; let vy; let decay;
            let pile = if is_emoji && pile_on {
                // 先向四周四散，再只受重力下落；落点由实际落下的 x 决定，不预设目标
                let d = 14.0 + self.f01() * 26.0;
                vx = a.cos() * d;
                vy = a.sin() * d - 18.0;
                decay = 0.0045 + self.f01() * 0.003;
                Some(PileMeta { hold: 55.0 + self.f01() * 45.0, touched: false })
            } else if is_emoji {
                // 非堆叠：向四周匀速散去，不受重力，出屏即消失
                let d = 13.0 + self.f01() * 12.0;
                vx = a.cos() * d;
                vy = a.sin() * d;
                decay = 0.005 + self.f01() * 0.003;
                None
            } else {
                let d = 10.0 + self.f01() * 34.0;
                vx = a.cos() * d;
                vy = a.sin() * d;
                decay = 0.022 + self.f01() * 0.014;
                None
            };
            self.particles.push(Particle {
                bx: ox, by: oy, x: 0.0, y: 0.0, px: 0.0, py: 0.0,
                vx, vy, life: 1.0, decay, size, angle, spin,
                emoji: if is_emoji { ei } else { usize::MAX }, trail, pile,
            });
        }
        let cap = cap_total();
        while self.particles.len() > cap { self.drop_particle(0); }
        if pile_on {
            // 堆叠 emoji 单独设上限（泡泡堆积不致无限增高）
            let pile_cap = cap * 7 / 10;
            let mut n = 0;
            for i in (0..self.particles.len()).rev() {
                if self.particles[i].pile.is_some() {
                    n += 1;
                    if n > pile_cap { self.particles.remove(i); }
                }
            }
        }
    }
}

/// 键速标徽固定位置：主屏左下、贴任务栏上沿（ABE_TOP=1, ABE_BOTTOM=3）
unsafe fn badge_anchor(bw: f32, bh: f32) -> (f32, f32) {
    let mut mi: MONITORINFO = zeroed();
    mi.cbSize = size_of::<MONITORINFO>() as u32;
    let (mx, my, mw, mh) = if !MonitorFromWindow(null_mut(), 1).is_null()
        && GetMonitorInfoW(MonitorFromWindow(null_mut(), 1), &mut mi) != 0 {
        (mi.rcMonitor.left as f32, mi.rcMonitor.top as f32,
         (mi.rcMonitor.right - mi.rcMonitor.left) as f32,
         (mi.rcMonitor.bottom - mi.rcMonitor.top) as f32)
    } else {
        (0.0, 0.0, GetSystemMetrics(0) as f32, GetSystemMetrics(1) as f32)
    };
    let x = (mx + 140.0 + bw * 0.5).min(mx + mw - bw * 0.5 - 12.0);
    let mut abd: APPBARDATA = zeroed();
    abd.cbSize = size_of::<APPBARDATA>() as u32;
    let y = if SHAppBarMessage(5, &mut abd) != 0 {
        match abd.uEdge {
            3 => abd.rc.top as f32 - bh * 0.5 - 16.0,
            1 => abd.rc.bottom as f32 + bh * 0.5 + 16.0,
            _ => my + mh - bh * 0.5 - 74.0,
        }
    } else { my + mh - bh * 0.5 - 74.0 };
    (x, y)
}

/// 置顶到任务栏之前（特效层与标徽一致）
unsafe fn raise_topmost(hwnd: HWND) {
    SetWindowPos(hwnd, -1, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
}

/// 锁定时标徽窗口完全穿透；未锁定时接收鼠标，按住左/右键即可拖动
unsafe fn set_badge_hit(hwnd: HWND, pass_through: bool) {
    let ex = GetWindowLongW(hwnd, -20) as u32;
    let next = if pass_through { ex | WS_EX_TRANSPARENT } else { ex & !WS_EX_TRANSPARENT };
    if next != ex {
        SetWindowLongW(hwnd, -20, next as i32);
        SetWindowPos(hwnd, -1, 0, 0, 0, 0,
            SWP_NOSIZE | SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED);
        if pass_through { SetCursor(LoadCursorW(null_mut(), IDC_ARROW as *const u16)); }
        raise_topmost(hwnd);
    }
}

unsafe extern "system" fn badge_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if !BADGE_LOCK.load(Ordering::Relaxed) {
        match msg {
            WM_SETCURSOR => {
                SetCursor(LoadCursorW(null_mut(), IDC_SIZEALL as *const u16));
                return 1;
            }
            WM_MOUSEWHEEL => {
                let delta = ((wp >> 16) as i16) as i32;
                if delta != 0 {
                    let cur = BADGE_SIZE.load(Ordering::Relaxed);
                    let step = (cur / 12).clamp(2, 18);
                    let next = (cur + if delta > 0 { step } else { -step }).clamp(10, 220);
                    BADGE_SIZE.store(next, Ordering::Relaxed);
                    save_settings();
                }
                return 0;
            }
            WM_LBUTTONDOWN | WM_RBUTTONDOWN => {
                let mut p = POINT { x: 0, y: 0 };
                let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
                GetCursorPos(&mut p);
                GetWindowRect(hwnd, &mut r);
                *BADGE_DRAG.lock().unwrap() = Some((p.x, p.y, r.left, r.top));
                SetCapture(hwnd);
                return 0;
            }
            WM_MOUSEMOVE => {
                if let Some((mx, my, wx, wy)) = *BADGE_DRAG.lock().unwrap() {
                    let mut p = POINT { x: 0, y: 0 };
                    let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
                    GetCursorPos(&mut p);
                    GetWindowRect(hwnd, &mut r);
                    let vx = GetSystemMetrics(SM_XVIRTUALSCREEN);
                    let vy = GetSystemMetrics(SM_YVIRTUALSCREEN);
                    let vw = GetSystemMetrics(SM_CXVIRTUALSCREEN);
                    let vh = GetSystemMetrics(SM_CYVIRTUALSCREEN);
                    let nx = (wx + p.x - mx).clamp(vx, vx + vw - (r.right - r.left));
                    let ny = (wy + p.y - my).clamp(vy, vy + vh - (r.bottom - r.top));
                    BADGE_X.store(nx, Ordering::Relaxed);
                    BADGE_Y.store(ny, Ordering::Relaxed);
                    SetWindowPos(hwnd, 0, nx, ny, 0, 0,
                        SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
                }
                return 0;
            }
            WM_LBUTTONUP | WM_RBUTTONUP => {
                *BADGE_DRAG.lock().unwrap() = None;
                ReleaseCapture();
                save_settings();
                return 0;
            }
            _ => {}
        }
    }
    DefWindowProcW(hwnd, msg, wp, lp)
}

/// 键速标徽：独立透明分层窗口，常驻、未锁定时按住拖动；无底衬，纯数字 + 描边。
const BADGE_CW: usize = 720;
const BADGE_CH: usize = 180;
const BADGE_PAD: usize = 4;
const BADGE_STROKE: i32 = 1;
struct BadgeWindow {
    hwnd: HWND, dc: HDC, bmp: HBITMAP, bits: *mut c_void,
    raster: Option<GlyphRaster>, text: String, fg: [u8; 3], stroke: [u8; 3],
    size_px: i32, size: (i32, i32),
    visible: bool, last_pt: Option<POINT>,
}

impl BadgeWindow {
    fn new(hinst: HINSTANCE) -> Option<Self> {
        unsafe {
            let cls: Vec<u16> = "TypingFxBadge\0".encode_utf16().collect();
            let mut wc: WNDCLASSW = zeroed();
            wc.lpfnWndProc = Some(badge_proc);
            wc.hInstance = hinst;
            wc.lpszClassName = cls.as_ptr();
            RegisterClassW(&wc);
            let hwnd = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                cls.as_ptr(), null(), WS_POPUP, 0, 0, 1, 1,
                null_mut(), null_mut(), hinst, null_mut());
            if hwnd.is_null() { return None; }
            let sdc = GetDC(null_mut());
            let dc = CreateCompatibleDC(sdc);
            let mut bi: BITMAPINFO = zeroed();
            bi.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
            bi.bmiHeader.biWidth = BADGE_CW as i32;
            bi.bmiHeader.biHeight = -(BADGE_CH as i32);
            bi.bmiHeader.biPlanes = 1;
            bi.bmiHeader.biBitCount = 32;
            bi.bmiHeader.biCompression = BI_RGB;
            let mut bits: *mut c_void = null_mut();
            let bmp = CreateDIBSection(dc, &bi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
            ReleaseDC(null_mut(), sdc);
            if bmp.is_null() || bits.is_null() {
                DeleteObject(bmp); DeleteDC(dc); DestroyWindow(hwnd);
                return None;
            }
            SelectObject(dc, bmp);
            SetWindowPos(hwnd, -1, 0, 0, 0, 0, 0x0001 | 0x0002 | 0x0010); // HWND_TOPMOST
            ShowWindow(hwnd, SW_HIDE);
            set_badge_hit(hwnd, BADGE_LOCK.load(Ordering::Relaxed));
            BADGE_HW.store(hwnd as usize, Ordering::Relaxed);
            Some(Self { hwnd, dc, bmp, bits, raster: None,
                text: String::new(), fg: [0; 3], stroke: [0; 3], size_px: 0,
                size: (0, 0), visible: false, last_pt: None })
        }
    }
    unsafe fn hide(&mut self) {
        if self.visible {
            ShowWindow(self.hwnd, SW_HIDE);
            self.visible = false;
            self.last_pt = None;
        }
    }
    unsafe fn raise(&self) {
        if self.visible { raise_topmost(self.hwnd); }
    }
    unsafe fn update(&mut self, text: &str, fg: [u8; 3], stroke: [u8; 3]) {
        let px = BADGE_SIZE.load(Ordering::Relaxed);
        if self.size_px != px {
            self.raster = GlyphRaster::new_ex(px as f32, "Consolas",
                (px as usize * 3 + 40).max(300), (px as usize + 80).max(180));
            self.size_px = px;
            self.text.clear();
        }
        let redrawn = self.text != text || self.fg != fg || self.stroke != stroke;
        if redrawn {
            let Some(r) = self.raster.as_ref() else { return; };
            let Some(sp) = r.render(text, fg) else { return; };
            let w = sp.w + BADGE_PAD * 2;
            let h = sp.h + BADGE_PAD * 2;
            if w > BADGE_CW || h > BADGE_CH { return; }
            let canvas = std::slice::from_raw_parts_mut(self.bits as *mut u8, BADGE_CW * BADGE_CH * 4);
            canvas.fill(0);
            // 无底板：文字像素膨胀出描边，再叠加正文；空白像素保留 alpha=1 以便命中鼠标
            let sc = stroke;
            for y in 0..h {
                for x in 0..w {
                    let tx = x as i32 - BADGE_PAD as i32;
                    let ty = y as i32 - BADGE_PAD as i32;
                    let mut sa = 0u32;
                    for dy in -BADGE_STROKE..=BADGE_STROKE {
                        let sy = ty + dy;
                        if sy < 0 || sy >= sp.h as i32 { continue; }
                        for dx in -BADGE_STROKE..=BADGE_STROKE {
                            if dx.abs() + dy.abs() != BADGE_STROKE { continue; }
                            let sx = tx + dx;
                            if sx < 0 || sx >= sp.w as i32 { continue; }
                            let a = sp.data[(sy as usize * sp.w + sx as usize) * 4 + 3] as u32;
                            if a > sa { sa = a; }
                        }
                    }
                    let o = (y * BADGE_CW + x) * 4;
                    let a = (sa * 3 / 5).max(1);
                    canvas[o] = ((sc[2] as u32 * a) / 255) as u8;
                    canvas[o + 1] = ((sc[1] as u32 * a) / 255) as u8;
                    canvas[o + 2] = ((sc[0] as u32 * a) / 255) as u8;
                    canvas[o + 3] = a as u8;
                    if tx >= 0 && ty >= 0 && (tx as usize) < sp.w && (ty as usize) < sp.h {
                        let s = (ty as usize * sp.w + tx as usize) * 4;
                        let ta = sp.data[s + 3] as u32;
                        if ta > 0 {
                            let inv = 255 - ta;
                            for c in 0..3 {
                                canvas[o + c] = sp.data[s + c].saturating_add(
                                    ((canvas[o + c] as u32 * inv) / 255) as u8);
                            }
                            canvas[o + 3] = (ta + (canvas[o + 3] as u32 * inv) / 255).min(255) as u8;
                        }
                    }
                }
            }
            self.text = text.to_string(); self.fg = fg; self.stroke = stroke;
            self.size = (w as i32, h as i32);
        }
        let (w, h) = self.size;
        if w == 0 { return; }
        let bx = BADGE_X.load(Ordering::Relaxed);
        let by = BADGE_Y.load(Ordering::Relaxed);
        let pt = if bx != i32::MIN && by != i32::MIN {
            POINT { x: bx, y: by }
        } else {
            let (cx, cy) = badge_anchor(w as f32, h as f32);
            POINT { x: (cx - w as f32 * 0.5) as i32, y: (cy - h as f32 * 0.5) as i32 }
        };
        if !redrawn && self.visible && self.last_pt.map_or(false, |p| p.x == pt.x && p.y == pt.y) {
            return;
        }
        let sz = SIZE { cx: w, cy: h };
        let src = POINT { x: 0, y: 0 };
        let blend = BLENDFUNCTION { blend_op: 0, blend_flags: 0,
            source_constant_alpha: 255, alpha_format: 1 };
        if !self.visible { ShowWindow(self.hwnd, SW_SHOWNOACTIVATE); self.visible = true; }
        let sdc = GetDC(null_mut());
        UpdateLayeredWindow(self.hwnd, sdc, &pt, &sz, self.dc, &src, 0, &blend, ULW_ALPHA);
        ReleaseDC(null_mut(), sdc);
        raise_topmost(self.hwnd);
        self.last_pt = Some(pt);
    }
    unsafe fn shutdown(&mut self) {
        self.hide();
        BADGE_HW.store(0, Ordering::Relaxed);
        DeleteObject(self.bmp); DeleteDC(self.dc);
        DestroyWindow(self.hwnd);
        self.bmp = null_mut(); self.dc = null_mut(); self.hwnd = null_mut();
    }
}

/// 键速标徽常驻（开关关闭时隐藏）
unsafe fn sync_badge(state: &FxState, badge: &mut BadgeWindow) {
    if WPM_ON.load(Ordering::Relaxed) {
        let fg = [153, 204, 153]; // #99cc99
        let stroke = if is_dark() { [255, 255, 255] } else { [12, 14, 16] };
        badge.update(&format!("{:>4.1}", state.cps), fg, stroke);
    } else {
        badge.hide();
    }
}

fn render_frame(state: &mut FxState, badge: &mut BadgeWindow, sprites: &mut TextSprites) {
    let now = Instant::now();
    let dt = (now.duration_since(state.last_frame).as_millis() as f32 / 16.0).clamp(0.5, 2.5);
    state.last_frame = now;
    if now.duration_since(state.last).as_millis() > COMBO_WINDOW_MS as u128 {
        state.combo = 0; state.tier = 0;
    }
    // 停手 6 秒后键速归 0
    if state.cps != 0.0 && state.wpm_last.map_or(false, |t| now.duration_since(t).as_millis() >= 6000) {
        state.wpm_times.clear();
        state.cps = 0.0;
    }
    let idle = state.particles.is_empty() && state.waves.is_empty()
        && state.sparks.is_empty() && state.moles.is_empty() && state.taunts.is_empty()
        && state.tier == 0;

    if idle {
        unsafe { sync_badge(state, badge); }
        if !state.clean {
            unsafe { fx_comp_clear(); }
            state.clean = true;
            state.dirty = None;
        }
        return;
    }

    // 编辑模式同样持续推进粒子动画，避免停帧导致 emoji 冻结在屏幕上
    state.clean = false;

    for m in &mut state.moles { m.life -= 0.042 * dt; }
    state.moles.retain(|m| m.life > 0.0);
    for t in &mut state.taunts {
        t.life -= 0.014 * dt;
        t.bx += t.vx * dt;
        t.by += t.vy * dt;
        t.vx *= 0.990_f32.powf(dt);
        t.vy *= 0.990_f32.powf(dt);
    }
    state.taunts.retain(|t| t.life > 0.0);

    // 先推进状态，再按本帧实际位置计算包围盒
    let mut si = 0;
    while si < state.sparks.len() {
        state.sparks[si].life -= 0.075 * dt;
        if state.sparks[si].life <= 0.0 { state.sparks.remove(si); } else { si += 1; }
    }
    let mut wi = 0;
    while wi < state.waves.len() {
        let v = &mut state.waves[wi];
        v.r += v.vr * dt; v.vr *= 0.97_f32.powf(dt); v.life -= 0.035 * dt;
        if v.life <= 0.0 { state.waves.remove(wi); } else { wi += 1; }
    }
    // 堆叠 emoji：Windows 泡泡屏保式圆形碰撞 + 重力 + 落地摩擦
    let desk = state.desk;
    let floor_y = (desk.y + desk.h) as f32;
    let minx = desk.x as f32;
    let maxx = (desk.x + desk.w) as f32;
    let mut i = 0;
    while i < state.particles.len() {
        let p = &mut state.particles[i];
        p.px = p.x; p.py = p.y;
        if let Some(meta) = &mut p.pile {
            let r = p.size * 0.46;
            p.vy += 0.32 * dt;
            p.vx *= 0.985_f32.powf(dt);
            p.vy *= 0.997_f32.powf(dt);
            p.x += p.vx * dt; p.y += p.vy * dt;
            p.angle += p.spin * dt;
            let wx = p.bx + p.x; let wy = p.by + p.y;
            if wx < minx + r { p.x = minx + r - p.bx; p.vx = p.vx.abs() * 0.5; meta.touched = true; }
            else if wx > maxx - r { p.x = maxx - r - p.bx; p.vx = -p.vx.abs() * 0.5; meta.touched = true; }
            if wy > floor_y - r {
                p.y = floor_y - r - p.by;
                p.vy = -p.vy.abs() * 0.20;
                p.vx *= 0.94_f32.powf(dt);
                p.spin *= 0.90_f32.powf(dt);
                meta.touched = true;
            }
            if meta.touched {
                if meta.hold > 0.0 { meta.hold -= dt; }
                else { p.life -= p.decay * dt; }
            }
        } else {
            // 非堆叠：向四周散开，无重力；出屏即移除
            p.x += p.vx * dt; p.y += p.vy * dt;
            p.vx *= 0.996_f32.powf(dt); p.vy *= 0.996_f32.powf(dt);
            p.angle += p.spin * dt;
            p.life -= p.decay * dt;
        }
        if p.life <= 0.0 { state.drop_particle(i); continue; }
        if p.pile.is_none() {
            let sx = p.bx + p.x; let sy = p.by + p.y;
            let pad = p.size.max(20.0) * 0.8 + 8.0;
            if sx < minx - pad || sx > maxx + pad
                || sy < desk.y as f32 - pad || sy > floor_y + pad {
                state.drop_particle(i); continue;
            }
        }
        i += 1;
    }

    // 泡泡式两两碰撞：按 x 排序做扫描线，只测邻近粒子；位置分离 + 弹性冲量
    let mut order: Vec<usize> = state.particles.iter().enumerate()
        .filter_map(|(i, p)| p.pile.as_ref().map(|_| i))
        .collect();
    order.sort_by(|&a, &b| {
        let pa = &state.particles[a]; let pb = &state.particles[b];
        (pa.bx + pa.x).partial_cmp(&(pb.bx + pb.x)).unwrap_or(std::cmp::Ordering::Equal)
    });
    let m = order.len();
    for ai in 0..m {
        let ia = order[ai];
        let ax = state.particles[ia].bx + state.particles[ia].x;
        let asz = state.particles[ia].size;
        for bi in (ai + 1)..m {
            let ib = order[bi];
            let bx = state.particles[ib].bx + state.particles[ib].x;
            if bx - ax > (asz + state.particles[ib].size) * 0.46 { break; }
            let (pa, pb) = if ia < ib {
                let (h, t) = state.particles.split_at_mut(ib);
                (&mut h[ia], &mut t[0])
            } else {
                let (h, t) = state.particles.split_at_mut(ia);
                (&mut t[0], &mut h[ib])
            };
            let dx = (pb.bx + pb.x) - (pa.bx + pa.x);
            let dy = (pb.by + pb.y) - (pa.by + pa.y);
            let min_d = (pa.size + pb.size) * 0.46;
            let d2 = dx * dx + dy * dy;
            if d2 >= min_d * min_d || d2 < 0.0001 { continue; }
            let d = d2.sqrt();
            let nx = dx / d; let ny = dy / d;
            let ov = min_d - d;
            pa.x -= nx * ov * 0.5; pa.y -= ny * ov * 0.5;
            pb.x += nx * ov * 0.5; pb.y += ny * ov * 0.5;
            let vn = (pb.vx - pa.vx) * nx + (pb.vy - pa.vy) * ny;
            if vn < 0.0 {
                let imp = -1.22 * vn * 0.5;
                pa.vx -= imp * nx; pa.vy -= imp * ny;
                pb.vx += imp * nx; pb.vy += imp * ny;
            }
            pa.pile.as_mut().unwrap().touched = true;
            pb.pile.as_mut().unwrap().touched = true;
            let fa = floor_y - pa.size * 0.46 - pa.by;
            if pa.y > fa { pa.y = fa; if pa.vy > 0.0 { pa.vy = 0.0; } }
            let fb = floor_y - pb.size * 0.46 - pb.by;
            if pb.y > fb { pb.y = fb; if pb.vy > 0.0 { pb.vy = 0.0; } }
        }
    }

    // 连击时轻微抖动
    let amp: i32 = match state.tier {
        2 => (1 + ((state.combo - LV2).min(24) as f32 * 0.16) as i32).min(5),
        1 => 1,
        _ => 0,
    };
    let t = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs_f32();
    let sx = if amp > 0 { ((t * 47.0).sin() * amp as f32) as i32 } else { 0 };
    let sy = if amp > 0 { ((t * 61.0).cos() * amp as f32 * 0.7) as i32 } else { 0 };
    let (ox, oy) = (sx as f32, sy as f32);
    state.win = (state.desk.x + sx, state.desk.y + sy);

    let mut items: Vec<FxItem> = Vec::with_capacity(512);
    let mut push = |kind: u32, x: f32, y: f32, x2: f32, y2: f32,
                    r: f32, w: f32, angle: f32, alpha: f32, color: [u8; 3], sprite: u32| {
        let rgb = color[0] as u32 | ((color[1] as u32) << 8) | ((color[2] as u32) << 16);
        items.push(FxItem {
            kind, x: x + ox, y: y + oy, x2: x2 + ox, y2: y2 + oy,
            r, w, angle, alpha, color: rgb, sprite,
        });
    };

    // 光核（打字）与 PowerToys 式光圈涟漪（鼠标点击）
    for s in &state.sparks {
        let (x, y, a) = (s.bx, s.by, s.life);
        if s.mouse {
            push(0, x, y, 0., 0., s.rad * (0.55 + a * 0.45), 0., 0., a * 0.42, s.color, 0);
            push(1, x, y, 0., 0., (1.0 - a) * s.rad * 1.35 + 8.0, 3.0, 0., a * 0.80, s.color, 0);
        } else {
            let rad = (s.rad * a).max(1.0);
            push(0, x, y, 0., 0., rad, 0., 0., a * 0.36, s.color, 0);
            push(0, x, y, 0., 0., 5.0 * a + 2.0, 0., 0., a * 0.90, [255, 255, 255], 0);
            push(1, x, y, 0., 0., (1.0 - a) * s.rad * 1.55 + 5.0, 2.2, 0., a * 0.85, [255, 255, 255], 0);
        }
    }

    // 细锐冲击波
    for v in &state.waves {
        push(1, v.bx, v.by, 0., 0., v.r, 2.4 + v.life * 1.6, 0., v.life * 0.9, v.color, 0);
    }

    // 粒子：锚定在发射位置，沿打字轨迹逐簇炸开
    for p in &state.particles {
        let x = p.bx + p.x; let y = p.by + p.y;
        let alpha = if p.life > 0.45 { 1.0 } else { (p.life / 0.45).min(1.0) };
        if p.emoji == usize::MAX {
            push(2, x, y, x - p.vx * 0.83, y - p.vy * 0.83,
                 0., 1.6, 0., alpha * 0.75, p.trail, 0);
        } else if p.emoji < GLYPH_SLOTS {
            push(3, x, y, 0., 0., p.size, 0.,
                 p.angle * 180.0 / std::f32::consts::PI, alpha, [255, 255, 255], p.emoji as u32);
        }
    }

    // 打地鼠：洞 + 仓鼠弹起 / 充气锤高举抡下（带挤压回弹）/ 缩回，上方浮出刚打的字
    let (hammer, mole_img) = if state.moles.is_empty() { (0, 0) }
        else { (unsafe { sprites.hammer_slot() }, unsafe { sprites.mole_slot() }) };
    for m in &state.moles {
        let p = 1.0 - m.life;
        let (rise, hy, hang, squash) = if p < 0.22 {
            let k = p / 0.22;
            (k, -152.0 - k * 8.0, -46.0 - k * 10.0, 1.0)
        } else if p < 0.38 {
            let k = (p - 0.22) / 0.16;
            let e = k * k;
            (1.0, -160.0 + e * 72.0, -56.0 + e * 70.0, 1.0 - k * 0.20)
        } else if p < 0.62 {
            let k = (p - 0.38) / 0.24;
            (1.0 - k * 0.15, -88.0 - k * 14.0 + (k * 10.0).sin() * 3.0,
             14.0 - k * 10.0, 0.80 + k * 0.20)
        } else {
            let k = ((p - 0.62) / 0.38).min(1.0);
            (1.0 - k, -102.0 - k * 64.0, 4.0 - k * 50.0, 1.0)
        };
        push(0, m.bx, m.by + 20.0, 0., 0., 30.0, 0., 0., 0.72 * m.life, [26, 20, 16], 0);
        push(3, m.bx, m.by + 12.0 - rise * 38.0, 0., 0., 100.0 * squash, 0., 0.,
             m.life.min(1.0), [255, 255, 255], mole_img);
        if p >= 0.24 {
            if let Some(slot) = unsafe { sprites.get(&m.ch, 0) } {
                push(3, m.bx - 62.0, m.by - 62.0 - (1.0 - rise) * 10.0, 0., 0.,
                     34.0 * squash, 0., 0., m.life.min(1.0), [255, 255, 255], slot);
            }
        }
        push(3, m.bx + 16.0, m.by + hy, 0., 0., 120.0, 0., hang,
             m.life.min(1.0), [255, 255, 255], hammer);
    }

    // 对线模式：手绘涂鸦符号（# ! ? * §）多彩向四周旋转炸散（无文字）
    for t in &state.taunts {
        if let Some(slot) = unsafe { sprites.get(t.ch, 2 + t.ci) } {
            let sz = 52.0 + (1.0 - t.life) * 8.0;
            push(3, t.bx, t.by, 0., 0., sz, 0.,
                 t.angle + t.spin * (1.0 - t.life),
                 (t.life * 2.0).min(1.0), [255, 255, 255], slot);
        }
    }

    unsafe { sync_badge(state, badge); }
    unsafe { fx_comp_frame(items.as_ptr(), items.len() as i32); }
    // 任务栏点击会抢占顶层，渲染后重新置顶，保证任务栏区域的点击光圈可见
    let main = HW.load(Ordering::Relaxed) as HWND;
    if !main.is_null() { unsafe { raise_topmost(main); } }
}

unsafe fn process_message(
    msg: &MSG, state: &mut FxState, cache: &mut GlyphCache,
    audio_tx: &mpsc::Sender<u32>, nid: &mut NOTIFYICONDATAW,
    icons: (*mut c_void, *mut c_void), ms_icons: &[Option<TrayIcon>; 3],
    tray_flash: &mut Option<Instant>, badge: &mut BadgeWindow,
) -> bool {
    match msg.message {
        WM_QUIT => return false,
        WM_APP_KEY => {
            if ACTIVE.load(Ordering::Relaxed) {
                state.on_key(&KeyEvt { vk: msg.wParam as u32 }, cache);
                // 高 12 位带连击数，音频线程据此叠五声音阶泛音；打地鼠模式改播充气锤「叽」声
                if sound_on() {
                    let ev = if MODE.load(Ordering::Relaxed) == 1 {
                        AUDIO_SQUEAK
                    } else {
                        ((state.combo & 0xFFF) << 20) | (msg.wParam as u32 & 0xFFFFF)
                    };
                    let _ = audio_tx.send(ev);
                }
                let c = state.combo;
                if c > state.last_ms && (c == LV1 || c == LV2 || c == COMBO_CAP) {
                    state.last_ms = c;
                    if MILESTONE.load(Ordering::Relaxed) {
                        show_milestone(nid, ms_icons, c);
                        *tray_flash = Some(Instant::now());
                    }
                    if sound_on() && PIP_A.load(Ordering::Relaxed)
                        && (c == PIPA_LV1 || c == COMBO_CAP) {
                        let _ = audio_tx.send(AUDIO_CHORD);
                    }
                }
            }
        }
        WM_APP_MOUSE => {
            if ACTIVE.load(Ordering::Relaxed) && MOUSE_FX.load(Ordering::Relaxed) != 0 {
                let x = (msg.wParam & 0xFFFF) as f32;
                let y = msg.lParam as f32;
                let right = ((msg.wParam >> 16) & 1) != 0;
                state.on_mouse(x, y, right);
            }
        }
        WM_APP_WPM => {
            if !WPM_ON.load(Ordering::Relaxed) {
                unsafe { badge.hide(); }
            }
        }
        WM_TIMER => {
            unsafe { raise_topmost(msg.hwnd); badge.raise(); }
            return true;
        }
        WM_APP_SOUND => {
            let _ = audio_tx.send(if sound_on() { AUDIO_RESUME } else { AUDIO_PAUSE });
        }
        WM_APP_TOGGLE => {
            let on = !ACTIVE.load(Ordering::Relaxed);
            ACTIVE.store(on, Ordering::Relaxed);
            *tray_flash = None;
            set_tray_state(nid, on, icons);
            if on {
                let _ = audio_tx.send(if sound_on() { AUDIO_RESUME } else { AUDIO_PAUSE });
            } else {
                state.sparks.clear();
                state.waves.clear();
                state.particles.clear();
                state.clear_pile();
                state.wpm_times.clear();
                state.wpm_last = None;
                state.clean = true;
                state.dirty = None;
                let _ = audio_tx.send(AUDIO_PAUSE);
                fx_comp_clear();
                unsafe { badge.hide(); }
            }
        }
        WM_APP_PILE => {
            if !PILE.load(Ordering::Relaxed) { state.clear_pile(); }
        }
        WM_APP_SIZE => { state.clear_pile(); }
        WM_APP_FONT => {
            cache.set_font_level(FONT_LEVEL.load(Ordering::Relaxed));
            state.particles.clear();
            state.clear_pile();
            fx_comp_clear();
        }
        _ => { TranslateMessage(msg); DispatchMessageW(msg); }
    }
    true
}

/// 单实例：新开时先优雅关闭旧实例（含旧版本），超时才强制结束，避免多开叠加特效
unsafe fn close_previous_instances() {
    let mut targets: Vec<(HWND, u32)> = Vec::new();
    unsafe extern "system" fn enum_cb(hwnd: HWND, lp: LPARAM) -> i32 {
        let mut cls = [0u16; 64];
        if GetClassNameW(hwnd, cls.as_mut_ptr(), 64) > 0
            && cls.iter().position(|&c| c == 0) == Some("TypingFxDemo".len())
            && cls[.."TypingFxDemo".len()].iter().zip("TypingFxDemo".encode_utf16())
                .all(|(a, b)| *a == b) {
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, &mut pid);
            if pid != GetCurrentProcessId() {
                let v = &mut *(lp as *mut Vec<(HWND, u32)>);
                if !v.iter().any(|&(_, p)| p == pid) { v.push((hwnd, pid)); }
            }
        }
        1
    }
    EnumWindows(Some(enum_cb), &mut targets as *mut _ as LPARAM);
    if targets.is_empty() { return; }
    for &(h, _) in &targets { PostMessageW(h, WM_CLOSE, 0, 0); }
    let t0 = Instant::now();
    while t0.elapsed() < Duration::from_millis(1200) {
        if !targets.iter().any(|&(h, _)| IsWindow(h) != 0) { return; }
        std::thread::sleep(Duration::from_millis(40));
    }
    for &(h, pid) in &targets {
        if IsWindow(h) != 0 {
            let p = OpenProcess(0x0001, 0, pid); // PROCESS_TERMINATE
            if !p.is_null() { TerminateProcess(p, 0); CloseHandle(p); }
        }
    }
}

fn main() {
    unsafe { close_previous_instances(); }
    let st = load_settings();
    PILE.store(st.pile, Ordering::Relaxed);
    SIZE_LEVEL.store(st.size, Ordering::Relaxed);
    CAP_LEVEL.store(st.cap, Ordering::Relaxed);
    FONT_LEVEL.store(st.font.min(MAX_FONT_MENU as u32), Ordering::Relaxed);
    THEME.store(st.theme, Ordering::Relaxed);
    MILESTONE.store(st.milestone, Ordering::Relaxed);
    PIP_A.store(st.pipa, Ordering::Relaxed);
    WPM_ON.store(st.wpm, Ordering::Relaxed);
    MOUSE_FX.store(st.mouse_fx, Ordering::Relaxed);
    FEEL.store(st.feel, Ordering::Relaxed);
    unsafe { CoInitializeEx(null_mut(), 0); apply_menu_theme(is_dark()); }
    let _ = system_font_names(); // 预热字体列表，托盘菜单首次打开即可秒显

    unsafe {
        // PerMonitorV2：消除高 DPI 下的系统位图拉伸模糊
        if SetProcessDpiAwarenessContext(-4) == 0 { SetProcessDPIAware(); }

        let desk = Desktop {
            x: GetSystemMetrics(SM_XVIRTUALSCREEN),
            y: GetSystemMetrics(SM_YVIRTUALSCREEN),
            w: GetSystemMetrics(SM_CXVIRTUALSCREEN),
            h: GetSystemMetrics(SM_CYVIRTUALSCREEN),
        };
        DESK_H.store(desk.h, Ordering::Relaxed);
        let (bw, bh) = (desk.w as usize, desk.h as usize);

        let cls: Vec<u16> = "TypingFxDemo\0".encode_utf16().collect();
        let hinst = GetModuleHandleW(null());
        let mut wc: WNDCLASSW = zeroed();
        wc.lpfnWndProc = Some(wnd_proc);
        wc.hInstance = hinst;
        wc.hIcon = LoadIconW(null_mut(), IDI_APPLICATION as *const u16);
        wc.lpszClassName = cls.as_ptr();
        RegisterClassW(&wc);

        // 不可用 WS_EX_NOREDIRECTIONBITMAP：加了会被 DWM 排在任务栏下方，任务栏上的点击光圈不可见
        let hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE
                | WS_EX_TOOLWINDOW,
            cls.as_ptr(), null(), WS_POPUP, desk.x, desk.y,
            bw as i32, bh as i32, null_mut(), null_mut(), hinst, null_mut(),
        );
        if hwnd.is_null() { return; }
        HW.store(hwnd as usize, Ordering::Relaxed);
        // 与 PowerToys Mouse Highlighter 一致：+1/-2px 避让任务栏透明 glitch
        SetWindowPos(hwnd, -1, desk.x + 1, desk.y + 1, bw as i32 - 2, bh as i32 - 2, 0);
        ShowWindow(hwnd, SW_SHOWNOACTIVATE);

        // 单个 DWrite/D2D 栅格器同时服务托盘图标与运行时字形缓存
        let mut cache = GlyphCache::new();
        let tray_sprite = cache.render_tray("🔥");
        if tray_sprite.is_none() {
            let msg: Vec<u16> = "未找到 Segoe UI Emoji 字体，请安装或更新 Windows 字体后重启。\0".encode_utf16().collect();
            let cap: Vec<u16> = "Typing FX\0".encode_utf16().collect();
            MessageBoxW(null_mut(), msg.as_ptr(), cap.as_ptr(), 0x30);
        }
        // 连击里程碑托盘图标（✨ 🔥 🏆），替代系统通知
        let ms_icons: [Option<TrayIcon>; 3] = ["✨", "🔥", "🏆"].map(|ch| {
            cache.render_tray(ch).and_then(|sp| make_tray_icon(&sp, false))
        });

        let fallback_icon = LoadIconW(null_mut(), IDI_APPLICATION as *const u16);
        let tray_on = tray_sprite.as_ref().and_then(|sp| make_tray_icon(sp, false));
        let tray_off = tray_sprite.as_ref().and_then(|sp| make_tray_icon(sp, true));
        let icon_handle = tray_on.as_ref().map(|t| t.hicon).unwrap_or(fallback_icon);
        let icons = (tray_on.as_ref().map(|t| t.hicon).unwrap_or(fallback_icon),
                     tray_off.as_ref().map(|t| t.hicon).unwrap_or(fallback_icon));

        let mut nid: NOTIFYICONDATAW = zeroed();
        nid.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
        nid.hWnd = hwnd;
        nid.uID = 1;
        nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
        nid.uCallbackMessage = WM_APP_TRAY;
        nid.hIcon = icon_handle;
        let tip: Vec<u16> = format!("打字特效 {} · 已启用（左键开关 / 右键设置）\0", APP_VERSION)
            .encode_utf16().collect();
        for (d, s) in nid.szTip.iter_mut().zip(tip.iter()) { *d = *s; }
        Shell_NotifyIconW(NIM_ADD, &nid);

        // 键速标徽独立分层窗口；创建失败时直接退出，避免空句柄
        BADGE_LOCK.store(st.badge_lock, Ordering::Relaxed);
        BADGE_SIZE.store(st.badge_size, Ordering::Relaxed);
        let mut badge_opt = BadgeWindow::new(hinst);
        if badge_opt.is_none() {
            Shell_NotifyIconW(NIM_DELETE, &nid);
            for t in ms_icons.iter().flatten() { t.destroy(); }
            if let Some(t) = &tray_on { t.destroy(); }
            if let Some(t) = &tray_off { t.destroy(); }
            DestroyWindow(hwnd); return;
        }
        let mut badge = badge_opt.take().unwrap();
        if let Some((bx, by)) = st.badge_pos {
            BADGE_X.store(bx, Ordering::Relaxed);
            BADGE_Y.store(by, Ordering::Relaxed);
        }
        MODE.store(st.mode, Ordering::Relaxed);

        let ok = fx_comp_init(hwnd, desk.x, desk.y, desk.w, desk.h);
        let frame_ms = if ok == 2 { 50 } else { 33 }; // WARP 软渲染降帧，减轻 DWM/鼠标负担
        if ok == 0 {
            badge.shutdown();
            Shell_NotifyIconW(NIM_DELETE, &nid);
            for t in ms_icons.iter().flatten() { t.destroy(); }
            if let Some(t) = &tray_on { t.destroy(); }
            if let Some(t) = &tray_off { t.destroy(); }
            DestroyWindow(hwnd); return;
        }
        cache.init_tray_sprite(tray_sprite);
        if st.font != 0 { cache.set_font_level(st.font); }

        let mouse_watch = std::thread::spawn(|| mouse_watch_thread(GetModuleHandleW(null())));
        let hook = SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook_proc), hinst, 0);
        if hook.is_null() {
            badge.shutdown();
            fx_comp_shutdown();
            Shell_NotifyIconW(NIM_DELETE, &nid);
            for t in ms_icons.iter().flatten() { t.destroy(); }
            if let Some(t) = &tray_on { t.destroy(); }
            if let Some(t) = &tray_off { t.destroy(); }
            DestroyWindow(hwnd); return;
        }

        let (audio_tx, audio_rx) = mpsc::channel::<u32>();
        std::thread::spawn(move || audio_thread(audio_rx));
        if !sound_on() { let _ = audio_tx.send(AUDIO_PAUSE); }
        let mut state = FxState::new(desk);
        let mut sprites = TextSprites::new();
        let mut tray_flash: Option<Instant> = None;
        SetTimer(hwnd, 1, 1000, null_mut());
        let mut msg: MSG = zeroed();
        loop {
            let frame_start = Instant::now();
            // 静止且无待栅格化字符、无托盘闪示时阻塞在 GetMessageW，CPU 占用≈0
            if state.clean && !cache.has_pending() && tray_flash.is_none() {
                if GetMessageW(&mut msg, null_mut(), 0, 0) <= 0 { break; }
                if !process_message(&msg, &mut state, &mut cache, &audio_tx,
                                    &mut nid, icons, &ms_icons, &mut tray_flash, &mut badge) { break; }
            } else {
                let mut quit = false;
                while PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
                    if !process_message(&msg, &mut state, &mut cache, &audio_tx,
                                        &mut nid, icons, &ms_icons, &mut tray_flash, &mut badge) { quit = true; break; }
                }
                if quit { break; }
            }
            if let Some(t) = tray_flash {
                if t.elapsed() >= Duration::from_millis(1500) {
                    set_tray_state(&mut nid, ACTIVE.load(Ordering::Relaxed), icons);
                    tray_flash = None;
                }
            }
            cache.tick(2);
            render_frame(&mut state, &mut badge, &mut sprites);
            if state.clean {
                if cache.has_pending() { std::thread::sleep(Duration::from_millis(16)); }
                else if tray_flash.is_some() { std::thread::sleep(Duration::from_millis(30)); }
                continue;
            }
            let spent = frame_start.elapsed();
            let target = Duration::from_millis(frame_ms);
            if spent < target { std::thread::sleep(target - spent); }
        }
        HW.store(0, Ordering::Relaxed);
        KillTimer(hwnd, 1);
        drop(audio_tx);

        let mh = MOUSE_WATCH_HW.load(Ordering::Relaxed) as HWND;
        if !mh.is_null() { PostMessageW(mh, WM_QUIT, 0, 0); }
        let _ = mouse_watch.join();
        UnhookWindowsHookEx(hook);
        badge.shutdown();
        fx_comp_shutdown();
        Shell_NotifyIconW(NIM_DELETE, &nid);
        for t in ms_icons.iter().flatten() { t.destroy(); }
        if let Some(t) = &tray_on { t.destroy(); }
        if let Some(t) = &tray_off { t.destroy(); }
        DestroyWindow(hwnd);
    }
}
