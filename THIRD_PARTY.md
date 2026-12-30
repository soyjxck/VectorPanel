# Third-party software

VectorPanel is an independent project. NVIDIA does not sponsor or endorse it.

- The Windows build uses [nvidia-profile-sys](https://github.com/mayocream/nvidia-profile) and NVIDIA’s [NVAPI](https://github.com/NVIDIA/nvapi) import library. The notices include both Mayo Takanashi’s MIT license and NVIDIA’s separate MIT license for the library. The installed NVIDIA driver provides the NVAPI implementation. Driver installers are downloaded separately from NVIDIA.
- VectorPanel embeds [Host Grotesk](https://github.com/Element-Type/HostGrotesk) Regular, Medium and SemiBold from [@expo-google-fonts/host-grotesk 0.4.1](https://www.npmjs.com/package/@expo-google-fonts/host-grotesk/v/0.4.1). Copyright 2023 The Host Grotesk Project Authors. The [SIL Open Font License 1.1](assets/fonts/OFL-HostGrotesk.txt) accompanies the source and appears in **THIRD_PARTY_NOTICES.html** in the Windows archive.
- [egui](https://github.com/emilk/egui) supplies the embedded Hack Regular, Ubuntu Light, Noto Emoji and Emoji Icon Font typefaces. VectorPanel uses the Windows Segoe family for fallback glyphs and icons. Those system fonts are not included in the package.
- VectorPanel uses the [windows-service crate](https://github.com/mullvad/windows-service-rs) to manage the temporary DSR service. The service is built from VectorPanel’s Rust source and embedded in the app.
- The portable archive includes **THIRD_PARTY_NOTICES.html** with the license index and texts for the Windows dependency graph, build tools, bundled fonts and Rust standard library. Open it locally in any browser.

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

Run `python tools/notices.py` from the project root after `cargo build --release --locked` on Windows x64. The script uses Python 3.9 or newer, Cargo’s local package cache and the active Rust toolchain’s copyright files. It runs offline.

Include `target/THIRD_PARTY_NOTICES.html` alongside this file and the project’s `LICENSE` in the portable archive. Review bundled assets and package-specific notices whenever dependencies change.
