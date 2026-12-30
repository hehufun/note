//! 5.4 矢量彩色 emoji 光栅化：仅 DWrite 分色层 + 软件预乘 BGRA 合成
//! 不使用 D2D / D3D / WinRT，不加载 GPU 驱动；按当前显示尺寸档矢量出图，4K 无损。

use crate::*;

#[repr(C)]
struct Guid { d1: u32, d2: u16, d3: u16, d4: [u8; 8] }
const IID_IDWRITE_FACTORY2: Guid = Guid {
    d1: 0x0439fc60, d2: 0xca44, d3: 0x4994,
    d4: [0x8d, 0xee, 0x3a, 0x9a, 0xf7, 0xb7, 0x32, 0xec],
};

#[link(name = "dwrite")]
extern "system" {
    fn DWriteCreateFactory(factory_type: u32, riid: *const Guid, factory: *mut *mut c_void) -> i32;
}
#[link(name = "kernel32")]
extern "system" {
    fn GetWindowsDirectoryW(buf: *mut u16, size: u32) -> u32;
}

type FnRelease = unsafe extern "system" fn(*mut c_void) -> u32;
type FnCreateFontFileRef = unsafe extern "system" fn(*mut c_void, *const u16, *const c_void, *mut *mut c_void) -> i32;
type FnCreateFontFace = unsafe extern "system" fn(*mut c_void, u32, u32, *const *mut c_void, u32, u32, *mut *mut c_void) -> i32;
type FnGetGlyphIndices = unsafe extern "system" fn(*mut c_void, *const u32, u32, *mut u16) -> i32;
type FnCreateAnalysis = unsafe extern "system" fn(*mut c_void, *const DwriteGlyphRun, f32, *const DwriteMatrix,
                                                   u32, u32, f32, f32, *mut *mut c_void) -> i32;
type FnGetBounds = unsafe extern "system" fn(*mut c_void, u32, *mut RECT) -> i32;
type FnCreateAlpha = unsafe extern "system" fn(*mut c_void, u32, *const RECT, *mut u8, u32) -> i32;
type FnTranslateColor = unsafe extern "system" fn(*mut c_void, f32, f32, *const DwriteGlyphRun,
                                                  *const c_void, u32, *const DwriteMatrix,
                                                  u32, *mut *mut c_void) -> i32;
type FnMoveNext = unsafe extern "system" fn(*mut c_void, *mut i32) -> i32;
type FnGetCurrentRun = unsafe extern "system" fn(*mut c_void, *mut *const DwriteColorRun) -> i32;

#[repr(C)]
#[derive(Clone, Copy)]
struct DwriteMatrix { m11: f32, m12: f32, m21: f32, m22: f32, dx: f32, dy: f32 }
const IDENTITY: DwriteMatrix = DwriteMatrix { m11: 1.0, m12: 0.0, m21: 0.0, m22: 1.0, dx: 0.0, dy: 0.0 };

#[repr(C)]
struct DwriteGlyphRun {
    font_face: *mut c_void,
    font_em_size: f32,
    glyph_count: u32,
    glyph_indices: *const u16,
    glyph_advances: *const f32,
    glyph_offsets: *const c_void,
    is_sideways: i32,
    bidi_level: u32,
}

#[repr(C)]
struct DwriteColorRun {
    glyph_run: DwriteGlyphRun,
    description: *const c_void,
    origin_x: f32,
    origin_y: f32,
    color: [f32; 4],
    palette_index: u16,
}

// vtable 绝对槽位（Windows SDK dwrite.h / dwrite_2.h）
const VT_RELEASE: usize = 2;
const VT_FACTORY_CREATE_FILE: usize = 7;
const VT_FACTORY_CREATE_FACE: usize = 9;
const VT_FACTORY_CREATE_ANALYSIS: usize = 23;
const VT_FACTORY_TRANSLATE_COLOR: usize = 28;
const VT_FACE_GLYPH_INDICES: usize = 11;
const VT_ANALYSIS_BOUNDS: usize = 3;
const VT_ANALYSIS_ALPHA: usize = 4;
const VT_ENUM_NEXT: usize = 3;
const VT_ENUM_CURRENT: usize = 4;

