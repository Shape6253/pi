// Only the active replay buffer is deferred; pool users and direct fallbacks drain its ring first.
// Objects stay live until the submission fence; two lanes use separate rings/pools ordered by E_SUBMIT.
#include "vka.h"
#include "vka_hal.h"
#include "../../include/pn_engine_config.h"
#define ENC_LIVE_BOOL(field, def) \
    ({ struct PnLiveControls *l_ = vka_rt_live(); l_ ? (atomic_load_explicit(&l_->field, memory_order_relaxed) ? 1 : 0) : (int)(def); })
#define ENC_LIVE_U32(field, def) \
    ({ struct PnLiveControls *l_ = vka_rt_live(); l_ ? (uint32_t)atomic_load_explicit(&l_->field, memory_order_relaxed) : (uint32_t)(def); })
#include <unistd.h>
#include <stdlib.h>
#include <string.h>
#define ENC_FNS(X) \
    X(vkCmdPipelineBarrier) X(vkCmdCopyBuffer) X(vkCmdUpdateBuffer) X(vkCmdFillBuffer) X(vkCmdCopyBufferToImage) X(vkCmdCopyImageToBuffer) \
    X(vkCmdCopyImage) X(vkCmdBlitImage) X(vkCmdResolveImage) X(vkCmdClearColorImage) X(vkCmdClearDepthStencilImage) X(vkCmdClearAttachments) \
    X(vkCmdBeginRendering) X(vkCmdEndRendering) X(vkCmdBeginRenderPass) X(vkCmdEndRenderPass) \
    X(vkCmdBindPipeline) X(vkCmdBindDescriptorSets) X(vkCmdBindVertexBuffers2) X(vkCmdBindIndexBuffer) X(vkCmdBindIndexBuffer2KHR) /* bounded draw ranges */ \
    X(vkCmdDraw) X(vkCmdDrawIndexed) X(vkCmdDrawIndirect) X(vkCmdDrawIndexedIndirect) X(vkCmdDispatch) X(vkCmdDispatchIndirect) X(vkCmdDispatchBase) \
    X(vkCmdSetViewport) X(vkCmdSetScissor) X(vkCmdSetCullMode) X(vkCmdSetFrontFace) X(vkCmdSetPrimitiveTopology) \
    X(vkCmdSetDepthTestEnable) X(vkCmdSetDepthWriteEnable) X(vkCmdSetDepthCompareOp) X(vkCmdSetDepthBoundsTestEnable) X(vkCmdSetStencilTestEnable) X(vkCmdSetStencilOp) \
    X(vkCmdSetStencilCompareMask) X(vkCmdSetStencilWriteMask) X(vkCmdSetStencilReference) X(vkCmdSetDepthBias) X(vkCmdSetDepthBiasEnable) \
    X(vkCmdSetRasterizerDiscardEnable) X(vkCmdSetPrimitiveRestartEnable) X(vkCmdSetBlendConstants) X(vkCmdSetLineWidth) \
    X(vkCmdPushDescriptorSetKHR) X(vkCmdSetVertexInputEXT) X(vkCmdPushConstants) X(vkCmdDrawMeshTasksEXT) X(vkCmdDrawMeshTasksIndirectEXT) \
    X(vkCmdDrawIndirectCount) X(vkCmdDrawIndexedIndirectCount) X(vkCmdBeginQuery) X(vkCmdEndQuery) \
    X(vkCmdSetAttachmentFeedbackLoopEnableEXT) /* feedback loops (vka_draw.c), recorded in order with the draws */
#define ENC_ID(f) E_##f,
enum { E_WRAP = 0, E_CALL, E_SUBMIT, E_RESET, E_UpdateBindSet, ENC_FNS(ENC_ID) E_N };
#define ENC_REAL(f) PFN_##f f;
static struct { ENC_FNS(ENC_REAL) } R;   // the driver's entry points
// Ring buffer (8 MiB + zeroed 4 KiB trailing room), futex wait/publish, and stats live in rt-vk-backend::enc.
static PnVkbEncKind g_kinds[2][E_N];
static _Atomic(VkCommandBuffer) g_ecb;     // the command buffer whose calls are deferred (NULL: none)
uint64_t vka_enc_waits(void) { return pn_vkb_enc_waits(); }
typedef struct PnVkbEncHdr hdr;
#define A8(n) (((size_t)(n) + 7) & ~(size_t)7)
static void *rec_alloc(uint32_t id, size_t n) { return pn_vkb_enc_rec_alloc(id, n); }
static inline void rec_done(size_t n) { pn_vkb_enc_rec_done(n); }
static inline void flush_pub(void) { pn_vkb_enc_flush_pub(); }

// ---------- The records: each holds the call's arguments, pointers aimed at copies inside the record ----------
#define CB_FIELD hdr h; VkCommandBuffer cb;
typedef struct { CB_FIELD VkPipelineStageFlags s, d; VkDependencyFlags f; uint32_t nm, nb, ni; const VkMemoryBarrier *m; const VkBufferMemoryBarrier *b; const VkImageMemoryBarrier *i; } r_bar;
typedef struct { CB_FIELD VkBuffer s, d; uint32_t n; const VkBufferCopy *r; } r_cpb;
typedef struct { CB_FIELD VkBuffer d; VkDeviceSize o, n; const void *p; } r_upd;
typedef struct { CB_FIELD VkBuffer d; VkDeviceSize o, n; uint32_t v; } r_fill;
typedef struct { CB_FIELD VkBuffer b; VkImage im; VkImageLayout l; uint32_t n; const VkBufferImageCopy *r; } r_b2i;
typedef struct { CB_FIELD VkImage s, d; VkImageLayout sl, dl; uint32_t n; const void *r; VkFilter f; } r_i2i;   // copy, blit, resolve
typedef struct { CB_FIELD VkImage im; VkImageLayout l; VkClearValue v; uint32_t n; const VkImageSubresourceRange *r; } r_clr;
typedef struct { CB_FIELD uint32_t na, nr; const VkClearAttachment *a; const VkClearRect *r; } r_clra;
typedef struct { CB_FIELD VkRenderingInfo ri; } r_rend;
typedef struct { CB_FIELD VkRenderPassBeginInfo rb; VkRenderPassAttachmentBeginInfo ab; VkSubpassContents sc; } r_rpb;
typedef struct { CB_FIELD VkPipelineBindPoint bp; VkPipeline p; } r_pipe;
typedef struct { CB_FIELD VkPipelineBindPoint bp; VkPipelineLayout l; uint32_t first, n, nd; const VkDescriptorSet *s; const uint32_t *d; } r_sets;
typedef struct { CB_FIELD uint32_t first, n; const VkBuffer *b; const VkDeviceSize *o, *sz, *st; } r_vb;
typedef struct { CB_FIELD VkBuffer b; VkDeviceSize o; VkIndexType t; } r_ib;
typedef struct { CB_FIELD VkBuffer b; VkDeviceSize o, size; VkIndexType t; } r_ib2;   // bounded draw ranges
typedef struct { CB_FIELD uint32_t a, b, c, d; int32_t e; uint32_t f; } r_draw;   // draw (a count, b instances, c first, d first instance), indexed (e vertex offset, f first instance), dispatch (vkCmdDispatchBase: base a b c, groups d f e)
typedef struct { CB_FIELD VkBuffer b; VkDeviceSize o; uint32_t n, st; } r_ind;
typedef struct { CB_FIELD VkBuffer b, cb2; VkDeviceSize o, o2; uint32_t n, st; } r_indc;   // an indirect-count draw: the records, the count, at most n records st bytes apart
typedef struct { CB_FIELD uint32_t first, n; const void *p; } r_vps;   // viewports or scissors
typedef struct { CB_FIELD uint32_t v[5]; float f[4]; } r_val;               // the one-value states
typedef struct { CB_FIELD VkPipelineBindPoint bp; VkPipelineLayout l; uint32_t set, n; const VkWriteDescriptorSet *w; } r_push;
typedef struct { CB_FIELD VkPipelineBindPoint bp; VkPipelineLayout l; VkDescriptorSet set; uint32_t n; const VkWriteDescriptorSet *w; } r_updbind;
typedef struct { CB_FIELD uint32_t nb, na; const VkVertexInputBindingDescription2EXT *b; const VkVertexInputAttributeDescription2EXT *a; } r_vin;
typedef struct { CB_FIELD VkPipelineLayout l; VkShaderStageFlags st; uint32_t o, n; const void *p; } r_pc;
typedef struct { CB_FIELD VkQueryPool qp; uint32_t q; VkQueryControlFlags f; } r_qry;   // query opcodes (#263)
typedef struct { CB_FIELD void (*fn)(const void *); uint32_t turn; } r_call;   // a function of the replay's own, made in order with the calls (its argument bytes follow); turn: E_SUBMIT, the part's number

