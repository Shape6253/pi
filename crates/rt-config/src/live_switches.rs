// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 davdxpx

//! The switches live control's `env KEY=VALUE` lines set (`vka_ctl.c`, TESTING.md "Live control"): what the control thread queues,
//! and the table the replay reads before the process environment.
//!
//! The process environment is never changed while the game runs: bionic's `setenv` of a new name frees the `environ` array, and
//! `unsetenv` moves its entries down, while the present, draw and game threads walk it in `getenv` every frame. So a switch read
//! with `getenv` takes the line at the next start.

use crate::env_store::raw;
use std::ffi::{CStr, CString, c_char};
use std::sync::{Mutex, MutexGuard, PoisonError};

/// The most switches set live, and the most lines queued for one frame.
pub const PN_LIVE_SWITCHES: usize = 64;
const KEY_BYTES: usize = 64;
const VALUE_BYTES: usize = 256;

/// A line [`pn_live_switches_apply`] took from the queue.
#[repr(C)]
pub struct PnLiveSwitchLine {
    pub key: [c_char; 64],
    /// Empty: the line cleared the switch.
    pub val: [c_char; 256],
    /// False: dropped, [`PN_LIVE_SWITCHES`] others are set already.
    pub applied: bool,
}

const _: () = assert!(size_of::<PnLiveSwitchLine>() == KEY_BYTES + VALUE_BYTES + 1);

impl PnLiveSwitchLine {
    fn new(key: &CStr, value: &CStr, applied: bool) -> Self {
        let mut line = Self {
            key: [0; _],
            val: [0; _],
            applied,
        };
        line.key
            .iter_mut()
            .zip(key.to_bytes())
            .for_each(|(to, &from)| *to = from as c_char);
        line.val
            .iter_mut()
            .zip(value.to_bytes())
            .for_each(|(to, &from)| *to = from as c_char);
        line
    }
}

/// Up to [`PN_LIVE_SWITCHES`] keys, each once, with their values.
struct Lines(Vec<(CString, CString)>);

impl Lines {
    /// False: full, and `key` is not in it.
    fn put(&mut self, key: &CStr, value: &CStr) -> bool {
        if let Some(line) = self.0.iter_mut().find(|line| line.0.as_c_str() == key) {
            line.1 = value.to_owned();
        } else if self.0.len() < PN_LIVE_SWITCHES {
            self.0.push((key.to_owned(), value.to_owned()));
        } else {
            return false;
        }
        true
    }
}

struct Switches {
    set: Lines,
    queued: Lines,
}

impl Switches {
    const fn new() -> Self {
        Self {
            set: Lines(Vec::new()),
            queued: Lines(Vec::new()),
        }
    }

    /// The live value, else the one `start` gives; `None` when that is unset or empty.
    fn get<'a>(
        &'a self,
        key: &CStr,
        start: impl FnOnce(&CStr) -> Option<&'static CStr>,
    ) -> Option<&'a CStr> {
        let live = self.set.0.iter().find(|line| line.0.as_c_str() == key);
        live.map_or_else(|| start(key), |line| Some(&line.1))
            .filter(|value| !value.is_empty())
    }

    /// The queued lines in their order, each with whether the table took it.
    fn apply(&mut self) -> impl Iterator<Item = (CString, CString, bool)> {
        let set = &mut self.set;
        self.queued.0.drain(..).map(|(key, value)| {
            let applied = set.put(&key, &value);
            (key, value, applied)
        })
    }

    /// Every switch set live, in the order they were first set: ` KEY=VALUE`, or `(unset)` for a cleared one.
    fn text(&self) -> Vec<u8> {
        let mut text = Vec::new();
        for (key, value) in &self.set.0 {
            let value = if value.is_empty() { c"(unset)" } else { value };
            for part in [b" ", key.to_bytes(), b"=", value.to_bytes()] {
                text.extend_from_slice(part);
            }
        }
        text
    }
}

static SWITCHES: Mutex<Switches> = Mutex::new(Switches::new());

fn switches() -> MutexGuard<'static, Switches> {
    SWITCHES.lock().unwrap_or_else(PoisonError::into_inner)
}

/// `text` into the `n` bytes at `out`, cut to fit, with a NUL.
///
/// # Safety
///
/// `out` must be valid for writes of `n` bytes.
unsafe fn copy(text: &[u8], out: *mut c_char, n: usize) {
    if n > 0 {
        let len = text.len().min(n - 1);
        // SAFETY: the caller's; `len` is less than `n` and at most the text's length.
        unsafe {
            out.copy_from_nonoverlapping(text.as_ptr().cast(), len);
            out.add(len).write(0);
        }
    }
}

