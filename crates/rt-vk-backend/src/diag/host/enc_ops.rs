// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 davdxpx
//! Command encoder Vulkan hook table, record packing, and worker dispatch migrated from
//! `engine/gfx/vk_android/vka_enc.c`.

use super::replay::*;
use super::say;
use crate::diag::pn_vkb_gp_active;
use crate::enc::{
    PnVkbEncHdr, pn_vkb_enc_config, pn_vkb_enc_lane_set_active, pn_vkb_enc_lane_tid,
    pn_vkb_enc_lane_up, pn_vkb_enc_note_direct, pn_vkb_enc_stats_take, pn_vkb_enc_sync_lanes,
    pn_vkb_enc_turn_done, pn_vkb_enc_turn_wait, pn_vkb_enc_waits, rec_alloc_fast, rec_done_fast,
};
use crate::enc_binds::{PnVkbEncBinds, pn_vkb_enc_pipeline, pn_vkb_enc_sets, pn_vkb_enc_write};
use crate::enc_worker::{
    ecb_get, pn_vkb_enc_call_rec, pn_vkb_enc_ecb_set, pn_vkb_enc_on, pn_vkb_enc_pace_fmt,
    pn_vkb_enc_part_rec, pn_vkb_enc_reset_ahead_rec, pn_vkb_enc_stop_worker, pn_vkb_enc_worker_up,
};
use crate::exec::writes::{pn_vkb_writes_copy, pn_vkb_writes_size};
use core::cell::RefCell;
use core::ffi::{c_char, c_int, c_void};
use core::ptr::{copy_nonoverlapping, null, null_mut};
use core::sync::atomic::{AtomicBool, AtomicPtr, AtomicU64, Ordering::*};
use rt_gpu_hal::PnBackendDefaults;

unsafe extern "C" {
    fn vka_fn_slot(name: *const c_char) -> *mut *mut c_void;
    fn vka_fp_host(who: *const c_char) -> u64;
    fn vka_perf_thread(nice: c_int);
    fn vka_nan_on() -> c_int;
    fn vka_texstats_on() -> c_int;
    fn vka_hal_defaults() -> *const PnBackendDefaults;
}

#[cfg(not(test))]
#[inline]
fn replay_device() -> *mut c_void {
    vka_replay_device().device
}

#[cfg(test)]
#[inline]
fn replay_device() -> *mut c_void {
    null_mut()
}

const E_WRAP: u32 = 0;
const E_CALL: u32 = 1;
const E_SUBMIT: u32 = 2;
const E_RESET: u32 = 3;
const E_UPDATE_BIND_SET: u32 = 4;
const E_FIRST_FN: u32 = 5;

macro_rules! enc_ids {
    ($($idx:literal => $name:ident => $vk:literal),+ $(,)?) => {
        $(
            #[allow(non_upper_case_globals)]
            const $name: u32 = E_FIRST_FN + $idx;
        )+
        const E_N: usize = E_FIRST_FN as usize + [$(stringify!($name)),+].len();
        const ENC_NAMES: [*const c_char; E_N] = [
            c"".as_ptr(),
            c"call".as_ptr(),
            c"submit".as_ptr(),
            c"reset".as_ptr(),
            c"vkUpdateDescriptorSets".as_ptr(),
            $(concat!($vk, "\0").as_ptr().cast(),)+
        ];
    };
}

enc_ids! {
    0 => E_vkCmdPipelineBarrier => "vkCmdPipelineBarrier",
    1 => E_vkCmdCopyBuffer => "vkCmdCopyBuffer",
    2 => E_vkCmdUpdateBuffer => "vkCmdUpdateBuffer",
    3 => E_vkCmdFillBuffer => "vkCmdFillBuffer",
    4 => E_vkCmdCopyBufferToImage => "vkCmdCopyBufferToImage",
    5 => E_vkCmdCopyImageToBuffer => "vkCmdCopyImageToBuffer",
    6 => E_vkCmdCopyImage => "vkCmdCopyImage",
    7 => E_vkCmdBlitImage => "vkCmdBlitImage",
    8 => E_vkCmdResolveImage => "vkCmdResolveImage",
    9 => E_vkCmdClearColorImage => "vkCmdClearColorImage",
    10 => E_vkCmdClearDepthStencilImage => "vkCmdClearDepthStencilImage",
    11 => E_vkCmdClearAttachments => "vkCmdClearAttachments",
    12 => E_vkCmdBeginRendering => "vkCmdBeginRendering",
    13 => E_vkCmdEndRendering => "vkCmdEndRendering",
    14 => E_vkCmdBeginRenderPass => "vkCmdBeginRenderPass",
    15 => E_vkCmdEndRenderPass => "vkCmdEndRenderPass",
    16 => E_vkCmdBindPipeline => "vkCmdBindPipeline",
    17 => E_vkCmdBindDescriptorSets => "vkCmdBindDescriptorSets",
    18 => E_vkCmdBindVertexBuffers2 => "vkCmdBindVertexBuffers2",
    19 => E_vkCmdBindIndexBuffer => "vkCmdBindIndexBuffer",
    20 => E_vkCmdBindIndexBuffer2KHR => "vkCmdBindIndexBuffer2KHR",
    21 => E_vkCmdDraw => "vkCmdDraw",
    22 => E_vkCmdDrawIndexed => "vkCmdDrawIndexed",
    23 => E_vkCmdDrawIndirect => "vkCmdDrawIndirect",
    24 => E_vkCmdDrawIndexedIndirect => "vkCmdDrawIndexedIndirect",
    25 => E_vkCmdDispatch => "vkCmdDispatch",
    26 => E_vkCmdDispatchIndirect => "vkCmdDispatchIndirect",
    27 => E_vkCmdDispatchBase => "vkCmdDispatchBase",
    28 => E_vkCmdSetViewport => "vkCmdSetViewport",
    29 => E_vkCmdSetScissor => "vkCmdSetScissor",
    30 => E_vkCmdSetCullMode => "vkCmdSetCullMode",
    31 => E_vkCmdSetFrontFace => "vkCmdSetFrontFace",
    32 => E_vkCmdSetPrimitiveTopology => "vkCmdSetPrimitiveTopology",
    33 => E_vkCmdSetDepthTestEnable => "vkCmdSetDepthTestEnable",
    34 => E_vkCmdSetDepthWriteEnable => "vkCmdSetDepthWriteEnable",
    35 => E_vkCmdSetDepthCompareOp => "vkCmdSetDepthCompareOp",
    36 => E_vkCmdSetDepthBoundsTestEnable => "vkCmdSetDepthBoundsTestEnable",
    37 => E_vkCmdSetStencilTestEnable => "vkCmdSetStencilTestEnable",
    38 => E_vkCmdSetStencilOp => "vkCmdSetStencilOp",
    39 => E_vkCmdSetStencilCompareMask => "vkCmdSetStencilCompareMask",
    40 => E_vkCmdSetStencilWriteMask => "vkCmdSetStencilWriteMask",
    41 => E_vkCmdSetStencilReference => "vkCmdSetStencilReference",
    42 => E_vkCmdSetDepthBias => "vkCmdSetDepthBias",
    43 => E_vkCmdSetDepthBiasEnable => "vkCmdSetDepthBiasEnable",
    44 => E_vkCmdSetRasterizerDiscardEnable => "vkCmdSetRasterizerDiscardEnable",
    45 => E_vkCmdSetPrimitiveRestartEnable => "vkCmdSetPrimitiveRestartEnable",
    46 => E_vkCmdSetBlendConstants => "vkCmdSetBlendConstants",
    47 => E_vkCmdSetLineWidth => "vkCmdSetLineWidth",
    48 => E_vkCmdPushDescriptorSetKHR => "vkCmdPushDescriptorSetKHR",
    49 => E_vkCmdSetVertexInputEXT => "vkCmdSetVertexInputEXT",
    50 => E_vkCmdPushConstants => "vkCmdPushConstants",
    51 => E_vkCmdDrawMeshTasksEXT => "vkCmdDrawMeshTasksEXT",
    52 => E_vkCmdDrawMeshTasksIndirectEXT => "vkCmdDrawMeshTasksIndirectEXT",
    53 => E_vkCmdDrawIndirectCount => "vkCmdDrawIndirectCount",
    54 => E_vkCmdDrawIndexedIndirectCount => "vkCmdDrawIndexedIndirectCount",
    55 => E_vkCmdBeginQuery => "vkCmdBeginQuery",
    56 => E_vkCmdEndQuery => "vkCmdEndQuery",
    57 => E_vkCmdSetAttachmentFeedbackLoopEnableEXT => "vkCmdSetAttachmentFeedbackLoopEnableEXT",
}

struct RealTable {
    fns: [AtomicPtr<c_void>; E_N],
    update_sets: AtomicPtr<c_void>,
    reset_cb: AtomicPtr<c_void>,
}

impl RealTable {
    const fn new() -> Self {
        Self {
            fns: [const { AtomicPtr::new(null_mut()) }; E_N],
            update_sets: AtomicPtr::new(null_mut()),
            reset_cb: AtomicPtr::new(null_mut()),
        }
    }

    fn get(&self, id: u32) -> *mut c_void {
        self.fns[id as usize].load(Relaxed)
    }
}

static REAL: RealTable = RealTable::new();
static INSTALLED: AtomicBool = AtomicBool::new(false);
static FILTER_BINDS: AtomicBool = AtomicBool::new(false);
static BINDS_GEN: AtomicU64 = AtomicU64::new(0);
thread_local! {
    static BINDS: RefCell<(u64, PnVkbEncBinds)> = const { RefCell::new((0, PnVkbEncBinds::new())) };
}

#[inline]
fn with_binds<R>(f: impl FnOnce(&mut PnVkbEncBinds) -> R) -> R {
    let cur_gen = BINDS_GEN.load(Relaxed);
    BINDS.with(|cell| {
        let mut guard = cell.borrow_mut();
        if guard.0 != cur_gen {
            guard.0 = cur_gen;
            guard.1 = PnVkbEncBinds::new();
        }
        f(&mut guard.1)
    })
}

fn checked_a8(n: usize) -> Option<usize> {
    n.checked_add(7).map(|v| v & !7)
}

fn checked_scaled(count: u32, stride: usize) -> Option<(usize, usize)> {
    let sz = (count as usize).checked_mul(stride)?;
    let pad = checked_a8(sz)?;
    Some((sz, pad))
}

fn checked_add_extra(parts: &[usize]) -> Option<usize> {
    let mut sum = 0usize;
    for &p in parts {
        sum = sum.checked_add(p)?;
    }
    Some(sum)
}

#[inline]
fn is_mine(cb: *mut c_void) -> bool {
    !cb.is_null() && cb == ecb_get()
}

#[inline]
fn clear_binds() {
    BINDS_GEN.fetch_add(1, Relaxed);
}

unsafe fn copy_chunk(at: &mut *mut u8, src: *const c_void, n: usize) -> *mut c_void {
    let dst = *at;
    if n != 0 && !src.is_null() {
        // SAFETY: caller sized record buffer via `rec_alloc` for `n` bytes at `at`.
        unsafe { copy_nonoverlapping(src.cast::<u8>(), dst, n) };
    }
    let step = checked_a8(n).expect("copy_chunk size overflow");
    // SAFETY: caller reserved `checked_a8(n)` bytes.
    *at = unsafe { dst.add(step) };
    dst.cast()
}

// Verified LP64 sizes against `third_party/vulkan-headers/include/vulkan/vulkan_core.h`.
const SZ_MEM_BAR: usize = 24;
const SZ_BUF_BAR: usize = 56;
const SZ_IMG_BAR: usize = 72;
const SZ_BUF_COPY: usize = 24;
const SZ_BUF_IMG_COPY: usize = 56;
const SZ_IMG_COPY: usize = 68;
const SZ_IMG_BLIT: usize = 80;
const SZ_IMG_RESOLVE: usize = 68;
const SZ_CLEAR_ATT: usize = 24;
const SZ_CLEAR_RECT: usize = 24;
const SZ_IMG_RANGE: usize = 20;
const SZ_REND_ATT: usize = 72;
const SZ_VIEWPORT: usize = 24;
const SZ_RECT2D: usize = 16;
const SZ_VIN_BIND: usize = 32;
const SZ_VIN_ATTR: usize = 32;
const OFF_PNEXT: usize = 8;
const VK_STYPE_RP_ATT_BEGIN: i32 = 1000108003;

#[repr(C, align(8))]
#[derive(Clone, Copy)]
struct VkRenderingInfoRaw {
    bytes: [u8; 72],
}

#[repr(C, align(8))]
#[derive(Clone, Copy)]
struct VkRpBeginRaw {
    bytes: [u8; 64],
}

#[repr(C, align(8))]
#[derive(Clone, Copy)]
struct VkRpAttBeginRaw {
    bytes: [u8; 32],
}

const _: () = {
    assert!(core::mem::align_of::<VkRenderingInfoRaw>() == 8);
    assert!(core::mem::align_of::<VkRpBeginRaw>() == 8);
    assert!(core::mem::align_of::<VkRpAttBeginRaw>() == 8);
};

unsafe fn read_ptr_at(base: *const u8, off: usize) -> *mut c_void {
    // SAFETY: aligned offset inside valid Vulkan struct.
    unsafe { base.add(off).cast::<*mut c_void>().read() }
}

unsafe fn write_ptr_at(base: *mut u8, off: usize, val: *mut c_void) {
    // SAFETY: aligned offset inside valid Vulkan struct copy.
    unsafe { base.add(off).cast::<*mut c_void>().write(val) };
}

unsafe fn read_u32_at(base: *const u8, off: usize) -> u32 {
    // SAFETY: aligned offset inside valid Vulkan struct.
    unsafe { base.add(off).cast::<u32>().read() }
}

#[repr(C)]
struct RBar {
    h: PnVkbEncHdr,
    cb: *mut c_void,
    s: u32,
    d: u32,
    f: u32,
    nm: u32,
    nb: u32,
    ni: u32,
    m: *const c_void,
    b: *const c_void,
    i: *const c_void,
}

#[repr(C)]
struct RCpb {
    h: PnVkbEncHdr,
    cb: *mut c_void,
    s: *mut c_void,
    d: *mut c_void,
    n: u32,
    r: *const c_void,
}

#[repr(C)]
struct RUpd {
    h: PnVkbEncHdr,
    cb: *mut c_void,
    d: *mut c_void,
    o: u64,
    n: u64,
    p: *const c_void,
}

#[repr(C)]
struct RFill {
    h: PnVkbEncHdr,
    cb: *mut c_void,
    d: *mut c_void,
    o: u64,
    n: u64,
    v: u32,
}

#[repr(C)]
struct RB2i {
    h: PnVkbEncHdr,
    cb: *mut c_void,
    b: *mut c_void,
    im: *mut c_void,
    l: u32,
    n: u32,
    r: *const c_void,
}

