# Spatial Harness V2 Development Progress

Last Updated: 2026-12-28

## Task Status Legend
- `not_started` | `in_progress` | `implemented` | `integrated` | `tested` | `accepted` | `external_blocked`

## Requirements Traceability Matrix

| Task / Phase | Source | Dependencies | Status | Key Modules | Web | Rust | Standalone | Notes |
|---|---|---|---|---|---|---|---|---|
| **T01** V1 Baseline Lock | Plan §9 T01 | — | `accepted` | `tests/spatial-harness-eval/fixtures/v1/gis-tools.json`, `catalog-v1.test.ts`, `crates/gis-agent/tests/catalog_v1.rs` | Pass (3/3) | Pass (2/2 + Tauri 1/1) | Pass (CLI 1/1) | 63/63 locked; `gis_find_duplicates` L1/L2 diff documented |
| **T02** Core Catalog, Protocol & Compiler | Plan §9 T02 | T01 | `accepted` | `crates/harness-core/`, `contracts/harness/v2/`, `scripts/generate-harness-protocol.mjs`, `packages/gis-agent-ui/src/harness/protocol.generated.ts` | Pass (typecheck + `--check`) | Pass (7/7) | Pass | Zero-IO pure Rust core; protocol codegen verified |
| **T03** Workspace & Resource Binding | Plan §9 T03 | T02 | `accepted` | `crates/harness-runtime/src/{workspace,ports}.rs`, `tests/scope.rs` | Shared | Pass (3/3) | Shared | Includes Windows `mklink /J` junction rejection, SHP/TAB companions |
| **T04** Execution, Persistence, Approval & Artifacts | Plan §9 T04 | T03 | `accepted` | `crates/harness-runtime/src/{registry,service,store,artifacts}.rs`, `migrations/0001_init.sql`, `tests/recovery.rs` | Shared | Pass (2/2) | Shared | 4-thread concurrent approval race `accepted==1 && exec==1`; `EFFECT_UNKNOWN` no-replay |
| **T05** First Offline Workflow (CSV -> HTML + ZIP) | Plan §9 T05 | T04 | `accepted` | `crates/harness-runtime/src/tools/{table,verify,report}.rs`, `tests/stations.rs` | Shared | Pass (3/3) | Shared | Verified Plan §7.1 + 50,001-row R4 full-scan + failed assertion skip |
| **T06** Standalone CLI v2 & PlannerPort | Plan §9 T06 | T05 | `accepted` | `crates/spatial-harness-standalone/src/v2.rs`, `crates/harness-runtime/src/planner.rs`, `tests/v2.rs` | N/A | Pass (1/1) | Pass (11 V1 + 1 V2) | Isolated from V1 `jobs_v1`; zero-layer offline stations workflow verified |
| **T07** Dual Desktop (Tauri + app-native) & Task Center | Plan §9 T07 | T05, T06 | `accepted` | `packages/gis-agent-ui/src/harness/`, `src-tauri/src/native_harness.rs`, `crates/app-native/src/harness_panel.rs`, `task-center.ts`, `storage-core/src/workbench.rs` | Pass (`state.test.ts` + Tauri `native_harness`) | Pass (`harness_panel` + `storage-core` 21/21) | N/A | Event dedup/gap resync, async background step dispatch, Task Center `harness-run` |
| **T08** Standalone Web V2 & Portable Package | Plan §9 T08 | T06, T07 | `accepted` | `apps/gis-agent-standalone/src/{harness-v2.ts,web/HarnessV2.tsx,harness-v2.test.ts}` | Pass (2/2 E2E) | N/A | Pass (2/2 E2E) | 503 disabled, 404 cross-session, 409 stale revision, 422 mismatch, real PKZIP download |
| **T09** Full-Scan GIS Tool Adapters | Plan §9 T09 | P1a | `accepted` | `crates/harness-runtime/src/tools/{gis_geom.rs,gis.rs}`, `tests/hybrid.rs` | Shared | Pass (2/2) | Shared | Plan §7.2 `oneToMany` left join (4 rows / 3 stations), `input==valid+rejected`, true `gis_difference` 100-40=60 |
| **T10** Filesystem & Local Table / Excel Tools | Plan §9 T10 | P1a | `accepted` | `crates/harness-runtime/src/tools/{fs.rs,table/{query,join,compare,xlsx}.rs}`, `tests/{files,tables}.rs` | Shared | Pass (2/2) | Shared | Tools #04–#09, #12–#15 + pure-Rust OOXML XLSX roundtrip (Chinese, `"001"`, `"=1+1"`) |
| **T11** Read-Only Database Tools & Port | Plan §9 T11 | P1a | `accepted` | `crates/db-core/src/harness_read.rs`, `crates/harness-runtime/src/tools/db.rs`, `tests/{harness_read,db_port}.rs` | Shared | Pass (5/5 + `db-core`) | Gated (no DB port) | SQLite `SQLITE_OPEN_READ_ONLY`, allowlist, cancellation, sample rejected by `db_export` |
| **T12** Spatial Governance Tools | Plan §9 T12 | T09 | `accepted` | `crates/harness-runtime/src/tools/gis_governance.rs`, `tests/governance.rs` | Shared | Pass (1/1) | Shared | Tools #19–#23; originals preserved (SHA-256 verified), ambiguous dangles not auto-connected |
| **T13** Batch Orchestration, Word, Chart & Delivery | Plan §9 T13 | T10, T12 | `accepted` | `crates/harness-runtime/src/{batch.rs,tools/{word,chart}.rs}`, `tests/delivery.rs` | Shared | Pass (1/1) | Shared | Tools #24, #26, #28; failFast/continueOnError, OOXML `.docx` readback + placeholder gate, SVG chart |
| **P3** Extended General Harness Capabilities | Plan §11.2 | T10–T13 | `accepted` | `crates/harness-runtime/src/tools/general_ext.rs`, `tests/general_ext.rs` | Shared | Pass (2/2) | Shared | All 62 Plan §11.2 tools registered & verified; `web_*`/`browser_*`/`exec_*` strictly capability-gated |
| **P4** Full 60 GIS Candidate Tools | Plan §11.1 | T09, T12 | `accepted` | `crates/harness-runtime/src/tools/{gis_governance,gis_pool,gis_pool_advanced}.rs`, `tests/gis_pool.rs` | Shared | Pass (2/2) | Shared | All 60 Plan §11.1 GIS candidate tools registered & verified (Dijkstra, DBSCAN, Moran's I, NDVI, Viewshed, Atlas) |
