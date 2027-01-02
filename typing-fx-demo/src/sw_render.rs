//! 5.6 软件渲染后端：局部分层窗口 + 预乘 BGRA DIB + idle 隐藏
//! 借鉴 keyburst：窗口每帧收缩到活跃粒子包围盒，DIB 按 128 步进扩容复用；
//! 全部图元（圆 / 环 / 线 / 旋转精灵）在 CPU 上直接混合，无 D3D11 / D2D / WinRT 常驻。

use crate::*;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
#[cfg(not(test))]
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Condvar, Mutex, OnceLock, RwLock};
use std::thread::JoinHandle;

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct FxItem {
    pub kind: u32,
    pub x: f32, pub y: f32,
    pub x2: f32, pub y2: f32,
    pub r: f32, pub w: f32, pub angle: f32, pub alpha: f32,
    pub color: u32, pub sprite: u32,
}

struct Sprite {
    w: usize, h: usize, bgra: Vec<u8>,
    // 预降采样 mip（预乘 BGRA 的 2×2 box 平均），用于近 1:1 最近邻旋转采样
    mips: Vec<(usize, usize, Vec<u8>)>,
}

static SPRITES: OnceLock<RwLock<HashMap<u32, Sprite>>> = OnceLock::new();
fn sprites() -> &'static RwLock<HashMap<u32, Sprite>> {
    SPRITES.get_or_init(|| RwLock::new(HashMap::new()))
}

/// 异常包围盒限频写诊断日志（每 10 秒最多一条）
#[cfg(not(test))]
static LAST_ANOMALY: AtomicU64 = AtomicU64::new(0);
fn anomaly(msg: &str) {
    #[cfg(not(test))]
    {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs()).unwrap_or(0);
        let prev = LAST_ANOMALY.load(Ordering::Relaxed);
        if now.saturating_sub(prev) >= 10
            && LAST_ANOMALY.compare_exchange(prev, now, Ordering::Relaxed, Ordering::Relaxed).is_ok() {
            crate::diag::log(&format!("render: {}", msg));
        }
    }
    #[cfg(test)] { let _ = msg; }
}

fn downsample_half(w: usize, h: usize, src: &[u8]) -> (usize, usize, Vec<u8>) {
    let (nw, nh) = (w / 2, h / 2);
    let mut dst = vec![0u8; nw * nh * 4];
    for y in 0..nh {
        for x in 0..nw {
            let i00 = ((y * 2) * w + x * 2) * 4;
            let i10 = i00 + 4;
            let i01 = i00 + w * 4;
            let i11 = i01 + 4;
            let o = (y * nw + x) * 4;
            for c in 0..4 {
                dst[o + c] = ((src[i00 + c] as u32 + src[i10 + c] as u32
                             + src[i01 + c] as u32 + src[i11 + c] as u32 + 2) >> 2) as u8;
            }
        }
    }
    (nw, nh, dst)
}

pub fn sw_upload_sprite(idx: u32, w: i32, h: i32, bgra: *const u8) {
    if w <= 0 || h <= 0 || bgra.is_null() { return; }
    let n = (w as usize) * (h as usize) * 4;
    let data = unsafe { std::slice::from_raw_parts(bgra, n) }.to_vec();
    let mut mips = Vec::new();
    let (mut cw, mut ch) = (w as usize, h as usize);
    let mut cur = data.clone();
    while cw >= 32 && ch >= 32 {
        let (nw, nh, next) = downsample_half(cw, ch, &cur);
        mips.push((nw, nh, next.clone()));
        cw = nw; ch = nh; cur = next;
    }
    sprites().write().unwrap().insert(idx, Sprite { w: w as usize, h: h as usize, bgra: data, mips });
}

pub fn sw_clear_sprites() { sprites().write().unwrap().clear(); }

/// 源精灵为 BGRA（0=B,1=G,2=R）；6 种通道排列，0=正常，5=原 5.0 的 R↔B 偏蓝错乱
const CHANNEL_PERMS: [[usize; 3]; 6] = [
    [2, 1, 0], [2, 0, 1], [1, 2, 0], [1, 0, 2], [0, 2, 1], [0, 1, 2],
];

#[repr(C)]
struct ULWInfo {
    cb_size: u32,
    hdc_dst: HDC,
    ppt_dst: *const POINT,
    psize: *const SIZE,
    hdc_src: HDC,
    ppt_src: *const POINT,
    cr_key: u32,
    pblend: *const BLENDFUNCTION,
    dw_flags: u32,
    prc_dirty: *const RECT,
}

