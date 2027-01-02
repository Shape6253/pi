// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 davdxpx
//! The guest owns Vulkan handles. The present thread holds the window mutex
//! while invalidating a generation and draining calls already in the driver.

use core::ffi::{c_char, c_void};
use std::sync::Mutex;

const VK_SUCCESS: i32 = 0;
const VK_INCOMPLETE: i32 = 5;
const VK_ERROR_SURFACE_LOST_KHR: i32 = -1_000_000_000;
const VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT: u32 = 1;
const GUEST_FT_WIN: usize = 4096;
const GUEST_FT_BINS: usize = 1000;
const GUEST_FT_REPORT_NS: u64 = 30_000_000_000;
const GUEST_WAIT_SLICE_NS: u64 = 16_000_000;
const VK_COMPOSITE_ALPHA_OPAQUE_BIT_KHR: u32 = 1;
const VK_COMPOSITE_ALPHA_INHERIT_BIT_KHR: u32 = 8;

/// Computes the next bounded wait slice (at most 16 ms) remaining before `start + timeout`.
#[unsafe(no_mangle)]
pub extern "C" fn pn_vkb_guest_wait_slice(start: u64, timeout: u64, now: u64) -> u64 {
    let spent = now.saturating_sub(start);
    if spent >= timeout {
        return 0;
    }
    (timeout - spent).min(GUEST_WAIT_SLICE_NS)
}

/// Adjusts swapchain transform, composite alpha, and minimum image count against Android surface caps.
///
/// # Safety
///
/// `pre_transform`, `comp_alpha`, `min_image_count`, and `least` must be valid for reads and writes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pn_vkb_guest_swapchain_caps_adjust(
    cur_transform: u32,
    sup_transforms: u32,
    sup_alpha: u32,
    min_count: u32,
    asked: u32,
    pre_transform: *mut u32,
    comp_alpha: *mut u32,
    min_image_count: *mut u32,
    least: *mut u32,
) {
    if pre_transform.is_null()
        || comp_alpha.is_null()
        || min_image_count.is_null()
        || least.is_null()
    {
        return;
    }
    // SAFETY: per contract.
    unsafe {
        if (sup_transforms & *pre_transform) == 0 {
            *pre_transform = cur_transform;
        }
        if (sup_alpha & *comp_alpha) == 0 {
            *comp_alpha = if (sup_alpha & VK_COMPOSITE_ALPHA_OPAQUE_BIT_KHR) != 0 {
                VK_COMPOSITE_ALPHA_OPAQUE_BIT_KHR
            } else {
                VK_COMPOSITE_ALPHA_INHERIT_BIT_KHR
            };
        }
        if min_count > asked {
            *least = min_count;
            if *min_image_count < min_count {
                *min_image_count = min_count;
            }
        }
    }
}

/// Computes a reduced `minImageCount` when Android returned more swapchain images than the guest asked for.
/// Returns `0` when retrying should stop (`got_n <= asked` or `cur_min <= least`).
#[unsafe(no_mangle)]
pub extern "C" fn pn_vkb_guest_swapchain_retry_min(
    cur_min: u32,
    got_n: u32,
    asked: u32,
    least: u32,
) -> u32 {
    if got_n <= asked || cur_min <= least {
        return 0;
    }
    let extra = got_n - asked;
    if cur_min > extra { cur_min - extra } else { 1 }
}

/// Formats the `guest vkCreateInstance` API version diagnostic line into `out` (NUL-terminated).
///
/// # Safety
///
/// `out` must be null or writable for `cap` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pn_vkb_guest_instance_log(
    result: i32,
    guest_api: u32,
    inst_api: u32,
    out: *mut c_char,
    cap: usize,
) {
    if out.is_null() || cap == 0 {
        return;
    }
    let line = format!(
        "guest vkCreateInstance: {result} (guest api {}.{}, instance api {}.{})",
        (guest_api >> 22) & 0x7f,
        (guest_api >> 12) & 0x3ff,
        (inst_api >> 22) & 0x7f,
        (inst_api >> 12) & 0x3ff,
    );
    let bytes = line.as_bytes();
    let keep = bytes.len().min(cap - 1);
    // SAFETY: per contract.
    unsafe {
        core::ptr::copy_nonoverlapping(bytes.as_ptr().cast::<c_char>(), out, keep);
        out.add(keep).write(0);
    }
}

