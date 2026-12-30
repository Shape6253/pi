// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 davdxpx
//! Removes an unused trailing `CullDistance` member from `gl_PerVertex` blocks on devices whose
//! `maxCombinedClipAndCullDistances` limit is 8 (`VUID-RuntimeSpirv-maxCombinedClipAndCullDistances-00710`).

use crate::operands::Ids;

const SPIRV_MAGIC: u32 = 0x0723_0203;
const OP_NAME: u32 = 5;
const OP_MEMBER_NAME: u32 = 6;
const OP_CAPABILITY: u32 = 17;
const OP_TYPE_INT: u32 = 21;
const OP_TYPE_FLOAT: u32 = 22;
const OP_TYPE_VECTOR: u32 = 23;
const OP_TYPE_ARRAY: u32 = 28;
const OP_TYPE_STRUCT: u32 = 30;
const OP_TYPE_POINTER: u32 = 32;
const OP_CONSTANT: u32 = 43;
const OP_FUNCTION: u32 = 54;
const OP_VARIABLE: u32 = 59;
const OP_ACCESS_CHAIN: u32 = 65;
const OP_IN_BOUNDS_ACCESS_CHAIN: u32 = 66;
const OP_DECORATE: u32 = 71;
const OP_MEMBER_DECORATE: u32 = 72;
const OP_GROUP_MEMBER_DECORATE: u32 = 75;
const OP_DECORATE_STRING: u32 = 5632;
const OP_MEMBER_DECORATE_STRING: u32 = 5633;

const CAP_CULL_DISTANCE: u32 = 33;
const DEC_BUILT_IN: u32 = 11;
const BI_CLIP_DISTANCE: u32 = 3;
const BI_CULL_DISTANCE: u32 = 4;
const SC_INPUT: u32 = 1;
const SC_OUTPUT: u32 = 3;

#[derive(Clone, Copy, Default)]
struct Def {
    op: u32,
    a1: u32,
    a2: u32,
    len: u32,
}

#[derive(Clone, Copy, Default)]
struct Block {
    ty: u32,
    var: u32,
    array_type: u32,
    cull: bool,
}

const fn is_annot(op: u32) -> bool {
    matches!(
        op,
        OP_DECORATE | OP_MEMBER_DECORATE | OP_DECORATE_STRING | OP_MEMBER_DECORATE_STRING
    )
}

