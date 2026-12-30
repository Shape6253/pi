// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 davdxpx
//! The section maps of an NCA (nca.rs): an update's relocation and subsection tables (BKTR), a sparse section's table (laid out as a relocation table) and
//! a compressed section's. Only `core`, no allocation and nothing that can panic: tests/test_nx_maps_old_c.py links it without the standard library. The
//! bytes come from a file nobody has checked.
//!
//! Each table is a bucket tree of 16 KiB nodes. The root: how many entry sets @4, where the last entry ends @8. Then the sets: how many entries @4,
//! where the set's last entry ends @8, the entries from @0x10.

const NODE: usize = 0x4000;
const HEAD: usize = 0x10;
/// The most entries a set of a compressed section's table holds
const COMPS: usize = (NODE - HEAD) / 0x18;

/// A range of virtual offsets [virt, end) read from phys of a storage (patch: 0 the base or the body, else the patch or zeros)
#[repr(C)]
#[derive(Clone, Debug, Default)]
pub struct Reloc {
    pub virt: u64,
    pub phys: u64,
    pub end: u64,
    pub patch: u32,
    /// its place in the table: entries of one offset keep their order
    pub seq: u32,
}

/// A range of a patch's own data [off, end) and the counter half it is encrypted with
#[repr(C)]
#[derive(Clone, Debug, Default)]
pub struct Subsec {
    pub off: u64,
    pub end: u64,
    pub ctr_val: u32,
}

/// A range of the decompressed bytes [virt, end) and what it is made of
#[repr(C)]
#[derive(Clone, Debug, Default)]
pub struct CompEntry {
    pub virt: u64,
    pub end: u64,
    pub phys: u64,
    pub psize: u32,
    /// 0 stored, 1 zeros, 3 LZ4
    pub kind: u8,
}

/// What is wrong with a table: its root, the entry set or the (sorted) entry of that index
#[derive(Debug, PartialEq)]
pub enum Bad {
    Root,
    Set(usize),
    Entry(usize),
}

#[inline(always)]
fn u32le<const N: usize>(b: &[u8; N], o: usize) -> u32 {
    u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
}

#[inline(always)]
fn u64le<const N: usize>(b: &[u8; N], o: usize) -> u64 {
    u32le(b, o) as u64 | (u32le(b, o + 4) as u64) << 32
}

fn arrays<const N: usize>(b: &[u8]) -> impl Iterator<Item = &[u8; N]> {
    b.chunks_exact(N).filter_map(|c| c.first_chunk())
}

/// The root's entry sets; None: it has none, or more than the table's bytes hold
fn sets(tb: &[u8]) -> Option<impl Iterator<Item = &[u8; NODE]>> {
    let n = u32le(tb.first_chunk::<NODE>()?, 4) as usize;
    let b = tb.get(NODE..)?.get(..n.checked_mul(NODE)?)?;
    (n != 0).then(|| arrays(b))
}

/// A set's entries of N bytes
fn entries<const N: usize>(set: &[u8; NODE]) -> impl Iterator<Item = &[u8; N]> {
    let n = u32le(set, 4) as usize;
    arrays(set.get(HEAD..).unwrap_or_default()).take(n)
}

/// How many entries a relocation, sparse or subsection table has, no set more than `per`
pub fn count(tb: &[u8], per: usize) -> Result<usize, Bad> {
    let mut n = 0;
    for (i, set) in sets(tb).ok_or(Bad::Root)?.enumerate() {
        let k = u32le(set, 4) as usize;
        if k > per {
            return Err(Bad::Set(i));
        }
        n += k;
    }
    Ok(n)
}

/// A relocation or sparse table's entries, as many as `count` found, sorted, none reaching into the next; the last ends where the root says
pub fn relocs(tb: &[u8], out: &mut [Reloc]) {
    let (Some(sets), Some(root)) = (sets(tb), tb.first_chunk::<NODE>()) else {
        return;
    };
    let mut to = (0..).zip(out.iter_mut());
    for set in sets {
        let mut from = entries::<0x14>(set).peekable();
        while let Some(e) = from.next() {
            let Some((seq, x)) = to.next() else { break };
            *x = Reloc {
                virt: u64le(e, 0),
                phys: u64le(e, 8),
                end: from.peek().map_or(u64le(set, 8), |next| u64le(next, 0)),
                patch: u32le(e, 16),
                seq,
            };
        }
    }
    sort(out, |x| (x.virt, x.seq as u64));
    let mut next = None;
    for x in out.iter_mut().rev() {
        x.end = next.map_or(u64le(root, 8), |v| x.end.min(v));
        next = Some(x.virt);
    }
}

