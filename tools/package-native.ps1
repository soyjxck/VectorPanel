# Build the developer kit independently of the Rust desktop updater.
[CmdletBinding()]
param(
    [string]$OutputDirectory = (Join-Path (Split-Path -Parent $PSScriptRoot) 'dist'),
    [string]$ImGuiSource
)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$dist = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($OutputDirectory)
if ($ImGuiSource) { $ImGuiSource = (Resolve-Path -LiteralPath $ImGuiSource).Path }

Push-Location -LiteralPath $root
try {
    $manifest = Get-Content -LiteralPath Cargo.toml -Raw
    if ($manifest -notmatch '(?m)^version\s*=\s*"([0-9.]+)"') {
        throw 'Could not determine the package version'
    }
    $folder = Join-Path $dist "VectorPanel-$($Matches[1])-native-d3d11"
    $zip = "$folder.zip"
    if ((Test-Path -LiteralPath $folder) -or (Test-Path -LiteralPath $zip)) {
        throw "Output already exists. Choose a new -OutputDirectory to keep both builds."
    }

    $builds = [ordered]@{ x64 = 'x64'; x86 = 'Win32' }
    foreach ($arch in $builds.Values) {
        $build = "target/native-d3d11/$arch"
        cmake -S extras/native-d3d11 -B $build -A $arch -DVP_BUILD_DEMO=ON -DVP_BUILD_FULLSCREEN_TEST=OFF -DBUILD_TESTING=ON "-DFETCHCONTENT_SOURCE_DIR_IMGUI=$ImGuiSource"
        if ($LASTEXITCODE -ne 0) { throw "Configuration failed for $arch" }
        cmake --build $build --config Release --parallel
        if ($LASTEXITCODE -ne 0) { throw "Build failed for $arch" }
        ctest --test-dir $build -C Release --output-on-failure
        if ($LASTEXITCODE -ne 0) { throw "Native tests failed for $arch" }
    }
    cargo test --locked --bin vector-panel game_overlay::tests::native_bridge_roundtrip -- --ignored --exact
    if ($LASTEXITCODE -ne 0) { throw 'Desktop to native renderer test failed' }

    $include = Join-Path $folder 'include'
    New-Item -ItemType Directory -Path $include -Force | Out-Null
    Copy-Item -LiteralPath 'LICENSE', 'extras/native-d3d11/README.md', 'extras/native-d3d11/THIRD_PARTY.md', 'extras/native-d3d11/demo.cpp' -Destination $folder
    Copy-Item -LiteralPath 'extras/native-d3d11/VectorPanelD3D11.h', 'extras/overlay/frame.hpp' -Destination $include
    foreach ($entry in $builds.GetEnumerator()) {
        $dest = Join-Path $folder $entry.Key
        New-Item -ItemType Directory -Path $dest | Out-Null
        foreach ($name in 'VectorPanelDemo.exe', 'VectorPanelD3D11.dll', 'VectorPanelD3D11.lib') {
            Copy-Item -LiteralPath "target/native-d3d11/$($entry.Value)/Release/$name" -Destination $dest
        }
    }
    Compress-Archive -LiteralPath $folder -DestinationPath $zip -CompressionLevel Optimal
    Get-Item -LiteralPath $zip | Select-Object FullName, Length
}
finally {
    Pop-Location
}
