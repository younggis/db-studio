import { describe, expect, it } from "vitest";
import { analyzeDangerousSql } from "./production-safety";

describe("production-safety analyzeDangerousSql", () => {
  it("treats plain SELECT and comments mentioning DROP as safe", () => {
    const result = analyzeDangerousSql(`
      -- DROP TABLE users;
      /* TRUNCATE TABLE orders */
      SELECT 'DELETE FROM items' AS note, id FROM public.roads LIMIT 10;
    `);
    expect(result.dangerous).toBe(false);
    expect(result.isWriteOrDdl).toBe(false);
    expect(result.severity).toBe("safe");
  });

  it("flags DROP TABLE and TRUNCATE as critical", () => {
    const drop = analyzeDangerousSql("DROP TABLE public.roads;");
    expect(drop.dangerous).toBe(true);
    expect(drop.severity).toBe("critical");

    const trunc = analyzeDangerousSql("TRUNCATE TABLE public.roads;");
    expect(trunc.dangerous).toBe(true);
    expect(trunc.severity).toBe("critical");
  });

  it("flags DELETE/UPDATE without WHERE as critical, but with WHERE as warning", () => {
    const delAll = analyzeDangerousSql("DELETE FROM public.roads;");
    expect(delAll.dangerous).toBe(true);
    expect(delAll.severity).toBe("critical");

    const delFiltered = analyzeDangerousSql("DELETE FROM public.roads WHERE id = 1;");
    expect(delFiltered.dangerous).toBe(false);
    expect(delFiltered.isWriteOrDdl).toBe(true);
    expect(delFiltered.severity).toBe("warning");

    const updAll = analyzeDangerousSql("UPDATE public.roads SET name = 'a';");
    expect(updAll.dangerous).toBe(true);
    expect(updAll.severity).toBe("critical");
  });

  it("gates unsafe Cypher statements while keeping bounded MATCH/RETURN read-only", () => {
    const readOnly = analyzeDangerousSql("MATCH (n:Person) RETURN n LIMIT 25", "neo4j");
    expect(readOnly).toMatchObject({ dangerous: false, isWriteOrDdl: false, severity: "safe" });
    const commentOnly = analyzeDangerousSql("// DETACH DELETE n\nMATCH (n) RETURN n", "neo4j");
    expect(commentOnly.isWriteOrDdl).toBe(false);
    const deleteAll = analyzeDangerousSql("MATCH (n) DETACH DELETE n", "neo4j");
    expect(deleteAll).toMatchObject({ dangerous: true, severity: "critical" });
    const bounded = analyzeDangerousSql("MATCH (n:Person {id: 1}) DELETE n", "neo4j");
    expect(bounded).toMatchObject({ dangerous: false, isWriteOrDdl: true, severity: "warning" });
    const drop = analyzeDangerousSql("DROP INDEX person_name", "neo4j");
    expect(drop.severity).toBe("critical");
  });
});