/// A subsection table's entries, one more than `count` found: from `data_end`, where the patch's data ends, the tables lie up to the section's end `size`
/// with the section's own counter `ctr_val` (hactool's sentinel)
pub fn subsecs(tb: &[u8], out: &mut [Subsec], data_end: u64, ctr_val: u32, size: u64) {
    let Some((tables, data)) = out.split_last_mut() else {
        return;
    };
    // `end` is its place in the table, until they are sorted
    let last = data.len() as u64;
    let from = sets(tb).into_iter().flatten().flat_map(entries::<0x10>);
    for ((end, x), e) in (0..).zip(data).zip(from) {
        *x = Subsec {
            off: u64le(e, 0),
            end,
            ctr_val: u32le(e, 0xC),
        };
    }
    *tables = Subsec {
        off: data_end,
        end: last,
        ctr_val,
    };
    sort(out, |x| (x.off, x.end));
    let mut next = None;
    for x in out.iter_mut().rev() {
        // an entry past the tables' start, in a damaged table, holds nothing
        x.end = next.unwrap_or(if x.end == last { size } else { 0 });
        next = Some(x.off);
    }
}

/// How many L2 nodes a bucket tree of `sets` entry sets has between the root and the sets
/// (Atmosphere's `BucketTree::GetNodeL2Count`). Returns `Some(0)` when the root names every set
/// directly, or `None` when more than two levels would be needed.
pub fn l2_count(sets: usize) -> Option<usize> {
    const FAN: usize = (NODE - HEAD) / 8;
    if sets <= FAN {
        return Some(0);
    }
    let rough = sets.div_ceil(FAN);
    if rough > FAN {
        return None;
    }
    Some(sets.checked_sub(FAN - (rough - 1))?.div_ceil(FAN))
}

/// A compressed section's entries into `out`, which has room for the count its header gives: sorted, each ending where the next begins. `tb` is the root,
/// any L2 nodes, and the sets that count needs; `table_off` is where the table lies, after the data. How many were read
pub fn comps(tb: &[u8], out: &mut [CompEntry], table_off: u64) -> Result<usize, Bad> {
    let sets = out.len().div_ceil(COMPS);
    let l2 = l2_count(sets).ok_or(Bad::Root)?;
    if sets != 0 {
        let nodes = 1usize
            .checked_add(l2)
            .and_then(|x| x.checked_add(sets))
            .and_then(|x| x.checked_mul(NODE))
            .ok_or(Bad::Root)?;
        if tb.len() < nodes {
            return Err(Bad::Root);
        }
    }
    let total = u64le(tb.first_chunk::<NODE>().ok_or(Bad::Root)?, 8);
    let mut n = 0;
    for (i, set) in arrays::<NODE>(tb).skip(1 + l2).enumerate() {
        let to = out.get_mut(n..).unwrap_or_default();
        let k = to.len().min(COMPS);
        if u32le(set, 4) as usize != k {
            return Err(Bad::Set(i));
        }
        for (x, e) in to.iter_mut().zip(entries::<0x18>(set)) {
            *x = CompEntry {
                virt: u64le(e, 0),
                end: n as u64, // its place in the table, until they are sorted
                phys: u64le(e, 8),
                psize: u32le(e, 0x14),
                kind: e[0x10],
            };
            n += 1;
        }
    }
    let out = out.get_mut(..n).unwrap_or_default();
    sort(out, |x| (x.virt, x.end));
    let mut end = total;
    for x in out.iter_mut().rev() {
        x.end = end;
        end = x.virt;
    }
    let bad = |(i, x): (usize, &CompEntry)| (i == 0 && x.virt != 0) || comp_bad(x, table_off);
    match out.iter().enumerate().position(bad) {
        Some(i) => Err(Bad::Entry(i)),
        None => Ok(n),
    }
}

/// A stored entry is read in place, any size, its physical size unused (Atmosphère ignores it: the Echoes of Wisdom base has one of 766 MiB with physical
/// size -1); a zeros entry has no bytes; an LZ4 block is decompressed whole, so it is bounded, and its bytes lie before the table and are no more than
/// LZ4 can make of vs bytes (vs + vs / 255 + 16, LZ4_compressBound), so a damaged table cannot ask for gigabytes of scratch
fn comp_bad(x: &CompEntry, table_off: u64) -> bool {
    if x.end <= x.virt {
        return true;
    }
    let vs = x.end - x.virt;
    let Some(room) = table_off.checked_sub(x.phys) else {
        return x.kind != 1;
    };
    match x.kind {
        0 => vs > room,
        1 => false,
        3 => vs > 64 << 20 || x.psize as u64 > room || x.psize as u64 > vs + vs / 255 + 16,
        _ => true,
    }
}

/// The entry of `at`: the last whose start is at or before it
#[inline]
pub fn find_by_start<T>(v: &[T], at: u64, start: impl Fn(&T) -> u64) -> Option<&T> {
    v.get(v.partition_point(|x| start(x) <= at).checked_sub(1)?)
}

