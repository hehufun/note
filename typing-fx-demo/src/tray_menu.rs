//! 托盘右键原生弹出菜单（照搬 Catime 的 tray_menu.c / tray_menu_tracking.c 写法）
//!
//! 流程：TrayMenuTracking_Begin（临时摘除 NOACTIVATE/TRANSPARENT 并抢前台）
//!   -> CreatePopupMenu + AppendMenuW(MF_STRING|MF_CHECKED/MF_POPUP/MF_SEPARATOR)
//!   -> ReassertForeground -> TrackPopupMenu(TPM_RETURNCMD) 同步返回命令 ID
//!   -> TrayMenuTracking_End（WM_NULL 收尾并恢复样式）
//!   -> SendMessageW(owner, WM_COMMAND, MAKEWPARAM(cmd, 0), 0) 统一分发
//!   -> DestroyMenu
//!
//! 命令 ID 采用连续区间基址 + 组步长 + 选项偏移，彻底消除坐标表与魔法区间。

use super::*;
use std::time::{Duration, Instant};

// ---------- 菜单命令 ID 规划（Catime 风格：IDM_BASE + 组索引 * 16 + 选项索引） ----------
const IDM_BASE: u32 = 0x1000;
const IDM_STEP: u32 = 16;
/// 字体列表最多 1 + MAX_FONT_MENU 项，放在第 16 组以后的独立连续区间
const IDM_FONT_BASE: u32 = IDM_BASE + 16 * IDM_STEP;

const G_TOGGLE: u32 = 0;   // 暂停/继续
const G_MODE: u32 = 1;     // 模式
const G_MOUSE_FX: u32 = 2; // 鼠标点击特效
const G_FEEL: u32 = 3;     // 声效
const G_THEME: u32 = 4;    // 主题
const G_SIZE: u32 = 5;     // emoji 大小
const G_CAP: u32 = 6;      // 粒子上限
const G_CHECKS: u32 = 7;   // 布尔开关（0..8）
const G_ACTIONS: u32 = 8;  // 试听/重置/演示/退出
const G_FPS: u32 = 9;      // 帧率（自动/60/160/320）
const G_FADE: u32 = 10;    // 消失时间（2/4/6/12秒/不消失/清理屏幕）

#[inline]
fn cmd(group: u32, offset: u32) -> u32 { IDM_BASE + group * IDM_STEP + offset }

/// 拆出定长组 (group, offset)；字体组由 font_of 单独处理
fn group_of(id: u32) -> Option<(u32, u32)> {
    let d = id.checked_sub(IDM_BASE)?;
    let (g, o) = (d / IDM_STEP, d % IDM_STEP);
    if g <= G_FADE { Some((g, o)) } else { None }
}

/// 字体命令 -> 选项索引（0 = emoji 默认，1..=MAX_FONT_MENU = 系统字体序号）
fn font_of(id: u32) -> Option<u32> {
    let d = id.checked_sub(IDM_FONT_BASE)?;
    if d < (1 + MAX_FONT_MENU) as u32 { Some(d) } else { None }
}

#[inline]
fn make_wparam(id: u32) -> WPARAM { (id & 0xFFFF) as WPARAM }
#[inline]
fn wide(s: &str) -> Vec<u16> { format!("{}\0", s).encode_utf16().collect() }
#[inline]
fn check_flags(on: bool) -> u32 { if on { MF_CHECKED } else { MF_UNCHECKED } }
#[inline]
fn selected_flags(current: u32, index: u32) -> u32 { check_flags(current == index) }

// ---------- 前台归属三件套（对齐 Catime tray_menu_tracking.c） ----------
#[derive(Default)]
struct TrayMenuTrackingState {
    owner: HWND,
    initialized: bool,
    restore_no_activate: bool,
    restore_transparent: bool,
    foreground_acquired: bool,
}

impl TrayMenuTrackingState {
    fn clear(&mut self) { *self = Self::default(); }
}

