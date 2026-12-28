#include "composition.h"

#include <windows.h>
#include <d3d11.h>
#include <dxgi.h>
#include <d2d1_2.h>
#include <unknwn.h>
#include <winrt/base.h>
#include <winrt/Windows.Foundation.h>
#include <winrt/Windows.Foundation.Collections.h>
#include <winrt/Windows.Foundation.Numerics.h>
#include <winrt/Windows.Graphics.DirectX.h>
#include <winrt/Windows.Graphics.DirectX.Direct3D11.h>
#include <winrt/Windows.UI.Composition.h>
#include <winrt/Windows.UI.Composition.Desktop.h>
#include <roapi.h>
#include <DispatcherQueue.h>
#include <winrt/Windows.System.h>
#include <windows.ui.composition.interop.h>
#include <windows.graphics.directx.direct3d11.interop.h>

#include <cmath>
#include <cstdio>
#include <string>
#include <unordered_map>
#include <vector>

using namespace winrt;
using namespace winrt::Windows::Foundation;
using namespace winrt::Windows::Foundation::Numerics;
using namespace winrt::Windows::Graphics::DirectX;
using namespace winrt::Windows::Graphics::DirectX::Direct3D11;
using namespace winrt::Windows::UI::Composition;
using namespace winrt::Windows::UI::Composition::Desktop;
using winrt::Windows::UI::Color;

static winrt::Windows::System::DispatcherQueueController g_dq{ nullptr };
static winrt::Windows::System::DispatcherQueue g_queue{ nullptr };
static Compositor g_comp{ nullptr };
static ContainerVisual g_root{ nullptr };
static DesktopWindowTarget g_target{ nullptr };
static CompositionGraphicsDevice g_gfx{ nullptr };
static int g_desk_x = 0, g_desk_y = 0;
static bool g_sw = false; // WARP 软件渲染：主循环降帧以减轻鼠标/DWM 负担

struct Sprite {
    CompositionSurfaceBrush brush{ nullptr };
    float w = 0, h = 0;
};
static std::unordered_map<uint32_t, Sprite> g_sprites;

// 池化 visual + 属性缓存：只向 DWM 提交真正变化的属性
template <typename T>
struct Slot {
    T visual{ nullptr };
    bool visible = false;
    float opacity = -1.0f;
};
struct CircleSlot : Slot<ShapeVisual> {
    CompositionSpriteShape shape{ nullptr };
    CompositionEllipseGeometry geo{ nullptr };
    CompositionColorBrush brush{ nullptr };
    float radius = -1.0f, center = -1.0f, thickness = -1.0f;
    uint32_t color = 0xFFFFFFFF;
};
struct LineSlot : Slot<ShapeVisual> {
    CompositionSpriteShape shape{ nullptr };
    CompositionLineGeometry geo{ nullptr };
    CompositionColorBrush brush{ nullptr };
    float thickness = -1.0f;
    uint32_t color = 0xFFFFFFFF;
};
struct EmojiSlot : Slot<SpriteVisual> {
    uint32_t sprite_id = 0xFFFFFFFF;
    float w = -1.0f, h = -1.0f, cp_x = -1.0f, cp_y = -1.0f, angle = -1000.0f;
};

static std::vector<CircleSlot> g_fill_pool;
static std::vector<CircleSlot> g_stroke_pool;
static std::vector<LineSlot> g_line_pool;
static std::vector<EmojiSlot> g_emoji_pool;

static inline Color make_color(uint32_t rgb) {
    return Color{ 255, (uint8_t)(rgb & 0xFF), (uint8_t)((rgb >> 8) & 0xFF), (uint8_t)((rgb >> 16) & 0xFF) };
}
template <typename S>
static inline void set_visible(S& s, bool v) {
    if (s.visible == v) return;
    s.visible = v;
    s.visual.IsVisible(v);
}
template <typename S>
static inline void set_opacity(S& s, float a) {
    if (s.opacity == a) return;
    s.opacity = a;
    s.visual.Opacity(a);
}

static void hide_all() {
    for (auto& s : g_fill_pool) { set_visible(s, false); }
    for (auto& s : g_stroke_pool) { set_visible(s, false); }
    for (auto& s : g_line_pool) { set_visible(s, false); }
    for (auto& s : g_emoji_pool) { set_visible(s, false); }
}

