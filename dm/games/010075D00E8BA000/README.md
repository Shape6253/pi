# Alien: Isolation (`010075D00E8BA000`)

<!-- PEANUTS: a Peanuts Native profile and note. -->

Switch update `1.1.5_64113` (`v327680`), SDK 8.2.0, NVN, Havok and Wwise.
The Android packer rewrites `main`, the movie module (`subsdk0`), GLSLC
(`subsdk1`) and `sdk`. The profile's memory layout is a static estimate.

## Status

**Android bring-up.** On AYANEO Pocket FIT (Adreno 750, 11.0 GiB RAM,
Android 14) a test build of this profile with the named display and
geometry shader fixes played the first mission at 30 fps for about
9 minutes on Turnip 27.0.0-R2 and about 10 minutes on the system
Qualcomm driver with `DM_VK_SHUFFLE_LDS=1`, with no crash.

On AYANEO Pocket FIT the initial APK loaded the shader library and
reached `nnMain`, then crashed in `nn::vi::OpenDisplay` (`sdk+0x3b65e4`,
null read). The named `Default` display fix lets it reach the campaign.
[Named display fix #1259](https://github.com/igawa6/peanuts-native/pull/1259)

## Shaders

`resources/nvn_shader_cache` is an NVNC v1 cache. All 3,225 offsets in its
64-byte index entries point to GLSLC programs found by the existing
scanner. The full split produces 3,312 unique NVN shaders with the
profile's normalized keys. That includes 1,612 vertex, 1,682 pixel,
2 geometry, 5 hull, 5 domain and 6 compute shaders. Sampled
`*_dx11_bin.pak` archives hold DXBC rather than NVN shader programs.
The targeted split reproduced the full split's table rows and binary
packages.

The two geometry shaders write `ViewportIndex`. The original Vulkan
translation omitted the `MultiViewport` capability and validation
rejected both modules. The Vulkan pack builder fix declares the
capability for geometry shaders that use the built-in. The rebuilt
Android pack contains all 3,312 shaders. All 4,269 SPIR-V modules,
including variants, passed validation for Vulkan 1.3.
[Geometry shader fix #1255](https://github.com/igawa6/peanuts-native/pull/1255)

### Black scene in the first mission

The opening movies and HUD drew, while the lit scene was black. Both
compute dispatches were skipped because their runtime keys
`03749598c3c656f4` and `2b17c56bc893e2b0` differed from the keys in the
cache. Each used the exact GPU code and control data of a cached shader
with eight different compile-identifier bytes at offset `0x7d0`.
`shader_key_skip 0x7d0+0x8` masks those bytes when computing keys in the
splitter and the host. The rebuilt library resolves them as
`32efbcc2f8615507` and `a2573acf2577812d`.

On Pocket FIT with Turnip T30, the first mission renders with lighting
and the camera moves through the starting room. Two consecutive sampled
frames there recorded both compute dispatches and no skipped draws.
The system Qualcomm driver (`43c70540de`) crashed in `libllvm-qgl.so`
when the mission loaded. With `DM_VK_SHUFFLE_LDS=1` it compiled both
compute pipelines and rendered the starting room. This switch uses
workgroup memory for subgroup shuffles where the library has that
variant, which is already the default on Turnip.

## Tested on Android

The Peanuts Native test app built from this branch with #1259 and #1255 on top (`3b96baf2fcc3`), and a pack prepared from the `v327680` `.nup` on shader chain `077302b21a05` (3,312 shaders, 4,269 modules). The log's build ID is `main` `1FEDF6BF6D8C7392F122CEF2AB8ED7B52B2FAF82`. Runs of 2026-12-11, each with a fresh pipeline cache, from the title through the menus into the first mission. The frame figures are the host's `[vk] pace` and `[nvn] on-screen` lines over the mission part of each run.

| Device | Driver | Result |
|---|---|---|
| AYANEO Pocket FIT (Snapdragon 8 Gen 3, Adreno 750, 11.0 GiB RAM, Android 14) | Turnip 27.0.0-R2 (Mesa 27.0.0-devel, git-2648b2059f; driver version 0x6863063) | about 14 min in all, about 9 min of it in the first mission; 30 fps there in every 5 s window, frame p99 33.3 ms and no dropped frame; slowest frame 35.9 ms; footprint 2,576 MiB peak; no crash |
| AYANEO Pocket FIT | Qualcomm (Driver Build 43c70540de, dated 07/17/24; driver version 0x802fa018) with `DM_VK_SHUFFLE_LDS=1` | about 16 min in all, about 10 min of it in the first mission; 30 fps there in every 5 s window, 7 dropped frames, frame p99 at most 55.6 ms; footprint 2,087 MiB peak; no crash |

## Builds

| Version | Display | `main` | `subsdk0` | `subsdk1` | `sdk` |
|---|---|---|---|---|---|
| `v327680` | `1.1.5_64113` | `1fedf6bf6d8c7392f122cef2ab8ed7b5` | `8df876f80ce4ceee62360b31405c452f` | `c8a3cc0b1d1858330a881c0c2fc87940` | `3ae34e689d7a35f13cbf42bfd672af8b` |

The update is the package build and the only listed one; the base game (`v0`) is not listed. Every run above used this build (the build ID in the logs).

## Open

- The Qualcomm run logged two VP9 decode errors in a movie (`Bitstream not supported`, `Corrupt frame detected`); the Turnip run had none. Not traced yet.
- The Qualcomm system driver needs `DM_VK_SHUFFLE_LDS=1`; the profile does not set it.
- Android, not checked: the game past the first mission; frame rate from SurfaceFlinger; the frame-rate caps and the game speed; 10 minutes of play past the first scene on Turnip (Tier B); peak memory at a heavy spot; other devices; Mac and iPhone.
