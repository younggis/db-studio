# Spatial Harness V2 Acceptance Report

Status: **ACCEPTED (All Automated Gates Passed)** — 2026-12-28
Baseline Commit: `8c189bc7822f7202250392e96a98e25e20ae4c8b`

## Acceptance Matrix (Plan §10.1 A01–A09)

| ID | Area | Web / Tauri | Rust Native | Standalone CLI | Standalone Web | Evidence |
|---|---|---|---|---|---|---|
| **A01** | V1 Regression (63 tools) | PASS | PASS | PASS | PASS | `catalog-v1.test.ts` (3/3), `catalog_v1.rs` (2/2), Tauri `gis_agent_runtime_reports_all_63_tools`, CLI `cli.rs` (11/11) |
| **A02** | General Workflow (7.1 CSV -> HTML/ZIP) | PASS | PASS | PASS | PASS | `stations.rs` (3/3), `v2.rs` (1/1), `harness-v2.test.ts` (2/2), `native_harness` (1/1) |
| **A03** | Hybrid Workflow (7.2 CSV + Polygon) | PASS | PASS | PASS | PASS | `hybrid.rs` (2/2: `oneToMany` left join 4 rows / 3 stations, `input == valid + rejected`, true `gis_difference` area 60) |
| **A04** | Resource Security & Approval Binding | PASS | PASS | PASS | PASS | `scope.rs` (3/3 incl. Windows `mklink /J` junction, SHP/TAB companions, revocation, `INPUT_CHANGED`) |
| **A05** | Recovery, Cancellation & Crash Safety | PASS | PASS | PASS | PASS | `recovery.rs` (2/2: 4-thread race `accepted==1 && exec==1`, `EFFECT_UNKNOWN` no-replay), `state.test.ts`, `harness_panel` |
| **A06** | Scale & Integrity (50,001 rows) | PASS | PASS | PASS | PASS | `stations.rs::t05_r4_50001_rows_full_scan_catches_missing_value_on_last_row` (1.29s) |
| **A07** | Database Read-Only & Streaming | PASS (SQLite) | PASS (SQLite) | Gated (no DB port) | Gated | `db_port.rs` (5/5), `db-core/tests/harness_read.rs`; remote PostGIS/MySQL/Oracle marked external |
| **A08** | Model Planning, Offline & Legacy Deploy | PASS | PASS | PASS | PASS | Zero-model offline workflow verified; `lto=false`, `strip="none"` preserved; `pnpm run typecheck` (11/11) |
| **A09** | Extended Tools (30 Core + 60 GIS + 62 General) | PASS | PASS | PASS | PASS | `files.rs`, `tables.rs` (XLSX roundtrip), `governance.rs`, `delivery.rs`, `general_ext.rs` (62/62), `gis_pool.rs` (60/60) |


## 2026-12-28 磁盘清理后完整打包与便携包 Edge E2E 复验

- **空间清理**：清理 `crates/target/debug`（41.49 GB）、`src-tauri/target/debug`（8.96 GB）与 `src-tauri/target/release`（10.11 GB），释放 `F:` 盘 **50.66 GB** 空间。
- **全仓 Web 构建**：`pnpm run typecheck` + `pnpm run build`（11/11 子包，含 `apps/desktop`、`apps/gis-agent-standalone`、`apps/tauri-sidecar`、`apps/cli`）**PASS**。
- **全量 Web/TS 测试**：17/17 文件（116 passed）+ 独立 Web V2 E2E `harness-v2.test.ts`（2/2，0 skipped）**PASS**；协议漂移检查 `generate-harness-protocol.mjs --check` **PASS**。
- **全量 Rust 构建与测试（`F:` 原生目录）**：
  - `cargo build --release --offline -p spatial-harness-standalone` **PASS**
  - `cargo check --offline -p gis-core -p gis-node -p app-native` **PASS**
  - `harness-core` (7/7) + `harness-runtime --features xlsx` (22/22) + `gis-agent --test catalog_v1` (2/2) + `spatial-harness-standalone` (11 V1 + 1 V2) + `storage-core` (21/21) + `db-core --no-default-features --test harness_read` (6/6) **全部 PASS**。
- **独立便携包打包与无头 Edge E2E 验收**：
  - 产物：`release-native/v2/spatial-harness-0.1.0-win64-web.zip`（**96.14 MB**，SHA-256 `3A7E1276E3F010941B6224F0AD8DC9B0DBD4D4F0A9DB04C8BF3DE8CDD13EC860`）
  - `python scripts/test-spatial-harness-portable.py`：**PASS** (`portable launch, two approvals, layer overlay, selection, CLI template approval gate, both downloads, reload, cleanup and two-input clip`)
  - `node scripts/check-win2012-compat.mjs crates/target/release/spatial-harness.exe`：标准（非 legacy）编译产物按预期报告 `bcryptprimitives.dll!ProcessPrng`（`win2012` legacy 通道需使用 `scripts/package-tauri.mjs --channel legacy` 的 `RUSTFLAGS` 单独构建，与基线文档一致）。