#[repr(C)]
struct RI2i {
    h: PnVkbEncHdr,
    cb: *mut c_void,
    s: *mut c_void,
    d: *mut c_void,
    sl: u32,
    dl: u32,
    n: u32,
    r: *const c_void,
    f: u32,
}

#[repr(C)]
struct RClr {
    h: PnVkbEncHdr,
    cb: *mut c_void,
    im: *mut c_void,
    l: u32,
    v: [u8; 16],
    n: u32,
    r: *const c_void,
}

#[repr(C)]
struct RClra {
    h: PnVkbEncHdr,
    cb: *mut c_void,
    na: u32,
    nr: u32,
    a: *const c_void,
    r: *const c_void,
}

#[repr(C)]
struct RRend {
    h: PnVkbEncHdr,
    cb: *mut c_void,
    ri: VkRenderingInfoRaw,
}

#[repr(C)]
struct RRpb {
    h: PnVkbEncHdr,
    cb: *mut c_void,
    rb: VkRpBeginRaw,
    ab: VkRpAttBeginRaw,
    sc: u32,
}

#[repr(C)]
struct RPipe {
    h: PnVkbEncHdr,
    cb: *mut c_void,
    bp: u32,
    p: *mut c_void,
}

#[repr(C)]
struct RSets {
    h: PnVkbEncHdr,
    cb: *mut c_void,
    bp: u32,
    l: *mut c_void,
    first: u32,
    n: u32,
    nd: u32,
    s: *const c_void,
    d: *const u32,
}

#[repr(C)]
struct RVb {
    h: PnVkbEncHdr,
    cb: *mut c_void,
    first: u32,
    n: u32,
    b: *const c_void,
    o: *const u64,
    sz: *const u64,
    st: *const u64,
}

#[repr(C)]
struct RIb {
    h: PnVkbEncHdr,
    cb: *mut c_void,
    b: *mut c_void,
    o: u64,
    t: u32,
}

#[repr(C)]
struct RIb2 {
    h: PnVkbEncHdr,
    cb: *mut c_void,
    b: *mut c_void,
    o: u64,
    size: u64,
    t: u32,
}

#[repr(C)]
struct RDraw {
    h: PnVkbEncHdr,
    cb: *mut c_void,
    a: u32,
    b: u32,
    c: u32,
    d: u32,
    e: i32,
    f: u32,
}

#[repr(C)]
struct RInd {
    h: PnVkbEncHdr,
    cb: *mut c_void,
    b: *mut c_void,
    o: u64,
    n: u32,
    st: u32,
}

#[repr(C)]
struct RIndc {
    h: PnVkbEncHdr,
    cb: *mut c_void,
    b: *mut c_void,
    cb2: *mut c_void,
    o: u64,
    o2: u64,
    n: u32,
    st: u32,
}

#[repr(C)]
struct RVps {
    h: PnVkbEncHdr,
    cb: *mut c_void,
    first: u32,
    n: u32,
    p: *const c_void,
}

#[repr(C)]
struct RVal {
    h: PnVkbEncHdr,
    cb: *mut c_void,
    v: [u32; 5],
    f: [f32; 4],
}

#[repr(C)]
struct RPush {
    h: PnVkbEncHdr,
    cb: *mut c_void,
    bp: u32,
    l: *mut c_void,
    set: u32,
    n: u32,
    w: *const c_void,
}

#[repr(C)]
struct RUpdBind {
    h: PnVkbEncHdr,
    cb: *mut c_void,
    bp: u32,
    l: *mut c_void,
    set: *mut c_void,
    n: u32,
    w: *const c_void,
}

#[repr(C)]
struct RVin {
    h: PnVkbEncHdr,
    cb: *mut c_void,
    nb: u32,
    na: u32,
    b: *const c_void,
    a: *const c_void,
}

#[repr(C)]
struct RPc {
    h: PnVkbEncHdr,
    cb: *mut c_void,
    l: *mut c_void,
    st: u32,
    o: u32,
    n: u32,
    p: *const c_void,
}

#[repr(C)]
struct RQry {
    h: PnVkbEncHdr,
    cb: *mut c_void,
    qp: *mut c_void,
    q: u32,
    f: u32,
}

#[repr(C)]
struct RCall {
    h: PnVkbEncHdr,
    cb: *mut c_void,
    fn_ptr: Option<unsafe extern "C" fn(*const c_void)>,
    turn: u32,
}

#[inline]
fn begin_rec<T>(id: u32, extra: usize) -> Option<(*mut T, *mut u8, usize)> {
    let head = checked_a8(core::mem::size_of::<T>())?;
    let total = head.checked_add(extra)?;
    if total > crate::enc::PN_VKB_ENC_RING || u32::try_from(total).is_err() {
        return None;
    }
    let ptr = rec_alloc_fast(id, total);
    if ptr.is_null() {
        return None;
    }
    // SAFETY: `rec_alloc_fast` guarantees `total` writable bytes starting with `head`.
    let at = unsafe { ptr.cast::<u8>().add(head) };
    Some((ptr.cast::<T>(), at, total))
}

unsafe fn array_has_pnext(arr: *const c_void, count: u32, stride: usize) -> bool {
    if arr.is_null() || count == 0 {
        return false;
    }
    let base = arr.cast::<u8>();
    for k in 0..count as usize {
        // SAFETY: caller provides `count` structs of `stride` bytes with `pNext` at offset 8.
        if unsafe { !read_ptr_at(base.add(k * stride), OFF_PNEXT).is_null() } {
            return true;
        }
    }
    false
}

unsafe extern "C" fn e_pipeline_barrier(
    cb: *mut c_void,
    s: u32,
    d: u32,
    f: u32,
    nm: u32,
    m: *const c_void,
    nb: u32,
    b: *const c_void,
    ni: u32,
    i: *const c_void,
) {
    type F = unsafe extern "C" fn(
        *mut c_void,
        u32,
        u32,
        u32,
        u32,
        *const c_void,
        u32,
        *const c_void,
        u32,
        *const c_void,
    );
    // SAFETY: function table stores matching Vulkan driver pointer.
    if !is_mine(cb) {
        let real: F = unsafe { core::mem::transmute(REAL.get(E_vkCmdPipelineBarrier)) };
        unsafe { real(cb, s, d, f, nm, m, nb, b, ni, i) };
        return;
    }
    // SAFETY: valid Vulkan barrier arrays per contract.
    if unsafe {
        array_has_pnext(m, nm, SZ_MEM_BAR)
            || array_has_pnext(b, nb, SZ_BUF_BAR)
            || array_has_pnext(i, ni, SZ_IMG_BAR)
    } {
        pn_vkb_enc_note_direct();
        vka_enc_sync();
        let real: F = unsafe { core::mem::transmute(REAL.get(E_vkCmdPipelineBarrier)) };
        unsafe { real(cb, s, d, f, nm, m, nb, b, ni, i) };
        return;
    }
    let Some((sm, pm)) = checked_scaled(nm, SZ_MEM_BAR) else {
        return;
    };
    let Some((sb, pb)) = checked_scaled(nb, SZ_BUF_BAR) else {
        return;
    };
    let Some((si, pi)) = checked_scaled(ni, SZ_IMG_BAR) else {
        return;
    };
    let Some(extra) = checked_add_extra(&[pm, pb, pi]) else {
        return;
    };
    let Some((r, mut at, total)) = begin_rec::<RBar>(E_vkCmdPipelineBarrier, extra) else {
        return;
    };
    // SAFETY: valid ring buffer slot of `total` bytes.
    unsafe {
        let pm = copy_chunk(&mut at, m, sm);
        let pb = copy_chunk(&mut at, b, sb);
        let pi = copy_chunk(&mut at, i, si);
        r.write(RBar {
            h: PnVkbEncHdr {
                id: E_vkCmdPipelineBarrier,
                size: total as u32,
            },
            cb,
            s,
            d,
            f,
            nm,
            nb,
            ni,
            m: pm,
            b: pb,
            i: pi,
        });
    }
    rec_done_fast(total);
}

unsafe extern "C" fn e_copy_buffer(
    cb: *mut c_void,
    s: *mut c_void,
    d: *mut c_void,
    n: u32,
    rg: *const c_void,
) {
    type F = unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void, u32, *const c_void);
    if !is_mine(cb) {
        let real: F = unsafe { core::mem::transmute(REAL.get(E_vkCmdCopyBuffer)) };
        unsafe { real(cb, s, d, n, rg) };
        return;
    }
    let Some((sz, pad)) = checked_scaled(n, SZ_BUF_COPY) else {
        return;
    };
    let Some((r, mut at, total)) = begin_rec::<RCpb>(E_vkCmdCopyBuffer, pad) else {
        return;
    };
    unsafe {
        let pr = copy_chunk(&mut at, rg, sz);
        r.write(RCpb {
            h: PnVkbEncHdr {
                id: E_vkCmdCopyBuffer,
                size: total as u32,
            },
            cb,
            s,
            d,
            n,
            r: pr,
        });
    }
    rec_done_fast(total);
}

unsafe extern "C" fn e_update_buffer(
    cb: *mut c_void,
    d: *mut c_void,
    o: u64,
    n: u64,
    p: *const c_void,
) {
    type F = unsafe extern "C" fn(*mut c_void, *mut c_void, u64, u64, *const c_void);
    if !is_mine(cb) {
        let real: F = unsafe { core::mem::transmute(REAL.get(E_vkCmdUpdateBuffer)) };
        unsafe { real(cb, d, o, n, p) };
        return;
    }
    if n > 65536 {
        pn_vkb_enc_note_direct();
        vka_enc_sync();
        let real: F = unsafe { core::mem::transmute(REAL.get(E_vkCmdUpdateBuffer)) };
        unsafe { real(cb, d, o, n, p) };
        return;
    }
    let sz = n as usize;
    let Some(extra) = checked_a8(sz) else {
        return;
    };
    let Some((r, mut at, total)) = begin_rec::<RUpd>(E_vkCmdUpdateBuffer, extra) else {
        return;
    };
    unsafe {
        let pp = copy_chunk(&mut at, p, sz);
        r.write(RUpd {
            h: PnVkbEncHdr {
                id: E_vkCmdUpdateBuffer,
                size: total as u32,
            },
            cb,
            d,
            o,
            n,
            p: pp,
        });
    }
    rec_done_fast(total);
}

unsafe extern "C" fn e_fill_buffer(cb: *mut c_void, d: *mut c_void, o: u64, n: u64, v: u32) {
    type F = unsafe extern "C" fn(*mut c_void, *mut c_void, u64, u64, u32);
    if !is_mine(cb) {
        let real: F = unsafe { core::mem::transmute(REAL.get(E_vkCmdFillBuffer)) };
        unsafe { real(cb, d, o, n, v) };
        return;
    }
    let Some((r, _, total)) = begin_rec::<RFill>(E_vkCmdFillBuffer, 0) else {
        return;
    };
    unsafe {
        r.write(RFill {
            h: PnVkbEncHdr {
                id: E_vkCmdFillBuffer,
                size: total as u32,
            },
            cb,
            d,
            o,
            n,
            v,
        });
    }
    rec_done_fast(total);
}

unsafe extern "C" fn e_copy_buf_to_img(
    cb: *mut c_void,
    b: *mut c_void,
    im: *mut c_void,
    l: u32,
    n: u32,
    rg: *const c_void,
) {
    type F = unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void, u32, u32, *const c_void);
    if !is_mine(cb) {
        let real: F = unsafe { core::mem::transmute(REAL.get(E_vkCmdCopyBufferToImage)) };
        unsafe { real(cb, b, im, l, n, rg) };
        return;
    }
    let Some((sz, pad)) = checked_scaled(n, SZ_BUF_IMG_COPY) else {
        return;
    };
    let Some((r, mut at, total)) = begin_rec::<RB2i>(E_vkCmdCopyBufferToImage, pad) else {
        return;
    };
    unsafe {
        let pr = copy_chunk(&mut at, rg, sz);
        r.write(RB2i {
            h: PnVkbEncHdr {
                id: E_vkCmdCopyBufferToImage,
                size: total as u32,
            },
            cb,
            b,
            im,
            l,
            n,
            r: pr,
        });
    }
    rec_done_fast(total);
}

unsafe extern "C" fn e_copy_img_to_buf(
    cb: *mut c_void,
    im: *mut c_void,
    l: u32,
    b: *mut c_void,
    n: u32,
    rg: *const c_void,
) {
    type F = unsafe extern "C" fn(*mut c_void, *mut c_void, u32, *mut c_void, u32, *const c_void);
    if !is_mine(cb) {
        let real: F = unsafe { core::mem::transmute(REAL.get(E_vkCmdCopyImageToBuffer)) };
        unsafe { real(cb, im, l, b, n, rg) };
        return;
    }
    let Some((sz, pad)) = checked_scaled(n, SZ_BUF_IMG_COPY) else {
        return;
    };
    let Some((r, mut at, total)) = begin_rec::<RB2i>(E_vkCmdCopyImageToBuffer, pad) else {
        return;
    };
    unsafe {
        let pr = copy_chunk(&mut at, rg, sz);
        r.write(RB2i {
            h: PnVkbEncHdr {
                id: E_vkCmdCopyImageToBuffer,
                size: total as u32,
            },
            cb,
            b,
            im,
            l,
            n,
            r: pr,
        });
    }
    rec_done_fast(total);
}

#[allow(clippy::too_many_arguments)]
unsafe fn enc_i2i(
    id: u32,
    cb: *mut c_void,
    s: *mut c_void,
    sl: u32,
    d: *mut c_void,
    dl: u32,
    n: u32,
    rg: *const c_void,
    stride: usize,
    f: u32,
) {
    let Some((sz, pad)) = checked_scaled(n, stride) else {
        return;
    };
    let Some((r, mut at, total)) = begin_rec::<RI2i>(id, pad) else {
        return;
    };
    unsafe {
        let pr = copy_chunk(&mut at, rg, sz);
        r.write(RI2i {
            h: PnVkbEncHdr {
                id,
                size: total as u32,
            },
            cb,
            s,
            d,
            sl,
            dl,
            n,
            r: pr,
            f,
        });
    }
    rec_done_fast(total);
}

unsafe extern "C" fn e_copy_image(
    cb: *mut c_void,
    s: *mut c_void,
    sl: u32,
    d: *mut c_void,
    dl: u32,
    n: u32,
    rg: *const c_void,
) {
    type F =
        unsafe extern "C" fn(*mut c_void, *mut c_void, u32, *mut c_void, u32, u32, *const c_void);
    if !is_mine(cb) {
        let real: F = unsafe { core::mem::transmute(REAL.get(E_vkCmdCopyImage)) };
        unsafe { real(cb, s, sl, d, dl, n, rg) };
        return;
    }
    unsafe { enc_i2i(E_vkCmdCopyImage, cb, s, sl, d, dl, n, rg, SZ_IMG_COPY, 0) };
}

