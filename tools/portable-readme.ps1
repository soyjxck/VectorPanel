# Keep the five-file update format while making both guides available offline.
param([Parameter(Mandatory)][string]$Destination)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$text = [IO.File]::ReadAllText((Join-Path $root 'README.md'))
foreach ($guide in @('game-highlights', 'replay-camera')) {
    $path = "docs/$guide.md"
    $body = [IO.File]::ReadAllText((Join-Path $root $path))
    $heading = ($body -split "\r?\n",2)[0].TrimStart('#').Trim()
    $anchor = $heading.ToLowerInvariant().Replace(' ', '-')
    $text = $text.Replace("($path)", "(#$anchor)").TrimEnd() + "`n`n" + $body
}
[IO.File]::WriteAllText($Destination, $text, [Text.UTF8Encoding]::new($false))