unsafe fn read_extended_style(window: HWND, style: &mut isize) -> bool {
    if window.is_null() || IsWindow(window) == 0 { return false; }
    SetLastError(ERROR_SUCCESS);
    let value = GetWindowLongPtrW(window, GWL_EXSTYLE);
    if value == 0 && GetLastError() != ERROR_SUCCESS { return false; }
    *style = value;
    true
}

unsafe fn write_extended_style(window: HWND, style: isize) -> bool {
    SetLastError(ERROR_SUCCESS);
    let previous = SetWindowLongPtrW(window, GWL_EXSTYLE, style);
    if previous == 0 && GetLastError() != ERROR_SUCCESS { return false; }
    // 帧刷新尽力而为，不能因此阻止结束时恢复 WS_EX_NOACTIVATE
    SetWindowPos(window, 0, 0, 0, 0, 0,
        SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED);
    true
}

unsafe fn is_foreground_window(window: HWND) -> bool {
    !window.is_null() && GetForegroundWindow() == window
}

unsafe fn is_window_owned_by_shell(window: HWND) -> bool {
    let shell = GetShellWindow();
    if window.is_null() || shell.is_null() { return false; }
    let mut pid = 0u32;
    let mut shell_pid = 0u32;
    GetWindowThreadProcessId(window, &mut pid);
    GetWindowThreadProcessId(shell, &mut shell_pid);
    pid != 0 && pid == shell_pid
}

/// 只取 Explorer / Shell_TrayWnd 所属线程；绝不 Attach 到全屏游戏前台线程
unsafe fn shell_interaction_thread() -> u32 {
    let cls = "Shell_TrayWnd\0".encode_utf16().collect::<Vec<u16>>();
    let tray = FindWindowW(cls.as_ptr(), null());
    if is_window_owned_by_shell(tray) {
        return GetWindowThreadProcessId(tray, null_mut());
    }
    let shell = GetShellWindow();
    if shell.is_null() { 0 } else { GetWindowThreadProcessId(shell, null_mut()) }
}

unsafe fn try_acquire_foreground(window: HWND) -> bool {
    if window.is_null() || IsWindow(window) == 0 { return false; }
    if is_foreground_window(window) { return true; }
    SetActiveWindow(window);
    SetForegroundWindow(window);
    if is_foreground_window(window) { return true; }
    let shell_thread = shell_interaction_thread();
    let current_thread = GetCurrentThreadId();
    let attached = shell_thread != 0 && shell_thread != current_thread
        && AttachThreadInput(current_thread, shell_thread, 1) != 0;
    if attached {
        BringWindowToTop(window);
        SetActiveWindow(window);
        SetForegroundWindow(window);
        SetFocus(window);
        AttachThreadInput(current_thread, shell_thread, 0);
    }
    is_foreground_window(window)
}

fn reassert_foreground(state: &mut TrayMenuTrackingState) -> bool {
    if !state.initialized || state.owner.is_null() || unsafe { IsWindow(state.owner) } == 0 {
        return false;
    }
    if unsafe { try_acquire_foreground(state.owner) } {
        state.foreground_acquired = true;
        return true;
    }
    unsafe { SwitchToThread(); }
    state.foreground_acquired = unsafe { try_acquire_foreground(state.owner) };
    state.foreground_acquired
}

fn begin(owner: HWND, state: &mut TrayMenuTrackingState) -> bool {
    state.clear();
    if owner.is_null() || unsafe { IsWindow(owner) } == 0 { return false; }
    state.owner = owner;
    state.initialized = true;
    let mut style = 0isize;
    if unsafe { read_extended_style(owner, &mut style) } {
        state.restore_no_activate = (style & WS_EX_NOACTIVATE as isize) != 0;
        state.restore_transparent = (style & WS_EX_TRANSPARENT as isize) != 0;
        let active_style = style & !((WS_EX_NOACTIVATE | WS_EX_TRANSPARENT) as isize);
        if active_style != style && !unsafe { write_extended_style(owner, active_style) } {
            state.restore_no_activate = false;
            state.restore_transparent = false;
        }
    }
    reassert_foreground(state)
}

