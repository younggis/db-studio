// Validates the deduplicated user-feedback regression catalog.
// Run via `pnpm run test:regression-catalog`.
import { readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import assert from "node:assert/strict";

const dir = path.dirname(fileURLToPath(import.meta.url));
const markdown = readFileSync(path.join(dir, "regression-user-feedback.md"), "utf8");
const lines = markdown.split(/\r?\n/);

const caseHeader = /^### (UF-\d{3})\s+(.+)$/;
const cases = [];
let current = null;
for (const line of lines) {
  const match = line.match(caseHeader);
  if (match) {
    current = { id: match[1], title: match[2].trim(), fields: new Set() };
    cases.push(current);
    continue;
  }
  if (!current) continue;
  const field = line.match(/^\s*-\s*\*\*(分类|影响范围|来源|复现步骤|预期结果|自动化覆盖)\*\*[：:]/);
  if (field) current.fields.add(field[1]);
}

assert.ok(cases.length > 0, "regression catalog must contain user-feedback cases");

const ids = new Set();
const titles = new Set();
const required = ["分类", "影响范围", "来源", "复现步骤", "预期结果", "自动化覆盖"];
for (const item of cases) {
  assert.ok(!ids.has(item.id), `duplicate case id: ${item.id}`);
  ids.add(item.id);
  const normalizedTitle = item.title.replace(/\s+/g, "").toLowerCase();
  assert.ok(!titles.has(normalizedTitle), `duplicate case title: ${item.title}`);
  titles.add(normalizedTitle);
  for (const field of required) {
    assert.ok(item.fields.has(field), `${item.id} missing required field: ${field}`);
  }
}

for (let i = 0; i < cases.length; i += 1) {
  assert.equal(cases[i].id, `UF-${String(i + 1).padStart(3, "0")}`, `case ids must be sequential at ${cases[i].id}`);
}

console.log(`user-feedback regression catalog OK: ${cases.length} unique cases`);