#[inline]
unsafe fn vt<T: Copy>(obj: *mut c_void, slot: usize) -> T {
    let table = *(obj as *const *const *const c_void);
    std::mem::transmute_copy::<*const c_void, T>(&(*table.add(slot)))
}
#[inline]
unsafe fn release(obj: *mut c_void) {
    if !obj.is_null() { let f: FnRelease = vt(obj, VT_RELEASE); f(obj); }
}

pub struct DwriteEmoji {
    fac: *mut c_void,
    face: *mut c_void,
}

impl DwriteEmoji {
    pub unsafe fn new() -> Option<Self> {
        let mut fac = null_mut();
        if DWriteCreateFactory(1, &IID_IDWRITE_FACTORY2, &mut fac) != 0 || fac.is_null() {
            return None;
        }
        let mut dir = [0u16; 260];
        let n = GetWindowsDirectoryW(dir.as_mut_ptr(), 260) as usize;
        if n == 0 || n >= 250 { release(fac); return None; }
        let mut path: Vec<u16> = dir[..n].to_vec();
        path.extend("\\Fonts\\seguiemj.ttf\0".encode_utf16());

        let mut ff = null_mut();
        let create_file: FnCreateFontFileRef = vt(fac, VT_FACTORY_CREATE_FILE);
        let hr_f = create_file(fac, path.as_ptr(), null(), &mut ff);
        if hr_f != 0 || ff.is_null() {
            release(fac); return None;
        }
        let files = [ff];
        let mut face = null_mut();
        let create_face: FnCreateFontFace = vt(fac, VT_FACTORY_CREATE_FACE);
        let hr = create_face(fac, 1, 1, files.as_ptr(), 0, 0, &mut face);
        release(ff);
        if hr != 0 || face.is_null() { release(fac); return None; }
        Some(Self { fac, face })
    }

    /// 按给定 em 尺寸矢量渲染一枚彩色 emoji，返回紧裁剪的预乘 BGRA
    pub unsafe fn render(&self, ch: &str, em: f32) -> Option<EmojiSprite> {
        let codepoints: Vec<u32> = ch.chars().map(|c| c as u32).collect();
        if codepoints.is_empty() { return None; }
        let mut gid = [0u16; 1];
        let glyph_indices: FnGetGlyphIndices = vt(self.face, VT_FACE_GLYPH_INDICES);
        let hr_gid = glyph_indices(self.face, codepoints.as_ptr(), codepoints.len() as u32, gid.as_mut_ptr());
        if hr_gid != 0 || gid[0] == 0 {
            return None;
        }
        let run = DwriteGlyphRun {
            font_face: self.face, font_em_size: em, glyph_count: 1,
            glyph_indices: gid.as_ptr(), glyph_advances: null(), glyph_offsets: null(),
            is_sideways: 0, bidi_level: 0,
        };

        let create_analysis: FnCreateAnalysis = vt(self.fac, VT_FACTORY_CREATE_ANALYSIS);
        let mut mats: Vec<([f32; 4], RECT, Vec<u8>)> = Vec::new();
        let mut en = null_mut();
        let translate: FnTranslateColor = vt(self.fac, VT_FACTORY_TRANSLATE_COLOR);
        let hr = translate(self.fac, 0.0, 0.0, &run, null(), 0, &IDENTITY, 0, &mut en);
        if hr == 0 && !en.is_null() {
            let next: FnMoveNext = vt(en, VT_ENUM_NEXT);
            let current: FnGetCurrentRun = vt(en, VT_ENUM_CURRENT);
            loop {
                let mut has = 0;
                let hr_next = next(en, &mut has);
                if hr_next != 0 || has == 0 { break; }
                let mut cr_ptr = null();
                let hr_cur = current(en, &mut cr_ptr);
                if hr_cur != 0 || cr_ptr.is_null() { continue; }
                let cr = &*cr_ptr;
                if let Some(layer) = self.layer(&create_analysis, &cr.glyph_run,
                                                cr.origin_x, cr.origin_y,
                                                if cr.palette_index == 0xFFFF { [1.0; 4] } else { cr.color }) {
                    mats.push(layer);
                }
            }
            release(en);
        }
        if mats.is_empty() {
            // 单色回退：字体无 COLR 层时按白色字形渲染
            if let Some(layer) = self.layer(&create_analysis, &run, 0.0, 0.0, [1.0; 4]) {
                mats.push(layer);
            }
        }
        if mats.is_empty() { return None; }

        let (mut x0, mut y0) = (i32::MAX, i32::MAX);
        let (mut x1, mut y1) = (i32::MIN, i32::MIN);
        for (_, b, _) in &mats {
            x0 = x0.min(b.left); y0 = y0.min(b.top);
            x1 = x1.max(b.right); y1 = y1.max(b.bottom);
        }
        let pad = 4;
        let w = (x1 - x0 + pad * 2).max(1) as usize;
        let h = (y1 - y0 + pad * 2).max(1) as usize;
        let mut bgra = vec![0u8; w * h * 4];
        for (col, b, alpha) in &mats {
            let bw = (b.right - b.left).max(0) as usize;
            let bh = (b.bottom - b.top).max(0) as usize;
            if bw == 0 || bh == 0 { continue; }
            let (ox, oy) = ((b.left - x0 + pad) as usize, (b.top - y0 + pad) as usize);
            let (r, g, bl, ca) = (col[0], col[1], col[2], col[3]);
            for y in 0..bh.min(h.saturating_sub(oy)) {
                for x in 0..bw.min(w.saturating_sub(ox)) {
                    let cov = ((alpha[(y * bw + x) * 3] as u32
                              + alpha[(y * bw + x) * 3 + 1] as u32
                              + alpha[(y * bw + x) * 3 + 2] as u32) / 3) as f32;
                    if cov <= 0.0 { continue; }
                    let a = cov * ca;
                    let ia = 1.0 - a / 255.0;
                    let o = ((oy + y) * w + (ox + x)) * 4;
                    bgra[o]     = (bl * a + bgra[o] as f32 * ia + 0.5) as u8;
                    bgra[o + 1] = (g  * a + bgra[o + 1] as f32 * ia + 0.5) as u8;
                    bgra[o + 2] = (r  * a + bgra[o + 2] as f32 * ia + 0.5) as u8;
                    bgra[o + 3] = (a  + bgra[o + 3] as f32 * ia + 0.5).min(255.0) as u8;
                }
            }
        }
        Some(EmojiSprite { data: bgra, w, h })
    }