// 只隐藏超出本帧需求数量的尾部槽位，活跃槽位不重复提交可见性
static void sync_visible(size_t n_fill, size_t n_stroke, size_t n_line, size_t n_emoji) {
    for (size_t i = n_fill; i < g_fill_pool.size(); i++) set_visible(g_fill_pool[i], false);
    for (size_t i = n_stroke; i < g_stroke_pool.size(); i++) set_visible(g_stroke_pool[i], false);
    for (size_t i = n_line; i < g_line_pool.size(); i++) set_visible(g_line_pool[i], false);
    for (size_t i = n_emoji; i < g_emoji_pool.size(); i++) set_visible(g_emoji_pool[i], false);
    for (size_t i = 0; i < n_fill; i++) set_visible(g_fill_pool[i], true);
    for (size_t i = 0; i < n_stroke; i++) set_visible(g_stroke_pool[i], true);
    for (size_t i = 0; i < n_line; i++) set_visible(g_line_pool[i], true);
    for (size_t i = 0; i < n_emoji; i++) set_visible(g_emoji_pool[i], true);
}

static void ensure_pool(std::vector<CircleSlot>& pool, size_t n, bool stroke) {
    while (pool.size() < n) {
        CircleSlot s;
        s.visual = g_comp.CreateShapeVisual();
        s.visual.IsVisible(false);
        s.geo = g_comp.CreateEllipseGeometry();
        s.brush = g_comp.CreateColorBrush();
        s.shape = g_comp.CreateSpriteShape();
        s.shape.Geometry(s.geo);
        if (stroke) { s.shape.StrokeBrush(s.brush); }
        else { s.shape.FillBrush(s.brush); }
        s.visual.Shapes().Append(s.shape);
        g_root.Children().InsertAtTop(s.visual);
        pool.push_back(std::move(s));
    }
}

static void ensure_lines(size_t n) {
    while (g_line_pool.size() < n) {
        LineSlot s;
        s.visual = g_comp.CreateShapeVisual();
        s.visual.IsVisible(false);
        s.geo = g_comp.CreateLineGeometry();
        s.brush = g_comp.CreateColorBrush();
        s.shape = g_comp.CreateSpriteShape();
        s.shape.Geometry(s.geo);
        s.shape.StrokeBrush(s.brush);
        s.visual.Shapes().Append(s.shape);
        g_root.Children().InsertAtTop(s.visual);
        g_line_pool.push_back(std::move(s));
    }
}

static void ensure_emoji(std::vector<EmojiSlot>& pool, size_t n) {
    while (pool.size() < n) {
        EmojiSlot s;
        s.visual = g_comp.CreateSpriteVisual();
        s.visual.IsVisible(false);
        g_root.Children().InsertAtTop(s.visual);
        pool.push_back(std::move(s));
    }
}

extern "C" int fx_comp_init(void* hwnd, int desk_x, int desk_y, int desk_w, int desk_h) {
    try {
        g_desk_x = desk_x; g_desk_y = desk_y;
        DispatcherQueueOptions opts{ sizeof(opts), DQTYPE_THREAD_CURRENT, DQTAT_COM_ASTA };
        if (FAILED(CreateDispatcherQueueController(opts,
            reinterpret_cast<ABI::Windows::System::IDispatcherQueueController**>(winrt::put_abi(g_dq))))) return 0;
        g_comp = Compositor();
        com_ptr<ABI::Windows::UI::Composition::Desktop::ICompositorDesktopInterop> desktop;
        g_comp.as(desktop);
        if (!desktop) return 0;
        ABI::Windows::UI::Composition::Desktop::IDesktopWindowTarget* raw_target = nullptr;
        HRESULT hrt = desktop->CreateDesktopWindowTarget((HWND)hwnd, FALSE, &raw_target);
        if (FAILED(hrt) || !raw_target) return 0;
        g_target = DesktopWindowTarget{ raw_target, take_ownership_from_abi };

        g_queue = g_dq.DispatcherQueue();
        g_root = g_comp.CreateContainerVisual();
        g_root.Size(float2{ (float)desk_w, (float)desk_h });
        g_root.RelativeSizeAdjustment(float2{ 1.0f, 1.0f });
        g_target.Root(g_root);

        com_ptr<ID3D11Device> d3d;
        UINT flags = D3D11_CREATE_DEVICE_BGRA_SUPPORT;
        HRESULT hr = D3D11CreateDevice(nullptr, D3D_DRIVER_TYPE_HARDWARE, nullptr, flags,
                                       nullptr, 0, D3D11_SDK_VERSION, d3d.put(), nullptr, nullptr);
        if (FAILED(hr) || !d3d) {
            g_sw = true;
            hr = D3D11CreateDevice(nullptr, D3D_DRIVER_TYPE_WARP, nullptr, flags,
                                   nullptr, 0, D3D11_SDK_VERSION, d3d.put(), nullptr, nullptr);
        }
        if (SUCCEEDED(hr) && d3d) {
            com_ptr<IDXGIDevice> dxgi;
            d3d.as(dxgi);
            if (dxgi) {
                com_ptr<::ID2D1Factory2> d2d;
                HRESULT hri = ::D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED,
                    __uuidof(::ID2D1Factory2), d2d.put_void());
                com_ptr<::ID2D1Device> d2d_dev;
                if (d2d) hri = d2d->CreateDevice(dxgi.get(), d2d_dev.put());
                if (SUCCEEDED(hri) && d2d_dev) {
                    com_ptr<ABI::Windows::UI::Composition::ICompositorInterop> ci;
                    g_comp.as(ci);
                    if (ci) {
                        ABI::Windows::UI::Composition::ICompositionGraphicsDevice* raw_gfx = nullptr;
                        HRESULT hrg = ci->CreateGraphicsDevice(static_cast<::IUnknown*>(d2d_dev.get()), &raw_gfx);
                        if (SUCCEEDED(hrg) && raw_gfx) {
                            g_gfx = CompositionGraphicsDevice{ raw_gfx, take_ownership_from_abi };
                        }
                    }
                }
            }
        }
        return g_target ? (g_sw ? 2 : 1) : 0;
    } catch (...) {
        return 0;
    }
}

