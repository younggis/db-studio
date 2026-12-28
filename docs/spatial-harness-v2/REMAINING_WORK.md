# Spatial Harness V2 Remaining Work & External Boundaries

All P0, P1a, P1b, P2, P3, and P4 implementation tasks (T01–T13, Core 30, 60 GIS Candidate Tools, 62 General Extensions) and automated tests are **complete**.

## Explicitly Recorded External / Environment Verification Boundaries
1. **Real Remote Database Instances (PostGIS / MySQL / SQL Server / Oracle)**: `db_describe_table`, `db_query`, `db_export`, and `db-core::harness_read` are verified against real embedded SQLite (`SQLITE_OPEN_READ_ONLY`); remote DB engines require live database containers/instances for integration testing.
2. **Real External LLM Providers**: `PlannerPort` and fixed/local planners are verified offline without credentials; live commercial LLM planning requires explicit user API credentials.
3. **Optional External Hosts (`web_*`, `browser_*`, `exec_*`, `mcp_call`)**: Tools are registered and strictly capability/permission-gated (verified rejected when host features are disabled); actual headless browser / isolated Python/shell worker execution requires host-side worker provisioning.
4. **Windows Server 2012 R2 & Portable ZIP Installer**: Cargo release flags (`lto = false`, `strip = "none"`) and WebView2 109 / Node 18 compatibility are preserved; full portable ZIP packaging and physical Server 2012 R2 boot require running `scripts/package-spatial-harness.ps1` and `scripts/check-win2012-compat.mjs <built-binary>` on a drive with sufficient free disk space (note: `F:` currently has ~0.12 GB free, so `CARGO_TARGET_DIR` on `C:` was used for Rust builds/tests).
