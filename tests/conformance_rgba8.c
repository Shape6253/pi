// SPDX-License-Identifier: GPL-3.0-only
#include "vka_conformance_rgba8.h"
#include <assert.h>

int main(void) {
    // Exercise both sides of the tolerance boundary in each channel and pixel.
    for (unsigned shift = 0; shift < 32; shift += 8) {
        for (uint32_t a = 0; a < 256; a++) {
            for (uint32_t b = 0; b < 256; b++) {
                uint32_t first = a << shift, second = b << shift;
                int32_t da = -1, db = -1;
                int expected = a <= 1 && b >= 254;
                int ok = rgba8_pair_matches(first, second, 0, 255u << shift, &da, &db);
                assert(ok == expected && da == (int)a && db == 255 - (int)b);
                assert(rgba8_pair_matches(first, second, 0, 255u << shift, NULL, NULL) == expected);
            }
        }
    }
    return 0;
}
