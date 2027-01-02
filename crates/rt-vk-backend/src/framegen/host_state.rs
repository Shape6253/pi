// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 davdxpx
//! Host-side state and pacing helpers migrated from `engine/gfx/vk_android/vka_framegen.c`.

use super::pn_vkb_fg_auto_flow;
use core::ffi::{CStr, c_char, c_int};
use std::sync::Mutex;

const FORMAT_R8_UNORM: i32 = 9;
const FORMAT_R16G16B16A16_SFLOAT: i32 = 97;
const LONGER_PERIOD_HOLD_S: f64 = 2.0;
const PERIOD_EPS_S: f64 = 1e-4;

const FORMAT_R8G8B8A8_UNORM: i32 = 37;
const VK_IMAGE_ASPECT_COLOR_BIT: u32 = 1;
const VK_IMAGE_USAGE_TRANSFER_SRC_BIT: u32 = 1;
const VK_FORMAT_FEATURE_BLIT_SRC_BIT: u32 = 0x400;
const VK_FORMAT_FEATURE_TRANSFER_SRC_BIT: u32 = 0x4000;
const VKA_FG_ASK_AUTO: c_int = 0;
const VKA_FG_ASK_UNKNOWN: c_int = 3;
const VKA_FG_LSFG: c_int = 0;

static REASON: Mutex<String> = Mutex::new(String::new());

fn write_cstr(out: *mut c_char, n: usize, text: &str) {
    if out.is_null() || n == 0 {
        return;
    }
    let bytes = text.as_bytes();
    let keep = bytes.len().min(n - 1);
    // SAFETY: caller guarantees `out` is writable for `n` bytes.
    unsafe {
        core::ptr::copy_nonoverlapping(bytes.as_ptr().cast::<c_char>(), out, keep);
        out.add(keep).write(0);
    }
}

/// Replaces the current frame generation status reason string (default `"off"` before first set).
///
/// # Safety
///
/// `text` must be null or a valid NUL-terminated C string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pn_vkb_fg_reason_set(text: *const c_char) {
    let next = if text.is_null() {
        String::new()
    } else {
        // SAFETY: per contract.
        unsafe { CStr::from_ptr(text) }
            .to_string_lossy()
            .into_owned()
    };
    *REASON.lock().unwrap_or_else(|e| e.into_inner()) = next;
}

/// Copies the current frame generation status reason string into `out` (NUL-terminated).
///
/// # Safety
///
/// `out` must be null or writable for `n` bytes when `n > 0`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pn_vkb_fg_reason_get(out: *mut c_char, n: c_int) {
    if out.is_null() || n <= 0 {
        return;
    }
    let guard = REASON.lock().unwrap_or_else(|e| e.into_inner());
    let text = if guard.is_empty() {
        "off"
    } else {
        guard.as_str()
    };
    write_cstr(out, n as usize, text);
}

/// Clamps a game frame period against the host FPS limit (`fps_limit > 0`).
#[unsafe(no_mangle)]
pub extern "C" fn pn_vkb_fg_clamp_period(period: f64, fps_limit: c_int) -> f64 {
    if fps_limit > 0 {
        let floor = 1.0 / f64::from(fps_limit);
        if period < floor {
            return floor;
        }
    }
    period
}

/// Computes the desired output frame period from the game's frame period, multiplier, and target rate.
#[unsafe(no_mangle)]
pub extern "C" fn pn_vkb_fg_want_period(period: f64, mult: c_int, target: c_int) -> f64 {
    if target > 0 {
        1.0 / f64::from(target)
    } else {
        period / f64::from(mult.clamp(2, 4))
    }
}

/// Applies the 2-second hysteresis for switching to a longer output frame period.
/// Shorter periods apply immediately; longer ones hold until sustained for 2.0 s.
///
/// # Safety
///
/// `out_period` and `out_longer_since` must be valid for reads and writes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pn_vkb_fg_out_period_step(
    out_period: *mut f64,
    out_longer_since: *mut f64,
    want: f64,
    now_s: f64,
) -> f64 {
    if out_period.is_null() || out_longer_since.is_null() {
        return want;
    }
    // SAFETY: per contract.
    unsafe {
        let cur = *out_period;
        let since = *out_longer_since;
        if cur <= 0.0 || want < cur - PERIOD_EPS_S {
            *out_period = want;
            *out_longer_since = 0.0;
        } else if want > cur + PERIOD_EPS_S {
            if since == 0.0 {
                *out_longer_since = now_s;
            } else if now_s - since >= LONGER_PERIOD_HOLD_S {
                *out_period = want;
                *out_longer_since = 0.0;
            }
        } else {
            *out_longer_since = 0.0;
        }
        *out_period
    }
}