unsafe extern "C" fn e_blit_image(
    cb: *mut c_void,
    s: *mut c_void,
    sl: u32,
    d: *mut c_void,
    dl: u32,
    n: u32,
    rg: *const c_void,
    f: u32,
) {
    type F = unsafe extern "C" fn(
        *mut c_void,
        *mut c_void,
        u32,
        *mut c_void,
        u32,
        u32,
        *const c_void,
        u32,
    );
    if !is_mine(cb) {
        let real: F = unsafe { core::mem::transmute(REAL.get(E_vkCmdBlitImage)) };
        unsafe { real(cb, s, sl, d, dl, n, rg, f) };
        return;
    }
    unsafe { enc_i2i(E_vkCmdBlitImage, cb, s, sl, d, dl, n, rg, SZ_IMG_BLIT, f) };
}

unsafe extern "C" fn e_resolve_image(
    cb: *mut c_void,
    s: *mut c_void,
    sl: u32,
    d: *mut c_void,
    dl: u32,
    n: u32,
    rg: *const c_void,
) {
    type F =
        unsafe extern "C" fn(*mut c_void, *mut c_void, u32, *mut c_void, u32, u32, *const c_void);
    if !is_mine(cb) {
        let real: F = unsafe { core::mem::transmute(REAL.get(E_vkCmdResolveImage)) };
        unsafe { real(cb, s, sl, d, dl, n, rg) };
        return;
    }
    unsafe {
        enc_i2i(
            E_vkCmdResolveImage,
            cb,
            s,
            sl,
            d,
            dl,
            n,
            rg,
            SZ_IMG_RESOLVE,
            0,
        )
    };
}

unsafe extern "C" fn e_clear_color(
    cb: *mut c_void,
    im: *mut c_void,
    l: u32,
    v: *const c_void,
    n: u32,
    rg: *const c_void,
) {
    type F = unsafe extern "C" fn(*mut c_void, *mut c_void, u32, *const c_void, u32, *const c_void);
    if !is_mine(cb) {
        let real: F = unsafe { core::mem::transmute(REAL.get(E_vkCmdClearColorImage)) };
        unsafe { real(cb, im, l, v, n, rg) };
        return;
    }
    let Some((sz, pad)) = checked_scaled(n, SZ_IMG_RANGE) else {
        return;
    };
    let Some((r, mut at, total)) = begin_rec::<RClr>(E_vkCmdClearColorImage, pad) else {
        return;
    };
    unsafe {
        let mut val = [0u8; 16];
        copy_nonoverlapping(v.cast::<u8>(), val.as_mut_ptr(), 16);
        let pr = copy_chunk(&mut at, rg, sz);
        r.write(RClr {
            h: PnVkbEncHdr {
                id: E_vkCmdClearColorImage,
                size: total as u32,
            },
            cb,
            im,
            l,
            v: val,
            n,
            r: pr,
        });
    }
    rec_done_fast(total);
}

unsafe extern "C" fn e_clear_ds(
    cb: *mut c_void,
    im: *mut c_void,
    l: u32,
    v: *const c_void,
    n: u32,
    rg: *const c_void,
) {
    type F = unsafe extern "C" fn(*mut c_void, *mut c_void, u32, *const c_void, u32, *const c_void);
    if !is_mine(cb) {
        let real: F = unsafe { core::mem::transmute(REAL.get(E_vkCmdClearDepthStencilImage)) };
        unsafe { real(cb, im, l, v, n, rg) };
        return;
    }
    let Some((sz, pad)) = checked_scaled(n, SZ_IMG_RANGE) else {
        return;
    };
    let Some((r, mut at, total)) = begin_rec::<RClr>(E_vkCmdClearDepthStencilImage, pad) else {
        return;
    };
    unsafe {
        let mut val = [0u8; 16];
        copy_nonoverlapping(v.cast::<u8>(), val.as_mut_ptr(), 8);
        let pr = copy_chunk(&mut at, rg, sz);
        r.write(RClr {
            h: PnVkbEncHdr {
                id: E_vkCmdClearDepthStencilImage,
                size: total as u32,
            },
            cb,
            im,
            l,
            v: val,
            n,
            r: pr,
        });
    }
    rec_done_fast(total);
}

unsafe extern "C" fn e_clear_attachments(
    cb: *mut c_void,
    na: u32,
    a: *const c_void,
    nr: u32,
    rc: *const c_void,
) {
    type F = unsafe extern "C" fn(*mut c_void, u32, *const c_void, u32, *const c_void);
    if !is_mine(cb) {
        let real: F = unsafe { core::mem::transmute(REAL.get(E_vkCmdClearAttachments)) };
        unsafe { real(cb, na, a, nr, rc) };
        return;
    }
    let Some((sa, pa)) = checked_scaled(na, SZ_CLEAR_ATT) else {
        return;
    };
    let Some((sr, pr)) = checked_scaled(nr, SZ_CLEAR_RECT) else {
        return;
    };
    let Some(extra) = checked_add_extra(&[pa, pr]) else {
        return;
    };
    let Some((r, mut at, total)) = begin_rec::<RClra>(E_vkCmdClearAttachments, extra) else {
        return;
    };
    unsafe {
        let pa = copy_chunk(&mut at, a, sa);
        let pr = copy_chunk(&mut at, rc, sr);
        r.write(RClra {
            h: PnVkbEncHdr {
                id: E_vkCmdClearAttachments,
                size: total as u32,
            },
            cb,
            na,
            nr,
            a: pa,
            r: pr,
        });
    }
    rec_done_fast(total);
}

unsafe extern "C" fn e_begin_rendering(cb: *mut c_void, ri_ptr: *const VkRenderingInfoRaw) {
    type F = unsafe extern "C" fn(*mut c_void, *const VkRenderingInfoRaw);
    if !is_mine(cb) {
        let real: F = unsafe { core::mem::transmute(REAL.get(E_vkCmdBeginRendering)) };
        unsafe { real(cb, ri_ptr) };
        return;
    }
    unsafe {
        let base = ri_ptr.cast::<u8>();
        let cc = read_u32_at(base, 44);
        let pca = read_ptr_at(base, 48);
        let pda = read_ptr_at(base, 56);
        let psa = read_ptr_at(base, 64);
        let mut pn = !read_ptr_at(base, OFF_PNEXT).is_null();
        pn |= array_has_pnext(pca, cc, SZ_REND_ATT);
        if !pda.is_null() {
            pn |= !read_ptr_at(pda.cast(), OFF_PNEXT).is_null();
        }
        if !psa.is_null() {
            pn |= !read_ptr_at(psa.cast(), OFF_PNEXT).is_null();
        }
        if pn {
            pn_vkb_enc_note_direct();
            vka_enc_sync();
            let real: F = core::mem::transmute(REAL.get(E_vkCmdBeginRendering));
            real(cb, ri_ptr);
            return;
        }
        let Some((na, pa)) = checked_scaled(cc, SZ_REND_ATT) else {
            return;
        };
        let Some(att_pad) = checked_a8(SZ_REND_ATT).and_then(|v| v.checked_mul(2)) else {
            return;
        };
        let Some(extra) = pa.checked_add(att_pad) else {
            return;
        };
        let Some((r, mut at, total)) = begin_rec::<RRend>(E_vkCmdBeginRendering, extra) else {
            return;
        };
        let mut ri = *ri_ptr;
        let out_pca = copy_chunk(&mut at, pca, na);
        let out_pda = if !pda.is_null() {
            copy_chunk(&mut at, pda, SZ_REND_ATT)
        } else {
            null_mut()
        };
        let out_psa = if !psa.is_null() {
            copy_chunk(&mut at, psa, SZ_REND_ATT)
        } else {
            null_mut()
        };
        let rb = ri.bytes.as_mut_ptr();
        write_ptr_at(rb, 48, out_pca);
        write_ptr_at(rb, 56, out_pda);
        write_ptr_at(rb, 64, out_psa);
        r.write(RRend {
            h: PnVkbEncHdr {
                id: E_vkCmdBeginRendering,
                size: total as u32,
            },
            cb,
            ri,
        });
        rec_done_fast(total);
    }
}

unsafe extern "C" fn e_begin_render_pass(cb: *mut c_void, rb_ptr: *const VkRpBeginRaw, sc: u32) {
    type F = unsafe extern "C" fn(*mut c_void, *const VkRpBeginRaw, u32);
    if !is_mine(cb) {
        let real: F = unsafe { core::mem::transmute(REAL.get(E_vkCmdBeginRenderPass)) };
        unsafe { real(cb, rb_ptr, sc) };
        return;
    }
    unsafe {
        let base = rb_ptr.cast::<u8>();
        let ab_ptr = read_ptr_at(base, OFF_PNEXT).cast::<u8>();
        if !ab_ptr.is_null() {
            let stype = ab_ptr.cast::<i32>().read();
            let next = read_ptr_at(ab_ptr, OFF_PNEXT);
            if stype != VK_STYPE_RP_ATT_BEGIN || !next.is_null() {
                pn_vkb_enc_note_direct();
                vka_enc_sync();
                let real: F = core::mem::transmute(REAL.get(E_vkCmdBeginRenderPass));
                real(cb, rb_ptr, sc);
                return;
            }
        }
        let Some((nv, pv)) = (if !ab_ptr.is_null() {
            checked_scaled(read_u32_at(ab_ptr, 16), 8)
        } else {
            Some((0, 0))
        }) else {
            return;
        };
        let Some((nc, pc)) = checked_scaled(read_u32_at(base, 48), 16) else {
            return;
        };
        let Some(extra) = checked_add_extra(&[pv, pc]) else {
            return;
        };
        let Some((r, mut at, total)) = begin_rec::<RRpb>(E_vkCmdBeginRenderPass, extra) else {
            return;
        };
        let mut rb = *rb_ptr;
        let out_cv = if nc != 0 {
            copy_chunk(&mut at, read_ptr_at(base, 56), nc)
        } else {
            null_mut()
        };
        write_ptr_at(rb.bytes.as_mut_ptr(), 56, out_cv);
        let mut ab = VkRpAttBeginRaw { bytes: [0; 32] };
        if !ab_ptr.is_null() {
            ab = *ab_ptr.cast::<VkRpAttBeginRaw>();
            let out_att = copy_chunk(&mut at, read_ptr_at(ab_ptr, 24), nv);
            write_ptr_at(ab.bytes.as_mut_ptr(), 24, out_att);
            write_ptr_at(rb.bytes.as_mut_ptr(), OFF_PNEXT, null_mut());
        }
        r.write(RRpb {
            h: PnVkbEncHdr {
                id: E_vkCmdBeginRenderPass,
                size: total as u32,
            },
            cb,
            rb,
            ab,
            sc,
        });
        rec_done_fast(total);
    }
}

unsafe extern "C" fn e_end_render_pass(cb: *mut c_void) {
    type F = unsafe extern "C" fn(*mut c_void);
    if !is_mine(cb) {
        let real: F = unsafe { core::mem::transmute(REAL.get(E_vkCmdEndRenderPass)) };
        unsafe { real(cb) };
        return;
    }
    let Some((r, _, total)) = begin_rec::<RVal>(E_vkCmdEndRenderPass, 0) else {
        return;
    };
    unsafe {
        r.write(RVal {
            h: PnVkbEncHdr {
                id: E_vkCmdEndRenderPass,
                size: total as u32,
            },
            cb,
            v: [0; 5],
            f: [0.0; 4],
        });
    }
    rec_done_fast(total);
}

unsafe extern "C" fn e_end_rendering(cb: *mut c_void) {
    type F = unsafe extern "C" fn(*mut c_void);
    if !is_mine(cb) {
        let real: F = unsafe { core::mem::transmute(REAL.get(E_vkCmdEndRendering)) };
        unsafe { real(cb) };
        return;
    }
    let Some((r, _, total)) = begin_rec::<RVal>(E_vkCmdEndRendering, 0) else {
        return;
    };
    unsafe {
        r.write(RVal {
            h: PnVkbEncHdr {
                id: E_vkCmdEndRendering,
                size: total as u32,
            },
            cb,
            v: [0; 5],
            f: [0.0; 4],
        });
    }
    rec_done_fast(total);
}

unsafe extern "C" fn e_bind_pipeline(cb: *mut c_void, bp: u32, p: *mut c_void) {
    type F = unsafe extern "C" fn(*mut c_void, u32, *mut c_void);
    if !is_mine(cb) {
        let real: F = unsafe { core::mem::transmute(REAL.get(E_vkCmdBindPipeline)) };
        unsafe { real(cb, bp, p) };
        return;
    }
    if FILTER_BINDS.load(Relaxed) && with_binds(|binds| pn_vkb_enc_pipeline(binds, bp, p as u64)) {
        return;
    }
    let Some((r, _, total)) = begin_rec::<RPipe>(E_vkCmdBindPipeline, 0) else {
        return;
    };
    unsafe {
        r.write(RPipe {
            h: PnVkbEncHdr {
                id: E_vkCmdBindPipeline,
                size: total as u32,
            },
            cb,
            bp,
            p,
        });
    }
    rec_done_fast(total);
}

unsafe extern "C" fn e_bind_sets(
    cb: *mut c_void,
    bp: u32,
    l: *mut c_void,
    first: u32,
    n: u32,
    s: *const c_void,
    nd: u32,
    d: *const u32,
) {
    type F = unsafe extern "C" fn(
        *mut c_void,
        u32,
        *mut c_void,
        u32,
        u32,
        *const c_void,
        u32,
        *const u32,
    );
    if !is_mine(cb) {
        let real: F = unsafe { core::mem::transmute(REAL.get(E_vkCmdBindDescriptorSets)) };
        unsafe { real(cb, bp, l, first, n, s, nd, d) };
        return;
    }
    if FILTER_BINDS.load(Relaxed)
        && with_binds(|binds| unsafe { pn_vkb_enc_sets(binds, bp, l as u64, first, n, s, nd) })
    {
        return;
    }
    let Some((ss, ps)) = checked_scaled(n, 8) else {
        return;
    };
    let Some((sd, pd)) = checked_scaled(nd, 4) else {
        return;
    };
    let Some(extra) = checked_add_extra(&[ps, pd]) else {
        return;
    };
    let Some((r, mut at, total)) = begin_rec::<RSets>(E_vkCmdBindDescriptorSets, extra) else {
        return;
    };
    unsafe {
        let ps = copy_chunk(&mut at, s, ss);
        let pd = if nd != 0 {
            copy_chunk(&mut at, d.cast(), sd).cast::<u32>()
        } else {
            null()
        };
        r.write(RSets {
            h: PnVkbEncHdr {
                id: E_vkCmdBindDescriptorSets,
                size: total as u32,
            },
            cb,
            bp,
            l,
            first,
            n,
            nd,
            s: ps,
            d: pd,
        });
    }
    rec_done_fast(total);
}