#[link(name = "user32")]
extern "system" {
    fn UpdateLayeredWindowIndirect(hwnd: HWND, info: *const ULWInfo) -> i32;
}

/// 单帧分片任务：各片只写互不重叠的行区间 [clip_y0, clip_y1)
#[derive(Clone, Copy)]
struct Job {
    buf: *mut u8,
    buf_len: usize,
    stride: usize,
    items: *const FxItem,
    n_items: usize,
    x0: i32, y0: i32, w: usize, h: usize,
    rx0: usize, ry0: usize, rx1: usize, ry1: usize,
    full: bool,
    clip_y0: usize, clip_y1: usize,
}
unsafe impl Send for Job {}
unsafe impl Sync for Job {}

struct Shared {
    slots: Vec<Mutex<Option<Job>>>,
    cv: Condvar,
    done: AtomicU32,
    stop: AtomicBool,
}

pub struct SwRenderer {
    hwnd: HWND,
    dc: HDC,
    bmp: HBITMAP,
    old_bmp: HBITMAP,
    bits: *mut u8,
    cap_w: usize,
    cap_h: usize,
    desk: Desktop,
    shown: bool,
    // 稳定窗口：避免每帧移动/缩放触发 DWM 重建重定向表面
    win_x: i32, win_y: i32, win_w: i32, win_h: i32,
    prev: Option<(i32, i32, i32, i32)>,
    pool: Option<(Arc<Shared>, Vec<JoinHandle<()>>)>,
}

impl SwRenderer {
    pub unsafe fn new(hwnd: HWND, desk: Desktop) -> Self {
        let sdc = GetDC(null_mut());
        let dc = CreateCompatibleDC(sdc);
        ReleaseDC(null_mut(), sdc);
        let nw = std::thread::available_parallelism()
            .map(|n| (n.get() / 3).clamp(1, 6)).unwrap_or(2);
        let sh = Arc::new(Shared {
            slots: (0..nw).map(|_| Mutex::new(None)).collect(),
            cv: Condvar::new(),
            done: AtomicU32::new(0),
            stop: AtomicBool::new(false),
        });
        let mut handles = Vec::with_capacity(nw);
        for i in 0..nw {
            let s = sh.clone();
            handles.push(std::thread::spawn(move || worker_loop(s, i)));
        }
        let mut r = Self { hwnd, dc, bmp: null_mut(), old_bmp: null_mut(),
            bits: null_mut(), cap_w: 0, cap_h: 0, desk, shown: false,
            win_x: 0, win_y: 0, win_w: 0, win_h: 0, prev: None,
            pool: Some((sh, handles)) };
        r.ensure_dib(256, 256);
        r
    }

    pub unsafe fn hide(&mut self) {
        if self.shown { ShowWindow(self.hwnd, SW_HIDE); self.shown = false; }
        self.win_w = 0; self.win_h = 0; self.prev = None;
        // 动画结束后归还峰值 DIB，避免全屏缓冲常驻
        if self.cap_w > 512 || self.cap_h > 512 {
            self.cap_w = 0; self.cap_h = 0;
            self.ensure_dib(256, 256);
        }
    }

    pub unsafe fn shutdown(&mut self) {
        self.hide();
        if let Some((sh, handles)) = self.pool.take() {
            sh.stop.store(true, Ordering::Release);
            sh.cv.notify_all();
            for h in handles { let _ = h.join(); }
        }
        if !self.bmp.is_null() {
            SelectObject(self.dc, self.old_bmp);
            DeleteObject(self.bmp);
            self.bmp = null_mut(); self.bits = null_mut();
        }
        if !self.dc.is_null() { DeleteDC(self.dc); self.dc = null_mut(); }
        sw_clear_sprites();
    }