static inline int mine(VkCommandBuffer cb) { return cb && cb == atomic_load_explicit(&g_ecb, memory_order_relaxed); }
static inline uint8_t *cpy(uint8_t **at, const void *src, size_t n) { uint8_t *d = *at; if (n) memcpy(d, src, n); *at += A8(n); return d; }
#define BEGIN(T, id, extra) T *r = rec_alloc(id, A8(sizeof(T)) + (extra)); uint8_t *at = (uint8_t *)r + A8(sizeof(T)); (void)at; r->cb = cb;
#define END() rec_done(r->h.size)
#define DIRECT(f, ...) do { if (!mine(cb)) { R.f(__VA_ARGS__); return; } } while (0)
#define FALLBACK(f, ...) do { pn_vkb_enc_note_direct(); vka_enc_sync(); R.f(__VA_ARGS__); return; } while (0)

static void VKAPI_CALL e_vkCmdPipelineBarrier(VkCommandBuffer cb, VkPipelineStageFlags s, VkPipelineStageFlags d, VkDependencyFlags f, uint32_t nm, const VkMemoryBarrier *m, uint32_t nb, const VkBufferMemoryBarrier *b, uint32_t ni, const VkImageMemoryBarrier *i) {
    DIRECT(vkCmdPipelineBarrier, cb, s, d, f, nm, m, nb, b, ni, i);
    for (uint32_t k = 0; k < nm; k++) if (m[k].pNext) FALLBACK(vkCmdPipelineBarrier, cb, s, d, f, nm, m, nb, b, ni, i);
    for (uint32_t k = 0; k < nb; k++) if (b[k].pNext) FALLBACK(vkCmdPipelineBarrier, cb, s, d, f, nm, m, nb, b, ni, i);
    for (uint32_t k = 0; k < ni; k++) if (i[k].pNext) FALLBACK(vkCmdPipelineBarrier, cb, s, d, f, nm, m, nb, b, ni, i);
    BEGIN(r_bar, E_vkCmdPipelineBarrier, A8(nm * sizeof *m) + A8(nb * sizeof *b) + A8(ni * sizeof *i));
    r->s = s; r->d = d; r->f = f; r->nm = nm; r->nb = nb; r->ni = ni;
    r->m = (void *)cpy(&at, m, nm * sizeof *m); r->b = (void *)cpy(&at, b, nb * sizeof *b); r->i = (void *)cpy(&at, i, ni * sizeof *i);
    END();
}
static void VKAPI_CALL e_vkCmdCopyBuffer(VkCommandBuffer cb, VkBuffer s, VkBuffer d, uint32_t n, const VkBufferCopy *rg) {
    DIRECT(vkCmdCopyBuffer, cb, s, d, n, rg);
    BEGIN(r_cpb, E_vkCmdCopyBuffer, A8(n * sizeof *rg)); r->s = s; r->d = d; r->n = n; r->r = (void *)cpy(&at, rg, n * sizeof *rg); END();
}
static void VKAPI_CALL e_vkCmdUpdateBuffer(VkCommandBuffer cb, VkBuffer d, VkDeviceSize o, VkDeviceSize n, const void *p) {
    DIRECT(vkCmdUpdateBuffer, cb, d, o, n, p);
    if (n > 65536) FALLBACK(vkCmdUpdateBuffer, cb, d, o, n, p);
    BEGIN(r_upd, E_vkCmdUpdateBuffer, A8(n)); r->d = d; r->o = o; r->n = n; r->p = cpy(&at, p, (size_t)n); END();
}
static void VKAPI_CALL e_vkCmdFillBuffer(VkCommandBuffer cb, VkBuffer d, VkDeviceSize o, VkDeviceSize n, uint32_t v) {
    DIRECT(vkCmdFillBuffer, cb, d, o, n, v);
    BEGIN(r_fill, E_vkCmdFillBuffer, 0); r->d = d; r->o = o; r->n = n; r->v = v; END();
}
static void VKAPI_CALL e_vkCmdCopyBufferToImage(VkCommandBuffer cb, VkBuffer b, VkImage im, VkImageLayout l, uint32_t n, const VkBufferImageCopy *rg) {
    DIRECT(vkCmdCopyBufferToImage, cb, b, im, l, n, rg);
    BEGIN(r_b2i, E_vkCmdCopyBufferToImage, A8(n * sizeof *rg)); r->b = b; r->im = im; r->l = l; r->n = n; r->r = (void *)cpy(&at, rg, n * sizeof *rg); END();
}
static void VKAPI_CALL e_vkCmdCopyImageToBuffer(VkCommandBuffer cb, VkImage im, VkImageLayout l, VkBuffer b, uint32_t n, const VkBufferImageCopy *rg) {
    DIRECT(vkCmdCopyImageToBuffer, cb, im, l, b, n, rg);
    BEGIN(r_b2i, E_vkCmdCopyImageToBuffer, A8(n * sizeof *rg)); r->b = b; r->im = im; r->l = l; r->n = n; r->r = (void *)cpy(&at, rg, n * sizeof *rg); END();
}
static void VKAPI_CALL e_vkCmdCopyImage(VkCommandBuffer cb, VkImage s, VkImageLayout sl, VkImage d, VkImageLayout dl, uint32_t n, const VkImageCopy *rg) {
    DIRECT(vkCmdCopyImage, cb, s, sl, d, dl, n, rg);
    BEGIN(r_i2i, E_vkCmdCopyImage, A8(n * sizeof *rg)); r->s = s; r->sl = sl; r->d = d; r->dl = dl; r->n = n; r->r = cpy(&at, rg, n * sizeof *rg); END();
}
static void VKAPI_CALL e_vkCmdBlitImage(VkCommandBuffer cb, VkImage s, VkImageLayout sl, VkImage d, VkImageLayout dl, uint32_t n, const VkImageBlit *rg, VkFilter f) {
    DIRECT(vkCmdBlitImage, cb, s, sl, d, dl, n, rg, f);
    BEGIN(r_i2i, E_vkCmdBlitImage, A8(n * sizeof *rg)); r->s = s; r->sl = sl; r->d = d; r->dl = dl; r->n = n; r->f = f; r->r = cpy(&at, rg, n * sizeof *rg); END();
}
static void VKAPI_CALL e_vkCmdResolveImage(VkCommandBuffer cb, VkImage s, VkImageLayout sl, VkImage d, VkImageLayout dl, uint32_t n, const VkImageResolve *rg) {
    DIRECT(vkCmdResolveImage, cb, s, sl, d, dl, n, rg);
    BEGIN(r_i2i, E_vkCmdResolveImage, A8(n * sizeof *rg)); r->s = s; r->sl = sl; r->d = d; r->dl = dl; r->n = n; r->r = cpy(&at, rg, n * sizeof *rg); END();
}
static void VKAPI_CALL e_vkCmdClearColorImage(VkCommandBuffer cb, VkImage im, VkImageLayout l, const VkClearColorValue *v, uint32_t n, const VkImageSubresourceRange *rg) {
    DIRECT(vkCmdClearColorImage, cb, im, l, v, n, rg);
    BEGIN(r_clr, E_vkCmdClearColorImage, A8(n * sizeof *rg)); r->im = im; r->l = l; r->v.color = *v; r->n = n; r->r = (void *)cpy(&at, rg, n * sizeof *rg); END();
}
static void VKAPI_CALL e_vkCmdClearDepthStencilImage(VkCommandBuffer cb, VkImage im, VkImageLayout l, const VkClearDepthStencilValue *v, uint32_t n, const VkImageSubresourceRange *rg) {
    DIRECT(vkCmdClearDepthStencilImage, cb, im, l, v, n, rg);
    BEGIN(r_clr, E_vkCmdClearDepthStencilImage, A8(n * sizeof *rg)); r->im = im; r->l = l; r->v.depthStencil = *v; r->n = n; r->r = (void *)cpy(&at, rg, n * sizeof *rg); END();
}
static void VKAPI_CALL e_vkCmdClearAttachments(VkCommandBuffer cb, uint32_t na, const VkClearAttachment *a, uint32_t nr, const VkClearRect *rc) {
    DIRECT(vkCmdClearAttachments, cb, na, a, nr, rc);
    BEGIN(r_clra, E_vkCmdClearAttachments, A8(na * sizeof *a) + A8(nr * sizeof *rc)); r->na = na; r->nr = nr; r->a = (void *)cpy(&at, a, na * sizeof *a); r->r = (void *)cpy(&at, rc, nr * sizeof *rc); END();
}
static void VKAPI_CALL e_vkCmdBeginRendering(VkCommandBuffer cb, const VkRenderingInfo *ri) {
    DIRECT(vkCmdBeginRendering, cb, ri);
    int pn = ri->pNext != NULL;
    for (uint32_t k = 0; k < ri->colorAttachmentCount; k++) pn |= ri->pColorAttachments[k].pNext != NULL;
    if (ri->pDepthAttachment) pn |= ri->pDepthAttachment->pNext != NULL;
    if (ri->pStencilAttachment) pn |= ri->pStencilAttachment->pNext != NULL;
    if (pn) FALLBACK(vkCmdBeginRendering, cb, ri);
    size_t na = ri->colorAttachmentCount * sizeof(VkRenderingAttachmentInfo), one = sizeof(VkRenderingAttachmentInfo);
    BEGIN(r_rend, E_vkCmdBeginRendering, A8(na) + 2 * A8(one));
    r->ri = *ri;
    r->ri.pColorAttachments = (void *)cpy(&at, ri->pColorAttachments, na);
    r->ri.pDepthAttachment = ri->pDepthAttachment ? (void *)cpy(&at, ri->pDepthAttachment, one) : NULL;
    r->ri.pStencilAttachment = ri->pStencilAttachment ? (void *)cpy(&at, ri->pStencilAttachment, one) : NULL;
    END();
}
static void VKAPI_CALL e_vkCmdBeginRenderPass(VkCommandBuffer cb, const VkRenderPassBeginInfo *rb, VkSubpassContents sc) {   // (with or without one VkRenderPassAttachmentBeginInfo)
    DIRECT(vkCmdBeginRenderPass, cb, rb, sc);
    const VkRenderPassAttachmentBeginInfo *ab = rb->pNext;
    if (ab && (ab->sType != VK_STRUCTURE_TYPE_RENDER_PASS_ATTACHMENT_BEGIN_INFO || ab->pNext)) FALLBACK(vkCmdBeginRenderPass, cb, rb, sc);
    size_t nv = ab ? ab->attachmentCount * sizeof(VkImageView) : 0, nc = rb->clearValueCount * sizeof(VkClearValue);
    BEGIN(r_rpb, E_vkCmdBeginRenderPass, A8(nv) + A8(nc));
    r->rb = *rb; r->sc = sc;
    r->rb.pClearValues = nc ? (void *)cpy(&at, rb->pClearValues, nc) : NULL;
    if (ab) { r->ab = *ab; r->ab.pAttachments = (void *)cpy(&at, ab->pAttachments, nv); r->rb.pNext = NULL; }   // (pNext set at the replay: the record moves)
    else r->ab.sType = 0;
    END();
}
static void VKAPI_CALL e_vkCmdEndRenderPass(VkCommandBuffer cb) { DIRECT(vkCmdEndRenderPass, cb); BEGIN(r_val, E_vkCmdEndRenderPass, 0); END(); }
static void VKAPI_CALL e_vkCmdEndRendering(VkCommandBuffer cb) { DIRECT(vkCmdEndRendering, cb); BEGIN(r_val, E_vkCmdEndRendering, 0); END(); }
static PnVkbEncBinds g_binds;
static int g_filter_binds;
static void VKAPI_CALL e_vkCmdBindPipeline(VkCommandBuffer cb, VkPipelineBindPoint bp, VkPipeline p) {
    DIRECT(vkCmdBindPipeline, cb, bp, p);
    if (g_filter_binds && pn_vkb_enc_pipeline(&g_binds, bp, (uintptr_t)p)) return;
    BEGIN(r_pipe, E_vkCmdBindPipeline, 0); r->bp = bp; r->p = p; END();
}
static void VKAPI_CALL e_vkCmdBindDescriptorSets(VkCommandBuffer cb, VkPipelineBindPoint bp, VkPipelineLayout l, uint32_t first, uint32_t n, const VkDescriptorSet *s, uint32_t nd, const uint32_t *d) {
    DIRECT(vkCmdBindDescriptorSets, cb, bp, l, first, n, s, nd, d);
    if (g_filter_binds && pn_vkb_enc_sets(&g_binds, bp, (uintptr_t)l, first, n, s, nd)) return;
    BEGIN(r_sets, E_vkCmdBindDescriptorSets, A8(n * sizeof *s) + A8(nd * sizeof *d)); r->bp = bp; r->l = l; r->first = first; r->n = n; r->nd = nd;
    r->s = (void *)cpy(&at, s, n * sizeof *s); r->d = nd ? (void *)cpy(&at, d, nd * sizeof *d) : NULL; END();
}
static void VKAPI_CALL e_vkCmdBindVertexBuffers2(VkCommandBuffer cb, uint32_t first, uint32_t n, const VkBuffer *b, const VkDeviceSize *o, const VkDeviceSize *sz, const VkDeviceSize *st) {
    DIRECT(vkCmdBindVertexBuffers2, cb, first, n, b, o, sz, st);
    size_t a = n * sizeof(VkDeviceSize);
    BEGIN(r_vb, E_vkCmdBindVertexBuffers2, A8(n * sizeof *b) + 3 * A8(a)); r->first = first; r->n = n;
    r->b = (void *)cpy(&at, b, n * sizeof *b); r->o = (void *)cpy(&at, o, a); r->sz = sz ? (void *)cpy(&at, sz, a) : NULL; r->st = st ? (void *)cpy(&at, st, a) : NULL; END();
}
static void VKAPI_CALL e_vkCmdBindIndexBuffer(VkCommandBuffer cb, VkBuffer b, VkDeviceSize o, VkIndexType t) {
    DIRECT(vkCmdBindIndexBuffer, cb, b, o, t); BEGIN(r_ib, E_vkCmdBindIndexBuffer, 0); r->b = b; r->o = o; r->t = t; END();
}
static void VKAPI_CALL e_vkCmdBindIndexBuffer2KHR(VkCommandBuffer cb, VkBuffer b, VkDeviceSize o, VkDeviceSize size, VkIndexType t) {   // bounded draw ranges
    DIRECT(vkCmdBindIndexBuffer2KHR, cb, b, o, size, t); BEGIN(r_ib2, E_vkCmdBindIndexBuffer2KHR, 0); r->b = b; r->o = o; r->size = size; r->t = t; END();
}
static void VKAPI_CALL e_vkCmdDraw(VkCommandBuffer cb, uint32_t n, uint32_t i, uint32_t f, uint32_t fi) {
    DIRECT(vkCmdDraw, cb, n, i, f, fi); BEGIN(r_draw, E_vkCmdDraw, 0); r->a = n; r->b = i; r->c = f; r->d = fi; END();
}
static void VKAPI_CALL e_vkCmdDrawIndexed(VkCommandBuffer cb, uint32_t n, uint32_t i, uint32_t f, int32_t vo, uint32_t fi) {
    DIRECT(vkCmdDrawIndexed, cb, n, i, f, vo, fi); BEGIN(r_draw, E_vkCmdDrawIndexed, 0); r->a = n; r->b = i; r->c = f; r->e = vo; r->f = fi; END();
}
static void VKAPI_CALL e_vkCmdDrawIndirect(VkCommandBuffer cb, VkBuffer b, VkDeviceSize o, uint32_t n, uint32_t st) {
    DIRECT(vkCmdDrawIndirect, cb, b, o, n, st); BEGIN(r_ind, E_vkCmdDrawIndirect, 0); r->b = b; r->o = o; r->n = n; r->st = st; END();
}
static void VKAPI_CALL e_vkCmdDrawIndexedIndirect(VkCommandBuffer cb, VkBuffer b, VkDeviceSize o, uint32_t n, uint32_t st) {
    DIRECT(vkCmdDrawIndexedIndirect, cb, b, o, n, st); BEGIN(r_ind, E_vkCmdDrawIndexedIndirect, 0); r->b = b; r->o = o; r->n = n; r->st = st; END();
}
static void VKAPI_CALL e_vkCmdDrawIndirectCount(VkCommandBuffer cb, VkBuffer b, VkDeviceSize o, VkBuffer c, VkDeviceSize co, uint32_t n, uint32_t st) {
    DIRECT(vkCmdDrawIndirectCount, cb, b, o, c, co, n, st); BEGIN(r_indc, E_vkCmdDrawIndirectCount, 0); r->b = b; r->o = o; r->cb2 = c; r->o2 = co; r->n = n; r->st = st; END();
}
static void VKAPI_CALL e_vkCmdDrawIndexedIndirectCount(VkCommandBuffer cb, VkBuffer b, VkDeviceSize o, VkBuffer c, VkDeviceSize co, uint32_t n, uint32_t st) {
    DIRECT(vkCmdDrawIndexedIndirectCount, cb, b, o, c, co, n, st); BEGIN(r_indc, E_vkCmdDrawIndexedIndirectCount, 0); r->b = b; r->o = o; r->cb2 = c; r->o2 = co; r->n = n; r->st = st; END();
}
static void VKAPI_CALL e_vkCmdDrawMeshTasksEXT(VkCommandBuffer cb, uint32_t x, uint32_t y, uint32_t z) {
    DIRECT(vkCmdDrawMeshTasksEXT, cb, x, y, z); BEGIN(r_draw, E_vkCmdDrawMeshTasksEXT, 0); r->a = x; r->b = y; r->c = z; END();
}
static void VKAPI_CALL e_vkCmdDrawMeshTasksIndirectEXT(VkCommandBuffer cb, VkBuffer b, VkDeviceSize o, uint32_t n, uint32_t st) {
    DIRECT(vkCmdDrawMeshTasksIndirectEXT, cb, b, o, n, st); BEGIN(r_ind, E_vkCmdDrawMeshTasksIndirectEXT, 0); r->b = b; r->o = o; r->n = n; r->st = st; END();
}
static void VKAPI_CALL e_vkCmdDispatch(VkCommandBuffer cb, uint32_t x, uint32_t y, uint32_t z) {
    DIRECT(vkCmdDispatch, cb, x, y, z); BEGIN(r_draw, E_vkCmdDispatch, 0); r->a = x; r->b = y; r->c = z; END();
}
static void VKAPI_CALL e_vkCmdDispatchBase(VkCommandBuffer cb, uint32_t bx, uint32_t by, uint32_t bz, uint32_t x, uint32_t y, uint32_t z) {
    DIRECT(vkCmdDispatchBase, cb, bx, by, bz, x, y, z); BEGIN(r_draw, E_vkCmdDispatchBase, 0); r->a = bx; r->b = by; r->c = bz; r->d = x; r->f = y; r->e = (int32_t)z; END();
}
static void VKAPI_CALL e_vkCmdDispatchIndirect(VkCommandBuffer cb, VkBuffer b, VkDeviceSize o) {
    DIRECT(vkCmdDispatchIndirect, cb, b, o); BEGIN(r_ind, E_vkCmdDispatchIndirect, 0); r->b = b; r->o = o; END();
}
static void VKAPI_CALL e_vkCmdSetViewport(VkCommandBuffer cb, uint32_t first, uint32_t n, const VkViewport *v) {
    DIRECT(vkCmdSetViewport, cb, first, n, v); BEGIN(r_vps, E_vkCmdSetViewport, A8(n * sizeof *v)); r->first = first; r->n = n; r->p = cpy(&at, v, n * sizeof *v); END();
}
static void VKAPI_CALL e_vkCmdSetScissor(VkCommandBuffer cb, uint32_t first, uint32_t n, const VkRect2D *v) {
    DIRECT(vkCmdSetScissor, cb, first, n, v); BEGIN(r_vps, E_vkCmdSetScissor, A8(n * sizeof *v)); r->first = first; r->n = n; r->p = cpy(&at, v, n * sizeof *v); END();
}
#define ONE(f, T) static void VKAPI_CALL e_##f(VkCommandBuffer cb, T v) { DIRECT(f, cb, v); BEGIN(r_val, E_##f, 0); r->v[0] = (uint32_t)v; END(); }
ONE(vkCmdSetCullMode, VkCullModeFlags) ONE(vkCmdSetFrontFace, VkFrontFace) ONE(vkCmdSetPrimitiveTopology, VkPrimitiveTopology)
ONE(vkCmdSetDepthTestEnable, VkBool32) ONE(vkCmdSetDepthWriteEnable, VkBool32) ONE(vkCmdSetDepthCompareOp, VkCompareOp) ONE(vkCmdSetDepthBoundsTestEnable, VkBool32)
ONE(vkCmdSetStencilTestEnable, VkBool32) ONE(vkCmdSetDepthBiasEnable, VkBool32) ONE(vkCmdSetRasterizerDiscardEnable, VkBool32) ONE(vkCmdSetPrimitiveRestartEnable, VkBool32)
ONE(vkCmdSetAttachmentFeedbackLoopEnableEXT, VkImageAspectFlags)   // feedback loops (the aspects)
static void VKAPI_CALL e_vkCmdSetStencilOp(VkCommandBuffer cb, VkStencilFaceFlags fc, VkStencilOp a, VkStencilOp b, VkStencilOp c, VkCompareOp d) {
    DIRECT(vkCmdSetStencilOp, cb, fc, a, b, c, d); BEGIN(r_val, E_vkCmdSetStencilOp, 0); r->v[0] = fc; r->v[1] = a; r->v[2] = b; r->v[3] = c; r->v[4] = d; END();
}
#define TWO(f) static void VKAPI_CALL e_##f(VkCommandBuffer cb, VkStencilFaceFlags fc, uint32_t v) { DIRECT(f, cb, fc, v); BEGIN(r_val, E_##f, 0); r->v[0] = fc; r->v[1] = v; END(); }
TWO(vkCmdSetStencilCompareMask) TWO(vkCmdSetStencilWriteMask) TWO(vkCmdSetStencilReference)
static void VKAPI_CALL e_vkCmdSetDepthBias(VkCommandBuffer cb, float a, float b, float c) {
    DIRECT(vkCmdSetDepthBias, cb, a, b, c); BEGIN(r_val, E_vkCmdSetDepthBias, 0); r->f[0] = a; r->f[1] = b; r->f[2] = c; END();
}
static void VKAPI_CALL e_vkCmdSetBlendConstants(VkCommandBuffer cb, const float c[4]) {
    DIRECT(vkCmdSetBlendConstants, cb, c); BEGIN(r_val, E_vkCmdSetBlendConstants, 0); memcpy(r->f, c, 16); END();
}
static void VKAPI_CALL e_vkCmdSetLineWidth(VkCommandBuffer cb, float w) { DIRECT(vkCmdSetLineWidth, cb, w); BEGIN(r_val, E_vkCmdSetLineWidth, 0); r->f[0] = w; END(); }
static void VKAPI_CALL e_vkCmdPushDescriptorSetKHR(VkCommandBuffer cb, VkPipelineBindPoint bp, VkPipelineLayout l, uint32_t set, uint32_t n, const VkWriteDescriptorSet *w) {
    DIRECT(vkCmdPushDescriptorSetKHR, cb, bp, l, set, n, w);
    if (g_filter_binds) pn_vkb_enc_write(&g_binds, bp, (uintptr_t)l, set);
    size_t extra = pn_vkb_writes_size(w, n);   // (rt-vk-backend exec/writes.rs)
    if (extra == SIZE_MAX) FALLBACK(vkCmdPushDescriptorSetKHR, cb, bp, l, set, n, w);
    BEGIN(r_push, E_vkCmdPushDescriptorSetKHR, extra); r->bp = bp; r->l = l; r->set = set; r->n = n; r->w = (void *)at;
    pn_vkb_writes_copy(at, w, n);
    END();
}
void vka_enc_update_bind_set(VkCommandBuffer cb, VkPipelineBindPoint bp, VkPipelineLayout l, VkDescriptorSet set, uint32_t n, const VkWriteDescriptorSet *w) {
    size_t extra = pn_vkb_writes_size(w, n);
    int m = mine(cb);
    if (m && g_filter_binds) pn_vkb_enc_write(&g_binds, bp, (uintptr_t)l, 0);
    if (!m || extra == SIZE_MAX) {
        if (m) { pn_vkb_enc_note_direct(); vka_enc_sync(); }
        if (n) vk.vkUpdateDescriptorSets(V.dev, n, w, 0, NULL);
        R.vkCmdBindDescriptorSets(cb, bp, l, 0, 1, &set, 0, NULL); return;
    }
    BEGIN(r_updbind, E_UpdateBindSet, extra); r->bp = bp; r->l = l; r->set = set; r->n = n; r->w = (void *)at;
    pn_vkb_writes_copy(at, w, n);
    END();
}
static void VKAPI_CALL e_vkCmdSetVertexInputEXT(VkCommandBuffer cb, uint32_t nb, const VkVertexInputBindingDescription2EXT *b, uint32_t na, const VkVertexInputAttributeDescription2EXT *a) {
    DIRECT(vkCmdSetVertexInputEXT, cb, nb, b, na, a);
    for (uint32_t k = 0; k < nb; k++) if (b[k].pNext) FALLBACK(vkCmdSetVertexInputEXT, cb, nb, b, na, a);
    for (uint32_t k = 0; k < na; k++) if (a[k].pNext) FALLBACK(vkCmdSetVertexInputEXT, cb, nb, b, na, a);
    BEGIN(r_vin, E_vkCmdSetVertexInputEXT, A8(nb * sizeof *b) + A8(na * sizeof *a)); r->nb = nb; r->na = na; r->b = (void *)cpy(&at, b, nb * sizeof *b); r->a = (void *)cpy(&at, a, na * sizeof *a); END();
}
static void VKAPI_CALL e_vkCmdPushConstants(VkCommandBuffer cb, VkPipelineLayout l, VkShaderStageFlags st, uint32_t o, uint32_t n, const void *p) {
    DIRECT(vkCmdPushConstants, cb, l, st, o, n, p);
    if (g_filter_binds) { pn_vkb_enc_write(&g_binds, 0, 0, 1); pn_vkb_enc_write(&g_binds, 1, 0, 1); }
    BEGIN(r_pc, E_vkCmdPushConstants, A8(n)); r->l = l; r->st = st; r->o = o; r->n = n; r->p = cpy(&at, p, n); END();
}
static void VKAPI_CALL e_vkCmdBeginQuery(VkCommandBuffer cb, VkQueryPool qp, uint32_t q, VkQueryControlFlags f) {   // query opcodes (#263)
    DIRECT(vkCmdBeginQuery, cb, qp, q, f); BEGIN(r_qry, E_vkCmdBeginQuery, 0); r->qp = qp; r->q = q; r->f = f; END();
}
static void VKAPI_CALL e_vkCmdEndQuery(VkCommandBuffer cb, VkQueryPool qp, uint32_t q) {
    DIRECT(vkCmdEndQuery, cb, qp, q); BEGIN(r_qry, E_vkCmdEndQuery, 0); r->qp = qp; r->q = q; END();
}