fn end(state: &mut TrayMenuTrackingState) {
    if !state.initialized { return; }
    let owner = state.owner;
    if !owner.is_null() && unsafe { IsWindow(owner) } != 0 {
        unsafe { PostMessageW(owner, WM_NULL, 0, 0); }
        if state.restore_no_activate || state.restore_transparent {
            let mut style = 0isize;
            if unsafe { read_extended_style(owner, &mut style) } {
                if state.restore_no_activate { style |= WS_EX_NOACTIVATE as isize; }
                if state.restore_transparent { style |= WS_EX_TRANSPARENT as isize; }
                unsafe { write_extended_style(owner, style); }
            }
        }
    }
    state.clear();
}

/// GetCursorPos 优先，失败回退宿主窗口左下角（对齐 ResolveTrayMenuAnchor）
unsafe fn resolve_anchor(hwnd: HWND) -> POINT {
    let mut pt = POINT { x: 0, y: 0 };
    if GetCursorPos(&mut pt) != 0 { return pt; }
    let mut rc = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    if GetWindowRect(hwnd, &mut rc) != 0 {
        pt.x = rc.left;
        pt.y = rc.bottom;
    }
    pt
}

// ---------- 菜单构建 ----------
unsafe fn append_item(menu: HMENU, label: &str, flags: u32, id: u32) {
    let text = wide(label);
    AppendMenuW(menu, MF_STRING | flags, id as usize, text.as_ptr());
}

unsafe fn append_submenu(
    parent: HMENU, title: &str, options: &[&str], current: u32, base_cmd: u32,
) {
    let sub = CreatePopupMenu();
    if sub.is_null() { return; }
    for (i, label) in options.iter().enumerate() {
        append_item(sub, label, selected_flags(current, i as u32), base_cmd + i as u32);
    }
    let text = wide(title);
    if AppendMenuW(parent, MF_POPUP, sub as usize, text.as_ptr()) == 0 {
        DestroyMenu(sub);
    }
}

/// 建一个子菜单并用 build 填充，最后挂到 parent
unsafe fn append_group(parent: HMENU, title: &str, build: impl FnOnce(HMENU)) {
    let sub = CreatePopupMenu();
    if sub.is_null() { return; }
    build(sub);
    let text = wide(title);
    if AppendMenuW(parent, MF_POPUP, sub as usize, text.as_ptr()) == 0 {
        DestroyMenu(sub);
    }
}

unsafe fn fill_mouse_fx_submenu(sub: HMENU) {
    let cur = MOUSE_FX.load(Ordering::Relaxed);
    append_item(sub, "四射", check_flags(cur & 1 != 0), cmd(G_MOUSE_FX, 0));
    append_item(sub, "光圈", check_flags(cur & 2 != 0), cmd(G_MOUSE_FX, 1));
    AppendMenuW(sub, MF_SEPARATOR, 0, null());
    append_item(sub, "关闭", check_flags(cur & 3 == 0), cmd(G_MOUSE_FX, 2));
}

unsafe fn fill_fade_submenu(sub: HMENU) {
    let current = FADE_LEVEL.load(Ordering::Relaxed);
    for (i, label) in ["2秒", "4秒", "6秒", "12秒", "不消失"].iter().enumerate() {
        append_item(sub, label, selected_flags(current, i as u32), cmd(G_FADE, i as u32));
    }
    AppendMenuW(sub, MF_SEPARATOR, 0, null());
    append_item(sub, "清理屏幕", 0, cmd(G_FADE, 5));
}

unsafe fn fill_font_submenu(sub: HMENU) {
    let current = FONT_LEVEL.load(Ordering::Relaxed);
    let fonts = system_font_names();
    append_item(sub, "emoji（默认）", selected_flags(current, 0), IDM_FONT_BASE);
    for (i, name) in fonts.iter().take(MAX_FONT_MENU).enumerate() {
        let idx = (i + 1) as u32;
        append_item(sub, name, selected_flags(current, idx), IDM_FONT_BASE + idx);
    }
}

