"""Runs the archived command encoder reference (archive/c-reference/engine/gfx/vk_android/vka_enc.c, whole) on Linux with a driver that only writes down what it is called with.

The replay thread's side is driven as vka_exec.c does: submissions of parts of random length. Checked with one and with two encoder threads: every call arrives once,
in order and with its arguments; two threads are never in the same command pool; the parts are submitted in order; no
wake is lost (every sleep ends by itself after 1 s, so that would be slow, not a hang). The pools are the test's own, by the
part's number as vka_exec.c chunk() has them. After the ring test of Nociif (71f6a73a on branch fix/mkw of inazuma2k8/BananaNative)."""
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / 'tests'))
from native_tools import host_hal_lib  # noqa: E402
INCLUDES = ('archive/c-reference/engine/gfx/vk_android', 'engine/gfx/vk_android', 'engine/include', 'engine/gfx/nvn', 'engine/gfx/nvn/include', 'engine/host', 'engine/peanuts/profile', 'crates/desktop-host/include',
            'third_party/vulkan-headers/include')

DRIVER = r'''
#include <assert.h>
#include <stdint.h>
#include <unistd.h>
#include "vka_enc.c"
#include <sched.h>
vka_fns vk; vka_dev V;
static struct PnLiveControls live; static PnBackendDefaults defaults;
struct PnLiveControls *vka_rt_live(void) { return &live; }
const PnBackendDefaults *__wrap_vka_hal_defaults(void) { return &defaults; }
int vka_nan_on(void) { return 0; }
int vka_texstats_on(void) { return 0; }
void vka_perf_thread(int nice) { (void)nice; }
uint64_t vka_fp_host(const char *thread) { (void)thread; return 0; }
void nx_log(const char *f, ...) { (void)f; }
// This harness never enables bind filtering. Catch any attempt to filter while it is off.
_Atomic bool vka_enc_binds;
bool __wrap_pn_vkb_enc_pipeline(PnVkbEncBinds *b, uint32_t point, uint64_t pipeline) { abort(); }
bool __wrap_pn_vkb_enc_sets(PnVkbEncBinds *b, uint32_t point, uint64_t layout, uint32_t first, uint32_t count, const void *sets, uint32_t dynamic) { abort(); }
void __wrap_pn_vkb_enc_write(PnVkbEncBinds *b, uint32_t point, uint64_t layout, uint32_t first) { abort(); }
static PnVkbEncStats told;
void __wrap_pn_vkb_enc_stats(const PnVkbEncStats *t, double frames, char *to, size_t size) { (void)frames; (void)to; (void)size; told = *t; }

enum { PARTS = 64 };
typedef struct { uint32_t next; int begun, ended; } cb_state;   // a command buffer: the number of its next call
static cb_state g_cbs[PARTS]; static _Atomic int g_in_pool[2]; static _Atomic uint32_t g_submitted; static _Atomic uint32_t g_overlap; static _Atomic int g_inside;
static _Atomic unsigned g_slow;
static cb_state *of(VkCommandBuffer cb) { return &g_cbs[(uintptr_t)cb - 1]; }
static VkCommandBuffer handle(unsigned part) { return (VkCommandBuffer)(uintptr_t)(part + 1); }
static void enter(VkCommandBuffer cb) {
    int pool = (int)(((uintptr_t)cb - 1) & 1);
    assert(!atomic_exchange(&g_in_pool[pool], 1));   // one thread at a time in a command pool
    if (atomic_fetch_add(&g_inside, 1)) atomic_fetch_add(&g_overlap, 1);
    for (volatile unsigned i = 0; i < g_slow; i++) {}
}
static void leave(VkCommandBuffer cb) { atomic_fetch_sub(&g_inside, 1); atomic_store(&g_in_pool[((uintptr_t)cb - 1) & 1], 0); }
static void VKAPI_CALL d_draw(VkCommandBuffer cb, uint32_t n, uint32_t i, uint32_t f, uint32_t fi) {
    enter(cb); assert(of(cb)->begun && !of(cb)->ended && n == of(cb)->next++ && i == n * 3 && f == n * 5 && fi == n * 7); leave(cb);
}
static void VKAPI_CALL d_push(VkCommandBuffer cb, VkPipelineLayout l, VkShaderStageFlags st, uint32_t o, uint32_t n, const void *p) {
    (void)l; (void)st; enter(cb); assert(o == of(cb)->next++); for (uint32_t k = 0; k < n; k++) assert(((const uint8_t *)p)[k] == (uint8_t)(o + k)); leave(cb);
}
typedef struct { unsigned part; uint32_t calls; } part_arg;
static void begin(const void *a) { part_arg p; memcpy(&p, a, sizeof p); VkCommandBuffer cb = handle(p.part); enter(cb); *of(cb) = (cb_state){.begun = 1}; leave(cb); }
static _Atomic uint32_t g_resets;
static VkResult VKAPI_CALL d_reset(VkCommandBuffer cb, VkCommandBufferResetFlags f) { (void)f; enter(cb); of(cb)->begun = 0; atomic_fetch_add(&g_resets, 1); leave(cb); return VK_SUCCESS; }
static void submit(const void *a) {
    part_arg p; memcpy(&p, a, sizeof p); VkCommandBuffer cb = handle(p.part);
    enter(cb); assert(of(cb)->begun && !of(cb)->ended && of(cb)->next == p.calls); of(cb)->ended = 1; leave(cb);
    assert(atomic_fetch_add(&g_submitted, 1) == p.part);
}
static uint32_t rnd(void) { static uint32_t x = 2463534242u; x ^= x << 13; x ^= x >> 17; x ^= x << 5; return x; }
static void calls(VkCommandBuffer cb, uint32_t from, uint32_t n) {
    static uint8_t bytes[60000];
    for (uint32_t k = from; k < from + n; k++)
        if (rnd() % 4) vk.vkCmdDraw(cb, k, k * 3, k * 5, k * 7);
        else { uint32_t len = rnd() % 64 ? rnd() % 200 : rnd() % sizeof bytes; for (uint32_t i = 0; i < len; i++) bytes[i] = (uint8_t)(k + i); vk.vkCmdPushConstants(cb, VK_NULL_HANDLE, 0, k, len, bytes); }
}
static void submission(unsigned parts, unsigned most) {
    atomic_store(&g_submitted, 0);
    vka_enc_sync();   // the pools: what was reset ahead
    part_arg p = {0, 0}; begin(&p); vka_enc_start(handle(0));
    for (p.part = 0;; ) {
        p.calls = rnd() % most; calls(handle(p.part), 0, p.calls / 2);
        if (!(rnd() % 8)) { vka_enc_sync(); assert(of(handle(p.part))->next == p.calls / 2); }   // a direct call in the middle
        calls(handle(p.part), p.calls / 2, p.calls - p.calls / 2);
        if (p.part + 1 == parts) break;
        part_arg n = {p.part + 1, 0};
        assert(vka_enc_part(handle(n.part), submit, &p, begin, &n, sizeof p)); p = n;
    }
    vka_enc_stop(); assert(!vka_enc_on()); submit(&p);   // the last part: the replay thread's, once every call is made
    assert(atomic_load(&g_submitted) == parts);
    VkCommandBuffer more[PARTS] = {0}; for (unsigned i = 1; i < parts; i++) more[i - 1] = handle(i);
    uint32_t was = atomic_load(&g_resets); vka_enc_reset_ahead(handle(0), more, PARTS);
    if (rnd() % 2) { vka_enc_sync(); assert(atomic_load(&g_resets) - was == (pn_vkb_enc_two() ? parts : 0)); }
}
int main(int argc, char **argv) {
    unsigned threads = (unsigned)atoi(argv[1]); (void)argc;
    atomic_store(&live.enc_enabled, 1); atomic_store(&live.enc_batch, 4096); atomic_store(&live.enc_tail_every, 16384); atomic_store(&live.enc_spin_us, 200);
    if (threads) atomic_store(&live.enc_threads, threads); else defaults.enc_two = true;   // 0: as the driver has it
    vk.vkCmdDraw = d_draw; vk.vkCmdPushConstants = d_push; vk.vkResetCommandBuffer = d_reset; vka_enc_install();
    { part_arg p = {0, 300}; begin(&p); vka_enc_start(handle(0)); g_slow = 20000;   // the ring is full before the encoder is through
      static uint8_t big[60000]; for (uint32_t k = 0; k < 300; k++) { for (uint32_t i = 0; i < sizeof big; i++) big[i] = (uint8_t)(k + i); vk.vkCmdPushConstants(handle(0), VK_NULL_HANDLE, 0, k, sizeof big, big); }
      vka_enc_stop(); assert(pn_vkb_enc_lane_ph(pn_vkb_enc_lane_active()) > 2ull * PN_VKB_ENC_RING); atomic_store(&g_submitted, 0); submit(&p); }
    VkCommandBuffer none = handle(0); assert(!vka_enc_part(none, submit, NULL, begin, NULL, 0) && !vka_enc_call(begin, NULL, 0));   // nothing is being recorded
    for (unsigned k = 0; k < 180; k++) {
        if (k % 50 == 49) atomic_store(&live.enc_spin_us, k % 100 == 99 ? 0 : 200);
        if (k % 60 == 59) atomic_store(&live.enc_batch, k % 120 == 119 ? 0 : 1 << 20);   // as much as may be handed over at once, or every call by itself
        g_slow = k % 7 ? rnd() % 60 : 0;
        submission(1 + rnd() % (k % 3 ? 8 : PARTS), k % 40 ? 700 : 9000);
    }
    char b[8]; vka_enc_stats(b, sizeof b, 1.0);
    assert(told.calls && told.two == (threads != 1) && pn_vkb_enc_lane_up(1) == (threads != 1) && (atomic_load(&g_overlap) > 0) == (threads != 1));
    if (threads > 1) { atomic_store(&live.enc_threads, 1); submission(9, 500); assert(!pn_vkb_enc_two() && pn_vkb_enc_lane_active() == 0); atomic_store(&live.enc_threads, 2); submission(9, 500); assert(pn_vkb_enc_two()); }   // live: from the next submission
    uint64_t t0 = pn_vkb_enc_mono_ns();
    for (unsigned l = 0; l < 2 && pn_vkb_enc_lane_up(l); l++) while (!pn_vkb_enc_consumer_sleeping(l)) { assert(pn_vkb_enc_mono_ns() - t0 < 2000000000); sched_yield(); }
    assert(pn_vkb_enc_lost_wakes() == 0);
    puts("ok");
    return 0;
}
'''


