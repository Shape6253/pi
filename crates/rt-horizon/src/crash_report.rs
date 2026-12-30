// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 davdxpx
//! Crash report text extraction (`engine/host/crash.c`, ported from upstream `crash_text.h`).
//!
//! When a game engine stops itself, its message is often on its stack or behind a register (Unreal's
//! `LowLevelFatalError` in UTF-16, Unity's exception, or a lookup name). The raw register word dump
//! shows at most 8 bytes as hex. This module extracts short printable ASCII and UTF-16LE runs from
//! guest memory only, using fixed static buffers, page-by-page safe reads, and privacy filtering.
//!
//! Signal-handler safety: zero heap allocations, zero locks, zero panics. The C caller gates entry
//! via `crash_gate`.

use core::cell::UnsafeCell;
use core::ffi::{c_char, c_int, c_void};

const CT_BACK: usize = 1024;
const CT_STACK: usize = 16384;
const CT_LINE: usize = 200;
const CT_REG_LINES: usize = 6;
const CT_STACK_LINES: usize = 4;
const CT_MAX_LINES: usize = CT_REG_LINES + CT_STACK_LINES;

const PRIVATE_SUBSTRINGS: &[&[u8]] = &[
    b"/storage/",
    b"/sdcard",
    b"emulated/",
    b"ted/0/",
    b"/mnt/media_rw",
    b"/mnt/user",
    b"/data/user",
    b"/data/data/",
    b"/data/media",
    b"/data/app",
    b"/android/data",
    b"/android/obb",
    b"/download",
    b"content:/",
    b"%2f",
    b"%3a",
    b".nsp",
    b".xci",
    b".nsz",
    b".xcz",
    b".nup",
    b"passw",
    b"_token",
    b"?token",
    b"&token",
    b"bearer ",
    b"nickname",
    b"nick name",
    b"username",
    b"user name",
    b"playername",
    b"player name",
    b"[dm] ",
    b"[red] ",
    b"[nxlaunch] ",
];

const NOT_NAME_PUNCT: &[u8] = b"/\\:()[]{}<>=\"%#;|";

#[derive(Clone, Copy, Default)]
struct Run {
    s: usize,
    e: usize,
    step: usize,
}

pub struct CtState {
    buf: [u8; CT_BACK + CT_STACK + CT_BACK],
    p_off: usize,
    at: u64,
    n: usize,
    around: [u8; 3 * CT_BACK + 1],
    around_len: usize,
    lines: [[u8; CT_LINE]; CT_MAX_LINES],
    line_lens: [usize; CT_MAX_LINES],
    nlines: usize,
}

impl CtState {
    pub const fn new() -> Self {
        Self {
            buf: [0; CT_BACK + CT_STACK + CT_BACK],
            p_off: 0,
            at: 0,
            n: 0,
            around: [0; 3 * CT_BACK + 1],
            around_len: 0,
            lines: [[0; CT_LINE]; CT_MAX_LINES],
            line_lens: [0; CT_MAX_LINES],
            nlines: 0,
        }
    }

    /// Reads memory around `a`: up to `back` bytes before and `len` bytes from `a` onward,
    /// page by page so `read` never spans a 4 KiB page boundary.
    fn load(
        &mut self,
        read: &mut impl FnMut(u64, &mut [u8]) -> bool,
        a: u64,
        back: usize,
        len: usize,
    ) -> bool {
        let first = a.saturating_sub(back as u64);
        let back_actual = (a - first) as usize;
        let last = a.saturating_add(len as u64);
        let max_len = self.buf.len().saturating_sub(back_actual);
        let last = last.min(a.saturating_add(max_len as u64));

        let mut hi = a;
        while hi < last {
            let e = ((hi | 4095).saturating_add(1)).min(last);
            let off = back_actual + (hi - a) as usize;
            let chunk = (e - hi) as usize;
            if off + chunk > self.buf.len() || !read(hi, &mut self.buf[off..off + chunk]) {
                break;
            }
            hi = e;
        }
        if hi == a {
            return false;
        }
        let mut lo = a;
        while lo > first {
            let s = ((lo - 1) & !4095u64).max(first);
            let off = (s - first) as usize;
            let chunk = (lo - s) as usize;
            if off + chunk > self.buf.len() || !read(s, &mut self.buf[off..off + chunk]) {
                break;
            }
            lo = s;
        }
        self.p_off = (lo - first) as usize;
        self.at = lo;
        self.n = (hi - lo) as usize;
        true
    }