unsafe extern "C" fn e_bind_vb2(
    cb: *mut c_void,
    first: u32,
    n: u32,
    b: *const c_void,
    o: *const u64,
    sz: *const u64,
    st: *const u64,
) {
    type F = unsafe extern "C" fn(
        *mut c_void,
        u32,
        u32,
        *const c_void,
        *const u64,
        *const u64,
        *const u64,
    );
    if !is_mine(cb) {
        let real: F = unsafe { core::mem::transmute(REAL.get(E_vkCmdBindVertexBuffers2)) };
        unsafe { real(cb, first, n, b, o, sz, st) };
        return;
    }
    let Some((a, pad)) = checked_scaled(n, 8) else {
        return;
    };
    let Some(extra) = pad.checked_mul(4) else {
        return;
    };
    let Some((r, mut at, total)) = begin_rec::<RVb>(E_vkCmdBindVertexBuffers2, extra) else {
        return;
    };
    unsafe {
        let pb = copy_chunk(&mut at, b, a);
        let po = copy_chunk(&mut at, o.cast(), a).cast::<u64>();
        let psz = if !sz.is_null() {
            copy_chunk(&mut at, sz.cast(), a).cast::<u64>()
        } else {
            null()
        };
        let pst = if !st.is_null() {
            copy_chunk(&mut at, st.cast(), a).cast::<u64>()
        } else {
            null()
        };
        r.write(RVb {
            h: PnVkbEncHdr {
                id: E_vkCmdBindVertexBuffers2,
                size: total as u32,
            },
            cb,
            first,
            n,
            b: pb,
            o: po,
            sz: psz,
            st: pst,
        });
    }
    rec_done_fast(total);
}

unsafe extern "C" fn e_bind_ib(cb: *mut c_void, b: *mut c_void, o: u64, t: u32) {
    type F = unsafe extern "C" fn(*mut c_void, *mut c_void, u64, u32);
    if !is_mine(cb) {
        let real: F = unsafe { core::mem::transmute(REAL.get(E_vkCmdBindIndexBuffer)) };
        unsafe { real(cb, b, o, t) };
        return;
    }
    let Some((r, _, total)) = begin_rec::<RIb>(E_vkCmdBindIndexBuffer, 0) else {
        return;
    };
    unsafe {
        r.write(RIb {
            h: PnVkbEncHdr {
                id: E_vkCmdBindIndexBuffer,
                size: total as u32,
            },
            cb,
            b,
            o,
            t,
        });
    }
    rec_done_fast(total);
}

unsafe extern "C" fn e_bind_ib2(cb: *mut c_void, b: *mut c_void, o: u64, size: u64, t: u32) {
    type F = unsafe extern "C" fn(*mut c_void, *mut c_void, u64, u64, u32);
    if !is_mine(cb) {
        let real: F = unsafe { core::mem::transmute(REAL.get(E_vkCmdBindIndexBuffer2KHR)) };
        unsafe { real(cb, b, o, size, t) };
        return;
    }
    let Some((r, _, total)) = begin_rec::<RIb2>(E_vkCmdBindIndexBuffer2KHR, 0) else {
        return;
    };
    unsafe {
        r.write(RIb2 {
            h: PnVkbEncHdr {
                id: E_vkCmdBindIndexBuffer2KHR,
                size: total as u32,
            },
            cb,
            b,
            o,
            size,
            t,
        });
    }
    rec_done_fast(total);
}

unsafe extern "C" fn e_draw(cb: *mut c_void, a: u32, b: u32, c: u32, d: u32) {
    type F = unsafe extern "C" fn(*mut c_void, u32, u32, u32, u32);
    if !is_mine(cb) {
        let real: F = unsafe { core::mem::transmute(REAL.get(E_vkCmdDraw)) };
        unsafe { real(cb, a, b, c, d) };
        return;
    }
    let Some((r, _, total)) = begin_rec::<RDraw>(E_vkCmdDraw, 0) else {
        return;
    };
    unsafe {
        r.write(RDraw {
            h: PnVkbEncHdr {
                id: E_vkCmdDraw,
                size: total as u32,
            },
            cb,
            a,
            b,
            c,
            d,
            e: 0,
            f: 0,
        });
    }
    rec_done_fast(total);
}

unsafe extern "C" fn e_draw_indexed(cb: *mut c_void, a: u32, b: u32, c: u32, e: i32, f: u32) {
    type F = unsafe extern "C" fn(*mut c_void, u32, u32, u32, i32, u32);
    if !is_mine(cb) {
        let real: F = unsafe { core::mem::transmute(REAL.get(E_vkCmdDrawIndexed)) };
        unsafe { real(cb, a, b, c, e, f) };
        return;
    }
    let Some((r, _, total)) = begin_rec::<RDraw>(E_vkCmdDrawIndexed, 0) else {
        return;
    };
    unsafe {
        r.write(RDraw {
            h: PnVkbEncHdr {
                id: E_vkCmdDrawIndexed,
                size: total as u32,
            },
            cb,
            a,
            b,
            c,
            d: 0,
            e,
            f,
        });
    }
    rec_done_fast(total);
}

macro_rules! def_ind {
    ($fn_name:ident, $id:ident) => {
        unsafe extern "C" fn $fn_name(cb: *mut c_void, b: *mut c_void, o: u64, n: u32, st: u32) {
            type F = unsafe extern "C" fn(*mut c_void, *mut c_void, u64, u32, u32);
            if !is_mine(cb) {
                let real: F = unsafe { core::mem::transmute(REAL.get($id)) };
                unsafe { real(cb, b, o, n, st) };
                return;
            }
            let Some((r, _, total)) = begin_rec::<RInd>($id, 0) else {
                return;
            };
            unsafe {
                r.write(RInd {
                    h: PnVkbEncHdr {
                        id: $id,
                        size: total as u32,
                    },
                    cb,
                    b,
                    o,
                    n,
                    st,
                });
            }
            rec_done_fast(total);
        }
    };
}
def_ind!(e_draw_indirect, E_vkCmdDrawIndirect);
def_ind!(e_draw_indexed_indirect, E_vkCmdDrawIndexedIndirect);
def_ind!(e_draw_mesh_indirect, E_vkCmdDrawMeshTasksIndirectEXT);

macro_rules! def_indc {
    ($fn_name:ident, $id:ident) => {
        unsafe extern "C" fn $fn_name(
            cb: *mut c_void,
            b: *mut c_void,
            o: u64,
            c: *mut c_void,
            co: u64,
            n: u32,
            st: u32,
        ) {
            type F =
                unsafe extern "C" fn(*mut c_void, *mut c_void, u64, *mut c_void, u64, u32, u32);
            if !is_mine(cb) {
                let real: F = unsafe { core::mem::transmute(REAL.get($id)) };
                unsafe { real(cb, b, o, c, co, n, st) };
                return;
            }
            let Some((r, _, total)) = begin_rec::<RIndc>($id, 0) else {
                return;
            };
            unsafe {
                r.write(RIndc {
                    h: PnVkbEncHdr {
                        id: $id,
                        size: total as u32,
                    },
                    cb,
                    b,
                    cb2: c,
                    o,
                    o2: co,
                    n,
                    st,
                });
            }
            rec_done_fast(total);
        }
    };
}
def_indc!(e_draw_indirect_count, E_vkCmdDrawIndirectCount);
def_indc!(
    e_draw_indexed_indirect_count,
    E_vkCmdDrawIndexedIndirectCount
);

macro_rules! def_xyz {
    ($fn_name:ident, $id:ident) => {
        unsafe extern "C" fn $fn_name(cb: *mut c_void, x: u32, y: u32, z: u32) {
            type F = unsafe extern "C" fn(*mut c_void, u32, u32, u32);
            if !is_mine(cb) {
                let real: F = unsafe { core::mem::transmute(REAL.get($id)) };
                unsafe { real(cb, x, y, z) };
                return;
            }
            let Some((r, _, total)) = begin_rec::<RDraw>($id, 0) else {
                return;
            };
            unsafe {
                r.write(RDraw {
                    h: PnVkbEncHdr {
                        id: $id,
                        size: total as u32,
                    },
                    cb,
                    a: x,
                    b: y,
                    c: z,
                    d: 0,
                    e: 0,
                    f: 0,
                });
            }
            rec_done_fast(total);
        }
    };
}
def_xyz!(e_draw_mesh, E_vkCmdDrawMeshTasksEXT);
def_xyz!(e_dispatch, E_vkCmdDispatch);

unsafe extern "C" fn e_dispatch_base(
    cb: *mut c_void,
    bx: u32,
    by: u32,
    bz: u32,
    x: u32,
    y: u32,
    z: u32,
) {
    type F = unsafe extern "C" fn(*mut c_void, u32, u32, u32, u32, u32, u32);
    if !is_mine(cb) {
        let real: F = unsafe { core::mem::transmute(REAL.get(E_vkCmdDispatchBase)) };
        unsafe { real(cb, bx, by, bz, x, y, z) };
        return;
    }
    let Some((r, _, total)) = begin_rec::<RDraw>(E_vkCmdDispatchBase, 0) else {
        return;
    };
    unsafe {
        r.write(RDraw {
            h: PnVkbEncHdr {
                id: E_vkCmdDispatchBase,
                size: total as u32,
            },
            cb,
            a: bx,
            b: by,
            c: bz,
            d: x,
            e: z as i32,
            f: y,
        });
    }
    rec_done_fast(total);
}

unsafe extern "C" fn e_dispatch_indirect(cb: *mut c_void, b: *mut c_void, o: u64) {
    type F = unsafe extern "C" fn(*mut c_void, *mut c_void, u64);
    if !is_mine(cb) {
        let real: F = unsafe { core::mem::transmute(REAL.get(E_vkCmdDispatchIndirect)) };
        unsafe { real(cb, b, o) };
        return;
    }
    let Some((r, _, total)) = begin_rec::<RInd>(E_vkCmdDispatchIndirect, 0) else {
        return;
    };
    unsafe {
        r.write(RInd {
            h: PnVkbEncHdr {
                id: E_vkCmdDispatchIndirect,
                size: total as u32,
            },
            cb,
            b,
            o,
            n: 0,
            st: 0,
        });
    }
    rec_done_fast(total);
}

macro_rules! def_vps {
    ($fn_name:ident, $id:ident, $stride:expr) => {
        unsafe extern "C" fn $fn_name(cb: *mut c_void, first: u32, n: u32, v: *const c_void) {
            type F = unsafe extern "C" fn(*mut c_void, u32, u32, *const c_void);
            if !is_mine(cb) {
                let real: F = unsafe { core::mem::transmute(REAL.get($id)) };
                unsafe { real(cb, first, n, v) };
                return;
            }
            let Some((sz, pad)) = checked_scaled(n, $stride) else {
                return;
            };
            let Some((r, mut at, total)) = begin_rec::<RVps>($id, pad) else {
                return;
            };
            unsafe {
                let pv = copy_chunk(&mut at, v, sz);
                r.write(RVps {
                    h: PnVkbEncHdr {
                        id: $id,
                        size: total as u32,
                    },
                    cb,
                    first,
                    n,
                    p: pv,
                });
            }
            rec_done_fast(total);
        }
    };
}
def_vps!(e_set_viewport, E_vkCmdSetViewport, SZ_VIEWPORT);
def_vps!(e_set_scissor, E_vkCmdSetScissor, SZ_RECT2D);

macro_rules! def_one {
    ($fn_name:ident, $id:ident) => {
        unsafe extern "C" fn $fn_name(cb: *mut c_void, v: u32) {
            type F = unsafe extern "C" fn(*mut c_void, u32);
            if !is_mine(cb) {
                let real: F = unsafe { core::mem::transmute(REAL.get($id)) };
                unsafe { real(cb, v) };
                return;
            }
            let Some((r, _, total)) = begin_rec::<RVal>($id, 0) else {
                return;
            };
            unsafe {
                r.write(RVal {
                    h: PnVkbEncHdr {
                        id: $id,
                        size: total as u32,
                    },
                    cb,
                    v: [v, 0, 0, 0, 0],
                    f: [0.0; 4],
                });
            }
            rec_done_fast(total);
        }
    };
}
def_one!(e_set_cull_mode, E_vkCmdSetCullMode);
def_one!(e_set_front_face, E_vkCmdSetFrontFace);
def_one!(e_set_topology, E_vkCmdSetPrimitiveTopology);
def_one!(e_set_depth_test, E_vkCmdSetDepthTestEnable);
def_one!(e_set_depth_write, E_vkCmdSetDepthWriteEnable);
def_one!(e_set_depth_cmp, E_vkCmdSetDepthCompareOp);
def_one!(e_set_depth_bounds_en, E_vkCmdSetDepthBoundsTestEnable);
def_one!(e_set_stencil_test, E_vkCmdSetStencilTestEnable);
def_one!(e_set_depth_bias_en, E_vkCmdSetDepthBiasEnable);
def_one!(e_set_rast_discard, E_vkCmdSetRasterizerDiscardEnable);
def_one!(e_set_prim_restart, E_vkCmdSetPrimitiveRestartEnable);
def_one!(e_set_fb_loop, E_vkCmdSetAttachmentFeedbackLoopEnableEXT);

unsafe extern "C" fn e_set_stencil_op(cb: *mut c_void, fc: u32, a: u32, b: u32, c: u32, d: u32) {
    type F = unsafe extern "C" fn(*mut c_void, u32, u32, u32, u32, u32);
    if !is_mine(cb) {
        let real: F = unsafe { core::mem::transmute(REAL.get(E_vkCmdSetStencilOp)) };
        unsafe { real(cb, fc, a, b, c, d) };
        return;
    }
    let Some((r, _, total)) = begin_rec::<RVal>(E_vkCmdSetStencilOp, 0) else {
        return;
    };
    unsafe {
        r.write(RVal {
            h: PnVkbEncHdr {
                id: E_vkCmdSetStencilOp,
                size: total as u32,
            },
            cb,
            v: [fc, a, b, c, d],
            f: [0.0; 4],
        });
    }
    rec_done_fast(total);
}

macro_rules! def_two {
    ($fn_name:ident, $id:ident) => {
        unsafe extern "C" fn $fn_name(cb: *mut c_void, fc: u32, v: u32) {
            type F = unsafe extern "C" fn(*mut c_void, u32, u32);
            if !is_mine(cb) {
                let real: F = unsafe { core::mem::transmute(REAL.get($id)) };
                unsafe { real(cb, fc, v) };
                return;
            }
            let Some((r, _, total)) = begin_rec::<RVal>($id, 0) else {
                return;
            };
            unsafe {
                r.write(RVal {
                    h: PnVkbEncHdr {
                        id: $id,
                        size: total as u32,
                    },
                    cb,
                    v: [fc, v, 0, 0, 0],
                    f: [0.0; 4],
                });
            }
            rec_done_fast(total);
        }
    };
}
def_two!(e_set_stencil_cmp_mask, E_vkCmdSetStencilCompareMask);
def_two!(e_set_stencil_write_mask, E_vkCmdSetStencilWriteMask);
def_two!(e_set_stencil_ref, E_vkCmdSetStencilReference);

