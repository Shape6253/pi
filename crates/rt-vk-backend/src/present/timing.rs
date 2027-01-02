// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 davdxpx
//! Presentation timing feedback, ring recording, and window-texture view format
//! selection migrated from `vka_present.c`.

use core::sync::atomic::{AtomicBool, Ordering::Relaxed};
use rt_scheduler::latency::{pn_sched_latency_on, pn_sched_latency_shown};
use rt_scheduler::meter_lead::pn_sched_meter_shown;
use rt_scheduler::panel::{pn_sched_panel_sample, pn_sched_panel_seed};
use rt_scheduler::present_time::PnPresentClock;
use rt_texture::ffi::pn_tex_raw_unorm_twin;
use rt_texture::view_formats::{PnTexFormats, pn_tex_formats_has};

/// Entry in `vka_present.c`'s `g_pres` ring matching `{ uint64_t n; double t; }`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PnVkbPresEntry {
    pub n: u64,
    pub t: f64,
}

/// Mirror of `VkPastPresentationTimingGOOGLE` (40 bytes, align 8).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PnVkbPastTiming {
    pub present_id: u32,
    pub desired_present_time: u64,
    pub actual_present_time: u64,
    pub earliest_present_time: u64,
    pub present_margin: u64,
}

const _: () = assert!(core::mem::size_of::<PnVkbPastTiming>() == 40);
const _: () = assert!(core::mem::align_of::<PnVkbPastTiming>() == 8);
const _: () = assert!(core::mem::size_of::<PnVkbPresEntry>() == 16);

static PRESENT_FMT_LOGGED: AtomicBool = AtomicBool::new(false);

fn record_pres_note(ring: &mut [PnVkbPresEntry], id: u64, time_s: f64) {
    if id == 0 || ring.is_empty() {
        return;
    }
    let idx = (id as usize) % ring.len();
    ring[idx] = PnVkbPresEntry { n: id, t: time_s };
}

fn format_trace_shown(pt: &PnVkbPastTiming, poll_ns: u64) -> String {
    format!(
        "[vk] present trace shown id={} desired={} actual={} earliest={} margin={} poll={poll_ns}",
        pt.present_id,
        pt.desired_present_time,
        pt.actual_present_time,
        pt.earliest_present_time,
        pt.present_margin,
    )
}

fn choose_present_fmt(
    im_vk: i32,
    has_src: bool,
    wf_vk: Option<i32>,
    fl: Option<&PnTexFormats>,
) -> (i32, bool) {
    let own = pn_tex_raw_unorm_twin(im_vk);
    if has_src {
        return (own, false);
    }
    let Some(wf) = wf_vk else {
        return (own, false);
    };
    let w = pn_tex_raw_unorm_twin(wf);
    if w == own {
        return (own, false);
    }
    let Some(fl) = fl else {
        return (own, false);
    };
    // SAFETY: `fl` is a valid shared reference to `PnTexFormats`.
    let allowed = unsafe {
        pn_tex_formats_has(fl, im_vk as u32, w as u32)
            || pn_tex_formats_has(fl, im_vk as u32, wf as u32)
    };
    if !allowed {
        return (own, false);
    }
    (w, true)
}

fn process_past_timings(
    timings: &[PnVkbPastTiming],
    clock: &mut PnPresentClock,
    refresh_ns: u64,
    trace: bool,
    poll_ns: u64,
    ring: &mut [PnVkbPresEntry],
) -> (u64, bool, Vec<String>) {
    let mut logs = Vec::new();
    for pt in timings {
        record_pres_note(
            ring,
            u64::from(pt.present_id),
            pt.actual_present_time as f64 / 1e9,
        );
    }
    if pn_sched_latency_on() {
        for pt in timings {
            pn_sched_latency_shown(pt.present_id, pt.actual_present_time, clock.panel.period);
        }
    }
    if trace {
        for pt in timings {
            logs.push(format_trace_shown(pt, poll_ns));
        }
    }
    // SAFETY: `clock.panel` and `clock.lead` are valid writable references.
    unsafe { pn_sched_panel_seed(&mut clock.panel, refresh_ns) };
    let mut pause_ns = 0u64;
    for pt in timings {
        // SAFETY: `clock.lead` is a valid writable reference.
        let step = unsafe {
            pn_sched_meter_shown(
                &mut clock.lead,
                pt.desired_present_time,
                pt.actual_present_time,
                pt.earliest_present_time,
                pt.present_margin,
            )
        };
        pause_ns = pause_ns.saturating_add(step);
    }
    if pause_ns != 0 {
        logs.push(format!(
            "[vk] present: the display takes only every second image: the present thread pauses for {} ms (pause {} in a row, DM_VK_FG_GRID)",
            pause_ns / 1_000_000,
            clock.lead.pauses,
        ));
    }
    let mut reads_reset = false;
    for pt in timings {
        // SAFETY: `clock.panel` is a valid writable reference.
        if unsafe { pn_sched_panel_sample(&mut clock.panel, pt.actual_present_time) } != 0 {
            reads_reset = true;
        }
    }
    (pause_ns, reads_reset, logs)
}

