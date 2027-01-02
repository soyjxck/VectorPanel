# Releasing VectorPanel

## Prepare the build

1. Follow the [contributor guide](../CONTRIBUTING.md) to build and run the standard checks. Packaging also needs Python 3.9 or newer and the Rust toolchain documentation for the offline notices.
2. Update the version in `Cargo.toml` and `src/scaling/service/Cargo.toml`. Refresh the lockfile, inspect the diff and check the version in the finished executable.
3. If the catalogue changed, rebuild the adjacent Open Game Settings checkout and run `.\tools\sync-catalog.ps1`. The script checks the size and SHA-256 against the local manifest. A normal build uses the snapshot already in the repository.
4. Review the [user guide](guide.md), screenshots and [notices](../THIRD_PARTY.md). Inspect images for private file paths, account names and game libraries. Use `cargo run --locked --features ui-smoke-test` to capture light and dark modes for the selected style. Use Liquid Glass for the README and website. See the [UI check](../CONTRIBUTING.md#before-opening-a-pull-request) for output folders. The smoke build exits after taking screenshots.
5. Check that `assets/bundled-ffmpeg.txt` lists the SHA-256 of the `ffmpeg.exe` in every media bundle you have handed out. Updates keep that file, and a build that does not list it stops using it. To add one from an older bundle, run `(Get-FileHash ffmpeg.exe).Hash` and put the result on its own line. `package.ps1` warns when the list is empty. This is fine if you never shared a bundle.
6. Build the interactive app and source archives with `.\tools\package.ps1`. Inspect the contents of both ZIPs under `dist`. The Windows ZIP must contain exactly the application, the offline README, LICENSE, THIRD_PARTY.md and THIRD_PARTY_NOTICES.html. The offline README combines the user guide and both game guides. The source archive includes the repository README and its images.

The packaging script remaps local paths in Rust diagnostics. Check the finished archives for build-machine paths and local files before signing. Keep the build directory and private signing material out of the source archive.

## Sign the portable ZIP

The upstream updater checks a detached ECDSA P-256 signature over the SHA-256 digest of the full Windows ZIP. The project public key lives in `assets/update-key.blob`. The maintainer's private key stays in the Windows key store. Contributors can build and verify without it.

Use the exact ZIP and digest you reviewed. The signing script compares each entry with the staged copy under `dist\VectorPanel` and refuses to overwrite a signature.

```powershell
$version = (Get-Item .\dist\VectorPanel\vector-panel.exe).VersionInfo.ProductVersion
$zip = ".\dist\VectorPanel-$version-windows-x64.zip"
.\tools\sign-update.ps1 -Sign -Package $zip -ExpectedSha256 '<reviewed SHA-256>'
.\tools\test-sign-update.ps1 -Package $zip
cargo test --locked --bin vector-panel app_release::tests::verify_local_package -- --ignored --exact
```

To verify a downloaded pair, put the `.zip.sig` beside the ZIP and run `.\tools\sign-update.ps1 -Verify -Package $zip` from a trusted checkout. This verifies the project signature. Windows Authenticode is a separate mechanism.

## Publish and verify

- Confirm the repository visibility, the exact commit and tag, release notes and asset names. Upload the Windows x64 ZIP, its matching `.zip.sig` and the source ZIP to a draft. Verify asset sizes and digests before publishing the stable `vX.Y.Z` release. Drafts and prereleases are invisible to the updater.
- Check the published package with `cargo test --locked --bin vector-panel app_release::tests::verify_published_package -- --ignored --exact`. This downloads and verifies the latest stable package in memory.
- Exercise **Updates → Download update → Update and restart** from the previous version. Check the installed build and packaged files, preserved settings, optional media tools and update status.
- Before widening visibility, review repository history, tags, older release assets and the provenance and distribution terms for bundled data. The MIT licence applies to VectorPanel code. Original community records and vendor observations have separate attribution and distribution considerations.

## Optional packages

`tools\package-native.ps1` builds the Direct3D 11 developer package. For a local media bundle use `tools\package-media.ps1 -FFmpegDirectory <build> -PresentMonDirectory <folder>`. It expects a trusted `bin\ffmpeg.exe`, the original PresentMon 2.5.1 x64 console and each tool's `LICENSE.txt`. The script adds the SHA-256 of that `ffmpeg.exe` to `assets/bundled-ffmpeg.txt`, and VectorPanel uses an adjacent FFmpeg automatically only if it is on that list. Commit the new line before you share the bundle, and never remove a line. Without it, the next update stops using the bundled copy.

Keep the media bundle separate from the five-file update. Review the [corresponding source and licence requirements](../THIRD_PARTY.md#capture-overlay-and-frame-statistics) before distributing external tools.