    unsafe fn layer(&self, create_analysis: &FnCreateAnalysis, run: &DwriteGlyphRun,
                    ox: f32, oy: f32, color: [f32; 4]) -> Option<([f32; 4], RECT, Vec<u8>)> {
        let mut an = null_mut();
        let hr_a = create_analysis(self.fac, run, 1.0, &IDENTITY, 4, 0, ox, oy, &mut an);
        if hr_a != 0 || an.is_null() {
            return None;
        }
        let get_bounds: FnGetBounds = vt(an, VT_ANALYSIS_BOUNDS);
        let create_alpha: FnCreateAlpha = vt(an, VT_ANALYSIS_ALPHA);
        let mut b: RECT = zeroed();
        let mut out = None;
        let hr_b = get_bounds(an, 1, &mut b);
        if hr_b == 0 {
            let w = (b.right - b.left).max(0) as usize;
            let h = (b.bottom - b.top).max(0) as usize;
            if w > 0 && h > 0 {
                let mut alpha = vec![0u8; w * h * 3];
                let hr_c = create_alpha(an, 1, &b, alpha.as_mut_ptr(), alpha.len() as u32);
                if hr_c == 0 {
                    out = Some((color, b, alpha));
                }
            }
        }
        release(an);
        out
    }
}

impl Drop for DwriteEmoji {
    fn drop(&mut self) {
        unsafe { release(self.face); release(self.fac); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn renders_colored_emoji() {
        unsafe {
            let dw = DwriteEmoji::new().expect("DWrite factory/font");
            for ch in ["🔥", "😀", "🎉"] {
                let sp = dw.render(ch, 96.0).expect("render emoji");
                let mut colored = 0;
                for i in (0..sp.data.len()).step_by(4) {
                    let (b, _g, r, a) = (sp.data[i], sp.data[i+1], sp.data[i+2], sp.data[i+3]);
                    if a > 32 && (r as i32 - b as i32).abs() > 20 { colored += 1; }
                }
                println!("{} {}x{} colored_px={}", ch, sp.w, sp.h, colored);
                assert!(sp.w > 10 && sp.h > 10 && colored > 100, "emoji must be colored");
            }
        }
    }
}
