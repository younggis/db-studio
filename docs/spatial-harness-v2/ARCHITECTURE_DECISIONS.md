# Spatial Harness V2 Architecture Decisions (ADR Log)

## ADR-001: Dual-Crate Shared Kernel (`harness-core` + `harness-runtime`)
- **Context**: Existing V1 Spatial Harness mixes GIS-specific `LayerHandle` and `AgentSession` logic across Tauri, `app-native`, standalone CLI, and TS engine.
- **Decision**: Introduce `crates/harness-core` (pure data contracts, plan compiler, state transitions, policy/risk rules; zero I/O/GDAL/DB/UI deps) and `crates/harness-runtime` (workspace/grant bindings, SQLite store, runner, artifacts, tool executors, host ports).
- **Consequences**: V1 remains untouched and 100% backward compatible; V2 tools are authored once in Rust and exposed consistently to Tauri, `app-native`, standalone CLI, and standalone Web.

## ADR-002: Single Source of Truth Protocol Codegen
- **Context**: Preventing schema drift across Rust, TypeScript, IPC, HTTP, and CLI.
- **Decision**: Rust serde types in `harness-core` (and executor schemas in `harness-runtime`) export JSON Schemas to `contracts/harness/v2/`, which `scripts/generate-harness-protocol.mjs` compiles into `packages/gis-agent-ui/src/harness/protocol.generated.ts`. Verified via `--check` in CI.

## ADR-003: Zero-Dependency / Workspace-Aligned Crates for Offline & Rust 1.82 Safety
- **Context**: `crates/Cargo.toml` has `lto = false` and `strip = "none"` for Win Server 2012 R2 compatibility; workspace already uses `serde`, `serde_json`, `rusqlite 0.32 (bundled)`, `sha2`, `uuid`, `chrono`, `thiserror`.
- **Decision**: Reuse existing workspace crate versions wherever possible (e.g., `rusqlite`, `sha2`, `serde`, `uuid`, `chrono`) and implement lightweight pure-Rust CSV/ZIP/HTML/XLSX/DOCX/SVG/Chart writers or reuse already-cached crates so offline builds remain fast, small, and dependency-clean.