/// Where `size` bytes at `off` of a patched section lie in the base, when they are one unbroken run of its bytes
#[allow(dead_code)] // the importer's
pub fn to_base(r: &[Reloc], off: u64, size: u64) -> Option<u64> {
    let at = |v: u64| find_by_start(r, v, |x| x.virt).filter(|x| x.patch == 0);
    let phys = |x: &Reloc, v: u64| x.phys.wrapping_add(v.wrapping_sub(x.virt));
    let from = phys(at(off)?, off);
    let (mut cur, end) = (off, off.wrapping_add(size));
    while cur < end {
        let x = at(cur).filter(|x| cur < x.end)?;
        if phys(x, cur) != from.wrapping_add(cur.wrapping_sub(off)) {
            return None;
        }
        cur = x.end;
    }
    Some(from)
}

/// By key; no two keys are equal. A sound table is sorted already. A damaged one takes a heap sort: `core`'s own sorts can panic, and a file chooses this order
fn sort<T>(v: &mut [T], key: impl Fn(&T) -> (u64, u64)) {
    if v.is_sorted_by_key(&key) {
        return;
    }
    for at in (0..v.len() / 2).rev() {
        sift(v, at, &key);
    }
    let mut heap = v;
    while let Some((last, rest)) = heap.split_last_mut() {
        if let Some(first) = rest.first_mut() {
            core::mem::swap(first, last);
        }
        sift(rest, 0, &key);
        heap = rest;
    }
}

fn sift<T>(v: &mut [T], mut at: usize, key: &impl Fn(&T) -> (u64, u64)) {
    loop {
        let mut kid = 2 * at + 1;
        if let (Some(a), Some(b)) = (v.get(kid), v.get(kid + 1)) {
            kid += (key(a) < key(b)) as usize;
        }
        let Some((head, tail)) = v.split_at_mut_checked(kid) else {
            return;
        };
        let (Some(a), Some(b)) = (head.get_mut(at), tail.first_mut()) else {
            return;
        };
        if key(a) >= key(b) {
            return;
        }
        core::mem::swap(a, b);
        at = kid;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn l2_compression_table_roundtrip() {
        const FAN: usize = (NODE - HEAD) / 8;
        assert_eq!(l2_count(0), Some(0));
        assert_eq!(l2_count(1), Some(0));
        assert_eq!(l2_count(FAN), Some(0));
        assert_eq!(l2_count(FAN + 1), Some(1));
        assert_eq!(l2_count(3251), Some(1)); // The Witcher 3 HK (2,216,718 entries)
        assert_eq!(l2_count(2 * FAN - 1), Some(1));
        assert_eq!(l2_count(2 * FAN), Some(2));
        assert_eq!(l2_count(FAN * FAN), Some(FAN));
        assert_eq!(l2_count(FAN * FAN + 1), None);

        // Build a minimal 2047-set table (1 L2 node between root and sets).
        let sets = FAN + 1;
        let count = FAN * COMPS + 1;
        let l2 = 1usize;
        let mut tb = vec![0u8; (1 + l2 + sets) * NODE];
        tb[4..8].copy_from_slice(&(l2 as u32).to_le_bytes());
        tb[8..16].copy_from_slice(&(count as u64).to_le_bytes());
        // L2 node sits at offset NODE; fill it with a sentinel so skipping 0 nodes fails.
        tb[NODE + 4..NODE + 8].copy_from_slice(&0xdead_beefu32.to_le_bytes());
        for s in 0..sets {
            let base = (1 + l2 + s) * NODE;
            let ne = if s + 1 < sets { COMPS } else { 1 };
            tb[base..base + 4].copy_from_slice(&(s as u32).to_le_bytes());
            tb[base + 4..base + 8].copy_from_slice(&(ne as u32).to_le_bytes());
            let end_v = ((s * COMPS + ne) as u64).min(count as u64);
            tb[base + 8..base + 16].copy_from_slice(&end_v.to_le_bytes());
            for j in 0..ne {
                let idx = (s * COMPS + j) as u64;
                let r = base + HEAD + 0x18 * j;
                tb[r..r + 8].copy_from_slice(&idx.to_le_bytes());
                tb[r + 8..r + 16].copy_from_slice(&0u64.to_le_bytes());
                tb[r + 0x10] = 1; // zeros
            }
        }
        let mut out = vec![CompEntry::default(); count];
        assert_eq!(comps(&tb, &mut out, 0x10000), Ok(count));
        assert_eq!(out[0].virt, 0);
        assert_eq!(out[0].end, 1);
        assert_eq!(out[count - 1].virt, (count - 1) as u64);
        assert_eq!(out[count - 1].end, count as u64);
        // Truncated table missing the last set must fail with Bad::Root.
        assert_eq!(
            comps(&tb[..tb.len() - NODE], &mut out, 0x10000),
            Err(Bad::Root)
        );
    }
}
