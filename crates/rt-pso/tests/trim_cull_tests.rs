// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 davdxpx
//! Tests for `rt_pso::trim_cull`: removes unused trailing `CullDistance` from `gl_PerVertex`
//! blocks declaring 8 `ClipDistance` values and 1 `CullDistance` value.

use rt_pso::trim_cull;
use std::io::Write;
use std::process::{Command, Stdio};

fn ins(op: u32, operands: &[u32]) -> Vec<u32> {
    let mut v = Vec::with_capacity(1 + operands.len());
    v.push((((1 + operands.len()) as u32) << 16) | op);
    v.extend_from_slice(operands);
    v
}

/// Builds a minimal valid vertex shader with `gl_PerVertex { vec4 Position; float PointSize;
/// float ClipDistance[8]; float CullDistance[1]; }` and an access to `gl_Position`.
fn build_per_vertex_module(
    with_cull_cap: bool,
    access_member: u32,
    whole_block_copy: bool,
    with_member_name: bool,
) -> Vec<u32> {
    let mut m = vec![
        0x0723_0203, // SPIR-V magic
        0x0001_0300, // version 1.3
        0,           // generator
        40,          // bound
        0,           // schema
    ];
    m.extend(ins(17, &[1])); // OpCapability Shader
    m.extend(ins(17, &[32])); // OpCapability ClipDistance
    if with_cull_cap {
        m.extend(ins(17, &[33])); // OpCapability CullDistance
    }
    m.extend(ins(14, &[0, 1])); // OpMemoryModel Logical GLSL450
    // Entry point: Vertex %main (id 2) with Output var %out (id 20)
    m.extend(ins(15, &[0, 2, 0x6e69_616d, 0x0000_0000, 20]));
    if with_member_name {
        // OpMemberName %per_vtx 3 "gl_CullDistance"
        m.extend(ins(6, &[15, 3, 0x435f_6c67, 0x446c_6c75, 0x0000_0000]));
    }
    // OpMemberDecorate %per_vtx (15)
    m.extend(ins(72, &[15, 0, 11, 0])); // BuiltIn Position
    m.extend(ins(72, &[15, 1, 11, 1])); // BuiltIn PointSize
    m.extend(ins(72, &[15, 2, 11, 3])); // BuiltIn ClipDistance
    m.extend(ins(72, &[15, 3, 11, 4])); // BuiltIn CullDistance
    m.extend(ins(71, &[15, 2])); // OpDecorate %per_vtx Block

    // Types & constants
    m.extend(ins(19, &[3])); // OpTypeVoid
    m.extend(ins(33, &[4, 3])); // OpTypeFunction %void
    m.extend(ins(22, &[5, 32])); // OpTypeFloat 32
    m.extend(ins(23, &[6, 5, 4])); // OpTypeVector float 4
    m.extend(ins(21, &[7, 32, 0])); // OpTypeInt 32 0 (uint)
    m.extend(ins(21, &[8, 32, 1])); // OpTypeInt 32 1 (int)
    m.extend(ins(43, &[7, 9, 8])); // %9 = uint 8
    m.extend(ins(43, &[7, 10, 1])); // %10 = uint 1
    m.extend(ins(43, &[8, 11, 0])); // %11 = int 0
    m.extend(ins(43, &[8, 12, access_member])); // %12 = int access_member
    m.extend(ins(28, &[13, 5, 9])); // OpTypeArray float[8]
    m.extend(ins(28, &[14, 5, 10])); // OpTypeArray float[1]
    m.extend(ins(30, &[15, 6, 5, 13, 14])); // OpTypeStruct gl_PerVertex
    m.extend(ins(32, &[16, 3, 15])); // OpTypePointer Output %per_vtx
    let ptr_elem = if access_member == 0 { 6 } else { 5 };
    m.extend(ins(32, &[17, 3, ptr_elem])); // OpTypePointer Output elem
    m.extend(ins(43, &[5, 18, 0.0f32.to_bits()])); // %18 = float 0.0
    m.extend(ins(44, &[6, 19, 18, 18, 18, 18])); // %19 = vec4(0)
    m.extend(ins(59, &[16, 20, 3])); // OpVariable %out Output

    // Function body
    m.extend(ins(54, &[3, 2, 0, 4])); // OpFunction
    m.extend(ins(248, &[21])); // OpLabel
    if whole_block_copy {
        m.extend(ins(61, &[15, 22, 20])); // OpLoad %per_vtx %out
    } else if access_member == 0 {
        m.extend(ins(65, &[17, 22, 20, 12])); // OpAccessChain &gl_Position
        m.extend(ins(62, &[22, 19])); // OpStore
    } else {
        m.extend(ins(65, &[17, 22, 20, 12, 11])); // OpAccessChain &member[0]
        m.extend(ins(62, &[22, 18])); // OpStore
    }
    m.extend(ins(253, &[])); // OpReturn
    m.extend(ins(56, &[])); // OpFunctionEnd
    m
}

