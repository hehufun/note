//! 系统级打字特效 demo（Windows）
//! 低权限：WH_KEYBOARD_LL 低级键盘钩子，无需管理员、无需 DLL 注入。
//! 渲染：Windows Composition API（WS_EX_NOREDIRECTIONBITMAP + DesktopWindowTarget），无全屏 DIB；空闲停帧。
//! 清晰度：Direct2D + DirectWrite（ENABLE_COLOR_FONT）栅格化系统 COLRv1 原生彩色 emoji；
//!         双线性插值旋转贴图；PerMonitorV2 DPI 感知。
//! 光标定位：GetGUIThreadInfo + MapWindowPoints → MSAA OBJID_CARET → 鼠标兜底。
//! 退出：系统托盘右键菜单「退出」。

#![allow(non_snake_case, non_camel_case_types)]
#![windows_subsystem = "windows"]

mod toast;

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
    fn fx_comp_upload_sprite(idx: u32, w: i32, h: i32, bgra: *const u8) -> i32;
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
type LRESULT = isize;
type WPARAM = usize;
type LPARAM = isize;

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
struct IDWriteFontCollectionV {
    _u: [usize; 3],
    get_font_family_count: Fn1,
    get_font_family: unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void) -> i32,
    find_family_name: unsafe extern "system" fn(*mut c_void, *const u16, *mut u32, *mut i32) -> i32,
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
const HC_ACTION: i32 = 0;
const WM_KEYDOWN: u32 = 0x0100;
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
const PM_REMOVE: u32 = 0x0001;
const WS_POPUP: u32 = 0x8000_0000;
const WS_EX_LAYERED: u32 = 0x0008_0000;
const WS_EX_TOPMOST: u32 = 0x0000_0008;
const WS_EX_TRANSPARENT: u32 = 0x0000_0020;
const WS_EX_NOACTIVATE: u32 = 0x0800_0000;
const WS_EX_TOOLWINDOW: u32 = 0x0000_0080;
const WS_EX_NOREDIRECTIONBITMAP: u32 = 0x0020_0000;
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
const IDM_EXIT: WPARAM = 1;
const IDM_PILE: WPARAM = 2;
const IDM_SIZE_1: WPARAM = 3;
const IDM_SIZE_5: WPARAM = 7;
const IDM_CAP_1: WPARAM = 8;
const IDM_CAP_5: WPARAM = 12;
const IDM_FONT_EMOJI: WPARAM = 13;
const IDM_FONT_1: WPARAM = 20;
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
    fn GetDC(hWnd: HWND) -> HDC;
    fn ReleaseDC(hWnd: HWND, hDC: HDC) -> i32;
    fn SetWindowPos(hWnd: HWND, hWndInsertAfter: isize, X: i32, Y: i32,
        cx: i32, cy: i32, uFlags: u32) -> i32;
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
    fn MessageBoxW(hWnd: HWND, lpText: *const u16, lpCaption: *const u16, uType: u32) -> i32;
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

// ---------- 持续混音音效（waveOut 复音流，连打不断音） ----------
use std::sync::mpsc;
const AUDIO_SR: u32 = 22050;
const AUDIO_CHUNK: usize = 256;  // ~11.6ms / 缓冲
const AUDIO_BUFS: usize = 4;     // ~46ms 队列
const MAX_VOICES: usize = 8;

struct Voice { age: u32, freq: f32 }

