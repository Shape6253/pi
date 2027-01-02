// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 davdxpx
//! Periodic summary formatting for `DM_VK_REUP_LOG`, moved out of `vka_tex.c`.

use core::sync::atomic::{AtomicU64, Ordering::Relaxed};
use rt_texture::image::PnTexImg;

const TOP_REUPS: usize = 16;

static T0_NS: AtomicU64 = AtomicU64::new(0);
static SAME_SKIPS_PREV: AtomicU64 = AtomicU64::new(0);
static SAME_PARTS_PREV: AtomicU64 = AtomicU64::new(0);
static SAME_BYTES_PREV: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ReupSnapshot {
    serial: u64,
    w: u32,
    h: u32,
    layers: u32,
    levels: u32,
    format: i32,
    flags: i32,
    target: i32,
    is_video: bool,
    mem: u64,
    size: u64,
    dg_n: u32,
    dg_same: u32,
    dg_bytes: u64,
}

impl ReupSnapshot {
    fn from_img(im: &PnTexImg) -> Self {
        Self {
            serial: im.serial,
            w: im.w,
            h: im.h,
            layers: im.layers,
            levels: im.levels,
            format: im.d.format,
            flags: im.d.flags,
            target: im.d.target,
            is_video: im.is_video != 0,
            mem: im.mem as usize as u64,
            size: im.L.size,
            dg_n: im.dg_n,
            dg_same: im.dg_same,
            dg_bytes: im.dg_bytes,
        }
    }
}

struct ReupTotals {
    nimg: usize,
    tn: u64,
    tb: u64,
    ts: u64,
    top: Vec<ReupSnapshot>,
}

fn select_top_reups(rows: &[ReupSnapshot]) -> ReupTotals {
    let mut nimg = 0usize;
    let mut tn = 0u64;
    let mut tb = 0u64;
    let mut ts = 0u64;
    let mut top = Vec::with_capacity(TOP_REUPS);
    for &row in rows {
        if row.dg_n == 0 {
            continue;
        }
        nimg += 1;
        tn = tn.saturating_add(u64::from(row.dg_n));
        tb = tb.saturating_add(row.dg_bytes);
        ts = ts.saturating_add(u64::from(row.dg_same));
        if top.len() < TOP_REUPS {
            top.push(row);
            continue;
        }
        let mut min_idx = 0usize;
        for k in 1..TOP_REUPS {
            if top[k].dg_bytes < top[min_idx].dg_bytes {
                min_idx = k;
            }
        }
        if row.dg_bytes > top[min_idx].dg_bytes {
            top[min_idx] = row;
        }
    }
    top.sort_by_key(|a| core::cmp::Reverse(a.dg_bytes));
    ReupTotals {
        nimg,
        tn,
        tb,
        ts,
        top,
    }
}

fn format_reup_lines(s: f64, totals: &ReupTotals, same_deltas: (u64, u64, u64)) -> Vec<String> {
    let (sk, sp, sbb) = same_deltas;
    let mut out = Vec::with_capacity(1 + totals.top.len());
    let same_pct = if totals.tn != 0 {
        100.0 * (totals.ts as f64) / (totals.tn as f64)
    } else {
        0.0
    };
    out.push(format!(
        "[vk] re-uploads ({s:.1} s, DM_VK_REUP_LOG): {} textures, {:.0} a second, {:.1} MB a second of written ranges, {same_pct:.0} % with the same bytes as the time before; DM_VK_REUP_SAME: {:.0} a second skipped, {:.0} narrowed, {:.1} MB a second not uploaded",
        totals.nimg,
        (totals.tn as f64) / s,
        (totals.tb as f64) / s / 1e6,
        (sk as f64) / s,
        (sp as f64) / s,
        (sbb as f64) / s / 1e6,
    ));
    for row in &totals.top {
        let video = if row.is_video { " video" } else { "" };
        out.push(format!(
            "[vk]   re-upload serial {} {}x{} x{} levels {} format {:#x} flags {:#x} target {}{video}: storage {:#x}+{:#x}, {:.1} a second, {:.2} MB a second, same bytes {:.0} %",
            row.serial,
            row.w,
            row.h,
            row.layers,
            row.levels,
            row.format as u32,
            row.flags as u32,
            row.target,
            row.mem,
            row.size,
            f64::from(row.dg_n) / s,
            (row.dg_bytes as f64) / s / 1e6,
            100.0 * f64::from(row.dg_same) / f64::from(row.dg_n),
        ));
    }
    out
}