/// Resolves the effective optical flow percentage clamped to `25..=100`.
#[unsafe(no_mangle)]
pub extern "C" fn pn_vkb_fg_eff_flow(
    raw_flow: c_int,
    hal_flow: c_int,
    is_lsfg4: bool,
    smoothed_interval: f64,
) -> c_int {
    let flow = if raw_flow > 0 {
        raw_flow
    } else if is_lsfg4 {
        pn_vkb_fg_auto_flow(smoothed_interval) as c_int
    } else {
        hal_flow
    };
    flow.clamp(25, 100)
}

/// Bytes per pixel for a frame generation debug dump image format.
#[unsafe(no_mangle)]
pub extern "C" fn pn_vkb_fg_dump_bpp(fmt: i32) -> u32 {
    match fmt {
        FORMAT_R8_UNORM => 1,
        FORMAT_R16G16B16A16_SFLOAT => 8,
        _ => 4,
    }
}

/// Computes the next 256-byte aligned offset for a frame generation debug dump image.
/// Returns `false` on arithmetic overflow.
///
/// # Safety
///
/// `out_end` must be valid for writes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pn_vkb_fg_dump_align_offset(
    off: u64,
    width: u32,
    height: u32,
    fmt: i32,
    out_end: *mut u64,
) -> bool {
    let bpp = u64::from(pn_vkb_fg_dump_bpp(fmt));
    let Some(bytes) = u64::from(width)
        .checked_mul(u64::from(height))
        .and_then(|px| px.checked_mul(bpp))
        .and_then(|n| n.checked_add(255))
        .map(|n| n & !255)
        .and_then(|aligned| off.checked_add(aligned))
    else {
        return false;
    };
    if !out_end.is_null() {
        // SAFETY: per contract.
        unsafe { *out_end = bytes };
    }
    true
}

/// Formats the frame generation status reason for state `1` (generating) or `2` (waiting/capped).
///
/// # Safety
///
/// `out` must be null or writable for `n` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pn_vkb_fg_format_status(
    state: c_int,
    capped: bool,
    refresh_ns: u64,
    out: *mut c_char,
    n: usize,
) {
    let text = if state == 1 {
        "generating".to_string()
    } else if capped {
        let hz = if refresh_ns != 0 {
            1e9 / refresh_ns as f64
        } else {
            0.0
        };
        format!("on, the display runs at {hz:.0} Hz: no refresh left for a generated frame")
    } else {
        "on, waiting for a steady frame rate".to_string()
    };
    write_cstr(out, n, &text);
}

/// Validates whether a window texture image can be blitted into the frame generation input chain.
#[unsafe(no_mangle)]
pub extern "C" fn pn_vkb_fg_image_usable(
    inited: c_int,
    aspect: u32,
    kind: c_int,
    samples: u32,
    optimal_features: u32,
    cw: c_int,
    ch: c_int,
) -> bool {
    inited != 0
        && aspect == VK_IMAGE_ASPECT_COLOR_BIT
        && kind == 0
        && samples == 1
        && (optimal_features & VK_FORMAT_FEATURE_BLIT_SRC_BIT) != 0
        && cw > 0
        && ch > 0
}

/// Validates whether an aliased window texture format view can be copied into the RGBA8 input.
#[unsafe(no_mangle)]
pub extern "C" fn pn_vkb_fg_own_fmt_usable(
    view_vk: i32,
    optimal_features: u32,
    usage: u32,
) -> bool {
    view_vk == FORMAT_R8G8B8A8_UNORM
        && (optimal_features & VK_FORMAT_FEATURE_TRANSFER_SRC_BIT) != 0
        && (usage & VK_IMAGE_USAGE_TRANSFER_SRC_BIT) != 0
}