/// Records one present timestamp into `ring` (`id == 0` and empty rings are ignored).
///
/// # Safety
///
/// When `len > 0`, `ring` must point to `len` writable `PnVkbPresEntry` elements.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pn_vkb_pres_note(
    ring: *mut PnVkbPresEntry,
    len: usize,
    id: u64,
    time_s: f64,
) {
    if ring.is_null() || len == 0 {
        return;
    }
    // SAFETY: caller guarantees `ring[0..len]` is valid and exclusively owned.
    let slice = unsafe { core::slice::from_raw_parts_mut(ring, len) };
    record_pres_note(slice, id, time_s);
}

/// Processes a batch of `VkPastPresentationTimingGOOGLE` entries, returning any pause duration in ns.
///
/// # Safety
///
/// `clock` must be valid when non-null; `timings` must be readable for `n` items when `n > 0`;
/// `pres_ring` must be writable for `pres_len` items when `pres_len > 0`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pn_vkb_present_timing_poll(
    timings: *const PnVkbPastTiming,
    n: usize,
    clock: *mut PnPresentClock,
    refresh_ns: u64,
    trace: bool,
    poll_ns: u64,
    pres_ring: *mut PnVkbPresEntry,
    pres_len: usize,
    reads_reset: *mut bool,
) -> u64 {
    if clock.is_null() {
        return 0;
    }
    // SAFETY: caller guarantees pointers and lengths match live buffers on the present thread.
    let clock = unsafe { &mut *clock };
    let pts = if !timings.is_null() && n != 0 {
        unsafe { core::slice::from_raw_parts(timings, n) }
    } else {
        &[]
    };
    let ring = if !pres_ring.is_null() && pres_len != 0 {
        unsafe { core::slice::from_raw_parts_mut(pres_ring, pres_len) }
    } else {
        &mut []
    };
    let (pause_ns, reset, logs) =
        process_past_timings(pts, clock, refresh_ns, trace, poll_ns, ring);
    for line in logs {
        rt_config::log::log(format_args!("{line}"));
    }
    if !reads_reset.is_null() {
        // SAFETY: caller supplied a writable bool out-pointer.
        unsafe { *reads_reset = reset };
    }
    pause_ns
}

