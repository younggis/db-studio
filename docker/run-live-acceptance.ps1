# Live Docker acceptance runner for DB Studio new engines and graph views.
# Usage: powershell -ExecutionPolicy Bypass -File docker\run-live-acceptance.ps1
$ErrorActionPreference = "Continue"
$root = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
Set-Location $root

if (-not (Test-Path "docker/.env")) {
  Copy-Item "docker/.env.example" "docker/.env"
  Write-Host "Created docker/.env from .env.example; set local test passwords before running." -ForegroundColor Yellow
}

$cargo = (Get-Command cargo -ErrorAction SilentlyContinue).Source
if (-not $cargo) { $cargo = Join-Path $env:USERPROFILE ".cargo\bin\cargo.exe" }
if ((Get-PSDrive F -ErrorAction SilentlyContinue).Free -lt 10GB) {
  $env:CARGO_TARGET_DIR = "D:\cargo-target-dbconnect"
  Write-Host "F: low on space; using CARGO_TARGET_DIR=$env:CARGO_TARGET_DIR" -ForegroundColor Yellow
}
$env:CARGO_NET_OFFLINE = "true"
$env:CARGO_BUILD_JOBS = "2"
$env:DBSTUDIO_LIVE_TESTS = "1"

$profiles = @(
  "postgres","postgis","mysql","mariadb","mongodb","sqlserver","oracle","redis",
  "pgvector","neo4j","qdrant","milvus","tdengine","clickhouse","elasticsearch","trino"
)
$upArgs = @("--env-file","docker/.env","-f","docker/compose.yaml","--wait","--wait-timeout","600")
foreach ($p in $profiles) { $upArgs += @("--profile", $p) }
$upArgs += @("up","-d")
docker compose @upArgs
if ($LASTEXITCODE -ne 0) { throw "docker compose up failed" }

$commands = @(
  @{ Name = "web typecheck"; Exe = "pnpm"; Args = @("run","typecheck") },
  @{ Name = "web build"; Exe = "pnpm"; Args = @("run","build") },
  @{ Name = "web all tests (incl. live Docker)"; Exe = "pnpm"; Args = @("--recursive","--sort","--if-present","--no-bail","run","test") },
  @{ Name = "rust app-native check"; Exe = $cargo; Args = @("check","--offline","--manifest-path","crates/Cargo.toml","-p","app-native") },
  @{ Name = "rust db-core unit tests"; Exe = $cargo; Args = @("test","--offline","--manifest-path","crates/Cargo.toml","-p","db-core","--lib") },
  @{ Name = "rust storage-core + contract"; Exe = $cargo; Args = @("test","--offline","--manifest-path","crates/Cargo.toml","-p","storage-core") },
  @{ Name = "rust live legacy engines"; Exe = $cargo; Args = @("test","--offline","--manifest-path","crates/Cargo.toml","-p","db-core","--test","live_docker","--","--ignored","--nocapture") },
  @{ Name = "rust live new engines"; Exe = $cargo; Args = @("test","--offline","--manifest-path","crates/Cargo.toml","-p","db-core","--test","live_new_engines","--","--ignored","--nocapture") },
  @{ Name = "rust app-native tests (incl. GDAL live)"; Exe = $cargo; Args = @("test","--offline","--manifest-path","crates/Cargo.toml","-p","app-native","--bin","db-studio-next") }
)

$failed = @()
foreach ($c in $commands) {
  Write-Host "`n=== $($c.Name) ===" -ForegroundColor Cyan
  & $c.Exe @c.Args
  if ($LASTEXITCODE -ne 0) {
    $failed += $c.Name
    Write-Host "FAILED: $($c.Name)" -ForegroundColor Red
  } else {
    Write-Host "PASSED: $($c.Name)" -ForegroundColor Green
  }
}
Write-Host "`n=== SUMMARY ===" -ForegroundColor Cyan
if ($failed.Count -eq 0) {
  Write-Host "ALL LIVE ACCEPTANCE CHECKS PASSED" -ForegroundColor Green
} else {
  Write-Host "FAILED CHECKS: $($failed -join ', ')" -ForegroundColor Red
  exit 1
}
