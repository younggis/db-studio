# Full-coverage test runner for DB Studio (web + rust + live Docker + integrations + Spatial Harness V2).
# Loads local gitignored docker/.env (DB credentials, sample vector paths, DashScope model config)
# so every run exercises the complete gate set against real databases and models.
param(
  [switch]$Quick,            # skip typecheck/build and docker compose up
  [switch]$IncludeOceanBase  # run OceanBase memory-exclusive live check (pauses Oracle)
)
$ErrorActionPreference = "Continue"
$root = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
Set-Location $root

$envFile = Join-Path $root "docker/.env"
if (-not (Test-Path $envFile)) {
  throw "Missing $envFile. Copy docker/.env.example and fill local test credentials (see docs/parity-audit/test-resources.md)."
}
foreach ($line in Get-Content -LiteralPath $envFile) {
  $t = $line.Trim()
  if (-not $t -or $t.StartsWith("#") -or -not $t.Contains("=")) { continue }
  $idx = $t.IndexOf("=")
  $key = $t.Substring(0, $idx).Trim()
  $val = $t.Substring($idx + 1).Trim()
  if ($key) { Set-Item -Path "Env:$key" -Value $val -Force }
}
$env:DBSTUDIO_LIVE_TESTS = "1"
$gdalRoot = Join-Path $root "apps/desktop/resources/gdal"
$gdalBin = Join-Path $gdalRoot "bin"
if (Test-Path $gdalBin) { $env:DBSTUDIO_GDAL_BIN = $gdalBin; $env:DBSTUDIO_GDAL_RUNTIME_ROOT = $gdalRoot }
$projData = Join-Path $gdalRoot "proj"
if (Test-Path (Join-Path $projData "proj.db")) { $env:PROJ_DATA = $projData; $env:PROJ_LIB = $projData }
# Shared env names for table-transfer/table-import integration scripts
$env:DBSTUDIO_TRANSFER_PG_HOST = "127.0.0.1"
$env:DBSTUDIO_TRANSFER_PG_PORT = $env:DBSTUDIO_POSTGIS_PORT
$env:DBSTUDIO_TRANSFER_PG_DATABASE = $env:DBSTUDIO_PG_DATABASE
$env:DBSTUDIO_TRANSFER_PG_USER = $env:DBSTUDIO_PG_USER
$env:DBSTUDIO_TRANSFER_PG_PASSWORD = $env:DBSTUDIO_PG_PASSWORD
$env:DBSTUDIO_TRANSFER_MYSQL_DATABASE = $env:MYSQL_DATABASE
$env:DBSTUDIO_TRANSFER_MYSQL_USER = $env:MYSQL_USER
$env:DBSTUDIO_TRANSFER_MYSQL_PASSWORD = $env:MYSQL_PASSWORD
$env:DBSTUDIO_TRANSFER_MARIADB_DATABASE = $env:MARIADB_DATABASE
$env:DBSTUDIO_TRANSFER_MARIADB_USER = $env:MARIADB_USER
$env:DBSTUDIO_TRANSFER_MARIADB_PASSWORD = $env:MARIADB_PASSWORD
$env:DBSTUDIO_TRANSFER_SQLSERVER_PASSWORD = $env:SQLSERVER_SA_PASSWORD
$env:DBSTUDIO_TRANSFER_ORACLE_PASSWORD = $env:ORACLE_PASSWORD
$env:CARGO_NET_OFFLINE = "true"
if (-not $env:CARGO_BUILD_JOBS) { $env:CARGO_BUILD_JOBS = "2" }
$cargo = (Get-Command cargo -ErrorAction SilentlyContinue).Source
if (-not $cargo -and (Test-Path (Join-Path $env:USERPROFILE ".cargo\bin\cargo.exe"))) {
  $cargo = Join-Path $env:USERPROFILE ".cargo\bin\cargo.exe"
}
if (-not $cargo) { throw "cargo not found; install Rust toolchain before running full tests." }
if ((Get-PSDrive F -ErrorAction SilentlyContinue).Free -lt 10GB -and -not $env:CARGO_TARGET_DIR) {
  $env:CARGO_TARGET_DIR = "D:\cargo-target-dbconnect"
  Write-Host "F: low on space; using CARGO_TARGET_DIR=$env:CARGO_TARGET_DIR" -ForegroundColor Yellow
}

