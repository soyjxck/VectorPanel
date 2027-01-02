# Local full portable build. Keep the updater's five-file archive separate.
[CmdletBinding()]
param(
    [string]$OutputDirectory,
    [string]$FFmpegDirectory,
    [string]$PresentMonDirectory
)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
if (!$OutputDirectory) { $OutputDirectory = Join-Path $root 'dist\media' }
if (!$FFmpegDirectory) { $FFmpegDirectory = Join-Path $root 'target\media-tools\ffmpeg-master-latest-win64-gpl' }
if (!$PresentMonDirectory) { $PresentMonDirectory = Join-Path (Split-Path -Parent $root) 'RustBurner\ThirdParty\PresentMon' }
$ffmpeg = Get-Item -LiteralPath (Join-Path $FFmpegDirectory 'bin\ffmpeg.exe')
$present = Get-Item -LiteralPath (Join-Path $PresentMonDirectory 'PresentMon-2.5.1-x64.exe')
$ffLicense = Get-Item -LiteralPath (Join-Path $FFmpegDirectory 'LICENSE.txt')
$pmLicense = Get-Item -LiteralPath (Join-Path $PresentMonDirectory 'LICENSE.txt')
if ((Get-FileHash -LiteralPath $present.FullName).Hash -ne '9bec3083069f58f911e6a512f4806db51a27bd096103087bc1d05ef54c80a191') {
    throw 'Expected the original PresentMon 2.5.1 x64 console.'
}
$ffhash = (Get-FileHash -LiteralPath $ffmpeg.FullName).Hash.ToLowerInvariant()
$dist = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($OutputDirectory)
# The app uses an adjacent ffmpeg.exe by itself only if this list names it.
# Later updates keep that file, so the entry has to be committed.
$known = Join-Path $root 'assets\bundled-ffmpeg.txt'
if (!(Select-String -LiteralPath $known -Pattern "^\s*$ffhash(?:\s|#|$)" -Quiet)) {
    Add-Content -LiteralPath $known -Value @('', $ffhash) -Encoding ascii
    Write-Warning 'Added this FFmpeg to assets\bundled-ffmpeg.txt. Commit that line before you hand out the bundle.'
}
& (Join-Path $PSScriptRoot 'package.ps1') -OutputDirectory $dist
$folder = Join-Path $dist 'VectorPanel'
Copy-Item -LiteralPath $ffmpeg.FullName,$present.FullName -Destination $folder -Force
Copy-Item -LiteralPath $ffLicense.FullName -Destination (Join-Path $folder 'FFmpeg-LICENSE.txt') -Force
Copy-Item -LiteralPath $pmLicense.FullName -Destination (Join-Path $folder 'PresentMon-LICENSE.txt') -Force
if ((Get-FileHash -LiteralPath (Join-Path $folder 'ffmpeg.exe')).Hash -ne $ffhash) {
    throw 'FFmpeg changed while packaging.'
}
$names = @('vector-panel.exe','README.md','LICENSE','THIRD_PARTY.md','THIRD_PARTY_NOTICES.html',
    'ffmpeg.exe','FFmpeg-LICENSE.txt','PresentMon-2.5.1-x64.exe','PresentMon-LICENSE.txt')
$items = foreach ($name in $names) { Join-Path $folder $name }
$manifest = Get-Content -LiteralPath (Join-Path $root 'Cargo.toml') -Raw
if ($manifest -notmatch '(?m)^version\s*=\s*"([0-9.]+)"') { throw 'Version unavailable.' }
$bundle = Join-Path $dist "VectorPanel-$($Matches[1])-with-media-windows-x64.zip"
Compress-Archive -LiteralPath $items -DestinationPath $bundle -CompressionLevel Optimal -Force
Get-Item -LiteralPath $bundle | Select-Object FullName, Length
Write-Output "Local media bundle SHA-256 $((Get-FileHash -LiteralPath $bundle).Hash)"