    unsafe fn ensure_dib(&mut self, w: usize, h: usize) {
        if self.dc.is_null() { return; }
        if w <= self.cap_w && h <= self.cap_h { return; }
        let mut nw = w.max(self.cap_w);
        let mut nh = h.max(self.cap_h);
        nw = ((nw + 127) & !127).max(w);
        nh = ((nh + 127) & !127).max(h);
        if !self.bmp.is_null() {
            SelectObject(self.dc, self.old_bmp);
            DeleteObject(self.bmp);
            self.bmp = null_mut();
        }
        let mut bi: BITMAPINFO = zeroed();
        bi.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
        bi.bmiHeader.biWidth = nw as i32;
        bi.bmiHeader.biHeight = -(nh as i32);
        bi.bmiHeader.biPlanes = 1;
        bi.bmiHeader.biBitCount = 32;
        bi.bmiHeader.biCompression = BI_RGB;
        let mut bits: *mut c_void = null_mut();
        let bmp = CreateDIBSection(self.dc, &bi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        if bmp.is_null() || bits.is_null() {
            DeleteObject(bmp);
            self.cap_w = 0; self.cap_h = 0; self.bits = null_mut();
            return;
        }
        self.old_bmp = SelectObject(self.dc, bmp);
        self.bmp = bmp;
        self.bits = bits as *mut u8;
        self.cap_w = nw; self.cap_h = nh;
    }

    pub unsafe fn frame(&mut self, items: &[FxItem]) {
        if items.is_empty() || self.dc.is_null() || self.bits.is_null() {
            self.hide();
            return;
        }
        let map = sprites().read().unwrap_or_else(|e| e.into_inner());
        let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
        let mut count = 0usize;
        for it in items {
            if it.alpha <= 0.005 { continue; }
            if let Some(b) = item_bounds(it, &map) {
                if b.0 < x0 { x0 = b.0; } if b.1 < y0 { y0 = b.1; }
                if b.2 > x1 { x1 = b.2; } if b.3 > y1 { y1 = b.3; }
                count += 1;
            }
        }
        if count == 0 { self.hide(); return; }
        let (vx, vy, vw, vh) = (self.desk.x, self.desk.y, self.desk.w, self.desk.h);
        let (dx1, dy1) = ((vx + vw) as f32, (vy + vh) as f32);
        let raw_x0 = x0.floor().max(vx as f32).min(dx1);
        let raw_y0 = y0.floor().max(vy as f32).min(dy1);
        let raw_x1 = x1.ceil().max(vx as f32).min(dx1);
        let raw_y1 = y1.ceil().max(vy as f32).min(dy1);
        let act_x0 = raw_x0 as i32;
        let act_y0 = raw_y0 as i32;
        let act_x1 = (raw_x1.max(raw_x0)) as i32;
        let act_y1 = (raw_y1.max(raw_y0)) as i32;
        if raw_x1 < raw_x0 || raw_y1 < raw_y0 {
            anomaly(&format!("inverted bounds x={}..{} y={}..{} items={}",
                raw_x0, raw_x1, raw_y0, raw_y1, items.len()));
        }
        let aw = (act_x1 - act_x0).max(1);
        let ah = (act_y1 - act_y0).max(1);

        // 窗口只在装不下活跃图元、或明显过大时调整，带 64px 余量减少抖动
        let mut wx = self.win_x; let mut wy = self.win_y;
        let mut ww = self.win_w; let mut wh = self.win_h;
        let pad = 64;
        let fits = ww > 0 && wh > 0
            && act_x0 >= wx && act_y0 >= wy
            && act_x1 <= wx + ww && act_y1 <= wy + wh;
        let too_big = ww > aw * 3 / 2 + pad * 2 || wh > ah * 3 / 2 + pad * 2;
        let mut full = !fits || too_big;
        if full {
            wx = (act_x0 - pad).max(vx);
            wy = (act_y0 - pad).max(vy);
            ww = (act_x1 + pad).min(vx + vw) - wx;
            wh = (act_y1 + pad).min(vy + vh) - wy;
            let w = ww.max(1) as usize; let h = wh.max(1) as usize;
            self.ensure_dib(w, h);
            if w > self.cap_w || h > self.cap_h { return; }
            self.win_x = wx; self.win_y = wy; self.win_w = ww; self.win_h = wh;
        }
        // 负宽高经 as usize 会符号扩展成 ~2^64，导致分片越界 panic；此处兜死
        if ww <= 0 || wh <= 0 {
            anomaly(&format!("bad window ww={} wh={} x={}..{} y={}..{}",
                ww, wh, act_x0, act_x1, act_y0, act_y1));
            self.hide();
            return;
        }
        let w = ww as usize; let h = wh as usize;
        if w > self.cap_w || h > self.cap_h {
            anomaly(&format!("window exceeds dib {}x{} > {}x{}", w, h, self.cap_w, self.cap_h));
            self.hide();
            return;
        }
        let ix0 = wx; let iy0 = wy;
        let stride = self.cap_w * 4;

        // 脏矩形 = 本帧活跃包围盒 ∪ 上帧包围盒，裁剪到窗口内
        let (dx0, dy0, dx1, dy1) = match self.prev {
            Some((px0, py0, px1, py1)) => (act_x0.min(px0), act_y0.min(py0),
                                           act_x1.max(px1), act_y1.max(py1)),
            None => (act_x0, act_y0, act_x1, act_y1),
        };
        let rx0 = (dx0.max(wx) - wx).max(0) as usize;
        let ry0 = (dy0.max(wy) - wy).max(0) as usize;
        let rx1 = (dx1.min(wx + ww) - wx).max(0).min(w as i32) as usize;
        let ry1 = (dy1.min(wy + wh) - wy).max(0).min(h as i32) as usize;
        if !full && !(rx0 < rx1 && ry0 < ry1) { full = true; }
        self.prev = Some((act_x0, act_y0, act_x1, act_y1));
        drop(map);

        // 按行分片并行清屏 + 光栅化：各线程仅写互斥行区间
        let base = Job {
            buf: self.bits, buf_len: self.cap_w * self.cap_h * 4, stride,
            items: items.as_ptr(), n_items: items.len(),
            x0: ix0, y0: iy0, w, h, rx0, ry0, rx1, ry1, full,
            clip_y0: 0, clip_y1: h,
        };
        let n = if h >= 256 {
            self.pool.as_ref().map(|(_, hs)| hs.len() + 1).unwrap_or(1)
        } else { 1 };
        if n == 1 {
            draw_rows(&base);
        } else {
            let (sh, _) = self.pool.as_ref().unwrap();
            sh.done.store(0, Ordering::Release);
            let step = (h + n - 1) / n;
            for (i, lock) in sh.slots.iter().enumerate() {
                let a = ((i + 1) * step).min(h);
                let b = ((i + 2) * step).min(h);
                let mut j = base;
                j.clip_y0 = a; j.clip_y1 = b;
                *lock.lock().unwrap() = Some(j);
            }
            sh.cv.notify_all();
            let mut main_job = base;
            main_job.clip_y0 = 0; main_job.clip_y1 = step.min(h);
            draw_rows(&main_job);
            while (sh.done.load(Ordering::Acquire) as usize) < sh.slots.len() {
                std::hint::spin_loop();
            }
        }
        let pt = POINT { x: wx, y: wy };
        let sz = SIZE { cx: ww, cy: wh };
        let src = POINT { x: 0, y: 0 };
        let blend = BLENDFUNCTION { blend_op: 0, blend_flags: 0,
            source_constant_alpha: 255, alpha_format: 1 };
        let dirty = RECT { left: rx0 as i32, top: ry0 as i32,
                           right: rx1 as i32, bottom: ry1 as i32 };
        let info = ULWInfo {
            cb_size: size_of::<ULWInfo>() as u32,
            hdc_dst: null_mut(), ppt_dst: &pt, psize: &sz,
            hdc_src: self.dc, ppt_src: &src, cr_key: 0,
            pblend: &blend, dw_flags: ULW_ALPHA,
            prc_dirty: if full { null() } else { &dirty },
        };
        UpdateLayeredWindowIndirect(self.hwnd, &info);
        if !self.shown { ShowWindow(self.hwnd, SW_SHOWNOACTIVATE); self.shown = true; }
        if !MENU_OPEN.load(Ordering::Relaxed) && full { raise_topmost(self.hwnd); }
    }
}

fn worker_loop(sh: Arc<Shared>, idx: usize) {
    loop {
        let job = {
            let mut g = sh.slots[idx].lock().unwrap();
            loop {
                if sh.stop.load(Ordering::Acquire) { return; }
                if let Some(j) = g.take() { break j; }
                g = sh.cv.wait(g).unwrap();
            }
        };
        unsafe { draw_rows(&job); }
        sh.done.fetch_add(1, Ordering::Release);
    }
}

unsafe fn draw_rows(job: &Job) {
    let mut j = *job;
    if j.buf.is_null() || j.buf_len == 0 || j.stride == 0 { return; }
    let max_rows = j.buf_len / j.stride;
    j.h = j.h.min(max_rows);
    j.w = j.w.min(j.buf_len / 4);
    j.clip_y0 = j.clip_y0.min(j.h);
    j.clip_y1 = j.clip_y1.min(j.h).max(j.clip_y0);
    j.ry0 = j.ry0.min(j.h);
    j.ry1 = j.ry1.min(j.h).max(j.ry0);
    j.rx0 = j.rx0.min(j.w);
    j.rx1 = j.rx1.min(j.w).max(j.rx0);
    let map = sprites().read().unwrap_or_else(|e| e.into_inner());
    let buf = std::slice::from_raw_parts_mut(j.buf, j.buf_len);
    let cy0 = j.clip_y0.max(j.ry0).min(j.clip_y1);
    let cy1 = j.clip_y1.min(j.ry1).max(cy0);
    if j.full {
        for y in j.clip_y0..j.clip_y1 {
            let a = y * j.stride;
            buf[a..(a + j.w * 4).min(j.buf_len)].fill(0);
        }
    } else if j.rx0 < j.rx1 && cy0 < cy1 {
        for y in cy0..cy1 {
            let a = (y * j.stride + j.rx0 * 4).min(j.buf_len);
            let b = (y * j.stride + j.rx1 * 4).min(j.buf_len);
            buf[a..b].fill(0);
        }
    }
    if j.n_items == 0 || j.items.is_null() { return; }
    let items = std::slice::from_raw_parts(j.items, j.n_items);
    for it in items {
        if it.alpha <= 0.005 { continue; }
        let Some(b) = item_bounds(it, &map) else { continue; };
        let by0 = ((b.1 - j.y0 as f32).floor().max(0.0) as usize)
            .max(j.clip_y0).min(j.h);
        let by1 = ((b.3 - j.y0 as f32).ceil().min(j.h as f32) as usize)
            .min(j.clip_y1).max(by0);
        if by0 >= by1 { continue; }
        let a = it.alpha.min(1.0);
        let rgb = [it.color & 0xFF, (it.color >> 8) & 0xFF, (it.color >> 16) & 0xFF];
        match it.kind {
            0 => draw_ellipse(buf, j.stride, j.x0, j.y0, j.w, j.h,
                              it.x, it.y, it.r, None, a, rgb, by0, by1),
            1 => draw_ellipse(buf, j.stride, j.x0, j.y0, j.w, j.h,
                              it.x, it.y, it.r,
                              Some(if it.w > 0.0 { it.w } else { 2.4 }), a, rgb, by0, by1),
            2 => draw_line(buf, j.stride, j.x0, j.y0, j.w, j.h,
                           it.x, it.y, it.x2, it.y2,
                           if it.w > 0.0 { it.w } else { 1.2 }, a, rgb, by0, by1),
            3 => {
                if let Some(sp) = map.get(&it.sprite) {
                    let size = if it.r > 1.0 { it.r } else { 24.0 };
                    let dh = size;
                    let dw = sp.w as f32 * (size / sp.h as f32);
                    draw_sprite(buf, j.stride, j.x0, j.y0, j.w, j.h, it.x, it.y,
                                dw, dh, it.angle, a, sp, (it.color % 6) as usize, by0, by1);
                }
            }
            _ => {}
        }
    }
}

fn item_bounds(it: &FxItem, map: &HashMap<u32, Sprite>) -> Option<(f32, f32, f32, f32)> {
    let b = match it.kind {
        0 => { let h = it.r + 2.0; (it.x - h, it.y - h, it.x + h, it.y + h) }
        1 => { let h = it.r + it.w * 0.5 + 2.0; (it.x - h, it.y - h, it.x + h, it.y + h) }
        2 => {
            let p = it.w * 0.5 + 2.0;
            (it.x.min(it.x2) - p, it.y.min(it.y2) - p,
             it.x.max(it.x2) + p, it.y.max(it.y2) + p)
        }
        3 => {
            let sp = map.get(&it.sprite)?;
            let size = if it.r > 1.0 { it.r } else { 24.0 };
            let dw = sp.w as f32 * (size / sp.h as f32);
            let (hx, hy) = sprite_half(dw, size, it.angle);
            (it.x - hx, it.y - hy, it.x + hx, it.y + hy)
        }
        _ => return None,
    };
    if !(b.0.is_finite() && b.1.is_finite() && b.2.is_finite() && b.3.is_finite())
        || b.2 < b.0 || b.3 < b.1 {
        anomaly(&format!("bad item kind={} r={} w={} x={} y={} bounds={:?}",
            it.kind, it.r, it.w, it.x, it.y, b));
        return None;
    }
    Some(b)
}

#[inline]
fn blend(buf: &mut [u8], o: usize, r: u32, g: u32, b: u32, a: u32) {
    // DIB 为预乘 BGRA：buf[o]=B, buf[o+1]=G, buf[o+2]=R, buf[o+3]=A
    if a == 0 { return; }
    if buf[o + 3] == 0 {
        buf[o] = b as u8; buf[o + 1] = g as u8;
        buf[o + 2] = r as u8; buf[o + 3] = a as u8;
        return;
    }
    let ia = 255 - a;
    buf[o]     = (b + ((buf[o] as u32 * ia + 128) >> 8)).min(255) as u8;
    buf[o + 1] = (g + ((buf[o + 1] as u32 * ia + 128) >> 8)).min(255) as u8;
    buf[o + 2] = (r + ((buf[o + 2] as u32 * ia + 128) >> 8)).min(255) as u8;
    buf[o + 3] = (a + ((buf[o + 3] as u32 * ia + 128) >> 8)).min(255) as u8;
}

#[inline]
unsafe fn blend_unchecked(buf: &mut [u8], o: usize, r: u32, g: u32, b: u32, a: u32) {
    if *buf.get_unchecked(o + 3) == 0 {
        *buf.get_unchecked_mut(o) = b as u8;
        *buf.get_unchecked_mut(o + 1) = g as u8;
        *buf.get_unchecked_mut(o + 2) = r as u8;
        *buf.get_unchecked_mut(o + 3) = a as u8;
        return;
    }
    let ia = 255 - a;
    *buf.get_unchecked_mut(o) = (b + ((*buf.get_unchecked(o) as u32 * ia + 128) >> 8)).min(255) as u8;
    *buf.get_unchecked_mut(o + 1) = (g + ((*buf.get_unchecked(o + 1) as u32 * ia + 128) >> 8)).min(255) as u8;
    *buf.get_unchecked_mut(o + 2) = (r + ((*buf.get_unchecked(o + 2) as u32 * ia + 128) >> 8)).min(255) as u8;
    *buf.get_unchecked_mut(o + 3) = (a + ((*buf.get_unchecked(o + 3) as u32 * ia + 128) >> 8)).min(255) as u8;
}

/// 旋转矩形半宽/半高：比外接正方形紧最多 2 倍（小角度时）
#[inline]
fn sprite_half(dw: f32, dh: f32, angle: f32) -> (f32, f32) {
    let rad = angle * std::f32::consts::PI / 180.0;
    let (c, s) = (rad.cos().abs(), rad.sin().abs());
    (dw * 0.5 * c + dh * 0.5 * s + 1.5, dw * 0.5 * s + dh * 0.5 * c + 1.5)
}

#[allow(clippy::too_many_arguments)]
fn draw_ellipse(buf: &mut [u8], stride: usize, x0: i32, y0: i32, w: usize, h: usize,
                cx: f32, cy: f32, r: f32, stroke: Option<f32>, alpha: f32, rgb: [u32; 3],
                ry0: usize, ry1: usize) {
    if r <= 0.0 || alpha <= 0.005 { return; }
    let sw = stroke.unwrap_or(0.0);
    let outer = r + sw * 0.5 + 1.5;
    let px0 = ((cx - outer - x0 as f32).floor().max(0.0)) as usize;
    let px1 = ((cx + outer - x0 as f32).ceil().min(w as f32)) as usize;
    let py0 = ((cy - outer - y0 as f32).floor().max(0.0) as usize).max(ry0);
    let py1 = ((cy + outer - y0 as f32).ceil().min(h as f32) as usize).min(ry1);
    let scale = alpha * 255.0;
    let in2 = if stroke.is_none() { (r - 0.5).max(0.0).powi(2) } else { (r - sw * 0.5 - 0.5).max(0.0).powi(2) };
    let out2 = (r + sw * 0.5 + 0.5).powi(2);
    let solid = stroke.is_none();
    for y in py0..py1 {
        let dy = (y0 as f32 + y as f32 + 0.5) - cy;
        let row = y * stride;
        for x in px0..px1 {
            let dx = (x0 as f32 + x as f32 + 0.5) - cx;
            let d2 = dx * dx + dy * dy;
            if d2 >= out2 || (!solid && d2 <= in2) { continue; }
            let cov = if solid && d2 <= in2 {
                1.0
            } else {
                let dist = d2.sqrt();
                if solid { r + 0.5 - dist } else { sw * 0.5 + 0.5 - (dist - r).abs() }
            };
            if cov <= 0.003 { continue; }
            let sa = ((cov.min(1.0) * scale) as u32).min(255);
            let o = row + x * 4;
            blend(buf, o, rgb[0] * sa / 255, rgb[1] * sa / 255, rgb[2] * sa / 255, sa);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_line(buf: &mut [u8], stride: usize, x0: i32, y0: i32, w: usize, h: usize,
             x1: f32, y1: f32, x2: f32, y2: f32, sw: f32, alpha: f32, rgb: [u32; 3],
             ry0: usize, ry1: usize) {
    if alpha <= 0.005 { return; }
    let vx = x2 - x1; let vy = y2 - y1;
    let len2 = vx * vx + vy * vy;
    let pad = sw * 0.5 + 1.5;
    let px0 = ((x1.min(x2) - pad - x0 as f32).floor().max(0.0)) as usize;
    let px1 = ((x1.max(x2) + pad - x0 as f32).ceil().min(w as f32)) as usize;
    let py0 = ((y1.min(y2) - pad - y0 as f32).floor().max(0.0) as usize).max(ry0);
    let py1 = ((y1.max(y2) + pad - y0 as f32).ceil().min(h as f32) as usize).min(ry1);
    let scale = alpha * 255.0;
    let len = len2.sqrt();
    let pad = sw * 0.5 + 0.5;
    let pad2 = pad * pad;
    let ox = x0 as f32;
    let oy = y0 as f32;
    for y in py0..py1 {
        let py = oy + y as f32 + 0.5;
        // 逐行求可能覆盖的 x 区间：无限直线带 ∪ 两端圆帽，跳过大片空白
        let mut lo = px1;
        let mut hi = px0;
        if vy.abs() > 0.001 && len2 > 0.0001 {
            let c = (sw * 0.5 + 1.5) * len / vy.abs();
            let xc = x1 + (py - y1) * vx / vy;
            let a = ((xc - c - ox).floor().max(0.0)) as usize;
            let b = ((xc + c - ox).ceil().min(w as f32)) as usize;
            lo = lo.min(a); hi = hi.max(b);
        }
        if (py - y1).abs() <= pad {
            let a = ((x1 - pad - ox).floor().max(0.0)) as usize;
            let b = ((x1 + pad - ox).ceil().min(w as f32)) as usize;
            lo = lo.min(a); hi = hi.max(b);
        }
        if (py - y2).abs() <= pad {
            let a = ((x2 - pad - ox).floor().max(0.0)) as usize;
            let b = ((x2 + pad - ox).ceil().min(w as f32)) as usize;
            lo = lo.min(a); hi = hi.max(b);
        }
        if lo >= hi { continue; }
        let row = y * stride;
        for x in lo..hi {
            let px = ox + x as f32 + 0.5;
            let t = if len2 > 0.0001 { (((px - x1) * vx + (py - y1) * vy) / len2).clamp(0.0, 1.0) }
                    else { 0.0 };
            let dx = px - (x1 + t * vx);
            let dy = py - (y1 + t * vy);
            let d2 = dx * dx + dy * dy;
            if d2 >= pad2 { continue; }
            let cov = pad - d2.sqrt();
            if cov <= 0.003 { continue; }
            let sa = ((cov.min(1.0) * scale) as u32).min(255);
            let o = row + x * 4;
            blend(buf, o, rgb[0] * sa / 255, rgb[1] * sa / 255, rgb[2] * sa / 255, sa);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_sprite(buf: &mut [u8], stride: usize, x0: i32, y0: i32, w: usize, h: usize,
               cx: f32, cy: f32, dw: f32, dh: f32, angle: f32, alpha: f32,
               sp: &Sprite, perm: usize, ry0: usize, ry1: usize) {
    if alpha <= 0.005 || dw <= 0.0 || dh <= 0.0 { return; }
    let rad = angle * std::f32::consts::PI / 180.0;
    let (cos, sin) = (rad.cos(), rad.sin());
    let (hx, hy) = sprite_half(dw, dh, angle);
    let px0 = ((cx - hx - x0 as f32).floor().max(0.0)) as usize;
    let px1 = ((cx + hx - x0 as f32).ceil().min(w as f32)) as usize;
    let py0 = ((cy - hy - y0 as f32).floor().max(0.0) as usize).max(ry0);
    let py1 = ((cy + hy - y0 as f32).ceil().min(h as f32) as usize).min(ry1);
    // 选最接近目标高度的 mip（允许 ≤1.39× 放大，杜绝高倍过采样）
    let mut mw = sp.w; let mut mh = sp.h;
    let mut src = sp.bgra.as_slice();
    for (w, h, data) in &sp.mips {
        if *h as f32 >= dh * 0.72 { mw = *w; mh = *h; src = data.as_slice(); }
        else { break; }
    }
    let sw = mw as f32; let sh = mh as f32;
    let sx = sw / dw; let sy = sh / dh;
    // 16.16 定点步进 + 最近邻：内层无浮点、无除法、单次取样
    let sxi = (sx * 65536.0) as i64;
    let syi = (sy * 65536.0) as i64;
    let ci = (cos * 65536.0) as i64;
    let si = (sin * 65536.0) as i64;
    let du_dx = (ci * sxi) >> 16;
    let dv_dx = (-si * syi) >> 16;
    let du_dy = (si * sxi) >> 16;
    let dv_dy = (ci * syi) >> 16;
    // 起点是裁剪后的首像素 (x0+px0, y0+py0)，否则窗口原点偏移会让采样整体越界
    let dx0 = x0 as f32 + px0 as f32 + 0.5 - cx;
    let dy0 = y0 as f32 + py0 as f32 + 0.5 - cy;
    let u_base = ((dx0 * cos + dy0 * sin) * sx + sw * 0.5 - 0.5) * 65536.0;
    let v_base = ((-dx0 * sin + dy0 * cos) * sy + sh * 0.5 - 0.5) * 65536.0;
    let af = (alpha * 256.0) as u32;
    let opaque = af >= 256;
    let p = CHANNEL_PERMS[perm];
    let mut u_row = u_base as i64;
    let mut v_row = v_base as i64;
    let buf_len = buf.len();
    let src_len = src.len();
    for y in py0..py1 {
        let mut uu = u_row; let mut vv = v_row;
        let row = y * stride;
        for x in px0..px1 {
            let ix = uu >> 16; let iy = vv >> 16;
            if (ix as usize) < mw && (iy as usize) < mh {
                let si = ((iy as usize) * mw + (ix as usize)) * 4;
                debug_assert!(si + 3 < src_len);
                let s = unsafe { src.get_unchecked(si..si + 4) };
                if s[3] > 0 {
                    let (rr, gg, bb, aa) = if opaque {
                        (s[p[0]] as u32, s[p[1]] as u32, s[p[2]] as u32, s[3] as u32)
                    } else {
                        ((s[p[0]] as u32 * af) >> 8, (s[p[1]] as u32 * af) >> 8,
                         (s[p[2]] as u32 * af) >> 8, (s[3] as u32 * af) >> 8)
                    };
                    if aa > 0 {
                        let o = row + x * 4;
                        debug_assert!(o + 3 < buf_len);
                        unsafe { blend_unchecked(buf, o, rr, gg, bb, aa); }
                    }
                }
            }
            uu += du_dx; vv += dv_dx;
        }
        u_row += du_dy; v_row += dv_dy;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 复现 V5.41 crash.log 中 wh=-2123 导致的越界分片
    #[test]
    fn draw_rows_clamps_corrupt_job() {
        let mut buf = vec![0u8; 512 * 128 * 4];
        let bad_h = usize::MAX - 2123;
        let step = (bad_h + 6) / 7;
        let job = Job {
            buf: buf.as_mut_ptr(), buf_len: buf.len(), stride: 512 * 4,
            items: std::ptr::null(), n_items: 0,
            x0: 0, y0: 0, w: 183, h: bad_h,
            rx0: 0, ry0: 0, rx1: 183, ry1: bad_h,
            full: true, clip_y0: step, clip_y1: bad_h,
        };
        unsafe { draw_rows(&job); }
    }

    #[test]
    fn item_bounds_rejects_bad_values() {
        let map = HashMap::new();
        let bad = [
            FxItem { kind: 0, x: 10.0, y: 10.0, x2: 0.0, y2: 0.0, r: -1127.0, w: 0.0, angle: 0.0, alpha: 1.0, color: 0, sprite: 0 },
            FxItem { kind: 0, x: f32::NAN, y: 10.0, x2: 0.0, y2: 0.0, r: 5.0, w: 0.0, angle: 0.0, alpha: 1.0, color: 0, sprite: 0 },
        ];
        for it in &bad { assert!(item_bounds(it, &map).is_none()); }
    }
}
