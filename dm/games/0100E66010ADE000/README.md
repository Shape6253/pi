# Crysis Remastered (`0100E66010ADE000`)

<!-- PEANUTS: a Peanuts Native profile and note. -->

Switch update 1.8.0 (`v524288`), SDK 10.8.0. CryEngine with NVN graphics and FMOD.

## Status

**Android bring-up.** Earlier local tests with the campaign transport fix reached the first checkpoint in Contact from a fresh save on both drivers. Night vision rendered after the Vulkan `DrawTexture` fix.

## Tested on

AYANEO Pocket FIT, Adreno 750, 11.0 GiB RAM reported by Android 14.

- Qualcomm system driver `0x802fa018`, Vulkan 1.3.128.
- Turnip T30 `26.3.0-T30-1.4.359`, driver `0x6802063`, Vulkan 1.4.359.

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

## Open

- Rerun the smoke route on the current Android build with both graphics dependencies and collect fresh logs for each driver.
- Campaign startup still depends on the profile's transport patch. Host support for the local UDP socket would remove that dependency: [#667](https://github.com/igawa6/peanuts-native/issues/667) (loopback sockets for an in-process UDP server).
- The full split reported CRC errors in terrain texture archives. All 11,945 expected shaders were still found.
