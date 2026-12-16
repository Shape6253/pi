// SPDX-License-Identifier: GPL-3.0-only
#pragma once

#include <stdint.h>
#include <stdlib.h>
#if defined(PN_HAS_RT_GPU_HAL) && PN_HAS_RT_GPU_HAL
#include "../../include/pn_gpu_hal.h"
#endif

static inline int rgba8_max_diff(uint32_t a, uint32_t b) {
    int md = 0;
    for (int ch = 0; ch < 4; ch++) {
        int d = abs((int)((a >> (8 * ch)) & 0xffu) - (int)((b >> (8 * ch)) & 0xffu));
        if (d > md) md = d;
    }
    return md;
}

enum { RGBA8_TOLERANCE = 1 };
static inline int rgba8_pair_matches(uint32_t a, uint32_t b, uint32_t want_a, uint32_t want_b,
                                     int32_t *diff_a, int32_t *diff_b) {
#if defined(PN_HAS_RT_GPU_HAL) && PN_HAS_RT_GPU_HAL
    return pn_gfx_clear_readback_check(a, b, want_a, want_b, RGBA8_TOLERANCE, diff_a, diff_b);
#else
    int da = rgba8_max_diff(a, want_a), db = rgba8_max_diff(b, want_b);
    if (diff_a) *diff_a = da;
    if (diff_b) *diff_b = db;
    return da <= RGBA8_TOLERANCE && db <= RGBA8_TOLERANCE;
#endif
}