unsafe extern "C" fn e_set_depth_bias(cb: *mut c_void, a: f32, b: f32, c: f32) {
    type F = unsafe extern "C" fn(*mut c_void, f32, f32, f32);
    if !is_mine(cb) {
        let real: F = unsafe { core::mem::transmute(REAL.get(E_vkCmdSetDepthBias)) };
        unsafe { real(cb, a, b, c) };
        return;
    }
    let Some((r, _, total)) = begin_rec::<RVal>(E_vkCmdSetDepthBias, 0) else {
        return;
    };
    unsafe {
        r.write(RVal {
            h: PnVkbEncHdr {
                id: E_vkCmdSetDepthBias,
                size: total as u32,
            },
            cb,
            v: [0; 5],
            f: [a, b, c, 0.0],
        });
    }
    rec_done_fast(total);
}

unsafe extern "C" fn e_set_blend_constants(cb: *mut c_void, c: *const [f32; 4]) {
    type F = unsafe extern "C" fn(*mut c_void, *const [f32; 4]);
    if !is_mine(cb) {
        let real: F = unsafe { core::mem::transmute(REAL.get(E_vkCmdSetBlendConstants)) };
        unsafe { real(cb, c) };
        return;
    }
    let Some((r, _, total)) = begin_rec::<RVal>(E_vkCmdSetBlendConstants, 0) else {
        return;
    };
    unsafe {
        r.write(RVal {
            h: PnVkbEncHdr {
                id: E_vkCmdSetBlendConstants,
                size: total as u32,
            },
            cb,
            v: [0; 5],
            f: *c,
        });
    }
    rec_done_fast(total);
}

unsafe extern "C" fn e_set_line_width(cb: *mut c_void, w: f32) {
    type F = unsafe extern "C" fn(*mut c_void, f32);
    if !is_mine(cb) {
        let real: F = unsafe { core::mem::transmute(REAL.get(E_vkCmdSetLineWidth)) };
        unsafe { real(cb, w) };
        return;
    }
    let Some((r, _, total)) = begin_rec::<RVal>(E_vkCmdSetLineWidth, 0) else {
        return;
    };
    unsafe {
        r.write(RVal {
            h: PnVkbEncHdr {
                id: E_vkCmdSetLineWidth,
                size: total as u32,
            },
            cb,
            v: [0; 5],
            f: [w, 0.0, 0.0, 0.0],
        });
    }
    rec_done_fast(total);
}

unsafe extern "C" fn e_push_desc(
    cb: *mut c_void,
    bp: u32,
    l: *mut c_void,
    set: u32,
    n: u32,
    w: *const c_void,
) {
    type F = unsafe extern "C" fn(*mut c_void, u32, *mut c_void, u32, u32, *const c_void);
    if !is_mine(cb) {
        let real: F = unsafe { core::mem::transmute(REAL.get(E_vkCmdPushDescriptorSetKHR)) };
        unsafe { real(cb, bp, l, set, n, w) };
        return;
    }
    if FILTER_BINDS.load(Relaxed) {
        with_binds(|binds| pn_vkb_enc_write(binds, bp, l as u64, set));
    }
    let extra = unsafe { pn_vkb_writes_size(w, n) };
    if extra == usize::MAX {
        pn_vkb_enc_note_direct();
        vka_enc_sync();
        let real: F = unsafe { core::mem::transmute(REAL.get(E_vkCmdPushDescriptorSetKHR)) };
        unsafe { real(cb, bp, l, set, n, w) };
        return;
    }
    let Some((r, at, total)) = begin_rec::<RPush>(E_vkCmdPushDescriptorSetKHR, extra) else {
        return;
    };
    unsafe {
        pn_vkb_writes_copy(at.cast(), w, n);
        r.write(RPush {
            h: PnVkbEncHdr {
                id: E_vkCmdPushDescriptorSetKHR,
                size: total as u32,
            },
            cb,
            bp,
            l,
            set,
            n,
            w: at.cast(),
        });
    }
    rec_done_fast(total);
}

unsafe extern "C" fn e_set_vertex_input(
    cb: *mut c_void,
    nb: u32,
    b: *const c_void,
    na: u32,
    a: *const c_void,
) {
    type F = unsafe extern "C" fn(*mut c_void, u32, *const c_void, u32, *const c_void);
    if !is_mine(cb) {
        let real: F = unsafe { core::mem::transmute(REAL.get(E_vkCmdSetVertexInputEXT)) };
        unsafe { real(cb, nb, b, na, a) };
        return;
    }
    if unsafe { array_has_pnext(b, nb, SZ_VIN_BIND) || array_has_pnext(a, na, SZ_VIN_ATTR) } {
        pn_vkb_enc_note_direct();
        vka_enc_sync();
        let real: F = unsafe { core::mem::transmute(REAL.get(E_vkCmdSetVertexInputEXT)) };
        unsafe { real(cb, nb, b, na, a) };
        return;
    }
    let Some((sb, pb)) = checked_scaled(nb, SZ_VIN_BIND) else {
        return;
    };
    let Some((sa, pa)) = checked_scaled(na, SZ_VIN_ATTR) else {
        return;
    };
    let Some(extra) = checked_add_extra(&[pb, pa]) else {
        return;
    };
    let Some((r, mut at, total)) = begin_rec::<RVin>(E_vkCmdSetVertexInputEXT, extra) else {
        return;
    };
    unsafe {
        let pb = copy_chunk(&mut at, b, sb);
        let pa = copy_chunk(&mut at, a, sa);
        r.write(RVin {
            h: PnVkbEncHdr {
                id: E_vkCmdSetVertexInputEXT,
                size: total as u32,
            },
            cb,
            nb,
            na,
            b: pb,
            a: pa,
        });
    }
    rec_done_fast(total);
}

unsafe extern "C" fn e_push_constants(
    cb: *mut c_void,
    l: *mut c_void,
    st: u32,
    o: u32,
    n: u32,
    p: *const c_void,
) {
    type F = unsafe extern "C" fn(*mut c_void, *mut c_void, u32, u32, u32, *const c_void);
    if !is_mine(cb) {
        let real: F = unsafe { core::mem::transmute(REAL.get(E_vkCmdPushConstants)) };
        unsafe { real(cb, l, st, o, n, p) };
        return;
    }
    if FILTER_BINDS.load(Relaxed) {
        with_binds(|binds| {
            pn_vkb_enc_write(binds, 0, 0, 1);
            pn_vkb_enc_write(binds, 1, 0, 1);
        });
    }
    let sz = n as usize;
    let Some(extra) = checked_a8(sz) else {
        return;
    };
    let Some((r, mut at, total)) = begin_rec::<RPc>(E_vkCmdPushConstants, extra) else {
        return;
    };
    unsafe {
        let pp = copy_chunk(&mut at, p, sz);
        r.write(RPc {
            h: PnVkbEncHdr {
                id: E_vkCmdPushConstants,
                size: total as u32,
            },
            cb,
            l,
            st,
            o,
            n,
            p: pp,
        });
    }
    rec_done_fast(total);
}

unsafe extern "C" fn e_begin_query(cb: *mut c_void, qp: *mut c_void, q: u32, f: u32) {
    type F = unsafe extern "C" fn(*mut c_void, *mut c_void, u32, u32);
    if !is_mine(cb) {
        let real: F = unsafe { core::mem::transmute(REAL.get(E_vkCmdBeginQuery)) };
        unsafe { real(cb, qp, q, f) };
        return;
    }
    let Some((r, _, total)) = begin_rec::<RQry>(E_vkCmdBeginQuery, 0) else {
        return;
    };
    unsafe {
        r.write(RQry {
            h: PnVkbEncHdr {
                id: E_vkCmdBeginQuery,
                size: total as u32,
            },
            cb,
            qp,
            q,
            f,
        });
    }
    rec_done_fast(total);
}

unsafe extern "C" fn e_end_query(cb: *mut c_void, qp: *mut c_void, q: u32) {
    type F = unsafe extern "C" fn(*mut c_void, *mut c_void, u32);
    if !is_mine(cb) {
        let real: F = unsafe { core::mem::transmute(REAL.get(E_vkCmdEndQuery)) };
        unsafe { real(cb, qp, q) };
        return;
    }
    let Some((r, _, total)) = begin_rec::<RQry>(E_vkCmdEndQuery, 0) else {
        return;
    };
    unsafe {
        r.write(RQry {
            h: PnVkbEncHdr {
                id: E_vkCmdEndQuery,
                size: total as u32,
            },
            cb,
            qp,
            q,
            f: 0,
        });
    }
    rec_done_fast(total);
}

unsafe extern "C" fn enc_setup(lane: u32) {
    let name = if lane == 0 {
        c"vk-enc".as_ptr()
    } else {
        c"vk-enc2".as_ptr()
    };
    // SAFETY: static thread names; matches original `vka_enc.c`.
    unsafe {
        vka_fp_host(name);
        vka_perf_thread(-8);
    }
}