fn validate_with_spirv_val(words: &[u32]) {
    let Ok(mut child) = Command::new("spirv-val")
        .arg("--target-env")
        .arg("vulkan1.3")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    else {
        return; // spirv-val not installed on this host
    };
    let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
    child.stdin.take().unwrap().write_all(&bytes).unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(
        out.status.success(),
        "spirv-val failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn trims_unused_cull_distance_and_is_idempotent() {
    let w = build_per_vertex_module(false, 0, false, true);
    validate_with_spirv_val(&w);

    let trimmed = trim_cull(&w).expect("unused CullDistance should be trimmed");
    validate_with_spirv_val(&trimmed);

    // Must remove OpTypeStruct member 3 (1 word), OpMemberDecorate 3 (5 words), OpMemberName 3 (6 words).
    assert_eq!(trimmed.len(), w.len() - 12);
    // Trimming an already-trimmed module is a no-op.
    assert!(trim_cull(&trimmed).is_none());

    // Verify OpTypeStruct for id 15 now has 3 members (length 5: header + id + 3 members).
    let mut i = 5;
    let mut found = false;
    while i < trimmed.len() {
        let op = trimmed[i] & 0xffff;
        let len = (trimmed[i] >> 16) as usize;
        if op == 30 && trimmed[i + 1] == 15 {
            assert_eq!(len, 5);
            assert_eq!(&trimmed[i + 2..i + 5], &[6, 5, 13]);
            found = true;
        }
        assert!(
            !(op == 72 && trimmed[i + 1] == 15 && trimmed[i + 2] == 3),
            "CullDistance MemberDecorate must be gone"
        );
        assert!(
            !(op == 6 && trimmed[i + 1] == 15 && trimmed[i + 2] == 3),
            "CullDistance MemberName must be gone"
        );
        i += len;
    }
    assert!(found);
}

#[test]
fn keeps_module_when_cull_distance_capability_or_access_is_present() {
    // Capability CullDistance declared -> keep intact.
    let cap = build_per_vertex_module(true, 0, false, false);
    assert!(trim_cull(&cap).is_none());

    // Access to member 3 (&gl_CullDistance[0]) -> keep intact.
    let used = build_per_vertex_module(false, 3, false, false);
    assert!(trim_cull(&used).is_none());

    // Whole-block load of %out -> keep intact.
    let copy = build_per_vertex_module(false, 0, true, false);
    assert!(trim_cull(&copy).is_none());

    // Invalid / truncated inputs -> None (never panic).
    assert!(trim_cull(&[]).is_none());
    assert!(trim_cull(&[0; 5]).is_none());
}

#[test]
fn trims_block_when_only_clip_distance_is_accessed() {
    let w = build_per_vertex_module(false, 2, false, false);
    validate_with_spirv_val(&w);
    let trimmed = trim_cull(&w).expect("ClipDistance-only access should still trim CullDistance");
    validate_with_spirv_val(&trimmed);
    assert_eq!(trimmed.len(), w.len() - 6);
}
