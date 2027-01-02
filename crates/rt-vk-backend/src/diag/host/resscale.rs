// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 davdxpx
//! Resolution scale (`DM_RES_SCALE`) image lifecycle, deny table, and statistics migrated from
//! `engine/gfx/vk_android/vka_resscale.inc`.

use super::replay::vka_rt_str;
use super::{put, red, say};
use crate::texture::{
    pn_vkb_reg_again, pn_vkb_tex_cache, pn_vkb_tex_image_rescale, pn_vkb_tex_image_take,
    rs_barrier, rs_format_features, rs_frame, rs_lock, rs_max_image_2d, rs_set_want_q,
};
use core::ffi::{CStr, c_char, c_int, c_void};
use core::sync::atomic::{AtomicI32, AtomicU32, Ordering::*};
use rt_config::PnConfigStrId;
use rt_ir::objects::PnNvnTexture;
use rt_texture::format::{FEAT_BLIT_DST, FEAT_BLIT_SRC, PnFormatPlan};
use rt_texture::image::PnTexImg;
use rt_texture::res_scale::{
    PN_TEX_RS_DENY_MAX, PN_TEX_RS_ONE, PnTexRsDeny, PnTexRsShape, pn_tex_rs_bytes,
    pn_tex_rs_denied, pn_tex_rs_deny, pn_tex_rs_dim, pn_tex_rs_pair_denied, pn_tex_rs_parse,
};
use std::fmt::Write as _;
use std::sync::Mutex;

#[allow(improper_ctypes)]
unsafe extern "C" {
    fn vka_hal_res_scale() -> *const c_char;
    fn strtod(s: *const c_char, end: *mut *mut c_char) -> f64;
    fn atoi(s: *const c_char) -> c_int;
    #[cfg(not(test))]
    fn vka_imem_zowned();
    #[cfg(not(test))]
    fn img_create(t: *const PnNvnTexture, f: *const PnFormatPlan, base: u32) -> *mut PnTexImg;
    #[cfg(not(test))]
    fn follow_unlock(im: *mut PnTexImg, cb: *mut c_void, made: c_int);
}

#[cfg(not(test))]
use super::fsr3::vka_img_barrier;
#[cfg(test)]
unsafe fn vka_img_barrier(_cb: *mut c_void, _img: u64, _aspect: u32, _from: i32, _to: i32) {}
#[cfg(test)]
unsafe fn vka_imem_zowned() {}
#[cfg(test)]
unsafe fn img_create(
    _t: *const PnNvnTexture,
    _f: *const PnFormatPlan,
    _base: u32,
) -> *mut PnTexImg {
    core::ptr::null_mut()
}
#[cfg(test)]
unsafe fn follow_unlock(_im: *mut PnTexImg, _cb: *mut c_void, _made: c_int) {}

const RS_WHY_FETCH_MIX: usize = 6;
const RS_WHY_N: usize = 9;

const ST_ZERO: u8 = 0;
const NVN_TEXTURE_TARGET_2D: i32 = 1;
const NVN_TEXTURE_FLAGS_VIDEO_DECODE: i32 = 0x2;
const NVN_TEXTURE_FLAGS_IMAGE: i32 = 0x4;
const NVN_TEXTURE_FLAGS_LINEAR: i32 = 0x10;
const NVN_TEXTURE_FLAGS_LINEAR_RENDER_TARGET: i32 = 0x40;
const VK_IMAGE_USAGE_STORAGE_BIT: u32 = 0x8;
const VK_IMAGE_LAYOUT_UNDEFINED: i32 = 0;
const VK_IMAGE_LAYOUT_GENERAL: i32 = 1;
const VK_FORMAT_FEATURE_DEPTH_STENCIL_ATTACHMENT_BIT: u32 = 0x200;

const DEPTH_FORMATS: [(i32, &str); 6] = [
    (124, "D16"),
    (125, "X8D24"),
    (126, "D32F"),
    (127, "S8"),
    (129, "D24S8"),
    (130, "D32FS8"),
];