#[allow(non_upper_case_globals)]
unsafe extern "C" fn enc_run(h: *const PnVkbEncHdr) {
    // SAFETY: `h` points to a complete record produced by the matching `e_*` hook above.
    unsafe {
        let id = (*h).id;
        match id {
            E_vkCmdPipelineBarrier => {
                let r = &*h.cast::<RBar>();
                let f: unsafe extern "C" fn(
                    *mut c_void,
                    u32,
                    u32,
                    u32,
                    u32,
                    *const c_void,
                    u32,
                    *const c_void,
                    u32,
                    *const c_void,
                ) = core::mem::transmute(REAL.get(id));
                f(
                    r.cb,
                    r.s,
                    r.d,
                    r.f,
                    r.nm,
                    if r.nm != 0 { r.m } else { null() },
                    r.nb,
                    if r.nb != 0 { r.b } else { null() },
                    r.ni,
                    if r.ni != 0 { r.i } else { null() },
                );
            }
            E_vkCmdCopyBuffer => {
                let r = &*h.cast::<RCpb>();
                let f: unsafe extern "C" fn(
                    *mut c_void,
                    *mut c_void,
                    *mut c_void,
                    u32,
                    *const c_void,
                ) = core::mem::transmute(REAL.get(id));
                f(r.cb, r.s, r.d, r.n, r.r);
            }
            E_vkCmdUpdateBuffer => {
                let r = &*h.cast::<RUpd>();
                let f: unsafe extern "C" fn(*mut c_void, *mut c_void, u64, u64, *const c_void) =
                    core::mem::transmute(REAL.get(id));
                f(r.cb, r.d, r.o, r.n, r.p);
            }
            E_vkCmdFillBuffer => {
                let r = &*h.cast::<RFill>();
                let f: unsafe extern "C" fn(*mut c_void, *mut c_void, u64, u64, u32) =
                    core::mem::transmute(REAL.get(id));
                f(r.cb, r.d, r.o, r.n, r.v);
            }
            E_vkCmdCopyBufferToImage => {
                let r = &*h.cast::<RB2i>();
                let f: unsafe extern "C" fn(
                    *mut c_void,
                    *mut c_void,
                    *mut c_void,
                    u32,
                    u32,
                    *const c_void,
                ) = core::mem::transmute(REAL.get(id));
                f(r.cb, r.b, r.im, r.l, r.n, r.r);
            }
            E_vkCmdCopyImageToBuffer => {
                let r = &*h.cast::<RB2i>();
                let f: unsafe extern "C" fn(
                    *mut c_void,
                    *mut c_void,
                    u32,
                    *mut c_void,
                    u32,
                    *const c_void,
                ) = core::mem::transmute(REAL.get(id));
                f(r.cb, r.im, r.l, r.b, r.n, r.r);
            }
            E_vkCmdCopyImage | E_vkCmdResolveImage => {
                let r = &*h.cast::<RI2i>();
                let f: unsafe extern "C" fn(
                    *mut c_void,
                    *mut c_void,
                    u32,
                    *mut c_void,
                    u32,
                    u32,
                    *const c_void,
                ) = core::mem::transmute(REAL.get(id));
                f(r.cb, r.s, r.sl, r.d, r.dl, r.n, r.r);
            }
            E_vkCmdBlitImage => {
                let r = &*h.cast::<RI2i>();
                let f: unsafe extern "C" fn(
                    *mut c_void,
                    *mut c_void,
                    u32,
                    *mut c_void,
                    u32,
                    u32,
                    *const c_void,
                    u32,
                ) = core::mem::transmute(REAL.get(id));
                f(r.cb, r.s, r.sl, r.d, r.dl, r.n, r.r, r.f);
            }
            E_vkCmdClearColorImage | E_vkCmdClearDepthStencilImage => {
                let r = &*h.cast::<RClr>();
                let f: unsafe extern "C" fn(
                    *mut c_void,
                    *mut c_void,
                    u32,
                    *const c_void,
                    u32,
                    *const c_void,
                ) = core::mem::transmute(REAL.get(id));
                f(r.cb, r.im, r.l, r.v.as_ptr().cast(), r.n, r.r);
            }
            E_vkCmdClearAttachments => {
                let r = &*h.cast::<RClra>();
                let f: unsafe extern "C" fn(*mut c_void, u32, *const c_void, u32, *const c_void) =
                    core::mem::transmute(REAL.get(id));
                f(r.cb, r.na, r.a, r.nr, r.r);
            }
            E_vkCmdBeginRendering => {
                let r = &*h.cast::<RRend>();
                let f: unsafe extern "C" fn(*mut c_void, *const VkRenderingInfoRaw) =
                    core::mem::transmute(REAL.get(id));
                f(r.cb, &r.ri);
            }
            E_vkCmdEndRendering | E_vkCmdEndRenderPass => {
                let r = &*h.cast::<RVal>();
                let f: unsafe extern "C" fn(*mut c_void) = core::mem::transmute(REAL.get(id));
                f(r.cb);
            }
            E_vkCmdBeginRenderPass => {
                let r = &*h.cast::<RRpb>();
                let mut rb = r.rb;
                if r.ab.bytes.as_ptr().cast::<i32>().read() != 0 {
                    write_ptr_at(
                        rb.bytes.as_mut_ptr(),
                        OFF_PNEXT,
                        (&r.ab as *const VkRpAttBeginRaw).cast_mut().cast(),
                    );
                }
                let f: unsafe extern "C" fn(*mut c_void, *const VkRpBeginRaw, u32) =
                    core::mem::transmute(REAL.get(id));
                f(r.cb, &rb, r.sc);
            }
            E_vkCmdBindPipeline => {
                let r = &*h.cast::<RPipe>();
                let f: unsafe extern "C" fn(*mut c_void, u32, *mut c_void) =
                    core::mem::transmute(REAL.get(id));
                f(r.cb, r.bp, r.p);
            }
            E_vkCmdBindDescriptorSets => {
                let r = &*h.cast::<RSets>();
                let f: unsafe extern "C" fn(
                    *mut c_void,
                    u32,
                    *mut c_void,
                    u32,
                    u32,
                    *const c_void,
                    u32,
                    *const u32,
                ) = core::mem::transmute(REAL.get(id));
                f(r.cb, r.bp, r.l, r.first, r.n, r.s, r.nd, r.d);
            }
            E_vkCmdBindVertexBuffers2 => {
                let r = &*h.cast::<RVb>();
                let f: unsafe extern "C" fn(
                    *mut c_void,
                    u32,
                    u32,
                    *const c_void,
                    *const u64,
                    *const u64,
                    *const u64,
                ) = core::mem::transmute(REAL.get(id));
                f(r.cb, r.first, r.n, r.b, r.o, r.sz, r.st);
            }
            E_vkCmdBindIndexBuffer => {
                let r = &*h.cast::<RIb>();
                let f: unsafe extern "C" fn(*mut c_void, *mut c_void, u64, u32) =
                    core::mem::transmute(REAL.get(id));
                f(r.cb, r.b, r.o, r.t);
            }
            E_vkCmdBindIndexBuffer2KHR => {
                let r = &*h.cast::<RIb2>();
                let f: unsafe extern "C" fn(*mut c_void, *mut c_void, u64, u64, u32) =
                    core::mem::transmute(REAL.get(id));
                f(r.cb, r.b, r.o, r.size, r.t);
            }
            E_vkCmdDraw => {
                let r = &*h.cast::<RDraw>();
                let f: unsafe extern "C" fn(*mut c_void, u32, u32, u32, u32) =
                    core::mem::transmute(REAL.get(id));
                f(r.cb, r.a, r.b, r.c, r.d);
            }
            E_vkCmdDrawIndexed => {
                let r = &*h.cast::<RDraw>();
                let f: unsafe extern "C" fn(*mut c_void, u32, u32, u32, i32, u32) =
                    core::mem::transmute(REAL.get(id));
                f(r.cb, r.a, r.b, r.c, r.e, r.f);
            }
            E_vkCmdDrawIndirect | E_vkCmdDrawIndexedIndirect | E_vkCmdDrawMeshTasksIndirectEXT => {
                let r = &*h.cast::<RInd>();
                let f: unsafe extern "C" fn(*mut c_void, *mut c_void, u64, u32, u32) =
                    core::mem::transmute(REAL.get(id));
                f(r.cb, r.b, r.o, r.n, r.st);
            }
            E_vkCmdDrawIndirectCount | E_vkCmdDrawIndexedIndirectCount => {
                let r = &*h.cast::<RIndc>();
                let f: unsafe extern "C" fn(
                    *mut c_void,
                    *mut c_void,
                    u64,
                    *mut c_void,
                    u64,
                    u32,
                    u32,
                ) = core::mem::transmute(REAL.get(id));
                f(r.cb, r.b, r.o, r.cb2, r.o2, r.n, r.st);
            }
            E_vkCmdDispatch | E_vkCmdDrawMeshTasksEXT => {
                let r = &*h.cast::<RDraw>();
                let f: unsafe extern "C" fn(*mut c_void, u32, u32, u32) =
                    core::mem::transmute(REAL.get(id));
                f(r.cb, r.a, r.b, r.c);
            }
            E_vkCmdDispatchBase => {
                let r = &*h.cast::<RDraw>();
                let f: unsafe extern "C" fn(*mut c_void, u32, u32, u32, u32, u32, u32) =
                    core::mem::transmute(REAL.get(id));
                f(r.cb, r.a, r.b, r.c, r.d, r.f, r.e as u32);
            }
            E_vkCmdDispatchIndirect => {
                let r = &*h.cast::<RInd>();
                let f: unsafe extern "C" fn(*mut c_void, *mut c_void, u64) =
                    core::mem::transmute(REAL.get(id));
                f(r.cb, r.b, r.o);
            }
            E_vkCmdSetViewport | E_vkCmdSetScissor => {
                let r = &*h.cast::<RVps>();
                let f: unsafe extern "C" fn(*mut c_void, u32, u32, *const c_void) =
                    core::mem::transmute(REAL.get(id));
                f(r.cb, r.first, r.n, r.p);
            }
            E_vkCmdSetCullMode
            | E_vkCmdSetFrontFace
            | E_vkCmdSetPrimitiveTopology
            | E_vkCmdSetDepthTestEnable
            | E_vkCmdSetDepthWriteEnable
            | E_vkCmdSetDepthCompareOp
            | E_vkCmdSetDepthBoundsTestEnable
            | E_vkCmdSetStencilTestEnable
            | E_vkCmdSetDepthBiasEnable
            | E_vkCmdSetRasterizerDiscardEnable
            | E_vkCmdSetPrimitiveRestartEnable
            | E_vkCmdSetAttachmentFeedbackLoopEnableEXT => {
                let r = &*h.cast::<RVal>();
                let f: unsafe extern "C" fn(*mut c_void, u32) = core::mem::transmute(REAL.get(id));
                f(r.cb, r.v[0]);
            }
            E_vkCmdSetStencilOp => {
                let r = &*h.cast::<RVal>();
                let f: unsafe extern "C" fn(*mut c_void, u32, u32, u32, u32, u32) =
                    core::mem::transmute(REAL.get(id));
                f(r.cb, r.v[0], r.v[1], r.v[2], r.v[3], r.v[4]);
            }
            E_vkCmdSetStencilCompareMask
            | E_vkCmdSetStencilWriteMask
            | E_vkCmdSetStencilReference => {
                let r = &*h.cast::<RVal>();
                let f: unsafe extern "C" fn(*mut c_void, u32, u32) =
                    core::mem::transmute(REAL.get(id));
                f(r.cb, r.v[0], r.v[1]);
            }
            E_vkCmdSetDepthBias => {
                let r = &*h.cast::<RVal>();
                let f: unsafe extern "C" fn(*mut c_void, f32, f32, f32) =
                    core::mem::transmute(REAL.get(id));
                f(r.cb, r.f[0], r.f[1], r.f[2]);
            }
            E_vkCmdSetBlendConstants => {
                let r = &*h.cast::<RVal>();
                let f: unsafe extern "C" fn(*mut c_void, *const [f32; 4]) =
                    core::mem::transmute(REAL.get(id));
                f(r.cb, &r.f);
            }
            E_vkCmdSetLineWidth => {
                let r = &*h.cast::<RVal>();
                let f: unsafe extern "C" fn(*mut c_void, f32) = core::mem::transmute(REAL.get(id));
                f(r.cb, r.f[0]);
            }
            E_vkCmdPushDescriptorSetKHR => {
                let r = &*h.cast::<RPush>();
                let f: unsafe extern "C" fn(
                    *mut c_void,
                    u32,
                    *mut c_void,
                    u32,
                    u32,
                    *const c_void,
                ) = core::mem::transmute(REAL.get(id));
                f(r.cb, r.bp, r.l, r.set, r.n, r.w);
            }
            E_UPDATE_BIND_SET => {
                let r = &*h.cast::<RUpdBind>();
                if r.n != 0 {
                    let upd = REAL.update_sets.load(Relaxed);
                    if !upd.is_null() {
                        let f: unsafe extern "C" fn(
                            *mut c_void,
                            u32,
                            *const c_void,
                            u32,
                            *const c_void,
                        ) = core::mem::transmute(upd);
                        f(replay_device(), r.n, r.w, 0, null());
                    }
                }
                let f: unsafe extern "C" fn(
                    *mut c_void,
                    u32,
                    *mut c_void,
                    u32,
                    u32,
                    *const c_void,
                    u32,
                    *const u32,
                ) = core::mem::transmute(REAL.get(E_vkCmdBindDescriptorSets));
                f(
                    r.cb,
                    r.bp,
                    r.l,
                    0,
                    1,
                    (&r.set as *const *mut c_void).cast(),
                    0,
                    null(),
                );
            }
            E_vkCmdSetVertexInputEXT => {
                let r = &*h.cast::<RVin>();
                let f: unsafe extern "C" fn(*mut c_void, u32, *const c_void, u32, *const c_void) =
                    core::mem::transmute(REAL.get(id));
                f(r.cb, r.nb, r.b, r.na, r.a);
            }
            E_vkCmdPushConstants => {
                let r = &*h.cast::<RPc>();
                let f: unsafe extern "C" fn(
                    *mut c_void,
                    *mut c_void,
                    u32,
                    u32,
                    u32,
                    *const c_void,
                ) = core::mem::transmute(REAL.get(id));
                f(r.cb, r.l, r.st, r.o, r.n, r.p);
            }
            E_vkCmdBeginQuery => {
                let r = &*h.cast::<RQry>();
                let f: unsafe extern "C" fn(*mut c_void, *mut c_void, u32, u32) =
                    core::mem::transmute(REAL.get(id));
                f(r.cb, r.qp, r.q, r.f);
            }
            E_vkCmdEndQuery => {
                let r = &*h.cast::<RQry>();
                let f: unsafe extern "C" fn(*mut c_void, *mut c_void, u32) =
                    core::mem::transmute(REAL.get(id));
                f(r.cb, r.qp, r.q);
            }
            E_SUBMIT => {
                let r = &*h.cast::<RCall>();
                pn_vkb_enc_turn_wait(r.turn);
                if let Some(f) = r.fn_ptr {
                    let off = checked_a8(core::mem::size_of::<RCall>()).unwrap_or(0);
                    f(h.cast::<u8>().add(off).cast());
                }
                pn_vkb_enc_turn_done(r.turn);
            }
            E_RESET => {
                let r = &*h.cast::<RVal>();
                let rst = REAL.reset_cb.load(Relaxed);
                if !rst.is_null() {
                    let f: unsafe extern "C" fn(*mut c_void, u32) -> i32 =
                        core::mem::transmute(rst);
                    let _ = f(r.cb, 0);
                }
            }
            E_CALL => {
                let r = &*h.cast::<RCall>();
                if let Some(f) = r.fn_ptr {
                    let off = checked_a8(core::mem::size_of::<RCall>()).unwrap_or(0);
                    f(h.cast::<u8>().add(off).cast());
                }
            }
            E_WRAP => {}
            _ => {}
        }
    }
}

unsafe fn hook_slot_with(
    id: u32,
    name: *const c_char,
    wrapper: *mut c_void,
    get_slot: &mut impl FnMut(*const c_char) -> *mut *mut c_void,
) {
    let slot = get_slot(name);
    if slot.is_null() {
        return;
    }
    let real = unsafe { *slot };
    REAL.fns[id as usize].store(real, Release);
    if !real.is_null() {
        unsafe { *slot = wrapper };
    }
}

unsafe fn hook_slot(id: u32, name: *const c_char, wrapper: *mut c_void) {
    // SAFETY: `vka_fn_slot` returns null or pointer to `vk.<fn>` slot.
    unsafe { hook_slot_with(id, name, wrapper, &mut |n| vka_fn_slot(n)) };
}

fn ensure_worker(lane: u32) -> bool {
    let had = pn_vkb_enc_lane_up(lane);
    if had != 0 {
        return had > 0;
    }
    if pn_vkb_enc_worker_up(lane, E_N as u32, Some(enc_setup), Some(enc_run)) == 0 {
        let msg = if lane == 0 {
            "the replay thread records directly"
        } else {
            "the first one records all"
        };
        say!("cannot start the command encoder thread: {msg}");
        return false;
    }
    if lane == 0 {
        say!(
            "command encoder: the replay thread's Vulkan commands are recorded on a thread of their own (DM_VK_ENC=0: on the replay thread)"
        );
    } else {
        say!(
            "command encoder: a submission's parts are recorded on two threads (DM_VK_ENC_THREADS=1: on one)"
        );
    }
    true
}