// ---------- The encoder thread ----------
static void run(const hdr *h) {
    #define C(T) const T *r = (const T *)h; (void)r
    switch (h->id) {
    case E_vkCmdPipelineBarrier: { C(r_bar); R.vkCmdPipelineBarrier(r->cb, r->s, r->d, r->f, r->nm, r->nm ? r->m : NULL, r->nb, r->nb ? r->b : NULL, r->ni, r->ni ? r->i : NULL); break; }
    case E_vkCmdCopyBuffer: { C(r_cpb); R.vkCmdCopyBuffer(r->cb, r->s, r->d, r->n, r->r); break; }
    case E_vkCmdUpdateBuffer: { C(r_upd); R.vkCmdUpdateBuffer(r->cb, r->d, r->o, r->n, r->p); break; }
    case E_vkCmdFillBuffer: { C(r_fill); R.vkCmdFillBuffer(r->cb, r->d, r->o, r->n, r->v); break; }
    case E_vkCmdCopyBufferToImage: { C(r_b2i); R.vkCmdCopyBufferToImage(r->cb, r->b, r->im, r->l, r->n, r->r); break; }
    case E_vkCmdCopyImageToBuffer: { C(r_b2i); R.vkCmdCopyImageToBuffer(r->cb, r->im, r->l, r->b, r->n, r->r); break; }
    case E_vkCmdCopyImage: { C(r_i2i); R.vkCmdCopyImage(r->cb, r->s, r->sl, r->d, r->dl, r->n, r->r); break; }
    case E_vkCmdBlitImage: { C(r_i2i); R.vkCmdBlitImage(r->cb, r->s, r->sl, r->d, r->dl, r->n, r->r, r->f); break; }
    case E_vkCmdResolveImage: { C(r_i2i); R.vkCmdResolveImage(r->cb, r->s, r->sl, r->d, r->dl, r->n, r->r); break; }
    case E_vkCmdClearColorImage: { C(r_clr); R.vkCmdClearColorImage(r->cb, r->im, r->l, &r->v.color, r->n, r->r); break; }
    case E_vkCmdClearDepthStencilImage: { C(r_clr); R.vkCmdClearDepthStencilImage(r->cb, r->im, r->l, &r->v.depthStencil, r->n, r->r); break; }
    case E_vkCmdClearAttachments: { C(r_clra); R.vkCmdClearAttachments(r->cb, r->na, r->a, r->nr, r->r); break; }
    case E_vkCmdBeginRendering: { C(r_rend); R.vkCmdBeginRendering(r->cb, &r->ri); break; }
    case E_vkCmdEndRendering: { C(r_val); R.vkCmdEndRendering(r->cb); break; }
    case E_vkCmdBeginRenderPass: { C(r_rpb); VkRenderPassBeginInfo rb = r->rb; if (r->ab.sType) rb.pNext = &r->ab; R.vkCmdBeginRenderPass(r->cb, &rb, r->sc); break; }
    case E_vkCmdEndRenderPass: { C(r_val); R.vkCmdEndRenderPass(r->cb); break; }
    case E_vkCmdBindPipeline: { C(r_pipe); R.vkCmdBindPipeline(r->cb, r->bp, r->p); break; }
    case E_vkCmdBindDescriptorSets: { C(r_sets); R.vkCmdBindDescriptorSets(r->cb, r->bp, r->l, r->first, r->n, r->s, r->nd, r->d); break; }
    case E_vkCmdBindVertexBuffers2: { C(r_vb); R.vkCmdBindVertexBuffers2(r->cb, r->first, r->n, r->b, r->o, r->sz, r->st); break; }
    case E_vkCmdBindIndexBuffer: { C(r_ib); R.vkCmdBindIndexBuffer(r->cb, r->b, r->o, r->t); break; }
    case E_vkCmdBindIndexBuffer2KHR: { C(r_ib2); R.vkCmdBindIndexBuffer2KHR(r->cb, r->b, r->o, r->size, r->t); break; }   // bounded draw ranges
    case E_vkCmdDraw: { C(r_draw); R.vkCmdDraw(r->cb, r->a, r->b, r->c, r->d); break; }
    case E_vkCmdDrawIndexed: { C(r_draw); R.vkCmdDrawIndexed(r->cb, r->a, r->b, r->c, r->e, r->f); break; }
    case E_vkCmdDrawIndirect: { C(r_ind); R.vkCmdDrawIndirect(r->cb, r->b, r->o, r->n, r->st); break; }
    case E_vkCmdDrawIndexedIndirect: { C(r_ind); R.vkCmdDrawIndexedIndirect(r->cb, r->b, r->o, r->n, r->st); break; }
    case E_vkCmdDrawIndirectCount: { C(r_indc); R.vkCmdDrawIndirectCount(r->cb, r->b, r->o, r->cb2, r->o2, r->n, r->st); break; }
    case E_vkCmdDrawIndexedIndirectCount: { C(r_indc); R.vkCmdDrawIndexedIndirectCount(r->cb, r->b, r->o, r->cb2, r->o2, r->n, r->st); break; }
    case E_vkCmdDispatch: { C(r_draw); R.vkCmdDispatch(r->cb, r->a, r->b, r->c); break; }
    case E_vkCmdDrawMeshTasksEXT: { C(r_draw); R.vkCmdDrawMeshTasksEXT(r->cb, r->a, r->b, r->c); break; }
    case E_vkCmdDrawMeshTasksIndirectEXT: { C(r_ind); R.vkCmdDrawMeshTasksIndirectEXT(r->cb, r->b, r->o, r->n, r->st); break; }
    case E_vkCmdDispatchBase: { C(r_draw); R.vkCmdDispatchBase(r->cb, r->a, r->b, r->c, r->d, r->f, (uint32_t)r->e); break; }
    case E_vkCmdDispatchIndirect: { C(r_ind); R.vkCmdDispatchIndirect(r->cb, r->b, r->o); break; }
    case E_vkCmdSetViewport: { C(r_vps); R.vkCmdSetViewport(r->cb, r->first, r->n, r->p); break; }
    case E_vkCmdSetScissor: { C(r_vps); R.vkCmdSetScissor(r->cb, r->first, r->n, r->p); break; }
    case E_vkCmdSetCullMode: { C(r_val); R.vkCmdSetCullMode(r->cb, r->v[0]); break; }
    case E_vkCmdSetFrontFace: { C(r_val); R.vkCmdSetFrontFace(r->cb, (VkFrontFace)r->v[0]); break; }
    case E_vkCmdSetPrimitiveTopology: { C(r_val); R.vkCmdSetPrimitiveTopology(r->cb, (VkPrimitiveTopology)r->v[0]); break; }
    case E_vkCmdSetDepthTestEnable: { C(r_val); R.vkCmdSetDepthTestEnable(r->cb, r->v[0]); break; }
    case E_vkCmdSetDepthWriteEnable: { C(r_val); R.vkCmdSetDepthWriteEnable(r->cb, r->v[0]); break; }
    case E_vkCmdSetDepthCompareOp: { C(r_val); R.vkCmdSetDepthCompareOp(r->cb, (VkCompareOp)r->v[0]); break; }
    case E_vkCmdSetDepthBoundsTestEnable: { C(r_val); R.vkCmdSetDepthBoundsTestEnable(r->cb, r->v[0]); break; }
    case E_vkCmdSetStencilTestEnable: { C(r_val); R.vkCmdSetStencilTestEnable(r->cb, r->v[0]); break; }
    case E_vkCmdSetStencilOp: { C(r_val); R.vkCmdSetStencilOp(r->cb, r->v[0], (VkStencilOp)r->v[1], (VkStencilOp)r->v[2], (VkStencilOp)r->v[3], (VkCompareOp)r->v[4]); break; }
    case E_vkCmdSetStencilCompareMask: { C(r_val); R.vkCmdSetStencilCompareMask(r->cb, r->v[0], r->v[1]); break; }
    case E_vkCmdSetStencilWriteMask: { C(r_val); R.vkCmdSetStencilWriteMask(r->cb, r->v[0], r->v[1]); break; }
    case E_vkCmdSetStencilReference: { C(r_val); R.vkCmdSetStencilReference(r->cb, r->v[0], r->v[1]); break; }
    case E_vkCmdSetDepthBias: { C(r_val); R.vkCmdSetDepthBias(r->cb, r->f[0], r->f[1], r->f[2]); break; }
    case E_vkCmdSetDepthBiasEnable: { C(r_val); R.vkCmdSetDepthBiasEnable(r->cb, r->v[0]); break; }
    case E_vkCmdSetRasterizerDiscardEnable: { C(r_val); R.vkCmdSetRasterizerDiscardEnable(r->cb, r->v[0]); break; }
    case E_vkCmdSetPrimitiveRestartEnable: { C(r_val); R.vkCmdSetPrimitiveRestartEnable(r->cb, r->v[0]); break; }
    case E_vkCmdSetBlendConstants: { C(r_val); R.vkCmdSetBlendConstants(r->cb, r->f); break; }
    case E_vkCmdSetLineWidth: { C(r_val); R.vkCmdSetLineWidth(r->cb, r->f[0]); break; }
    case E_vkCmdPushDescriptorSetKHR: { C(r_push); R.vkCmdPushDescriptorSetKHR(r->cb, r->bp, r->l, r->set, r->n, r->w); break; }
    case E_UpdateBindSet: { C(r_updbind); if (r->n) vk.vkUpdateDescriptorSets(V.dev, r->n, r->w, 0, NULL); R.vkCmdBindDescriptorSets(r->cb, r->bp, r->l, 0, 1, &r->set, 0, NULL); break; }
    case E_vkCmdSetVertexInputEXT: { C(r_vin); R.vkCmdSetVertexInputEXT(r->cb, r->nb, r->b, r->na, r->a); break; }
    case E_vkCmdPushConstants: { C(r_pc); R.vkCmdPushConstants(r->cb, r->l, r->st, r->o, r->n, r->p); break; }
    case E_vkCmdBeginQuery: { C(r_qry); R.vkCmdBeginQuery(r->cb, r->qp, r->q, r->f); break; }
    case E_vkCmdEndQuery: { C(r_qry); R.vkCmdEndQuery(r->cb, r->qp, r->q); break; }
    case E_vkCmdSetAttachmentFeedbackLoopEnableEXT: { C(r_val); R.vkCmdSetAttachmentFeedbackLoopEnableEXT(r->cb, r->v[0]); break; }   // feedback loops
    case E_SUBMIT: { C(r_call);   // in the order of the parts, whichever thread recorded them
        pn_vkb_enc_turn_wait(r->turn);
        r->fn((const uint8_t *)r + A8(sizeof *r));
        pn_vkb_enc_turn_done(r->turn);
        break; }
    case E_RESET: { C(r_val); vk.vkResetCommandBuffer(r->cb, 0); break; }
    case E_CALL: { C(r_call); r->fn((const uint8_t *)r + A8(sizeof *r)); break; }
    default: break;
    }
    #undef C
}
void vka_perf_thread(int nice);
int vka_enc_tid(void) { return pn_vkb_enc_lane_tid(0); }   // (the first one's)
#define KADD(a, v) atomic_store_explicit(&(a), atomic_load_explicit(&(a), memory_order_relaxed) + (v), memory_order_relaxed)
static void *enc_main(void *arg) {
    uint32_t lane = (uint32_t)(uintptr_t)arg;
    const char *name = lane == 0 ? "vk-enc" : "vk-enc2";
    pthread_setname_np(pthread_self(), name); vka_fp_host(name);
    vka_perf_thread(-8);   // the ADPF session and the replay thread's priority
    pn_vkb_enc_lane_set_tid(lane, gettid());
    uint8_t *ring = pn_vkb_enc_ring_ptr(lane);
    uint64_t t = 0, tpub = 0; uint32_t samp = 0, id = 0;
    for (;;) {
        uint64_t h = pn_vkb_enc_consumer_poll(lane, t, id);
        uint64_t b0 = pn_vkb_enc_mono_ns();
        while (t != h) {
            const hdr *r = (const hdr *)(ring + t % PN_VKB_ENC_RING);
            if (r->id != E_WRAP) {
                id = r->id < E_N ? r->id : 0; KADD(g_kinds[lane][id].n, 1);
                pn_vkb_enc_lane_set_running(lane, (int)r->id);
                if (++samp >= 16) { samp = 0; uint64_t c0 = pn_vkb_enc_cnt(); run(r); KADD(g_kinds[lane][id].ticks, pn_vkb_enc_cnt() - c0); KADD(g_kinds[lane][id].timed, 1); } else run(r);
                pn_vkb_enc_lane_set_running(lane, 0);
            }
            t += r->size;
            h = pn_vkb_enc_consumer_advance(lane, t, &tpub, h);
        }
        pn_vkb_enc_note_busy(pn_vkb_enc_mono_ns() - b0);
    }
    return NULL;
}

