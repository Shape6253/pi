# Crysis Remastered (`0100E66010ADE000`)

<!-- PEANUTS: a Peanuts Native profile and note. -->

Switch update 1.8.0 (`v524288`), SDK 10.8.0. CryEngine with NVN graphics and FMOD. The profile registers `main` and `sdk` for this update.

**Status (current): Android bring-up.** The offline network service can prevent CryNetwork's campaign server from starting. Starting a new campaign can return to the menu. The local run that reached the first checkpoint used a separate game patch, and campaign startup remains open for this profile.

## Shaders

The CPCK v10 reader is needed for shader preparation. The local split found 12 unique shaders without it and 11,944 with it (2,181 vertex and 9,763 pixel shaders). [CPCK reader and split results](https://github.com/igawa6/peanuts-native/pull/1273)

The profile's shader map records stages, hashes and source locations. The Android packer builds the Vulkan library locally from the player's files.

## Found on this game

- **Night vision on Vulkan.** The scene could turn black while the HUD stayed visible. The `DrawTexture` fix restored the scene in the local Android test on an AYANEO Pocket FIT with the Qualcomm system driver. [Vulkan fix and comparison](https://github.com/igawa6/peanuts-native/pull/1266#issuecomment-7483946853)