#[unsafe(no_mangle)]
pub extern "C" fn vka_enc_install() {
    if INSTALLED.swap(true, AcqRel) {
        return;
    }
    let hooks: &[(u32, *const c_char, *mut c_void)] = &[
        (
            E_vkCmdPipelineBarrier,
            c"vkCmdPipelineBarrier".as_ptr(),
            e_pipeline_barrier as *mut c_void,
        ),
        (
            E_vkCmdCopyBuffer,
            c"vkCmdCopyBuffer".as_ptr(),
            e_copy_buffer as *mut c_void,
        ),
        (
            E_vkCmdUpdateBuffer,
            c"vkCmdUpdateBuffer".as_ptr(),
            e_update_buffer as *mut c_void,
        ),
        (
            E_vkCmdFillBuffer,
            c"vkCmdFillBuffer".as_ptr(),
            e_fill_buffer as *mut c_void,
        ),
        (
            E_vkCmdCopyBufferToImage,
            c"vkCmdCopyBufferToImage".as_ptr(),
            e_copy_buf_to_img as *mut c_void,
        ),
        (
            E_vkCmdCopyImageToBuffer,
            c"vkCmdCopyImageToBuffer".as_ptr(),
            e_copy_img_to_buf as *mut c_void,
        ),
        (
            E_vkCmdCopyImage,
            c"vkCmdCopyImage".as_ptr(),
            e_copy_image as *mut c_void,
        ),
        (
            E_vkCmdBlitImage,
            c"vkCmdBlitImage".as_ptr(),
            e_blit_image as *mut c_void,
        ),
        (
            E_vkCmdResolveImage,
            c"vkCmdResolveImage".as_ptr(),
            e_resolve_image as *mut c_void,
        ),
        (
            E_vkCmdClearColorImage,
            c"vkCmdClearColorImage".as_ptr(),
            e_clear_color as *mut c_void,
        ),
        (
            E_vkCmdClearDepthStencilImage,
            c"vkCmdClearDepthStencilImage".as_ptr(),
            e_clear_ds as *mut c_void,
        ),
        (
            E_vkCmdClearAttachments,
            c"vkCmdClearAttachments".as_ptr(),
            e_clear_attachments as *mut c_void,
        ),
        (
            E_vkCmdBeginRendering,
            c"vkCmdBeginRendering".as_ptr(),
            e_begin_rendering as *mut c_void,
        ),
        (
            E_vkCmdEndRendering,
            c"vkCmdEndRendering".as_ptr(),
            e_end_rendering as *mut c_void,
        ),
        (
            E_vkCmdBeginRenderPass,
            c"vkCmdBeginRenderPass".as_ptr(),
            e_begin_render_pass as *mut c_void,
        ),
        (
            E_vkCmdEndRenderPass,
            c"vkCmdEndRenderPass".as_ptr(),
            e_end_render_pass as *mut c_void,
        ),
        (
            E_vkCmdBindPipeline,
            c"vkCmdBindPipeline".as_ptr(),
            e_bind_pipeline as *mut c_void,
        ),
        (
            E_vkCmdBindDescriptorSets,
            c"vkCmdBindDescriptorSets".as_ptr(),
            e_bind_sets as *mut c_void,
        ),
        (
            E_vkCmdBindVertexBuffers2,
            c"vkCmdBindVertexBuffers2".as_ptr(),
            e_bind_vb2 as *mut c_void,
        ),
        (
            E_vkCmdBindIndexBuffer,
            c"vkCmdBindIndexBuffer".as_ptr(),
            e_bind_ib as *mut c_void,
        ),
        (
            E_vkCmdBindIndexBuffer2KHR,
            c"vkCmdBindIndexBuffer2KHR".as_ptr(),
            e_bind_ib2 as *mut c_void,
        ),
        (E_vkCmdDraw, c"vkCmdDraw".as_ptr(), e_draw as *mut c_void),
        (
            E_vkCmdDrawIndexed,
            c"vkCmdDrawIndexed".as_ptr(),
            e_draw_indexed as *mut c_void,
        ),
        (
            E_vkCmdDrawIndirect,
            c"vkCmdDrawIndirect".as_ptr(),
            e_draw_indirect as *mut c_void,
        ),
        (
            E_vkCmdDrawIndexedIndirect,
            c"vkCmdDrawIndexedIndirect".as_ptr(),
            e_draw_indexed_indirect as *mut c_void,
        ),
        (
            E_vkCmdDispatch,
            c"vkCmdDispatch".as_ptr(),
            e_dispatch as *mut c_void,
        ),
        (
            E_vkCmdDispatchIndirect,
            c"vkCmdDispatchIndirect".as_ptr(),
            e_dispatch_indirect as *mut c_void,
        ),
        (
            E_vkCmdDispatchBase,
            c"vkCmdDispatchBase".as_ptr(),
            e_dispatch_base as *mut c_void,
        ),
        (
            E_vkCmdSetViewport,
            c"vkCmdSetViewport".as_ptr(),
            e_set_viewport as *mut c_void,
        ),
        (
            E_vkCmdSetScissor,
            c"vkCmdSetScissor".as_ptr(),
            e_set_scissor as *mut c_void,
        ),
        (
            E_vkCmdSetCullMode,
            c"vkCmdSetCullMode".as_ptr(),
            e_set_cull_mode as *mut c_void,
        ),
        (
            E_vkCmdSetFrontFace,
            c"vkCmdSetFrontFace".as_ptr(),
            e_set_front_face as *mut c_void,
        ),
        (
            E_vkCmdSetPrimitiveTopology,
            c"vkCmdSetPrimitiveTopology".as_ptr(),
            e_set_topology as *mut c_void,
        ),
        (
            E_vkCmdSetDepthTestEnable,
            c"vkCmdSetDepthTestEnable".as_ptr(),
            e_set_depth_test as *mut c_void,
        ),
        (
            E_vkCmdSetDepthWriteEnable,
            c"vkCmdSetDepthWriteEnable".as_ptr(),
            e_set_depth_write as *mut c_void,
        ),
        (
            E_vkCmdSetDepthCompareOp,
            c"vkCmdSetDepthCompareOp".as_ptr(),
            e_set_depth_cmp as *mut c_void,
        ),
        (
            E_vkCmdSetDepthBoundsTestEnable,
            c"vkCmdSetDepthBoundsTestEnable".as_ptr(),
            e_set_depth_bounds_en as *mut c_void,
        ),
        (
            E_vkCmdSetStencilTestEnable,
            c"vkCmdSetStencilTestEnable".as_ptr(),
            e_set_stencil_test as *mut c_void,
        ),
        (
            E_vkCmdSetStencilOp,
            c"vkCmdSetStencilOp".as_ptr(),
            e_set_stencil_op as *mut c_void,
        ),
        (
            E_vkCmdSetStencilCompareMask,
            c"vkCmdSetStencilCompareMask".as_ptr(),
            e_set_stencil_cmp_mask as *mut c_void,
        ),
        (
            E_vkCmdSetStencilWriteMask,
            c"vkCmdSetStencilWriteMask".as_ptr(),
            e_set_stencil_write_mask as *mut c_void,
        ),
        (
            E_vkCmdSetStencilReference,
            c"vkCmdSetStencilReference".as_ptr(),
            e_set_stencil_ref as *mut c_void,
        ),
        (
            E_vkCmdSetDepthBias,
            c"vkCmdSetDepthBias".as_ptr(),
            e_set_depth_bias as *mut c_void,
        ),
        (
            E_vkCmdSetDepthBiasEnable,
            c"vkCmdSetDepthBiasEnable".as_ptr(),
            e_set_depth_bias_en as *mut c_void,
        ),
        (
            E_vkCmdSetRasterizerDiscardEnable,
            c"vkCmdSetRasterizerDiscardEnable".as_ptr(),
            e_set_rast_discard as *mut c_void,
        ),
        (
            E_vkCmdSetPrimitiveRestartEnable,
            c"vkCmdSetPrimitiveRestartEnable".as_ptr(),
            e_set_prim_restart as *mut c_void,
        ),
        (
            E_vkCmdSetBlendConstants,
            c"vkCmdSetBlendConstants".as_ptr(),
            e_set_blend_constants as *mut c_void,
        ),
        (
            E_vkCmdSetLineWidth,
            c"vkCmdSetLineWidth".as_ptr(),
            e_set_line_width as *mut c_void,
        ),
        (
            E_vkCmdPushDescriptorSetKHR,
            c"vkCmdPushDescriptorSetKHR".as_ptr(),
            e_push_desc as *mut c_void,
        ),
        (
            E_vkCmdSetVertexInputEXT,
            c"vkCmdSetVertexInputEXT".as_ptr(),
            e_set_vertex_input as *mut c_void,
        ),
        (
            E_vkCmdPushConstants,
            c"vkCmdPushConstants".as_ptr(),
            e_push_constants as *mut c_void,
        ),
        (
            E_vkCmdDrawMeshTasksEXT,
            c"vkCmdDrawMeshTasksEXT".as_ptr(),
            e_draw_mesh as *mut c_void,
        ),
        (
            E_vkCmdDrawMeshTasksIndirectEXT,
            c"vkCmdDrawMeshTasksIndirectEXT".as_ptr(),
            e_draw_mesh_indirect as *mut c_void,
        ),
        (
            E_vkCmdDrawIndirectCount,
            c"vkCmdDrawIndirectCount".as_ptr(),
            e_draw_indirect_count as *mut c_void,
        ),
        (
            E_vkCmdDrawIndexedIndirectCount,
            c"vkCmdDrawIndexedIndirectCount".as_ptr(),
            e_draw_indexed_indirect_count as *mut c_void,
        ),
        (
            E_vkCmdBeginQuery,
            c"vkCmdBeginQuery".as_ptr(),
            e_begin_query as *mut c_void,
        ),
        (
            E_vkCmdEndQuery,
            c"vkCmdEndQuery".as_ptr(),
            e_end_query as *mut c_void,
        ),
        (
            E_vkCmdSetAttachmentFeedbackLoopEnableEXT,
            c"vkCmdSetAttachmentFeedbackLoopEnableEXT".as_ptr(),
            e_set_fb_loop as *mut c_void,
        ),
    ];
    // SAFETY: `vka_fn_slot` returns valid slots from `vka_dev.c`.
    unsafe {
        for &(id, name, wrapper) in hooks {
            hook_slot(id, name, wrapper);
        }
        let upd = vka_fn_slot(c"vkUpdateDescriptorSets".as_ptr());
        if !upd.is_null() {
            REAL.update_sets.store(*upd, Release);
        }
        let rst = vka_fn_slot(c"vkResetCommandBuffer".as_ptr());
        if !rst.is_null() {
            REAL.reset_cb.store(*rst, Release);
        }
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn vka_enc_waits() -> u64 {
    pn_vkb_enc_waits()
}

#[unsafe(no_mangle)]
pub extern "C" fn vka_enc_tid() -> c_int {
    pn_vkb_enc_lane_tid(0)
}

#[unsafe(no_mangle)]
pub extern "C" fn vka_enc_sync() {
    clear_binds();
    pn_vkb_enc_sync_lanes();
}

#[unsafe(no_mangle)]
pub extern "C" fn vka_enc_start(cb: *mut c_void) {
    vka_enc_sync();
    // SAFETY: read-only access to live controls, HAL defaults, and diagnostic flags.
    unsafe {
        let live = vka_rt_live();
        let enabled = if live.is_null() {
            true
        } else {
            (*live).enc_enabled.load(Relaxed)
        };
        if !enabled
            || pn_vkb_gp_active != 0
            || vka_nan_on() != 0
            || vka_texstats_on() != 0
            || !ensure_worker(0)
        {
            pn_vkb_enc_ecb_set(null_mut());
            return;
        }
        let defs = vka_hal_defaults();
        let nt = if live.is_null() {
            0
        } else {
            (*live).enc_threads.load(Relaxed)
        };
        let two_want = if nt != 0 {
            nt > 1
        } else {
            !defs.is_null() && (*defs).enc_two
        };
        let two = two_want && ensure_worker(1);
        let batch = if live.is_null() {
            4096
        } else {
            (*live).enc_batch.load(Relaxed)
        };
        let spin_us = if live.is_null() {
            200
        } else {
            (*live).enc_spin_us.load(Relaxed)
        };
        let tail_every = if live.is_null() {
            16384
        } else {
            (*live).enc_tail_every.load(Relaxed)
        };
        pn_vkb_enc_lane_set_active(0);
        pn_vkb_enc_config(c_int::from(two), batch, spin_us, tail_every);
        let enc_binds = if live.is_null() {
            false
        } else {
            (*live).enc_binds.load(Relaxed)
        };
        let filter = if live.is_null() {
            -1i32
        } else {
            (*live).dyn_filter.load(Relaxed)
        };
        let filter_on = if filter < 0 {
            !defs.is_null() && (*defs).dyn_filter
        } else {
            filter == 1
        };
        FILTER_BINDS.store(enc_binds && filter_on, Relaxed);
        pn_vkb_enc_ecb_set(cb);
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn vka_enc_stop() {
    clear_binds();
    pn_vkb_enc_stop_worker();
}

#[unsafe(no_mangle)]
pub extern "C" fn vka_enc_on() -> c_int {
    pn_vkb_enc_on()
}

/// # Safety
///
/// `arg` must be null (when `n == 0`) or readable for `n` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vka_enc_call(
    fn_ptr: Option<unsafe extern "C" fn(*const c_void)>,
    arg: *const c_void,
    n: usize,
) -> c_int {
    if pn_vkb_enc_on() == 0 {
        return 0;
    }
    clear_binds();
    // SAFETY: forwarded under the same contract.
    unsafe { pn_vkb_enc_call_rec(fn_ptr, arg, n) }
}

/// # Safety
///
/// `a` and `b` must be null (when `n == 0`) or readable for `n` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vka_enc_part(
    next: *mut c_void,
    submit: Option<unsafe extern "C" fn(*const c_void)>,
    a: *const c_void,
    begin: Option<unsafe extern "C" fn(*const c_void)>,
    b: *const c_void,
    n: usize,
) -> c_int {
    if pn_vkb_enc_on() == 0 {
        return 0;
    }
    clear_binds();
    // SAFETY: forwarded under the same contract.
    unsafe { pn_vkb_enc_part_rec(next, submit, a, begin, b, n) }
}

/// Nothing is being recorded, and the GPU is done with a submission whose parts were recorded into
/// `cb` and `more`: each is reset now, by the thread that has its pool. Qualcomm's driver takes
/// about 0.5 ms a part for that and up to 2 ms for a submission's first, which the start of the
/// next submission waited for. Call `vka_enc_sync` before reusing those command buffers.
///
/// # Safety
///
/// `more` must be null or readable for `n` command buffer pointers when `n > 0`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vka_enc_reset_ahead(cb: *mut c_void, more: *const *mut c_void, n: c_int) {
    // SAFETY: forwarded under the same contract.
    unsafe { pn_vkb_enc_reset_ahead_rec(cb, more.cast_mut().cast(), n) };
}

/// # Safety
///
/// `w` must be null (when `n == 0`) or readable for `n` `VkWriteDescriptorSet` entries.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vka_enc_update_bind_set(
    cb: *mut c_void,
    bp: u32,
    l: *mut c_void,
    set: *mut c_void,
    n: u32,
    w: *const c_void,
) {
    let extra = unsafe { pn_vkb_writes_size(w, n) };
    let mine = is_mine(cb);
    if !mine || extra == usize::MAX {
        if mine {
            pn_vkb_enc_note_direct();
            vka_enc_sync();
        }
        unsafe {
            if n != 0 {
                let upd = REAL.update_sets.load(Relaxed);
                if !upd.is_null() {
                    let f: unsafe extern "C" fn(
                        *mut c_void,
                        u32,
                        *const c_void,
                        u32,
                        *const c_void,
                    ) = core::mem::transmute(upd);
                    f(replay_device(), n, w, 0, null());
                }
            }
            let bind = REAL.get(E_vkCmdBindDescriptorSets);
            if !bind.is_null() {
                let f: unsafe extern "C" fn(
                    *mut c_void,
                    u32,
                    *mut c_void,
                    u32,
                    u32,
                    *const c_void,
                    u32,
                    *const u32,
                ) = core::mem::transmute(bind);
                f(
                    cb,
                    bp,
                    l,
                    0,
                    1,
                    (&set as *const *mut c_void).cast(),
                    0,
                    null(),
                );
            }
        }
        return;
    }
    let Some((r, at, total)) = begin_rec::<RUpdBind>(E_UPDATE_BIND_SET, extra) else {
        return;
    };
    if FILTER_BINDS.load(Relaxed) {
        with_binds(|binds| pn_vkb_enc_write(binds, bp, l as u64, 0));
    }
    unsafe {
        pn_vkb_writes_copy(at.cast(), w, n);
        r.write(RUpdBind {
            h: PnVkbEncHdr {
                id: E_UPDATE_BIND_SET,
                size: total as u32,
            },
            cb,
            bp,
            l,
            set,
            n,
            w: at.cast(),
        });
    }
    rec_done_fast(total);
}

/// # Safety
///
/// `b` must be null or writable for `n` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vka_enc_pace(b: *mut c_char, n: usize, frames: f64) {
    // SAFETY: static `ENC_NAMES` array has `E_N` entries.
    unsafe { pn_vkb_enc_pace_fmt(ENC_NAMES.as_ptr(), E_N, frames, b, n) };
}