fn audio_thread(rx: mpsc::Receiver<u32>) {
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
        let mut rng = 0x1234_5678u32;
        let mut prev_n = 0.0f32;
        let mut paused = false;
        loop {
            if paused {
                // 暂停时阻塞等待恢复，音频设备与线程都零开销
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
            match rx.try_recv() {
                Ok(AUDIO_PAUSE) => {
                    waveOutReset(hwo);
                    voices.clear();
                    in_flight = [false; AUDIO_BUFS];
                    paused = true;
                    continue;
                }
                Ok(vk) => {
                    if voices.len() >= MAX_VOICES { voices.remove(0); }
                    // 清脆水滴/键帽音：基频随按键小幅变化，连打有颗粒层次
                    let step = ((vk as u32 * 37) % 13) as f32;
                    voices.push(Voice { age: 0, freq: 1180.0 + step * 52.0 });
                }
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => break,
            }
            while in_flight[slot] && (hdrs[slot].dwFlags & WHDR_DONE) == 0 { Sleep(1); }
            if in_flight[slot] {
                hdrs[slot].dwFlags &= !WHDR_DONE;
                in_flight[slot] = false;
            }
            for i in 0..AUDIO_CHUNK {
                let mut s = 0.0f32;
                for v in &mut voices {
                    let t = v.age as f32 / AUDIO_SR as f32;
                    let env = (t / 0.001).min(1.0) * (-t * 88.0).exp();
                    if env > 0.002 {
                        let ph = t * v.freq * std::f32::consts::TAU;
                        let tone = ph.sin() * 0.62 + (ph * 2.01).sin() * 0.22
                            + (t * 235.0 * std::f32::consts::TAU).sin() * (-t * 190.0).exp() * 0.24;
                        rng ^= rng << 13; rng ^= rng >> 17; rng ^= rng << 5;
                        let raw = (rng & 0xFFFF) as f32 / 32767.5 - 1.0;
                        let hp = raw - prev_n; prev_n = raw;
                        s += (tone + hp * (-t * 420.0).exp() * 0.14) * env;
                    }
                    v.age += 1;
                }
                let val = (s * 0.16 * 32767.0).clamp(-32767.0, 32767.0) as i16;
                bufs[slot][i * 2..i * 2 + 2].copy_from_slice(&val.to_le_bytes());
            }
            voices.retain(|v| v.age < (AUDIO_SR as f32 * 0.065) as u32);
            hdrs[slot].dwBytesRecorded = 0;
            if waveOutWrite(hwo, &mut hdrs[slot], size_of::<WAVEHDR>() as u32) == 0 {
                in_flight[slot] = true;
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
static SIZE_LEVEL: AtomicU32 = AtomicU32::new(0); // 0=自动，1..5=小/中/大/超大/极大
static CAP_LEVEL: AtomicU32 = AtomicU32::new(3);  // 1..5=少/中/多/超多/非常多
static DESK_H: AtomicI32 = AtomicI32::new(1080);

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
fn load_settings() -> (bool, u32, u32, u32) {
    let s = settings_path().and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default();
    let pile = s.lines().any(|l| l.trim() == "pile=1");
    let get = |key: &str| s.lines().find_map(|l| l.trim().strip_prefix(key))
        .and_then(|v| v.parse::<u32>().ok());
    let size = get("size=").filter(|&v| (1..=5).contains(&v)).unwrap_or(0);
    let cap = get("cap=").filter(|&v| (1..=5).contains(&v)).unwrap_or(3);
    let font = get("font=").unwrap_or(0);
    (pile, size, cap, font)
}
fn save_settings(pile: bool, size: u32, cap: u32, font: u32) {
    if let Some(p) = settings_path() {
        if let Some(dir) = p.parent() { let _ = std::fs::create_dir_all(dir); }
        let _ = std::fs::write(p, format!("pile={}\nsize={}\ncap={}\nfont={}\n",
            if pile { 1 } else { 0 }, size, cap, font));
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

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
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
                let menu = CreatePopupMenu();
                if !menu.is_null() {
                    let title: Vec<u16> = "打字特效 2.8\0".encode_utf16().collect();
                    AppendMenuW(menu, MF_STRING | MF_DISABLED | MF_GRAYED, 0, title.as_ptr());
                    AppendMenuW(menu, MF_SEPARATOR, 0, null());
                    let pile_on = PILE.load(Ordering::Relaxed);
                    let label: Vec<u16> = "底部 emoji 堆叠\0".encode_utf16().collect();
                    AppendMenuW(menu, MF_STRING | if pile_on { MF_CHECKED } else { 0 },
                                IDM_PILE, label.as_ptr());
                    let sub = CreatePopupMenu();
                    if !sub.is_null() {
                        let cur = effective_size_level();
                        for (i, label) in ["小\0", "中\0", "大\0", "超大\0", "极大\0"].iter().enumerate() {
                            let txt: Vec<u16> = label.encode_utf16().collect();
                            let lv = (i + 1) as u32;
                            AppendMenuW(sub, MF_STRING | if lv == cur { MF_CHECKED } else { 0 },
                                        IDM_SIZE_1 + i as WPARAM, txt.as_ptr());
                        }
                        let szlabel: Vec<u16> = "emoji 大小\0".encode_utf16().collect();
                        AppendMenuW(menu, MF_STRING | MF_POPUP, sub as WPARAM, szlabel.as_ptr());
                    }
                    let sub2 = CreatePopupMenu();
                    if !sub2.is_null() {
                        let cur = CAP_LEVEL.load(Ordering::Relaxed);
                        for (i, label) in ["少\0", "中\0", "多\0", "超多\0", "非常多\0"].iter().enumerate() {
                            let txt: Vec<u16> = label.encode_utf16().collect();
                            let lv = (i + 1) as u32;
                            AppendMenuW(sub2, MF_STRING | if lv == cur { MF_CHECKED } else { 0 },
                                        IDM_CAP_1 + i as WPARAM, txt.as_ptr());
                        }
                        let caplabel: Vec<u16> = "粒子上限\0".encode_utf16().collect();
                        AppendMenuW(menu, MF_STRING | MF_POPUP, sub2 as WPARAM, caplabel.as_ptr());
                    }
                    let sub3 = CreatePopupMenu();
                    if !sub3.is_null() {
                        let cur = FONT_LEVEL.load(Ordering::Relaxed);
                        let elabel: Vec<u16> = "emoji（默认）\0".encode_utf16().collect();
                        AppendMenuW(sub3, MF_STRING | if cur == 0 { MF_CHECKED } else { 0 },
                                    IDM_FONT_EMOJI, elabel.as_ptr());
                        AppendMenuW(sub3, MF_SEPARATOR, 0, null());
                        for (i, name) in system_font_names().iter().take(MAX_FONT_MENU).enumerate() {
                            let txt: Vec<u16> = format!("{}\0", name).encode_utf16().collect();
                            let lv = (i + 1) as u32;
                            AppendMenuW(sub3, MF_STRING | if lv == cur { MF_CHECKED } else { 0 },
                                        IDM_FONT_1 + i as WPARAM, txt.as_ptr());
                        }
                        let flabel: Vec<u16> = "字体\0".encode_utf16().collect();
                        AppendMenuW(menu, MF_STRING | MF_POPUP, sub3 as WPARAM, flabel.as_ptr());
                    }
                    AppendMenuW(menu, MF_SEPARATOR, 0, null());
                    let exit_label: Vec<u16> = "退出\0".encode_utf16().collect();
                    AppendMenuW(menu, MF_STRING, IDM_EXIT, exit_label.as_ptr());
                    SetForegroundWindow(hwnd);
                    let cmd = TrackPopupMenu(menu, TPM_LEFTALIGN | TPM_RETURNCMD,
                                             pt.x, pt.y, 0, hwnd, null());
                    PostMessageW(hwnd, WM_NULL, 0, 0);
                    DestroyMenu(menu);
                    if cmd == IDM_EXIT as i32 {
                        DestroyWindow(hwnd);
                    } else if cmd == IDM_PILE as i32 {
                        let on = !PILE.load(Ordering::Relaxed);
                        PILE.store(on, Ordering::Relaxed);
                        save_settings(on, SIZE_LEVEL.load(Ordering::Relaxed), CAP_LEVEL.load(Ordering::Relaxed), FONT_LEVEL.load(Ordering::Relaxed));
                        PostMessageW(hwnd, WM_APP_PILE, 0, 0);
                    } else if (IDM_SIZE_1..=IDM_SIZE_5).contains(&(cmd as WPARAM)) {
                        let lv = (cmd as WPARAM - IDM_SIZE_1 + 1) as u32;
                        SIZE_LEVEL.store(lv, Ordering::Relaxed);
                        save_settings(PILE.load(Ordering::Relaxed), lv, CAP_LEVEL.load(Ordering::Relaxed), FONT_LEVEL.load(Ordering::Relaxed));
                        PostMessageW(hwnd, WM_APP_SIZE, 0, 0);
                    } else if (IDM_CAP_1..=IDM_CAP_5).contains(&(cmd as WPARAM)) {
                        let lv = (cmd as WPARAM - IDM_CAP_1 + 1) as u32;
                        CAP_LEVEL.store(lv, Ordering::Relaxed);
                        save_settings(PILE.load(Ordering::Relaxed), SIZE_LEVEL.load(Ordering::Relaxed), lv, FONT_LEVEL.load(Ordering::Relaxed));
                    } else if cmd == IDM_FONT_EMOJI as i32
                        || (IDM_FONT_1..=IDM_FONT_1 + MAX_FONT_MENU as WPARAM - 1).contains(&(cmd as WPARAM)) {
                        let lv = if cmd == IDM_FONT_EMOJI as i32 { 0 } else { cmd as WPARAM - IDM_FONT_1 + 1 } as u32;
                        FONT_LEVEL.store(lv, Ordering::Relaxed);
                        save_settings(PILE.load(Ordering::Relaxed), SIZE_LEVEL.load(Ordering::Relaxed), CAP_LEVEL.load(Ordering::Relaxed), lv);
                        PostMessageW(hwnd, WM_APP_FONT, 0, 0);
                    }
                }
            }
            return 0;
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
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
const GLYPH_SLOTS: usize = 240;

struct EmojiSprite { data: Vec<u8>, w: usize, h: usize }

struct GlyphRaster {
    wf: *mut c_void, coll: *mut c_void,
    tf: *mut c_void, rt: *mut c_void,
    hdc: HDC, hbm: HBITMAP, bits: *mut c_void,
}

impl GlyphRaster {
    unsafe fn make_tf(wf: *mut c_void, coll: *mut c_void, family: &str, size: f32) -> *mut c_void {
        let wfv = vtbl::<IDWriteFactoryV>(wf);
        let cv = vtbl::<IDWriteFontCollectionV>(coll);
        let name: Vec<u16> = format!("{}\0", family).encode_utf16().collect();
        let mut idx = 0u32; let mut found = 0i32;
        let mut tf = null_mut();
        if (cv.find_family_name)(coll, name.as_ptr(), &mut idx, &mut found) == 0 && found != 0 {
            let locale: Vec<u16> = "en-US\0".encode_utf16().collect();
            (wfv.create_text_format)(wf, name.as_ptr(), null_mut(), 400, 0, 5,
                                     size, locale.as_ptr(), &mut tf);
        }
        tf
    }

    unsafe fn new(size: f32, family: &str) -> Option<Self> {
        const SS: i32 = 256;
        let mut wf = null_mut();
        if DWriteCreateFactory(0, &IID_WRITE_FACTORY, &mut wf) != 0 || wf.is_null() { return None; }
        let mut coll = null_mut();
        let wfv = vtbl::<IDWriteFactoryV>(wf);
        if (wfv.get_system_font_collection)(wf, &mut coll, 0) != 0 || coll.is_null() {
            release(wf); return None;
        }
        let tf = Self::make_tf(wf, coll, family, size);
        if tf.is_null() { release(coll); release(wf); return None; }

        let mut df = null_mut();
        if D2D1CreateFactory(0, &IID_D2D_FACTORY, null_mut(), &mut df) != 0 || df.is_null() {
            release(tf); release(coll); release(wf); return None;
        }
        let props = D2D1_RENDER_TARGET_PROPERTIES {
            rt_type: 0,
            pixel_format: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM,
                                               alpha_mode: D2D1_ALPHA_MODE_PREMULTIPLIED },
            dpi_x: 96.0, dpi_y: 96.0, usage: 0, min_level: 0,
        };
        let mut rt = null_mut();
        if (vtbl::<ID2D1FactoryV>(df).create_dc_render_target)(df, &props, &mut rt) != 0 || rt.is_null() {
            release(df); release(tf); release(coll); release(wf); return None;
        }
        release(df);

        let hdc = CreateCompatibleDC(null_mut());
        let mut bi: BITMAPINFO = zeroed();
        bi.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
        bi.bmiHeader.biWidth = SS; bi.bmiHeader.biHeight = -SS;
        bi.bmiHeader.biPlanes = 1; bi.bmiHeader.biBitCount = 32;
        bi.bmiHeader.biCompression = BI_RGB;
        let mut bits: *mut c_void = null_mut();
        let hbm = CreateDIBSection(hdc, &bi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        if hbm.is_null() || bits.is_null() {
            DeleteDC(hdc); release(rt); release(tf); release(coll); release(wf); return None;
        }
        SelectObject(hdc, hbm);
        let rc = RECT { left: 0, top: 0, right: SS, bottom: SS };
        let rv = vtbl::<ID2D1RenderTargetV>(rt);
        (vtbl::<ID2D1DCRenderTargetV>(rt).bind_dc)(rt, hdc, &rc);
        (rv.set_text_antialias_mode)(rt, D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
        Some(Self { wf, coll, tf, rt, hdc, hbm, bits })
    }

    unsafe fn set_family(&mut self, family: &str, size: f32) -> bool {
        let tf = Self::make_tf(self.wf, self.coll, family, size);
        if tf.is_null() { return false; }
        if !self.tf.is_null() { release(self.tf); }
        self.tf = tf;
        true
    }

    unsafe fn render(&self, ch: &str, color: [u8; 3]) -> Option<EmojiSprite> {
        const SS: usize = 256;
        let rv = vtbl::<ID2D1RenderTargetV>(self.rt);
        let boxf = D2D1_RECT_F { left: 0.0, top: 0.0, right: SS as f32, bottom: SS as f32 };
        let text: Vec<u16> = ch.encode_utf16().collect();
        let c = D2D1_COLOR_F { r: color[0] as f32 / 255.0, g: color[1] as f32 / 255.0,
                               b: color[2] as f32 / 255.0, a: 1.0 };
        let mut brush = null_mut();
        (rv.create_solid_color_brush)(self.rt, &c, null_mut(), &mut brush);
        (rv.begin_draw)(self.rt);
        (rv.clear)(self.rt, &D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 0.0 });
        (rv.draw_text)(self.rt, text.as_ptr(), text.len() as u32, self.tf, &boxf, brush,
                       D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT, DWRITE_MEASURING_MODE_NATURAL);
        (rv.end_draw)(self.rt, null_mut(), null_mut());
        if !brush.is_null() { release(brush); }

        let data = std::slice::from_raw_parts(self.bits as *const u8, SS * SS * 4);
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
        let x0 = x0.saturating_sub(2); let y0 = y0.saturating_sub(2);
        let x1 = (x1 + 2).min(SS - 1); let y1 = (y1 + 2).min(SS - 1);
        let w = x1 - x0 + 1; let h = y1 - y0 + 1;
        let mut cropped = Vec::with_capacity(w * h * 4);
        for y in y0..=y1 {
            let row = &data[(y * SS + x0) * 4..(y * SS + x1 + 1) * 4];
            cropped.extend_from_slice(row);
        }
        Some(EmojiSprite { data: cropped, w, h })
    }
}

impl Drop for GlyphRaster {
    fn drop(&mut self) {
        unsafe {
            DeleteObject(self.hbm); DeleteDC(self.hdc);
            if !self.rt.is_null() { release(self.rt); }
            if !self.tf.is_null() { release(self.tf); }
            if !self.coll.is_null() { release(self.coll); }
            if !self.wf.is_null() { release(self.wf); }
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
    emoji_mode: bool,
    pool: Vec<String>,
    remaining: Vec<String>,
    chars: Vec<Option<String>>,
    pending: VecDeque<(usize, String, [u8; 3])>,
    next: usize,
    rng: u64,
}

impl GlyphCache {
    unsafe fn new(tray: Option<EmojiSprite>) -> Self {
        let mut c = Self {
            raster: GlyphRaster::new(128.0, "Segoe UI Emoji"),
            emoji_mode: true,
            pool: EMOJI_CHARS.iter().map(|s| s.to_string()).collect(),
            remaining: EMOJI_CHARS[1..].iter().map(|s| s.to_string()).collect(),
            chars: vec![None; GLYPH_SLOTS], pending: VecDeque::new(),
            next: 0, rng: 0x9E37_79B9_7F4A_7C15,
        };
        if let Some(sp) = &tray {
            fx_comp_upload_sprite(0, sp.w as i32, sp.h as i32, sp.data.as_ptr());
            c.chars[0] = Some("🔥".to_string());
            c.next = 1;
        }
        // 剩余 35 个在空闲帧分摊栅格化（约 0.3s 铺满），启动瞬间不阻塞
        c.enqueue(EMOJI_CHARS.len() - 1);
        c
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
    unsafe fn tick(&mut self, max: usize) {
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
    }
    unsafe fn set_font_level(&mut self, lv: u32) {
        let family = if lv == 0 { None } else {
            system_font_names().get((lv - 1) as usize).cloned()
        };
        self.emoji_mode = family.is_none();
        if let Some(name) = &family {
            let ok = self.raster.as_mut().map(|r| r.set_family(name, 128.0)).unwrap_or(false);
            if !ok { return; }
            self.pool = font_char_pool(name);
        } else {
            if let Some(r) = &mut self.raster {
                if !r.set_family("Segoe UI Emoji", 128.0) { return; }
            } else { return; }
            self.pool = EMOJI_CHARS.iter().map(|s| s.to_string()).collect();
        }
        self.chars = vec![None; GLYPH_SLOTS];
        self.pending.clear();
        self.next = 0;
        self.remaining = if self.emoji_mode {
            EMOJI_CHARS[1..].iter().map(|s| s.to_string()).collect()
        } else { vec![] };
        self.enqueue(6);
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

/// 双线性插值旋转贴图（sprite 与 buf 均为预乘 BGRA）
unsafe fn blit_emoji(buf: &mut [u8], bw: usize, bh: usize, sp: &EmojiSprite,
                     cx: f32, cy: f32, size: f32, ang: f32, alpha: f32) {
    if alpha <= 0.01 || sp.w == 0 || sp.h == 0 { return; }
    let scale = size / sp.h as f32;
    if scale <= 0.0 { return; }
    let cs = ang.cos(); let sn = ang.sin();
    let reach = (size * (sp.w as f32 / sp.h as f32).max(1.0) * 0.75) as i32 + 3;
    let x0 = (cx - reach as f32) as i32; let x1 = (cx + reach as f32) as i32;
    let y0 = (cy - reach as f32) as i32; let y1 = (cy + reach as f32) as i32;
    let hw = sp.w as f32 * 0.5; let hh = sp.h as f32 * 0.5;
    let sw = sp.w as i32; let sh = sp.h as i32;
    for y in y0.max(0)..y1.min(bh as i32) {
        for x in x0.max(0)..x1.min(bw as i32) {
            let dx = x as f32 + 0.5 - cx; let dy = y as f32 + 0.5 - cy;
            let lx = dx * cs + dy * sn; let ly = -dx * sn + dy * cs;
            let fx = lx / scale + hw - 0.5; let fy = ly / scale + hh - 0.5;
            let ix = fx.floor() as i32; let iy = fy.floor() as i32;
            let tx = fx - ix as f32; let ty = fy - iy as f32;
            if ix < -1 || iy < -1 || ix >= sw || iy >= sh { continue; }
            let mut c = [0f32; 4];
            let wts = [(1.0 - tx) * (1.0 - ty), tx * (1.0 - ty),
                       (1.0 - tx) * ty, tx * ty];
            let offs = [(0, 0), (1, 0), (0, 1), (1, 1)];
            for (k, &(ox, oy)) in offs.iter().enumerate() {
                let sx = ix + ox; let sy = iy + oy;
                if sx < 0 || sy < 0 || sx >= sw || sy >= sh { continue; }
                let si = (sy as usize * sp.w + sx as usize) * 4;
                let wt = wts[k];
                c[0] += sp.data[si] as f32 * wt;
                c[1] += sp.data[si + 1] as f32 * wt;
                c[2] += sp.data[si + 2] as f32 * wt;
                c[3] += sp.data[si + 3] as f32 * wt;
            }
            let sa = c[3] / 255.0 * alpha;
            if sa <= 0.004 { continue; }
            let bi = (y as usize * bw + x as usize) * 4;
            if bi + 3 >= buf.len() { continue; }
            let inv = 1.0 - sa;
            for ch in 0..3 {
                buf[bi + ch] = (c[ch] * alpha + buf[bi + ch] as f32 * inv).min(255.0) as u8;
            }
            buf[bi + 3] = (sa * 255.0 + buf[bi + 3] as f32 * inv).min(255.0) as u8;
        }
    }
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
struct Spark { bx: f32, by: f32, life: f32, color: [u8; 3], rad: f32 }

struct FxState {
    last: Instant,
    last_frame: Instant,
    combo: u32,
    tier: u8,
    particles: Vec<Particle>,
    waves: Vec<Wave>,
    sparks: Vec<Spark>,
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
            combo: 0, tier: 0,
            particles: Vec::new(), waves: Vec::new(), sparks: Vec::new(),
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
        self.last = now;
        self.tier = if self.combo >= LV2 { 2 } else if self.combo >= LV1 { 1 } else { 0 };

        let del = ev.vk == VK_BACK || ev.vk == VK_DELETE;
        let enter = ev.vk == VK_RETURN;
        let accent: [u8; 3] = if del { [255, 90, 90] }
            else if enter { [255, 220, 100] }
            else { [150, 230, 255] };

        // 光标处清亮光核：每次按键在真实位置炸开
        self.sparks.push(Spark { bx: tx, by: ty, life: 1.0, color: accent,
            rad: 24.0 + (self.combo.min(30) as f32) * 0.50 });
        if self.sparks.len() > 12 { self.sparks.remove(0); }

        if self.tier > 0 {
            let wc = if del { [255, 100, 90] } else if enter { [255, 230, 120] } else { [140, 225, 255] };
            self.waves.push(Wave { bx: tx, by: ty, r: 5.0,
                vr: 3.2 + self.combo as f32 * 0.08, life: 1.0, color: wc });
            if self.waves.len() > 16 { self.waves.remove(0); }
        }

        // 3~6 个原生彩色 emoji（可落底堆叠）+ 清亮光丝火花
        let pile_on = PILE.load(Ordering::Relaxed);
        let n_emoji = (3 + self.combo / 12).min(6) as usize;
        let n_spark = (8 + self.combo / 5).min(18) as usize;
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
            let trail: [u8; 3] = if del {
                [[255, 90, 80], [255, 150, 90], [255, 210, 110], [255, 120, 140], [255, 180, 120], [255, 240, 200]][cidx]
            } else {
                [[255, 235, 160], [130, 235, 255], [255, 140, 210], [180, 255, 170], [190, 190, 255], [255, 255, 255]][cidx]
            };
            let mut vx; let mut vy; let mut decay;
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

// ---------- 像素绘制（预乘 alpha，BGRA，加色为主） ----------
#[inline]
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

unsafe fn draw_glow(buf: &mut [u8], w: usize, h: usize, cx: f32, cy: f32,
                    rad: f32, c: [u8; 3], a: f32) {
    let r = rad.ceil() as i32 + 1;
    for y in ((cy - r as f32) as i32).max(0)..((cy + r as f32) as i32).min(h as i32) {
        for x in ((cx - r as f32) as i32).max(0)..((cx + r as f32) as i32).min(w as i32) {
            let d = ((x as f32 + 0.5 - cx).powi(2) + (y as f32 + 0.5 - cy).powi(2)).sqrt();
            if d > rad { continue; }
            let t = 1.0 - d / rad;
            add_px(buf, w, h, x, y, c, a * t * t);
        }
    }
}

/// 细锐扩散环
unsafe fn draw_wave(buf: &mut [u8], w: usize, h: usize, cx: f32, cy: f32, r: f32,
                    thick: f32, c: [u8; 3], a: f32) {
    let reach = r + thick + 2.0;
    let x0 = (cx - reach) as i32; let x1 = (cx + reach) as i32;
    let y0 = (cy - reach) as i32; let y1 = (cy + reach) as i32;
    for y in y0.max(0)..y1.min(h as i32) {
        for x in x0.max(0)..x1.min(w as i32) {
            let d = ((x as f32 + 0.5 - cx).powi(2) + (y as f32 + 0.5 - cy).powi(2)).sqrt();
            let diff = (d - r).abs();
            if diff <= thick * 0.5 { add_px(buf, w, h, x, y, c, a * (1.0 - diff / (thick * 0.5))); }
        }
    }
}

/// 细亮光丝（沿速度方向画连续线段，取代单像素噪点）
unsafe fn draw_streak(buf: &mut [u8], w: usize, h: usize,
                      x: f32, y: f32, dx: f32, dy: f32, c: [u8; 3], a: f32) {
    let steps = 6;
    for k in 0..steps {
        let t = k as f32 / steps as f32;
        let px = x - dx * t; let py = y - dy * t;
        let aa = a * (1.0 - t);
        add_px(buf, w, h, px as i32, py as i32, [255, 255, 255], aa * 0.85);
        add_px(buf, w, h, px as i32, py as i32 + 1, c, aa * 0.55);
        add_px(buf, w, h, px as i32 + 1, py as i32, c, aa * 0.35);
    }
}

/// 按键瞬间的十字星芒（清亮焦点）
unsafe fn draw_cross(buf: &mut [u8], w: usize, h: usize, cx: f32, cy: f32, len: f32, a: f32) {
    let n = len.ceil() as i32;
    for k in -n..=n {
        let t = 1.0 - (k.abs() as f32) / (n as f32 + 1.0);
        let aa = a * t * t;
        add_px(buf, w, h, cx as i32 + k, cy as i32, [255, 255, 255], aa);
        add_px(buf, w, h, cx as i32, cy as i32 + k, [255, 255, 255], aa);
    }
}

/// 全虚拟屏 32bpp top-down DIB（无 bbox 裁剪，粒子自由扩散）
struct Canvas {
    hdc: HDC,
    hbmp: HBITMAP,
    buf: &'static mut [u8],
    w: usize,
    h: usize,
}

impl Canvas {
    unsafe fn new(w: usize, h: usize) -> Option<Self> {
        let hdc = CreateCompatibleDC(null_mut());
        let mut bi: BITMAPINFO = zeroed();
        bi.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
        bi.bmiHeader.biWidth = w as i32;
        bi.bmiHeader.biHeight = -(h as i32);
        bi.bmiHeader.biPlanes = 1;
        bi.bmiHeader.biBitCount = 32;
        bi.bmiHeader.biCompression = BI_RGB;
        let mut bits: *mut c_void = null_mut();
        let hbmp = CreateDIBSection(hdc, &bi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        if hbmp.is_null() || bits.is_null() { DeleteDC(hdc); return None; }
        SelectObject(hdc, hbmp);
        let buf = std::slice::from_raw_parts_mut(bits as *mut u8, w * h * 4);
        Some(Self { hdc, hbmp, buf, w, h })
    }
    fn clear(&mut self) {
        unsafe { std::ptr::write_bytes(self.buf.as_mut_ptr(), 0, self.buf.len()); }
    }
    fn clear_region(&mut self, x0: i32, y0: i32, x1: i32, y1: i32) {
        let (cw, ch) = (self.w as i32, self.h as i32);
        let (x0, x1) = (x0.max(0).min(cw) as usize, x1.max(0).min(cw) as usize);
        let (y0, y1) = (y0.max(0).min(ch) as usize, y1.max(0).min(ch) as usize);
        if x1 <= x0 || y1 <= y0 { return; }
        for y in y0..y1 {
            let a = (y * self.w + x0) * 4;
            let b = (y * self.w + x1) * 4;
            unsafe { std::ptr::write_bytes(self.buf.as_mut_ptr().add(a), 0, b - a); }
        }
    }
    unsafe fn destroy(self) {
        DeleteObject(self.hbmp);
        DeleteDC(self.hdc);
    }
}

fn render_frame(state: &mut FxState) {
    let now = Instant::now();
    let dt = (now.duration_since(state.last_frame).as_millis() as f32 / 16.0).clamp(0.5, 2.5);
    state.last_frame = now;
    if now.duration_since(state.last).as_millis() > COMBO_WINDOW_MS as u128 {
        state.combo = 0; state.tier = 0;
    }
    let idle = state.particles.is_empty() && state.waves.is_empty()
        && state.sparks.is_empty() && state.tier == 0;

    if idle {
        if !state.clean {
            unsafe { fx_comp_clear(); }
            state.clean = true;
            state.dirty = None;
        }
        return;
    }

    state.clean = false;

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

    let mut items: Vec<FxItem> = Vec::with_capacity(256);
    let mut push = |kind: u32, x: f32, y: f32, x2: f32, y2: f32,
                    r: f32, w: f32, angle: f32, alpha: f32, color: [u8; 3], sprite: u32| {
        let rgb = color[0] as u32 | ((color[1] as u32) << 8) | ((color[2] as u32) << 16);
        items.push(FxItem {
            kind, x: x + ox, y: y + oy, x2: x2 + ox, y2: y2 + oy,
            r, w, angle, alpha, color: rgb, sprite,
        });
    };

    // 光核：柔光 + 亮核 + 白色中心 + 十字星芒 + 扩散环
    for s in &state.sparks {
        let (x, y, a) = (s.bx, s.by, s.life);
        let rad = (s.rad * a).max(1.0);
        push(0, x, y, 0., 0., rad, 0., 0., a * 0.30, s.color, 0);
        push(0, x, y, 0., 0., (rad * 0.55).max(1.0), 0., 0., a * 0.42, s.color, 0);
        push(0, x, y, 0., 0., 6.0 * a + 2.0, 0., 0., a * 0.90, [255, 255, 255], 0);
        let cr = 16.0 * a + 4.0;
        push(2, x - cr, y, x + cr, y, 0., 1.4, 0., a * 0.85, [255, 255, 255], 0);
        push(2, x, y - cr, x, y + cr, 0., 1.4, 0., a * 0.85, [255, 255, 255], 0);
        push(1, x, y, 0., 0., (1.0 - a) * s.rad * 1.55 + 5.0, 2.2, 0., a * 0.85, [255, 255, 255], 0);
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

    unsafe { fx_comp_frame(items.as_ptr(), items.len() as i32); }
}

unsafe fn process_message(
    msg: &MSG, state: &mut FxState, cache: &mut GlyphCache,
    audio_tx: &mpsc::Sender<u32>, nid: &mut NOTIFYICONDATAW,
    icons: (*mut c_void, *mut c_void),
) -> bool {
    match msg.message {
        WM_QUIT => return false,
        WM_APP_KEY => {
            if ACTIVE.load(Ordering::Relaxed) {
                state.on_key(&KeyEvt { vk: msg.wParam as u32 }, cache);
                let _ = audio_tx.send(msg.wParam as u32);
            }
        }
        WM_APP_TOGGLE => {
            let on = !ACTIVE.load(Ordering::Relaxed);
            ACTIVE.store(on, Ordering::Relaxed);
            set_tray_state(nid, on, icons);
            if on {
                let _ = audio_tx.send(AUDIO_RESUME);
                toast::show("✅");
            } else {
                state.sparks.clear();
                state.waves.clear();
                state.particles.clear();
                state.clear_pile();
                state.clean = true;
                state.dirty = None;
                let _ = audio_tx.send(AUDIO_PAUSE);
                fx_comp_clear();
                toast::show("⏸️");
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

fn main() {
    let (pile, size, cap, font) = load_settings();
    PILE.store(pile, Ordering::Relaxed);
    SIZE_LEVEL.store(size, Ordering::Relaxed);
    CAP_LEVEL.store(cap, Ordering::Relaxed);
    FONT_LEVEL.store(font.min(MAX_FONT_MENU as u32), Ordering::Relaxed);
    // Composition API 要求 STA + DispatcherQueue（DQTAT_COM_ASTA）
    unsafe { CoInitializeEx(null_mut(), 0); toast::init(); }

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

        let hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE
                | WS_EX_TOOLWINDOW | WS_EX_NOREDIRECTIONBITMAP,
            cls.as_ptr(), null(), WS_POPUP, desk.x, desk.y,
            bw as i32, bh as i32, null_mut(), null_mut(), hinst, null_mut(),
        );
        if hwnd.is_null() { return; }
        HW.store(hwnd as usize, Ordering::Relaxed);
        // 与 PowerToys Mouse Highlighter 一致：+1/-2px 避让任务栏透明 glitch
        SetWindowPos(hwnd, -1, desk.x + 1, desk.y + 1, bw as i32 - 2, bh as i32 - 2, 0);
        ShowWindow(hwnd, SW_SHOWNOACTIVATE);

        let tray_raster = GlyphRaster::new(128.0, "Segoe UI Emoji");
        let tray_sprite = tray_raster.as_ref().and_then(|r| r.render("🔥", [255, 255, 255]));
        drop(tray_raster);
        if tray_sprite.is_none() {
            let msg: Vec<u16> = "未找到 Segoe UI Emoji 字体，请安装或更新 Windows 字体后重启。\0".encode_utf16().collect();
            let cap: Vec<u16> = "Typing FX\0".encode_utf16().collect();
            MessageBoxW(null_mut(), msg.as_ptr(), cap.as_ptr(), 0x30);
        }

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
        let tip: Vec<u16> = "打字特效 · 已启用（左键开关 / 右键设置）\0".encode_utf16().collect();
        for (d, s) in nid.szTip.iter_mut().zip(tip.iter()) { *d = *s; }
        Shell_NotifyIconW(NIM_ADD, &nid);

        let ok = fx_comp_init(hwnd, desk.x, desk.y, desk.w, desk.h);
        if ok == 0 {
            Shell_NotifyIconW(NIM_DELETE, &nid);
            if let Some(t) = &tray_on { t.destroy(); }
            if let Some(t) = &tray_off { t.destroy(); }
            DestroyWindow(hwnd); return;
        }
        let mut cache = GlyphCache::new(tray_sprite);
        if font != 0 { cache.set_font_level(font); }

        let hook = SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook_proc), hinst, 0);
        if hook.is_null() {
            fx_comp_shutdown();
            Shell_NotifyIconW(NIM_DELETE, &nid);
            if let Some(t) = &tray_on { t.destroy(); }
            if let Some(t) = &tray_off { t.destroy(); }
            DestroyWindow(hwnd); return;
        }

        let (audio_tx, audio_rx) = mpsc::channel::<u32>();
        std::thread::spawn(move || audio_thread(audio_rx));
        toast::show("🔥");
        let mut state = FxState::new(desk);
        let mut msg: MSG = zeroed();
        loop {
            let frame_start = Instant::now();
            // 静止且无待栅格化字符时阻塞在 GetMessageW，CPU 占用≈0
            if state.clean && !cache.has_pending() {
                if GetMessageW(&mut msg, null_mut(), 0, 0) <= 0 { break; }
                if !process_message(&msg, &mut state, &mut cache, &audio_tx, &mut nid, icons) { break; }
            } else {
                let mut quit = false;
                while PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
                    if !process_message(&msg, &mut state, &mut cache, &audio_tx, &mut nid, icons) { quit = true; break; }
                }
                if quit { break; }
            }
            cache.tick(2);
            render_frame(&mut state);
            if state.clean {
                if cache.has_pending() { std::thread::sleep(Duration::from_millis(16)); }
                continue;
            }
            let spent = frame_start.elapsed();
            let target = Duration::from_millis(25);
            if spent < target { std::thread::sleep(target - spent); }
        }
        HW.store(0, Ordering::Relaxed);
        drop(audio_tx);

        UnhookWindowsHookEx(hook);
        fx_comp_shutdown();
        Shell_NotifyIconW(NIM_DELETE, &nid);
        if let Some(t) = &tray_on { t.destroy(); }
        if let Some(t) = &tray_off { t.destroy(); }
        DestroyWindow(hwnd);
    }
}