    /// Character classification at `p[i]`: 0 = non-text, 1 = non-ASCII (kept inside a run, not
    /// printed), newline/CR/tab folded to space, printable ASCII returned directly.
    fn ch(&self, i: usize, step: usize) -> u8 {
        if i >= self.n || self.n - i < step {
            return 0;
        }
        let p = self.p_off + i;
        let c = if step == 2 {
            u16::from(self.buf[p]) | (u16::from(self.buf[p + 1]) << 8)
        } else {
            u16::from(self.buf[p])
        };
        if matches!(c, 0x0A | 0x0D | 0x09) {
            return b' ';
        }
        if c < 32 || c == 127 || c >= 0xFFFE {
            0
        } else if c < 127 {
            c as u8
        } else {
            1
        }
    }

    fn next_run(&self, i: &mut usize, to: usize, step: usize) -> Option<Run> {
        let mut k = *i;
        while k < to && self.ch(k, step) < 32 {
            k += step;
        }
        if k >= to {
            return None;
        }
        let mut r = Run { s: k, e: k, step };
        while r.s >= step && self.ch(r.s - step, step) >= 32 {
            r.s -= step;
        }
        while self.ch(r.e, step) >= 32 {
            r.e += step;
        }
        *i = r.e;
        Some(r)
    }

    fn wanted(&mut self, r: Run, least: usize) -> bool {
        let n = (r.e - r.s) / r.step;
        if n < least {
            return false;
        }
        let mut letters = 0usize;
        let mut row = 0usize;
        let mut best = 0usize;
        let mut idx = r.s;
        while idx < r.e {
            if is_letter(self.ch(idx, r.step)) {
                letters += 1;
                row += 1;
                if row > best {
                    best = row;
                }
            } else {
                row = 0;
            }
            idx += r.step;
        }
        if best < 4 || letters * 3 < n {
            return false;
        }
        let mut b = r.s;
        while r.s - b < CT_BACK * r.step && b >= r.step && self.ch(b - r.step, r.step) != 0 {
            b -= r.step;
        }
        let mut k = 0usize;
        let cap = self.around.len() - 1;
        while k < cap {
            let c = self.ch(b + k * r.step, r.step);
            if c == 0 {
                break;
            }
            self.around[k] = if c.is_ascii_uppercase() { c | 32 } else { c };
            k += 1;
        }
        self.around[k] = 0;
        self.around_len = k;
        let own = (r.s - b) / r.step;
        let own_len = n.min(k.saturating_sub(own));
        let around = &self.around[..k];
        let own_slice = if own <= k {
            &around[own..own + own_len]
        } else {
            &[]
        };
        !is_private(around) && !is_name(around) && !is_name(own_slice)
    }

    fn emit_run(&mut self, out: &mut Out<'_>, from: &str, a: u64, r: Run) {
        let step = r.step;
        let mut s = r.s;
        if (self.at + s as u64) < a && (r.e - s) / step > CT_LINE {
            s = (a - self.at) as usize;
            s += (s - r.s) % step;
        }
        while s < r.e && self.ch(s, step) == b' ' {
            s += step;
        }
        let at = self.at + s as u64;
        let mut n = 0usize;
        while s < r.e && n < CT_LINE {
            let c = self.ch(s, step);
            if c != b' ' || (n > 0 && self.lines[self.nlines][n - 1] != b' ') {
                self.lines[self.nlines][n] = c;
                n += 1;
            }
            s += step;
        }
        if n > 0 && self.lines[self.nlines][n - 1] == b' ' {
            n -= 1;
        }
        let text = &self.lines[self.nlines][..n];
        for i in 0..self.nlines {
            if contains_bytes(&self.lines[i][..self.line_lens[i]], text) {
                return;
            }
        }
        self.line_lens[self.nlines] = n;
        self.nlines += 1;

        out.push_str("[dm] crash text: ");
        out.push_str(from);
        if at != a {
            let (sign, diff) = if at < a {
                (b'-', a - at)
            } else {
                (b'+', at - a)
            };
            out.push_byte(sign);
            out.push_hex(diff);
        }
        out.push_str(": ");
        out.push_bytes(text);
        if s < r.e {
            out.push_str("...");
        }
        out.push_byte(b'\n');
    }

    fn scan_at(
        &mut self,
        read: &mut impl FnMut(u64, &mut [u8]) -> bool,
        out: &mut Out<'_>,
        from: &str,
        a: u64,
        span: usize,
    ) {
        if self.nlines >= CT_REG_LINES || !self.load(read, a, CT_BACK, span + 2 * CT_BACK) {
            return;
        }
        let base = (a - self.at) as usize;
        for step in [1usize, 2] {
            let mut i = base + if step == 2 { (a & 1) as usize } else { 0 };
            let to = base + span;
            while self.nlines < CT_REG_LINES {
                let Some(r) = self.next_run(&mut i, to, step) else {
                    break;
                };
                if self.wanted(r, 8) {
                    self.emit_run(out, from, a, r);
                }
            }
        }
    }
}

