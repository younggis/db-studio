// Shared listing ceilings for the desktop renderer.
//
// The object browser and the various table pickers read the catalog of a
// schema. On a large server (a Citus cluster with one child row per shard,
// or simply a schema with thousands of tables) an unbounded read stalls the
// IPC boundary and the renderer.
//
// `OBJECT_BROWSER_TABLE_LIMIT` matches the compiled vendor shell, which
// already requests `{ limit: 2000 }`. `PICKER_TABLE_LIMIT` is used by the
// narrower pickers, where a truncated list is still useful as long as the
// user is told that the list was cut short.
export const OBJECT_BROWSER_TABLE_LIMIT = 10_000;

/** Ceiling for focused pickers (transfer target, sync source/target, …). */
export const PICKER_TABLE_LIMIT = 10_000;
