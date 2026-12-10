[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)]
    [string] $InstallDirectory
)

$ErrorActionPreference = 'Stop'
$target = (Resolve-Path -LiteralPath $InstallDirectory).ProviderPath
$shell = Join-Path $target 'db-studio-desktop.exe'
$sidecar = Join-Path $target 'sidecar\index.js'
$payload = Join-Path $PSScriptRoot 'index.js'
$manifest = Get-Content -LiteralPath (Join-Path $PSScriptRoot 'manifest.json') -Raw | ConvertFrom-Json

if ((Get-FileHash -LiteralPath $shell).Hash -ne $manifest.shellSha256) {
    throw 'This update requires the matching DB Studio Legacy base installation. Use the full installer.'
}
if ((Get-FileHash -LiteralPath $payload).Hash -ne $manifest.targetSha256) {
    throw 'The update payload checksum does not match.'
}
if (Get-Process -Name 'db-studio-desktop' -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $shell }) {
    throw 'Close DB Studio before applying this update.'
}

$installedHash = (Get-FileHash -LiteralPath $sidecar).Hash
if ($installedHash -eq $manifest.targetSha256) {
    Write-Output 'DB Studio is already up to date.'
    return
}
if ($installedHash -ne $manifest.baseSha256) {
    throw 'The installed sidecar has a different version. Use the full installer.'
}

$temporary = Join-Path (Split-Path -LiteralPath $sidecar) ('.index-' + [Guid]::NewGuid().ToString('N') + '.tmp')
try {
    Copy-Item -LiteralPath $payload -Destination $temporary
    if ((Get-FileHash -LiteralPath $temporary).Hash -ne $manifest.targetSha256) {
        throw 'The copied sidecar checksum does not match.'
    }
    if ((Get-FileHash -LiteralPath $sidecar).Hash -ne $manifest.baseSha256) {
        throw 'The installed sidecar changed while updating. Check the installed version.'
    }
    [IO.File]::Replace($temporary, $sidecar, [NullString]::Value)
    Write-Output 'DB Studio Legacy updated.'
} finally {
    if (Test-Path -LiteralPath $temporary) {
        Remove-Item -LiteralPath $temporary
    }
}
