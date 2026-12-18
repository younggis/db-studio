import { describe, expect, it } from "vitest";
import { sanitizeConnectionsForShare } from "./team-bundle";

describe("team-bundle sanitization", () => {
  it("strips passwords, URIs, and SSH credentials when sharing connections", () => {
    const shared = sanitizeConnectionsForShare([
      {
        id: "pg-prod",
        name: "Production PostGIS",
        engine: "postgres",
        host: "10.0.0.5",
        port: 5432,
        database: "gis",
        user: "analyst",
        password: "super-secret-password",
        uri: "postgres://analyst:super-secret-password@10.0.0.5:5432/gis",
        ssh: { privateKey: "BEGIN PRIVATE KEY" },
      },
    ], {
      "pg-prod": { environment: "prod", readOnly: true },
    });

    expect(shared).toHaveLength(1);
    expect(shared[0]).toEqual({
      id: "pg-prod",
      name: "Production PostGIS",
      engine: "postgres",
      host: "10.0.0.5",
      port: 5432,
      database: "gis",
      user: "analyst",
      safety: { environment: "prod", readOnly: true },
    });
    expect(JSON.stringify(shared)).not.toContain("super-secret-password");
    expect(JSON.stringify(shared)).not.toContain("PRIVATE KEY");
  });
});
