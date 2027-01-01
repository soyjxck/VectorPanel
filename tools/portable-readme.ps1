# The installer expects a standalone file beginning with "# VectorPanel".
param([Parameter(Mandatory)][string]$Destination)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$text = [IO.File]::ReadAllText((Join-Path $root 'docs/guide.md'))
if (!$text.StartsWith('# VectorPanel')) { throw 'Unexpected offline guide heading.' }
$text = $text.Replace('(../THIRD_PARTY.md)', '(THIRD_PARTY.md)')
foreach ($guide in @('game-highlights', 'replay-camera')) {
    $path = "docs/$guide.md"
    $body = [IO.File]::ReadAllText((Join-Path $root $path))
    $heading = ($body -split "\r?\n",2)[0].TrimStart('#').Trim()
    $anchor = $heading.ToLowerInvariant().Replace(' ', '-')
    $text = $text.Replace("(${guide}.md)", "(#$anchor)").TrimEnd() + "`n`n" + $body
}
[IO.File]::WriteAllText($Destination, $text, [Text.UTF8Encoding]::new($false))