impl Default for CtState {
    fn default() -> Self {
        Self::new()
    }
}

struct Out<'a> {
    buf: &'a mut [u8],
    len: usize,
}

impl<'a> Out<'a> {
    fn new(buf: &'a mut [u8]) -> Self {
        Self { buf, len: 0 }
    }
    fn push_byte(&mut self, b: u8) {
        if self.len < self.buf.len() {
            self.buf[self.len] = b;
            self.len += 1;
        }
    }
    fn push_bytes(&mut self, s: &[u8]) {
        let room = self.buf.len().saturating_sub(self.len);
        let k = s.len().min(room);
        self.buf[self.len..self.len + k].copy_from_slice(&s[..k]);
        self.len += k;
    }
    fn push_str(&mut self, s: &str) {
        self.push_bytes(s.as_bytes());
    }
    fn push_dec(&mut self, mut v: u64) {
        let mut tmp = [0u8; 20];
        let mut k = 0;
        loop {
            tmp[k] = b'0' + (v % 10) as u8;
            k += 1;
            v /= 10;
            if v == 0 {
                break;
            }
        }
        while k > 0 {
            k -= 1;
            self.push_byte(tmp[k]);
        }
    }
    fn push_hex32_padded(&mut self, v: u32) {
        self.push_str("0x");
        let mut shift = 28;
        loop {
            let d = ((v >> shift) & 0xF) as u8;
            self.push_byte(if d < 10 { b'0' + d } else { b'a' + (d - 10) });
            if shift == 0 {
                break;
            }
            shift -= 4;
        }
    }
    fn push_hex(&mut self, mut v: u64) {
        self.push_str("0x");
        let mut tmp = [0u8; 16];
        let mut k = 0;
        loop {
            let d = (v & 0xF) as u8;
            tmp[k] = if d < 10 { b'0' + d } else { b'a' + (d - 10) };
            k += 1;
            v >>= 4;
            if v == 0 {
                break;
            }
        }
        while k > 0 {
            k -= 1;
            self.push_byte(tmp[k]);
        }
    }
}

fn is_letter(c: u8) -> bool {
    (c | 32).is_ascii_lowercase()
}

fn is_digit(c: u8) -> bool {
    c.is_ascii_digit()
}

fn contains_bytes(haystack: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() {
        return true;
    }
    if needle.len() > haystack.len() {
        return false;
    }
    let mut i = 0;
    while i + needle.len() <= haystack.len() {
        if &haystack[i..i + needle.len()] == needle {
            return true;
        }
        i += 1;
    }
    false
}

fn is_private(s: &[u8]) -> bool {
    for pat in PRIVATE_SUBSTRINGS {
        if contains_bytes(s, pat) {
            return true;
        }
    }
    let mut word = 0usize;
    let mut digits = 0usize;
    let mut num = 0usize;
    let mut parts = 0usize;
    for i in 0..s.len() {
        let c = s[i];
        let alnum = is_letter(c) || is_digit(c);
        if c == b'@' && i > 0 && i + 1 < s.len() {
            let prev = s[i - 1];
            let next = s[i + 1];
            let prev_ok = is_letter(prev)
                || is_digit(prev)
                || matches!(prev, b'.' | b'_' | b'%' | b'+' | b'-');
            let next_ok = is_letter(next) || is_digit(next);
            if prev_ok && next_ok {
                return true;
            }
        }
        if alnum {
            word += 1;
            digits += usize::from(is_digit(c));
        } else {
            word = 0;
            digits = 0;
        }
        if word >= 32 && digits > 0 && digits < word {
            return true;
        }
        if is_digit(c) {
            if num == 0 {
                parts += 1;
            }
            num += 1;
            if num > 3 {
                parts = 0;
            }
            let next = s.get(i + 1).copied().unwrap_or(0);
            let next2 = s.get(i + 2).copied().unwrap_or(0);
            if parts == 4
                && !is_digit(next)
                && !(next == b'.' && is_digit(next2))
                && !(num == 1 && c == b'0')
            {
                return true;
            }
        } else {
            if c != b'.' || num == 0 {
                parts = 0;
            }
            num = 0;
        }
    }
    false
}

