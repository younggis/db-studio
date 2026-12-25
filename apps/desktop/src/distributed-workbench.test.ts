import { describe, expect, it } from "vitest";
import { initialConnectionValues } from "./connection-form-values";
import { buildTablePreviewSql, buildViewDefinitionQuery, greenplumCreateStatement } from "./table-data-edit";
import { navicatTransform } from "./tree-navicat";

describe("distributed SQL and time series workbench", () => {
  it("uses the correct preview quoting, row ceiling and parameterized view definition", () => {
    expect(buildTablePreviewSql("oceanbase", "app", "a`b", 2000)).toContain("`app`.`a``b`\nLIMIT 1000");
    expect(buildTablePreviewSql("tdengine", "iot", "meters")).toContain("`iot`.`meters`");
    expect(buildTablePreviewSql("greenplum", "dwh", "orders")).toContain('"dwh"."orders"');
    expect(buildViewDefinitionQuery("greenplum", "a", "b")).toEqual(buildViewDefinitionQuery("postgres", "a", "b"));
    expect(buildViewDefinitionQuery("oceanbase", "a", "b")).toEqual(buildViewDefinitionQuery("mysql", "a", "b"));
  });

  it("includes known distribution policies in DDL without inventing a missing policy", () => {
    const create = 'CREATE TABLE "t" (id int, "a""b" text);';
    for (const policy of ['DISTRIBUTED BY (id, "a""b")', "DISTRIBUTED RANDOMLY", "DISTRIBUTED REPLICATED"]) {
      expect(greenplumCreateStatement(create, policy)).toBe(create.slice(0, -1) + "\n" + policy + ";");
    }
    expect(greenplumCreateStatement(create)).toBe(create);
    expect(greenplumCreateStatement("CREATE INDEX i ON t(id);", "DISTRIBUTED RANDOMLY")).toBe("CREATE INDEX i ON t(id);");
    expect(() => greenplumCreateStatement(create, "DISTRIBUTED BY (id); DROP TABLE t")).toThrow();
  });

  it("keeps HTTPS settings when editing a TDengine profile", () => {
    const profile = { id: "c", name: "sensor", engine: "tdengine", hasPassword: true, hasUri: false } as const;
    expect(initialConnectionValues({ ...profile, ssl: true }).ssl).toBe(true);
    expect(initialConnectionValues({ ...profile, tlsMode: "verify-full" }).ssl).toBe(true);
  });

  it("groups STables, child and normal tables without losing IPC keys or orphan children", () => {
    const data = navicatTransform([{
      key: "db:c:iot", title: "iot",
      children: [{ key: "obj:c:iot", title: "iot", children: [
        { key: "c:iot.st", title: "st", timeSeriesKind: "stable" },
        { key: "c:iot.d1", title: "d1", timeSeriesKind: "child", stableName: "st" },
        { key: "c:iot.d2", title: "d2", timeSeriesKind: "child", stableName: "not-on-page" },
        { key: "c:iot.events", title: "events", timeSeriesKind: "normal" },
      ] }],
    } as never]);
    const groups = data[0].children![0].children!;
    expect(groups.map(group => group.title)).toEqual(["超级表 (STable)", "子表", "普通表"]);
    expect(groups[1].children!.map(child => child.title)).toEqual(["d1 · st", "d2 · not-on-page"]);
    expect(groups[1].children![0].children!.map(field => field.key)).toEqual(["c:iot.d1:fields"]);
  });
});
