# Crysis Remastered (`0100E66010ADE000`)

<!-- PEANUTS: a Peanuts Native profile and note. -->

Switch update 1.8.0 (`v524288`), SDK 10.8.0. CryEngine with NVN graphics and FMOD. The profile registers `main` and `sdk` for this update.

**Status (current): Android bring-up.** A local test with the campaign transport fix reached the first checkpoint on an AYANEO Pocket FIT with the Qualcomm system driver and Turnip.

## Starting a new campaign

CryNetwork's campaign server asks the offline socket service for a UDP socket. The service returns `ENETDOWN`, and starting a new campaign can return to the menu. The [profile's rewrite row](patches.tsv) selects CryNetwork's in-process transport for the matching 1.8.0 `main` build and preserves the port. The packer applies the row when it rewrites the player's module.

## Shaders

The CPCK v10 reader is needed for shader preparation. The local split found 12 unique shaders without it and 11,944 with it (2,181 vertex and 9,763 pixel shaders). [CPCK reader and split results](https://github.com/igawa6/peanuts-native/pull/1273)

The profile's shader map records stages, hashes and source locations. The Android packer builds the Vulkan library locally from the player's files.

## Found on this game

- **Night vision on Vulkan.** The scene could turn black while the HUD stayed visible. The `DrawTexture` fix restored the scene in the local Android test on an AYANEO Pocket FIT with the Qualcomm system driver. [Vulkan fix and comparison](https://github.com/igawa6/peanuts-native/pull/1266#issuecomment-7483946853)