unsafe fn append_header(menu: HMENU, label: &str) {
    append_item(menu, label, MF_DISABLED | MF_GRAYED, 0);
}

/// 方案 C 精简版：主菜单 12 行，尽量扁平化二级项，仅长列表保留三级
unsafe fn build_menu(menu: HMENU) {
    append_header(menu, APP_VERSION);
    AppendMenuW(menu, MF_SEPARATOR, 0, null());

    // 勾选即「启动特效」：勾选=运行中，未勾选=已暂停
    append_item(menu, "启动特效", check_flags(ACTIVE.load(Ordering::Relaxed)), cmd(G_TOGGLE, 0));
    append_item(menu, "演示特效", 0, cmd(G_ACTIONS, 2));
    AppendMenuW(menu, MF_SEPARATOR, 0, null());

    // 打字特效：三模式平铺 + 长列表三级 + 堆叠
    append_group(menu, "打字特效", |sub| {
        let mode = MODE.load(Ordering::Relaxed);
        for (i, label) in MODE_NAMES.iter().enumerate() {
            append_item(sub, label, selected_flags(mode, i as u32), cmd(G_MODE, i as u32));
        }
        AppendMenuW(sub, MF_SEPARATOR, 0, null());
        let size_labels = size_menu_labels();
        append_submenu(sub, "特效大小", &size_labels.iter().map(String::as_str).collect::<Vec<_>>(),
            SIZE_LEVEL.load(Ordering::Relaxed).min(5), cmd(G_SIZE, 0));
        let cap_labels = cap_menu_labels();
        append_submenu(sub, "粒子上限", &cap_labels.iter().map(String::as_str).collect::<Vec<_>>(),
            CAP_LEVEL.load(Ordering::Relaxed).min(5), cmd(G_CAP, 0));
        append_group(sub, "字体", |s| unsafe { fill_font_submenu(s) });
        AppendMenuW(sub, MF_SEPARATOR, 0, null());
        append_item(sub, "底部 emoji 堆叠", check_flags(PILE.load(Ordering::Relaxed)), cmd(G_CHECKS, 2));
    });

    // 鼠标特效
    append_group(menu, "鼠标特效", |s| unsafe { fill_mouse_fx_submenu(s) });

    // 音效：四档声效平铺 + 里程碑琵琶音 + 试听
    append_group(menu, "音效", |sub| {
        let feel = FEEL.load(Ordering::Relaxed);
        for (i, label) in FEEL_NAMES.iter().enumerate() {
            append_item(sub, label, selected_flags(feel, i as u32), cmd(G_FEEL, i as u32));
        }
        AppendMenuW(sub, MF_SEPARATOR, 0, null());
        append_item(sub, "连击音效",
            check_flags(MILESTONE.load(Ordering::Relaxed) && PIP_A.load(Ordering::Relaxed)),
            cmd(G_CHECKS, 8));
        append_item(sub, "试听声效", 0, cmd(G_ACTIONS, 0));
    });

    // 标徽
    append_group(menu, "标徽", |sub| {
        append_item(sub, "键速标徽", check_flags(WPM_ON.load(Ordering::Relaxed)), cmd(G_CHECKS, 0));
        append_item(sub, "锁定标徽", check_flags(BADGE_LOCK.load(Ordering::Relaxed)), cmd(G_CHECKS, 1));
        append_item(sub, "重置标徽", 0, cmd(G_ACTIONS, 1));
    });

    // 整体：帧率/消失时间三级 + 主题平铺 + 配色/快捷键过滤
    append_group(menu, "整体", |sub| {
        append_submenu(sub, "帧率", &["自动", "60", "160", "320"],
            FPS_LEVEL.load(Ordering::Relaxed).min(3), cmd(G_FPS, 0));
        append_group(sub, "消失时间", |s| unsafe { fill_fade_submenu(s) });
        AppendMenuW(sub, MF_SEPARATOR, 0, null());
        let theme = THEME.load(Ordering::Relaxed);
        for (i, label) in ["自动", "深色", "浅色"].iter().enumerate() {
            append_item(sub, label, selected_flags(theme, i as u32), cmd(G_THEME, i as u32));
        }
        AppendMenuW(sub, MF_SEPARATOR, 0, null());
        append_item(sub, "乱跳配色", check_flags(CHAOS_COLOR.load(Ordering::Relaxed)), cmd(G_CHECKS, 5));
        append_item(sub, "忽略组合键", check_flags(IGNORE_COMBO.load(Ordering::Relaxed)), cmd(G_CHECKS, 6));
        append_item(sub, "忽略功能键", check_flags(IGNORE_FKEYS.load(Ordering::Relaxed)), cmd(G_CHECKS, 7));
    });
    AppendMenuW(menu, MF_SEPARATOR, 0, null());

    append_item(menu, "开机自启",
        check_flags(autostart::is_autostart()), cmd(G_ACTIONS, 5));
    append_item(menu, "退出", 0, cmd(G_ACTIONS, 3));
}

