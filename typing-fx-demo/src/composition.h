#pragma once
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct FxItem {
    uint32_t kind;   /* 0=filled ellipse, 1=stroked ellipse, 2=line, 3=emoji sprite */
    float x, y;      /* virtual-screen center / start */
    float x2, y2;    /* line end */
    float r;         /* ellipse radius */
    float w;         /* stroke width */
    float angle;     /* emoji rotation, degrees */
    float alpha;     /* 0..1 */
    uint32_t color;  /* 0x00RRGGBB */
    uint32_t sprite; /* emoji sprite index */
} FxItem;

int fx_comp_init(void* hwnd, int desk_x, int desk_y, int desk_w, int desk_h);
void fx_comp_shutdown(void);
int fx_comp_upload_begin(void);
int fx_comp_upload_sprite(uint32_t idx, int w, int h, const uint8_t* bgra);
void fx_comp_upload_end(void);
void fx_comp_clear(void);
int fx_comp_frame(const FxItem* items, int count);

#ifdef __cplusplus
}
#endif