/// # Safety
///
/// `b` must be null or writable for `n` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vka_enc_stats(b: *mut c_char, n: usize, frames: f64) {
    let mut t = crate::diag::PnVkbEncStats::default();
    // SAFETY: valid local output struct and caller-provided buffer.
    unsafe {
        pn_vkb_enc_stats_take(&mut t);
        crate::diag::pn_vkb_enc_stats(&t, frames, b, n);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::enc::pn_vkb_enc_lane_set_up;
    use core::ffi::CStr;
    use std::sync::Mutex;

    #[test]
    fn enc_names_count_and_checked_a8() {
        assert_eq!(E_N, 63);
        assert_eq!(checked_a8(0), Some(0));
        assert_eq!(checked_a8(1), Some(8));
        assert_eq!(checked_a8(usize::MAX), None);
        assert_eq!(checked_a8(usize::MAX - 6), None);
        assert_eq!(
            checked_scaled(u32::MAX, SZ_IMG_BAR),
            if usize::BITS == 32 {
                None
            } else {
                let sz = (u32::MAX as usize) * SZ_IMG_BAR;
                checked_a8(sz).map(|pad| (sz, pad))
            }
        );
        assert_eq!(checked_add_extra(&[usize::MAX, 8]), None);
        assert!(unsafe { CStr::from_ptr(ENC_NAMES[E_vkCmdDraw as usize]) } == c"vkCmdDraw");
        assert!(
            unsafe {
                CStr::from_ptr(ENC_NAMES[E_vkCmdSetAttachmentFeedbackLoopEnableEXT as usize])
            } == c"vkCmdSetAttachmentFeedbackLoopEnableEXT"
        );
    }

    #[test]
    fn mock_slot_round_trip_and_overflow_guards() {
        use std::sync::atomic::AtomicUsize;

        static TEST_LOCK: Mutex<()> = Mutex::new(());
        static BARRIER_CALLS: AtomicUsize = AtomicUsize::new(0);
        static REND_CALLS: AtomicUsize = AtomicUsize::new(0);
        static RP_CALLS: AtomicUsize = AtomicUsize::new(0);
        static VB2_CALLS: AtomicUsize = AtomicUsize::new(0);
        static DISPATCH_CALLS: AtomicUsize = AtomicUsize::new(0);
        static B2I_CALLS: AtomicUsize = AtomicUsize::new(0);
        static I2B_CALLS: AtomicUsize = AtomicUsize::new(0);
        static BIND_SETS_CALLS: AtomicUsize = AtomicUsize::new(0);
        static RESET_CALLS: AtomicUsize = AtomicUsize::new(0);
        static SUBMIT_CALLS: AtomicUsize = AtomicUsize::new(0);
        static BEGIN_CALLS: AtomicUsize = AtomicUsize::new(0);

        struct ResetGuard {
            prev_cb: *mut c_void,
            prev_filter: bool,
        }
        impl Drop for ResetGuard {
            fn drop(&mut self) {
                pn_vkb_enc_ecb_set(self.prev_cb);
                FILTER_BINDS.store(self.prev_filter, Release);
                pn_vkb_enc_lane_set_up(0, 0);
                clear_binds();
            }
        }

        #[allow(clippy::too_many_arguments)]
        unsafe extern "C" fn mock_barrier(
            cb: *mut c_void,
            s: u32,
            d: u32,
            f: u32,
            nm: u32,
            _m: *const c_void,
            nb: u32,
            _b: *const c_void,
            ni: u32,
            _i: *const c_void,
        ) {
            assert_eq!(cb as usize, 0xCB01);
            assert_eq!((s, d, f, nm, nb, ni), (0x10, 0x20, 0x01, 1, 0, 0));
            BARRIER_CALLS.fetch_add(1, Relaxed);
        }
        unsafe extern "C" fn mock_begin_rendering(cb: *mut c_void, ri: *const VkRenderingInfoRaw) {
            assert_eq!(cb as usize, 0xCB01);
            assert_eq!((ri as usize) % 8, 0);
            unsafe {
                assert_eq!(read_u32_at(ri.cast::<u8>(), 44), 1);
                assert!(!read_ptr_at(ri.cast::<u8>(), 48).is_null());
            }
            REND_CALLS.fetch_add(1, Relaxed);
        }
        unsafe extern "C" fn mock_begin_rp(cb: *mut c_void, rb: *const VkRpBeginRaw, sc: u32) {
            assert_eq!(cb as usize, 0xCB01);
            assert_eq!((rb as usize) % 8, 0);
            assert_eq!(sc, 1);
            unsafe {
                assert_eq!(read_u32_at(rb.cast::<u8>(), 48), 1);
                assert!(!read_ptr_at(rb.cast::<u8>(), 56).is_null());
            }
            RP_CALLS.fetch_add(1, Relaxed);
        }
        unsafe extern "C" fn mock_bind_vb2(
            cb: *mut c_void,
            first: u32,
            n: u32,
            b: *const c_void,
            o: *const u64,
            sz: *const u64,
            st: *const u64,
        ) {
            assert_eq!(cb as usize, 0xCB01);
            assert_eq!((first, n), (2, 1));
            assert!(!b.is_null() && !o.is_null() && !sz.is_null() && !st.is_null());
            unsafe {
                assert_eq!(*o, 64);
                assert_eq!(*sz, 128);
                assert_eq!(*st, 16);
            }
            VB2_CALLS.fetch_add(1, Relaxed);
        }
        unsafe extern "C" fn mock_dispatch_base(
            cb: *mut c_void,
            bx: u32,
            by: u32,
            bz: u32,
            x: u32,
            y: u32,
            z: u32,
        ) {
            assert_eq!(cb as usize, 0xCB01);
            assert_eq!((bx, by, bz, x, y, z), (1, 2, 3, 4, 5, 6));
            DISPATCH_CALLS.fetch_add(1, Relaxed);
        }
        unsafe extern "C" fn mock_b2i(
            cb: *mut c_void,
            b: *mut c_void,
            im: *mut c_void,
            l: u32,
            n: u32,
            r: *const c_void,
        ) {
            assert_eq!(
                (cb as usize, b as usize, im as usize, l, n),
                (0xCB01, 0xB1, 0x11, 6, 1)
            );
            assert!(!r.is_null());
            B2I_CALLS.fetch_add(1, Relaxed);
        }
        unsafe extern "C" fn mock_i2b(
            cb: *mut c_void,
            im: *mut c_void,
            l: u32,
            b: *mut c_void,
            n: u32,
            r: *const c_void,
        ) {
            assert_eq!(
                (cb as usize, im as usize, l, b as usize, n),
                (0xCB01, 0x12, 7, 0xB2, 1)
            );
            assert!(!r.is_null());
            I2B_CALLS.fetch_add(1, Relaxed);
        }
        unsafe extern "C" fn mock_bind_sets(
            cb: *mut c_void,
            bp: u32,
            l: *mut c_void,
            first: u32,
            n: u32,
            s: *const c_void,
            nd: u32,
            _d: *const u32,
        ) {
            assert_eq!(
                (cb as usize, bp, l as usize, first, n, nd),
                (0xCB01, 0, 0x77, 0, 1, 0)
            );
            assert!(!s.is_null());
            unsafe { assert_eq!(*(s.cast::<usize>()), 0x55) };
            BIND_SETS_CALLS.fetch_add(1, Relaxed);
        }
        unsafe extern "C" fn mock_reset(cb: *mut c_void, _flags: u32) -> i32 {
            assert_eq!(cb as usize, 0xCB02);
            RESET_CALLS.fetch_add(1, Relaxed);
            0
        }
        unsafe extern "C" fn mock_submit(arg: *const c_void) {
            assert_eq!(unsafe { *(arg.cast::<u32>()) }, 0xCAFE);
            SUBMIT_CALLS.fetch_add(1, Relaxed);
        }
        unsafe extern "C" fn mock_begin(arg: *const c_void) {
            assert_eq!(unsafe { *(arg.cast::<u32>()) }, 0xBEEF);
            BEGIN_CALLS.fetch_add(1, Relaxed);
        }

        let _lock = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _guard = ResetGuard {
            prev_cb: ecb_get(),
            prev_filter: FILTER_BINDS.load(Relaxed),
        };
        BARRIER_CALLS.store(0, Relaxed);
        REND_CALLS.store(0, Relaxed);
        RP_CALLS.store(0, Relaxed);
        VB2_CALLS.store(0, Relaxed);
        DISPATCH_CALLS.store(0, Relaxed);
        B2I_CALLS.store(0, Relaxed);
        I2B_CALLS.store(0, Relaxed);
        BIND_SETS_CALLS.store(0, Relaxed);
        RESET_CALLS.store(0, Relaxed);
        SUBMIT_CALLS.store(0, Relaxed);
        BEGIN_CALLS.store(0, Relaxed);

        let mut bar_slot = mock_barrier as *mut c_void;
        unsafe {
            hook_slot_with(
                E_vkCmdPipelineBarrier,
                c"vkCmdPipelineBarrier".as_ptr(),
                e_pipeline_barrier as *mut c_void,
                &mut |_name| &mut bar_slot,
            );
        }
        assert_eq!(bar_slot, e_pipeline_barrier as *mut c_void);
        assert_eq!(
            REAL.get(E_vkCmdPipelineBarrier),
            mock_barrier as *mut c_void
        );
        REAL.fns[E_vkCmdBeginRendering as usize]
            .store(mock_begin_rendering as *mut c_void, Release);
        REAL.fns[E_vkCmdBeginRenderPass as usize].store(mock_begin_rp as *mut c_void, Release);
        REAL.fns[E_vkCmdBindVertexBuffers2 as usize].store(mock_bind_vb2 as *mut c_void, Release);
        REAL.fns[E_vkCmdDispatchBase as usize].store(mock_dispatch_base as *mut c_void, Release);
        REAL.fns[E_vkCmdCopyBufferToImage as usize].store(mock_b2i as *mut c_void, Release);
        REAL.fns[E_vkCmdCopyImageToBuffer as usize].store(mock_i2b as *mut c_void, Release);
        REAL.fns[E_vkCmdBindDescriptorSets as usize].store(mock_bind_sets as *mut c_void, Release);
        REAL.reset_cb.store(mock_reset as *mut c_void, Release);

        assert_eq!(crate::enc::pn_vkb_enc_ring_alloc(0), 1);
        let fake_cb = 0xCB01 as *mut c_void;
        pn_vkb_enc_config(0, 0, 0, 0);
        pn_vkb_enc_lane_set_active(0);
        pn_vkb_enc_lane_set_up(0, 1);
        pn_vkb_enc_ecb_set(fake_cb);
        assert_eq!(pn_vkb_enc_lane_up(0), 1);

        let mut tail = crate::enc::pn_vkb_enc_consumer_head(0);
        let mut tpub = tail;
        let ring = crate::enc::pn_vkb_enc_ring_ptr(0);
        assert!(!ring.is_null());

        unsafe {
            let mem_bar = [0u8; SZ_MEM_BAR];
            e_pipeline_barrier(
                fake_cb,
                0x10,
                0x20,
                0x01,
                1,
                mem_bar.as_ptr().cast(),
                0,
                null(),
                0,
                null(),
            );

            let att = [0u8; SZ_REND_ATT];
            let mut ri = VkRenderingInfoRaw { bytes: [0; 72] };
            ri.bytes[44..48].copy_from_slice(&1u32.to_ne_bytes());
            write_ptr_at(ri.bytes.as_mut_ptr(), 48, att.as_ptr().cast_mut().cast());
            e_begin_rendering(fake_cb, &ri);

            let cv = [0u8; 16];
            let mut rb = VkRpBeginRaw { bytes: [0; 64] };
            rb.bytes[48..52].copy_from_slice(&1u32.to_ne_bytes());
            write_ptr_at(rb.bytes.as_mut_ptr(), 56, cv.as_ptr().cast_mut().cast());
            e_begin_render_pass(fake_cb, &rb, 1);

            let vb_buf = 0x99usize;
            let (vb_off, vb_sz, vb_st) = (64u64, 128u64, 16u64);
            e_bind_vb2(
                fake_cb,
                2,
                1,
                (&vb_buf as *const usize).cast(),
                &vb_off,
                &vb_sz,
                &vb_st,
            );
            e_dispatch_base(fake_cb, 1, 2, 3, 4, 5, 6);

            let b2i_reg = [0u8; SZ_BUF_IMG_COPY];
            e_copy_buf_to_img(
                fake_cb,
                0xB1 as *mut c_void,
                0x11 as *mut c_void,
                6,
                1,
                b2i_reg.as_ptr().cast(),
            );
            e_copy_img_to_buf(
                fake_cb,
                0x12 as *mut c_void,
                7,
                0xB2 as *mut c_void,
                1,
                b2i_reg.as_ptr().cast(),
            );

            FILTER_BINDS.store(true, Release);
            vka_enc_update_bind_set(
                fake_cb,
                0,
                0x77 as *mut c_void,
                0x55 as *mut c_void,
                0,
                null(),
            );

            let submit_arg = 0xCAFEu32;
            let begin_arg = 0xBEEFu32;
            assert_eq!(
                vka_enc_part(
                    fake_cb,
                    Some(mock_submit),
                    (&submit_arg as *const u32).cast(),
                    Some(mock_begin),
                    (&begin_arg as *const u32).cast(),
                    core::mem::size_of::<u32>(),
                ),
                1
            );
            pn_vkb_enc_config(1, 0, 0, 0);
            vka_enc_reset_ahead(0xCB02 as *mut c_void, null(), 0);
            pn_vkb_enc_config(0, 0, 0, 0);
            let head_before_ovf = crate::enc::pn_vkb_enc_consumer_head(0);
            e_copy_buf_to_img(
                fake_cb,
                0xB1 as *mut c_void,
                0x11 as *mut c_void,
                6,
                u32::MAX,
                null(),
            );
            assert_eq!(crate::enc::pn_vkb_enc_consumer_head(0), head_before_ovf);
            crate::enc::pn_vkb_enc_flush_pub();
        }

        let mut head = crate::enc::pn_vkb_enc_consumer_head(0);
        assert!(head > tail);
        while tail < head {
            let off = (tail as usize) % crate::enc::PN_VKB_ENC_RING;
            let h = unsafe { ring.add(off).cast::<PnVkbEncHdr>() };
            let sz = unsafe { (*h).size } as u64;
            assert!(sz >= 8);
            unsafe { enc_run(h.cast()) };
            tail += sz;
            head = unsafe { crate::enc::pn_vkb_enc_consumer_advance(0, tail, &mut tpub, head) };
        }

        assert_eq!(BARRIER_CALLS.load(Relaxed), 1);
        assert_eq!(REND_CALLS.load(Relaxed), 1);
        assert_eq!(RP_CALLS.load(Relaxed), 1);
        assert_eq!(VB2_CALLS.load(Relaxed), 1);
        assert_eq!(DISPATCH_CALLS.load(Relaxed), 1);
        assert_eq!(B2I_CALLS.load(Relaxed), 1);
        assert_eq!(I2B_CALLS.load(Relaxed), 1);
        assert_eq!(BIND_SETS_CALLS.load(Relaxed), 1);
        assert_eq!(SUBMIT_CALLS.load(Relaxed), 1);
        assert_eq!(BEGIN_CALLS.load(Relaxed), 1);
        assert_eq!(RESET_CALLS.load(Relaxed), 1);
    }

    #[test]
    fn lock_free_binds_reset_on_clear_generation() {
        // Compute pipeline elision should trigger on repeat, then stop after clear_binds().
        clear_binds();
        assert!(!with_binds(|b| pn_vkb_enc_pipeline(b, 1, 0x42)));
        assert!(with_binds(|b| pn_vkb_enc_pipeline(b, 1, 0x42)));
        clear_binds();
        assert!(!with_binds(|b| pn_vkb_enc_pipeline(b, 1, 0x42)));
    }
}