/// 触发主特效层一次短演示，用于即时查看当前参数效果
unsafe fn demo_effect() {
    let main = HW.load(Ordering::Relaxed) as HWND;
    if !main.is_null() { PostMessageW(main, WM_APP_DEMO, 0, 0); }
}

// ---------- 悬停预览：WM_MENUSELECT -> 菜单外侧渲染对应特效 ----------
static LAST_HOVER: std::sync::Mutex<(usize, u32, Option<Instant>)> =
    std::sync::Mutex::new((0, 0, None));
static MENU_ANCHOR: std::sync::Mutex<(i32, i32)> = std::sync::Mutex::new((0, 0));

fn preview_of(hmenu: HMENU, id: u32, flags: u32) -> Option<MenuPreview> {
    if hmenu.is_null() || id == 0xFFFF || (flags & MF_HILITE) == 0 { return None; }
    let pv = if let Some(_) = font_of(id) {
        MenuPreview::None // 字体本身不需要预览
    } else {
        let (group, offset) = group_of(id)?;
        match (group, offset) {
            (G_MODE, 0) => MenuPreview::Halo,
            (G_MODE, 1) => MenuPreview::Mole,
            (G_MODE, 2) => MenuPreview::Versus,
            // 鼠标点击特效（多选）：四射/光圈循环展示，两者都开则合并预览
            (G_MOUSE_FX, 0..=1) => {
                if MOUSE_FX.load(Ordering::Relaxed) & 3 == 3 { MenuPreview::MouseBoth }
                else if offset == 0 { MenuPreview::MouseRays }
                else { MenuPreview::MouseRing }
            }
            // 声效：不显示 emoji，循环播放对应声音
            (G_FEEL, 0..=3) => MenuPreview::Sound(offset),
            // emoji 大小：循环播放，直观对比尺寸
            (G_SIZE, 0..=5) => MenuPreview::Size(offset),
            // 粒子上限：一次丢出对应数量的粒子（0=自动）
            (G_CAP, 0..=5) => MenuPreview::Cap(offset),
            (G_CHECKS, 2) => MenuPreview::Pile,
            (G_CHECKS, 8) => MenuPreview::Chord,
            (G_ACTIONS, 2) => MenuPreview::Demo,
            _ => MenuPreview::None,
        }
    };
    Some(pv)
}

/// 收集当前可见的原生菜单窗口（#32768）总包围盒，主菜单与子菜单都算在内
unsafe fn menu_bounds() -> Option<RECT> {
    extern "system" fn cb(hwnd: HWND, lp: LPARAM) -> i32 {
        unsafe {
            let mut cls = [0u16; 64];
            let n = GetClassNameW(hwnd, cls.as_mut_ptr(), 64);
            if n > 0 && String::from_utf16_lossy(&cls[..n as usize]) == "#32768"
                && IsWindowVisible(hwnd) != 0 {
                let mut rc = RECT { left: 0, top: 0, right: 0, bottom: 0 };
                if GetWindowRect(hwnd, &mut rc) != 0 {
                    let out = &mut *(lp as *mut Option<RECT>);
                    *out = Some(match *out {
                        None => rc,
                        Some(b) => RECT {
                            left: b.left.min(rc.left), top: b.top.min(rc.top),
                            right: b.right.max(rc.right), bottom: b.bottom.max(rc.bottom),
                        },
                    });
                }
            }
        }
        1
    }
    let mut bounds = None;
    EnumWindows(Some(cb), &mut bounds as *mut _ as LPARAM);
    bounds
}

