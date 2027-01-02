<p align="center"><a href="https://soyjxck.github.io/vectorpanel/"><img src=".github/project-header.svg" width="100%" alt="VectorPanel — GeForce drivers and graphics settings"></a></p>

<p align="center">
  <strong>A native Windows control panel for GeForce GPUs, built in Rust.</strong><br>
  Update drivers, tune each game and save clips while you play.
</p>

<div align="center">

[![Latest version](https://img.shields.io/github/v/release/soyjxck/vectorpanel?include_prereleases&sort=date&label=version&color=3875bf&labelColor=282C34)](https://github.com/soyjxck/vectorpanel/releases)
[![Total release asset downloads](https://img.shields.io/github/downloads/soyjxck/vectorpanel/total?label=downloads&color=2278c4&labelColor=282C34)](https://github.com/soyjxck/vectorpanel/releases)
[![GitHub stars](https://img.shields.io/github/stars/soyjxck/vectorpanel?style=flat&label=stars&color=e7ac3b&labelColor=282C34)](https://github.com/soyjxck/vectorpanel/stargazers)
[![Open issues](https://img.shields.io/github/issues/soyjxck/vectorpanel?label=issues&color=8658bb&labelColor=282C34)](https://github.com/soyjxck/vectorpanel/issues)
[![license MIT](https://img.shields.io/badge/license-MIT-298168?labelColor=282C34)](LICENSE)
[![Windows x64](https://img.shields.io/badge/Windows-x64-0078D6?labelColor=282C34)](https://github.com/soyjxck/vectorpanel/releases)

</div>

<p align="center">
  <a href="https://github.com/soyjxck/vectorpanel/releases/latest"><img src="docs/images/download.svg" height="42" alt="Download for Windows x64"></a>
  &nbsp;
  <a href="https://ko-fi.com/soyjack"><img src="docs/images/ko-fi.svg" height="42" alt="Support VectorPanel on Ko-fi"></a>
  &nbsp;
  <a href="https://buymeacoffee.com/soyjack"><img src="docs/images/buy-me-a-coffee.svg" height="42" alt="Buy Me a Coffee"></a>
</p>

<p align="center">
  <a href="https://soyjxck.github.io/vectorpanel/">Website</a>
  &nbsp; · &nbsp; <a href="#getting-started">Quick start</a>
  &nbsp; · &nbsp; <a href="docs/guide.md">User guide</a>
  &nbsp; · &nbsp; <a href="CONTRIBUTING.md">Contribute</a>
</p>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: light)" srcset="docs/images/drivers-light.png">
    <img src="docs/images/drivers-dark.png" width="900" alt="VectorPanel Drivers in Liquid Glass, showing the installed driver, Game Ready and Studio channels, and rollback controls">
  </picture>
</p>

VectorPanel works directly with the NVIDIA driver you already have. You can use it without the NVIDIA App, an NVIDIA account or a permanent background service. Your profiles, backups and recordings stay on your PC.

**Liquid Glass** is the default style in [dark](docs/images/drivers-dark.png) and [light](docs/images/drivers-light.png) mode. Updates keep your preferred mode. For the original solid panels, choose **Classic** under [Settings → General → Appearance → Style](docs/guide.md#settings). You can switch between light and dark from the header in either style.

## Getting started

You'll need **Windows 10 or 11 x64**, a supported GeForce GPU and an installed NVIDIA display driver.

1. Download `VectorPanel-<version>-windows-x64.zip` from the [latest release](https://github.com/soyjxck/vectorpanel/releases/latest). Extract all five files into a folder that only you can change, such as one in your user folder.
2. Run `vector-panel.exe` as a standard user. Windows may show an unknown publisher. VectorPanel signs its update archives separately from Windows executable signing.
3. Open **Games & apps** and pick a game. Choose **3D** for its driver profile or **Optimise** to compare supported in-game settings. Review the changes before applying them.

**Already using VectorPanel?** Open **Updates → Download update → Update and restart**. The app verifies the signed ZIP and keeps your settings. You choose when to install each app or driver update. [How updates work](docs/guide.md#updates)

**Upgrading from 0.15.0 or earlier?** If the update check fails after the repository rename, exit VectorPanel from the tray and extract the latest Windows ZIP over your existing installation once. In-app updates work again from 0.15.1 onward.

## What you can do

| In VectorPanel | Try this |
| --- | --- |
| [Drivers](docs/guide.md#drivers) | Switch between Game Ready and Studio, check release history or reinstall a previous driver. |
| [Games & apps](docs/guide.md#games--apps) | Add game folders, customise covers, star favourites and launch a game from your library. |
| [Game presets](docs/guide.md#game-presets) | Browse **125 games** offline. Compare recommendations for your GPU and resolution, then adjust the balance between performance and quality. **18 games** support direct file editing with backups. |
| [3D settings](docs/guide.md#3d-settings) | Set a frame cap globally, override it for one game or choose a [DLSS model](docs/guide.md#dlss-overrides) in a supported title. |
| [Displays & layout](docs/guide.md#display-layout-and-custom-resolutions) | Arrange displays, preview scaling and Adaptive Sync, adjust SDR colour or set up [DSR and DLDSR](docs/guide.md#dsr-and-dldsr). |
| [Performance](docs/guide.md#performance) | Check GPU load and temperatures, compare frame times and FPS lows, and see DLSS activity when the driver reports it. |
| [Automation](docs/guide.md#local-cli-and-mcp) | Read metrics and profile settings through the local CLI or MCP server. You can opt into reviewing proposed changes in the app. |

## Capture a game

Enable **Settings → General → Open overlay with Alt+Z**. Choose a game window or display under **Capture**, then press <kbd>Alt</kbd> + <kbd>Z</kbd> to open the in-game overlay. You can record a full session and keep Instant Replay running on the same encoder.

| [In-game overlay](docs/guide.md#in-game-overlay) | [Automatic highlights](docs/game-highlights.md) |
| :---: | :---: |
| [![Overlay with recording, replay, microphone and gallery controls](docs/images/overlay.png)](docs/images/overlay.png) | [![Highlights setup for game events and the clip delay](docs/images/highlights.png)](docs/images/highlights.png) |

- **Show statistics.** Press <kbd>Alt</kbd> + <kbd>Z</kbd> and select **Statistics**, or turn on **Performance → Show overlay**. With PresentMon available, VectorPanel follows recognised foreground games by default.
- **Save a clip.** Start Instant Replay, then press <kbd>Ctrl</kbd> + <kbd>Shift</kbd> + <kbd>F8</kbd> to save the buffer. To use <kbd>Alt</kbd> + <kbd>F10</kbd>, turn on **Save instant replay** under **Capture → Shortcuts**. [Set up automatic highlights](docs/game-highlights.md) for supported games or mark a moment manually.
- **Choose the right display mode.** The desktop overlay runs outside the game and works with windowed and borderless DirectX 12 and Vulkan games. Exclusive fullscreen can hide it. Opening the menu takes focus and may pause the game.
- **Add optional tools.** [Video and replay](docs/guide.md#recording-and-instant-replay) need a trusted [FFmpeg build](https://ffmpeg.org/download.html#build-windows). [Frame timing](docs/guide.md#game-frame-statistics) uses [PresentMon 2.5.1 x64](https://github.com/GameTechDev/PresentMon/releases/tag/v2.5.1). Both are separate downloads. SDR screenshots work out of the box.

## Build from source

The desktop app and overlay use the same [GPUI fork](https://github.com/soyjxck/gpui/tree/v0.3.0-hibiki.1) as RustBurner. Cargo fetches the pinned revision on the first build.

Install stable Rust for Windows MSVC, Visual Studio Build Tools with **Desktop development with C++**, and the Windows SDK. From the repository root, run the following in PowerShell.

```powershell
cargo build --release --locked
.\target\release\vector-panel.exe
```

The game catalogue is included. See the [contributor guide](CONTRIBUTING.md) for focused tests, [release guide](docs/releasing.md) for packaging and [issue tracker](https://github.com/soyjxck/vectorpanel/issues) for bugs or feature requests.

## Project and licence

VectorPanel is an independent project. NVIDIA does not sponsor or endorse it. NVIDIA and GeForce are trademarks of NVIDIA Corporation.

The application code is [MIT licensed](LICENSE). [Third-party notices](THIRD_PARTY.md) cover dependencies, fonts and game data. The catalogue distinguishes original community presets from recorded vendor recommendations.