const RS_WHY: [&str; RS_WHY_N] = [
    "its pass has a target that cannot be scaled",
    "a buffer is copied into it",
    "it is copied into a buffer",
    "a shader writes it as an image",
    "a copy with an unscaled image that a blit cannot convert",
    "a multisample resolve into it",
    "a shader fetches from it by pixel beside unscaled textures",
    "an upscaler stand-in reads or writes it",
    "its storage is uploaded into it",
];

const RS_SHORT: [&str; RS_WHY_N] = [
    "pass mix",
    "B2T",
    "T2B",
    "storage",
    "copy kind",
    "resolve",
    "fetch mix",
    "stand-in",
    "upload",
];

/// C ABI layout matching `vka_rs_stat` in `engine/gfx/vk_android/vka.h`.
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct VkaRsStat {
    pub up: u64,
    pub up_no_mem: u64,
    pub busy: u64,
    pub down: [u64; RS_WHY_N],
    pub skip: u64,
    pub conv: u64,
    pub pass_s: u64,
    pub pass_1: u64,
    pub pass_forced: u64,
    pub fd_all: u64,
    pub fd_none: u64,
    pub fd_mixed: u64,
    pub deny_full: u64,
    pub ctx_key: u64,
}

const _: () = assert!(core::mem::size_of::<VkaRsStat>() == 176);

#[unsafe(no_mangle)]
pub static mut vka_rs_q: u32 = PN_TEX_RS_ONE;

#[unsafe(no_mangle)]
pub static mut vka_rs_st: VkaRsStat = VkaRsStat {
    up: 0,
    up_no_mem: 0,
    busy: 0,
    down: [0; RS_WHY_N],
    skip: 0,
    conv: 0,
    pass_s: 0,
    pass_1: 0,
    pass_forced: 0,
    fd_all: 0,
    fd_none: 0,
    fd_mixed: 0,
    deny_full: 0,
    ctx_key: 0,
};

#[unsafe(no_mangle)]
pub static vka_rs_sh: [AtomicU32; 3] = [const { AtomicU32::new(0) }; 3];

#[unsafe(no_mangle)]
pub static mut vka_rs_mu: libc::pthread_mutex_t = libc::PTHREAD_MUTEX_INITIALIZER;

static RS_DENY: Mutex<PnTexRsDeny> = Mutex::new(PnTexRsDeny {
    n: 0,
    e: [PnTexRsShape {
        w: 0,
        h: 0,
        fmt: 0,
        flags: 0,
        why: 0,
    }; PN_TEX_RS_DENY_MAX],
});
static PREV_STAT: Mutex<VkaRsStat> = Mutex::new(VkaRsStat {
    up: 0,
    up_no_mem: 0,
    busy: 0,
    down: [0; RS_WHY_N],
    skip: 0,
    conv: 0,
    pass_s: 0,
    pass_1: 0,
    pass_forced: 0,
    fd_all: 0,
    fd_none: 0,
    fd_mixed: 0,
    deny_full: 0,
    ctx_key: 0,
});
static RS_POT: AtomicI32 = AtomicI32::new(-1);
static NO_IMG_LOGGED: AtomicI32 = AtomicI32::new(0);

struct WantGuard;

impl Drop for WantGuard {
    fn drop(&mut self) {
        rs_set_want_q(0);
    }
}

fn rs_on() -> bool {
    // SAFETY: set once by `vka_rs_init` before replay begins.
    unsafe { vka_rs_q != PN_TEX_RS_ONE }
}

fn rs_blit_ok(fmt: i32) -> bool {
    let ff = rs_format_features(fmt);
    (ff & FEAT_BLIT_SRC) != 0 && (ff & FEAT_BLIT_DST) != 0
}

