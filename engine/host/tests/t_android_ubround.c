// The size a uniform buffer is bound with (engine/gfx/vk_android/vka_ubround.h): rounded up to Maxwell's 256-byte constant buffer unit, at most the device's range
#include <stdio.h>
#include "../../gfx/vk_android/vka_ubround.h"

static int fails;
#define CHECK(c, ...) do { if (!(c)) { fails++; printf("FAIL %s:%d: ", __FILE__, __LINE__); printf(__VA_ARGS__); printf("\n"); } } while (0)

int main(void) {
    CHECK(vka_ub_round(0x40, 65536) == 0x100, "64 bytes bind 256 (Crysis Remastered's colour grading reads 128)");
    CHECK(vka_ub_round(1, 65536) == 0x100 && vka_ub_round(0x100, 65536) == 0x100 && vka_ub_round(0x101, 65536) == 0x200, "to the next 256 bytes");
    CHECK(vka_ub_round(65530, 65536) == 65536 && vka_ub_round(16300, 16384) == 16384, "at most the range");
    CHECK(vka_ub_round(16200, 16300) == 16300, "a range not a multiple of 256 caps the rounded size");
    CHECK(vka_ub_round(0, 65536) == 0 && vka_ub_round(70000, 65536) == 70000, "0 and sizes above the range left to the caller");
    if (fails) return 1;
    printf("t_android_ubround: ok\n");
    return 0;
}