$results = [System.Collections.Generic.List[object]]::new()

function Invoke-Gate {
  param([string]$Name, [string]$Exe, [string[]]$CmdArgs)
  $t0 = Get-Date
  Write-Host "`n=== $Name ===" -ForegroundColor Cyan
  $global:LASTEXITCODE = 0
  $output = (& $Exe @CmdArgs 2>&1 | Out-String)
  $code = $LASTEXITCODE
  $lines = @($output -split "`r?`n")
  $tailLines = if ($lines.Count -gt 20) { $lines[-20..-1] } else { $lines }
  $tailLines | ForEach-Object { Write-Host $_ }
  $result = [pscustomobject][ordered]@{
    name = $Name
    command = "$Exe $($CmdArgs -join ' ')"
    exitCode = $code
    status = if ($code -eq 0) { "passed" } else { "failed" }
    durationMs = [int]((Get-Date) - $t0).TotalMilliseconds
    tail = $output.Trim()
  }
  Write-Host ("{0}: {1} ({2} ms)" -f $result.status, $Name, $result.durationMs) -ForegroundColor $(if ($code -eq 0) { "Green" } else { "Red" })
  return ,$result
}

$results = [System.Collections.Generic.List[object]]::new()

if (-not $Quick) {
  $profiles = @(
    "postgres","postgis","mysql","mariadb","mongodb","sqlserver","oracle","redis",
    "pgvector","neo4j","qdrant","milvus","tdengine","clickhouse","elasticsearch","trino"
  )
  $upArgs = @("--env-file","docker/.env","-f","docker/compose.yaml")
  foreach ($p in $profiles) { $upArgs += @("--profile", $p) }
  $upArgs += @("up","-d")
  docker compose @upArgs
  if ($LASTEXITCODE -ne 0) { throw "docker compose up failed" }
  # Native GIS addon is gitignored and required by packages/gis native-parity tests.
  $results.Add((Invoke-Gate "build native GIS addon" "pnpm" @("run","build:gis-native")))
  $results.Add((Invoke-Gate "web typecheck" "pnpm" @("run","typecheck")))
  $results.Add((Invoke-Gate "web build" "pnpm" @("run","build")))
}

# Web unit + live Docker tests (11 workspaces)
$results.Add((Invoke-Gate "web all unit + live tests" "pnpm" @("--recursive","--sort","--if-present","--no-bail","run","test")))
# Local GIS audit fixture precedes the alphabetical integration sweep (local-gis-* depend on it)
$results.Add((Invoke-Gate "web local GIS data audit" "pnpm" @("run","test:integration:local-gis-data")))
$results.Add((Invoke-Gate "web local GIS archive audit" "pnpm" @("run","test:integration:local-gis-archives")))
$archiveAudit = Join-Path $root ".cache/local-gis-archive-audit-latest.json"
if (Test-Path $archiveAudit) {
  Copy-Item -LiteralPath $archiveAudit -Destination (Join-Path $root ".cache/local-gis-archive-audit-batch-000.json") -Force
}
# Several local-gis-* scripts pin historical audit snapshot names in .cache (gitignored);
# alias the freshly generated audit so they exercise the same local vector corpus.
$auditCurrent = Join-Path $root ".cache/local-gis-data-audit-current.json"
if (Test-Path $auditCurrent) {
  foreach ($snapshotName in @("local-gis-data-audit-20261119-refresh.json", "local-gis-data-audit-20261102.json", "local-gis-data-audit-20261103-static584.json")) {
    Copy-Item -LiteralPath $auditCurrent -Destination (Join-Path $root ".cache/$snapshotName") -Force
  }
}
# 85 Node integration scripts (real DBs / GDAL / AI model)
$results.Add((Invoke-Gate "web all integration scripts" "node" @("tests/integration/run-all.mjs")))
# Spatial Eval + V1 catalog parity + UI state + protocol codegen check
$results.Add((Invoke-Gate "spatial eval harness" "pnpm" @("exec","vitest","run","--pool=threads","tests/spatial-harness-eval/runner.test.ts","tests/spatial-harness-eval/catalog-v1.test.ts")))
$results.Add((Invoke-Gate "gis-agent-ui tests" "pnpm" @("--filter","@db-studio/gis-agent-ui","run","test")))
$results.Add((Invoke-Gate "harness protocol check" "node" @("scripts/generate-harness-protocol.mjs","--check")))