fn is_name(s: &[u8]) -> bool {
    let mut space = false;
    for &c in s {
        if NOT_NAME_PUNCT.contains(&c) {
            return false;
        }
        space |= c == b' ';
    }
    s.len() < if space { 24 } else { 16 }
}

fn read_u64(read: &mut impl FnMut(u64, &mut [u8]) -> bool, at: u64) -> Option<u64> {
    let mut b = [0u8; 8];
    if !read(at, &mut b) {
        return None;
    }
    Some(u64::from_le_bytes(b))
}

fn game_stack(
    read: &mut impl FnMut(u64, &mut [u8]) -> bool,
    code: &impl Fn(u64) -> bool,
    block: &impl Fn(u64) -> bool,
    pc: u64,
    mut fp: u64,
    sp: u64,
) -> (u64, u64) {
    let mut lo = if code(pc) { sp } else { 0 };
    let mut hi = 0u64;
    for _ in 0..64 {
        if fp == 0 || (fp & 7) != 0 {
            break;
        }
        let mut raw = [0u8; 16];
        if !read(fp, &mut raw) {
            break;
        }
        let w0 = u64::from_le_bytes([
            raw[0], raw[1], raw[2], raw[3], raw[4], raw[5], raw[6], raw[7],
        ]);
        let w1 = u64::from_le_bytes([
            raw[8], raw[9], raw[10], raw[11], raw[12], raw[13], raw[14], raw[15],
        ]);
        if code(w1) {
            if lo == 0 {
                lo = fp.saturating_add(16);
            }
            hi = w0;
        } else if hi != 0 {
            break;
        }
        if w0 == fp {
            break;
        }
        fp = w0;
    }
    if lo == 0 {
        lo = sp;
    }
    if hi <= lo || hi - lo > (1 << 20) {
        hi = if block(lo) {
            lo.saturating_add(CT_STACK as u64)
        } else {
            lo
        };
    }
    (lo, hi)
}

fn fmt_reg(buf: &mut [u8; 32], idx: usize, off: Option<u32>) -> &str {
    let mut o = Out::new(buf);
    if let Some(k) = off {
        o.push_str("[x");
        o.push_dec(idx as u64);
        o.push_byte(b'+');
        o.push_hex(u64::from(k));
        o.push_byte(b']');
    } else {
        o.push_byte(b'x');
        o.push_dec(idx as u64);
    }
    let len = o.len;
    core::str::from_utf8(&buf[..len]).unwrap_or("")
}

#[allow(clippy::too_many_arguments)]
pub fn collect_crash_text(
    st: &mut CtState,
    read: &mut impl FnMut(u64, &mut [u8]) -> bool,
    code: impl Fn(u64) -> bool,
    block: impl Fn(u64) -> bool,
    x: &[u64; 29],
    pc: u64,
    fp: u64,
    sp: u64,
    out_buf: &mut [u8],
) -> usize {
    st.nlines = 0;
    let mut out = Out::new(out_buf);
    let (lo, mut hi) = game_stack(read, &code, &block, pc, fp, sp);
    let is_game = |a: u64| -> bool {
        (0x1_0000_0000..(1u64 << 48)).contains(&a) && (block(a) || code(a) || (a >= lo && a < hi))
    };

    let mut label = [0u8; 32];
    for (i, &val) in x.iter().enumerate() {
        if is_game(val) {
            let from = fmt_reg(&mut label, i, None);
            st.scan_at(read, &mut out, from, val, 64);
        }
    }
    for (i, &val) in x.iter().enumerate() {
        if !is_game(val) || (val & 7) != 0 {
            continue;
        }
        let mut k = 0u32;
        while k < 48 {
            let Some(w) = read_u64(read, val.saturating_add(u64::from(k))) else {
                break;
            };
            if is_game(w) {
                let from = fmt_reg(&mut label, i, Some(k));
                st.scan_at(read, &mut out, from, w, 24);
            }
            k += 8;
        }
    }

    if hi - lo > CT_STACK as u64 {
        hi = lo + CT_STACK as u64;
    }
    if hi == lo || !st.load(read, lo, CT_BACK, (hi - lo) as usize + CT_BACK) {
        return out.len;
    }
    let mut best = [Run::default(); CT_STACK_LINES];
    let mut n = 0usize;
    let base = (lo - st.at) as usize;
    let to = base + (hi - lo) as usize;
    for step in [1usize, 2] {
        let mut i = base;
        while let Some(r) = st.next_run(&mut i, to, step) {
            if !st.wanted(r, 16) {
                continue;
            }
            let rlen = (r.e - r.s) / r.step;
            if n == CT_STACK_LINES {
                let mut k = 0;
                for j in 1..n {
                    if (best[j].e - best[j].s) / best[j].step
                        < (best[k].e - best[k].s) / best[k].step
                    {
                        k = j;
                    }
                }
                if rlen <= (best[k].e - best[k].s) / best[k].step {
                    continue;
                }
                n -= 1;
                for m in k..n {
                    best[m] = best[m + 1];
                }
            }
            let mut ins = n;
            n += 1;
            while ins > 0 && best[ins - 1].s > r.s {
                best[ins] = best[ins - 1];
                ins -= 1;
            }
            best[ins] = r;
        }
    }
    let host = lo.wrapping_sub(sp) > (1 << 20);
    let from = if host { "stack" } else { "sp" };
    let origin = if host { lo } else { sp };
    for &r in &best[..n] {
        st.emit_run(&mut out, from, origin, r);
    }
    out.len
}

