// `node:sqlite` for the Windows Server 2012 R2 sidecar.
//
// The sidecar normally uses Node's built-in SQLite, which arrived in Node 22.
// The R2 kernel cannot run Node 22, so the legacy channel ships Node 18 and
// bundles this shim instead: the same `DatabaseSync` surface the adapter uses,
// implemented over `better-sqlite3`. It mirrors
// `apps/desktop/legacy/sqlite.cjs`, which has been the Electron 22 legacy
// substitute for the same reason.
import Sqlite from "better-sqlite3";

function modernRow(row) {
  if (!row) return row;
  for (const [key, value] of Object.entries(row)) {
    if (typeof value !== "bigint") continue;
    const number = Number(value);
    if (!Number.isSafeInteger(number)) {
      throw new RangeError("SQLite integer cannot be represented as a JavaScript number");
    }
    row[key] = number;
  }
  return row;
}

export class DatabaseSync {
  constructor(filename, { readOnly = false } = {}) {
    this.database = new Sqlite(filename, { readonly: readOnly });
    this.database.defaultSafeIntegers(true);
  }

  get isOpen() { return this.database.open; }
  location() { return this.database.memory ? null : this.database.name; }
  exec(sql) { this.database.exec(sql); }
  close() { this.database.close(); }

  prepare(sql) {
    const statement = this.database.prepare(sql);
    return {
      setReturnArrays: enabled => statement.raw(enabled),
      columns: () => statement.reader ? statement.columns() : [],
      get: (...bindings) => modernRow(statement.get(...bindings)),
      all: (...bindings) => statement.all(...bindings).map(modernRow),
      run: (...bindings) => statement.run(...bindings),
      *iterate(...bindings) {
        for (const row of statement.iterate(...bindings)) yield modernRow(row);
      },
    };
  }
}

export default { DatabaseSync };