# Rust compile + unit tests across all crates
$results.Add((Invoke-Gate "rust workspace check" $cargo @("check","--offline","--manifest-path","crates/Cargo.toml","--workspace")))
$rustUnits = @(
  @{ N="rust db-core lib"; A=@("test","--offline","--manifest-path","crates/Cargo.toml","-p","db-core","--lib") },
  @{ N="rust storage-core + contract"; A=@("test","--offline","--manifest-path","crates/Cargo.toml","-p","storage-core") },
  @{ N="rust gis-core"; A=@("test","--offline","--manifest-path","crates/Cargo.toml","-p","gis-core") },
  @{ N="rust map-export"; A=@("test","--offline","--manifest-path","crates/Cargo.toml","-p","map-export") },
  @{ N="rust gis-agent"; A=@("test","--offline","--manifest-path","crates/Cargo.toml","-p","gis-agent") },
  @{ N="rust netdiag"; A=@("test","--offline","--manifest-path","crates/Cargo.toml","-p","netdiag") },
  @{ N="rust ai-core"; A=@("test","--offline","--manifest-path","crates/Cargo.toml","-p","ai-core") },
  @{ N="rust remote-core lib"; A=@("test","--offline","--manifest-path","crates/Cargo.toml","-p","remote-core","--lib") },
  @{ N="rust app-native bin"; A=@("test","--offline","--manifest-path","crates/Cargo.toml","-p","app-native","--bin","db-studio-next") },
  @{ N="rust harness-core"; A=@("test","--offline","--manifest-path","crates/Cargo.toml","-p","harness-core") },
  @{ N="rust harness-runtime (xlsx)"; A=@("test","--offline","--manifest-path","crates/Cargo.toml","-p","harness-runtime","--features","xlsx") },
  @{ N="rust spatial-harness-standalone"; A=@("test","--offline","--manifest-path","crates/Cargo.toml","-p","spatial-harness-standalone") }
)
foreach ($u in $rustUnits) { $results.Add((Invoke-Gate $u.N $cargo $u.A)) }

# Rust #[ignore] live gates (real Docker DBs, GDAL, model, remote SSH/FTP)
$rustIgnored = @(
  @{ N="rust live base engines"; A=@("test","--offline","--manifest-path","crates/Cargo.toml","-p","db-core","--test","live_docker","--","--ignored","--nocapture") },
  @{ N="rust live new engines"; A=@("test","--offline","--manifest-path","crates/Cargo.toml","-p","db-core","--test","live_new_engines","--","--ignored","--nocapture") },
  @{ N="rust live multi engines"; A=@("test","--offline","--manifest-path","crates/Cargo.toml","-p","db-core","--test","multi_engine_live","--","--ignored","--nocapture") },
  @{ N="rust live commercial parity"; A=@("test","--offline","--manifest-path","crates/Cargo.toml","-p","db-core","--test","commercial_parity_live","--","--ignored","--nocapture") },
  @{ N="rust live H drawers"; A=@("test","--offline","--manifest-path","crates/Cargo.toml","-p","db-core","--test","h_live","--","--ignored","--nocapture") },
  @{ N="rust live TLS B16"; A=@("test","--offline","--manifest-path","crates/Cargo.toml","-p","db-core","--test","b16_live","--","--ignored","--nocapture") },
  @{ N="rust live Mongo"; A=@("test","--offline","--manifest-path","crates/Cargo.toml","-p","db-core","--test","mongo_live","--","--ignored","--nocapture") },
  @{ N="rust live P0"; A=@("test","--offline","--manifest-path","crates/Cargo.toml","-p","db-core","--test","p0_live","--","--ignored","--nocapture") },
  @{ N="rust live Redis"; A=@("test","--offline","--manifest-path","crates/Cargo.toml","-p","db-core","--test","redis_live","--","--ignored","--nocapture") },
  @{ N="rust live harness read"; A=@("test","--offline","--manifest-path","crates/Cargo.toml","-p","db-core","--test","harness_read","--","--ignored","--nocapture") },
  @{ N="rust live tabular import (GBK CSV)"; A=@("test","--offline","--manifest-path","crates/Cargo.toml","-p","app-native","--bin","db-studio-next","--","--ignored","live_import_gbk_csv_into_postgis_table","--nocapture") },
  @{ N="rust live GIS/projection"; A=@("test","--offline","--manifest-path","crates/Cargo.toml","-p","gis-core") },
  @{ N="rust remote SSH/FTP E2E"; A=@("test","--offline","--manifest-path","crates/Cargo.toml","-p","remote-core","--test","docker_e2e","--","--ignored","--nocapture") }
)
if (-not $Quick) {
  docker compose -f docker/remote-test-compose.yml up -d
  if ($LASTEXITCODE -ne 0) { Write-Host "WARN: remote-test-compose.yml up failed" -ForegroundColor Yellow }
}
foreach ($u in $rustIgnored) { $results.Add((Invoke-Gate $u.N $cargo $u.A)) }