TSAN_SHIM = r'''
#include <stdatomic.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
typedef struct {
    uint8_t *ring; _Atomic int up, tid, running, csleep, pwait;
    _Atomic uint64_t ph, pub, head, tail, pwant;
    _Atomic uint32_t cseq, pseq;
} ts_lane;
static ts_lane tl[2]; static _Atomic int t_act, t_two; static _Atomic uint32_t t_parts, t_turn;
static _Atomic uint64_t t_calls, t_direct, t_waits, t_wait_ns, t_busy_ns, t_turn_ns, t_wait_all;
static uint64_t t_now(void) { struct timespec s; clock_gettime(CLOCK_MONOTONIC, &s); return (uint64_t)s.tv_sec * 1000000000ull + (uint64_t)s.tv_nsec; }
int pn_vkb_enc_ring_alloc(uint32_t i) { i &= 1; if (tl[i].ring) return 1; tl[i].ring = calloc(1, PN_VKB_ENC_RING + PN_VKB_ENC_RING_ROOM); return tl[i].ring != NULL; }
uint8_t *pn_vkb_enc_ring_ptr(uint32_t i) { return tl[i & 1].ring; }
void pn_vkb_enc_lane_set_up(uint32_t i, int v) { atomic_store(&tl[i & 1].up, v); }
int pn_vkb_enc_lane_up(uint32_t i) { return atomic_load(&tl[i & 1].up); }
void pn_vkb_enc_lane_set_tid(uint32_t i, int v) { atomic_store(&tl[i & 1].tid, v); }
int pn_vkb_enc_lane_tid(uint32_t i) { return atomic_load(&tl[i & 1].tid); }
void pn_vkb_enc_lane_set_running(uint32_t i, int v) { atomic_store(&tl[i & 1].running, v); }
void pn_vkb_enc_lane_set_active(uint32_t i) { atomic_store(&t_act, (int)(i & 1)); }
void pn_vkb_enc_lane_toggle_active(void) { atomic_store(&t_act, 1 - (atomic_load(&t_act) & 1)); }
uint32_t pn_vkb_enc_lane_active(void) { return (uint32_t)(atomic_load(&t_act) & 1); }
uint64_t pn_vkb_enc_lane_ph(uint32_t i) { return atomic_load(&tl[i & 1].ph); }
void pn_vkb_enc_config(int two, uint32_t b, uint32_t s, uint32_t te) { (void)b; (void)s; (void)te; atomic_store(&t_two, two != 0); }
int pn_vkb_enc_two(void) { return atomic_load(&t_two); }
uint32_t pn_vkb_enc_next_part(void) { return atomic_fetch_add(&t_parts, 1); }
void pn_vkb_enc_turn_wait(uint32_t turn) { while (atomic_load(&t_turn) != turn) sched_yield(); }
void pn_vkb_enc_turn_done(uint32_t turn) { atomic_store(&t_turn, turn + 1); }
static void ts_wait(ts_lane *l, uint64_t want) {
    atomic_store(&l->head, atomic_load(&l->ph));
    while (atomic_load(&l->tail) < want) sched_yield();
}
void *pn_vkb_enc_rec_alloc(uint32_t id, size_t n) {
    ts_lane *l = &tl[atomic_load(&t_act) & 1];
    uint64_t ph = atomic_load(&l->ph), pos = ph % PN_VKB_ENC_RING;
    if (pos + n > PN_VKB_ENC_RING) {
        uint64_t rest = PN_VKB_ENC_RING - pos;
        if (ph + rest - atomic_load(&l->tail) > PN_VKB_ENC_RING) ts_wait(l, ph + rest - PN_VKB_ENC_RING);
        struct PnVkbEncHdr *w = (struct PnVkbEncHdr *)(l->ring + pos); w->id = 0; w->size = (uint32_t)rest;
        ph += rest; atomic_store(&l->ph, ph); pos = 0;
    }
    if (ph + n - atomic_load(&l->tail) > PN_VKB_ENC_RING) ts_wait(l, ph + n - PN_VKB_ENC_RING);
    struct PnVkbEncHdr *h = (struct PnVkbEncHdr *)(l->ring + pos); h->id = id; h->size = (uint32_t)n;
    return h;
}
void pn_vkb_enc_rec_done(size_t n) {
    ts_lane *l = &tl[atomic_load(&t_act) & 1];
    uint64_t ph = atomic_load(&l->ph) + n; atomic_store(&l->ph, ph); atomic_store(&l->head, ph);
    atomic_fetch_add(&t_calls, 1);
}
void pn_vkb_enc_flush_pub(void) { ts_lane *l = &tl[atomic_load(&t_act) & 1]; atomic_store(&l->head, atomic_load(&l->ph)); }
void pn_vkb_enc_sync_lanes(void) {
    pn_vkb_enc_flush_pub();
    for (int i = 0; i < 2; i++) { uint64_t ph = atomic_load(&tl[i].ph); if (ph != atomic_load(&tl[i].tail)) ts_wait(&tl[i], ph); }
}
void pn_vkb_enc_note_direct(void) { atomic_fetch_add(&t_direct, 1); }
void pn_vkb_enc_note_busy(uint64_t ns) { atomic_fetch_add(&t_busy_ns, ns); }
uint64_t pn_vkb_enc_waits(void) { return atomic_load(&t_wait_all); }
uint64_t pn_vkb_enc_lost_wakes(void) { return 0; }
void pn_vkb_enc_stats_take(PnVkbEncStats *out) {
    *out = (PnVkbEncStats){atomic_exchange(&t_calls, 0), atomic_exchange(&t_direct, 0), atomic_exchange(&t_waits, 0),
        atomic_exchange(&t_wait_ns, 0), atomic_exchange(&t_busy_ns, 0), atomic_exchange(&t_turn_ns, 0), atomic_load(&t_two) != 0};
}
uint64_t pn_vkb_enc_consumer_poll(uint32_t i, uint64_t tail, uint32_t prev) {
    (void)prev; ts_lane *l = &tl[i & 1]; uint64_t h;
    while ((h = atomic_load(&l->head)) == tail) { atomic_store(&l->csleep, 1); sched_yield(); }
    atomic_store(&l->csleep, 0); return h;
}
uint64_t pn_vkb_enc_consumer_head(uint32_t i) { return atomic_load(&tl[i & 1].head); }
uint64_t pn_vkb_enc_consumer_advance(uint32_t i, uint64_t tail, uint64_t *tpub, uint64_t head) {
    ts_lane *l = &tl[i & 1]; *tpub = tail; atomic_store(&l->tail, tail);
    return tail == head ? atomic_load(&l->head) : head;
}
int pn_vkb_enc_consumer_sleeping(uint32_t i) { return atomic_load(&tl[i & 1].csleep); }
uint64_t pn_vkb_enc_mono_ns(void) { return t_now(); }
uint64_t pn_vkb_enc_cnt(void) { return t_now(); }
uint64_t pn_vkb_enc_hz(void) { return 1000000000ull; }
void pn_vkb_enc_pace(const char *const *n, const PnVkbEncKind *a, const PnVkbEncKind *b, size_t k, double f, char *to, size_t sz) { (void)n; (void)a; (void)b; (void)k; (void)f; (void)to; (void)sz; }
bool pn_vkb_enc_pipeline(PnVkbEncBinds *b, uint32_t p, uint64_t pipe) { (void)b; (void)p; (void)pipe; abort(); }
bool pn_vkb_enc_sets(PnVkbEncBinds *b, uint32_t p, uint64_t l, uint32_t f, uint32_t c, const void *s, uint32_t d) { (void)b; (void)p; (void)l; (void)f; (void)c; (void)s; (void)d; abort(); }
void pn_vkb_enc_write(PnVkbEncBinds *b, uint32_t p, uint64_t l, uint32_t f) { (void)b; (void)p; (void)l; (void)f; abort(); }
size_t pn_vkb_writes_size(const void *w, uint32_t n) { (void)w; (void)n; return SIZE_MAX; }
void pn_vkb_writes_copy(void *to, const void *w, uint32_t n) { (void)to; (void)w; (void)n; }
static _Atomic(void *) t_ecb;
static _Atomic(void (*)(const struct PnVkbEncHdr *)) t_run;
static _Atomic(void (*)(uint32_t)) t_setup;
static void *t_worker(void *arg) {
    uint32_t lane = (uint32_t)(uintptr_t)arg;
    void (*s)(uint32_t) = atomic_load(&t_setup);
    void (*rf)(const struct PnVkbEncHdr *) = atomic_load(&t_run);
    if (s) s(lane);
    pn_vkb_enc_lane_set_tid(lane, 1);
    uint8_t *ring = pn_vkb_enc_ring_ptr(lane);
    uint64_t tail = 0, tpub = 0;
    for (;;) {
        uint64_t head = pn_vkb_enc_consumer_poll(lane, tail, 0);
        while (tail != head) {
            const struct PnVkbEncHdr *h = (const struct PnVkbEncHdr *)(ring + tail % PN_VKB_ENC_RING);
            if (h->id != 0) rf(h);
            tail += h->size;
            head = pn_vkb_enc_consumer_advance(lane, tail, &tpub, head);
        }
    }
    return NULL;
}
int pn_vkb_enc_worker_up(uint32_t lane, uint32_t nk, void (*setup)(uint32_t), void (*run)(const struct PnVkbEncHdr *)) {
    (void)nk; int had = pn_vkb_enc_lane_up(lane); if (had) return had > 0;
    atomic_store(&t_setup, setup); atomic_store(&t_run, run);
    if (!pn_vkb_enc_ring_alloc(lane)) return 0;
    pthread_t th; if (pthread_create(&th, NULL, t_worker, (void *)(uintptr_t)lane)) return 0;
    pthread_detach(th); pn_vkb_enc_lane_set_up(lane, 1); return 1;
}
void *pn_vkb_enc_ecb_get(void) { return atomic_load(&t_ecb); }
void pn_vkb_enc_ecb_set(void *cb) { atomic_store(&t_ecb, cb); }
int pn_vkb_enc_on(void) { return atomic_load(&t_ecb) != NULL; }
void pn_vkb_enc_stop_worker(void) { if (!atomic_load(&t_ecb)) return; pn_vkb_enc_sync_lanes(); atomic_store(&t_ecb, NULL); }
int pn_vkb_enc_call_rec(void (*fn)(const void *), const void *arg, size_t n) {
    void *cb = atomic_load(&t_ecb); if (!cb) return 0;
    size_t hs = (sizeof(r_call) + 7) & ~(size_t)7, tot = hs + ((n + 7) & ~(size_t)7);
    uint8_t *p = pn_vkb_enc_rec_alloc(1, tot); if (!p) return 0;
    r_call *r = (r_call *)p; r->cb = cb; r->fn = fn; r->turn = 0; if (n && arg) memcpy(p + hs, arg, n);
    pn_vkb_enc_rec_done(tot); return 1;
}
int pn_vkb_enc_part_rec(void *next, void (*sub)(const void *), const void *a, void (*beg)(const void *), const void *b, size_t n) {
    void *cb = atomic_load(&t_ecb); if (!cb) return 0;
    size_t hs = (sizeof(r_call) + 7) & ~(size_t)7, tot = hs + ((n + 7) & ~(size_t)7);
    uint8_t *p = pn_vkb_enc_rec_alloc(2, tot); if (!p) return 0;
    r_call *r = (r_call *)p; r->cb = cb; r->fn = sub; r->turn = pn_vkb_enc_next_part(); if (n && a) memcpy(p + hs, a, n);
    pn_vkb_enc_rec_done(tot);
    if (pn_vkb_enc_two()) { pn_vkb_enc_flush_pub(); pn_vkb_enc_lane_toggle_active(); }
    pn_vkb_enc_call_rec(beg, b, n); atomic_store(&t_ecb, next); pn_vkb_enc_flush_pub(); return 1;
}
void pn_vkb_enc_reset_ahead_rec(void *cb, void *const *more, int n) {
    if (!pn_vkb_enc_two()) return;
    size_t tot = (sizeof(r_val) + 7) & ~(size_t)7;
    for (int i = 0; i <= n && cb; cb = i < n ? (void *)more[i] : NULL, i++) {
        pn_vkb_enc_lane_set_active((uint32_t)(i & 1));
        r_val *r = pn_vkb_enc_rec_alloc(3, tot); if (r) { r->cb = cb; pn_vkb_enc_rec_done(tot); pn_vkb_enc_flush_pub(); }
    }
}
void pn_vkb_enc_pace_fmt(const char *const *names, size_t kinds, double frames, char *to, size_t sz) { (void)names; (void)kinds; (void)frames; (void)to; (void)sz; }
int pn_vkb_gp_active;
'''


