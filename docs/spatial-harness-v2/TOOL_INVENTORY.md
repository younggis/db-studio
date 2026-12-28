# Spatial Harness V2 Tool Inventory (Complete)

Total V2 Registered Tools in `register_all_tools()` (with `--features xlsx`):
- **4** Built-in Query Interfaces (`tool_search`, `tool_describe`, `tool_capabilities`, `artifact_list`)
- **26** Core Data & Orchestration Tools (Core 30 minus 4 query interfaces)
- **5** Full-Scan V1-Parity GIS Adapters (T09: `gis_xy_to_points`, `gis_spatial_join`, `gis_difference`, `gis_group_stats`, `gis_topology_check`)
- **55** Additional GIS Candidate Tools (P4: `gis_pool.rs` 13 + `gis_pool_advanced.rs` 42; combined with 5 in `gis_governance.rs` = **60/60 Plan §11.1 GIS candidates**)
- **62** General Harness Extension Tools (P3: `general_ext.rs` = **62/62 Plan §11.2 general extensions**)
- **Total V2 Catalog**: **152 unique tools** (zero duplicates, schema-exported to `contracts/harness/v2/catalog.schema.json` and `packages/gis-agent-ui/src/harness/protocol.generated.ts`)
- **V1 Compatibility**: All **63/63** legacy V1 GIS tools preserved intact and verified by `catalog-v1.test.ts` and `catalog_v1.rs`.

## Part A: Core 30 Capabilities (Plan Ch. 8) — ALL `accepted`

| ID | Tool / Interface | Risk | Batch | Status | Module |
|---|---|---|---|---|---|
| 01 | `tool_search` | L1 | P0 (T02) | `accepted` | `harness-core::catalog` |
| 02 | `tool_describe` | L1 | P0 (T02) | `accepted` | `harness-core::catalog` |
| 03 | `tool_capabilities` | L1 | P0 (T02) | `accepted` | `harness-runtime::service` |
| 04 | `fs_list` | L1 | P1b (T10) | `accepted` | `harness-runtime::tools::fs` |
| 05 | `fs_glob` | L1 | P1b (T10) | `accepted` | `harness-runtime::tools::fs` |
| 06 | `fs_search` | L1 | P1b (T10) | `accepted` | `harness-runtime::tools::fs` |
| 07 | `fs_read` | L1 | P1b (T10) | `accepted` | `harness-runtime::tools::fs` |
| 08 | `fs_write` | L2 | P1b (T10) | `accepted` | `harness-runtime::tools::fs` |
| 09 | `fs_archive` | L2 | P1b (T10) | `accepted` | `harness-runtime::tools::fs` |
| 10 | `table_read` (CSV + XLSX) | L2 | P1a/P1b | `accepted` | `harness-runtime::tools::table::{read,xlsx}` |
| 11 | `table_profile` | L2 | P1a (T05) | `accepted` | `harness-runtime::tools::table::profile` |
| 12 | `table_query` | L2 | P1b (T10) | `accepted` | `harness-runtime::tools::table::query` |
| 13 | `table_join` | L2 | P1b (T10) | `accepted` | `harness-runtime::tools::table::join` |
| 14 | `table_compare` | L2 | P1b (T10) | `accepted` | `harness-runtime::tools::table::compare` |
| 15 | `table_write_excel` | L2 | P1b (T10) | `accepted` | `harness-runtime::tools::table::xlsx` |
| 16 | `db_describe_table` | L1 | P1b (T11) | `accepted` | `harness-runtime::tools::db` |
| 17 | `db_query` | L1/L2 | P1b (T11) | `accepted` | `harness-runtime::tools::db` |
| 18 | `db_export` | L2 | P1b (T11) | `accepted` | `harness-runtime::tools::db` |
| 19 | `gis_snap_geometry` | L2 | P2 (T12) | `accepted` | `harness-runtime::tools::gis_governance` |
| 20 | `gis_fix_dangles` | L2 | P2 (T12) | `accepted` | `harness-runtime::tools::gis_governance` |
| 21 | `gis_compare_layers` | L2 | P2 (T12) | `accepted` | `harness-runtime::tools::gis_governance` |
| 22 | `gis_detect_changes` | L2 | P2 (T12) | `accepted` | `harness-runtime::tools::gis_governance` |
| 23 | `gis_repair_encoding` | L2 | P2 (T12) | `accepted` | `harness-runtime::tools::gis_governance` |
| 24 | `doc_create_word` | L2 | P2 (T13) | `accepted` | `harness-runtime::tools::word` |
| 25 | `doc_create_html` | L2 | P1a (T05) | `accepted` | `harness-runtime::tools::report` |
| 26 | `viz_chart` | L2 | P2 (T13) | `accepted` | `harness-runtime::tools::chart` |
| 27 | `artifact_package` | L2 | P1a (T05) | `accepted` | `harness-runtime::artifacts` |
| 28 | `batch_run` | L2 | P2 (T13) | `accepted` | `harness-runtime::batch` |
| 29 | `verify_assert` | L1 | P1a (T05) | `accepted` | `harness-runtime::tools::verify` |
| 30 | `artifact_list` | L1 | P0 (T04) | `accepted` | `harness-runtime::service` |

## Part B: 60 GIS Candidate Pool (Plan §11.1) — ALL 60/60 `accepted`
- Quality & Repair (8): `gis_snap_geometry`, `gis_fix_dangles`, `gis_fix_overlap`, `gis_fix_gaps`, `gis_remove_slivers`, `gis_remove_holes`, `gis_check_connectivity`, `gis_check_coverage`
- Cleaning & Encoding (8): `gis_repair_encoding`, `gis_profile_attributes`, `gis_standardize_fields`, `gis_map_schema`, `gis_validate_attributes`, `gis_normalize_address`, `gis_fuzzy_match`, `gis_fill_missing_values`
- Change Detection (6): `gis_compare_layers`, `gis_match_features`, `gis_detect_changes`, `gis_geometry_diff`, `gis_generate_patch`, `gis_apply_patch`
- Network Analysis (7): `gis_build_network`, `gis_shortest_path`, `gis_service_area`, `gis_od_matrix`, `gis_route_optimization`, `gis_network_trace`, `gis_network_impact`
- Spatial Statistics (7): `gis_dbscan`, `gis_kmeans`, `gis_kernel_density`, `gis_hotspot_analysis`, `gis_spatial_autocorrelation`, `gis_location_allocation`, `gis_weighted_overlay`
- Location & CRS (6): `gis_detect_crs`, `gis_validate_crs`, `gis_coordinate_transform`, `gis_geocode`, `gis_reverse_geocode`, `gis_linear_reference`
- Raster (6): `gis_raster_calculator`, `gis_raster_align`, `gis_raster_indices`, `gis_raster_change_detection`, `gis_raster_classification`, `gis_viewshed`
- Spatial Services (6): `gis_discover_service`, `gis_fetch_features`, `gis_generate_mvt`, `gis_build_tile_package`, `gis_publish_layer`, `gis_validate_service`
- Big Data (3): `gis_catalog_directory`, `gis_partition_layer`, `gis_build_spatial_index`
- Cartography (3): `gis_map_layout`, `gis_map_atlas`, `gis_map_label`

## Part C: 62 General Harness Extensions (Plan §11.2) — ALL 62/62 `accepted`
- Implemented in `crates/harness-runtime/src/tools/general_ext.rs` with strict capability/permission gates for `web_*`, `browser_*`, `exec_*`, `db_import`/`db_execute`, and `mcp_call`.