/// C-ABI layout matching `VkMemoryType`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct PnVkbMemType {
    pub property_flags: u32,
    pub heap_index: u32,
}

const _: () = assert!(size_of::<PnVkbMemType>() == 8);

/// Selects a memory type matching `type_bits`, preferring `VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT`.
/// Returns `u32::MAX` when no bit in `type_bits` is set.
///
/// # Safety
///
/// `types` must be null (when `count == 0`) or readable for `count` items.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pn_vkb_guest_pick_mem_type(
    type_bits: u32,
    types: *const PnVkbMemType,
    count: u32,
) -> u32 {
    if !types.is_null() {
        let n = count.min(32);
        // SAFETY: per contract.
        unsafe {
            for t in 0..n {
                if ((type_bits >> t) & 1) != 0
                    && ((*types.add(t as usize)).property_flags
                        & VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT)
                        != 0
                {
                    return t;
                }
            }
        }
    }
    for t in 0..32u32 {
        if ((type_bits >> t) & 1) != 0 {
            return t;
        }
    }
    u32::MAX
}

/// Implements the `vkGetSwapchainImagesKHR` count query and image handle copy.
/// Each image handle is 8 bytes (`sizeof(VkImage)` on 64-bit Vulkan).
///
/// # Safety
///
/// `count` must be writable; `src` must be readable for `have` 8-byte handles;
/// `dst` must be null or writable for `*count` 8-byte handles.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pn_vkb_guest_copy_images(
    dst: *mut c_void,
    src: *const c_void,
    have: u32,
    count: *mut u32,
) -> i32 {
    if count.is_null() {
        return VK_ERROR_SURFACE_LOST_KHR;
    }
    // SAFETY: per contract.
    unsafe {
        if dst.is_null() {
            *count = have;
            return VK_SUCCESS;
        }
        let k = (*count).min(have);
        if k > 0 && !src.is_null() {
            core::ptr::copy_nonoverlapping(src.cast::<u64>(), dst.cast::<u64>(), k as usize);
        }
        *count = k;
        if k < have { VK_INCOMPLETE } else { VK_SUCCESS }
    }
}

struct GuestFrameTimes {
    last: u64,
    win_t0: u64,
    win: Vec<f32>,
    hist: [u32; GUEST_FT_BINS + 1],
    total: u64,
    run_max: f32,
}

impl GuestFrameTimes {
    const fn new() -> Self {
        Self {
            last: 0,
            win_t0: 0,
            win: Vec::new(),
            hist: [0; GUEST_FT_BINS + 1],
            total: 0,
            run_max: 0.0,
        }
    }

    fn record(&mut self, t: u64) -> Option<String> {
        if self.last != 0 && t > self.last {
            let ms = ((t - self.last) as f64 / 1e6) as f32;
            if self.win.len() < GUEST_FT_WIN {
                self.win.push(ms);
            }
            let b = (ms * 4.0) as usize;
            self.hist[b.min(GUEST_FT_BINS)] += 1;
            self.total += 1;
            if ms > self.run_max {
                self.run_max = ms;
            }
        }
        self.last = t;
        if self.win_t0 == 0 {
            self.win_t0 = t;
        }
        if t.saturating_sub(self.win_t0) < GUEST_FT_REPORT_NS || self.win.is_empty() {
            return None;
        }
        self.win.sort_by(f32::total_cmp);
        let nwin = self.win.len();
        let at50 = self.total / 2;
        let at95 = self.total * 95 / 100;
        let (mut c, mut r50, mut r95, mut got50) = (0u64, 0.0f32, 0.0f32, false);
        for (b, &cnt) in self.hist.iter().enumerate() {
            c += u64::from(cnt);
            if !got50 && c > at50 {
                r50 = (b as f32 + 0.5) / 4.0;
                got50 = true;
            }
            if c > at95 {
                r95 = (b as f32 + 0.5) / 4.0;
                break;
            }
        }
        let line = format!(
            "guest frame times: last {:.0} s p50 {:.2} / p95 {:.2} / max {:.2} ms ({} frames); run p50 {:.2} / p95 {:.2} / max {:.2} ms ({} frames)",
            (t - self.win_t0) as f64 / 1e9,
            self.win[nwin / 2],
            self.win[nwin * 95 / 100],
            self.win[nwin - 1],
            nwin,
            r50,
            r95,
            self.run_max,
            self.total
        );
        self.win_t0 = t;
        self.win.clear();
        Some(line)
    }
}