@unittest.skipUnless(shutil.which('gcc'), 'gcc required')
@unittest.skipUnless(sys.platform.startswith('linux'), 'needs Linux (linux/futex.h, the encoder\'s futex)')
class EncoderWait(unittest.TestCase):
    def run_with(self, *flags, shim: bool = False):
        extra = [] if shim else [str(host_hal_lib())]
        wraps = '--wrap=vka_hal_defaults,--wrap=pn_vkb_enc_stats' if shim else '--wrap=vka_hal_defaults,--wrap=pn_vkb_enc_pipeline,--wrap=pn_vkb_enc_sets,--wrap=pn_vkb_enc_write,--wrap=pn_vkb_enc_stats'
        with tempfile.TemporaryDirectory() as tmp:
            source, binary = Path(tmp) / 'encoder.c', Path(tmp) / 'encoder'
            text = DRIVER + (TSAN_SHIM if shim else '')
            source.write_text(text, encoding='utf-8')
            shutil.copy(ROOT / 'engine/peanuts/profile/game_profile_generic.h', Path(tmp) / 'game_profile.h')
            subprocess.run(['gcc', '-w', '-O1', '-g', '-std=gnu11', *flags, '-include', 'stdbool.h', '-include', str(ROOT / 'crates/desktop-host/include/desktop_compat.h'),
                            '-D__ANDROID__=1', '-DPN_HAS_RT_CONFIG=1', f'-I{tmp}', *(f'-I{ROOT / i}' for i in INCLUDES),
                            '-ffunction-sections', f'-Wl,--gc-sections,{wraps}',
                            str(source), *extra, '-o', str(binary), '-pthread', '-lm', '-ldl'], check=True)
            for threads in '1', '2', '0':   # (setarch: the thread checker needs its addresses free)
                with self.subTest(threads=threads):
                    ran = subprocess.run(['setarch', '-R', str(binary), threads], timeout=100, capture_output=True, text=True)
                    self.assertEqual((ran.returncode, ran.stdout[-3:]), (0, 'ok\n'), ran.stderr[-3000:])
                    self.assertNotIn('[RED]', ran.stdout + ran.stderr)

    def test_order_pools_and_submits(self):
        self.run_with('-fsanitize=address,undefined')

    def test_no_data_race(self):
        self.run_with('-fsanitize=thread', shim=True)


if __name__ == '__main__':
    unittest.main()
