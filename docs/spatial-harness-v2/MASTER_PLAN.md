# Spatial Harness V2 Master Plan

- **Baseline Commit**: `8c189bc7822f7202250392e96a98e25e20ae4c8b` (`main`)
- **Primary Spec**: `docs/superpowers/plans/2026-12-27-spatial-harness-runtime.md`
- **Architecture SSOT**: `docs/spatial-harness-architecture-and-spec.md`
- **Dual-Edition Policy**: `AGENTS.md`, `docs/dual-edition-maintenance.md`, `docs/parity-audit/feature-inventory.md`
- **Target**: Upgrade Spatial Harness into a full-featured, dual-edition (`web` + `rust` + standalone Web + standalone Rust CLI) Agent Harness Runtime supporting `spatial`, `general`, and `hybrid` task modes, all P0–P4 phases, T01–T13 tasks, 30 core V2 tools, 60 GIS candidate tools, and general harness extensions.

## Execution Roadmap & Dependencies

| Phase | Tasks | Scope | Key Deliverables |
|---|---|---|---|
| **P0 · Runtime Foundation** | T01, T02, T03, T04 | `[shared]` `[web+rust]` | V1 63-tool snapshot & parity lock; `crates/harness-core` (catalog, resource, plan, policy, run, event, error, compile_plan, transition); protocol JSON Schema + TS codegen (`contracts/harness/v2/`, `protocol.generated.ts`); `crates/harness-runtime` (workspace, bindings, SQLite store, runner, artifacts, checkpoints, crash recovery) |
| **P1a · First Offline General Pipeline** | T05, T06, T07, T08 | `[shared]` `[web+rust]` | Zero-layer CSV workflow (`table_read`, `table_profile`, `verify_assert`, `doc_create_html`, `artifact_package`, `artifact_list`, `tool_search`, `tool_describe`, `tool_capabilities`); CLI `v2` subcommands + `PlannerPort`; Tauri IPC + React `HarnessPanel` + `app-native` `harness_panel` + Task Center integration; Standalone Web V2 API + UI + portable package tests |
| **P1b · Data Processing & Hybrid Tasks** | T09, T10, T11 | `[shared]` `[web+rust]` | Full-scan GIS adapters (`gis_xy_to_points`, `gis_spatial_join` with oneToMany/first, `gis_difference` true geometry, `gis_group_stats`, `gis_topology_check`); FS tools (`fs_list/glob/search/read/write/archive`); Table & Excel tools (`table_read` XLSX, `table_query`, `table_join`, `table_compare`, `table_write_excel`); Read-only DB tools (`db_describe_table`, `db_query`, `db_export`) via `DatabasePort` + `db-core::harness_read` |
| **P2 · Spatial Governance & Delivery** | T12, T13 | `[shared]` `[web+rust]` | Spatial governance (`gis_snap_geometry`, `gis_fix_dangles`, `gis_compare_layers`, `gis_detect_changes`, `gis_repair_encoding`); Batch orchestration (`batch_run`), Word/Chart delivery (`doc_create_word`, `viz_chart`), lineage-to-workflow template compilation |
| **P3 · External & Extended General Capabilities** | P3-FS/Table/DB, P3-Doc/Image/Knowledge, P3-Web/Browser, P3-Exec, P3-Memory/Artifacts/Workflow | `[shared]` `[web+rust]` | Extended FS/Table/DB ops; Document/PDF/Image/Knowledge tools; Gated Network/Browser & Isolated Code Execution adapters; Memory/Skill/Artifact/Diagnosis/Workflow/Multi-Agent/MCP tools |
| **P4 · Full 60 GIS Candidate Pool & Automation** | P4-Quality, P4-Clean, P4-Change, P4-Network, P4-Stats, P4-Location, P4-Raster, P4-Service, P4-BigData, P4-Cartography | `[shared]` `[web+rust]` | All 60 GIS candidate tools from Ch. 11.1 implemented or verified via typed adapters, backed by real algorithms and tests |
| **Final Verification & Acceptance** | A01–A09 + Full Gates | `[shared]` `[web+rust]` | All Rust/TS unit, contract, integration, 50,001-row/64MiB scale, crash recovery, V1 regression, `check:win2012`, and dual-edition parity audit |

## Non-Negotiable Constraints

1. **V1 Compatibility**: Keep all 63 V1 GIS tools, V1 CLI `jobs_v1`, Tauri `gis-agent:*`, standalone `/api/runs` and `/api/rust/tasks` working untouched.
2. **Cargo & Legacy Safety**: Keep `lto = false` and `build-override.strip = "none"` in `crates/Cargo.toml` and `src-tauri/Cargo.toml`; Rust 1.82 compatible; WebView2 109 / Node 18 / Win Server 2012 R2 safe.
3. **Security & Isolation**: No OS paths, credentials, or approvals in model params, public events, or portable templates. Strict L1/L2/L3 approval binding with input digests and atomic consumption.
4. **Full Data Integrity**: Never treat preview samples as full datasets; streaming/batched processing with explicit completeness flags.
5. **No Placeholders**: Every registered V2 tool must have a real, tested executor implementation.
