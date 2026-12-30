#requires -Version 5.1
# Test an existing signed package offline. Never access the signing key.
[CmdletBinding()]
param([Parameter(Mandatory)][string]$Package)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$script = Join-Path $PSScriptRoot 'sign-update.ps1'
$file = Get-Item -LiteralPath $Package
& $script -Verify -Package $file.FullName

function Assert-VectorPanelRejection([string]$Reason) {
    try { & $script -Verify -Package $copy }
    catch {
        if ($_.Exception.Message -ne $Reason) { throw }
        return
    }
    throw "Verifier accepted a test case that should have failed with '$Reason'"
}

$target = Join-Path (Split-Path -Parent $PSScriptRoot) 'target'
$folder = Join-Path $target ('signature-test-' + [Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $folder | Out-Null
$copy = Join-Path $folder $file.Name
$sidecar = $copy + '.sig'
try {
    [IO.File]::Copy($file.FullName, $copy)
    $signature = [IO.File]::ReadAllBytes($file.FullName + '.sig')
    foreach ($length in 0, 63, 65) {
        [IO.File]::WriteAllBytes($sidecar, [byte[]]::new($length))
        Assert-VectorPanelRejection 'Unexpected signature size.'
    }
    [IO.File]::WriteAllBytes($sidecar, [byte[]]::new(64))
    Assert-VectorPanelRejection 'Invalid VectorPanel update signature.'
    [IO.File]::WriteAllBytes($sidecar, $signature)
    $stream = [IO.File]::Open($copy, 'Open', 'ReadWrite', 'None')
    try {
        $offset = $stream.Length - 1
        $stream.Position = $offset
        $last = $stream.ReadByte()
        $stream.Position = $offset
        $stream.WriteByte($last -bxor 1)
    }
    finally { $stream.Dispose() }
    Assert-VectorPanelRejection 'Invalid VectorPanel update signature.'
    Write-Output 'Rejected truncated, oversized and invalid signatures and a modified ZIP.'
}
finally {
    foreach ($item in $sidecar, $copy, $folder) {
        if (Test-Path -LiteralPath $item) { Remove-Item -LiteralPath $item -Force }
    }
}
