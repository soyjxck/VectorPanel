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

## Rebuilding the notices

Run `python tools/notices.py` from the project root after `cargo build --release --locked` on Windows x64. The script uses Python 3.9 or newer, Cargo’s local package cache and the active Rust toolchain’s copyright files. It runs offline.

Include `target/THIRD_PARTY_NOTICES.html` alongside this file and the project’s `LICENSE` in the portable archive. Review bundled assets and package-specific notices whenever dependencies change.