// 每字形独立 DrawingSurface + Stretch::Fill：完整无裁切，且避免共享大图集
// 的 BeginDraw/EndDraw 与 DWM 合成线程争锁（会导致任务栏卡死）
extern "C" int fx_comp_upload_begin(void) { return g_gfx ? 1 : 0; }
extern "C" void fx_comp_upload_end(void) {}

extern "C" int fx_comp_upload_sprite(uint32_t idx, int w, int h, const uint8_t* bgra) {
    try {
        if (!g_gfx || !bgra || w <= 0 || h <= 0) return 0;
        auto surface = g_gfx.CreateDrawingSurface(
            Size{ (float)w, (float)h },
            DirectXPixelFormat::B8G8R8A8UIntNormalized,
            DirectXAlphaMode::Premultiplied);
        com_ptr<ABI::Windows::UI::Composition::ICompositionDrawingSurfaceInterop> interop;
        surface.as(interop);
        if (!interop) return 0;
        com_ptr<ID2D1DeviceContext> dc;
        POINT offset{ 0, 0 };
        check_hresult(interop->BeginDraw(nullptr, __uuidof(ID2D1DeviceContext), dc.put_void(), &offset));
        com_ptr<ID2D1Bitmap> bmp;
        D2D1_BITMAP_PROPERTIES bp{};
        bp.pixelFormat.format = DXGI_FORMAT_B8G8R8A8_UNORM;
        bp.pixelFormat.alphaMode = D2D1_ALPHA_MODE_PREMULTIPLIED;
        check_hresult(dc->CreateBitmap(D2D1_SIZE_U{ (UINT)w, (UINT)h }, bgra, (UINT)(w * 4), bp, bmp.put()));
        dc->DrawBitmap(bmp.get(),
            D2D1_RECT_F{ (float)offset.x, (float)offset.y,
                         (float)(offset.x + w), (float)(offset.y + h) },
            1.0f, D2D1_INTERPOLATION_MODE_LINEAR);
        check_hresult(interop->EndDraw());
        auto brush = g_comp.CreateSurfaceBrush(surface);
        brush.Stretch(CompositionStretch::Fill);
        brush.HorizontalAlignmentRatio(0.5f);
        brush.VerticalAlignmentRatio(0.5f);
        g_sprites[idx] = Sprite{ brush, (float)w, (float)h };
        return 1;
    } catch (...) {
        return 0;
    }
}

extern "C" void fx_comp_clear(void) {
    try { hide_all(); } catch (...) {}
}