if ($IncludeOceanBase) {
  docker stop db-studio-oracle-test | Out-Null
  docker compose --env-file docker/.env -f docker/compose.yaml --profile oceanbase up -d
  $results.Add((Invoke-Gate "rust live OceanBase" $cargo @("test","--offline","--manifest-path","crates/Cargo.toml","-p","db-core","--test","live_new_engines","--","--ignored","live_oceanbase_tenant_and_sql","--nocapture")))
  $env:DBSTUDIO_OB_LIVE_TESTS = "1"
  $results.Add((Invoke-Gate "web live OceanBase" "pnpm" @("--filter","@db-studio/database","exec","vitest","run","--dir","src","live-new-engines.test.ts","-t","OceanBase")))
  Remove-Item Env:DBSTUDIO_OB_LIVE_TESTS -ErrorAction SilentlyContinue
  docker stop db-studio-oceanbase-test | Out-Null
  docker start db-studio-oracle-test | Out-Null
}

$win2012Target = "packages/gis/native/gis-native.win32-x64.node"
if (Test-Path $win2012Target) {
  $results.Add((Invoke-Gate "win2012 PE gate" "node" @("scripts/check-win2012-compat.mjs", $win2012Target)))
}

$summary = [ordered]@{
  generatedAt = (Get-Date).ToString("o")
  branch = (git rev-parse --abbrev-ref HEAD).Trim()
  commit = (git rev-parse HEAD).Trim()
  total = $results.Count
  passed = @($results | Where-Object { $_.status -eq "passed" }).Count
  failed = @($results | Where-Object { $_.status -eq "failed" }).Count
  quick = [bool]$Quick
  includeOceanBase = [bool]$IncludeOceanBase
  gates = $results
}
$reportDir = Join-Path $root ".cache"
New-Item -ItemType Directory -Path $reportDir -Force | Out-Null
$reportPath = Join-Path $reportDir ("full-test-report-{0}.json" -f (Get-Date -Format "yyyyMMdd-HHmmss"))
$summary | ConvertTo-Json -Depth 5 | Set-Content -LiteralPath $reportPath -Encoding UTF8
Write-Host "`n=== FULL TEST SUMMARY ===" -ForegroundColor Cyan
Write-Host "Passed: $($summary.passed) / $($summary.total); Failed: $($summary.failed)" -ForegroundColor $(if ($summary.failed -eq 0) { "Green" } else { "Red" })
if ($summary.failed -gt 0) {
  Write-Host "FAILED GATES: $(($results | Where-Object { $_.status -eq 'failed' } | ForEach-Object { $_.name }) -join ', ')" -ForegroundColor Red
}
Write-Host "Report: $reportPath"
if ($summary.failed -gt 0) { exit 1 }
