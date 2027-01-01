# Build the normal interactive executable even if a smoke build ran last.
[CmdletBinding()]
param([string]$OutputDirectory = (Join-Path (Split-Path -Parent $PSScriptRoot) 'dist'))
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$dist = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($OutputDirectory)
Push-Location -LiteralPath $root
try {
    $manifest = Get-Content -LiteralPath Cargo.toml -Raw
    if ($manifest -notmatch '(?m)^version\s*=\s*"([0-9.]+)"') {
        throw "Could not determine the package version"
    }
    $version = $Matches[1]
    $archive = Join-Path $dist "VectorPanel-$version-windows-x64.zip"
    if (Test-Path -LiteralPath "$archive.sig") {
        throw 'A signed package already exists for this version. Bump the version or archive the signed pair before rebuilding.'
    }
    cargo build --locked --release --target-dir target
    if ($LASTEXITCODE -ne 0) { throw 'Release build failed' }
    python tools/notices.py
    if ($LASTEXITCODE -ne 0) { throw 'Third-party notice generation failed' }

    $folder = Join-Path $dist 'VectorPanel'
    New-Item -ItemType Directory -Path $folder -Force | Out-Null
    $payload = @(
        'target/release/vector-panel.exe',
        'README.md', 'LICENSE', 'THIRD_PARTY.md',
        'target/THIRD_PARTY_NOTICES.html'
    )
    $files = foreach ($item in $payload) {
        Copy-Item -LiteralPath $item -Destination $folder -Force
        Join-Path $folder (Split-Path -Leaf $item)
    }
    & (Join-Path $PSScriptRoot 'portable-readme.ps1') -Destination (Join-Path $folder 'README.md')
    Compress-Archive -LiteralPath $files -DestinationPath $archive -CompressionLevel Optimal -Force
    # Ship the Rust project, native renderer source and build inputs. Local
    # captures and driver files are never part of the source distribution.
    $source = Join-Path $dist "VectorPanel-$version-source.zip"
    $inputs = @(
        '.gitignore', 'Cargo.toml', 'Cargo.lock', 'build.rs',
        'LICENSE', 'README.md', 'THIRD_PARTY.md', 'assets', 'docs', 'extras', 'src', 'tests', 'tools'
    )
    Compress-Archive -LiteralPath $inputs -DestinationPath $source -CompressionLevel Optimal -Force
    Get-Item -LiteralPath $archive,$source | Select-Object FullName, Length
    Write-Output "Portable ZIP SHA-256 $((Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash)"
    Write-Output 'Use tools\sign-update.ps1 to sign the reviewed ZIP before distribution.'
}
finally {
    Pop-Location
}
