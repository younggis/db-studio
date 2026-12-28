# Spatial Harness V2 Test Report

Date: 2026-12-28 | Baseline Commit: `8c189bc7822f7202250392e96a98e25e20ae4c8b`

## Automated Verification Summary

| Suite | Command | Result |
|---|---|---|
| **T01 TS V1 Catalog Parity** | `pnpm exec vitest run --pool=threads tests/spatial-harness-eval/catalog-v1.test.ts` | **PASS** (3/3) |
| **T01 Rust V1 Catalog Parity** | `cargo test --offline -p gis-agent --test catalog_v1` | **PASS** (2/2) |
| **T01 Tauri V1 63-Tools** | `cargo test --offline --manifest-path src-tauri/Cargo.toml --lib gis_agent_runtime_reports_all_63_tools` | **PASS** (1/1) |
| **T02 Core Compiler & State Machine** | `cargo test --offline -p harness-core` | **PASS** (7/7: `compile` 4, `transitions` 3) |
| **T02 Protocol Codegen Drift Check** | `node scripts/generate-harness-protocol.mjs --check` | **PASS** (0 drift) |
| **T03 Workspace Security & Windows Junction** | `cargo test --offline -p harness-runtime --test scope` | **PASS** (3/3 incl. real `mklink /J`) |
| **T04 Concurrency, Idempotency & Recovery** | `cargo test --offline -p harness-runtime --test recovery` | **PASS** (2/2) |
| **T05 Stations QA & 50,001-Row Full Scan** | `cargo test --offline -p harness-runtime --test stations` | **PASS** (3/3) |
| **T06 Standalone CLI V1 + V2** | `cargo test --offline -p spatial-harness-standalone` | **PASS** (11 V1 + 1 V2) |
| **T07 Web UI V2 Reducer** | `pnpm --filter @db-studio/gis-agent-ui test` | **PASS** (7/7) |
| **T07 Tauri V2 IPC Dispatch & Cancel** | `cargo test --offline --manifest-path src-tauri/Cargo.toml --lib native_harness` | **PASS** (1/1) |
| **T07 Rust Native Event Merger & Storage** | `cargo test --offline -p app-native harness_panel` & `-p storage-core` | **PASS** (1/1 + 21/21) |
| **T08 Standalone Web V2 HTTP E2E** | `pnpm exec vitest run --pool=threads apps/gis-agent-standalone/src/harness-v2.test.ts` | **PASS** (2/2) |
| **T09 Hybrid GIS & True Difference** | `cargo test --offline -p harness-runtime --features xlsx --test hybrid` | **PASS** (2/2) |
| **T10 FS Tools (#04–#09)** | `cargo test --offline -p harness-runtime --features xlsx --test files` | **PASS** (1/1) |
| **T10 Table & XLSX Roundtrip (#12–#15)** | `cargo test --offline -p harness-runtime --features xlsx --test tables` | **PASS** (1/1) |
| **T11 DB Read-Only Port (#16–#18)** | `cargo test --offline -p harness-runtime --test db_port` & `-p db-core --no-default-features --test harness_read` | **PASS** (5/5 + `db-core`) |
| **T12 Spatial Governance (#19–#23)** | `cargo test --offline -p harness-runtime --test governance` | **PASS** (1/1) |
| **T13 Batch, Word, Chart & Delivery** | `cargo test --offline -p harness-runtime --test delivery` | **PASS** (1/1) |
| **P3 62 General Extension Tools** | `cargo test --offline -p harness-runtime --test general_ext` | **PASS** (2/2) |
| **P4 60 GIS Candidate Tools** | `cargo test --offline -p harness-runtime --test gis_pool` | **PASS** (2/2) |
| **Workspace TypeScript Typecheck** | `pnpm run typecheck` | **PASS** (11/11 packages) |
| **V1 Baseline Regression (TS + Eval)** | `pnpm exec vitest run --pool=threads packages/gis-agent/src tests/spatial-harness-eval/runner.test.ts` | **PASS** (105+ passed) |