// ---------- Interface ----------
#define ENC_HOOK(f) R.f = vk.f; if (R.f) vk.f = e_##f;
void vka_enc_install(void) {   // vka_dev.c, once the device's entry points are loaded
    static int done; if (done) return; done = 1;
    ENC_FNS(ENC_HOOK)
}
static int up(uint32_t lane) {
    int st = pn_vkb_enc_lane_up(lane);
    if (st) return st > 0;
    pthread_t th;
    if (!pn_vkb_enc_ring_alloc(lane) || pthread_create(&th, NULL, enc_main, (void *)(uintptr_t)lane)) {
        VRED("cannot start the command encoder thread: %s", lane == 0 ? "the replay thread records directly" : "the first one records all");
        pn_vkb_enc_lane_set_up(lane, -1);
        return 0;
    }
    pthread_detach(th); pn_vkb_enc_lane_set_up(lane, 1);
    VLOG("command encoder: %s", lane == 0 ? "the replay thread's Vulkan commands are recorded on a thread of their own (DM_VK_ENC=0: on the replay thread)" : "a submission's parts are recorded on two threads (DM_VK_ENC_THREADS=1: on one)");
    return 1;
}
void vka_enc_sync(void) {
    g_binds = (PnVkbEncBinds){0};
    pn_vkb_enc_sync_lanes();
}
// The replay thread starts recording cb (after vkBeginCommandBuffer): its calls go through the ring when DM_VK_ENC is on
void vka_enc_start(VkCommandBuffer cb) {
    vka_enc_sync();
    extern int vka_gp_active;
    if (!ENC_LIVE_BOOL(enc_enabled, 1) || vka_gp_active || vka_nan_on() || vka_texstats_on() || !up(0)) { atomic_store(&g_ecb, VK_NULL_HANDLE); return; }
    uint32_t nt = ENC_LIVE_U32(enc_threads, 0u);   // live: from this submission; 0: the driver decides
    int two = (nt ? nt > 1 : vka_hal_defaults()->enc_two) && up(1);
    pn_vkb_enc_lane_set_active(0);
    pn_vkb_enc_config(two, ENC_LIVE_U32(enc_batch, 4096u), ENC_LIVE_U32(enc_spin_us, 200u), ENC_LIVE_U32(enc_tail_every, 16384u));
    int filter = (int32_t)ENC_LIVE_U32(dyn_filter, -1);
    g_filter_binds = ENC_LIVE_BOOL(enc_binds, 0) && (filter < 0 ? vka_hal_defaults()->dyn_filter : filter) == 1;
    atomic_store(&g_ecb, cb);
}
// Before vkEndCommandBuffer, a submit, or any other use of the command buffer or its pool: every call made
void vka_enc_stop(void) {
    if (!atomic_load_explicit(&g_ecb, memory_order_relaxed)) return;
    vka_enc_sync();
    atomic_store(&g_ecb, VK_NULL_HANDLE);
}
int vka_enc_on(void) { return atomic_load_explicit(&g_ecb, memory_order_relaxed) != VK_NULL_HANDLE; }
// fn(arg copy) on the encoder thread, in order with the deferred calls (1); 0 = the encoder is off: the caller makes the call itself
int vka_enc_call(void (*fn)(const void *), const void *arg, size_t n) {
    VkCommandBuffer cb = atomic_load_explicit(&g_ecb, memory_order_relaxed); if (!cb) return 0;
    g_binds = (PnVkbEncBinds){0};
    BEGIN(r_call, E_CALL, A8(n)); r->fn = fn; cpy(&at, arg, n); END();
    return 1;
}
// The part in progress ends (vka_exec.c chunk): submit(a) hands it to the queue, and the replay thread goes on in next, which begin(b) makes ready. With two encoder
// threads next is the other's, from the other command pool. 0 = the encoder is off: the caller does both itself
int vka_enc_part(VkCommandBuffer next, void (*submit)(const void *), const void *a, void (*begin)(const void *), const void *b, size_t n) {
    VkCommandBuffer cb = atomic_load_explicit(&g_ecb, memory_order_relaxed); if (!cb) return 0;
    BEGIN(r_call, E_SUBMIT, A8(n)); r->fn = submit; r->turn = pn_vkb_enc_next_part(); cpy(&at, a, n); END();
    if (pn_vkb_enc_two()) { flush_pub(); pn_vkb_enc_lane_toggle_active(); }
    vka_enc_call(begin, b, n);
    atomic_store(&g_ecb, next); flush_pub();   // (the part's submit handed over at once)
    return 1;
}
// Nothing is being recorded, and the GPU is done with a submission whose parts were recorded into cb and more: each is reset now, by the thread that has its pool.
// Qualcomm's driver takes about 0.5 ms a part for that and up to 2 ms for a submission's first, which the start of the next submission waited for. vka_enc_sync before their use
void vka_enc_reset_ahead(VkCommandBuffer cb, const VkCommandBuffer *more, int n) {
    if (!pn_vkb_enc_two()) return;
    for (int i = 0; i <= n && cb; cb = i < n ? more[i] : VK_NULL_HANDLE, i++) {
        pn_vkb_enc_lane_set_active((uint32_t)(i & 1));
        BEGIN(r_val, E_RESET, 0);
        END();
        flush_pub();
    }
}
// The pace line's view of the encoder: per frame, the time of each kind of call and their counts, since the last reading (rt-vk-backend diag/encoder.rs)
void vka_enc_pace(char *b, size_t n, double frames) {
    #define ENC_NAME(f) #f,
    static const char *const names[E_N] = {"", "call", "submit", "reset", "vkUpdateDescriptorSets", ENC_FNS(ENC_NAME)};
    pn_vkb_enc_pace(names, g_kinds[0], g_kinds[1], E_N, frames, b, n);
}
void vka_enc_stats(char *b, size_t n, double frames) {   // per frame
    PnVkbEncStats t = {0};
    pn_vkb_enc_stats_take(&t);
    pn_vkb_enc_stats(&t, frames, b, n);
}