/// 选一块菜单外侧、靠近鼠标的虚拟屏幕坐标作为预览锚点（特效扩散半径 < 120px）
unsafe fn preview_anchor() -> (f32, f32) {
    let mut cur = POINT { x: 0, y: 0 };
    if GetCursorPos(&mut cur) == 0 { return (-100000.0, -100000.0); }
    let vx = GetSystemMetrics(SM_XVIRTUALSCREEN);
    let vy = GetSystemMetrics(SM_YVIRTUALSCREEN);
    let vw = GetSystemMetrics(SM_CXVIRTUALSCREEN);
    let vh = GetSystemMetrics(SM_CYVIRTUALSCREEN);
    let Some(b) = menu_bounds().or_else(|| {
        let (ax, ay) = *MENU_ANCHOR.lock().unwrap_or_else(|e| e.into_inner());
        if ax == 0 && ay == 0 { None }
        else { Some(RECT { left: ax, top: ay, right: ax + 220, bottom: ay + 600 }) }
    }) else { return (cur.x as f32, cur.y as f32); };
    let clearance = 170.0;
    let left_free = (b.left - vx) as f32;
    let right_free = (vx + vw - b.right) as f32;
    let x = if left_free >= right_free && left_free > clearance + 90.0 {
        b.left as f32 - clearance
    } else if right_free > clearance + 90.0 {
        b.right as f32 + clearance
    } else {
        let up_free = (b.top - vy) as f32;
        let down_free = (vy + vh - b.bottom) as f32;
        if down_free > up_free && down_free > 260.0 {
            b.bottom as f32 + 140.0
        } else {
            b.top as f32 - 140.0
        }
    };
    let x = x.clamp(vx as f32 + 100.0, (vx + vw) as f32 - 100.0);
    let y = (cur.y as f32).clamp(vy as f32 + 120.0, (vy + vh) as f32 - 120.0);
    (x, y)
}

/// WM_MENUSELECT 回调：高亮具体选项时触发一次预览切换（限频避免扫菜单刷屏）
pub unsafe fn on_menu_select(hmenu: HMENU, id: u32, flags: u32) {
    let Some(pv) = preview_of(hmenu, id, flags) else { return; };
    let audio = {
        let p = FRAME_CTX.load(Ordering::Relaxed);
        if p.is_null() { return; }
        (&*p).audio.clone()
    };
    {
        let mut last = LAST_HOVER.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        if last.0 == hmenu as usize && last.1 == id {
            if let Some(t) = last.2 {
                let throttle = match pv {
                    MenuPreview::Chord => 1500,
                    MenuPreview::Demo => 600,
                    _ => 220,
                };
                if now.duration_since(t) < Duration::from_millis(throttle) { return; }
            }
        }
        *last = (hmenu as usize, id, Some(now));
    }
    let (x, y) = preview_anchor();
    menu_preview_at(pv, x, y, &audio);
}

/// 菜单关闭时停止悬停循环（并恢复静音状态）
unsafe fn menu_preview_stop() {
    let p = FRAME_CTX.load(Ordering::Relaxed);
    if !p.is_null() { menu_preview_at(MenuPreview::None, 0.0, 0.0, &(&*p).audio); }
}

static MENU_BUSY: AtomicBool = AtomicBool::new(false);
struct MenuGuard;
impl Drop for MenuGuard {
    fn drop(&mut self) { MENU_BUSY.store(false, Ordering::Release); }
}