/// Picks the Vulkan view format used to present a window texture, falling back to its image format.
///
/// # Safety
///
/// When non-null, `fl` must point to a valid `PnTexFormats`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pn_vkb_present_fmt(
    im_vk: i32,
    has_src: bool,
    has_wf: bool,
    wf_vk: i32,
    fl: *const PnTexFormats,
    serial: u64,
    nvn_fmt: u32,
) -> i32 {
    let wf = has_wf.then_some(wf_vk);
    // SAFETY: caller guarantees `fl` is valid when non-null.
    let fl_ref = unsafe { fl.as_ref() };
    let (chosen, switched) = choose_present_fmt(im_vk, has_src, wf, fl_ref);
    if switched && !PRESENT_FMT_LOGGED.swap(true, Relaxed) {
        rt_config::log::log(format_args!(
            "[vk] present: window texture serial {serial} (NVN format {nvn_fmt:#x}, VkFormat {wf_vk}) shares an image of VkFormat {im_vk}: presented through a view in its own format"
        ));
    }
    chosen
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pres_note_ignores_zero_and_wraps_ring() {
        let mut ring = [PnVkbPresEntry::default(); 4];
        record_pres_note(&mut ring, 0, 1.5);
        assert_eq!(ring[0], PnVkbPresEntry::default());
        record_pres_note(&mut ring, 5, 2.25);
        assert_eq!(ring[1], PnVkbPresEntry { n: 5, t: 2.25 });
        record_pres_note(&mut ring, 9, 3.5);
        assert_eq!(ring[1], PnVkbPresEntry { n: 9, t: 3.5 });
    }

    #[test]
    fn timing_poll_records_ring_trace_and_seeds_panel() {
        let mut ring = [PnVkbPresEntry::default(); 8];
        let mut clock = PnPresentClock::default();
        let refresh_ns = 16_666_667u64;
        let pts = [
            PnVkbPastTiming {
                present_id: 3,
                desired_present_time: 100_000_000,
                actual_present_time: 116_666_667,
                earliest_present_time: 116_000_000,
                present_margin: 500_000,
            },
            PnVkbPastTiming {
                present_id: 0,
                desired_present_time: 120_000_000,
                actual_present_time: 133_333_334,
                earliest_present_time: 133_000_000,
                present_margin: 250_000,
            },
        ];
        let (pause_ns, reset, logs) =
            process_past_timings(&pts, &mut clock, refresh_ns, true, 140_000_000, &mut ring);
        assert_eq!(pause_ns, 0);
        assert!(!reset);
        assert_eq!(clock.panel.seed, refresh_ns);
        assert_eq!(ring[3].n, 3);
        assert!((ring[3].t - 116_666_667.0 / 1e9).abs() < 1e-9);
        assert_eq!(ring[0], PnVkbPresEntry::default());
        assert_eq!(
            logs,
            [
                "[vk] present trace shown id=3 desired=100000000 actual=116666667 earliest=116000000 margin=500000 poll=140000000",
                "[vk] present trace shown id=0 desired=120000000 actual=133333334 earliest=133000000 margin=250000 poll=140000000",
            ]
        );
    }

    #[test]
    fn timing_poll_skips_trace_when_disabled_and_resets_reads_on_mode_drop() {
        let mut ring = [PnVkbPresEntry::default(); 8];
        let mut clock = PnPresentClock::default();
        let seed_ns = 16_666_667u64;
        // Converge on 60 Hz, then feed off-grid timestamps to trigger a panel mode reset.
        let mut pts = Vec::new();
        for i in 1..=24u64 {
            pts.push(PnVkbPastTiming {
                present_id: i as u32,
                desired_present_time: i * seed_ns,
                actual_present_time: i * seed_ns,
                earliest_present_time: i * seed_ns,
                present_margin: 0,
            });
        }
        let (_, _, logs_off) = process_past_timings(&pts, &mut clock, seed_ns, false, 1, &mut ring);
        assert!(logs_off.is_empty());
        let mut bad = Vec::new();
        for i in 1..=16u64 {
            bad.push(PnVkbPastTiming {
                present_id: i as u32,
                desired_present_time: 0,
                actual_present_time: 1_000_000_000 + i * 8_333_333 + (i % 2) * 3_700_000,
                earliest_present_time: 0,
                present_margin: 0,
            });
        }
        let (_, reset, _) = process_past_timings(&bad, &mut clock, seed_ns, false, 2, &mut ring);
        assert!(reset || clock.panel.period != seed_ns);
    }

    #[test]
    fn present_fmt_uses_twin_only_when_listed_and_no_source_override() {
        // VK_FORMAT_R8G8B8A8_UNORM = 37, VK_FORMAT_R8G8B8A8_SRGB = 43, VK_FORMAT_B8G8R8A8_UNORM = 44.
        let mut fl = PnTexFormats::default();
        assert_eq!(
            choose_present_fmt(37, true, Some(44), Some(&fl)),
            (37, false)
        );
        assert_eq!(choose_present_fmt(37, false, None, Some(&fl)), (37, false));
        assert_eq!(
            choose_present_fmt(37, false, Some(43), Some(&fl)),
            (37, false)
        );
        assert_eq!(
            choose_present_fmt(37, false, Some(44), Some(&fl)),
            (37, false)
        );
        fl.alt = 44;
        assert_eq!(
            choose_present_fmt(37, false, Some(44), Some(&fl)),
            (44, true)
        );
        assert_eq!(choose_present_fmt(37, false, Some(44), None), (37, false));
    }
}
