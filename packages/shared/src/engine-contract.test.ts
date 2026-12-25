import { readFileSync } from "node:fs";
import { expect, it } from "vitest";
import { databaseEngines, getEngineCapabilities, getEngineDefaultPort, getEngineDisplayName, type DatabaseEngine } from "./index.js";

// Also consumed by crates/storage-core/tests/engine_contract.rs.
const fixture = new URL("../../../tests/fixtures/engine-contract.json", import.meta.url);
const engines: Array<{
  engine: DatabaseEngine;
  name: string;
  port: number;
  rowCountMode: string;
  enabled: string[];
}> = JSON.parse(readFileSync(fixture, "utf8"));

it.each(engines)("respects the shared engine contract for $engine", ({ engine, name, port, rowCountMode, enabled }) => {
  expect(databaseEngines.filter(id => id === engine)).toHaveLength(1);
  expect(getEngineDisplayName(engine)).toBe(name);
  expect(getEngineDefaultPort(engine)).toBe(port);
  const caps = getEngineCapabilities(engine);
  expect(caps.rowCountMode).toBe(rowCountMode);
  const active = Object.entries(caps)
    .filter(([, value]) => value === true)
    .map(([key]) => key.replace(/[A-Z]/g, letter => "_" + letter.toLowerCase()).replace(/^supports_/, ""));
  expect(active.sort()).toEqual([...enabled].sort());
});