/// Increments the consecutive refused-submit counter; returns `true` and resets on the 3rd refusal.
///
/// # Safety
///
/// `refused` must be valid for reads and writes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pn_vkb_fg_submit_failed(refused: *mut c_int) -> bool {
    if refused.is_null() {
        return false;
    }
    // SAFETY: per contract.
    unsafe {
        *refused = (*refused).saturating_add(1);
        if *refused >= 3 {
            *refused = 0;
            return true;
        }
    }
    false
}

/// Updates the live `DM_LSFG_DUMP` countdown and returns `true` if the current generated frame should be dumped.
///
/// # Safety
///
/// `last` and `left` must be valid for reads and writes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pn_vkb_fg_dump_take(
    last: *mut c_int,
    left: *mut c_int,
    d: c_int,
    ng: usize,
) -> bool {
    if last.is_null() || left.is_null() {
        return false;
    }
    // SAFETY: per contract.
    unsafe {
        if d != *last {
            *last = d;
            *left = d.max(0);
        }
        if *left > 0 && ng != 0 {
            *left -= 1;
            return true;
        }
    }
    false
}

/// Formats the backend-selection log message when a frame generation backend loads.
///
/// # Safety
///
/// String pointers must be null or NUL-terminated; `out` must be writable for `cap` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pn_vkb_fg_load_log(
    ask: c_int,
    order_idx: c_int,
    chosen_id: c_int,
    ask_name: *const c_char,
    name: *const c_char,
    first_name: *const c_char,
    first_why: *const c_char,
    out: *mut c_char,
    cap: usize,
) {
    let s = |p: *const c_char| -> String {
        if p.is_null() {
            String::new()
        } else {
            // SAFETY: per contract.
            unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
        }
    };
    let text = if ask != VKA_FG_ASK_AUTO && ask != VKA_FG_ASK_UNKNOWN {
        format!(
            "frame generation: {} (DM_FG_BACKEND={})",
            s(name),
            s(ask_name)
        )
    } else if order_idx == 0 {
        let why = if chosen_id == VKA_FG_LSFG {
            "Lossless.dll loaded"
        } else {
            "LSFG is not in this build"
        };
        format!("frame generation: {} (auto: {why})", s(name))
    } else {
        format!(
            "frame generation: {} (auto: {} not available: {})",
            s(name),
            s(first_name),
            s(first_why)
        )
    };
    write_cstr(out, cap, &text);
}

/// Updates the display-backpressure log gate and formats the diagnostic line when it should be logged.
/// Logs on the first 4 throttled frames, then only on rising edges up to 16 total logs.
///
/// # Safety
///
/// `was_thr` and `nthr` must be valid for reads and writes; `out` must be null or writable for `cap` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pn_vkb_fg_throttle_log(
    was_thr: *mut c_int,
    nthr: *mut c_int,
    throttled: c_int,
    acq_s: f64,
    game_wait_s: f64,
    smoothed_s: f64,
    interval_s: f64,
    period_s: f64,
    out: *mut c_char,
    cap: usize,
) -> bool {
    if was_thr.is_null() || nthr.is_null() {
        return false;
    }
    // SAFETY: per contract.
    let should_log = unsafe {
        let log = throttled != 0 && (*was_thr == 0 || *nthr < 4) && *nthr < 16;
        if log {
            *nthr += 1;
        }
        *was_thr = throttled;
        log
    };
    if !should_log {
        return false;
    }
    let text = format!(
        "frame generation: display backpressure detected (acq {:.1} ms, game wait {:.1} ms, smoothed {:.1} ms -> {:.1} ms, period {:.1} ms)",
        acq_s * 1e3,
        game_wait_s * 1e3,
        smoothed_s * 1e3,
        interval_s * 1e3,
        period_s * 1e3
    );
    write_cstr(out, cap, &text);
    true
}