/// 仅一级菜单项（启动/演示/自启/退出）点击后关闭菜单；二级及更深选项点击后回到一级菜单
#[inline]
fn is_top_level(id: u32) -> bool {
    id == cmd(G_TOGGLE, 0)
        || id == cmd(G_ACTIONS, 2)
        || id == cmd(G_ACTIONS, 3)
        || id == cmd(G_ACTIONS, 5)
}

/// 构建并显示托盘右键菜单（ShowColorMenu 协调器）
pub unsafe fn show_tray_menu(owner: HWND) {
    if owner.is_null() || MENU_BUSY.swap(true, Ordering::AcqRel) { return; }
    let _guard = MenuGuard;
    let mut tracking = TrayMenuTrackingState::default();
    begin(owner, &mut tracking);
    apply_window_theme(is_dark());
    allow_dark(owner, is_dark());
    SetCursor(LoadCursorW(null_mut(), IDC_ARROW as *const u16));

    let pt = resolve_anchor(owner);
    if let Ok(mut a) = MENU_ANCHOR.lock() { *a = (pt.x, pt.y); }
    // 弹出菜单会占用主线程消息循环，用 16ms 定时器继续推进粒子动画
    MENU_OPEN.store(true, Ordering::Relaxed);
    SetTimer(owner, 2, 16, null_mut());

    // 二级及更深选项点击后重建并重新弹出一级菜单；一级选项直接关闭
    loop {
        let menu = CreatePopupMenu();
        if menu.is_null() { break; }
        build_menu(menu);
        reassert_foreground(&mut tracking);
        SetLastError(ERROR_SUCCESS);
        let selected = TrackPopupMenu(menu,
            TPM_LEFTALIGN | TPM_RIGHTBUTTON | TPM_RETURNCMD,
            pt.x, pt.y, 0, owner, null());
        DestroyMenu(menu);
        menu_preview_stop();
        if let Ok(mut last) = LAST_HOVER.lock() { *last = (0, 0, None); }
        if selected == 0 || IsWindow(owner) == 0 { break; }
        SendMessageW(owner, WM_COMMAND, make_wparam(selected), 0);
        if is_top_level(selected) || IsWindow(owner) == 0 { break; }
    }

    KillTimer(owner, 2);
    MENU_OPEN.store(false, Ordering::Relaxed);
    end(&mut tracking);
}

