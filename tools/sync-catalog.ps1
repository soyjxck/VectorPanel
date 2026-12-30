# Run explicitly after rebuilding the sibling Open Game Settings checkout.
# The next VectorPanel build embeds this local snapshot in the executable.
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

$root = Split-Path -Parent $PSScriptRoot
$source = Join-Path (Split-Path -Parent $root) 'open-game-settings\docs\api\v1'
$manifest = Get-Content -LiteralPath (Join-Path $source 'manifest.json') -Raw -Encoding UTF8 | ConvertFrom-Json
if (($manifest.schema_version -isnot [int] -and $manifest.schema_version -isnot [long]) -or
    $manifest.schema_version -ne 1) {
    throw 'Only Open Game Settings manifest version 1 is supported.'
}
$entry = $manifest.files.'catalog.json.gz'
if (($entry.size -isnot [int] -and $entry.size -isnot [long]) -or $entry.size -le 0 -or
    $entry.sha256 -isnot [string] -or $entry.sha256 -notmatch '\A[0-9a-f]{64}\z') {
    throw 'Invalid catalog size or SHA-256 in the manifest.'
}

# Verify exactly the bytes we will write, even if another build updates the source.
$bytes = [IO.File]::ReadAllBytes((Join-Path $source 'catalog.json.gz'))
if ($bytes.LongLength -ne $entry.size) {
    throw 'Catalog size does not match the local manifest.'
}
$stream = [IO.MemoryStream]::new($bytes, $false)
try {
    $digest = (Get-FileHash -InputStream $stream -Algorithm SHA256).Hash
}
finally {
    $stream.Dispose()
}
if ($digest -ne $entry.sha256) {
    throw 'Catalog SHA-256 does not match the local manifest.'
}

$assets = Join-Path $root 'assets'
$destination = Join-Path $assets 'game-settings.json.gz'
if ((Test-Path -LiteralPath $destination -PathType Leaf) -and
    (Get-FileHash -LiteralPath $destination -Algorithm SHA256).Hash -eq $digest) {
    Write-Output "Catalog already current ($digest)."
    return
}

# Stage beside the destination to keep the previous file intact on failure.
$temp = Join-Path $assets ([IO.Path]::GetRandomFileName())
$output = [IO.File]::Open($temp, [IO.FileMode]::CreateNew, [IO.FileAccess]::Write)
try {
    try {
        $output.Write($bytes, 0, $bytes.Length)
        $output.Flush($true)
    }
    finally {
        $output.Dispose()
    }
    if (Test-Path -LiteralPath $destination -PathType Leaf) {
        [IO.File]::Replace($temp, $destination, [NullString]::Value)
    }
    else {
        [IO.File]::Move($temp, $destination)
    }
}
finally {
    if (Test-Path -LiteralPath $temp) {
        Remove-Item -LiteralPath $temp
    }
}
Write-Output "Updated the local catalog ($digest). Rebuild VectorPanel to embed it."