/// A switch as live control sees it: the value a line set, else the process environment's. True: set and not empty, and `out`
/// holds it, cut to `n` bytes with its NUL.
///
/// # Safety
///
/// `key` must be a NUL-terminated string and `out` valid for writes of `n` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pn_live_switch_get(
    key: *const c_char,
    out: *mut c_char,
    n: usize,
) -> bool {
    // SAFETY: the caller's.
    let key = unsafe { CStr::from_ptr(key) };
    let switches = switches();
    let value = switches.get(key, raw);
    if let Some(value) = value {
        // SAFETY: the caller's.
        unsafe { copy(value.to_bytes(), out, n) };
    }
    value.is_some()
}

/// Queues a line for the next [`pn_live_switches_apply`], in place of one queued for the same key. 1: queued, 0: dropped,
/// [`PN_LIVE_SWITCHES`] other keys are queued already, -1: the key is empty, or it or the value is too long.
///
/// # Safety
///
/// `key` and `val` must be NUL-terminated strings.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pn_live_switch_queue(key: *const c_char, val: *const c_char) -> i32 {
    // SAFETY: the caller's.
    let (key, value) = unsafe { (CStr::from_ptr(key), CStr::from_ptr(val)) };
    if key.is_empty() || key.count_bytes() >= KEY_BYTES || value.count_bytes() >= VALUE_BYTES {
        return -1;
    }
    i32::from(switches().queued.put(key, value))
}

/// Takes the queued lines into the table, and nowhere else. `out` gets them in their order; returns how many.
///
/// # Safety
///
/// `out` must be valid for writes of [`PN_LIVE_SWITCHES`] lines.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pn_live_switches_apply(out: *mut PnLiveSwitchLine) -> usize {
    let mut n = 0;
    for (key, value, applied) in switches().apply() {
        // SAFETY: the caller's; the queue holds at most PN_LIVE_SWITCHES lines.
        unsafe {
            out.add(n)
                .write(PnLiveSwitchLine::new(&key, &value, applied))
        };
        n += 1;
    }
    n
}

/// The switches set live for the log, ` KEY=VALUE` each, cut to `n` bytes with their NUL. False, and an empty text: none is.
///
/// # Safety
///
/// `out` must be valid for writes of `n` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pn_live_switches_text(out: *mut c_char, n: usize) -> bool {
    let text = switches().text();
    // SAFETY: the caller's.
    unsafe { copy(&text, out, n) };
    !text.is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(switches: &Switches, key: &CStr) -> Option<String> {
        let start = |_: &CStr| Some(c"16:9");
        switches
            .get(key, start)
            .map(|v| v.to_str().unwrap().to_owned())
    }

    #[test]
    fn a_line_counts_once_it_is_applied() {
        let mut switches = Switches::new();
        assert!(switches.queued.put(c"A", c"21:9") && switches.queued.put(c"A", c"4:3"));
        assert_eq!(read(&switches, c"A").as_deref(), Some("16:9"));
        assert_eq!(
            switches.apply().collect::<Vec<_>>(),
            [(c"A".to_owned(), c"4:3".to_owned(), true)]
        );
        assert_eq!(read(&switches, c"A").as_deref(), Some("4:3"));
        assert_eq!(switches.apply().count(), 0);
    }

    #[test]
    fn a_cleared_switch_is_unset_whatever_the_start_had() {
        let mut switches = Switches::new();
        assert!(switches.queued.put(c"A", c""));
        assert_eq!(switches.apply().count(), 1);
        assert_eq!(read(&switches, c"A"), None);
        assert_eq!(switches.get(c"B", |_| Some(c"")), None);
        assert!(switches.queued.put(c"B", c"2"));
        assert_eq!(switches.apply().count(), 1);
        assert_eq!(switches.text(), b" A=(unset) B=2");
    }

    #[test]
    fn a_full_table_drops_new_keys_only() {
        let mut switches = Switches::new();
        let key = |i: usize| CString::new(format!("K{i}")).unwrap();
        assert!((0..PN_LIVE_SWITCHES).all(|i| switches.queued.put(&key(i), c"1")));
        assert!(!switches.queued.put(c"NEW", c"1"));
        assert!(switches.apply().all(|line| line.2));
        assert!(switches.queued.put(c"NEW", c"1") && switches.queued.put(&key(3), c"2"));
        assert_eq!(
            switches.apply().map(|line| line.2).collect::<Vec<_>>(),
            [false, true]
        );
        assert_eq!(read(&switches, &key(3)).as_deref(), Some("2"));
        assert_eq!(read(&switches, c"NEW").as_deref(), Some("16:9"));
    }
}
