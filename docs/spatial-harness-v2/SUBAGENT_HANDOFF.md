# Subagent Handoff & Parallel Coordination Log

## Active Parallel Assignments (2026-12-27)

| Subagent Role | Conversation ID | Scope | Owned Files |
|---|---|---|---|
| **T10 FS and Table Engineer** | `925e8490-3bc3-482e-b332-b92cbc81b53b` | Tools #04–#09, #10 (XLSX), #12–#15 | `crates/harness-runtime/src/tools/fs.rs`, `tools/table/{query,join,compare,xlsx}.rs`, `tests/{files,tables}.rs` |
| **T11 DB Read Engineer** | `bb242e54-888d-43be-a772-1cf728be44d0` | `db-core::harness_read` + Tools #16–#18 | `crates/db-core/src/harness_read.rs`, `crates/db-core/tests/harness_read.rs`, `crates/harness-runtime/src/tools/db.rs`, `crates/harness-runtime/tests/db_port.rs` |
| **P3 General Extensions Engineer** | `87575069-0d67-4a23-b185-23a1bf3e6340` | Plan §11.2 (62 General Harness extension tools) | `crates/harness-runtime/src/tools/general_ext.rs`, `crates/harness-runtime/tests/general_ext.rs` |
| **P4 60 GIS Candidate Pool Engineer** | `ceedbec1-57cf-4498-9ac8-e7c4729b44ec` | Plan §11.1 (remaining 55 GIS candidate tools -> 60 total with `gis_governance.rs`) | `crates/harness-runtime/src/tools/gis_pool.rs`, `crates/harness-runtime/tests/gis_pool.rs` |

## Coordinator Owned Files
- `crates/harness-runtime/src/tools/{mod.rs,table/mod.rs,gis_geom.rs,gis.rs,gis_governance.rs,word.rs,chart.rs}`
- `crates/harness-runtime/src/{lib.rs,batch.rs,service.rs,store.rs,workspace.rs,artifacts.rs}`
- `crates/harness-runtime/tests/{scope,recovery,stations,hybrid,governance,delivery}.rs`
- All host adapters (`spatial-harness-standalone`, `src-tauri`, `app-native`, `packages/gis-agent-ui`, `apps/gis-agent-standalone`)
