#requires -Version 5.1
# Use a reviewed checkout. Only -Initialize creates a current-user signing key.
# -Initialize and -PublicKey print its public BCRYPT_ECCPUBLIC_BLOB as Base64.
[CmdletBinding(DefaultParameterSetName = 'Verify')]
param(
    [Parameter(Mandatory, ParameterSetName = 'Initialize')][switch]$Initialize,
    [Parameter(Mandatory, ParameterSetName = 'Public')][switch]$PublicKey,
    [Parameter(Mandatory, ParameterSetName = 'Sign')][switch]$Sign,
    [Parameter(Mandatory, ParameterSetName = 'Verify')][switch]$Verify,
    [Parameter(Mandatory, ParameterSetName = 'Sign')]
    [Parameter(Mandatory, ParameterSetName = 'Verify')][string]$Package,
    [Parameter(Mandatory, ParameterSetName = 'Sign')]
    [ValidatePattern('\A[a-fA-F0-9]{64}\z')][string]$ExpectedSha256
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$keyName = 'VectorPanel.Release.v1'
$provider = [Security.Cryptography.CngProvider]::MicrosoftSoftwareKeyStorageProvider
$format = [Security.Cryptography.CngKeyBlobFormat]::EccPublicBlob

if ($Initialize -or $PublicKey) {
    if ($Initialize) {
        if ([Security.Cryptography.CngKey]::Exists($keyName, $provider)) {
            throw 'VectorPanel already has a signing key. Use -PublicKey to view its public part.'
        }
        $options = [Security.Cryptography.CngKeyCreationParameters]::new()
        $options.Provider = $provider
        $options.KeyUsage = [Security.Cryptography.CngKeyUsages]::Signing
        $options.ExportPolicy = [Security.Cryptography.CngExportPolicies]::AllowExport
        $algorithm = [Security.Cryptography.CngAlgorithm]::ECDsaP256
        $key = [Security.Cryptography.CngKey]::Create($algorithm, $keyName, $options)
    }
    else {
        $key = [Security.Cryptography.CngKey]::Open($keyName, $provider)
    }
    try { [Convert]::ToBase64String($key.Export($format)) }
    finally { $key.Dispose() }
    return
}

# Check the ZIP against the local packaging output without extracting or running it.
function Confirm-VectorPanelArchive([IO.Stream]$Stream, [string]$Version) {
    Add-Type -AssemblyName System.IO.Compression
    $folder = Join-Path $root 'dist\VectorPanel'
    $names = @('README.md', 'LICENSE', 'THIRD_PARTY.md', 'THIRD_PARTY_NOTICES.html', 'vector-panel.exe')
    $Stream.Position = $Stream.Length - 22
    $footer = [byte[]]::new(22)
    if ($Stream.Read($footer, 0, 22) -ne 22 -or
        [BitConverter]::ToString($footer, 0, 12) -cne '50-4B-05-06-00-00-00-00-05-00-05-00' -or
        $footer[20] -or $footer[21]) {
        throw 'Unexpected VectorPanel archive layout.'
    }
    $Stream.Position = 0
    $zip = [IO.Compression.ZipArchive]::new($Stream, [IO.Compression.ZipArchiveMode]::Read, $true)
    try {
        if ($zip.Entries.Count -ne $names.Count) { throw 'Unexpected ZIP file count.' }
        $remaining = 128MB
        foreach ($name in $names) {
            $entry = $zip.GetEntry($name)
            if (!$entry -or $entry.FullName -cne $name -or $entry.Length -le 0 -or
                $entry.Length -gt $remaining -or $entry.ExternalAttributes -ne 0) {
                throw "Unexpected ZIP entry for $name."
            }
            $remaining -= $entry.Length
            $file = Get-Item -LiteralPath (Join-Path $folder $name)
            if ($file -isnot [IO.FileInfo] -or $file.Length -ne $entry.Length -or
                ($file.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
                throw "Rebuild the portable package. Invalid local copy of $name."
            }
            $reader = [IO.BinaryReader]::new($entry.Open())
            try { $bytes = $reader.ReadBytes($entry.Length + 1) }
            finally { $reader.Dispose() }
            $sha = [Security.Cryptography.SHA256]::Create()
            try { $digest = [BitConverter]::ToString($sha.ComputeHash($bytes)).Replace('-', '') }
            finally { $sha.Dispose() }
            if ($bytes.Length -ne $entry.Length -or
                $digest -cne (Get-FileHash -LiteralPath $file.FullName -Algorithm SHA256).Hash) {
                throw "The archived $name differs from the local package."
            }
            if ($name -eq 'vector-panel.exe') {
                $info = $file.VersionInfo
                $product = '{0}.{1}.{2}' -f $info.ProductMajorPart, $info.ProductMinorPart, $info.ProductBuildPart
                if ($info.ProductName -cne 'VectorPanel' -or $info.OriginalFilename -cne $name -or
                    $info.ProductVersion -cne $Version -or $product -cne $Version -or $info.ProductPrivatePart -ne 0) {
                    throw 'The executable identity or product version differs from the ZIP name.'
                }
            }
        }
    }
    finally { $zip.Dispose() }
}

if (!$Sign -and !$Verify) { throw 'Choose a signing command.' }
$zipFile = Get-Item -LiteralPath $Package
if ($zipFile -isnot [IO.FileInfo] -or ($zipFile.Attributes -band [IO.FileAttributes]::ReparsePoint) -or
    $zipFile.Name -cnotmatch '\AVectorPanel-([0-9]+\.[0-9]+\.[0-9]+)-windows-x64\.zip\z') {
    throw 'Expected a VectorPanel Windows x64 portable ZIP.'
}
$version = $Matches[1]
$sidecar = $zipFile.FullName + '.sig'
$archive = [IO.File]::OpenRead($zipFile.FullName)
try {
    if ($archive.Length -lt 22 -or $archive.Length -gt 64MB) { throw 'Unexpected ZIP size.' }
    $sha = [Security.Cryptography.SHA256]::Create()
    try { $hash = $sha.ComputeHash($archive) }
    finally { $sha.Dispose() }
    $hex = [BitConverter]::ToString($hash).Replace('-', '')
    if ($Sign) {
        if ($hex -ne $ExpectedSha256) { throw 'Reviewed ZIP digest mismatch.' }
        if (Test-Path -LiteralPath $sidecar) { throw 'Signature already exists. Use -Verify.' }
        Confirm-VectorPanelArchive $archive $version
    }
    else {
        $sigFile = Get-Item -LiteralPath $sidecar
        if ($sigFile -isnot [IO.FileInfo] -or ($sigFile.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
            throw 'Expected a regular signature file.'
        }
        $reader = [IO.BinaryReader]::new([IO.File]::OpenRead($sidecar))
        try { $signature = $reader.ReadBytes(65) }
        finally { $reader.Dispose() }
        if ($signature.Length -ne 64) { throw 'Unexpected signature size.' }
    }

    $pin = [IO.File]::ReadAllBytes((Join-Path $root 'assets\update-key.blob'))
    if ($pin.Length -ne 72 -or [BitConverter]::ToString($pin, 0, 8) -cne '45-43-53-31-20-00-00-00') {
        throw 'Expected a pinned ECDSA P-256 public key.'
    }
    $public = [Security.Cryptography.CngKey]::Import($pin, $format)
    try {
        if ($Sign) {
            $key = [Security.Cryptography.CngKey]::Open($keyName, $provider)
            try {
                if ([Convert]::ToBase64String($key.Export($format)) -cne [Convert]::ToBase64String($pin)) {
                    throw 'The signing key differs from the public key pinned in VectorPanel.'
                }
                $signer = [Security.Cryptography.ECDsaCng]::new($key)
                try { $signature = $signer.SignHash($hash) }
                finally { $signer.Dispose() }
            }
            finally { $key.Dispose() }
        }
        $verifier = [Security.Cryptography.ECDsaCng]::new($public)
        try {
            if ($signature.Length -ne 64 -or !$verifier.VerifyHash($hash, $signature)) {
                throw 'Invalid VectorPanel update signature.'
            }
        }
        finally { $verifier.Dispose() }
    }
    finally { $public.Dispose() }

    if ($Sign) {
        $outputFile = [IO.File]::Open($sidecar, 'CreateNew', 'Write', 'None')
        try { $outputFile.Write($signature, 0, 64) }
        finally { $outputFile.Dispose() }
    }
    Write-Output "VectorPanel update signature verified for $hex  $($zipFile.Name)"
}
finally { $archive.Dispose() }
