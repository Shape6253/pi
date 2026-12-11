# Crysis Remastered (`0100E66010ADE000`)

<!-- PEANUTS: a Peanuts Native profile and note. -->

Switch update 1.8.0 (`v524288`), SDK 10.8.0. CryEngine with NVN graphics and FMOD.

## Status

**Android bring-up.** Earlier local tests with the campaign transport fix reached the first checkpoint in Contact from a fresh save on both drivers. Night vision rendered after the Vulkan `DrawTexture` fix.

On 2026-12-11, a local build with #1273, #1266 and #2670 played the start of Contact on both drivers, starting from a fresh pipeline cache. Night vision was on and off, and the game held 30 fps. No objects vanished, and no black frames appeared after the first frames of the level load.

## Tested on

AYANEO Pocket FIT, Adreno 750, 11.0 GiB RAM reported by Android 14.

- Qualcomm system driver `0x802fa018` (build `43c70540de`), Vulkan 1.3.128.
- Turnip T30 `26.3.0-T30-1.4.359`, driver `0x6802063`, Vulkan 1.4.359.
- Turnip `27.0.0-R2` (Mesa 27.0.0-devel), driver `0x6863063`, Vulkan 1.4.367.

The [Android smoke route](smoke.tsv) uses the input sequence from the fresh-save tests. Both night-vision runs reached frame 2,400 before the next input at 76 s on Qualcomm and 79 s on Turnip.

## Builds

| Version | Display | `main` | `sdk` |
|---|---|---|---|
| `v524288` | 1.8.0 | `45ce2b6625a3577162a1015d9f358ab6` | `2f08862a30911f87a13b11f7dd0f509d` |

## Starting a new campaign

CryNetwork's campaign server asks the offline socket service for a UDP socket. The service returns `ENETDOWN`, and starting a new campaign can return to the menu. The [profile's rewrite row](patches.tsv) selects CryNetwork's in-process transport for the matching 1.8.0 `main` build and preserves the port. The packer applies the row when it rewrites the player's module.

## Shaders

The CPCK v10 reader is needed for shader preparation. The local split found 13 unique shaders without it and 11,945 with it (2,181 vertex, 9,763 pixel and 1 compute shader). [CPCK reader and split results](https://github.com/igawa6/peanuts-native/pull/1273)

The profile's shader map records stages, hashes and source locations. The Android packer builds the Vulkan library locally from the player's files.

On the local 1.8.0 package, the full split took 28.15 s and the targeted split took 10.88 s. The [file list](shader_files.tsv) names 14 RomFS archives. The four shader tables matched between the splits.

## Found on this game

- **Night vision on Vulkan.** The scene could turn black while the HUD stayed visible. The `DrawTexture` fix restored the scene in the local Android test on an AYANEO Pocket FIT with the Qualcomm system driver. [Vulkan fix and comparison](https://github.com/igawa6/peanuts-native/pull/1266#issuecomment-7483946853)

- **Objects vanished when the camera stopped.** Objects, fire and characters disappeared a second or two after the camera stopped, on both drivers. The split had left out the engine's compute shader in `main`, and without it the game's occlusion results read 0 samples. The split fix (`cry_record` in `dm/gfx/tools/shader_split.py`) comes with #1273.

- **Black palm crowns, then a black 3D picture.** The 3D picture went black for one frame or several while the HUD stayed visible, and this happened more often the longer the game ran. The game sometimes binds the constants of its colour-grading pass with 64 of the 128 bytes the shader reads, and Vulkan read zeros past them. The replay's 256-byte rounding of uniform buffers fixes it: [#2670](https://github.com/igawa6/peanuts-native/pull/2670) (`DM_VK_UB_ROUND`, a default gate at epoch 3). On Turnip 27.0.0-R2, 30-second windows counted 0 black frames in 16,341 with the rounding and 20 in 3,620 without it.

## Open

- Take `baseline 3` once #2670 has landed. Until then the profile keeps `DM_VK_UB_ROUND=0` (the gate's old default), and the black frames remain.
- Rerun the smoke route on the current Android build. The 2026-12-11 logs come from manual play.
- Campaign startup still depends on the profile's transport patch. Host support for the local UDP socket would remove that dependency: [#667](https://github.com/igawa6/peanuts-native/issues/667) (loopback sockets for an in-process UDP server).
- The full split reported CRC errors in terrain texture archives. All 11,945 expected shaders were still found.