extern "C" int fx_comp_frame(const FxItem* items, int count) {
    try {
        if (!g_root) return 0;
        size_t n_fill = 0, n_stroke = 0, n_line = 0, n_emoji = 0;
        for (int i = 0; i < count; i++) {
            const auto& it = items[i];
            if (it.alpha <= 0.005f) continue;
            if (it.kind == 0) n_fill++;
            else if (it.kind == 1) n_stroke++;
            else if (it.kind == 2) n_line++;
            else if (it.kind == 3 && g_sprites.find(it.sprite) != g_sprites.end()) n_emoji++;
        }
        ensure_pool(g_fill_pool, n_fill, false);
        ensure_pool(g_stroke_pool, n_stroke, true);
        ensure_lines(n_line);
        ensure_emoji(g_emoji_pool, n_emoji);
        sync_visible(n_fill, n_stroke, n_line, n_emoji);

        size_t fi = 0, si = 0, li = 0, ei = 0;
        for (int i = 0; i < count; i++) {
            const auto& it = items[i];
            if (it.alpha <= 0.005f) continue;
            float x = it.x - (float)g_desk_x;
            float y = it.y - (float)g_desk_y;
            if (it.kind == 0 || it.kind == 1) {
                auto& pool = it.kind == 0 ? g_fill_pool : g_stroke_pool;
                auto& s = pool[it.kind == 0 ? fi++ : si++];
                float r = it.r;
                float sw = it.kind == 1 ? (it.w > 0.0f ? it.w : 2.4f) : 0.0f;
                float half = r + sw * 0.5f + 2.0f;
                s.visual.Size(float2{ half * 2.0f, half * 2.0f });
                s.visual.Offset(float3{ x - half, y - half, 0.0f });
                set_opacity(s, it.alpha);
                if (s.center != half) { s.center = half; s.geo.Center(float2{ half, half }); }
                if (s.radius != r) { s.radius = r; s.geo.Radius(float2{ r, r }); }
                if (s.color != it.color) { s.color = it.color; s.brush.Color(make_color(it.color)); }
                if (it.kind == 1 && s.thickness != sw) { s.thickness = sw; s.shape.StrokeThickness(sw); }
            } else if (it.kind == 2) {
                auto& s = g_line_pool[li++];
                float x1 = x, y1 = y;
                float x2 = it.x2 - (float)g_desk_x, y2 = it.y2 - (float)g_desk_y;
                float sw = it.w > 0.0f ? it.w : 1.2f;
                float pad = sw * 0.5f + 2.0f;
                float minx = (x1 < x2 ? x1 : x2) - pad;
                float miny = (y1 < y2 ? y1 : y2) - pad;
                float maxx = (x1 > x2 ? x1 : x2) + pad;
                float maxy = (y1 > y2 ? y1 : y2) + pad;
                s.visual.Size(float2{ maxx - minx, maxy - miny });
                s.visual.Offset(float3{ minx, miny, 0.0f });
                set_opacity(s, it.alpha);
                s.geo.Start(float2{ x1 - minx, y1 - miny });
                s.geo.End(float2{ x2 - minx, y2 - miny });
                if (s.color != it.color) { s.color = it.color; s.brush.Color(make_color(it.color)); }
                if (s.thickness != sw) { s.thickness = sw; s.shape.StrokeThickness(sw); }
            } else if (it.kind == 3) {
                auto found = g_sprites.find(it.sprite);
                if (found == g_sprites.end()) continue;
                auto& s = g_emoji_pool[ei++];
                auto& sp = found->second;
                float size = it.r > 1.0f ? it.r : 24.0f;
                float scale = size / sp.h;
                float w = sp.w * scale, h = size;
                float hw = w * 0.5f, hh = h * 0.5f;
                if (s.sprite_id != it.sprite) { s.sprite_id = it.sprite; s.visual.Brush(sp.brush); }
                if (s.w != w || s.h != h) { s.w = w; s.h = h; s.visual.Size(float2{ w, h }); }
                if (s.cp_x != hw || s.cp_y != hh) {
                    s.cp_x = hw; s.cp_y = hh;
                    s.visual.CenterPoint(float3{ hw, hh, 0.0f });
                }
                s.visual.Offset(float3{ x - hw, y - hh, 0.0f });
                if (s.angle != it.angle) { s.angle = it.angle; s.visual.RotationAngleInDegrees(it.angle); }
                set_opacity(s, it.alpha);
            }
        }
        return 1;
    } catch (...) {
        return 0;
    }
}

extern "C" void fx_comp_shutdown(void) {
    try {
        hide_all();
        g_sprites.clear();
        g_fill_pool.clear();
        g_stroke_pool.clear();
        g_line_pool.clear();
        g_emoji_pool.clear();
        g_root = nullptr;
        g_target = nullptr;
        g_dq = nullptr;
        g_gfx = nullptr;
        g_comp = nullptr;
    } catch (...) {}
}
