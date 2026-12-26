# Build a local Windows x64 bundle. The bundled GDAL notices govern redistribution.
[CmdletBinding()]
param(
    [string]$OutputDirectory,
    [switch]$IncludeWeb,
    [switch]$Offline
)
$ErrorActionPreference = "Stop"
$root = Split-Path $PSScriptRoot -Parent
$manifest = Join-Path $root "crates/Cargo.toml"
$cli = Join-Path $root "crates/spatial-harness-standalone"
$runtime = Join-Path $root "apps/desktop/resources/gdal"
if (!$OutputDirectory) { $OutputDirectory = Join-Path $root "release-native" }
$flags = @("--locked", "--manifest-path", $manifest)
if ($Offline) { $flags += "--offline" }
$metadata = cargo metadata @flags --format-version 1 --no-deps | ConvertFrom-Json
if ($LASTEXITCODE -ne 0) { throw "Cannot read workspace metadata" }
$package = $metadata.packages | Where-Object { $_.name -eq "spatial-harness-standalone" }
$name = "spatial-harness-$($package.version)-win64"
if ($IncludeWeb) { $name = "$name-web" }
$destination = Join-Path $OutputDirectory "$name.zip"
if (Test-Path -LiteralPath $destination) { throw "Output already exists: $destination" }
if (!(Test-Path -LiteralPath "$runtime/proj/proj.db")) { throw "Missing GDAL/PROJ runtime" }
cargo build @flags --release -p spatial-harness-standalone
if ($LASTEXITCODE -ne 0) { throw "Build failed" }
$binary = Join-Path $metadata.target_directory "release/spatial-harness.exe"
[void][System.IO.Directory]::CreateDirectory($OutputDirectory)
if ($IncludeWeb) {
    $app = Join-Path $root "apps/gis-agent-standalone"
    $node = (Get-Command node -CommandType Application | Select-Object -First 1).Source
    Push-Location -LiteralPath $root
    try {
        & $node -e "if (process.platform !== 'win32' || process.arch !== 'x64' || Number(process.versions.node.split('.')[0]) < 22) process.exit(1)"
        if ($LASTEXITCODE -ne 0) { throw "Web packaging needs Windows x64 Node 22+" }
        pnpm --filter @db-studio/gis-agent-standalone run build:web
        if ($LASTEXITCODE -ne 0) { throw "Web build failed" }
        & $node "$app/scripts/bundle-runtime.mjs"
        if ($LASTEXITCODE -ne 0) { throw "Server build failed" }
    } finally { Pop-Location }
}
Add-Type -AssemblyName System.IO.Compression.FileSystem
$archive = [System.IO.Compression.ZipFile]::Open($destination, "Create")
try {
    function Add-HarnessEntry([string]$Source, [string]$EntryName) {
        [void][System.IO.Compression.ZipFileExtensions]::CreateEntryFromFile($archive, $Source, "$name/$EntryName")
    }
    Add-HarnessEntry $binary "spatial-harness.exe"
    Add-HarnessEntry "$cli/README.md" "README.md"
    Add-HarnessEntry "$cli/examples/point.geojson" "examples/point.geojson"
    Add-HarnessEntry "$cli/examples/buffer.json" "examples/buffer.json"
    if ($IncludeWeb) {
        Add-HarnessEntry $node "server/node.exe"
        Add-HarnessEntry "$app/scripts/launch.mjs" "server/launch.mjs"
        Add-HarnessEntry "$app/scripts/start-spatial-harness.cmd" "Start Spatial Harness.cmd"
        Add-HarnessEntry "$app/README.md" "Web.md"
        Add-HarnessEntry "$app/dist/portable/server.mjs" "server/server.mjs"
        if (Test-Path "$app/dist/portable/server.mjs.LEGAL.txt") {
            Add-HarnessEntry "$app/dist/portable/server.mjs.LEGAL.txt" "server/server.mjs.LEGAL.txt"
        }
        $web = Join-Path $app "dist/web"
        Get-ChildItem -LiteralPath $web -File -Recurse | ForEach-Object {
            $relative = $_.FullName.Substring($web.Length + 1).Replace('\','/')
            Add-HarnessEntry $_.FullName "web/$relative"
        }
    }
    Get-ChildItem -LiteralPath $runtime -Recurse -File | ForEach-Object {
        $relative = $_.FullName.Substring($runtime.Length + 1).Replace('\','/')
        Add-HarnessEntry $_.FullName "gdal/$relative"
    }
} finally {
    $archive.Dispose()
}
Write-Output $destination