/// Logs the periodic `DM_VK_REUP_LOG` summary under the caller's texture lock and resets per-image counters.
///
/// # Safety
///
/// When `nlive > 0`, `live` must point to `nlive` valid pointers to live `PnTexImg` instances.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pn_vkb_reup_log_print(
    live: *const *mut PnTexImg,
    nlive: usize,
    ms: i32,
    now_ns: u64,
    same_skips: u64,
    same_parts: u64,
    same_bytes: u64,
) {
    if ms <= 0 {
        return;
    }
    let t0 = T0_NS.load(Relaxed);
    if t0 == 0 {
        T0_NS.store(now_ns, Relaxed);
        return;
    }
    let interval_ns = (ms as u64).saturating_mul(1_000_000);
    let elapsed_ns = now_ns.saturating_sub(t0);
    if elapsed_ns < interval_ns {
        return;
    }
    T0_NS.store(now_ns, Relaxed);
    let s = (elapsed_ns as f64) / 1e9;
    let mut rows = Vec::new();
    if !live.is_null() && nlive != 0 {
        // SAFETY: caller guarantees `live[0..nlive]` holds valid live image pointers under `g_tmu`.
        let imgs = unsafe { core::slice::from_raw_parts(live, nlive) };
        for &ptr in imgs {
            if ptr.is_null() {
                continue;
            }
            let im = unsafe { &mut *ptr };
            if im.dg_n != 0 {
                rows.push(ReupSnapshot::from_img(im));
                im.dg_n = 0;
                im.dg_same = 0;
                im.dg_bytes = 0;
            }
        }
    }
    let totals = select_top_reups(&rows);
    let sk = same_skips.wrapping_sub(SAME_SKIPS_PREV.swap(same_skips, Relaxed));
    let sp = same_parts.wrapping_sub(SAME_PARTS_PREV.swap(same_parts, Relaxed));
    let sbb = same_bytes.wrapping_sub(SAME_BYTES_PREV.swap(same_bytes, Relaxed));
    for line in format_reup_lines(s, &totals, (sk, sp, sbb)) {
        rt_config::log::log(format_args!("{line}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(serial: u64, dg_n: u32, dg_same: u32, dg_bytes: u64, is_video: bool) -> ReupSnapshot {
        ReupSnapshot {
            serial,
            w: 64,
            h: 32,
            layers: 1,
            levels: 3,
            format: 0x25,
            flags: 0x1,
            target: 1,
            is_video,
            mem: 0x1000 + serial,
            size: 0x4000,
            dg_n,
            dg_same,
            dg_bytes,
        }
    }

    #[test]
    fn selects_top_16_sorted_and_formats_summary() {
        let mut rows = vec![row(0, 0, 0, 999_999, false)];
        for i in 1..=20u64 {
            rows.push(row(i, 2, 1, i * 1_000, i == 20));
        }
        let totals = select_top_reups(&rows);
        assert_eq!(totals.nimg, 20);
        assert_eq!(totals.tn, 40);
        assert_eq!(totals.ts, 20);
        assert_eq!(totals.tb, (1..=20u64).sum::<u64>() * 1_000);
        assert_eq!(totals.top.len(), TOP_REUPS);
        assert_eq!(totals.top[0].serial, 20);
        assert_eq!(totals.top[TOP_REUPS - 1].serial, 5);

        let lines = format_reup_lines(2.0, &totals, (4, 2, 2_000_000));
        assert_eq!(lines.len(), 1 + TOP_REUPS);
        assert!(lines[0].contains("20 textures, 20 a second, 0.1 MB a second"));
        assert!(lines[0].contains("50 % with the same bytes"));
        assert!(lines[0].contains("2 a second skipped, 1 narrowed, 1.0 MB a second not uploaded"));
        assert!(
            lines[1].contains("serial 20 64x32 x1 levels 3 format 0x25 flags 0x1 target 1 video:")
        );
    }

    #[test]
    fn empty_rows_formats_zero_percent_without_nan() {
        let totals = select_top_reups(&[]);
        let lines = format_reup_lines(1.0, &totals, (0, 0, 0));
        assert_eq!(lines.len(), 1);
        assert!(lines[0].contains("0 textures, 0 a second, 0.0 MB a second"));
        assert!(lines[0].contains("0 % with the same bytes"));
    }
}
