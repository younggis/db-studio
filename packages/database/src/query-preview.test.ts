import { gzipSync } from "node:zlib";
import { describe, expect, it } from "vitest";
import { isMvtPreviewValue, isSpatialPreviewValue } from "@db-studio/shared";
import { QueryPreview } from "./query-preview.js";

function largeWktPolygon(vertices: number): string {
  const pts: string[] = [];
  for (let i = 0; i < vertices; i += 1) {
    const a = (i / vertices) * Math.PI * 2;
    pts.push(`${(104 + Math.cos(a)).toFixed(5)} ${(30 + Math.sin(a)).toFixed(5)}`);
  }
  pts.push(pts[0]!);
  return `POLYGON ((${pts.join(", ")}))`;
}

function largeWkbPolygonHex(vertices: number): string {
  const count = vertices + 1;
  const buf = new ArrayBuffer(1 + 4 + 4 + 4 + count * 16);
  const view = new DataView(buf);
  let offset = 0;
  view.setUint8(offset, 1); offset += 1;
  view.setUint32(offset, 3, true); offset += 4;
  view.setUint32(offset, 1, true); offset += 4;
  view.setUint32(offset, count, true); offset += 4;
  for (let i = 0; i < count; i += 1) {
    const a = ((i % vertices) / vertices) * Math.PI * 2;
    view.setFloat64(offset, 104 + Math.cos(a), true); offset += 8;
    view.setFloat64(offset, 30 + Math.sin(a), true); offset += 8;
  }
  return Array.from(new Uint8Array(buf), (b) => b.toString(16).padStart(2, "0")).join("");
}

describe("QueryPreview", () => {
  it("downsamples large WKT and WKB spatial cells instead of replacing them with omitted placeholders", () => {
    const preview = new QueryPreview();
    preview.add({
      id: 1,
      wkt: largeWktPolygon(2_500),
      geom: largeWkbPolygonHex(2_500),
      blob: "x".repeat(20_000),
    });

    expect(preview.rows).toHaveLength(1);
    const row = preview.rows[0]!;
    expect(isSpatialPreviewValue(row.wkt)).toBe(true);
    expect(isSpatialPreviewValue(row.geom)).toBe(true);
    expect(row.blob).toBe("〔大字段已省略〕");
    expect(preview.omissions?.omittedCells).toBe(3);
    expect(preview.omissions?.omittedFields).toEqual([[0, ["wkt", "geom", "blob"]]]);
  });

  it("preserves uncompressed and gzip-compressed MVT bytea tiles as MvtPreviewValue", () => {
    // Minimal valid MVT v2 layer "roads" with one point feature at (10, 20)
    const mvt = Buffer.from([
      0x1a, 0x15, 0x78, 0x02, 0x0a, 0x05, 0x72, 0x6f, 0x61, 0x64, 0x73,
      0x12, 0x07, 0x18, 0x01, 0x22, 0x03, 0x09, 0x14, 0x28, 0x28, 0x80, 0x20,
    ]);
    const preview = new QueryPreview();
    preview.add({ id: 1, mvt, mvt_gz: gzipSync(mvt) });
    expect(preview.rows).toHaveLength(1);
    expect(isMvtPreviewValue(preview.rows[0]!.mvt)).toBe(true);
    expect(isMvtPreviewValue(preview.rows[0]!.mvt_gz)).toBe(true);
  });
});