/// WM_COMMAND 统一分发；返回 true 表示命令已消费
pub unsafe fn dispatch_command(owner: HWND, wparam: WPARAM) -> bool {
    let id = (wparam as u32) & 0xFFFF;
    if let Some(font_idx) = font_of(id) {
        FONT_LEVEL.store(font_idx.min(MAX_FONT_MENU as u32), Ordering::Relaxed);
        save_settings();
        SendMessageW(owner, WM_APP_FONT, 0, 0);
        demo_effect();
        return true;
    }
    let Some((group, offset)) = group_of(id) else { return false; };
    crate::diag::note(&format!("menu group={} offset={}", group, offset));
    match (group, offset) {
        (G_TOGGLE, 0) => { PostMessageW(owner, WM_APP_TOGGLE, 0, 0); }
        (G_MODE, 0..=2) => {
            MODE.store(offset, Ordering::Relaxed);
            save_settings();
        }
        (G_MOUSE_FX, 0) => {
            MOUSE_FX.store(MOUSE_FX.load(Ordering::Relaxed) ^ 1, Ordering::Relaxed);
            save_settings();
            demo_effect();
        }
        (G_MOUSE_FX, 1) => {
            MOUSE_FX.store(MOUSE_FX.load(Ordering::Relaxed) ^ 2, Ordering::Relaxed);
            save_settings();
            demo_effect();
        }
        (G_MOUSE_FX, 2) => {
            MOUSE_FX.store(0, Ordering::Relaxed);
            save_settings();
        }
        (G_FEEL, 0..=3) => {
            FEEL.store(offset, Ordering::Relaxed);
            save_settings();
            SendMessageW(owner, WM_APP_SOUND, 0, 0);
        }
        (G_THEME, 0..=2) => {
            THEME.store(offset, Ordering::Relaxed);
            save_settings();
            apply_window_theme(is_dark());
            titlebar_theme(owner, is_dark());
            demo_effect();
        }
        (G_SIZE, 0..=5) => {
            SIZE_LEVEL.store(offset, Ordering::Relaxed);
            save_settings();
            SendMessageW(owner, WM_APP_SIZE, 0, 0);
            demo_effect();
        }
        (G_CAP, 0..=5) => {
            CAP_LEVEL.store(offset, Ordering::Relaxed);
            save_settings();
            demo_effect();
        }
        // 布尔开关项：offset 是组内菜单索引（0..7），新值一律取反当前勾选态
        (G_CHECKS, 0) => {
            let on = !WPM_ON.load(Ordering::Relaxed);
            WPM_ON.store(on, Ordering::Relaxed);
            save_settings();
            SendMessageW(owner, WM_APP_WPM, 0, 0);
        }
        (G_CHECKS, 1) => {
            // 锁定标徽：同步穿透命中与拖动状态
            let on = !BADGE_LOCK.load(Ordering::Relaxed);
            BADGE_LOCK.store(on, Ordering::Relaxed);
            *BADGE_DRAG.lock().unwrap() = None;
            ReleaseCapture();
            let bh = BADGE_HW.load(Ordering::Relaxed) as HWND;
            if !bh.is_null() { set_badge_hit(bh, on); }
            save_settings();
        }
        (G_CHECKS, 2) => {
            let on = !PILE.load(Ordering::Relaxed);
            PILE.store(on, Ordering::Relaxed);
            save_settings();
            SendMessageW(owner, WM_APP_PILE, 0, 0);
        }
        // 连击里程碑琵琶音：奖杯闪示与琶音同开同关
        (G_CHECKS, 8) => {
            let on = !(MILESTONE.load(Ordering::Relaxed) && PIP_A.load(Ordering::Relaxed));
            MILESTONE.store(on, Ordering::Relaxed);
            PIP_A.store(on, Ordering::Relaxed);
            save_settings();
        }
        (G_CHECKS, 5) => {
            let on = !CHAOS_COLOR.load(Ordering::Relaxed);
            CHAOS_COLOR.store(on, Ordering::Relaxed);
            save_settings();
            demo_effect();
        }
        (G_FPS, 0..=3) => {
            FPS_LEVEL.store(offset, Ordering::Relaxed);
            save_settings();
        }
        (G_FADE, 0..=4) => {
            FADE_LEVEL.store(offset, Ordering::Relaxed);
            save_settings();
        }
        (G_FADE, 5) => { SendMessageW(owner, WM_APP_CLEAR, 0, 0); }
        (G_CHECKS, 6) => {
            let on = !IGNORE_COMBO.load(Ordering::Relaxed);
            IGNORE_COMBO.store(on, Ordering::Relaxed);
            save_settings();
        }
        (G_CHECKS, 7) => {
            let on = !IGNORE_FKEYS.load(Ordering::Relaxed);
            IGNORE_FKEYS.store(on, Ordering::Relaxed);
            save_settings();
        }
        (G_ACTIONS, 0) => { SendMessageW(owner, WM_APP_TEST_SOUND, 0, 0); }
        (G_ACTIONS, 1) => {
            BADGE_SIZE.store(48, Ordering::Relaxed);
            BADGE_X.store(i32::MIN, Ordering::Relaxed);
            BADGE_Y.store(i32::MIN, Ordering::Relaxed);
            save_settings();
        }
        (G_ACTIONS, 2) => { demo_effect(); }
        (G_ACTIONS, 3) => { PostMessageW(owner, WM_CLOSE, 0, 0); }
        // 同步落盘 Startup 快捷方式，保证勾选状态与文件系统一致；托盘提示异步刷新
        (G_ACTIONS, 5) => {
            autostart::toggle_autostart();
            PostMessageW(owner, WM_APP_AUTOSTART, 0, 0);
        }
        _ => return false,
    }
    true
}