static GUEST_FT: Mutex<GuestFrameTimes> = Mutex::new(GuestFrameTimes::new());

/// Records a guest present timestamp (ns). When a 30-second window completes, formats the
/// summary line into `out` (NUL-terminated) and returns `true`.
///
/// # Safety
///
/// `out` must be null or writable for `cap` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pn_vkb_guest_frame_time(t: u64, out: *mut c_char, cap: usize) -> bool {
    let Some(line) = GUEST_FT.lock().unwrap_or_else(|e| e.into_inner()).record(t) else {
        return false;
    };
    if !out.is_null() && cap > 0 {
        let bytes = line.as_bytes();
        let keep = bytes.len().min(cap - 1);
        // SAFETY: per contract.
        unsafe {
            core::ptr::copy_nonoverlapping(bytes.as_ptr().cast::<c_char>(), out, keep);
            out.add(keep).write(0);
        }
    }
    true
}

#[repr(C)]
#[derive(Default)]
pub struct PnVkbGuestWindow {
    pub epoch: u64,
    pub users: u32,
    pub available: bool,
}

/// Reject new calls before waiting for the old window's users.
#[unsafe(no_mangle)]
pub extern "C" fn pn_vkb_guest_window_invalidate(window: &mut PnVkbGuestWindow) {
    window.available = false;
    window.epoch = window.epoch.wrapping_add(1);
}

/// A successful entry is paired with a leave under the same window mutex.
#[unsafe(no_mangle)]
pub extern "C" fn pn_vkb_guest_window_enter(window: &mut PnVkbGuestWindow, epoch: u64) -> bool {
    if !window.available || epoch == 0 || epoch != window.epoch {
        return false;
    }
    window.users = window.users.wrapping_add(1);
    true
}

#[test]
fn replaced_window_rejects_old_surfaces_and_swapchains() {
    let mut w = PnVkbGuestWindow::default();
    pn_vkb_guest_window_invalidate(&mut w);
    w.available = true;
    let old = w.epoch;
    assert!(!pn_vkb_guest_window_enter(&mut w, 0));
    assert!(pn_vkb_guest_window_enter(&mut w, old));
    pn_vkb_guest_window_invalidate(&mut w);
    assert!(!pn_vkb_guest_window_enter(&mut w, old));
    assert_eq!(w.users, 1);
    w.users -= 1;
    let draining = w.epoch;
    assert!(!pn_vkb_guest_window_enter(&mut w, draining));
    pn_vkb_guest_window_invalidate(&mut w);
    w.available = true;
    assert!(!pn_vkb_guest_window_enter(&mut w, old));
    let current = w.epoch;
    assert!(pn_vkb_guest_window_enter(&mut w, current));
    assert_eq!(w.users, 1);
}

#[test]
fn pick_mem_type_prefers_device_local_then_any_bit() {
    let types = [
        PnVkbMemType {
            property_flags: 0,
            heap_index: 0,
        },
        PnVkbMemType {
            property_flags: VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT,
            heap_index: 0,
        },
        PnVkbMemType {
            property_flags: 0,
            heap_index: 1,
        },
    ];
    unsafe {
        assert_eq!(pn_vkb_guest_pick_mem_type(0b111, types.as_ptr(), 3), 1);
        assert_eq!(pn_vkb_guest_pick_mem_type(0b101, types.as_ptr(), 3), 0);
        assert_eq!(pn_vkb_guest_pick_mem_type(0b1000, types.as_ptr(), 3), 3);
        assert_eq!(pn_vkb_guest_pick_mem_type(0, types.as_ptr(), 3), u32::MAX);
    }
}