/// Removes the translator's unused trailing `CullDistance` (member 3, `float[1]`) from
/// `gl_PerVertex` input/output blocks that declare eight `ClipDistance` values (member 2,
/// `float[8]`), without the `CullDistance` capability.
///
/// Returns `Some(trimmed)` when at least one block was shortened, or `None` when the module
/// should remain unchanged (already trimmed, uses `CullDistance`, has a whole-block copy, or has
/// an unfamiliar layout).
pub fn trim_cull(w: &[u32]) -> Option<Vec<u32>> {
    if w.len() < 5 || w[0] != SPIRV_MAGIC {
        return None;
    }
    let bound = w[3] as usize;
    if bound == 0 {
        return None;
    }

    let mut defs = vec![Def::default(); bound];
    let mut body = w.len();
    let mut i = 5usize;
    while i < w.len() {
        let head = w[i];
        let op = head & 0xffff;
        let len = (head >> 16) as usize;
        if len == 0 || i + len > w.len() {
            return None;
        }
        let p = &w[i..i + len];
        if op == OP_FUNCTION && body == w.len() {
            body = i;
        }
        let (r, a1, a2) = match op {
            OP_TYPE_FLOAT | OP_TYPE_INT | OP_TYPE_VECTOR | OP_TYPE_POINTER | OP_TYPE_ARRAY
            | OP_TYPE_STRUCT => {
                if len < 2 {
                    return None;
                }
                (
                    p[1] as usize,
                    p.get(2).copied().unwrap_or(0),
                    p.get(3).copied().unwrap_or(0),
                )
            }
            OP_VARIABLE | OP_CONSTANT if len >= 4 => (p[2] as usize, p[1], p[3]),
            _ => (0, 0, 0),
        };
        if r != 0 && r < bound {
            defs[r] = Def {
                op,
                a1,
                a2,
                len: len as u32,
            };
        }
        i += len;
    }
    if body == w.len() {
        return None;
    }

    let mut blocks = [Block::default(); 2];
    let mut n = 0usize;
    i = 5;
    while i < body {
        let p = &w[i..i + ((w[i] >> 16) as usize)];
        let op = p[0] & 0xffff;
        let len = p.len();
        if op == OP_CAPABILITY && len == 2 && p[1] == CAP_CULL_DISTANCE {
            return None;
        }
        if op == OP_GROUP_MEMBER_DECORATE {
            return None;
        }
        if op == OP_MEMBER_DECORATE
            && len == 5
            && p[2] == 2
            && p[3] == DEC_BUILT_IN
            && p[4] == BI_CLIP_DISTANCE
        {
            if n == 2 || p[1] == 0 || (p[1] as usize) >= bound {
                return None;
            }
            blocks[n].ty = p[1];
            n += 1;
        }
        for b in &mut blocks[..n] {
            if op == OP_MEMBER_DECORATE && len >= 4 && p[1] == b.ty && p[2] == 3 {
                if len != 5 || p[3] != DEC_BUILT_IN || p[4] != BI_CULL_DISTANCE {
                    return None;
                }
                b.cull = true;
            }
            if op == OP_TYPE_STRUCT && p[1] == b.ty {
                if len != 6 || !b.cull {
                    return None;
                }
                for (k, want) in [(4usize, 8u32), (5usize, 1u32)] {
                    let arr_id = p[k] as usize;
                    if arr_id >= bound || defs[arr_id].op != OP_TYPE_ARRAY || defs[arr_id].a1 != p[3]
                    {
                        return None;
                    }
                    let cid = defs[arr_id].a2 as usize;
                    if cid >= bound
                        || defs[cid].op != OP_CONSTANT
                        || defs[cid].len != 4
                        || defs[cid].a2 != want
                    {
                        return None;
                    }
                }
            }
            if op == OP_VARIABLE && len >= 4 && (p[1] as usize) < bound {
                let ptr = defs[p[1] as usize];
                if ptr.op == OP_TYPE_POINTER {
                    let t = ptr.a2 as usize;
                    let is_array = t < bound && defs[t].op == OP_TYPE_ARRAY;
                    let elem = if is_array { defs[t].a1 } else { ptr.a2 };
                    if elem == b.ty {
                        if b.var != 0 || len != 4 || (p[3] != SC_INPUT && p[3] != SC_OUTPUT) {
                            return None;
                        }
                        b.var = p[2];
                        b.array_type = if is_array { t as u32 } else { 0 };
                    }
                }
            }
        }
        i += len;
    }
    if n == 0 {
        return None;
    }

    let mut ids = Ids::default();
    for b in &blocks[..n] {
        if b.var == 0 || !b.cull || defs[b.ty as usize].op != OP_TYPE_STRUCT {
            return None;
        }
        i = 5;
        while i < w.len() {
            let p = &w[i..i + ((w[i] >> 16) as usize)];
            let op = p[0] & 0xffff;
            let len = p.len();
            let may_hit_var = i >= body && p[1..].contains(&b.var);
            let may_hit_ty = p[1..]
                .iter()
                .any(|&id| id == b.ty || (b.array_type != 0 && id == b.array_type));
            if may_hit_var || may_hit_ty {
                ids.read(p);
                for &pos in &ids.positions {
                    let k = pos as usize;
                    let id = p[k];
                    if i >= body && id == b.var {
                        let at = 4 + usize::from(b.array_type != 0);
                        if k != 3
                            || (op != OP_ACCESS_CHAIN && op != OP_IN_BOUNDS_ACCESS_CHAIN)
                            || len <= at
                        {
                            return None;
                        }
                        let idx_id = p[at] as usize;
                        if idx_id >= bound
                            || defs[idx_id].op != OP_CONSTANT
                            || defs[idx_id].len != 4
                            || defs[idx_id].a2 >= 3
                        {
                            return None;
                        }
                    }
                    if id != b.ty && (b.array_type == 0 || id != b.array_type) {
                        continue;
                    }
                    if (op == OP_TYPE_POINTER && k == 3)
                        || (op == OP_TYPE_ARRAY && p[1] == b.array_type && k == 2)
                    {
                        continue;
                    }
                    if (op != OP_NAME && op != OP_MEMBER_NAME && !is_annot(op)) || k != 1 {
                        return None;
                    }
                }
            }
            i += len;
        }
    }

    let is_block_ty = |id: u32| blocks[..n].iter().any(|b| b.ty == id);
    let mut out = Vec::with_capacity(w.len());
    out.extend_from_slice(&w[..5]);
    i = 5;
    while i < body {
        let p = &w[i..i + ((w[i] >> 16) as usize)];
        let op = p[0] & 0xffff;
        let len = p.len();
        if len >= 2 && is_block_ty(p[1]) {
            if op == OP_TYPE_STRUCT {
                out.push(p[0] - (1u32 << 16));
                out.extend_from_slice(&p[1..len - 1]);
                i += len;
                continue;
            }
            if (op == OP_MEMBER_NAME || op == OP_MEMBER_DECORATE || op == OP_MEMBER_DECORATE_STRING)
                && len >= 3
                && p[2] == 3
            {
                i += len;
                continue;
            }
        }
        out.extend_from_slice(p);
        i += len;
    }
    out.extend_from_slice(&w[body..]);
    Some(out)
}