struct SyncState(UnsafeCell<CtState>);
// SAFETY: called only from crash.c's crash_gate-serialized signal handler.
unsafe impl Sync for SyncState {}

static CT_GLOBAL: SyncState = SyncState(UnsafeCell::new(CtState::new()));

/// Writes `[dm] crash text: ...` lines into `out[..cap]` from guest memory only and returns
/// the number of bytes written.
///
/// # Safety
/// Must be called while serialized by `crash_gate`; `x` must hold 29 readable words and `out`
/// must be writable for `cap` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pn_hz_crash_text(
    read: Option<unsafe extern "C" fn(at: u64, to: *mut c_void, n: usize) -> c_int>,
    code: Option<unsafe extern "C" fn(at: u64) -> c_int>,
    block: Option<unsafe extern "C" fn(at: u64) -> c_int>,
    x: *const u64,
    pc: u64,
    fp: u64,
    sp: u64,
    out: *mut c_char,
    cap: usize,
) -> usize {
    let (Some(read_fn), Some(code_fn), Some(block_fn)) = (read, code, block) else {
        return 0;
    };
    if x.is_null() || out.is_null() || cap == 0 {
        return 0;
    }
    let regs = unsafe { &*(x as *const [u64; 29]) };
    let out_slice = unsafe { core::slice::from_raw_parts_mut(out.cast::<u8>(), cap) };
    let st = unsafe { &mut *CT_GLOBAL.0.get() };
    let mut rd = |at: u64, dst: &mut [u8]| -> bool {
        unsafe { read_fn(at, dst.as_mut_ptr().cast::<c_void>(), dst.len()) == 0 }
    };
    collect_crash_text(
        st,
        &mut rd,
        |a| unsafe { code_fn(a) != 0 },
        |a| unsafe { block_fn(a) != 0 },
        regs,
        pc,
        fp,
        sp,
        out_slice,
    )
}

/// Classifies the instruction word at `pc` on `SIGILL` or `SIGTRAP` (ported from upstream
/// `crash_insn.h`). The first word before `:` is the `fault=` value used by `packer/errors.tsv`.
pub fn crash_insn_says(w: u32, before: u32, back: bool) -> Option<&'static str> {
    // 0xe7ffdefe is the compiler trap word (unallocated in A64); BRK #imm except the rewriter's
    // own #0x18 (0xd4200300, site_br_tab in patch_nso.py) is also a compiler trap.
    if w == 0xE7FF_DEFE || ((w & 0xFFE0_001F) == 0xD420_0000 && w != 0xD420_0300) {
        return Some("trap: the code stops itself here");
    }
    if w > 0xFFFF {
        return None;
    }
    // UDF #0..#0xffff right after a BL/BLR that returned marks unreachable code after a noreturn call.
    let call = (before >> 26) == 0x25 || (before & 0xFFFF_FC1F) == 0xD63F_0000;
    if back && call {
        Some("trap: the code ends with the call before it, which should not have returned")
    } else {
        Some("nocode: a zero or a data word, no instruction")
    }
}