fn pot_allowed() -> bool {
    let cur = RS_POT.load(Relaxed);
    if cur >= 0 {
        return cur != 0;
    }
    // SAFETY: `vka_rt_str` returns null or a static NUL-terminated startup config string.
    let on = unsafe {
        let e = vka_rt_str(PnConfigStrId::ResScalePot as u32);
        !e.is_null() && atoi(e) != 0
    };
    RS_POT.store(i32::from(on), Relaxed);
    on
}

fn format_depth_formats(features: impl Fn(i32) -> u32) -> String {
    let mut out = String::new();
    for (i, &(fmt, name)) in DEPTH_FORMATS.iter().enumerate() {
        let ff = features(fmt);
        let at = (ff & VK_FORMAT_FEATURE_DEPTH_STENCIL_ATTACHMENT_BIT) != 0;
        let s = (ff & FEAT_BLIT_SRC) != 0;
        let d = (ff & FEAT_BLIT_DST) != 0;
        let status = if !at {
            "no attachment"
        } else if s && d {
            "blit"
        } else if s {
            "blit source only"
        } else if d {
            "blit destination only"
        } else {
            "no blit"
        };
        if i != 0 {
            out.push_str(", ");
        }
        let _ = write!(out, "{name} {status}");
    }
    out
}

/// Pure eligibility check for scaling `im`, matching `vka_resscale.inc` `rs_can_locked`.
///
/// Preserves:
/// - `#1596` / `#3364`: GL-imported `AHardwareBuffer` images (`im.gl_ahb`) stay at 1x because GL
///   keeps drawing into the backing buffer.
/// - `#703` / `#734`: colour formats without blit src+dst support stay at 1x (integer colour
///   formats blit nearest).
fn rs_can_with(
    im: &PnTexImg,
    q: u32,
    pot: bool,
    max_dim: u32,
    blit_ok: impl Fn(i32) -> bool,
    deny: &PnTexRsDeny,
) -> bool {
    if im.rs_no != 0 || im.inited == 0 {
        return false;
    }
    let d = &im.d;
    let compressed = im.f.bw > 1 || im.f.bh > 1;
    let bad_flags = NVN_TEXTURE_FLAGS_LINEAR
        | NVN_TEXTURE_FLAGS_LINEAR_RENDER_TARGET
        | NVN_TEXTURE_FLAGS_VIDEO_DECODE;
    let not_gpu_only = im.mode != ST_ZERO
        || im.from_mem != 0
        || im.track != 0
        || im.vtrack != 0
        || im.wt != 0
        || im.is_video != 0
        || !im.rs.is_null()
        || !im.vpool.is_null()
        || im.soft != 0
        || im.base != 0;
    let bad_shape = d.target != NVN_TEXTURE_TARGET_2D
        || im.layers != 1
        || im.levels != 1
        || im.samples != 1
        || im.depth != 1
        || compressed;
    let pot_square =
        !pot && d.width == d.height && (d.width == 0 || (d.width & (d.width - 1)) == 0);
    let too_large = pn_tex_rs_dim(d.width, q) > max_dim || pn_tex_rs_dim(d.height, q) > max_dim;
    let no_blit_color = im.f.kind <= 2 && !blit_ok(im.f.vk);
    let denied =
        unsafe { pn_tex_rs_denied(deny, d.width, d.height, im.f.vk as u32, d.flags as u32) };
    let upgraded_storage =
        (im.usage & VK_IMAGE_USAGE_STORAGE_BIT) != 0 && (d.flags & NVN_TEXTURE_FLAGS_IMAGE) == 0;
    !(not_gpu_only
        || im.gl_ahb != 0
        || bad_shape
        || (d.flags & bad_flags) != 0
        || pot_square
        || too_large
        || no_blit_color
        || denied
        || upgraded_storage)
}

