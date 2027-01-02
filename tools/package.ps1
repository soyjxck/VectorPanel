# Build the normal interactive executable even if a smoke build ran last.
[CmdletBinding()]
param([string]$OutputDirectory)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
if (!$OutputDirectory) { $OutputDirectory = Join-Path $root 'dist' }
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
    if (!(Select-String -LiteralPath 'assets/bundled-ffmpeg.txt' -Pattern '^\s*[0-9a-fA-F]{64}\b' -Quiet)) {
        Write-Warning 'assets\bundled-ffmpeg.txt lists no FFmpeg. A media bundle that installs this build as an update will stop using its bundled ffmpeg.exe.'
    }
    # Rust panic locations can include the build account and Cargo cache paths.
    # Encoded flags also reach the nested writer build and support spaces.
    $previousFlags = $env:CARGO_ENCODED_RUSTFLAGS
    try {
        $flags = @()
        if ($previousFlags) { $flags += $previousFlags }
        elseif ($env:RUSTFLAGS) { $flags += ($env:RUSTFLAGS -split ' ' | Where-Object { $_ }) }
        foreach ($prefix in @($env:USERPROFILE, $env:CARGO_HOME, $env:RUSTUP_HOME, $root)) {
            if ($prefix) { $flags += "--remap-path-prefix=$prefix=." }
        }
        $env:CARGO_ENCODED_RUSTFLAGS = $flags -join [char]31
        cargo build --locked --release --target-dir target
        if ($LASTEXITCODE -ne 0) { throw 'Release build failed' }
    }
    finally { $env:CARGO_ENCODED_RUSTFLAGS = $previousFlags }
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
    # The portable ZIP includes the font licence in its offline notice index.
    $credits = Join-Path $folder 'THIRD_PARTY.md'
    $text = [IO.File]::ReadAllText($credits).Replace('(assets/fonts/OFL-HostGrotesk.txt)', '(THIRD_PARTY_NOTICES.html#host-grotesk)')
    [IO.File]::WriteAllText($credits, $text, [Text.UTF8Encoding]::new($false))
    Compress-Archive -LiteralPath $files -DestinationPath $archive -CompressionLevel Optimal -Force
    # Ship the Rust project, native renderer source and build inputs. Local
    # captures and driver files are never part of the source distribution.
    $source = Join-Path $dist "VectorPanel-$version-source.zip"
    $inputs = @(
        '.github', '.gitignore', 'Cargo.toml', 'Cargo.lock', 'build.rs', 'website',
        'LICENSE', 'README.md', 'CONTRIBUTING.md', 'THIRD_PARTY.md', 'assets', 'docs', 'extras', 'src', 'tests', 'tools'
    )
    Compress-Archive -LiteralPath $inputs -DestinationPath $source -CompressionLevel Optimal -Force
    Get-Item -LiteralPath $archive,$source | Select-Object FullName, Length
    Write-Output "Portable ZIP SHA-256 $((Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash)"
    Write-Output 'Use tools\sign-update.ps1 to sign the reviewed ZIP before distribution.'
}
finally {
    Pop-Location
}
