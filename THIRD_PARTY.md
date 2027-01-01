# Third-party software

VectorPanel is an independent project. NVIDIA does not sponsor or endorse it.

- The Windows build uses [nvidia-profile-sys](https://github.com/mayocream/nvidia-profile) and NVIDIA’s [NVAPI](https://github.com/NVIDIA/nvapi) import library. The notices include both Mayo Takanashi’s MIT license and NVIDIA’s separate MIT license for the library. The installed NVIDIA driver provides the NVAPI implementation. Driver installers are downloaded separately from NVIDIA.
- VectorPanel embeds [Host Grotesk](https://github.com/Element-Type/HostGrotesk) Regular, Medium and SemiBold from [@expo-google-fonts/host-grotesk 0.4.1](https://www.npmjs.com/package/@expo-google-fonts/host-grotesk/v/0.4.1). Copyright 2023 The Host Grotesk Project Authors. The [SIL Open Font License 1.1](assets/fonts/OFL-HostGrotesk.txt) accompanies the source and appears in **THIRD_PARTY_NOTICES.html** in the Windows archive.
- DirectWrite uses installed Windows fonts for icons, monospace text and fallback glyphs. Those fonts stay on the user's system.
- VectorPanel uses the [windows-service crate](https://github.com/mullvad/windows-service-rs) to manage the temporary DSR service. The service is built from VectorPanel’s Rust source and embedded in the app.
- The portable archive includes **THIRD_PARTY_NOTICES.html** with the license index and texts for the Windows dependency graph, build tools, bundled fonts and Rust standard library. Open it locally in any browser.

## Desktop interface and graphics

VectorPanel uses the [Hibiki fork of GPUI](https://github.com/soyjxck/gpui/tree/dde808e1b48e916968a8e87d6299a87b57ff9852), based on [Zed Industries' GPUI](https://github.com/zed-industries/gpui). The Windows platform and Direct3D 11 renderer use tag `v0.3.0-hibiki.1` under the [Apache License 2.0](https://github.com/soyjxck/gpui/blob/dde808e1b48e916968a8e87d6299a87b57ff9852/LICENSE-APACHE). VectorPanel uses the standalone `ecolor` and `emath` crates for colour and geometry.

The offline notices include the MIT terms and credits for GPUI's adaptations of [rust-glass](https://github.com/soyjxck/gpui/blob/dde808e1b48e916968a8e87d6299a87b57ff9852/LICENSE-rust-glass) by Mohammad Amara, [Slug](https://github.com/EricLengyel/Slug/blob/be3c13eb7d63f9e8aa5c583e42d92c374cb91d98/SlugPixelShader.hlsl) by Eric Lengyel and [Windows Terminal](https://github.com/microsoft/terminal/tree/1283c0f5b99a2961673249fa77c6b986efb5086c) by Microsoft. GPUI's scheduler uses [Veykril’s async-task](https://github.com/Veykril/async-task/tree/e91a66cfe9fbdbebe189d86a30d7957cececdc71). The inventory identifies that Git revision separately from [async-task 4.8.0 on crates.io](https://crates.io/crates/async-task/4.8.0).

Some crates omit the licence text shared by their workspace. The inventory includes the MIT terms with the notices from [Plotters 0.3.7 and its backends](https://github.com/plotters-rs/plotters/blob/cb7791f6814024d85aa6f9968e73051a4b295bf0/LICENSE) and [Taffy 0.16.1](https://github.com/DioxusLabs/taffy/blob/d0ab9cf7344d702d2d24774d31e5237bde989c14/LICENSE) and the credits from the [SeaHash 4.1.0 manifest](https://docs.rs/crate/seahash/4.1.0/source/Cargo.toml). For packages that also offer Apache 2.0 and omit their licence files, the inventory includes the Apache 2.0 text supplied with Rust.

## Capture, overlay and frame statistics

The optional native Direct3D 11 renderer uses Dear ImGui and a baked Host Grotesk font. Its developer package includes separate notices from `extras/native-d3d11/THIRD_PARTY.md`.

- VectorPanel adapts frame tracking, process management, the PresentMon stream reader and thumbnail handling from [RustBurner](https://github.com/soyjxck/rustburner/tree/8ae3a6d0a1bb059ce8ae75ef3377c2cfcf59d6d1). The source modules are under `rust/core/src/frames`, `rust/platform/src/capture` and `rust/desktop/src/screenshot.rs`.
- Window selection, Direct3D frame capture, the WinRT runtime, synthetic test window, capture sizing and saving media adapt the local development version of [RustCap](https://github.com/soyjxck/rustcap). The original modules under `rust/src/game_media/` include `target.rs`, `capture.rs`, `runtime.rs`, `dummy.rs`, `frames.rs` and `output.rs`. Both applications informed the shortcut handling.
- Optional CPU telemetry adapts the shared sensor layout from RustCap's `rust/src/rustburner/wire.rs` and RustBurner's `rust/platform/src/sensors/native.rs`. Both projects are credited below.
- The standard update archive excludes external tools. The local media build includes [Intel PresentMon 2.5.1](https://github.com/GameTechDev/PresentMon/releases/tag/v2.5.1) and a standalone [FFmpeg](https://ffmpeg.org/) executable from [FFmpeg-Builds](https://github.com/FFmpeg-Builds/FFmpeg-Builds). Their respective notices are included as PresentMon-LICENSE.txt and FFmpeg-LICENSE.txt. Keep the corresponding source and build instructions with any redistributed GPL build.
- The optional OBS controls use the [obs-websocket 5 protocol](https://github.com/obsproject/obs-websocket/blob/master/docs/generated/protocol.md). The local chat panel uses the [Ollama chat API](https://docs.ollama.com/api/chat). Both run outside VectorPanel.
- The League of Legends integration uses Riot Games’ [Live Client Data API and Replay API](https://support-developer.riotgames.com/hc/en-us/articles/22698698001939-League-of-Legends) and its [public certificate](https://static.developer.riotgames.com/docs/lol/riotgames.pem) for local HTTPS requests. VectorPanel does not install certificates in Windows. [League Director](https://github.com/RiotGames/leaguedirector) provided a reference for the replay controls.
- The Counter-Strike 2 and Dota 2 readers implement Valve's Game State Integration protocol in Rust. The [CounterStrike2GSI](https://github.com/antonpup/CounterStrike2GSI) and [Dota2GSI](https://github.com/antonpup/Dota2GSI) projects provided integration references.

### RustBurner

```text
MIT License

Copyright (c) 2026 Afterglow contributors

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

### RustCap

```text
MIT License

Copyright (c) 2018-2026 DevTechProfile

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

## Driver interface references

The public driver profiles and output colour structures follow the [NVIDIA NVAPI SDK](https://github.com/NVIDIA/nvapi). Additional profile IDs, values and driver-specific entry points are informed by [NVIDIA Profile Inspector](https://github.com/Orbmu2k/nvidiaProfileInspector) and [RHI](https://github.com/RankFTW/RHI). The desktop vibrance and hue bindings follow the calling conventions described in [NvAPIWrapper](https://github.com/falahati/NvAPIWrapper) and [NVIDIA_NvAPI](https://github.com/jNizM/NVIDIA_NvAPI). These projects are references. Their executables and the proprietary NVIDIA App are not bundled.

The experimental DSR controls draw on [RHI's DLDSR capture and restore service](https://github.com/RankFTW/RHI/blob/main/RenoDXCommander/Services/DldsrService.cs), the [sim-triple-dsr setup script](https://github.com/seshonaar/sim-triple-dsr/blob/main/scripts/Invoke-DsrTripleSetup.ps1) and the [FRAMED guide to classic DSR resolutions](https://framedsc.com/GeneralGuides/custom_dsr_resolutions.htm). VectorPanel implements its own validation and backup format in Rust. Reference examples for the modern factor table include the [enabled DLDSR records published on Guru3D](https://forums.guru3d.com/threads/info-dl-dsr-smoothness-registry-key.451533/) and a [disabled table in a driver report](https://github.com/ledoge/novideo_srgb/issues/128).

## Bundled game settings

VectorPanel embeds the **Open Game Settings** schema v1 catalog unchanged from the sibling checkout at `../open-game-settings/docs/api/v1/catalog.json.gz`. The data is read locally. The corresponding manifest is `../open-game-settings/docs/api/v1/manifest.json`. The full metadata and attribution policy are in `../open-game-settings/SOURCES.md`.

- Open Game Settings contributors license the original community records under [Creative Commons Attribution 4.0 International](https://creativecommons.org/licenses/by/4.0/). Each record comes from `../open-game-settings/data/games/<game-id>.json`. The embedded data retains the source credits and guide links. A reference to a creator does not imply their endorsement.
- NVIDIA Recommended records are observations of NVIDIA Optimal Playable Settings for specific hardware, display resolutions and dates. Hardware compatibility annotations come from Open Game Settings. NVIDIA guide tips are separate from those observations. The community license does not extend to NVIDIA's database or the linked articles and videos.
- The game identifiers, reference hardware names and lookup format draw on [GamePreset Peek by iRingil](https://github.com/iRingil/gamepreset-peek/tree/693ff9fc71c9c3543cbc7ebf92af96ed2a729f5b).
- The historical Red Dead Redemption 2 records adapt [Chris Yeninas’s 2019 configuration scripts](https://github.com/PhantomGamers/rdr3-config-scripts/tree/29a10dc4a496065e6a84a4b671f16c2ce86df863). These community adaptations reference Hardware Unboxed, Digital Foundry and Game Debate. The catalog retains selected graphics values and omits the scripts and unrelated changes.

### GamePreset Peek

```text
MIT License

Copyright (c) 2026 iRingil

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

### Red Dead Redemption 2 configuration scripts

```text
MIT License

Copyright (c) 2019 Chris Yeninas

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

## Rebuilding the notices

Run `python tools/notices.py` from the project root after `cargo build --release --locked` on Windows x64. The script uses Python 3.9 or newer, Cargo’s cached packages and Git checkouts, and the active Rust toolchain’s copyright files. It runs offline.

Include `target/THIRD_PARTY_NOTICES.html` alongside this file and the project’s `LICENSE` in the portable archive. Review bundled assets and package-specific notices whenever dependencies change.