/// Formats the dump PNG path (`<dir>/lsfg-<count>-<name>.png`).
///
/// # Safety
///
/// `dir` and `name` must be null or NUL-terminated; `out` must be null or writable for `cap` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pn_vkb_fg_dump_path(
    dir: *const c_char,
    count: u64,
    name: *const c_char,
    out: *mut c_char,
    cap: usize,
) {
    let s = |p: *const c_char| -> String {
        if p.is_null() {
            String::new()
        } else {
            // SAFETY: per contract.
            unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
        }
    };
    let text = format!("{}/lsfg-{count}-{}.png", s(dir), s(name));
    write_cstr(out, cap, &text);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reason_defaults_and_truncates_safely() {
        let mut buf = [0i8; 16];
        unsafe {
            pn_vkb_fg_reason_set(core::ptr::null());
            pn_vkb_fg_reason_get(buf.as_mut_ptr(), buf.len() as c_int);
            assert_eq!(CStr::from_ptr(buf.as_ptr()), c"off");

            pn_vkb_fg_reason_set(c"generating slowly across frames".as_ptr());
            pn_vkb_fg_reason_get(buf.as_mut_ptr(), 8);
            assert_eq!(CStr::from_ptr(buf.as_ptr()), c"generat");

            pn_vkb_fg_reason_set(core::ptr::null());
        }
    }

    #[test]
    fn period_clamp_want_and_two_second_hysteresis() {
        assert!((pn_vkb_fg_clamp_period(1.0 / 60.0, 30) - 1.0 / 30.0).abs() < 1e-9);
        assert!((pn_vkb_fg_clamp_period(1.0 / 20.0, 30) - 1.0 / 20.0).abs() < 1e-9);
        assert!((pn_vkb_fg_clamp_period(1.0 / 60.0, 0) - 1.0 / 60.0).abs() < 1e-9);

        assert!((pn_vkb_fg_want_period(1.0 / 30.0, 1, 0) - 1.0 / 60.0).abs() < 1e-9);
        assert!((pn_vkb_fg_want_period(1.0 / 30.0, 9, 0) - 1.0 / 120.0).abs() < 1e-9);
        assert!((pn_vkb_fg_want_period(1.0 / 30.0, 2, 90) - 1.0 / 90.0).abs() < 1e-9);

        let (mut cur, mut since) = (0.0, 0.0);
        unsafe {
            assert!(
                (pn_vkb_fg_out_period_step(&mut cur, &mut since, 1.0 / 60.0, 10.0) - 1.0 / 60.0)
                    .abs()
                    < 1e-9
            );
            assert_eq!(since, 0.0);
            // Shorter period applies immediately.
            assert!(
                (pn_vkb_fg_out_period_step(&mut cur, &mut since, 1.0 / 120.0, 11.0) - 1.0 / 120.0)
                    .abs()
                    < 1e-9
            );
            // Longer period waits 2.0 s.
            let _ = pn_vkb_fg_out_period_step(&mut cur, &mut since, 1.0 / 60.0, 12.0);
            assert!((cur - 1.0 / 120.0).abs() < 1e-9);
            assert_eq!(since, 12.0);
            let _ = pn_vkb_fg_out_period_step(&mut cur, &mut since, 1.0 / 60.0, 13.5);
            assert!((cur - 1.0 / 120.0).abs() < 1e-9);
            let _ = pn_vkb_fg_out_period_step(&mut cur, &mut since, 1.0 / 60.0, 14.0);
            assert!((cur - 1.0 / 60.0).abs() < 1e-9);
            assert_eq!(since, 0.0);
            // Returning within epsilon clears pending timer.
            let _ = pn_vkb_fg_out_period_step(&mut cur, &mut since, 1.0 / 30.0, 15.0);
            assert_eq!(since, 15.0);
            let _ = pn_vkb_fg_out_period_step(&mut cur, &mut since, 1.0 / 60.0, 15.5);
            assert_eq!(since, 0.0);
        }
    }

    #[test]
    fn eff_flow_clamps_and_dump_offsets_check_overflow() {
        assert_eq!(pn_vkb_fg_eff_flow(50, 75, false, 0.016), 50);
        assert_eq!(pn_vkb_fg_eff_flow(10, 75, false, 0.016), 25);
        assert_eq!(pn_vkb_fg_eff_flow(150, 75, false, 0.016), 100);
        assert_eq!(pn_vkb_fg_eff_flow(0, 60, false, 0.016), 60);
        assert_eq!(pn_vkb_fg_eff_flow(0, 5, false, 0.016), 25);

        assert_eq!(pn_vkb_fg_dump_bpp(FORMAT_R8_UNORM), 1);
        assert_eq!(pn_vkb_fg_dump_bpp(FORMAT_R16G16B16A16_SFLOAT), 8);
        assert_eq!(pn_vkb_fg_dump_bpp(37), 4);

        let mut end = 0u64;
        unsafe {
            assert!(pn_vkb_fg_dump_align_offset(
                0,
                17,
                1,
                FORMAT_R8_UNORM,
                &mut end
            ));
            assert_eq!(end, 256);
            assert!(!pn_vkb_fg_dump_align_offset(
                u64::MAX - 10,
                16,
                16,
                FORMAT_R16G16B16A16_SFLOAT,
                &mut end
            ));
            assert!(!pn_vkb_fg_dump_align_offset(
                0,
                u32::MAX,
                u32::MAX,
                FORMAT_R16G16B16A16_SFLOAT,
                &mut end
            ));
        }
    }

    #[test]
    fn format_status_matches_c_strings() {
        let mut buf = [0i8; 160];
        unsafe {
            pn_vkb_fg_format_status(1, false, 16_666_667, buf.as_mut_ptr(), buf.len());
            assert_eq!(CStr::from_ptr(buf.as_ptr()), c"generating");

            pn_vkb_fg_format_status(2, true, 16_666_667, buf.as_mut_ptr(), buf.len());
            assert_eq!(
                CStr::from_ptr(buf.as_ptr()),
                c"on, the display runs at 60 Hz: no refresh left for a generated frame"
            );

            pn_vkb_fg_format_status(2, true, 0, buf.as_mut_ptr(), buf.len());
            assert_eq!(
                CStr::from_ptr(buf.as_ptr()),
                c"on, the display runs at 0 Hz: no refresh left for a generated frame"
            );

            pn_vkb_fg_format_status(2, false, 16_666_667, buf.as_mut_ptr(), buf.len());
            assert_eq!(
                CStr::from_ptr(buf.as_ptr()),
                c"on, waiting for a steady frame rate"
            );
        }
    }

    #[test]
    fn dump_path_and_countdown() {
        unsafe {
            let mut path = [0i8; 64];
            pn_vkb_fg_dump_path(
                c"/tmp".as_ptr(),
                42,
                c"gen0".as_ptr(),
                path.as_mut_ptr(),
                64,
            );
            assert_eq!(CStr::from_ptr(path.as_ptr()), c"/tmp/lsfg-42-gen0.png");

            let (mut last, mut left) = (0, 0);
            assert!(!pn_vkb_fg_dump_take(&mut last, &mut left, 0, 1));
            assert!(pn_vkb_fg_dump_take(&mut last, &mut left, 2, 1));
            assert!(!pn_vkb_fg_dump_take(&mut last, &mut left, 2, 0));
            assert!(pn_vkb_fg_dump_take(&mut last, &mut left, 2, 1));
            assert!(!pn_vkb_fg_dump_take(&mut last, &mut left, 2, 1));
        }
    }

    #[test]
    fn usability_refusals_and_logs() {
        assert!(pn_vkb_fg_image_usable(
            1,
            1,
            0,
            1,
            VK_FORMAT_FEATURE_BLIT_SRC_BIT,
            1280,
            720
        ));
        assert!(!pn_vkb_fg_image_usable(
            0,
            1,
            0,
            1,
            VK_FORMAT_FEATURE_BLIT_SRC_BIT,
            1280,
            720
        ));
        assert!(!pn_vkb_fg_image_usable(
            1,
            2,
            0,
            1,
            VK_FORMAT_FEATURE_BLIT_SRC_BIT,
            1280,
            720
        ));
        assert!(!pn_vkb_fg_image_usable(
            1,
            1,
            1,
            1,
            VK_FORMAT_FEATURE_BLIT_SRC_BIT,
            1280,
            720
        ));
        assert!(!pn_vkb_fg_image_usable(
            1,
            1,
            0,
            2,
            VK_FORMAT_FEATURE_BLIT_SRC_BIT,
            1280,
            720
        ));
        assert!(!pn_vkb_fg_image_usable(1, 1, 0, 1, 0, 1280, 720));
        assert!(!pn_vkb_fg_image_usable(
            1,
            1,
            0,
            1,
            VK_FORMAT_FEATURE_BLIT_SRC_BIT,
            0,
            720
        ));

        assert!(pn_vkb_fg_own_fmt_usable(
            FORMAT_R8G8B8A8_UNORM,
            VK_FORMAT_FEATURE_TRANSFER_SRC_BIT,
            VK_IMAGE_USAGE_TRANSFER_SRC_BIT
        ));
        assert!(!pn_vkb_fg_own_fmt_usable(
            44,
            VK_FORMAT_FEATURE_TRANSFER_SRC_BIT,
            VK_IMAGE_USAGE_TRANSFER_SRC_BIT
        ));
        assert!(!pn_vkb_fg_own_fmt_usable(
            FORMAT_R8G8B8A8_UNORM,
            0,
            VK_IMAGE_USAGE_TRANSFER_SRC_BIT
        ));
        assert!(!pn_vkb_fg_own_fmt_usable(
            FORMAT_R8G8B8A8_UNORM,
            VK_FORMAT_FEATURE_TRANSFER_SRC_BIT,
            0
        ));

        let mut refused = 0;
        unsafe {
            assert!(!pn_vkb_fg_submit_failed(&mut refused));
            assert!(!pn_vkb_fg_submit_failed(&mut refused));
            assert!(pn_vkb_fg_submit_failed(&mut refused));
            assert_eq!(refused, 0);

            let mut buf = [0i8; 256];
            pn_vkb_fg_load_log(
                VKA_FG_ASK_AUTO,
                0,
                VKA_FG_LSFG,
                c"auto".as_ptr(),
                c"lsfg".as_ptr(),
                c"lsfg".as_ptr(),
                c"".as_ptr(),
                buf.as_mut_ptr(),
                buf.len(),
            );
            assert_eq!(
                CStr::from_ptr(buf.as_ptr()),
                c"frame generation: lsfg (auto: Lossless.dll loaded)"
            );
            pn_vkb_fg_load_log(
                VKA_FG_ASK_AUTO,
                1,
                1,
                c"auto".as_ptr(),
                c"zerofg".as_ptr(),
                c"lsfg".as_ptr(),
                c"missing dll".as_ptr(),
                buf.as_mut_ptr(),
                buf.len(),
            );
            assert_eq!(
                CStr::from_ptr(buf.as_ptr()),
                c"frame generation: zerofg (auto: lsfg not available: missing dll)"
            );
            let (mut was_thr, mut nthr) = (0, 0);
            assert!(!pn_vkb_fg_throttle_log(
                &mut was_thr,
                &mut nthr,
                0,
                0.01,
                0.005,
                0.016,
                0.033,
                0.0167,
                buf.as_mut_ptr(),
                buf.len(),
            ));
            assert_eq!((was_thr, nthr), (0, 0));
            for i in 1..=4 {
                assert!(pn_vkb_fg_throttle_log(
                    &mut was_thr,
                    &mut nthr,
                    1,
                    0.01,
                    0.005,
                    0.016,
                    0.033,
                    0.0167,
                    buf.as_mut_ptr(),
                    buf.len(),
                ));
                assert_eq!((was_thr, nthr), (1, i));
            }
            assert_eq!(
                CStr::from_ptr(buf.as_ptr()),
                c"frame generation: display backpressure detected (acq 10.0 ms, game wait 5.0 ms, smoothed 16.0 ms -> 33.0 ms, period 16.7 ms)"
            );
            // Sustained throttle after 4 logs is suppressed until a rising edge.
            assert!(!pn_vkb_fg_throttle_log(
                &mut was_thr,
                &mut nthr,
                1,
                0.01,
                0.005,
                0.016,
                0.033,
                0.0167,
                buf.as_mut_ptr(),
                buf.len(),
            ));
            assert!(!pn_vkb_fg_throttle_log(
                &mut was_thr,
                &mut nthr,
                0,
                0.01,
                0.005,
                0.016,
                0.033,
                0.0167,
                buf.as_mut_ptr(),
                buf.len(),
            ));
            assert!(pn_vkb_fg_throttle_log(
                &mut was_thr,
                &mut nthr,
                1,
                0.01,
                0.005,
                0.016,
                0.033,
                0.0167,
                buf.as_mut_ptr(),
                buf.len(),
            ));
            assert_eq!(nthr, 5);
            // Hard cap at 16 logs even on rising edges.
            nthr = 16;
            was_thr = 0;
            assert!(!pn_vkb_fg_throttle_log(
                &mut was_thr,
                &mut nthr,
                1,
                0.01,
                0.005,
                0.016,
                0.033,
                0.0167,
                buf.as_mut_ptr(),
                buf.len(),
            ));
            assert_eq!((was_thr, nthr), (1, 16));
        }
    }
}