fn rs_can_locked(im: &mut PnTexImg) -> bool {
    if im.rs_no != 0 || im.inited == 0 {
        return false;
    }
    let deny = RS_DENY.lock().unwrap_or_else(|e| e.into_inner());
    let q = unsafe { vka_rs_q };
    let ok = rs_can_with(im, q, pot_allowed(), rs_max_image_2d(), rs_blit_ok, &deny);
    if !ok {
        im.rs_no = 1;
    }
    ok
}

fn rs_event(im: &PnTexImg, up: bool, why: usize, ow: u32, oh: u32, content: &str) {
    let why_idx = why.min(RS_WHY_N - 1);
    // SAFETY: called under `g_tmu`.
    unsafe {
        let count = if up {
            let v = vka_rs_st.up;
            vka_rs_st.up = v.saturating_add(1);
            v
        } else {
            let v = vka_rs_st.down[why_idx];
            vka_rs_st.down[why_idx] = v.saturating_add(1);
            v
        };
        if count >= 16 {
            return;
        }
        let frame = rs_frame();
        if up {
            say!(
                "res scale: up: texture serial {} {}x{} NVN format {:#x} (VkFormat {}) flags {:#x}: image {}x{} -> {}x{}, {:.1} MiB, {} (frame {})",
                im.serial,
                im.d.width,
                im.d.height,
                im.d.format,
                im.f.vk,
                im.d.flags,
                ow,
                oh,
                im.w,
                im.h,
                im.bytes as f64 / 1_048_576.0,
                content,
                frame
            );
        } else {
            let ctx_key = vka_rs_st.ctx_key;
            let key = if ctx_key != 0 && why_idx == RS_WHY_FETCH_MIX {
                format!(", shader {ctx_key:016x}")
            } else {
                String::new()
            };
            say!(
                "res scale: down ({}): texture serial {} {}x{} NVN format {:#x} (VkFormat {}) flags {:#x}: {}{}; image {}x{} -> {}x{}, {}; its shape stays at 1x from now on (frame {})",
                RS_SHORT[why_idx],
                im.serial,
                im.d.width,
                im.d.height,
                im.d.format,
                im.f.vk,
                im.d.flags,
                RS_WHY[why_idx],
                key,
                ow,
                oh,
                im.w,
                im.h,
                content,
                frame
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn format_stats_line(
    q: u32,
    ni: i32,
    by: u64,
    nd: u32,
    s: &VkaRsStat,
    p: &VkaRsStat,
    sh: [u32; 3],
    frames: f64,
) -> String {
    let downs: u64 = s.down.iter().sum();
    let mut out = String::new();
    let _ = write!(
        out,
        "res scale: x{:.2}, {} images scaled {:.1} MiB ({:.1} MiB at 1x); passes per frame {:.1} scaled / {:.1} at 1x / {:.1} forced to 1x by a mix; scale-ups {} (refused: memory {}, busy {}); scale-downs {} [",
        q as f64 / 4.0,
        ni,
        by as f64 / 1_048_576.0,
        by as f64 * 16.0 / ((q * q) as f64) / 1_048_576.0,
        s.pass_s.wrapping_sub(p.pass_s) as f64 / frames,
        s.pass_1.wrapping_sub(p.pass_1) as f64 / frames,
        s.pass_forced.wrapping_sub(p.pass_forced) as f64 / frames,
        s.up,
        s.up_no_mem,
        s.busy,
        downs
    );
    for i in 0..RS_WHY_N {
        if i != 0 {
            out.push_str(", ");
        }
        let _ = write!(out, "{} {}", RS_SHORT[i], s.down[i]);
    }
    let _ = write!(
        out,
        "]; work left out {}; shapes kept at 1x {}; converting copies per frame {:.1}; draws and dispatches that fetch by pixel, per frame: all scaled {:.1} / none {:.1} / mixed {:.1}; shaders made {}: {} with the fetch helper, {} with a fetch or size query and no helper",
        s.skip,
        nd,
        s.conv.wrapping_sub(p.conv) as f64 / frames,
        s.fd_all.wrapping_sub(p.fd_all) as f64 / frames,
        s.fd_none.wrapping_sub(p.fd_none) as f64 / frames,
        s.fd_mixed.wrapping_sub(p.fd_mixed) as f64 / frames,
        sh[0],
        sh[1],
        sh[2]
    );
    out
}

#[unsafe(no_mangle)]
pub extern "C" fn vka_rs_init() {
    let depths = format_depth_formats(rs_format_features);
    say!(
        "res scale: depth and stencil formats of this device: {} (a scaled depth target keeps its content across a change of scale only with a blit)",
        depths
    );
    // SAFETY: `vka_hal_res_scale` returns null or a static/process-lifetime NUL-terminated string.
    unsafe {
        let e = vka_hal_res_scale();
        let q = pn_tex_rs_parse(e);
        if !e.is_null() && *e != 0 && q == PN_TEX_RS_ONE && strtod(e, core::ptr::null_mut()) != 1.0
        {
            let text = CStr::from_ptr(e).to_string_lossy();
            red!(
                "res scale: DM_RES_SCALE={} is not one of 0.5, 0.75, 1, 1.25, 1.5, 2: off",
                text
            );
        }
        if q == PN_TEX_RS_ONE {
            return;
        }
        vka_rs_q = q;
        let text = if e.is_null() {
            ""
        } else {
            CStr::from_ptr(e).to_str().unwrap_or("?")
        };
        say!(
            "res scale: x{:.2} (DM_RES_SCALE={}): render targets are made at {}/4 of the size the game asks for (a 1920x1080 target: {}x{}), from their first use as a target; restart only",
            q as f64 / 4.0,
            text,
            q,
            pn_tex_rs_dim(1920, q),
            pn_tex_rs_dim(1080, q)
        );
    }
}

/// # Safety
///
/// Caller holds the texture cache lock (`g_tmu`); `im` must be valid. No render pass may be open in `cb`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vka_rs_set_locked(
    im: *mut PnTexImg,
    cb: *mut c_void,
    up: c_int,
    why: c_int,
    self_holds: c_int,
) -> c_int {
    let Some(img) = (unsafe { im.as_mut() }) else {
        return 0;
    };
    let want_up = up != 0;
    if (img.rsc != 0) == want_up {
        return 1;
    }
    if cb.is_null() {
        return 0;
    }
    if want_up && !rs_can_locked(img) {
        return 0;
    }
    // SAFETY: called under `g_tmu`.
    unsafe {
        let now = if img.m.z != 0 { img.m.size } else { img.bytes };
        let q = vka_rs_q;
        let limit = pn_vkb_tex_cache.budget.limit;
        if want_up && limit != 0 && pn_tex_rs_bytes(now, q) > limit / 4 {
            let count = vka_rs_st.up_no_mem;
            vka_rs_st.up_no_mem = count.saturating_add(1);
            if count < 16 {
                say!(
                    "res scale: texture serial {} {}x{} format {:#x} stays at 1x: scaled it would take {:.0} MiB of the image cache's {} MiB",
                    img.serial,
                    img.d.width,
                    img.d.height,
                    img.d.format,
                    pn_tex_rs_bytes(now, q) as f64 / 1_048_576.0,
                    limit >> 20
                );
            }
            img.rs_no = 1;
            return 0;
        }
        let mut locked = false;
        if img.holds > self_holds {
            if libc::pthread_mutex_trylock(&raw mut vka_rs_mu) != 0 {
                vka_rs_st.busy = vka_rs_st.busy.saturating_add(1);
                return -1;
            }
            locked = true;
        }
        let mut t: PnNvnTexture = core::mem::zeroed();
        t.serial = img.serial;
        t.mem = img.mem.cast_mut();
        t.d = img.d;
        t.L = img.L;
        if want_up {
            t.d.flags &= !NVN_TEXTURE_FLAGS_IMAGE;
        } else if (img.usage & VK_IMAGE_USAGE_STORAGE_BIT) != 0 {
            t.d.flags |= NVN_TEXTURE_FLAGS_IMAGE;
        }
        rs_set_want_q(if want_up { q } else { 0 });
        let n = {
            let _guard = WantGuard;
            img_create(&t, &img.f, 0)
        };
        if n.is_null() {
            if locked {
                libc::pthread_mutex_unlock(&raw mut vka_rs_mu);
            }
            if NO_IMG_LOGGED.fetch_add(1, Relaxed) < 8 {
                red!(
                    "res scale: texture serial {} {}x{} format {:#x}: no image at {} could be made: it stays as it is",
                    img.serial,
                    img.d.width,
                    img.d.height,
                    img.d.format,
                    if want_up { "the scaled size" } else { "1x" }
                );
            }
            if want_up {
                img.rs_no = 1;
            }
            return 0;
        }
        vka_img_barrier(
            cb,
            (*n).img.addr() as u64,
            (*n).aspect,
            VK_IMAGE_LAYOUT_UNDEFINED,
            VK_IMAGE_LAYOUT_GENERAL,
        );
        let content_ptr = pn_vkb_tex_image_rescale(im, n, cb);
        rs_barrier(cb);
        let (ow, oh) = (img.w, img.h);
        if img.m.z != 0 {
            vka_imem_zowned();
        }
        pn_vkb_tex_image_take(im, n);
        let _ = pn_vkb_reg_again(im);
        if locked {
            libc::pthread_mutex_unlock(&raw mut vka_rs_mu);
        }
        if !want_up {
            let mut deny = RS_DENY.lock().unwrap_or_else(|e| e.into_inner());
            let r = pn_tex_rs_deny(
                &mut *deny,
                img.d.width,
                img.d.height,
                img.f.vk as u32,
                img.d.flags as u32,
                why as u8,
            );
            drop(deny);
            img.rs_no = 1;
            if r < 0 && vka_rs_st.deny_full == 0 {
                red!(
                    "res scale: the table of shapes kept at 1x is full ({}): further shapes may change scale again and again",
                    PN_TEX_RS_DENY_MAX
                );
            }
            if r < 0 {
                vka_rs_st.deny_full = vka_rs_st.deny_full.saturating_add(1);
            }
        }
        let content = if content_ptr.is_null() {
            ""
        } else {
            CStr::from_ptr(content_ptr).to_str().unwrap_or("")
        };
        rs_event(img, want_up, why.max(0) as usize, ow, oh, content);
    }
    1
}

#[unsafe(no_mangle)]
pub extern "C" fn vka_tex_rs_pair_denied(color: PnTexRsShape, depth: PnTexRsShape) -> c_int {
    rs_lock(true);
    let deny = RS_DENY.lock().unwrap_or_else(|e| e.into_inner());
    let denied = pn_tex_rs_pair_denied(&deny, color, depth)
        && rs_blit_ok(color.fmt as i32)
        && rs_blit_ok(depth.fmt as i32);
    drop(deny);
    rs_lock(false);
    c_int::from(denied)
}

/// # Safety
///
/// `im` must be null or a valid image pointer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vka_tex_rs_can(im: *mut PnTexImg) -> c_int {
    let Some(img) = (unsafe { im.as_mut() }) else {
        return 0;
    };
    if img.rs_no != 0 {
        return 0;
    }
    rs_lock(true);
    let r = rs_can_locked(img);
    rs_lock(false);
    c_int::from(r)
}

/// # Safety
///
/// `im` must be null or a valid image pointer; no render pass may be open in `cb`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vka_tex_rs_up(im: *mut PnTexImg, cb: *mut c_void) -> c_int {
    let Some(img) = (unsafe { im.as_mut() }) else {
        return 0;
    };
    if !rs_on() {
        return 0;
    }
    if img.rsc != 0 {
        return 1;
    }
    rs_lock(true);
    let r = unsafe { vka_rs_set_locked(im, cb, 1, 0, 0) };
    unsafe { follow_unlock(im, cb, c_int::from(r > 0)) };
    r
}

/// # Safety
///
/// `im` must be null or a valid image pointer; no render pass may be open in `cb`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vka_tex_rs_down(im: *mut PnTexImg, cb: *mut c_void, why: c_int) -> c_int {
    let Some(img) = (unsafe { im.as_mut() }) else {
        return 1;
    };
    if img.rsc == 0 {
        return 1;
    }
    rs_lock(true);
    let r = unsafe { vka_rs_set_locked(im, cb, 0, why, 0) };
    unsafe { follow_unlock(im, cb, c_int::from(r > 0)) };
    c_int::from(r > 0)
}

