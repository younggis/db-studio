import { afterEach, describe, expect, it } from "vitest";
import { mkdir, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import os from "node:os";
import path from "node:path";
import { detectGisEncoding, encodingForGisDriver, effectiveSourceEncoding, findInvalidDbfUtf8Field, GisEncodingBlockedError, normalizeTextEncoding, prepareGisInput, toGdalEncodingName, type PrepareGisInputOptions } from "./encoding.js";

const temporaryDirectories: string[] = [];

async function makeDirectory(): Promise<string> {
  const directory = await mkdtemp(path.join(os.tmpdir(), "dbstudio-gis-encoding-test-"));
  temporaryDirectories.push(directory);
  return directory;
}

interface TestDbfField {
  name: string | Buffer;
  type: "C" | "N";
  length: number;
}

function makeDbf(rows: string[], options: { ldid?: number; fieldLength?: number; fields?: TestDbfField[] } = {}): Buffer {
  const fields = options.fields ?? [{ name: "NAME", type: "C", length: options.fieldLength ?? 80 }];
  const headerLength = 32 + fields.length * 32 + 1;
  const recordLength = fields.reduce((total, field) => total + field.length, 1);
  const header = Buffer.alloc(32);
  header[0] = 0x03;
  header.writeUInt32LE(rows.length, 4);
  header.writeUInt16LE(headerLength, 8);
  header.writeUInt16LE(recordLength, 10);
  header[29] = options.ldid ?? 0;
  const descriptors = fields.map((definition) => {
    const field = Buffer.alloc(32);
    if (typeof definition.name === "string") field.write(definition.name, 0, "ascii");
    else definition.name.copy(field, 0, 0, Math.min(definition.name.length, 11));
    field[11] = definition.type.charCodeAt(0);
    field[16] = definition.length;
    return field;
  });
  const terminator = Buffer.from([0x0d]);
  const records = rows.map((hex) => {
    const record = Buffer.alloc(recordLength, 0x20);
    record[0] = 0x20;
    Buffer.from(hex, "hex").copy(record, 1, 0, recordLength - 1);
    return record;
  });
  return Buffer.concat([header, ...descriptors, terminator, ...records, Buffer.from([0x1a])]);
}

function decodeMapInfoDatRows(dat: Buffer, widths: number[], encoding: string): string[][] {
  const recordWidth = 1 + widths.reduce((total, width) => total + width, 0);
  const start = 32 + widths.length * 32 + 1;
  const decoder = new TextDecoder(encoding, { fatal: true });
  const rows: string[][] = [];
  for (let recordOffset = start; recordOffset + recordWidth <= dat.length; recordOffset += recordWidth) {
    const values: string[] = [];
    let fieldOffset = recordOffset + 1;
    for (const width of widths) {
      let end = fieldOffset + width;
      while (end > fieldOffset && dat[end - 1] === 0) end -= 1;
      values.push(decoder.decode(dat.subarray(fieldOffset, end)));
      fieldOffset += width;
    }
    rows.push(values);
  }
  return rows;
}

function makeMapInfoDat(
  fields: Array<{ name: string | Buffer; type?: "Char" | "Integer" | "LargeInt" | "Decimal" | "Float"; width: number; precision?: number }>,
  rows: Array<{ values: Buffer[]; deleted?: boolean }>,
): Buffer {
  const header = Buffer.alloc(32, 0);
  header[0] = 0x03;
  header[1] = 0x63;
  header.writeUInt16LE(32 + fields.length * 32 + 1, 8);
  header.writeUInt16LE(1 + fields.reduce((total, field) => total + field.width, 0), 10);
  header.writeUInt32LE(rows.length, 4);
  const descriptors = fields.map((field) => {
    const descriptor = Buffer.alloc(32, 0);
    const name = typeof field.name === "string" ? Buffer.from(field.name, "latin1") : field.name;
    name.copy(descriptor, 0, 0, Math.min(name.length, 10));
    descriptor[11] = 0x43;
    descriptor[16] = field.width & 0xff;
    descriptor[17] = field.precision ?? 0;
    return descriptor;
  });
  const records = rows.map((row) => {
    const record = Buffer.alloc(1 + fields.reduce((total, field) => total + field.width, 0), 0);
    record[0] = row.deleted ? 0x2a : 0x20;
    let offset = 1;
    fields.forEach((field, index) => {
      const value = row.values[index] ?? Buffer.alloc(0);
      value.copy(record, offset, 0, Math.min(value.length, field.width));
      offset += field.width;
    });
    return record;
  });
  return Buffer.concat([header, ...descriptors, Buffer.from([0x0d]), ...records, Buffer.from([0x1a])]);
}

function makeMapInfoTab(
  fields: Array<{ name: string | Buffer; type?: "Char" | "Integer" | "LargeInt" | "Decimal" | "Float"; width?: number; precision?: number }>,
  options: { charset?: string; version?: number } = {},
): Buffer {
  const charset = options.charset ?? "Neutral";
  const version = options.version ?? 900;
  const fieldLines = fields.map((field) => {
    const name = typeof field.name === "string" ? Buffer.from(field.name, "latin1") : field.name;
    const type = field.type === "Integer"
      ? "Integer"
      : field.type === "LargeInt"
        ? "LargeInt"
        : field.type === "Decimal"
          ? `Decimal (${field.width ?? 20},${field.precision ?? 15})`
          : field.type === "Float"
            ? "Float"
            : `Char (${field.width ?? 40})`;
    return Buffer.concat([Buffer.from("    ", "ascii"), name, Buffer.from(` ${type} ;\r\n`, "ascii")]);
  });
  return Buffer.concat([
    Buffer.from(`!table\r\n!version ${version}\r\n!charset ${charset}\r\n\r\nDefinition Table\r\n  Type NATIVE Charset "${charset}"\r\n  Fields ${fields.length}\r\n`, "ascii"),
    ...fieldLines,
  ]);
}

afterEach(async () => {
  await Promise.all(temporaryDirectories.splice(0).map((directory) => rm(directory, { recursive: true, force: true })));
});

describe("GIS source encoding", () => {
  it("keeps ZIP member-name encoding separate from source text encoding for virtual TAB paths", async () => {
    const input = "/vsizip/F:/datasets/线路.zip/数据/线路.TAB";
    const baseEnvironment = { PATH: "", CPL_ZIP_ENCODING: "CP437" };

    await expect(detectGisEncoding(input)).resolves.toMatchObject({
      source: "unknown",
      confidence: null,
      warnings: [expect.stringContaining("inside a GDAL virtual ZIP path")],
    });
    await expect(detectGisEncoding(input, "CP936")).resolves.toMatchObject({
      source: "user",
      detectedEncoding: "CP936",
    });

    const prepared = await prepareGisInput(input, "CP936", baseEnvironment, "UTF-8");
    expect(prepared.path).toBe(input);
    expect(prepared.openOptions).toEqual(["ENCODING=CP936"]);
    expect(prepared.env.CPL_ZIP_ENCODING).toBe("UTF-8");
    expect(baseEnvironment.CPL_ZIP_ENCODING).toBe("CP437");
    await prepared.cleanup();
  });

  it("rejects unsafe ZIP filename encoding values before passing them to GDAL", async () => {
    await expect(prepareGisInput(
      "/vsizip/C:/datasets/roads.zip/roads.TAB",
      undefined,
      process.env,
      "UTF-8\nCPL_DEBUG=ON",
    )).rejects.toThrow("ZIP filename encoding must be a GDAL/ICONV encoding name");
  });

  it("uses the MVT format's UTF-8 string rule only after GDAL identifies the driver", () => {
    const unknown = {
      source: "unknown" as const,
      confidence: null,
      warnings: ["No encoding metadata reader is available for this format."],
    };

    expect(encodingForGisDriver("MVT", unknown)).toMatchObject({
      source: "format",
      declaredEncoding: "UTF-8",
      confidence: 1,
    });
    expect(effectiveSourceEncoding(encodingForGisDriver("MVT", unknown))).toBe("UTF-8");
    expect(encodingForGisDriver("OSM", unknown)).toBe(unknown);
  });

  it("allows only an explicit UTF-8 choice for PBF input", async () => {
    const directory = await makeDirectory();
    const pbf = path.join(directory, "tile.pbf");
    await writeFile(pbf, Buffer.from([0x1a, 0x00]));

    await expect(detectGisEncoding(pbf, "UTF-8")).resolves.toMatchObject({ source: "user", detectedEncoding: "UTF-8" });
    await expect(detectGisEncoding(pbf, "CP936")).rejects.toThrow("PBF input accepts only UTF-8");
  });

  it("requires an explicit encoding for legacy GeoJSON and streams it to a UTF-8 temporary copy", async () => {
    const directory = await makeDirectory();
    const geojson = path.join(directory, "legacy.geojson");
    const prefix = Buffer.from('{"type":"FeatureCollection","features":[{"type":"Feature","properties":{"name":"', "ascii");
    const padding = Buffer.alloc(65_536 - prefix.length - 1, 0x61);
    const legacyChinese = Buffer.from("D6D0CEC4B5C0C2B7C3FBB3C6B1B1BEA9CAD0C2B7", "hex");
    const suffix = Buffer.from('"},"geometry":null}]}', "ascii");
    const original = Buffer.concat([prefix, padding, legacyChinese, suffix]);
    await writeFile(geojson, original);

    const detected = await detectGisEncoding(geojson);
    expect(detected).toMatchObject({ source: "unknown", confidence: null });
    expect(detected).not.toHaveProperty("detectedEncoding");
    expect(detected.warnings[0]).toContain("JSON text contains invalid UTF-8 byte sequences");

    const overridden = await detectGisEncoding(geojson, "GBK");
    expect(overridden).toMatchObject({ source: "user", detectedEncoding: "CP936" });
    expect(overridden.warnings.some((warning) => warning.includes("transcoded into a UTF-8 temporary copy"))).toBe(true);

    const prepared = await prepareGisInput(geojson, "GBK", process.env);
    expect(prepared.path).not.toBe(geojson);
    try {
      const transcoded = await readFile(prepared.path, "utf8");
      const parsed = JSON.parse(transcoded) as { features: Array<{ properties: { name: string } }> };
      expect(parsed.features[0]?.properties.name).toBe(
        padding.toString("ascii") + "中文道路名称北京市路",
      );
      expect(await readFile(geojson)).toEqual(original);
    } finally {
      await prepared.cleanup();
    }
    await expect(readFile(prepared.path)).rejects.toThrow();
  });

  it("detects valid CSV byte-order marks and safely decodes fully ASCII no-BOM CSV", async () => {
    const directory = await makeDirectory();
    const utf8Csv = path.join(directory, "utf8.csv");
    const noBomCsv = path.join(directory, "no-bom.csv");
    await writeFile(utf8Csv, Buffer.concat([Buffer.from([0xef, 0xbb, 0xbf]), Buffer.from("name,value\n路,1\n", "utf8")]));
    await writeFile(noBomCsv, Buffer.from("name,value\nroad,1\n", "utf8"));

    await expect(detectGisEncoding(utf8Csv)).resolves.toMatchObject({
      source: "metadata",
      declaredEncoding: "UTF-8",
      confidence: 1,
    });
    const asciiCompatible = await detectGisEncoding(noBomCsv);
    expect(asciiCompatible).toMatchObject({ source: "ascii-compatible", detectedEncoding: "UTF-8", confidence: null });
    expect(effectiveSourceEncoding(asciiCompatible)).toBe("UTF-8");
    expect(asciiCompatible.warnings[0]).toContain("original source encoding remains unknown");
  });

  it("does not infer UTF-8 when non-ASCII bytes occur after the initial CSV sample", async () => {
    const directory = await makeDirectory();
    const csv = path.join(directory, "ascii-prefix.csv");
    await writeFile(csv, Buffer.concat([
      Buffer.alloc(256 * 1024, 0x61),
      Buffer.from([0xc3, 0xa9]),
    ]));

    const result = await detectGisEncoding(csv);
    expect(result).toMatchObject({ source: "unknown", confidence: null });
    expect(result.warnings[0]).toContain("complete-file validation found non-ASCII or NUL bytes");
  });

  it("does not treat a BOM-less UTF-16-like file with NUL bytes as ASCII-compatible", async () => {
    const directory = await makeDirectory();
    const csv = path.join(directory, "nul-after-sample.csv");
    await writeFile(csv, Buffer.concat([
      Buffer.alloc(256 * 1024, 0x61),
      Buffer.from([0]),
    ]));

    const result = await detectGisEncoding(csv);
    expect(result).toMatchObject({ source: "unknown", confidence: null });
    expect(result.warnings[0]).toContain("complete-file validation found non-ASCII or NUL bytes");
  });

  it("infers a high-confidence legacy CSV encoding only after strict whole-file validation", async () => {
    const directory = await makeDirectory();
    const csv = path.join(directory, "legacy-high-confidence.csv");
    const row = Buffer.concat([
      Buffer.from("D6D0CEC4B5C0C2B7", "hex"),
      Buffer.from(",", "ascii"),
      Buffer.from("B1B1BEA9CAD0C2B7", "hex"),
      Buffer.from("\r\n", "ascii"),
    ]);
    await writeFile(csv, Buffer.concat([
      Buffer.from("road,city\r\n", "ascii"),
      ...Array.from({ length: 120 }, () => row),
    ]));

    const detected = await detectGisEncoding(csv);
    expect(detected).toMatchObject({ source: "heuristic", detectedEncoding: "GB18030" });
    expect(detected.confidence).toBeGreaterThanOrEqual(0.9);
    expect(detected.warnings[0]).toContain("complete file");
    const sourceEncoding = effectiveSourceEncoding(detected);
    expect(sourceEncoding).toBe("GB18030");

    const prepared = await prepareGisInput(csv, sourceEncoding!, process.env);
    try {
      expect(await readFile(prepared.path, "utf8")).toContain("中文道路");
      expect((await readFile(csv)).includes(Buffer.from("D6D0CEC4", "hex"))).toBe(true);
    } finally {
      await prepared.cleanup();
    }
  });

  it("keeps a high-scoring legacy candidate uncertain when bytes beyond the sample are invalid", async () => {
    const directory = await makeDirectory();
    const csv = path.join(directory, "invalid-after-sample.csv");
    const row = Buffer.concat([
      Buffer.from("D6D0CEC4B5C0C2B7", "hex"),
      Buffer.from(",", "ascii"),
      Buffer.from("B1B1BEA9CAD0C2B7", "hex"),
      Buffer.from("\r\n", "ascii"),
    ]);
    await writeFile(csv, Buffer.concat([
      Buffer.from("road,city\r\n", "ascii"),
      ...Array.from({ length: 20_000 }, () => row),
      Buffer.from([0x81]),
    ]));

    const detected = await detectGisEncoding(csv);
    expect(detected.source).toBe("unknown");
    expect(effectiveSourceEncoding(detected)).toBeUndefined();
    expect(detected.warnings[0]).toContain("full-file-decodable");
  });

  it("detects DXF ANSI code-page declarations and keeps unsupported declarations explicit", async () => {
    const directory = await makeDirectory();
    const dxf = path.join(directory, "roads.dxf");
    await writeFile(dxf, "0\r\nSECTION\r\n2\r\nHEADER\r\n9\r\n$DWGCODEPAGE\r\n3\r\nANSI_936\r\n0\r\nENDSEC\r\n");

    await expect(detectGisEncoding(dxf)).resolves.toMatchObject({
      source: "metadata",
      declaredEncoding: "CP936",
      confidence: 1,
    });
    await expect(detectGisEncoding(dxf, "GBK")).resolves.toMatchObject({
      source: "user",
      declaredEncoding: "CP936",
      detectedEncoding: "CP936",
    });

    await writeFile(dxf, "0\r\nSECTION\r\n2\r\nHEADER\r\n9\r\n$DWGCODEPAGE\r\n3\r\nANSI_99999\r\n0\r\nENDSEC\r\n");
    const unsupported = await detectGisEncoding(dxf);
    expect(unsupported).toMatchObject({ source: "unknown", confidence: null });
    expect(unsupported.warnings[0]).toContain("unsupported $DWGCODEPAGE value: ANSI_99999");
  });

  it("leaves a DXF code-page declaration for the GDAL DXF driver to apply", async () => {
    const directory = await makeDirectory();
    const dxf = path.join(directory, "roads.dxf");
    await writeFile(dxf, "0\r\nSECTION\r\n2\r\nHEADER\r\n9\r\n$DWGCODEPAGE\r\n3\r\nANSI_936\r\n0\r\nENDSEC\r\n");

    const prepared = await prepareGisInput(dxf, "CP936", process.env);
    expect(prepared.path).toBe(dxf);
    expect(prepared.env).toBe(process.env);
    await prepared.cleanup();
  });

  it("transcodes a manually selected legacy CSV encoding without changing the source", async () => {
    const directory = await makeDirectory();
    const csv = path.join(directory, "legacy.csv");
    const original = Buffer.concat([
      Buffer.from("name,city\r\n", "ascii"),
      Buffer.from("B1B1BEA9CAD0C2B7", "hex"),
      Buffer.from(",", "ascii"),
      Buffer.from("C3FBB3C6", "hex"),
      Buffer.from("\r\n", "ascii"),
    ]);
    await writeFile(csv, original);

    const detected = await detectGisEncoding(csv);
    expect(detected).toMatchObject({ source: "heuristic", detectedEncoding: "GB18030" });
    expect(detected.confidence).toBeGreaterThanOrEqual(0.8);
    expect(detected.warnings[0]).toContain("complete file");
    expect(effectiveSourceEncoding(detected)).toBe("GB18030");
    const overridden = await detectGisEncoding(csv, "GBK");
    expect(overridden).toMatchObject({ source: "user", detectedEncoding: "CP936" });
    expect(overridden.warnings.some((warning) => warning.includes("CSV source will be transcoded into a UTF-8 temporary copy"))).toBe(true);

    const prepared = await prepareGisInput(csv, "GBK", process.env);
    expect(prepared.path).not.toBe(csv);
    try {
      expect(await readFile(prepared.path, "utf8")).toBe("name,city\r\n北京市路,名称\r\n");
      expect(await readFile(csv)).toEqual(original);
    } finally {
      await prepared.cleanup();
    }
    await expect(readFile(prepared.path)).rejects.toThrow();
  });

  it("detects and normalizes UTF-16LE CSV to a UTF-8 temporary copy", async () => {
    const directory = await makeDirectory();
    const csv = path.join(directory, "utf16.csv");
    const original = Buffer.concat([Buffer.from([0xff, 0xfe]), Buffer.from("name,value\r\n道路,1\r\n", "utf16le")]);
    await writeFile(csv, original);

    await expect(detectGisEncoding(csv)).resolves.toMatchObject({
      source: "metadata",
      declaredEncoding: "UTF-16LE",
      confidence: 1,
    });
    const prepared = await prepareGisInput(csv, "UTF-16LE", process.env);
    expect(prepared.path).not.toBe(csv);
    try {
      expect(await readFile(prepared.path, "utf8")).toBe("name,value\r\n道路,1\r\n");
      expect(await readFile(csv)).toEqual(original);
    } finally {
      await prepared.cleanup();
    }
    await expect(readFile(prepared.path)).rejects.toThrow();
  });

  it("prefers a Shapefile CPG declaration and reads case-insensitive sidecars", async () => {
    const directory = await makeDirectory();
    const shape = path.join(directory, "roads.SHP");
    await writeFile(shape, Buffer.from([0]));
    await writeFile(path.join(directory, "roads.CPG"), "GBK\r\n");
    await writeFile(path.join(directory, "roads.DBF"), makeDbf([], { ldid: 0x57 }));

    const result = await detectGisEncoding(shape);
    expect(result).toMatchObject({ source: "metadata", declaredEncoding: "CP936", confidence: 1 });
    expect(result.warnings).toContain("The Shapefile .cpg declares CP936, but DBF LDID declares ISO-8859-1; .cpg takes precedence, so verify the attribute preview.");
  });

  it("auto-reselects CP936 when a UTF-8 CPG conflicts with GBK DBF content", async () => {
    const directory = await makeDirectory();
    const shape = path.join(directory, "roads.shp");
    const chineseGbk = "D6D0CEC4B5C0C2B7C3FBB3C6B1B1BEA9CAD0C2B7";
    await writeFile(shape, Buffer.from([0]));
    await writeFile(path.join(directory, "roads.cpg"), "UTF-8");
    await writeFile(path.join(directory, "roads.dbf"), makeDbf(Array(20).fill(chineseGbk)));

    const detected = await detectGisEncoding(shape);
    expect(detected).toMatchObject({ source: "heuristic", declaredEncoding: "UTF-8", detectedEncoding: "CP936" });
    expect(detected.confidence).toBeGreaterThanOrEqual(0.8);
    expect(detected.warnings[0]).toContain("sampled DBF character fields are not valid UTF-8");
    expect(detected.warnings[0]).toContain("declares UTF-8");
    expect(detected.warnings[0]).toMatch(/conflict/i);
    expect(detected.warnings[0]).toMatch(/auto-selected CP936/i);

    const overridden = await detectGisEncoding(shape, "GBK");
    expect(overridden).toMatchObject({ source: "user", declaredEncoding: "UTF-8", detectedEncoding: "CP936" });
    expect(overridden.warnings.some((warning) => warning.includes("sampled DBF character fields are not valid UTF-8"))).toBe(true);
  });

  it("rejects a UTF-8 CPG when a malformed DBF cell appears beyond the encoding sample window", async () => {
    const directory = await makeDirectory();
    const shape = path.join(directory, "roads.shp");
    const validAscii = Buffer.from("Main Road", "ascii").toString("hex");
    const rows = Array(500).fill(validAscii);
    rows.push("4d61696e20e522");
    await writeFile(shape, Buffer.from([0]));
    await writeFile(path.join(directory, "roads.cpg"), "UTF-8");
    await writeFile(path.join(directory, "roads.dbf"), makeDbf(rows, { fields: [{ name: "COUNTY", type: "C", length: 80 }] }));

    const detected = await detectGisEncoding(shape);

    expect(detected).toMatchObject({ source: "unknown", declaredEncoding: "UTF-8", confidence: null });
    expect(effectiveSourceEncoding(detected)).toBeUndefined();
    expect(detected.warnings[0]).toContain("DBF record 501, field COUNTY");

    const overridden = await detectGisEncoding(shape, "CP936");
    expect(overridden).toMatchObject({ source: "user", declaredEncoding: "UTF-8", detectedEncoding: "CP936" });
    expect(overridden.warnings.some((warning) => warning.includes("DBF record 501, field COUNTY"))).toBe(true);
  });

  it("uses DBF LDID metadata when there is no CPG file", async () => {
    const directory = await makeDirectory();
    const shape = path.join(directory, "roads.shp");
    await writeFile(shape, Buffer.from([0]));
    await writeFile(path.join(directory, "roads.dbf"), makeDbf([], { ldid: 0x7a }));

    const result = await detectGisEncoding(shape);
    expect(result).toMatchObject({ source: "metadata", declaredEncoding: "CP936", confidence: 0.95 });
    expect(result.warnings[0]).toContain("LDID declarations can be inaccurate");
  });

  it("scopes Shapefile source encoding to the GDAL open option", async () => {
    const directory = await makeDirectory();
    const input = path.join(directory, "roads.shp");
    const environment = { SHAPE_ENCODING: "UTF-8", GIS_TEST_VALUE: "preserved" };

    const prepared = await prepareGisInput(input, "GBK", environment);

    expect(prepared.openOptions).toEqual(["ENCODING=CP936"]);
    expect(prepared.env).toMatchObject({ GIS_TEST_VALUE: "preserved" });
    expect(prepared.env).not.toHaveProperty("SHAPE_ENCODING");
    expect(environment.SHAPE_ENCODING).toBe("UTF-8");
  });

  it("marks complete ASCII-only DBF text as safely decodable without identifying its code page", async () => {
    const directory = await makeDirectory();
    const shape = path.join(directory, "roads.shp");
    await writeFile(shape, Buffer.from([0]));
    await writeFile(path.join(directory, "roads.dbf"), makeDbf([Buffer.from("Road Name", "ascii").toString("hex")]));

    const result = await detectGisEncoding(shape);
    expect(result).toMatchObject({ source: "ascii-compatible", detectedEncoding: "UTF-8", confidence: null });
    expect(result.warnings[0]).toContain("original code page remains unknown");
  });

  it("allows trailing NUL-padded DBF fields only after complete-file validation", async () => {
    const directory = await makeDirectory();
    const shape = path.join(directory, "roads.shp");
    const dbf = makeDbf([Buffer.from("Road", "ascii").toString("hex")]);
    const headerLength = dbf.readUInt16LE(8);
    dbf.fill(0, headerLength + 1 + 4, headerLength + dbf.readUInt16LE(10));
    await writeFile(shape, Buffer.from([0]));
    await writeFile(path.join(directory, "roads.dbf"), dbf);

    const result = await detectGisEncoding(shape);
    expect(result).toMatchObject({ source: "ascii-compatible", detectedEncoding: "UTF-8", confidence: null });
    expect(result.warnings[0]).toContain("trailing NUL padding");
  });

  it("keeps a DBF unknown when a non-ASCII byte appears outside the bounded sample", async () => {
    const directory = await makeDirectory();
    const shape = path.join(directory, "roads.shp");
    const dbf = makeDbf(Array(501).fill(Buffer.from("Road", "ascii").toString("hex")));
    const headerLength = dbf.readUInt16LE(8);
    const recordLength = dbf.readUInt16LE(10);
    dbf[headerLength + 500 * recordLength + 1] = 0xe7;
    await writeFile(shape, Buffer.from([0]));
    await writeFile(path.join(directory, "roads.dbf"), dbf);

    const result = await detectGisEncoding(shape);
    expect(result.source).toBe("unknown");
    expect(result.warnings[0]).toContain("only ASCII text");
  });

  it("rejects NUL bytes embedded before later DBF text", async () => {
    const directory = await makeDirectory();
    const shape = path.join(directory, "roads.shp");
    await writeFile(shape, Buffer.from([0]));
    await writeFile(path.join(directory, "roads.dbf"), makeDbf(["410042"], { fieldLength: 16 }));

    const result = await detectGisEncoding(shape);
    expect(result.source).toBe("unknown");
    expect(result.warnings[0]).toContain("only ASCII text");
  });

  it("detects a high-confidence GB18030-compatible Chinese DBF sample", async () => {
    const directory = await makeDirectory();
    const shape = path.join(directory, "roads.shp");
    const chineseGbk = "D6D0CEC4B5C0C2B7C3FBB3C6B1B1BEA9CAD0C2B7";
    await writeFile(shape, Buffer.from([0]));
    await writeFile(path.join(directory, "roads.dbf"), makeDbf(Array(20).fill(chineseGbk)));

    const result = await detectGisEncoding(shape);
    expect(result.source).toBe("heuristic");
    expect(result.detectedEncoding).toBe("GB18030");
    expect(result.confidence).toBeGreaterThanOrEqual(0.8);
  });

  it("samples character fields at their declared offsets after numeric DBF fields", async () => {
    const directory = await makeDirectory();
    const shape = path.join(directory, "roads.shp");
    const chineseGbk = "D6D0CEC4B5C0C2B7C3FBB3C6B1B1BEA9CAD0C2B7";
    const text = Buffer.alloc(30, 0x20);
    Buffer.from(chineseGbk, "hex").copy(text);
    const fields: TestDbfField[] = [
      ...Array.from({ length: 10 }, (_, index) => ({ name: `NUMBER${index}`, type: "N" as const, length: 10 })),
      { name: "NAME", type: "C", length: text.length },
    ];
    const row = Buffer.concat([...Array.from({ length: 10 }, () => Buffer.from("0123456789", "ascii")), text]).toString("hex");
    await writeFile(shape, Buffer.from([0]));
    await writeFile(path.join(directory, "roads.dbf"), makeDbf(Array(20).fill(row), { fields }));

    const result = await detectGisEncoding(shape);

    expect(result.source).toBe("heuristic");
    expect(result.detectedEncoding).toBe("GB18030");
  });

  it("finds a malformed UTF-8 DBF cell beyond the encoding sample window", async () => {
    const directory = await makeDirectory();
    const shape = path.join(directory, "roads.shp");
    const valid = Buffer.from("Main Road", "ascii").toString("hex");
    const rows = Array(500).fill(valid);
    rows.push("4d61696e20e522");
    await writeFile(shape, Buffer.from([0]));
    await writeFile(path.join(directory, "roads.dbf"), makeDbf(rows, { fields: [{ name: "CITY", type: "C", length: 80 }] }));

    await expect(findInvalidDbfUtf8Field(shape)).resolves.toEqual({ recordNumber: 501, fieldName: "CITY" });
  });

  it("stages malformed UTF-8 DBF field names with stable aliases without changing source files", async () => {
    const directory = await makeDirectory();
    const shape = path.join(directory, "roads.shp");
    const dbf = path.join(directory, "roads.dbf");
    await writeFile(shape, Buffer.from([0]));
    const malformed = makeDbf([Buffer.from("Main Road", "ascii").toString("hex")], {
      fields: [
        { name: "BROKEN", type: "C", length: 80 },
        { name: "DBF1", type: "C", length: 8 },
      ],
    });
    malformed.fill(0, 32, 43);
    malformed.set([0xe7, 0x22, 0x20], 32);
    await writeFile(dbf, malformed);

    const prepared = await prepareGisInput(shape, "UTF-8", process.env);
    try {
      expect(prepared.path).not.toBe(shape);
      expect(prepared.warnings?.[0]).toContain("1→DBF1_2");
      expect(prepared.warnings?.[0]).toContain("source files are unchanged");
      expect(prepared.openOptions).toEqual(["ENCODING=UTF-8"]);
      expect((await readFile(path.join(path.dirname(prepared.path), "roads.dbf"))).subarray(32, 43).toString("ascii").replace(/\0+$/, ""))
        .toBe("DBF1_2");
      expect((await readFile(path.join(path.dirname(prepared.path), "roads.dbf"))).subarray(64, 75).toString("ascii").replace(/\0+$/, ""))
        .toBe("DBF1");
      expect(await readFile(dbf)).toEqual(malformed);
    } finally {
      await prepared.cleanup();
    }
  });

  it("replaces only incomplete UTF-8 terminal code points in a staged Shapefile copy", async () => {
    const directory = await makeDirectory();
    const shape = path.join(directory, "roads.shp");
    const dbf = path.join(directory, "roads.dbf");
    const originalDbf = makeDbf(["e68890e983", "c2", "f09f92", "414243"], {
      fields: [{ name: "CITY", type: "C", length: 12 }],
    });
    await writeFile(shape, Buffer.from([1, 2, 3]));
    await writeFile(path.join(directory, "roads.shx"), Buffer.from([4, 5, 6]));
    await writeFile(path.join(directory, "roads.cpg"), "UTF-8");
    await writeFile(path.join(directory, "roads.qix"), Buffer.from([7, 8, 9]));
    await writeFile(dbf, originalDbf);

    const prepared = await prepareGisInput(shape, "UTF-8", process.env, undefined, true);
    try {
      expect(prepared.path).not.toBe(shape);
      expect(prepared.warnings?.[0]).toContain('CITY: 3 record(s)');
      expect(prepared.warnings?.[0]).toContain('replaced with "?"');
      expect(prepared.warnings?.[0]).toContain("source files are unchanged");
      expect(await readFile(path.join(path.dirname(prepared.path), "roads.qix"))).toEqual(Buffer.from([7, 8, 9]));
      const stagedDbf = await readFile(path.join(path.dirname(prepared.path), "roads.dbf"));
      expect(stagedDbf.readUInt16LE(10)).toBe(originalDbf.readUInt16LE(10));
      const headerLength = stagedDbf.readUInt16LE(8);
      const recordLength = stagedDbf.readUInt16LE(10);
      const cells = [0, 1, 2, 3].map((row) => stagedDbf.subarray(headerLength + row * recordLength + 1, headerLength + (row + 1) * recordLength).toString("utf8"));
      expect(cells[0]).toBe(`成?${" ".repeat(8)}`);
      expect(cells[1]).toBe(`?${" ".repeat(11)}`);
      expect(cells[2]).toBe(`?${" ".repeat(11)}`);
      expect(cells[3]).toBe(`ABC${" ".repeat(9)}`);
      expect(await readFile(dbf)).toEqual(originalDbf);
    } finally {
      await prepared.cleanup();
    }
  });

  it("keeps incomplete UTF-8 tail replacement opt-in and rejects internal malformed bytes", async () => {
    const directory = await makeDirectory();
    const shape = path.join(directory, "roads.shp");
    const dbf = path.join(directory, "roads.dbf");
    const malformed = makeDbf(["41e52242"], { fieldLength: 12 });
    await writeFile(shape, Buffer.from([1]));
    await writeFile(dbf, malformed);

    const strict = await prepareGisInput(shape, "UTF-8", process.env);
    expect(strict.path).toBe(shape);
    expect(strict.warnings).toBeUndefined();
    await strict.cleanup();
    await expect(prepareGisInput(shape, "UTF-8", process.env, undefined, true))
      .rejects.toThrow('record 1, field "NAME" contains invalid UTF-8');
    expect(await readFile(dbf)).toEqual(malformed);
  });

  it("limits incomplete UTF-8 tail replacement to explicitly selected UTF-8 standalone Shapefiles", async () => {
    await expect(prepareGisInput("roads.shp", undefined, process.env, undefined, true))
      .rejects.toThrow("Choose UTF-8 explicitly");
    await expect(prepareGisInput("roads.shp", "CP936", process.env, undefined, true))
      .rejects.toThrow("Choose UTF-8 explicitly");
    await expect(prepareGisInput("roads.tab", "UTF-8", process.env, undefined, true))
      .rejects.toThrow("only for standalone Shapefile");
    await expect(prepareGisInput("/vsizip/C:/data/roads.zip/roads.shp", "UTF-8", process.env, undefined, true))
      .rejects.toThrow("not virtual ZIP paths");
  });

  it("reads MapInfo charset metadata and stages manual overrides without changing source files", async () => {
    const directory = await makeDirectory();
    const tab = path.join(directory, "roads.tab");
    const original = "!table\r\n!version 300\r\n!charset WindowsLatin1\r\nDefinition Table\r\n";
    await writeFile(tab, original, "latin1");
    await writeFile(path.join(directory, "roads.dat"), Buffer.from([1, 2, 3]));
    await writeFile(path.join(directory, "roads.map"), Buffer.from([4, 5, 6]));

    expect(await detectGisEncoding(tab)).toMatchObject({ source: "metadata", declaredEncoding: "CP1252" });
    const prepared = await prepareGisInput(tab, "GBK", process.env);
    try {
      expect(prepared.path).not.toBe(tab);
      expect((await readFile(prepared.path, "latin1"))).toContain("!charset WindowsSimpChinese");
      expect(await readFile(tab, "latin1")).toBe(original);
      expect(await readFile(path.join(path.dirname(prepared.path), "roads.dat"))).toEqual(Buffer.from([1, 2, 3]));
    } finally {
      await prepared.cleanup();
    }
  });

  it("applies an explicit UTF-8 override to MapInfo TAB headers", async () => {
    const directory = await makeDirectory();
    const tab = path.join(directory, "roads.tab");
    const original = "!table\r\n!version 300\r\n!charset WindowsLatin1\r\nDefinition Table\r\n";
    await writeFile(tab, original, "latin1");
    await writeFile(path.join(directory, "roads.dat"), Buffer.from([1, 2, 3]));

    const prepared = await prepareGisInput(tab, "UTF-8", process.env);
    try {
      expect((await readFile(prepared.path, "latin1"))).toContain("!charset UTF-8");
      expect(await readFile(tab, "latin1")).toBe(original);
    } finally {
      await prepared.cleanup();
    }
  });

  it("normalizes unsupported TAB field punctuation in an isolated byte-preserving copy", async () => {
    const directory = await makeDirectory();
    const tab = path.join(directory, "roads.tab");
    const prefix = Buffer.from("!table\r\n!version 300\r\n!charset Neutral\r\nDefinition Table\r\n  Type NATIVE Charset \"Neutral\"\r\n  Fields 1\r\n    ", "ascii");
    const dbcsTrail = Buffer.from([0xc1, 0x5c]);
    const suffix = Buffer.from("CGI(5G) Char (50) ;\r\n", "ascii");
    const original = Buffer.concat([prefix, dbcsTrail, suffix]);
    await writeFile(tab, original);
    await writeFile(path.join(directory, "roads.dat"), Buffer.from([1, 2, 3]));

    const prepared = await prepareGisInput(tab, undefined, process.env);
    try {
      expect(prepared.path).not.toBe(tab);
      expect(prepared.warnings).toEqual([
        "MapInfo TAB field names contained unsupported ASCII characters; an isolated copy replaces punctuation with underscores and prefixes leading digits. The source files are unchanged.",
      ]);
      const staged = await readFile(prepared.path);
      expect(staged.indexOf(Buffer.concat([dbcsTrail, Buffer.from("CGI_5G_ Char (50) ;", "ascii")]))).toBeGreaterThanOrEqual(0);
      expect(staged.indexOf(Buffer.from("Char (50)", "ascii"))).toBeGreaterThanOrEqual(0);
      expect(await readFile(tab)).toEqual(original);
      expect(await readFile(path.join(path.dirname(prepared.path), "roads.dat"))).toEqual(Buffer.from([1, 2, 3]));
    } finally {
      await prepared.cleanup();
    }
  });

  it("replaces invalid UTF-8 TAB field names only when UTF-8 is explicit", async () => {
    const directory = await makeDirectory();
    const tab = path.join(directory, "roads.tab");
    const header = Buffer.from(
      "!table\r\n!version 300\r\n!charset Neutral\r\nDefinition Table\r\n  Type NATIVE Charset \"Neutral\"\r\n  Fields 2\r\n    ",
      "ascii",
    );
    const invalidName = Buffer.from([0xe5, 0x5f, 0x5f]);
    const separator = Buffer.from(" Char (80) ;\r\n    ", "ascii");
    const validUtf8Name = Buffer.from("名称", "utf8");
    const suffix = Buffer.from(" Char (80) ;\r\n", "ascii");
    const original = Buffer.concat([header, invalidName, separator, validUtf8Name, suffix]);
    await writeFile(tab, original);
    await writeFile(path.join(directory, "roads.dat"), Buffer.from([1, 2, 3]));

    const prepared = await prepareGisInput(tab, "UTF-8", process.env);
    try {
      expect(prepared.path).not.toBe(tab);
      const staged = await readFile(prepared.path, "latin1");
      expect(staged).toContain(Buffer.from("___ Char (80) ;", "ascii").toString("latin1"));
      expect(staged).toContain(Buffer.concat([validUtf8Name, Buffer.from(" Char (80) ;", "ascii")]).toString("latin1"));
      expect(await readFile(tab)).toEqual(original);
    } finally {
      await prepared.cleanup();
    }
  });

  it("normalizes common encoding aliases and rejects unsupported labels", () => {
    expect(normalizeTextEncoding("GBK")).toBe("CP936");
    expect(normalizeTextEncoding("936")).toBe("CP936");
    expect(normalizeTextEncoding("windows-1252")).toBe("CP1252");
    expect(() => normalizeTextEncoding("made-up-codepage")).toThrow("Unsupported text encoding");
  });

  it("uses GDAL-compatible Windows code-page labels for Shapefile overrides", async () => {
    for (const codePage of [1250, 1251, 1252, 1253, 1254, 1255, 1256, 1258]) {
      expect(toGdalEncodingName(`CP${codePage}`)).toBe(`WINDOWS-${codePage}`);
    }
    const prepared = await prepareGisInput("roads.shp", "windows-1252", process.env);
    expect(prepared.openOptions).toEqual(["ENCODING=WINDOWS-1252"]);
  });

  it("reports UTF-8 for self-describing and folder-based vector formats", async () => {
    const directory = await makeDirectory();
    const flatGeobuf = path.join(directory, "roads.fgb");
    await writeFile(flatGeobuf, Buffer.from([0x46, 0x47, 0x42]));
    await mkdir(path.join(directory, "roads.gdb"), { recursive: true });
    for (const input of [flatGeobuf, path.join(directory, "roads.gdb")]) {
      expect(await detectGisEncoding(input)).toMatchObject({ source: "format", declaredEncoding: "UTF-8" });
      const prepared = await prepareGisInput(input, "UTF-8", process.env);
      try {
        expect(prepared.path).toBe(input);
      } finally {
        await prepared.cleanup();
      }
      await expect(detectGisEncoding(input, "CP936")).rejects.toThrow("does not support a CP936 override");
    }
  });

  it("infers GBK for a MapInfo TAB that declares Neutral charset from its DAT attributes", async () => {
    const directory = await makeDirectory();
    const tab = path.join(directory, "roads.tab");
    const header = Buffer.from(
      "!table\r\n!version 900\r\n!charset Neutral\r\n\r\nDefinition Table\r\n  Type NATIVE Charset \"Neutral\"\r\n  Fields 2\r\n    ",
      "ascii",
    );
    const mangledName = Buffer.from([0x5f, 0xd8, 0xca, 0xd0]);
    const suffix = Buffer.from(" Char (254) ;\r\n    ", "ascii");
    const asciiName = Buffer.from("name Char (254) ;\r\n", "ascii");
    await writeFile(tab, Buffer.concat([header, mangledName, suffix, asciiName]));

    const dat = Buffer.alloc(4 + 64 + 32, 0);
    Buffer.from("b5d8cad0", "hex").copy(dat, 32);
    Buffer.from("cfdfc2b7", "hex").copy(dat, 64);
    const attributes = ["b5d8cad0", "cfdfc2b7c3fbb3c6", "c0efb3cc", "b8cad7d7", "b9fad3c2ca¡¹c6be", "c8fdd6dd", "cef7c7f8b3¡¡be", "47333137"]
      .map((value) => Buffer.concat([Buffer.from(value.replace("¡¹", "a1bf").replace("¡¡", "a1a1"), "hex"), Buffer.from([0])]));
    await writeFile(path.join(directory, "roads.dat"), Buffer.concat([dat, ...attributes]));

    expect(await detectGisEncoding(tab)).toMatchObject({ source: "heuristic", detectedEncoding: "CP936" });
  });

  it("samples real-width MapInfo TAB records without crossing DAT field boundaries", async () => {
    const directory = await makeDirectory();
    const tab = path.join(directory, "roads.tab");
    const fields = [
      { name: "id", type: "LargeInt" as const, width: 8 },
      { name: "path", type: "Char" as const, width: 8 },
      { name: "name", type: "Char" as const, width: 8 },
    ];
    const originalTab = makeMapInfoTab(fields, { charset: "WindowsSimpChinese", version: 900 });
    const originalDat = makeMapInfoDat(fields, [
      {
        values: [
          Buffer.from([1, 0, 0, 0, 0, 0, 0, 0]),
          Buffer.from("abcdefgh", "ascii"),
          Buffer.from("b5c0c2b7c3fbb3c6", "hex"),
        ],
      },
      {
        values: [
          Buffer.from([0x81, 0x21, 0, 0, 0, 0, 0, 0]),
          Buffer.from("ijklmnop", "ascii"),
          Buffer.from("b8cad7d7c3fbb3c6", "hex"),
        ],
      },
    ]);
    await writeFile(tab, originalTab);
    await writeFile(path.join(directory, "roads.dat"), originalDat);

    const detected = await detectGisEncoding(tab);
    expect(detected).toMatchObject({ source: "metadata", declaredEncoding: "CP936", confidence: 1 });
    expect(detected.detectedEncoding).toBeUndefined();
    expect(detected.warnings).toEqual([]);
    expect(await readFile(tab)).toEqual(originalTab);
    expect(await readFile(path.join(directory, "roads.dat"))).toEqual(originalDat);
  });

  it("scans real-width MapInfo DAT Decimal, Float and LargeInt fields when repairing TAB values", async () => {
    const directory = await makeDirectory();
    const tab = path.join(directory, "roads.tab");
    const decimalBytes = Buffer.alloc(20, 0x20);
    Buffer.from("3.68216100000000", "ascii").copy(decimalBytes);
    const fields = [
      { name: "name", type: "Char" as const, width: 40 },
      { name: "length_km", type: "Decimal" as const, width: 20, precision: 15 },
      { name: "area", type: "Float" as const, width: 8 },
      { name: "layer", type: "Char" as const, width: 40 },
    ];
    const originalTab = makeMapInfoTab(fields, { charset: "Neutral", version: 900 });
    const originalDat = makeMapInfoDat(fields, [{
      values: [
        Buffer.from("e59088e5b9b6e8be93e587ba", "hex"),
        decimalBytes,
        Buffer.alloc(8, 0),
        Buffer.from("b5c0c2b7c3fbb3c6", "hex"),
      ],
    }]);
    await writeFile(tab, originalTab);
    await writeFile(path.join(directory, "roads.dat"), originalDat);

    const prepared = await prepareGisInput(tab, "GBK", process.env);
    try {
      expect(prepared.path).not.toBe(tab);
      expect(prepared.warnings?.some((warning) => /could not be parsed|not scanned/i.test(warning))).toBe(false);
      expect(prepared.repair).toMatchObject({ applied: true });
      expect(prepared.warnings?.some((warning) => /repaired/i.test(warning))).toBe(true);
      const stagedDat = await readFile(path.join(path.dirname(prepared.path), "roads.dat"));
      const recordsStart = 32 + fields.length * 32 + 1;
      expect(stagedDat[recordsStart]).toBe(0x20);
      expect(new TextDecoder("gbk", { fatal: true }).decode(stagedDat.subarray(recordsStart + 1, recordsStart + 1 + 40)).replace(/\0+$/g, "")).toBe("合并输出");
      expect(stagedDat.subarray(recordsStart + 1 + 40, recordsStart + 1 + 40 + 20)).toEqual(decimalBytes);
      expect(stagedDat.subarray(recordsStart + 1 + 40 + 20, recordsStart + 1 + 40 + 20 + 8)).toEqual(Buffer.alloc(8, 0));
      expect(new TextDecoder("gbk", { fatal: true }).decode(stagedDat.subarray(recordsStart + 1 + 40 + 20 + 8, recordsStart + 1 + 40 + 20 + 8 + 40)).replace(/\0+$/g, "")).toBe("道路名称");
      expect(await readFile(tab)).toEqual(originalTab);
      expect(await readFile(path.join(directory, "roads.dat"))).toEqual(originalDat);
    } finally {
      await prepared.cleanup();
    }
  });

  it("repairs damaged TAB field names from DAT and stages all MapInfo companions", async () => {
    const directory = await makeDirectory();
    const tab = path.join(directory, "roads.tab");
    const header = Buffer.from(
      "!table\r\n!version 900\r\n!charset Neutral\r\n\r\nDefinition Table\r\n  Type NATIVE Charset \"Neutral\"\r\n  Fields 2\r\n    ",
      "ascii",
    );
    const mangledName = Buffer.from([0x5f, 0xd8, 0xca, 0xd0]);
    const suffix = Buffer.from(" Char (254) ;\r\n    ", "ascii");
    const asciiName = Buffer.from("description Char (254) ;\r\n", "ascii");
    const original = Buffer.concat([header, mangledName, suffix, asciiName]);
    await writeFile(tab, original);

    const dat = Buffer.alloc(4 + 64 + 32, 0);
    Buffer.from("b5d8cad0", "hex").copy(dat, 32);
    Buffer.from("cfdfc2b7", "hex").copy(dat, 64);
    await writeFile(path.join(directory, "roads.dat"), dat);
    await writeFile(path.join(directory, "roads.map"), Buffer.from([1]));
    await writeFile(path.join(directory, "roads.id"), Buffer.from([2]));

    const prepared = await prepareGisInput(tab, "CP936", process.env);
    try {
      expect(prepared.path).not.toBe(tab);
      const staged = await readFile(prepared.path);
      expect(staged.toString("latin1")).toContain("!charset WindowsSimpChinese");
      expect(staged.indexOf(Buffer.from("b5d8cad0", "hex"))).toBeGreaterThanOrEqual(0);
      expect(staged.toString("latin1")).toContain("description Char (254) ;");
      expect(await readFile(tab)).toEqual(original);
      const stagedDirectory = path.dirname(prepared.path);
      expect((await readFile(path.join(stagedDirectory, "roads.dat"))).length).toBe(dat.length);
      expect(await readFile(path.join(stagedDirectory, "roads.map"))).toEqual(Buffer.from([1]));
      expect(await readFile(path.join(stagedDirectory, "roads.id"))).toEqual(Buffer.from([2]));
    } finally {
      await prepared.cleanup();
    }
  });

  it("auto-reselects CP936 when a Shapefile UTF-8 CPG conflicts with GBK DBF bytes", async () => {
    const directory = await makeDirectory();
    const shape = path.join(directory, "conflict.shp");
    const chineseGbk = "B1B1BEA9CAD0C2B7";
    await writeFile(shape, Buffer.from([0]));
    await writeFile(path.join(directory, "conflict.cpg"), "UTF-8\r\n");
    await writeFile(path.join(directory, "conflict.dbf"), makeDbf(Array(12).fill(chineseGbk)));

    const detected = await detectGisEncoding(shape);
    expect(detected).toMatchObject({ source: "heuristic", declaredEncoding: "UTF-8", detectedEncoding: "CP936" });
    expect(detected.source).not.toBe("metadata");
    expect(detected.confidence).toBeGreaterThanOrEqual(0.8);
    const warning = detected.warnings.join("\n");
    expect(warning).toContain("declares UTF-8");
    expect(warning).toMatch(/conflict/i);
    expect(warning).toMatch(/auto-selected CP936/i);

    const overridden = await detectGisEncoding(shape, "UTF-8");
    expect(overridden).toMatchObject({ source: "user", declaredEncoding: "UTF-8", detectedEncoding: "UTF-8", confidence: 1 });
    expect(overridden.warnings.some((item) => item.includes("explicitly set to UTF-8"))).toBe(true);
    expect(overridden.warnings.some((item) => /conflict/i.test(item))).toBe(true);
  });

  it("auto-reselects CP936 when a DBF LDID Latin-1 declaration conflicts with GBK content", async () => {
    const directory = await makeDirectory();
    const shape = path.join(directory, "roads.shp");
    const chineseGbk = "B1B1BEA9CAD0C2B7";
    await writeFile(shape, Buffer.from([0]));
    await writeFile(path.join(directory, "roads.dbf"), makeDbf(Array(12).fill(chineseGbk), { ldid: 0x57 }));

    const detected = await detectGisEncoding(shape);
    expect(detected).toMatchObject({ source: "heuristic", declaredEncoding: "ISO-8859-1", detectedEncoding: "CP936" });
    expect(detected.confidence).toBeGreaterThanOrEqual(0.8);
    const warning = detected.warnings.join("\n");
    expect(warning).toContain("DBF LDID 0x57");
    expect(warning).toContain("ISO-8859-1");
    expect(warning).toMatch(/conflict/i);
    expect(warning).toMatch(/auto-selected CP936/i);
  });

  it("auto-reselects UTF-8 when a MapInfo TAB charset conflicts with UTF-8 DAT content", async () => {
    const directory = await makeDirectory();
    const tab = path.join(directory, "roads.tab");
    await writeFile(tab, '!table\r\n!version 900\r\n!charset WindowsSimpChinese\r\nDefinition Table\r\n  Type NATIVE Charset "WindowsSimpChinese"\r\n  Fields 2\r\n    name Char (40) ;\r\n    city Char (40) ;\r\n', "latin1");
    await writeFile(path.join(directory, "roads.dat"), Buffer.concat([
      Buffer.from("北京市路", "utf8"), Buffer.from([0]),
      Buffer.from("道路名称", "utf8"), Buffer.from([0]),
    ]));

    const detected = await detectGisEncoding(tab);
    expect(detected).toMatchObject({ source: "heuristic", declaredEncoding: "CP936", detectedEncoding: "UTF-8" });
    expect(detected.confidence).toBeGreaterThanOrEqual(0.8);
    const warning = detected.warnings.join("\n");
    expect(warning).toContain("WindowsSimpChinese");
    expect(warning).toMatch(/conflict/i);
    expect(warning).toMatch(/auto-selected UTF-8/i);

    const overridden = await detectGisEncoding(tab, "CP936");
    expect(overridden).toMatchObject({ source: "user", declaredEncoding: "CP936", detectedEncoding: "CP936" });
    expect(overridden.warnings.some((item) => item.includes("explicitly set to CP936"))).toBe(true);
  });

  it("auto-reselects UTF-8 when a MapInfo MIF charset conflicts with UTF-8 attribute text", async () => {
    const directory = await makeDirectory();
    const mif = path.join(directory, "roads.mif");
    await writeFile(mif, Buffer.concat([
      Buffer.from('Version 300\r\nCharset "WindowsSimpChinese"\r\nDelimiter ","\r\nColumns 1\r\n  name Char(40)\r\nData\r\n', "ascii"),
      Buffer.from('"北京市路"\r\n', "utf8"),
    ]));

    const detected = await detectGisEncoding(mif);
    expect(detected).toMatchObject({ source: "heuristic", declaredEncoding: "CP936", detectedEncoding: "UTF-8" });
    expect(detected.warnings.join("\n")).toContain("WindowsSimpChinese");
  });

  it("auto-detects a short BOM-less CSV with clear GBK Chinese content and warns", async () => {
    const directory = await makeDirectory();
    const csv = path.join(directory, "short-gbk.csv");
    await writeFile(csv, Buffer.concat([
      Buffer.from("name,city\r\n", "ascii"),
      Buffer.from("B1B1BEA9CAD0C2B7", "hex"),
      Buffer.from(",", "ascii"),
      Buffer.from("C3FBB3C6", "hex"),
      Buffer.from("\r\n", "ascii"),
    ]));

    const detected = await detectGisEncoding(csv);
    expect(detected).toMatchObject({ source: "heuristic", detectedEncoding: "GB18030" });
    expect(detected.confidence).toBeGreaterThanOrEqual(0.8);
    expect(detected.warnings[0]).toContain("complete file");
    expect(detected.warnings[0]).toContain("verify the attribute preview");
    expect(effectiveSourceEncoding(detected)).toBe("GB18030");

    const overridden = await detectGisEncoding(csv, "UTF-8");
    expect(overridden).toMatchObject({ source: "user", detectedEncoding: "UTF-8" });
    expect(overridden.warnings.some((warning) => warning.includes("explicitly set to UTF-8"))).toBe(true);
  });

  it("keeps clean UTF-8 and GBK declarations without mis-selecting and honours explicit overrides", async () => {
    const directory = await makeDirectory();
    const utf8Shape = path.join(directory, "utf8.shp");
    const gbkShape = path.join(directory, "gbk.shp");
    const gbkHex = "B1B1BEA9CAD0C2B7";
    const utf8Hex = Buffer.from("北京市路", "utf8").toString("hex");
    await writeFile(utf8Shape, Buffer.from([0]));
    await writeFile(path.join(directory, "utf8.cpg"), "UTF-8");
    await writeFile(path.join(directory, "utf8.dbf"), makeDbf(Array(12).fill(utf8Hex)));
    await writeFile(gbkShape, Buffer.from([0]));
    await writeFile(path.join(directory, "gbk.cpg"), "GBK");
    await writeFile(path.join(directory, "gbk.dbf"), makeDbf(Array(12).fill(gbkHex)));

    const utf8Result = await detectGisEncoding(utf8Shape);
    expect(utf8Result).toMatchObject({ source: "metadata", declaredEncoding: "UTF-8", confidence: 1 });
    expect(utf8Result.detectedEncoding).toBeUndefined();
    expect(utf8Result.warnings).toEqual([]);
    const gbkResult = await detectGisEncoding(gbkShape);
    expect(gbkResult).toMatchObject({ source: "metadata", declaredEncoding: "CP936", confidence: 1 });
    expect(gbkResult.detectedEncoding).toBeUndefined();
    expect(gbkResult.warnings).toEqual([]);

    const normalTab = path.join(directory, "normal.tab");
    await writeFile(normalTab, '!table\r\n!version 300\r\n!charset WindowsSimpChinese\r\nDefinition Table\r\n', "latin1");
    await writeFile(path.join(directory, "normal.dat"), Buffer.concat([
      Buffer.from("B1B1BEA9CAD0C2B7", "hex"), Buffer.from([0]),
      Buffer.from("D6D0CEC4B5C0C2B7", "hex"), Buffer.from([0]),
    ]));
    expect(await detectGisEncoding(normalTab)).toMatchObject({ source: "metadata", declaredEncoding: "CP936", confidence: 1 });

    const explicit = await detectGisEncoding(gbkShape, "UTF-8");
    expect(explicit).toMatchObject({ source: "user", declaredEncoding: "CP936", detectedEncoding: "UTF-8", confidence: 1 });
  });

  it("keeps declared GBK for a >64 KB MapInfo TAB whose DAT sample boundary splits a multibyte character", async () => {
    const directory = await makeDirectory();
    const tab = path.join(directory, "large.tab");
    const datPath = path.join(directory, "large.dat");
    await writeFile(tab, '!table\r\n!version 900\r\n!charset WindowsSimpChinese\r\nDefinition Table\r\n  Type NATIVE Charset "WindowsSimpChinese"\r\n  Fields 2\r\n    name Char (254) ;\r\n', "latin1");

    const header = Buffer.alloc(32, 0xff);
    header[0] = 0x02;
    header[1] = 0x00;
    const firstName = Buffer.concat([Buffer.from("B1B1BEA9CAD0C2B7", "hex"), Buffer.from([0])]);
    // header (32) + name (8 + NUL) = 41, so 65535 is the first byte of a
    // two-byte GBK character and 65536 its second byte.
    const fillerLength = 65536 - (header.length + firstName.length) + 1;
    expect(fillerLength % 2).toBe(0);
    const filler = Buffer.from("B5C0C2B7C3FBB3C6B1B1BEA9CAD0C2B7".repeat(5000), "hex").subarray(0, fillerLength);
    const dat = Buffer.concat([header, firstName, filler, Buffer.from([0])]);
    expect(dat.length).toBeGreaterThan(64 * 1024);
    await writeFile(datPath, dat);
    const originalTab = await readFile(tab);
    const originalDat = await readFile(datPath);

    const detected = await detectGisEncoding(tab);
    expect(detected).toMatchObject({ source: "metadata", declaredEncoding: "CP936", confidence: 1 });
    expect(detected.detectedEncoding).toBeUndefined();
    expect(detected.warnings).toEqual([]);
    expect(await readFile(tab)).toEqual(originalTab);
    expect(await readFile(datPath)).toEqual(originalDat);
  });

  it("keeps declared UTF-8 for a >64 KB MapInfo MIF whose sample boundary splits a multibyte character", async () => {
    const directory = await makeDirectory();
    const mif = path.join(directory, "large.mif");
    const header = Buffer.from('Version 300\r\nCharset "UTF-8"\r\nDelimiter ","\r\nColumns 1\r\n  name Char(40)\r\nData\r\n', "ascii");
    const line = Buffer.from('"北京市路"\r\n', "utf8");
    const parts = [header];
    let length = header.length;
    while (length + line.length <= 65535) {
      parts.push(line);
      length += line.length;
    }
    if (length < 65535) {
      const padding = Buffer.alloc(65535 - length, 0x20);
      parts.push(padding);
      length += padding.length;
    }
    expect(length).toBe(65535);
    // The first byte of the 3-byte UTF-8 character lands at offset 65535.
    parts.push(Buffer.from("北京市路".repeat(20_000), "utf8"));
    const original = Buffer.concat(parts);
    expect(original.length).toBeGreaterThan(64 * 1024);
    await writeFile(mif, original);

    const detected = await detectGisEncoding(mif);
    expect(detected).toMatchObject({ source: "metadata", declaredEncoding: "UTF-8", confidence: 1 });
    expect(detected.detectedEncoding).toBeUndefined();
    expect(detected.warnings).toEqual([]);
    expect(await readFile(mif)).toEqual(original);
  });

  it("repairs UTF-8 CSV cells in quoted multiline fields without changing the source", async () => {
    const directory = await makeDirectory();
    const csv = path.join(directory, "garbled.csv");
    const original = Buffer.from(
      'name,note\r\n"鍚堝苟杈撳嚭","line1\nline2"\r\n"正常中文","第一行\r\n第二行"\r\n',
      "utf8",
    );
    await writeFile(csv, original);

    const prepared = await prepareGisInput(csv, "UTF-8", process.env);
    expect(prepared.path).not.toBe(csv);
    try {
      expect(await readFile(prepared.path, "utf8")).toBe(
        'name,note\r\n"合并输出","line1\nline2"\r\n"正常中文","第一行\r\n第二行"\r\n',
      );
      expect(prepared.repair).toMatchObject({
        applied: true,
        fields: ["name"],
        count: 1,
      });
      expect(prepared.repair?.samples).toEqual([
        { field: "name", before: "鍚堝苟杈撳嚭", after: "合并输出" },
      ]);
      expect(prepared.warnings?.some((warning) => /repaired/i.test(warning))).toBe(true);
      expect(await readFile(csv)).toEqual(original);
    } finally {
      await prepared.cleanup();
    }
    await expect(readFile(prepared.path)).rejects.toThrow();
  });

  it("repairs GeoJSON property names and values while preserving structure and rejects invalid JSON", async () => {
    const directory = await makeDirectory();
    const geojson = path.join(directory, "garbled.geojson");
    const original = {
      type: "FeatureCollection",
      features: [
        {
          type: "Feature",
          properties: {
            "鍚堝苟杈撳嚭": "鍚堝苟杈撳嚭",
            name: "鍚堝苟杈撳嚭",
            normal: "正常中文",
            ascii: "road",
          },
          geometry: { type: "Point", coordinates: [116.4, 39.9] },
        },
      ],
    };
    const originalBytes = Buffer.from(JSON.stringify(original), "utf8");
    await writeFile(geojson, originalBytes);

    const prepared = await prepareGisInput(geojson, "UTF-8", process.env);
    expect(prepared.path).not.toBe(geojson);
    try {
      const parsed = JSON.parse(await readFile(prepared.path, "utf8")) as {
        type: string;
        features: Array<{
          type: string;
          properties: Record<string, string>;
          geometry: { type: string; coordinates: number[] };
        }>;
      };
      expect(parsed.type).toBe("FeatureCollection");
      expect(parsed.features[0]?.type).toBe("Feature");
      expect(parsed.features[0]?.geometry).toEqual({ type: "Point", coordinates: [116.4, 39.9] });
      expect(parsed.features[0]?.properties).toEqual({
        "合并输出": "合并输出",
        name: "合并输出",
        normal: "正常中文",
        ascii: "road",
      });
      expect(prepared.repair).toMatchObject({ applied: true });
      expect(prepared.repair?.fields).toEqual(expect.arrayContaining(["合并输出", "name"]));
      expect(prepared.repair?.count).toBeGreaterThanOrEqual(3);
      expect(prepared.warnings?.some((warning) => /repaired/i.test(warning))).toBe(true);
      expect(await readFile(geojson)).toEqual(originalBytes);
    } finally {
      await prepared.cleanup();
    }
    await expect(readFile(prepared.path)).rejects.toThrow();

    const invalid = path.join(directory, "invalid.geojson");
    await writeFile(invalid, '{"type":"FeatureCollection","features":[');
    await expect(prepareGisInput(invalid, "UTF-8", process.env)).rejects.toThrow();
  });

  it("blocks irrecoverable CSV garbled text by default and supports reportOnly and acceptGarbledText", async () => {
    const directory = await makeDirectory();
    const csv = path.join(directory, "irrecoverable.csv");
    const original = Buffer.from('name,city\r\n"锟斤拷","ï¿½"\r\n', "utf8");
    await writeFile(csv, original);

    let blocked: unknown;
    try {
      await prepareGisInput(csv, "UTF-8", process.env);
    } catch (error) {
      blocked = error;
    }
    expect(blocked).toBeInstanceOf(GisEncodingBlockedError);
    const blockedError = blocked as GisEncodingBlockedError;
    expect(blockedError.code).toBe("garbled-text-blocked");
    expect(blockedError.issue.code).toBe("garbled-text-blocked");
    expect(blockedError.issue.status).toBe("irrecoverable");
    expect(blockedError.issue.fields).toEqual(expect.arrayContaining(["name", "city"]));
    expect(blockedError.issue.samples.map((sample) => sample.before)).toEqual(expect.arrayContaining(["锟斤拷", "ï¿½"]));

    const reportOptions: PrepareGisInputOptions = { reportOnly: true };
    const reported = await prepareGisInput(csv, "UTF-8", process.env, undefined, false, reportOptions);
    try {
      expect(reported.encodingIssue).toMatchObject({
        code: "garbled-text-blocked",
        status: "irrecoverable",
      });
      expect(reported.encodingIssue?.samples.map((sample) => sample.before)).toEqual(expect.arrayContaining(["锟斤拷", "ï¿½"]));
      expect(await readFile(reported.path, "utf8")).toBe('name,city\r\n"锟斤拷","ï¿½"\r\n');
      expect(await readFile(csv)).toEqual(original);
    } finally {
      await reported.cleanup();
    }

    const accepted = await prepareGisInput(csv, "UTF-8", process.env, undefined, false, { acceptGarbledText: true });
    try {
      expect(accepted.encodingIssue).toMatchObject({ code: "garbled-text-blocked" });
      expect(accepted.warnings?.some((warning) => /garbled|irreversible/i.test(warning))).toBe(true);
      expect(await readFile(accepted.path, "utf8")).toBe('name,city\r\n"锟斤拷","ï¿½"\r\n');
      expect(await readFile(csv)).toEqual(original);
    } finally {
      await accepted.cleanup();
    }
  });

  it("scans the complete CSV beyond the bounded encoding sample window", async () => {
    const directory = await makeDirectory();
    const csv = path.join(directory, "large-garbled.csv");
    const padding = "row\r\n".repeat(70_000);
    expect(padding.length).toBeGreaterThan(256 * 1024);
    await writeFile(csv, Buffer.from(`name\r\n${padding}锟斤拷\r\n`, "utf8"));

    await expect(prepareGisInput(csv, "UTF-8", process.env)).rejects.toBeInstanceOf(GisEncodingBlockedError);

    const reported = await prepareGisInput(csv, "UTF-8", process.env, undefined, false, { reportOnly: true });
    try {
      expect(reported.encodingIssue).toMatchObject({ code: "garbled-text-blocked" });
      expect(reported.encodingIssue?.samples.some((sample) => sample.before === "锟斤拷")).toBe(true);
    } finally {
      await reported.cleanup();
    }
  });

  it("only repairs mojibake values and leaves normal Chinese and ASCII values in the same field unchanged", async () => {
    const directory = await makeDirectory();
    const csv = path.join(directory, "mixed.csv");
    await writeFile(csv, Buffer.from("name\r\n鍚堝苟杈撳嚭\r\n合并输出\r\nroad\r\n", "utf8"));

    const prepared = await prepareGisInput(csv, "UTF-8", process.env);
    try {
      expect(await readFile(prepared.path, "utf8")).toBe("name\r\n合并输出\r\n合并输出\r\nroad\r\n");
      expect(prepared.repair).toMatchObject({ applied: true, fields: ["name"], count: 1 });
      expect(prepared.repair?.samples).toEqual([
        { field: "name", before: "鍚堝苟杈撳嚭", after: "合并输出" },
      ]);
    } finally {
      await prepared.cleanup();
    }
  });

  it("stages repaired UTF-8 copies for KML, GML, DXF and MIF text formats", async () => {
    const directory = await makeDirectory();

    const kml = path.join(directory, "places.kml");
    const kmlOriginal = Buffer.from(
      '<?xml version="1.0" encoding="UTF-8"?>\r\n<kml><Placemark><name>鍚堝苟杈撳嚭</name><ExtendedData><Data name="name"><value>鍚堝苟杈撳嚭</value></Data></ExtendedData><Point><coordinates>116.4,39.9,0</coordinates></Point></Placemark></kml>',
      "utf8",
    );
    await writeFile(kml, kmlOriginal);
    const preparedKml = await prepareGisInput(kml, "UTF-8", process.env);
    try {
      expect(preparedKml.path).not.toBe(kml);
      expect(preparedKml.repair?.applied).toBe(true);
      const stagedKml = await readFile(preparedKml.path, "utf8");
      expect(stagedKml).toContain("<name>合并输出</name>");
      expect(stagedKml).toContain('<Data name="name"><value>合并输出</value></Data>');
      expect(stagedKml).toContain("<Point><coordinates>116.4,39.9,0</coordinates></Point>");
      expect(await readFile(kml)).toEqual(kmlOriginal);
    } finally {
      await preparedKml.cleanup();
    }
    await expect(readFile(preparedKml.path)).rejects.toThrow();

    const gml = path.join(directory, "places.gml");
    await writeFile(gml, Buffer.from(
      '<gml:FeatureCollection xmlns:gml="http://www.opengis.net/gml"><gml:featureMember><name>鍚堝苟杈撳嚭</name></gml:featureMember></gml:FeatureCollection>',
      "utf8",
    ));
    const preparedGml = await prepareGisInput(gml, "UTF-8", process.env);
    try {
      expect(preparedGml.path).not.toBe(gml);
      expect(await readFile(preparedGml.path, "utf8")).toContain("<name>合并输出</name>");
    } finally {
      await preparedGml.cleanup();
    }

    const dxf = path.join(directory, "labels.dxf");
    const dxfOriginal = Buffer.from(
      "0\r\nSECTION\r\n2\r\nENTITIES\r\n0\r\nTEXT\r\n1\r\n鍚堝苟杈撳嚭\r\n0\r\nENDSEC\r\n0\r\nEOF\r\n",
      "utf8",
    );
    await writeFile(dxf, dxfOriginal);
    const preparedDxf = await prepareGisInput(dxf, "UTF-8", process.env);
    try {
      expect(preparedDxf.path).not.toBe(dxf);
      expect(preparedDxf.repair?.applied).toBe(true);
      expect(await readFile(preparedDxf.path, "utf8")).toBe(
        "0\r\nSECTION\r\n2\r\nENTITIES\r\n0\r\nTEXT\r\n1\r\n合并输出\r\n0\r\nENDSEC\r\n0\r\nEOF\r\n",
      );
      expect(await readFile(dxf)).toEqual(dxfOriginal);
    } finally {
      await preparedDxf.cleanup();
    }

    const mif = path.join(directory, "roads.mif");
    const mid = path.join(directory, "roads.mid");
    const mifOriginal = Buffer.from(
      'Version 300\r\nCharset "UTF-8"\r\nDelimiter ","\r\nColumns 1\r\n    name Char(40)\r\nData\r\n"鍚堝苟杈撳嚭"\r\n',
      "utf8",
    );
    const midOriginal = Buffer.from('"鍚堝苟杈撳嚭"\r\n', "utf8");
    await writeFile(mif, mifOriginal);
    await writeFile(mid, midOriginal);
    const preparedMif = await prepareGisInput(mif, "UTF-8", process.env);
    try {
      expect(preparedMif.path).not.toBe(mif);
      expect(preparedMif.repair?.applied).toBe(true);
      expect(await readFile(preparedMif.path, "utf8")).toContain('"合并输出"');
      const stagedMid = path.join(path.dirname(preparedMif.path), "roads.mid");
      expect(await readFile(stagedMid, "utf8")).toBe('"合并输出"\r\n');
      expect(await readFile(mif)).toEqual(mifOriginal);
      expect(await readFile(mid)).toEqual(midOriginal);
    } finally {
      await preparedMif.cleanup();
    }
  });

  it("repairs MIF values with LargeInt columns without field misalignment", async () => {
    const directory = await makeDirectory();
    const mif = path.join(directory, "roads.mif");
    const mid = path.join(directory, "roads.mid");
    const mifOriginal = Buffer.from(
      'Version 300\r\nCharset "UTF-8"\r\nDelimiter ","\r\nColumns 3\r\n    name Char(40)\r\n    osm_id LargeInt\r\n    layer Char(40)\r\nData\r\n"鍚堝苟杈撳嚭",42,"鍚堝苟杈撳嚭"\r\n',
      "utf8",
    );
    const midOriginal = Buffer.from('"鍚堝苟杈撳嚭",42,"鍚堝苟杈撳嚭"\r\n', "utf8");
    await writeFile(mif, mifOriginal);
    await writeFile(mid, midOriginal);

    const prepared = await prepareGisInput(mif, "UTF-8", process.env);
    try {
      expect(prepared.path).not.toBe(mif);
      expect(prepared.repair).toMatchObject({ applied: true, count: 4, fields: ["name", "layer"] });
      expect(await readFile(prepared.path, "utf8")).toContain('"合并输出",42,"合并输出"');
      const stagedMid = path.join(path.dirname(prepared.path), "roads.mid");
      expect(await readFile(stagedMid, "utf8")).toBe('"合并输出",42,"合并输出"\r\n');
      expect(await readFile(mif)).toEqual(mifOriginal);
      expect(await readFile(mid)).toEqual(midOriginal);
    } finally {
      await prepared.cleanup();
    }
  });

  it("blocks irreversible artifacts in GeoJSON geometry foreign members and crs names", async () => {
    const directory = await makeDirectory();
    const geojson = path.join(directory, "opaque.geojson");
    const original = Buffer.from(JSON.stringify({
      type: "FeatureCollection",
      crs: { type: "name", properties: { name: "锟斤拷" } },
      features: [
        {
          type: "Feature",
          properties: { name: "road" },
          geometry: { type: "Point", coordinates: [116.4, 39.9], foreignMember: "ï¿½" },
        },
      ],
    }), "utf8");
    await writeFile(geojson, original);

    let blocked: unknown;
    try {
      await prepareGisInput(geojson, "UTF-8", process.env);
    } catch (error) {
      blocked = error;
    }
    expect(blocked).toBeInstanceOf(GisEncodingBlockedError);
    const blockedError = blocked as GisEncodingBlockedError;
    expect(blockedError.issue).toMatchObject({
      code: "garbled-text-blocked",
      status: "irrecoverable",
    });
    expect(blockedError.issue.fields).toEqual(expect.arrayContaining(["name", "foreignMember"]));
    expect(blockedError.issue.samples.map((sample) => sample.before)).toEqual(
      expect.arrayContaining(["锟斤拷", "ï¿½"]),
    );

    const reported = await prepareGisInput(geojson, "UTF-8", process.env, undefined, false, { reportOnly: true });
    try {
      expect(reported.encodingIssue).toMatchObject({
        code: "garbled-text-blocked",
        status: "irrecoverable",
      });
      expect(reported.encodingIssue?.samples.map((sample) => sample.before)).toEqual(
        expect.arrayContaining(["锟斤拷", "ï¿½"]),
      );
      expect(await readFile(reported.path)).toEqual(original);
      expect(await readFile(geojson)).toEqual(original);
    } finally {
      await reported.cleanup();
    }

    const accepted = await prepareGisInput(geojson, "UTF-8", process.env, undefined, false, { acceptGarbledText: true });
    try {
      expect(accepted.encodingIssue).toMatchObject({ code: "garbled-text-blocked", status: "irrecoverable" });
      expect(accepted.warnings?.some((warning) => /garbled|irreversible/i.test(warning))).toBe(true);
      expect(await readFile(accepted.path)).toEqual(original);
    } finally {
      await accepted.cleanup();
    }
  });

  it("preserves raw JSON numbers and formatting when repairing JSON and GeoJSON", async () => {
    const directory = await makeDirectory();
    const geojson = path.join(directory, "precise.geojson");
    const geojsonRaw = '{ "type": "Feature", "features": [ { "type": "Feature", "properties": { '
      + '"id": 9007199254740993, "precise": 1.2345678901234567890123456789, "name": "鍚堝苟杈撳嚭" }, '
      + '"geometry": { "type": "Point", "coordinates": [ 116.40000000000000001, 39.90000000000000001 ] } } ] }';
    await writeFile(geojson, geojsonRaw, "utf8");

    const preparedGeoJson = await prepareGisInput(geojson, "UTF-8", process.env);
    try {
      expect(preparedGeoJson.repair?.applied).toBe(true);
      expect(await readFile(preparedGeoJson.path, "utf8")).toBe(geojsonRaw.replace("鍚堝苟杈撳嚭", "合并输出"));
    } finally {
      await preparedGeoJson.cleanup();
    }

    const json = path.join(directory, "precise.json");
    const jsonRaw = '{\n  "id": 9007199254740993,\n  "precise": 1.2345678901234567890123456789,\n  "name": "鍚堝苟杈撳嚭"\n}\n';
    await writeFile(json, jsonRaw, "utf8");
    const preparedJson = await prepareGisInput(json, "UTF-8", process.env);
    try {
      expect(preparedJson.repair?.applied).toBe(true);
      const staged = await readFile(preparedJson.path, "utf8");
      expect(staged).toBe(jsonRaw.replace("鍚堝苟杈撳嚭", "合并输出"));
      expect(staged).toContain("9007199254740993");
      expect(staged).toContain("1.2345678901234567890123456789");
    } finally {
      await preparedJson.cleanup();
    }
  });

  it("records a blocking issue instead of overwriting a property when a repaired key collides", async () => {
    const directory = await makeDirectory();
    const geojson = path.join(directory, "collision.geojson");
    const original = Buffer.from(JSON.stringify({
      type: "Feature",
      properties: { "鍚堝苟杈撳嚭": "first", "合并输出": "second" },
      geometry: null,
    }), "utf8");
    await writeFile(geojson, original);

    let blocked: unknown;
    try {
      await prepareGisInput(geojson, "UTF-8", process.env);
    } catch (error) {
      blocked = error;
    }
    expect(blocked).toBeInstanceOf(GisEncodingBlockedError);
    const blockedError = blocked as GisEncodingBlockedError;
    expect(blockedError.issue).toMatchObject({
      code: "garbled-text-blocked",
      status: "uncertain",
    });
    expect(blockedError.issue.fields).toEqual(expect.arrayContaining(["鍚堝苟杈撳嚭"]));

    const reported = await prepareGisInput(geojson, "UTF-8", process.env, undefined, false, { reportOnly: true });
    try {
      expect(reported.encodingIssue).toMatchObject({
        code: "garbled-text-blocked",
        status: "uncertain",
      });
      expect(reported.encodingIssue?.samples.map((sample) => sample.before)).toContain("鍚堝苟杈撳嚭");
      const parsed = JSON.parse(await readFile(reported.path, "utf8")) as {
        properties: Record<string, string>;
      };
      expect(parsed.properties).toEqual({
        "鍚堝苟杈撳嚭": "first",
        "合并输出": "second",
      });
      expect(await readFile(geojson)).toEqual(original);
    } finally {
      await reported.cleanup();
    }
  });

  it("stages clean non-UTF-8 DXF when the declared code page mismatches or is absent", async () => {
    const directory = await makeDirectory();
    const gbkName = Buffer.from("B5C0C2B7C3FBB3C6", "hex");

    const mismatched = path.join(directory, "mismatched.dxf");
    const mismatchedOriginal = Buffer.concat([
      Buffer.from("0\r\nSECTION\r\n2\r\nHEADER\r\n9\r\n$DWGCODEPAGE\r\n3\r\nANSI_1252\r\n0\r\nENDSEC\r\n0\r\nSECTION\r\n2\r\nENTITIES\r\n0\r\nTEXT\r\n1\r\n", "ascii"),
      gbkName,
      Buffer.from("\r\n0\r\nENDSEC\r\n0\r\nEOF\r\n", "ascii"),
    ]);
    await writeFile(mismatched, mismatchedOriginal);
    const prepared = await prepareGisInput(mismatched, "CP936", process.env);
    try {
      expect(prepared.path).not.toBe(mismatched);
      expect(prepared.repair).toBeUndefined();
      expect(prepared.encodingIssue).toBeUndefined();
      const staged = await readFile(prepared.path, "utf8");
      expect(staged).toContain("道路名称");
      expect(staged).toMatch(/9\r?\n\$DWGCODEPAGE\r?\n3\r?\nUTF-8/);
      expect(await readFile(mismatched)).toEqual(mismatchedOriginal);
    } finally {
      await prepared.cleanup();
    }
    await expect(readFile(prepared.path)).rejects.toThrow();

    const absent = path.join(directory, "absent.dxf");
    const absentOriginal = Buffer.concat([
      Buffer.from("0\r\nSECTION\r\n2\r\nENTITIES\r\n0\r\nTEXT\r\n1\r\n", "ascii"),
      gbkName,
      Buffer.from("\r\n0\r\nENDSEC\r\n0\r\nEOF\r\n", "ascii"),
    ]);
    await writeFile(absent, absentOriginal);
    const preparedAbsent = await prepareGisInput(absent, "CP936", process.env);
    try {
      expect(preparedAbsent.path).not.toBe(absent);
      const staged = await readFile(preparedAbsent.path, "utf8");
      expect(staged).toContain("道路名称");
      expect(staged).toMatch(/9\r?\n\$DWGCODEPAGE\r?\n3\r?\nUTF-8/);
      expect(await readFile(absent)).toEqual(absentOriginal);
    } finally {
      await preparedAbsent.cleanup();
    }
  });

  it("repairs UTF-8 DBF character fields in a staged Shapefile copy and preserves companions", async () => {
    const directory = await makeDirectory();
    const shape = path.join(directory, "roads.shp");
    const dbf = path.join(directory, "roads.dbf");
    const originalShp = Buffer.from([0, 1, 2, 3, 4]);
    const originalShx = Buffer.from([5, 6, 7]);
    const originalPrj = Buffer.from('GEOGCS["WGS 84"]', "ascii");
    const originalQix = Buffer.from([8, 9]);
    await writeFile(shape, originalShp);
    await writeFile(path.join(directory, "roads.shx"), originalShx);
    await writeFile(path.join(directory, "roads.prj"), originalPrj);
    await writeFile(path.join(directory, "roads.qix"), originalQix);
    await writeFile(path.join(directory, "roads.cpg"), "UTF-8");
    const fields: TestDbfField[] = [
      { name: "NAME", type: "C", length: 24 },
      { name: "COUNT", type: "N", length: 4 },
    ];
    const row = (value: string, count: string): string => {
      const encoded = Buffer.from(value, "utf8");
      return Buffer.concat([
        encoded,
        Buffer.alloc(24 - encoded.length, 0x20),
        Buffer.from(count.padStart(4, " "), "ascii"),
      ]).toString("hex");
    };
    const mojibake = "鍚堝苟杈撳嚭";
    const originalDbf = makeDbf([row(mojibake, "7"), row("正常中文", "42"), row("road", "100")], { fields });
    await writeFile(dbf, originalDbf);

    const prepared = await prepareGisInput(shape, "UTF-8", process.env);
    const stagedDirectory = path.dirname(prepared.path);
    try {
      expect(prepared.path).not.toBe(shape);
      expect(prepared.openOptions).toEqual(["ENCODING=UTF-8"]);
      const stagedDbf = await readFile(path.join(stagedDirectory, "roads.dbf"));
      expect(await readFile(path.join(stagedDirectory, "roads.cpg"), "utf8")).toBe("UTF-8");
      const headerLength = stagedDbf.readUInt16LE(8);
      const recordLength = stagedDbf.readUInt16LE(10);
      expect(headerLength).toBe(originalDbf.readUInt16LE(8));
      expect(recordLength).toBe(originalDbf.readUInt16LE(10));
      expect(stagedDbf.readUInt32LE(4)).toBe(3);
      const readName = (index: number) => stagedDbf
        .subarray(headerLength + index * recordLength + 1, headerLength + index * recordLength + 1 + 24)
        .toString("utf8")
        .replace(/ +$/, "");
      const readCount = (index: number) => stagedDbf
        .subarray(headerLength + index * recordLength + 25, headerLength + index * recordLength + 29)
        .toString("ascii");
      expect([readName(0), readName(1), readName(2)]).toEqual(["合并输出", "正常中文", "road"]);
      expect([readCount(0), readCount(1), readCount(2)]).toEqual(["   7", "  42", " 100"]);
      expect(stagedDbf.length).toBe(headerLength + 3 * recordLength + 1);
      expect(stagedDbf[stagedDbf.length - 1]).toBe(0x1a);
      expect(prepared.repair).toMatchObject({ applied: true, fields: ["NAME"], count: 1 });
      expect(prepared.repair?.samples).toEqual([{ field: "NAME", before: mojibake, after: "合并输出" }]);
      expect(prepared.warnings?.some((warning) => /repaired/i.test(warning))).toBe(true);
      expect(await readFile(path.join(stagedDirectory, "roads.shp"))).toEqual(originalShp);
      expect(await readFile(path.join(stagedDirectory, "roads.shx"))).toEqual(originalShx);
      expect(await readFile(path.join(stagedDirectory, "roads.prj"))).toEqual(originalPrj);
      expect(await readFile(path.join(stagedDirectory, "roads.qix"))).toEqual(originalQix);
      expect(await readFile(shape)).toEqual(originalShp);
      expect(await readFile(dbf)).toEqual(originalDbf);
      expect(await readFile(path.join(directory, "roads.cpg"), "utf8")).toBe("UTF-8");
    } finally {
      await prepared.cleanup();
    }
    await expect(readFile(path.join(stagedDirectory, "roads.dbf"))).rejects.toThrow();
  });

  it("widens DBF fields and switches the staged charset to UTF-8 when repaired text exceeds the original width", async () => {
    const directory = await makeDirectory();
    const shape = path.join(directory, "roads.shp");
    const dbf = path.join(directory, "roads.dbf");
    await writeFile(shape, Buffer.from([1, 2, 3]));
    await writeFile(path.join(directory, "roads.shx"), Buffer.from([4, 5, 6]));
    await writeFile(path.join(directory, "roads.cpg"), "Windows-1252");
    const mojibake = "ºÏ²¢Êä³ö";
    const mojibakeBytes = Buffer.from(mojibake, "latin1");
    expect(mojibakeBytes.length).toBe(8);
    const originalDbf = makeDbf([
      Buffer.concat([mojibakeBytes, Buffer.from("  ", "ascii")]).toString("hex"),
    ], { fields: [{ name: "NAME", type: "C", length: 10 }] });
    await writeFile(dbf, originalDbf);

    const prepared = await prepareGisInput(shape, "CP1252", process.env);
    const stagedDirectory = path.dirname(prepared.path);
    try {
      expect(prepared.path).not.toBe(shape);
      expect(prepared.openOptions).toEqual(["ENCODING=UTF-8"]);
      expect(await readFile(path.join(stagedDirectory, "roads.cpg"), "utf8")).toBe("UTF-8");
      const stagedDbf = await readFile(path.join(stagedDirectory, "roads.dbf"));
      const headerLength = stagedDbf.readUInt16LE(8);
      const recordLength = stagedDbf.readUInt16LE(10);
      expect(headerLength).toBe(65);
      expect(recordLength).toBe(13);
      expect(stagedDbf.readUInt32LE(4)).toBe(1);
      expect(stagedDbf[32 + 16]).toBe(12);
      expect(stagedDbf[32 + 32]).toBe(0x0d);
      expect(stagedDbf.length).toBe(headerLength + recordLength + 1);
      expect(stagedDbf[stagedDbf.length - 1]).toBe(0x1a);
      expect(stagedDbf.subarray(headerLength + 1, headerLength + 1 + 12).toString("utf8")).toBe("合并输出");
      expect(prepared.repair).toMatchObject({ applied: true, fields: ["NAME"], count: 1 });
      expect(prepared.repair?.samples).toEqual([{ field: "NAME", before: mojibake, after: "合并输出" }]);
      expect(await readFile(dbf)).toEqual(originalDbf);
      expect(await readFile(path.join(directory, "roads.cpg"), "utf8")).toBe("Windows-1252");
    } finally {
      await prepared.cleanup();
    }
  });

  it("blocks irrecoverable DBF text by default and supports reportOnly and acceptGarbledText", async () => {
    const directory = await makeDirectory();
    const shape = path.join(directory, "roads.shp");
    const dbf = path.join(directory, "roads.dbf");
    await writeFile(shape, Buffer.from([1]));
    await writeFile(path.join(directory, "roads.cpg"), "UTF-8");
    const garbled = "锟斤拷";
    const row = (value: string): string => {
      const encoded = Buffer.from(value, "utf8");
      return Buffer.concat([encoded, Buffer.alloc(40 - encoded.length, 0x20)]).toString("hex");
    };
    const originalDbf = makeDbf([row(garbled), row("正常")], { fields: [{ name: "NAME", type: "C", length: 40 }] });
    await writeFile(dbf, originalDbf);

    let blocked: unknown;
    try {
      await prepareGisInput(shape, "UTF-8", process.env);
    } catch (error) {
      blocked = error;
    }
    expect(blocked).toBeInstanceOf(GisEncodingBlockedError);
    const blockedError = blocked as GisEncodingBlockedError;
    expect(blockedError.code).toBe("garbled-text-blocked");
    expect(blockedError.issue).toMatchObject({
      code: "garbled-text-blocked",
      status: "irrecoverable",
      fields: ["NAME"],
    });
    expect(blockedError.issue.samples).toEqual([{ field: "NAME", before: garbled }]);
    expect(await readFile(dbf)).toEqual(originalDbf);

    const reported = await prepareGisInput(shape, "UTF-8", process.env, undefined, false, { reportOnly: true });
    try {
      expect(reported.path).not.toBe(shape);
      expect(reported.encodingIssue).toMatchObject({ code: "garbled-text-blocked", status: "irrecoverable" });
      expect(reported.repair).toBeUndefined();
      const stagedDbf = await readFile(path.join(path.dirname(reported.path), "roads.dbf"));
      const headerLength = stagedDbf.readUInt16LE(8);
      const recordLength = stagedDbf.readUInt16LE(10);
      expect(stagedDbf.subarray(headerLength + 1, headerLength + 1 + 9).toString("utf8")).toBe(garbled);
      expect(stagedDbf.subarray(headerLength + recordLength + 1, headerLength + recordLength + 1 + 40).toString("utf8").trimEnd()).toBe("正常");
      expect(await readFile(dbf)).toEqual(originalDbf);
    } finally {
      await reported.cleanup();
    }
    await expect(readFile(reported.path)).rejects.toThrow();

    const accepted = await prepareGisInput(shape, "UTF-8", process.env, undefined, false, { acceptGarbledText: true });
    try {
      expect(accepted.path).not.toBe(shape);
      expect(accepted.encodingIssue).toMatchObject({ code: "garbled-text-blocked", status: "irrecoverable" });
      expect(accepted.warnings?.some((warning) => /garbled|irreversible/i.test(warning))).toBe(true);
      const stagedDbf = await readFile(path.join(path.dirname(accepted.path), "roads.dbf"));
      const headerLength = stagedDbf.readUInt16LE(8);
      expect(stagedDbf.subarray(headerLength + 1, headerLength + 1 + 9).toString("utf8")).toBe(garbled);
      expect(await readFile(dbf)).toEqual(originalDbf);
    } finally {
      await accepted.cleanup();
    }
  });

  it("stages MapInfo TAB copies with charset declarations matching the staged bytes", async () => {
    const directory = await makeDirectory();
    const gbkDirectory = path.join(directory, "gbk");
    await mkdir(gbkDirectory);
    const gbkFields = [
      { name: "name", type: "Char" as const, width: 40 },
      { name: "count", type: "Integer" as const, width: 4 },
    ];
    const gbkTab = path.join(gbkDirectory, "roads.tab");
    const gbkOriginalTab = makeMapInfoTab(gbkFields, { charset: "Neutral", version: 900 });
    const gbkOriginalDat = makeMapInfoDat(gbkFields, [
      { values: [Buffer.from("B1B1BEA9CAD0C2B7", "hex"), Buffer.from([42, 0, 0, 0])] },
      { values: [Buffer.from("B5C0C2B7C3FBB3C6", "hex"), Buffer.from([7, 0, 0, 0])] },
    ]);
    const originalMap = Buffer.from([1, 2, 3, 4]);
    const originalId = Buffer.from([5, 6, 7, 8]);
    await writeFile(gbkTab, gbkOriginalTab);
    await writeFile(path.join(gbkDirectory, "roads.dat"), gbkOriginalDat);
    await writeFile(path.join(gbkDirectory, "roads.map"), originalMap);
    await writeFile(path.join(gbkDirectory, "roads.id"), originalId);

    const gbkPrepared = await prepareGisInput(gbkTab, "GBK", process.env);
    const gbkStagedDirectory = path.dirname(gbkPrepared.path);
    try {
      expect(gbkPrepared.path).not.toBe(gbkTab);
      const stagedTab = (await readFile(gbkPrepared.path)).toString("latin1");
      expect(stagedTab).toContain("!charset WindowsSimpChinese");
      expect(stagedTab).toContain('Charset "WindowsSimpChinese"');
      expect(stagedTab).not.toMatch(/Neutral/i);
      expect(await readFile(path.join(gbkStagedDirectory, "roads.dat"))).toEqual(gbkOriginalDat);
      expect(await readFile(path.join(gbkStagedDirectory, "roads.map"))).toEqual(originalMap);
      expect(await readFile(path.join(gbkStagedDirectory, "roads.id"))).toEqual(originalId);
      expect(gbkPrepared.repair).toBeUndefined();
      expect(gbkPrepared.encodingIssue).toBeUndefined();
      expect(await readFile(gbkTab)).toEqual(gbkOriginalTab);
      expect(await readFile(path.join(gbkDirectory, "roads.dat"))).toEqual(gbkOriginalDat);
    } finally {
      await gbkPrepared.cleanup();
    }
    await expect(readFile(path.join(gbkStagedDirectory, "roads.tab"))).rejects.toThrow();

    const utf8Directory = path.join(directory, "utf8");
    await mkdir(utf8Directory);
    const utf8Fields = [{ name: "name", type: "Char" as const, width: 40 }];
    const utf8Tab = path.join(utf8Directory, "roads.tab");
    const utf8OriginalTab = makeMapInfoTab(utf8Fields, { charset: "Neutral", version: 300 });
    const utf8OriginalDat = makeMapInfoDat(utf8Fields, [
      { values: [Buffer.from("北京市路", "utf8")] },
    ]);
    await writeFile(utf8Tab, utf8OriginalTab);
    await writeFile(path.join(utf8Directory, "roads.dat"), utf8OriginalDat);
    await writeFile(path.join(utf8Directory, "roads.map"), originalMap);
    await writeFile(path.join(utf8Directory, "roads.id"), originalId);

    const utf8Prepared = await prepareGisInput(utf8Tab, "UTF-8", process.env);
    try {
      expect(utf8Prepared.path).not.toBe(utf8Tab);
      const stagedTab = (await readFile(utf8Prepared.path)).toString("latin1");
      expect(stagedTab).toContain("!charset UTF-8");
      expect(stagedTab).toContain("!version 1520");
      expect(stagedTab).toContain('Charset "UTF-8"');
      expect(stagedTab).not.toMatch(/Neutral/i);
      expect(decodeMapInfoDatRows(await readFile(path.join(path.dirname(utf8Prepared.path), "roads.dat")), [40], "utf-8"))
        .toEqual([["北京市路"]]);
      expect(await readFile(path.join(path.dirname(utf8Prepared.path), "roads.map"))).toEqual(originalMap);
      expect(await readFile(path.join(path.dirname(utf8Prepared.path), "roads.id"))).toEqual(originalId);
      expect(await readFile(utf8Tab)).toEqual(utf8OriginalTab);
      expect(await readFile(path.join(utf8Directory, "roads.dat"))).toEqual(utf8OriginalDat);
    } finally {
      await utf8Prepared.cleanup();
    }
  });

  it("repairs mojibake MapInfo TAB field values and field names without changing source files", async () => {
    const directory = await makeDirectory();
    const tab = path.join(directory, "roads.tab");
    const mojibakeFieldName = Buffer.from("e59088e5b9b6", "hex");
    const fields = [
      { name: "name", type: "Char" as const, width: 40 },
      { name: mojibakeFieldName, type: "Char" as const, width: 40 },
    ];
    const originalTab = makeMapInfoTab(fields, { charset: "Neutral", version: 900 });
    const originalDat = makeMapInfoDat(fields, [{
      values: [
        Buffer.from("e59088e5b9b6e8be93e587ba", "hex"),
        Buffer.from("B5C0C2B7C3FBB3C6", "hex"),
      ],
    }]);
    const originalMap = Buffer.from([9, 8, 7]);
    const originalId = Buffer.from([6, 5]);
    await writeFile(tab, originalTab);
    await writeFile(path.join(directory, "roads.dat"), originalDat);
    await writeFile(path.join(directory, "roads.map"), originalMap);
    await writeFile(path.join(directory, "roads.id"), originalId);

    const prepared = await prepareGisInput(tab, "GBK", process.env);
    const stagedDirectory = path.dirname(prepared.path);
    try {
      expect(prepared.path).not.toBe(tab);
      const stagedTabBytes = await readFile(prepared.path);
      const stagedTab = new TextDecoder("gbk", { fatal: true }).decode(stagedTabBytes);
      expect(stagedTab).toContain("!charset WindowsSimpChinese");
      expect(stagedTab).toContain('Charset "WindowsSimpChinese"');
      expect(stagedTab).toContain("合并 Char (40) ;");
      expect(stagedTab).not.toContain("鍚堝苟");
      expect(stagedTab).not.toMatch(/Neutral/i);
      const stagedDat = await readFile(path.join(stagedDirectory, "roads.dat"));
      expect(decodeMapInfoDatRows(stagedDat, [40, 40], "gbk")).toEqual([["合并输出", "道路名称"]]);
      expect(prepared.repair).toMatchObject({ applied: true });
      expect(prepared.repair?.count).toBe(2);
      expect(prepared.repair?.samples).toEqual(expect.arrayContaining([
        expect.objectContaining({ before: "鍚堝苟", after: "合并" }),
        expect.objectContaining({ before: "鍚堝苟杈撳嚭", after: "合并输出" }),
      ]));
      expect(prepared.warnings?.some((warning) => /repaired/i.test(warning))).toBe(true);
      expect(await readFile(path.join(stagedDirectory, "roads.map"))).toEqual(originalMap);
      expect(await readFile(path.join(stagedDirectory, "roads.id"))).toEqual(originalId);
      expect(await readFile(tab)).toEqual(originalTab);
      expect(await readFile(path.join(directory, "roads.dat"))).toEqual(originalDat);
    } finally {
      await prepared.cleanup();
    }
    await expect(readFile(path.join(stagedDirectory, "roads.dat"))).rejects.toThrow();
  });

  it("stages MapInfo TAB repairs as UTF-8 with version 1520 when the source charset cannot encode the repaired text", async () => {
    const directory = await makeDirectory();
    const tab = path.join(directory, "roads.tab");
    const fields = [{ name: "name", type: "Char" as const, width: 8 }];
    const originalTab = makeMapInfoTab(fields, { charset: "WindowsLatin1", version: 900 });
    const mojibake = "ºÏ²¢Êä³ö";
    const originalDat = makeMapInfoDat(fields, [{ values: [Buffer.from(mojibake, "latin1")] }]);
    const originalMap = Buffer.from([3, 3, 3]);
    const originalId = Buffer.from([4, 4]);
    await writeFile(tab, originalTab);
    await writeFile(path.join(directory, "roads.dat"), originalDat);
    await writeFile(path.join(directory, "roads.map"), originalMap);
    await writeFile(path.join(directory, "roads.id"), originalId);

    const prepared = await prepareGisInput(tab, "CP1252", process.env);
    const stagedDirectory = path.dirname(prepared.path);
    try {
      expect(prepared.path).not.toBe(tab);
      const stagedTab = (await readFile(prepared.path)).toString("latin1");
      expect(stagedTab).toContain("!charset UTF-8");
      expect(stagedTab).toContain("!version 1520");
      expect(stagedTab).toContain('Charset "UTF-8"');
      expect(stagedTab).toContain("name Char (12) ;");
      expect(stagedTab).not.toMatch(/Neutral|WindowsLatin1/);
      const stagedDat = await readFile(path.join(stagedDirectory, "roads.dat"));
      expect(stagedDat[32 + 16]).toBe(12);
      expect(stagedDat[32 + 17]).toBe(0);
      expect(stagedDat.readUInt16LE(8)).toBe(32 + 32 + 1);
      expect(stagedDat.readUInt16LE(10)).toBe(1 + 12);
      expect(decodeMapInfoDatRows(stagedDat, [12], "utf-8")).toEqual([["合并输出"]]);
      expect(stagedDat.length).toBe(32 + 32 + 1 + 1 + 12 + 1);
      expect(prepared.repair).toMatchObject({ applied: true, fields: ["name"], count: 1 });
      expect(prepared.repair?.samples).toEqual([{ field: "name", before: mojibake, after: "合并输出" }]);
      expect(prepared.warnings?.some((warning) => /repaired/i.test(warning))).toBe(true);
      expect(await readFile(path.join(stagedDirectory, "roads.map"))).toEqual(originalMap);
      expect(await readFile(path.join(stagedDirectory, "roads.id"))).toEqual(originalId);
      expect(await readFile(tab)).toEqual(originalTab);
      expect(await readFile(path.join(directory, "roads.dat"))).toEqual(originalDat);
    } finally {
      await prepared.cleanup();
    }
  });

  it("writes MapInfo DAT width as byte 16 and zeroes decimal scale while preserving reserved bytes 18-19", async () => {
    const directory = await makeDirectory();
    const tab = path.join(directory, "roads.tab");
    const fields = [{ name: "name", type: "Char" as const, width: 8 }];
    const originalTab = makeMapInfoTab(fields, { charset: "WindowsLatin1", version: 900 });
    const mojibake = "ºÏ²¢Êä³ö";
    // Patch the reserved descriptor bytes 18-19 with a sentinel so we can prove
    // the staging rewrite no longer overwrites them with a 4-byte width write.
    const originalDat = makeMapInfoDat(fields, [{ values: [Buffer.from(mojibake, "latin1")] }]);
    originalDat[32 + 18] = 0xab;
    originalDat[32 + 19] = 0xcd;
    await writeFile(tab, originalTab);
    await writeFile(path.join(directory, "roads.dat"), originalDat);

    const prepared = await prepareGisInput(tab, "CP1252", process.env);
    const stagedDirectory = path.dirname(prepared.path);
    try {
      expect(prepared.path).not.toBe(tab);
      const stagedDat = await readFile(path.join(stagedDirectory, "roads.dat"));
      expect(stagedDat[32 + 16]).toBe(12);
      expect(stagedDat[32 + 17]).toBe(0);
      expect(stagedDat[32 + 18]).toBe(0xab);
      expect(stagedDat[32 + 19]).toBe(0xcd);
      expect(await readFile(tab)).toEqual(originalTab);
      expect(await readFile(path.join(directory, "roads.dat"))).toEqual(originalDat);
    } finally {
      await prepared.cleanup();
    }
  });

  it("falls back to a blocking issue instead of truncating MapInfo TAB repairs that cannot fit losslessly", async () => {
    const directory = await makeDirectory();
    const tab = path.join(directory, "roads.tab");
    const fields = [{ name: "name", type: "Char" as const, width: 254 }];
    const originalTab = makeMapInfoTab(fields, { charset: "WindowsLatin1", version: 900 });
    const longMojibake = "ºÏ²¢Êä³ö".repeat(31);
    const originalDat = makeMapInfoDat(fields, [{ values: [Buffer.from(longMojibake, "latin1")] }]);
    await writeFile(tab, originalTab);
    await writeFile(path.join(directory, "roads.dat"), originalDat);

    let blocked: unknown;
    try {
      await prepareGisInput(tab, "CP1252", process.env);
    } catch (error) {
      blocked = error;
    }
    expect(blocked).toBeInstanceOf(GisEncodingBlockedError);
    expect((blocked as GisEncodingBlockedError).issue).toMatchObject({
      code: "garbled-text-blocked",
      status: "uncertain",
      fields: ["name"],
    });

    const reported = await prepareGisInput(tab, "CP1252", process.env, undefined, false, { reportOnly: true });
    try {
      expect(reported.path).toBe(tab);
      expect(reported.repair).toBeUndefined();
      expect(reported.encodingIssue).toMatchObject({ code: "garbled-text-blocked", status: "uncertain" });
      expect(reported.warnings?.some((warning) => /truncat|lossless|width/i.test(warning))).toBe(true);
      expect(await readFile(tab)).toEqual(originalTab);
      expect(await readFile(path.join(directory, "roads.dat"))).toEqual(originalDat);
    } finally {
      await reported.cleanup();
    }
  });

  it("keeps scanning MapInfo TAB rows after an undecodable value and blocks by default", async () => {
    const directory = await makeDirectory();
    const tab = path.join(directory, "roads.tab");
    const fields = [{ name: "name", type: "Char" as const, width: 40 }];
    const originalTab = makeMapInfoTab(fields, { charset: "WindowsSimpChinese", version: 900 });
    const repairable = Buffer.from("e59088e5b9b6e8be93e587ba", "hex");
    const undecodable = Buffer.from([0x81]);
    const irrecoverable = Buffer.from("efbfbdefbfbd", "hex");
    const originalDat = makeMapInfoDat(fields, [
      { values: [repairable] },
      { values: [undecodable] },
      { values: [irrecoverable] },
      { values: [repairable] },
    ]);
    const originalMap = Buffer.from([7, 7, 7]);
    await writeFile(tab, originalTab);
    await writeFile(path.join(directory, "roads.dat"), originalDat);
    await writeFile(path.join(directory, "roads.map"), originalMap);

    let blocked: unknown;
    try {
      await prepareGisInput(tab, "GBK", process.env);
    } catch (error) {
      blocked = error;
    }
    expect(blocked).toBeInstanceOf(GisEncodingBlockedError);
    const blockedIssue = (blocked as GisEncodingBlockedError).issue;
    expect(blockedIssue).toMatchObject({ code: "garbled-text-blocked", status: "irrecoverable", fields: ["name"] });
    expect(blockedIssue.samples.map((sample) => sample.before)).toEqual(
      expect.arrayContaining(["\uFFFD", "锟斤拷"]),
    );
    expect(await readFile(tab)).toEqual(originalTab);
    expect(await readFile(path.join(directory, "roads.dat"))).toEqual(originalDat);

    const reported = await prepareGisInput(tab, "GBK", process.env, undefined, false, { reportOnly: true });
    try {
      expect(reported.path).not.toBe(tab);
      expect(reported.encodingIssue).toMatchObject({ code: "garbled-text-blocked", status: "irrecoverable" });
      expect(reported.repair).toMatchObject({ applied: true, fields: ["name"], count: 2 });
      expect(reported.warnings?.some((warning) => /repaired/i.test(warning))).toBe(true);
      expect(reported.warnings?.some((warning) => /irreversible/i.test(warning))).toBe(true);
      expect(await readFile(tab)).toEqual(originalTab);
      expect(await readFile(path.join(directory, "roads.dat"))).toEqual(originalDat);
    } finally {
      await reported.cleanup();
    }

    const accepted = await prepareGisInput(tab, "GBK", process.env, undefined, false, { acceptGarbledText: true });
    try {
      expect(accepted.path).not.toBe(tab);
      expect(accepted.encodingIssue).toMatchObject({ code: "garbled-text-blocked", status: "irrecoverable" });
      expect(accepted.repair).toMatchObject({ applied: true, fields: ["name"], count: 2 });
      expect(accepted.warnings?.some((warning) => /irreversible/i.test(warning))).toBe(true);
    } finally {
      await accepted.cleanup();
    }
  });

  it("warns when an existing MapInfo TAB .dat cannot be scanned and reports invalid bytes", async () => {
    const directory = await makeDirectory();
    const unparseableDirectory = path.join(directory, "unparseable");
    await mkdir(unparseableDirectory);
    const fields = [{ name: "name", type: "Char" as const, width: 40 }];
    const unparseableTab = path.join(unparseableDirectory, "roads.tab");
    const unparseableOriginalTab = makeMapInfoTab(fields, { charset: "WindowsSimpChinese", version: 900 });
    const unparseableDat = Buffer.from([1, 2, 3]);
    await writeFile(unparseableTab, unparseableOriginalTab);
    await writeFile(path.join(unparseableDirectory, "roads.dat"), unparseableDat);

    const warned = await prepareGisInput(unparseableTab, "GBK", process.env);
    try {
      expect(warned.path).not.toBe(unparseableTab);
      expect(warned.encodingIssue).toBeUndefined();
      expect(warned.warnings?.some((warning) => /\.dat/i.test(warning) && /(not scanned|not fully validated|could not be parsed)/i.test(warning)))
        .toBe(true);
      expect((await readFile(warned.path)).toString("latin1")).toContain("!charset WindowsSimpChinese");
      expect(await readFile(unparseableTab)).toEqual(unparseableOriginalTab);
      expect(await readFile(path.join(unparseableDirectory, "roads.dat"))).toEqual(unparseableDat);
    } finally {
      await warned.cleanup();
    }

    const incompatibleDirectory = path.join(directory, "incompatible");
    await mkdir(incompatibleDirectory);
    const incompatibleTab = path.join(incompatibleDirectory, "roads.tab");
    const incompatibleOriginalTab = makeMapInfoTab(fields, { charset: "WindowsSimpChinese", version: 900 });
    const incompatibleDat = makeMapInfoDat([{ name: "name", type: "Char", width: 10 }], [
      { values: [Buffer.from([0x81])] },
    ]);
    await writeFile(incompatibleTab, incompatibleOriginalTab);
    await writeFile(path.join(incompatibleDirectory, "roads.dat"), incompatibleDat);

    let blocked: unknown;
    try {
      await prepareGisInput(incompatibleTab, "GBK", process.env);
    } catch (error) {
      blocked = error;
    }
    expect(blocked).toBeInstanceOf(GisEncodingBlockedError);
    expect((blocked as GisEncodingBlockedError).issue).toMatchObject({
      code: "garbled-text-blocked",
      status: "irrecoverable",
    });

    const reported = await prepareGisInput(incompatibleTab, "GBK", process.env, undefined, false, { reportOnly: true });
    try {
      expect(reported.path).not.toBe(incompatibleTab);
      expect(reported.encodingIssue).toMatchObject({ code: "garbled-text-blocked", status: "irrecoverable" });
      expect(reported.warnings?.some((warning) => /\.dat/i.test(warning) && /(schema|not scanned|not fully validated)/i.test(warning)))
        .toBe(true);
      expect(await readFile(incompatibleTab)).toEqual(incompatibleOriginalTab);
      expect(await readFile(path.join(incompatibleDirectory, "roads.dat"))).toEqual(incompatibleDat);
    } finally {
      await reported.cleanup();
    }
  });

  it("preserves DBF issues and continues scanning when a later row is undecodable", async () => {
    const directory = await makeDirectory();
    const shape = path.join(directory, "roads.shp");
    const dbf = path.join(directory, "roads.dbf");
    await writeFile(shape, Buffer.from([1]));
    await writeFile(path.join(directory, "roads.cpg"), "UTF-8");
    const repairable = Buffer.from("鍚堝苟杈撳嚭", "utf8").toString("hex");
    const irrecoverable = Buffer.from("锟斤拷", "utf8").toString("hex");
    const undecodable = "41e52242";
    const originalDbf = makeDbf(
      [irrecoverable, repairable, undecodable, repairable],
      { fields: [{ name: "NAME", type: "C", length: 40 }] },
    );
    await writeFile(dbf, originalDbf);

    let blocked: unknown;
    try {
      await prepareGisInput(shape, "UTF-8", process.env);
    } catch (error) {
      blocked = error;
    }
    expect(blocked).toBeInstanceOf(GisEncodingBlockedError);
    const issue = (blocked as GisEncodingBlockedError).issue;
    expect(issue).toMatchObject({ code: "garbled-text-blocked", status: "irrecoverable", fields: ["NAME"] });
    expect(issue.samples.map((sample) => sample.before)).toEqual(
      expect.arrayContaining(["锟斤拷", expect.stringContaining("\uFFFD")]),
    );
    expect(await readFile(dbf)).toEqual(originalDbf);

    const reported = await prepareGisInput(shape, "UTF-8", process.env, undefined, false, { reportOnly: true });
    try {
      expect(reported.path).not.toBe(shape);
      expect(reported.encodingIssue).toMatchObject({ code: "garbled-text-blocked", status: "irrecoverable", fields: ["NAME"] });
      expect(reported.repair).toMatchObject({ applied: true, fields: ["NAME"], count: 2 });
      expect(reported.warnings?.some((warning) => /repaired/i.test(warning))).toBe(true);
      expect(reported.warnings?.some((warning) => /irreversible/i.test(warning))).toBe(true);
      const stagedDbf = await readFile(path.join(path.dirname(reported.path), "roads.dbf"));
      const headerLength = stagedDbf.readUInt16LE(8);
      const recordLength = stagedDbf.readUInt16LE(10);
      expect(stagedDbf.subarray(headerLength + recordLength + 1, headerLength + recordLength + 13).toString("utf8"))
        .toBe("合并输出");
      expect(stagedDbf.subarray(headerLength + 3 * recordLength + 1, headerLength + 3 * recordLength + 13).toString("utf8"))
        .toBe("合并输出");
      expect(await readFile(dbf)).toEqual(originalDbf);
    } finally {
      await reported.cleanup();
    }

    const accepted = await prepareGisInput(shape, "UTF-8", process.env, undefined, false, { acceptGarbledText: true });
    try {
      expect(accepted.path).not.toBe(shape);
      expect(accepted.encodingIssue).toMatchObject({ code: "garbled-text-blocked", status: "irrecoverable" });
      expect(accepted.repair).toMatchObject({ applied: true, fields: ["NAME"], count: 2 });
      expect(accepted.warnings?.some((warning) => /irreversible/i.test(warning))).toBe(true);
    } finally {
      await accepted.cleanup();
    }
  });

  it("transcodes non-ASCII DBF field-name descriptors when a repair switches the staged charset to UTF-8", async () => {
    const directory = await makeDirectory();
    const shape = path.join(directory, "roads.shp");
    const dbf = path.join(directory, "roads.dbf");
    await writeFile(shape, Buffer.from([1, 2]));
    await writeFile(path.join(directory, "roads.cpg"), "Windows-1252");
    const fieldName = Buffer.from([0xdc, 0x4e, 0x41, 0x4d, 0x45]);
    const mojibake = "ºÏ²¢Êä³ö";
    const originalDbf = makeDbf([
      Buffer.concat([Buffer.from(mojibake, "latin1"), Buffer.from("  ", "ascii")]).toString("hex"),
    ], { fields: [{ name: fieldName, type: "C", length: 10 }] });
    await writeFile(dbf, originalDbf);

    const prepared = await prepareGisInput(shape, "CP1252", process.env);
    try {
      expect(prepared.path).not.toBe(shape);
      expect(prepared.openOptions).toEqual(["ENCODING=UTF-8"]);
      const stagedDirectory = path.dirname(prepared.path);
      expect(await readFile(path.join(stagedDirectory, "roads.cpg"), "utf8")).toBe("UTF-8");
      const stagedDbf = await readFile(path.join(stagedDirectory, "roads.dbf"));
      expect(stagedDbf[29]).toBe(0);
      expect(stagedDbf.subarray(32, 43).toString("utf8").replace(/\0+$/, "")).toBe("ÜNAME");
      const headerLength = stagedDbf.readUInt16LE(8);
      const recordLength = stagedDbf.readUInt16LE(10);
      expect(stagedDbf[32 + 16]).toBe(12);
      expect(recordLength).toBe(13);
      expect(stagedDbf.subarray(headerLength + 1, headerLength + 1 + 12).toString("utf8")).toBe("合并输出");
      expect(prepared.repair).toMatchObject({ applied: true, fields: ["ÜNAME"], count: 1 });
      expect(await readFile(dbf)).toEqual(originalDbf);
      expect(await readFile(path.join(directory, "roads.cpg"), "utf8")).toBe("Windows-1252");
    } finally {
      await prepared.cleanup();
    }
  });
});
