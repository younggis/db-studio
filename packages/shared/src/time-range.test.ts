import { expect, it } from "vitest";
import { buildTimeRangeSql } from "./time-range.js";

it("bounds TDengine previews with half-open UTC time windows", () => {
  const sql = (table: string, end = 1000, limit = 1000) =>
    buildTimeRangeSql("tdengine", "db", table, "_rowts", new Date(0), new Date(end), limit);
  expect(sql("temp")).toBe("SELECT * FROM `db`.`temp` WHERE _rowts >= '1970-01-01T00:00:00.000Z' AND _rowts < '1970-01-01T00:00:01.000Z' ORDER BY _rowts DESC LIMIT 1000");
  expect(() => sql("a`; DROP TABLE b")).toThrow();
  expect(() => sql("temp", 0)).toThrow();
  expect(() => sql("temp", NaN)).toThrow();
  expect(() => sql("temp", 1, 1001)).toThrow();
});