/// Formats `[dm] crash instruction: 0x<word>` (with optional classification) into `out[..cap]`
/// and returns the number of bytes written. Zero allocations and signal-handler safe.
///
/// # Safety
/// `out` must be writable for `cap` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pn_hz_crash_insn(
    w: u32,
    before: u32,
    back: c_int,
    out: *mut c_char,
    cap: usize,
) -> usize {
    if out.is_null() || cap == 0 {
        return 0;
    }
    let slice = unsafe { core::slice::from_raw_parts_mut(out.cast::<u8>(), cap) };
    let mut o = Out::new(slice);
    o.push_str("[dm] crash instruction: ");
    o.push_hex32_padded(w);
    if let Some(says) = crash_insn_says(w, before, back != 0) {
        o.push_str(" (");
        o.push_str(says);
        o.push_byte(b')');
    }
    o.push_byte(b'\n');
    o.len
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAIN: u64 = 0x40_8000_0000;
    const HEAP: u64 = 0x40_1600_0000;
    const SP: u64 = 0x40_e3ed_3a90;
    const IN_MAIN: u64 = MAIN + 0x1f_a294;
    const UE: &str = r"LowLevelFatalError [File:D:\build\Engine\Source\Runtime\Core\Private\Object.cpp] [Line: 218] Could not find SuperStruct to create PlayerPawn";

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Kind {
        Code,
        Block,
        Stack,
    }

    struct Case {
        x: [u64; 29],
        pc: u64,
        fp: u64,
        sp: u64,
        mem: Vec<(u64, Vec<u8>, Kind)>,
        reads: usize,
    }

    impl Case {
        fn new(pc: u64, sp: u64) -> Self {
            Self {
                x: [0; 29],
                pc,
                fp: 0,
                sp,
                mem: vec![
                    (MAIN, vec![0; 0x20_0000], Kind::Code),
                    (HEAP, vec![0; 0x1_0000], Kind::Block),
                    (sp & !4095, vec![0; 0x8000], Kind::Block),
                ],
                reads: 0,
            }
        }
        fn put(&mut self, at: u64, data: &[u8]) -> u64 {
            for (base, b, _) in &mut self.mem {
                if at >= *base && at - *base < b.len() as u64 {
                    let o = (at - *base) as usize;
                    b[o..o + data.len()].copy_from_slice(data);
                    return at;
                }
            }
            panic!("unmapped put at {at:#x}");
        }
        fn stack(&mut self, off: i64, data: &[u8]) -> u64 {
            let at = (self.sp as i64 + off) as u64;
            self.put(at, data)
        }
        fn run(&mut self) -> Vec<String> {
            let mut st = CtState::new();
            let mut out = vec![0u8; 4096];
            let mem = &self.mem;
            let mut reads = 0usize;
            let mut rd = |at: u64, dst: &mut [u8]| -> bool {
                reads += 1;
                if dst.len() > 16 && ((at & 4095) as usize) + dst.len() > 4096 {
                    panic!(
                        "long read across page boundary: at={at:#x} len={}",
                        dst.len()
                    );
                }
                for (base, b, kind) in mem {
                    if at >= *base && at - *base < b.len() as u64 {
                        let o = (at - *base) as usize;
                        if o + dst.len() > b.len() {
                            return false;
                        }
                        if *kind == Kind::Stack {
                            // Host stack frames may be read to walk back to the game's stack.
                        }
                        dst.copy_from_slice(&b[o..o + dst.len()]);
                        return true;
                    }
                }
                false
            };
            let has = |a: u64, k: Kind| -> bool {
                mem.iter()
                    .any(|(b, d, kind)| *kind == k && a >= *b && a - *b < d.len() as u64)
            };
            let n = collect_crash_text(
                &mut st,
                &mut rd,
                |a| has(a, Kind::Code),
                |a| has(a, Kind::Block),
                &self.x,
                self.pc,
                self.fp,
                self.sp,
                &mut out,
            );
            self.reads = reads;
            let s = String::from_utf8(out[..n].to_vec()).unwrap();
            s.lines()
                .map(|l| {
                    assert!(l.starts_with("[dm] crash text: "), "bad prefix: {l}");
                    l.strip_prefix("[dm] crash text: ").unwrap().to_string()
                })
                .collect()
        }
    }

    fn u16le(s: &str) -> Vec<u8> {
        s.encode_utf16().flat_map(|u| u.to_le_bytes()).collect()
    }
    fn words(ws: &[u64]) -> Vec<u8> {
        ws.iter().flat_map(|w| w.to_le_bytes()).collect()
    }

    #[test]
    fn unreal_utf16_and_unity_ascii() {
        let mut c = Case::new(IN_MAIN, SP);
        let mut data = words(&[SP + 0x700, SP + 0x5c0, SP + 0x540, 0xffff_ff80_ffff_ffd0]);
        data.extend(u16le(&format!("{UE}\n")));
        data.extend([0, 0]);
        let at = c.stack(0x218, &data);
        c.x[27] = at;
        c.x[23] = at;
        assert_eq!(c.run(), vec![format!("x23+0x20: {UE}")]);

        let mut c = Case::new(IN_MAIN, SP);
        let mut data = words(&[HEAP + 0x9000, 3, HEAP + 0x9100, 0x1482, 0]);
        data.extend(b"UnityEngine.AddressableAssets.InvalidKeyException: no asset for the key\0");
        c.x[25] = c.put(HEAP + 0x5a8, &data);
        assert_eq!(
            c.run(),
            vec![
                "x25+0x28: UnityEngine.AddressableAssets.InvalidKeyException: no asset for the key"
            ]
        );
    }

    #[test]
    fn indirect_name_and_csharp_string() {
        let mut c = Case::new(IN_MAIN, SP);
        let name = "pm0899_00_00_battle.trm";
        c.x[21] = c.put(
            HEAP + 0x40,
            &words(&[
                HEAP + 0x9000,
                0xdda3_7fc4_834e_c5c5,
                HEAP + 0xddc5,
                0x17,
                HEAP + 0xc780,
                MAIN + 0x38_3000,
            ]),
        );
        c.put(HEAP + 0xddc5, name.as_bytes());
        assert_eq!(c.run(), vec![format!("[x21+0x10]: {name}")]);

        let mut c = Case::new(IN_MAIN, SP);
        let text = "Object reference not set to an instance";
        c.x[0] = c.put(HEAP + 0x40, &words(&[MAIN + 0x100, 0, HEAP + 0x800]));
        let mut obj = words(&[MAIN + 0x200, 0]);
        obj.extend((text.len() as u32).to_le_bytes());
        obj.extend(u16le(text));
        c.put(HEAP + 0x800, &obj);
        assert_eq!(c.run(), vec![format!("[x0+0x10]+0x14: {text}")]);
    }

    #[test]
    fn rust_text_odd_utf16_and_stack_only() {
        let mut c = Case::new(IN_MAIN, SP);
        c.x[12] = c.put(
            MAIN + 0x5000,
            b"library version 1.31.0\nLocation:\n    src/logger/tcp.rs:19:66",
        ) + 16;
        assert_eq!(
            c.run(),
            vec!["x12-0x10: library version 1.31.0 Location: src/logger/tcp.rs:19:66"]
        );

        let mut c = Case::new(IN_MAIN, SP);
        let text = "the level could not be loaded, ".repeat(12);
        let at = c.put(HEAP + 0x100, &u16le(&text));
        for odd in [0u64, 1] {
            c.x[9] = at + 2 * 31 + odd;
            let start = 31 + odd as usize;
            let want: String = text[start..start + 200].trim_end().to_string();
            let prefix = if odd != 0 { "+0x1" } else { "" };
            assert_eq!(c.run(), vec![format!("x9{prefix}: {want}...")]);
        }

        let mut c = Case::new(IN_MAIN, SP);
        c.stack(0x1230, b"Assertion failed: index < Count (Array.h:77)\0");
        assert_eq!(
            c.run(),
            vec!["sp+0x1230: Assertion failed: index < Count (Array.h:77)"]
        );
    }

    #[test]
    fn filters_private_and_names_allows_versions() {
        let privates = [
            "/storage/emulated/0/Android/data/dev.peanuts/files/foo",
            "user@example.com failed",
            "connect 203.0.113.42 failed",
            "bearer abcdefghijklmnop",
            "token abcdef0123456789abcdef0123456789",
            "Somebody",
            "Player One",
            "[dm] CRASH sig=6",
        ];
        for text in privates {
            for wide in [false, true] {
                let mut c = Case::new(IN_MAIN, SP);
                let b = if wide {
                    u16le(text)
                } else {
                    text.as_bytes().to_vec()
                };
                c.x[8] = c.put(HEAP + 0x100, &b);
                assert!(c.run().is_empty(), "leaked {text:?} wide={wide}");
            }
        }
        let ver = "Could not load file or assembly 'Game.Core, Version=4.0.0.0, Culture=neutral, PublicKeyToken=b77a5c561934e089'";
        let mut c = Case::new(IN_MAIN, SP);
        c.x[8] = c.put(HEAP + 0x100, ver.as_bytes());
        assert_eq!(c.run(), vec![format!("x8: {ver}")]);
    }

    #[test]
    fn caps_bounds_and_frame_loops() {
        let mut c = Case::new(IN_MAIN, SP);
        for i in 0..29usize {
            let s = format!(
                "message number {i}: {}",
                "something is wrong here ".repeat(12)
            );
            c.x[i] = c.put(HEAP + 0x200 * i as u64, s.as_bytes());
        }
        for i in 0..20usize {
            let n = 20 + 7 * i;
            let s = format!("stack text {i:02}, {}", "abcd ".repeat(60));
            c.stack(0x100 + 0x200 * i as i64, &s.as_bytes()[..n]);
        }
        let out = c.run();
        assert_eq!(out.len(), 10);
        assert!(out[0].starts_with("x0: ") && out[0].ends_with("..."));
        assert!(out[6].starts_with("sp+") && out[6].contains("stack text 16"));
        assert!(out[9].contains("stack text 19"));

        let mut c = Case::new(IN_MAIN, SP);
        c.fp = c.stack(0x100, &words(&[SP + 0x200, IN_MAIN]));
        c.stack(0x200, &words(&[SP + 0x100, IN_MAIN]));
        c.stack(0x180, b"The game says why it stops\0");
        assert!(c.run().len() <= 1);
        assert!(c.reads < 100);
    }

    #[test]
    fn skips_host_frames_on_bigstack() {
        let host = 0x7b_0000_1000u64;
        let game = SP + 0x800;
        let mut c = Case::new(0x7b_8000_0000, host);
        c.mem[2] = (SP & !4095, vec![0; 0x8000], Kind::Block);
        c.mem.push((host & !4095, vec![0; 0x4000], Kind::Stack));
        c.fp = c.put(host + 0x40, &words(&[host + 0x100, 0x7b_8000_0100]));
        c.put(
            host + 0x60,
            b"a text the host was working on at that time\0",
        );
        c.put(host + 0x100, &words(&[game, 0x7b_8000_0200]));
        c.put(game, &words(&[game + 0x200, IN_MAIN]));
        c.put(game + 0x100, b"game message right behind the call\0");
        assert_eq!(
            c.run(),
            vec!["stack+0xf0: game message right behind the call"]
        );
    }

    #[test]
    fn classifies_crash_instruction_words() {
        const BL: u32 = 0x9400_0400;
        const BLR_X8: u32 = 0xD63F_0100;
        const NOP: u32 = 0xD503_201F;
        let brk = |imm: u32| 0xD420_0000u32 | (imm << 5);
        let fmt = |w: u32, before: u32, back: bool| {
            let mut buf = [0i8; 160];
            let n = unsafe {
                pn_hz_crash_insn(w, before, c_int::from(back), buf.as_mut_ptr(), buf.len())
            };
            let bytes: Vec<u8> = buf[..n].iter().map(|&b| b as u8).collect();
            String::from_utf8(bytes).unwrap()
        };
        for (name, w, before, back, fault) in [
            ("compiler trap word", 0xE7FF_DEFE, 0, false, Some("trap")),
            (
                "compiler trap after call",
                0xE7FF_DEFE,
                BL,
                true,
                Some("trap"),
            ),
            ("brk #0", brk(0), NOP, false, Some("trap")),
            ("brk #1", brk(1), NOP, false, Some("trap")),
            ("brk #1000", brk(1000), BL, true, Some("trap")),
            ("brk #0xffff", brk(0xFFFF), NOP, false, Some("trap")),
            ("udf after bl returned", 0, BL, true, Some("trap")),
            ("udf after blr returned", 0, BLR_X8, true, Some("trap")),
            ("udf after bl not returned", 0, BL, false, Some("nocode")),
            ("udf returned without call", 0, 0, true, Some("nocode")),
            ("zero word", 0, 0, false, Some("nocode")),
            ("small data word", 0x1004, 3, false, Some("nocode")),
            ("udf #0xffff", 0xFFFF, NOP, false, Some("nocode")),
            ("first past udf", 0x10000, NOP, false, None),
            ("rewriter brk #0x18", brk(0x18), NOP, false, None),
            ("LSE ldadd", 0xB821_0020, NOP, false, None),
            ("SVE ptrue", 0x2518_E3E0, NOP, false, None),
            ("retab", 0xD65F_0FFF, NOP, false, None),
            ("pacga", 0x9AC0_3000, NOP, false, None),
            ("hlt #0", 0xD440_0000, NOP, false, None),
            ("svc #0", 0xD400_0001, NOP, false, None),
            ("ret", 0xD65F_03C0, BL, true, None),
        ] {
            let line = fmt(w, before, back);
            let want_prefix = match fault {
                Some(f) => format!("[dm] crash instruction: 0x{w:08x} ({f}: "),
                None => format!("[dm] crash instruction: 0x{w:08x}\n"),
            };
            assert!(
                line.starts_with(&want_prefix),
                "{name}: got {line:?}, want prefix {want_prefix:?}"
            );
        }
    }
}