#[test]
fn copy_images_queries_copies_and_truncates() {
    let src = [10u64, 20, 30];
    let mut dst = [0u64; 3];
    let mut count = 0u32;
    unsafe {
        assert_eq!(
            pn_vkb_guest_copy_images(core::ptr::null_mut(), src.as_ptr().cast(), 3, &mut count),
            VK_SUCCESS
        );
        assert_eq!(count, 3);

        count = 2;
        assert_eq!(
            pn_vkb_guest_copy_images(dst.as_mut_ptr().cast(), src.as_ptr().cast(), 3, &mut count),
            VK_INCOMPLETE
        );
        assert_eq!(count, 2);
        assert_eq!(dst, [10, 20, 0]);

        count = 3;
        assert_eq!(
            pn_vkb_guest_copy_images(dst.as_mut_ptr().cast(), src.as_ptr().cast(), 3, &mut count),
            VK_SUCCESS
        );
        assert_eq!(dst, [10, 20, 30]);
    }
}

#[test]
fn frame_time_window_histogram_and_summary() {
    let mut st = GuestFrameTimes::new();
    let base = 1_000_000_000u64;
    assert!(st.record(base).is_none());
    // 19 frames of 16 ms + 1 frame of 300 ms (clamped into last bin 1000, >30s window).
    for i in 1..=19 {
        assert!(st.record(base + i * 16_000_000).is_none());
    }
    let last = base + 19 * 16_000_000 + 30_000_000_000;
    let line = st.record(last).expect("30s window emits summary");
    assert!(
        line.contains("last 30 s p50 16.00 / p95 30000.00 / max 30000.00 ms (20 frames);"),
        "unexpected line: {line}"
    );
    assert!(
        line.contains("run p50 16.12 / p95 250.12 / max 30000.00 ms (20 frames)"),
        "unexpected line: {line}"
    );
    assert!(st.win.is_empty());
}

#[test]
fn wait_slice_bounds_and_saturates() {
    assert_eq!(pn_vkb_guest_wait_slice(100, 0, 100), 0);
    assert_eq!(pn_vkb_guest_wait_slice(100, 50, 150), 0);
    assert_eq!(pn_vkb_guest_wait_slice(100, 50, 120), 30);
    assert_eq!(pn_vkb_guest_wait_slice(100, u64::MAX, 100), 16_000_000);
    // Clock moving backwards saturates spent to 0 safely.
    assert_eq!(pn_vkb_guest_wait_slice(200, 50, 100), 50);
}

#[test]
fn swapchain_caps_adjust_and_retry_min() {
    let (mut pre, mut alpha, mut min_img, mut least) = (0x4, 0x2, 2, 1);
    unsafe {
        pn_vkb_guest_swapchain_caps_adjust(
            0x1,
            0x3,
            VK_COMPOSITE_ALPHA_INHERIT_BIT_KHR,
            4,
            3,
            &mut pre,
            &mut alpha,
            &mut min_img,
            &mut least,
        );
    }
    assert_eq!(
        (pre, alpha, min_img, least),
        (0x1, VK_COMPOSITE_ALPHA_INHERIT_BIT_KHR, 4, 4)
    );

    let (mut pre2, mut alpha2, mut min_img2, mut least2) = (0x2, 0x4, 3, 1);
    unsafe {
        pn_vkb_guest_swapchain_caps_adjust(
            0x1,
            0x3,
            VK_COMPOSITE_ALPHA_OPAQUE_BIT_KHR,
            2,
            3,
            &mut pre2,
            &mut alpha2,
            &mut min_img2,
            &mut least2,
        );
    }
    assert_eq!(
        (pre2, alpha2, min_img2, least2),
        (0x2, VK_COMPOSITE_ALPHA_OPAQUE_BIT_KHR, 3, 1)
    );

    assert_eq!(pn_vkb_guest_swapchain_retry_min(3, 3, 3, 1), 0);
    assert_eq!(pn_vkb_guest_swapchain_retry_min(1, 4, 3, 1), 0);
    assert_eq!(pn_vkb_guest_swapchain_retry_min(3, 4, 3, 1), 2);
    assert_eq!(pn_vkb_guest_swapchain_retry_min(2, 6, 3, 1), 1);
}

#[test]
fn instance_log_formats_api_versions() {
    let mut buf = [0i8; 128];
    let api_10 = 1u32 << 22;
    let api_11 = (1u32 << 22) | (1u32 << 12);
    unsafe {
        pn_vkb_guest_instance_log(0, api_10, api_11, buf.as_mut_ptr(), buf.len());
        assert_eq!(
            core::ffi::CStr::from_ptr(buf.as_ptr()),
            c"guest vkCreateInstance: 0 (guest api 1.0, instance api 1.1)"
        );
    }
}
