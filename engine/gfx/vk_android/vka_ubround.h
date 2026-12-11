// The size a uniform buffer is bound with, free of Vulkan so a unit test can check it (engine/host/tests/t_android_ubround.c). Maxwell sizes a constant buffer in
// 256-byte units (CB_SIZE), so a shader reads up to the next 256 bytes past the size the game bound, where Vulkan's robust access reads zeros: the size rounded
// up to 256 bytes, at most the device's range. A size of 0 or above the range is left as it is (ubo_desc in vka_draw.c gives those its own size).
#ifndef VKA_UBROUND_H
#define VKA_UBROUND_H
#include <stdint.h>

static inline uint64_t vka_ub_round(uint64_t size, uint64_t range) {
    if (!size || size > range) return size;
    uint64_t r = (size + 255) & ~(uint64_t)255;
    return r > range ? range : r;
}
#endif