/// # Safety
///
/// `b` must be null or writable for `n` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vka_rs_stats(b: *mut c_char, n: usize, frames: f64) {
    if !b.is_null() && n != 0 {
        unsafe { *b = 0 };
    }
    if !rs_on() || frames <= 0.0 {
        return;
    }
    // SAFETY: reads cache live list under `g_tmu`.
    let (ni, by, nd, q, s) = unsafe {
        rs_lock(true);
        let live_n = pn_vkb_tex_cache.live.n;
        let live_v = pn_vkb_tex_cache.live.v;
        let mut ni = 0i32;
        let mut by = 0u64;
        if !live_v.is_null() {
            for i in 0..live_n {
                let im = *live_v.add(i as usize);
                if !im.is_null() && (*im).rsc != 0 {
                    ni += 1;
                    by = by.saturating_add((*im).bytes);
                }
            }
        }
        let nd = RS_DENY.lock().unwrap_or_else(|e| e.into_inner()).n;
        rs_lock(false);
        (ni, by, nd, vka_rs_q, vka_rs_st)
    };
    let mut prev = PREV_STAT.lock().unwrap_or_else(|e| e.into_inner());
    let sh = [
        vka_rs_sh[0].load(Relaxed),
        vka_rs_sh[1].load(Relaxed),
        vka_rs_sh[2].load(Relaxed),
    ];
    let line = format_stats_line(q, ni, by, nd, &s, &prev, sh, frames);
    *prev = s;
    if !b.is_null() {
        unsafe { put(b, n, &line) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn eligible_img() -> PnTexImg {
        // SAFETY: all-zero `PnTexImg` is a valid default state matching C zero-initialization.
        let mut im: PnTexImg = unsafe { core::mem::zeroed() };
        im.inited = 1;
        im.mode = ST_ZERO;
        im.d.target = NVN_TEXTURE_TARGET_2D;
        im.d.width = 1280;
        im.d.height = 720;
        im.layers = 1;
        im.levels = 1;
        im.samples = 1;
        im.depth = 1;
        im.f.bw = 1;
        im.f.bh = 1;
        im.f.kind = 1;
        im.f.vk = 37;
        im
    }

    #[test]
    fn stat_size_and_labels() {
        assert_eq!(core::mem::size_of::<VkaRsStat>(), 176);
        assert_eq!(RS_WHY_N, 9);
        assert_eq!(RS_SHORT[0], "pass mix");
        assert_eq!(RS_SHORT[RS_WHY_FETCH_MIX], "fetch mix");
        assert_eq!(RS_SHORT[8], "upload");
    }

    #[test]
    fn can_scale_rules_cover_all_guards() {
        let mut deny = PnTexRsDeny {
            n: 0,
            e: [PnTexRsShape::default(); PN_TEX_RS_DENY_MAX],
        };
        let base = eligible_img();
        assert!(rs_can_with(&base, 6, false, 16384, |_| true, &deny));

        // #1596 / #3364: GL AHardwareBuffer textures stay at 1x.
        let mut gl = eligible_img();
        gl.gl_ahb = 1;
        assert!(!rs_can_with(&gl, 6, false, 16384, |_| true, &deny));

        // #703 / #734: colour format without blit src+dst support stays at 1x.
        assert!(!rs_can_with(&base, 6, false, 16384, |_| false, &deny));
        let mut depth = eligible_img();
        depth.f.kind = 3;
        assert!(rs_can_with(&depth, 6, false, 16384, |_| false, &deny));

        // Non-GPU-only, compressed, linear/video flags, multi-level/layer/sample.
        let mut tracked = eligible_img();
        tracked.track = 1;
        assert!(!rs_can_with(&tracked, 6, false, 16384, |_| true, &deny));
        let mut comp = eligible_img();
        comp.f.bw = 4;
        assert!(!rs_can_with(&comp, 6, false, 16384, |_| true, &deny));
        let mut lin = eligible_img();
        lin.d.flags = NVN_TEXTURE_FLAGS_LINEAR;
        assert!(!rs_can_with(&lin, 6, false, 16384, |_| true, &deny));
        let mut mips = eligible_img();
        mips.levels = 2;
        assert!(!rs_can_with(&mips, 6, false, 16384, |_| true, &deny));

        // POT square requires pot=true; maxImageDimension2D cap enforced.
        let mut pot_sq = eligible_img();
        pot_sq.d.width = 1024;
        pot_sq.d.height = 1024;
        assert!(!rs_can_with(&pot_sq, 6, false, 16384, |_| true, &deny));
        assert!(rs_can_with(&pot_sq, 6, true, 16384, |_| true, &deny));
        assert!(!rs_can_with(&base, 8, false, 2000, |_| true, &deny));

        // Upgraded storage without NVN_TEXTURE_FLAGS_IMAGE stays at 1x.
        let mut storage = eligible_img();
        storage.usage = VK_IMAGE_USAGE_STORAGE_BIT;
        assert!(!rs_can_with(&storage, 6, false, 16384, |_| true, &deny));
        storage.d.flags = NVN_TEXTURE_FLAGS_IMAGE;
        assert!(rs_can_with(&storage, 6, false, 16384, |_| true, &deny));

        // Denied shape blocks scaling.
        assert_eq!(unsafe { pn_tex_rs_deny(&mut deny, 1280, 720, 37, 0, 1) }, 1);
        assert!(!rs_can_with(&base, 6, false, 16384, |_| true, &deny));
    }

    #[test]
    fn depth_formats_and_stats_line_format() {
        let depths = format_depth_formats(|f| match f {
            124 => VK_FORMAT_FEATURE_DEPTH_STENCIL_ATTACHMENT_BIT | FEAT_BLIT_SRC | FEAT_BLIT_DST,
            125 => VK_FORMAT_FEATURE_DEPTH_STENCIL_ATTACHMENT_BIT | FEAT_BLIT_SRC,
            126 => VK_FORMAT_FEATURE_DEPTH_STENCIL_ATTACHMENT_BIT | FEAT_BLIT_DST,
            127 => VK_FORMAT_FEATURE_DEPTH_STENCIL_ATTACHMENT_BIT,
            _ => 0,
        });
        assert_eq!(
            depths,
            "D16 blit, X8D24 blit source only, D32F blit destination only, S8 no blit, D24S8 no attachment, D32FS8 no attachment"
        );

        let mut s = VkaRsStat::default();
        s.up = 3;
        s.pass_s = 20;
        s.pass_1 = 10;
        s.down[1] = 2;
        let p = VkaRsStat::default();
        let line = format_stats_line(6, 2, 9 << 20, 1, &s, &p, [10, 4, 1], 10.0);
        assert!(line.starts_with("res scale: x1.50, 2 images scaled 9.0 MiB (4.0 MiB at 1x);"));
        assert!(line.contains("scale-downs 2 [pass mix 0, B2T 2, T2B 0"));
        assert!(line.contains(
            "shaders made 10: 4 with the fetch helper, 1 with a fetch or size query and no helper"
        ));
    }
}
