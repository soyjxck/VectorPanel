# Build only. Never launch a probe or change the display.
[CmdletBinding()]
param(
    [switch]$X86,
    [string]$ImGuiSource
)
$ErrorActionPreference = 'Stop'
$root = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..\..')).Path
$arch = if ($X86) { 'Win32' } else { 'x64' }
$src = Join-Path $root 'extras\native-d3d11'
$build = Join-Path $root "target\native-fullscreen\$arch"
$release = Join-Path $build 'Release'
# Never put the native test next to an existing third-party DXGI runtime.
foreach ($name in 'dxgi.dll', 'd3d11.dll') {
    if (Test-Path -LiteralPath (Join-Path $release $name)) {
        throw "Unexpected $name beside the test host. Use a clean build directory."
    }
}
if ($ImGuiSource) {
    $ImGuiSource = (Resolve-Path -LiteralPath $ImGuiSource).Path
}
cmake -S $src -B $build -A $arch -DVP_BUILD_FULLSCREEN_TEST=ON -DVP_BUILD_DEMO=OFF -DBUILD_TESTING=ON "-DFETCHCONTENT_SOURCE_DIR_IMGUI=$ImGuiSource"
if ($LASTEXITCODE -ne 0) { throw "Native probe configuration failed ($LASTEXITCODE)." }
cmake --build $build --config Release --target VectorPanelProbe --parallel
if ($LASTEXITCODE -ne 0) { throw "Native probe build failed ($LASTEXITCODE)." }
Get-Item -LiteralPath (Join-Path $release 'VectorPanelProbe.exe'), (Join-Path $release 'VectorPanelD3D11.dll') |
    Select-Object FullName, Length
