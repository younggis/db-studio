import assert from "node:assert/strict";
import { copyFile, mkdtemp, rm, writeFile, readFile } from "node:fs/promises";
import os from "node:os";
import path from "node:path";
import { GdalService, GisEncodingBlockedError } from "../../packages/gis/dist/index.js";

const directory = await mkdtemp(path.join(os.tmpdir(), "dbstudio-gis-encoding-smoke-"));

try {
  const gdal = new GdalService(process.env);
  const runtime = gdal.runtimeStatus();
  assert.equal(runtime.available, true, "Set DBSTUDIO_GDAL_BIN or add GDAL/OGR to PATH before this smoke test.");

  const legacyCsv = path.join(directory, "legacy-csv.csv");
  const legacyCsvBytes = Buffer.concat([
    Buffer.from('WKT,name,note\r\n"POINT (121.5 31.2)",', "ascii"),
    Buffer.from("B1B1BEA9CAD0C2B7", "hex"),
    Buffer.from(",", "ascii"),
    Buffer.from("C3FBB3C6", "hex"),
    Buffer.from("\r\n", "ascii"),
  ]);
  await writeFile(legacyCsv, legacyCsvBytes);
  const csvInfo = await gdal.inspect(legacyCsv);
  assert.equal(csvInfo.driver, "CSV");
  assert.equal(csvInfo.encoding.source, "heuristic", "A short CSV with clear GBK Chinese content should be auto-detected.");
  assert.equal(csvInfo.encoding.detectedEncoding, "GB18030");
  assert.ok(csvInfo.warnings?.some((warning) => warning.includes("verify the attribute preview")));
  const autoDecodedCsvPreview = await gdal.previewAttributes(legacyCsv);
  assert.equal(autoDecodedCsvPreview.requiresUserChoice, false);
  assert.equal(autoDecodedCsvPreview.rows[0]?.name, "北京市路");
  assert.equal(autoDecodedCsvPreview.rows[0]?.note, "名称");
  const decodedCsvPreview = await gdal.previewAttributes(legacyCsv, { sourceEncoding: "GBK" });
  assert.equal(decodedCsvPreview.requiresUserChoice, false);
  assert.equal(decodedCsvPreview.rows[0]?.name, "北京市路");
  assert.equal(decodedCsvPreview.rows[0]?.note, "名称");
  assert.deepEqual(await readFile(legacyCsv), legacyCsvBytes, "CSV preview must leave the source bytes untouched.");
  const convertedCsv = path.join(directory, "legacy-csv.geojson");
  await gdal.convert(legacyCsv, convertedCsv, { sourceEncoding: "GBK" });
  const convertedCsvFeature = JSON.parse(await readFile(convertedCsv, "utf8")).features[0];
  assert.equal(convertedCsvFeature.properties.name, "北京市路");
  assert.equal(convertedCsvFeature.properties.note, "名称");
  assert.deepEqual(await readFile(legacyCsv), legacyCsvBytes, "CSV conversion must leave the source bytes untouched.");

  const source = path.join(directory, "source.geojson");
  await writeFile(source, JSON.stringify({
    type: "FeatureCollection",
    features: [{
      type: "Feature",
      geometry: { type: "Point", coordinates: [121.5, 31.2] },
      properties: { name: "道路名称", note: "中文编码验证" },
    }],
  }), "utf8");

  const results = [];
  const heuristicCsv = path.join(directory, "legacy-high-confidence.csv");
  const heuristicCsvBytes = Buffer.concat([
    Buffer.from("WKT,name\r\n", "ascii"),
    ...Array.from({ length: 120 }, () => Buffer.concat([
      Buffer.from('"POINT (121.5 31.2)",', "ascii"),
      Buffer.from("D6D0CEC4B5C0C2B7", "hex"),
      Buffer.from("\r\n", "ascii"),
    ])),
  ]);
  await writeFile(heuristicCsv, heuristicCsvBytes);
  const heuristicInfo = await gdal.inspect(heuristicCsv);
  assert.equal(heuristicInfo.encoding.source, "heuristic");
  assert.equal(heuristicInfo.encoding.detectedEncoding, "GB18030");
  assert.ok(heuristicInfo.warnings?.some((warning) => warning.includes("verify the attribute preview")));
  const heuristicPreview = await gdal.previewAttributes(heuristicCsv);
  assert.equal(heuristicPreview.requiresUserChoice, false);
  assert.equal(heuristicPreview.rows[0]?.name, "中文道路");
  const heuristicOutput = path.join(directory, "legacy-high-confidence.geojson");
  await gdal.convert(heuristicCsv, heuristicOutput);
  const heuristicFeature = JSON.parse(await readFile(heuristicOutput, "utf8")).features[0];
  assert.equal(heuristicFeature.properties.name, "中文道路");
  assert.deepEqual(await readFile(heuristicCsv), heuristicCsvBytes);
  results.push({ encoding: heuristicInfo.encoding, rows: heuristicPreview.rows.length, heuristicCsvConverted: true });

  for (const format of ["shp", "geojson", "kml", "tab", "gpkg"]) {
    const output = path.join(directory, `roads.${format}`);
    const targetEncoding = format === "shp" || format === "tab" ? "GBK" : undefined;
    await gdal.convert(source, output, { targetEncoding });
    const preview = await gdal.previewAttributes(output);
    assert.equal(preview.requiresUserChoice, false, `${format} encoding should be known for the fixture.`);
    assert.equal(preview.rows[0]?.name ?? preview.rows[0]?.Name, "道路名称", `${format} must preserve the Chinese name attribute.`);
    assert.equal(preview.rows[0]?.note, "中文编码验证", `${format} must preserve Chinese text values.`);
    results.push({ format, encoding: preview.encoding, rows: preview.rows.length });

    if (format === "shp") {
      const overridePreview = await gdal.previewAttributes(output, { sourceEncoding: "GBK" });
      assert.equal(overridePreview.rows[0]?.name, "道路名称", "Shapefile source encoding override must decode DBF values.");
    }
    if (format === "tab") {
      const tabBefore = await readFile(output);
      const mid = output.replace(/\.tab$/i, ".dat");
      const midBefore = await readFile(mid);
      const overridePreview = await gdal.previewAttributes(output, { sourceEncoding: "GBK" });
      assert.equal(overridePreview.rows[0]?.name, "道路名称", "MapInfo source encoding override must decode attributes.");
      assert.deepEqual(await readFile(output), tabBefore, "MapInfo preview must leave the original TAB file untouched.");
      assert.deepEqual(await readFile(mid), midBefore, "MapInfo preview must leave the original DAT file untouched.");
      const tabText = (await readFile(output)).toString("latin1");
      assert.match(tabText, /!charset\s+WindowsSimpChinese/i, "GBK MapInfo TAB must declare WindowsSimpChinese.");
      assert.match(tabText, /Charset\s+"WindowsSimpChinese"/i, "GBK MapInfo TAB Table header must declare WindowsSimpChinese.");
    }
  }

  const utf8Tab = path.join(directory, "roads-utf8.tab");
  await gdal.convert(source, utf8Tab, { targetEncoding: "UTF-8" });
  const utf8TabText = (await readFile(utf8Tab)).toString("latin1");
  assert.match(utf8TabText, /!charset\s+UTF-8/i, "UTF-8 MapInfo TAB must declare UTF-8.");
  assert.match(utf8TabText, /Charset\s+"UTF-8"/i, "UTF-8 MapInfo TAB Table header must declare UTF-8.");
  const utf8TabPreview = await gdal.previewAttributes(utf8Tab);
  assert.equal(utf8TabPreview.rows[0]?.name, "道路名称", "UTF-8 MapInfo TAB must preserve Chinese text.");

  const neutralTab = path.join(directory, "roads-neutral.tab");
  for (const extension of [".tab", ".dat", ".map", ".id"]) {
    await copyFile(path.join(directory, `roads${extension}`), path.join(directory, `roads-neutral${extension}`));
  }
  const neutralHeader = (await readFile(neutralTab)).toString("latin1").replace(/WindowsSimpChinese/g, "Neutral");
  await writeFile(neutralTab, Buffer.from(neutralHeader, "latin1"));
  const neutralTabBytes = await readFile(neutralTab);
  const neutralDatBytes = await readFile(path.join(directory, "roads-neutral.dat"));
  const neutralInfo = await gdal.inspect(neutralTab);
  assert.equal(neutralInfo.encoding.source, "heuristic");
  assert.ok(["CP936", "GB18030"].includes(neutralInfo.encoding.detectedEncoding), "Neutral GBK TAB should auto-detect GBK.");
  assert.ok(neutralInfo.warnings?.some((warning) => /Neutral/i.test(warning) && /preview/i.test(warning)));
  const neutralPreview = await gdal.previewAttributes(neutralTab);
  assert.equal(neutralPreview.requiresUserChoice, false);
  assert.equal(neutralPreview.encodingIssue, undefined);
  assert.equal(neutralPreview.rows[0]?.name ?? neutralPreview.rows[0]?.Name, "道路名称", "Neutral GBK TAB must auto-detect and preserve Chinese text.");
  assert.equal(neutralPreview.rows[0]?.note, "中文编码验证");
  assert.deepEqual(await readFile(neutralTab), neutralTabBytes, "Neutral TAB preview must leave the TAB file unchanged.");
  assert.deepEqual(await readFile(path.join(directory, "roads-neutral.dat")), neutralDatBytes, "Neutral TAB preview must leave the DAT file unchanged.");
  results.push({ tabEncoding: { neutralDetected: neutralInfo.encoding.detectedEncoding, warnings: neutralPreview.warnings.length } });

  const shapefile = path.join(directory, "roads.shp");
  const projected = path.join(directory, "roads-3857.shp");
  const shapefileInfo = await gdal.inspect(shapefile);
  assert.notEqual(shapefileInfo.encoding.source, "unknown", `The generated Shapefile should retain a usable encoding: ${JSON.stringify(shapefileInfo.encoding)}`);
  await gdal.convert(shapefile, projected, { targetCrs: "EPSG:3857" });
  const projectedInfo = await gdal.inspect(projected);
  assert.notEqual(projectedInfo.encoding.source, "unknown", `The reprojected Shapefile should retain a usable encoding: ${JSON.stringify(projectedInfo.encoding)}`);
  const projectedLayer = projectedInfo.layers[0];
  assert.match(projectedLayer?.crs ?? "", /3857/);
  const standardGeoJson = path.join(directory, "roads-rfc7946.geojson");
  await gdal.convert(projected, standardGeoJson);
  const geoJson = JSON.parse(await readFile(standardGeoJson, "utf8"));
  assert.equal("crs" in geoJson, false, "RFC 7946 output must not write the legacy crs member.");
  const coordinates = geoJson.features[0].geometry.coordinates;
  assert.ok(Math.abs(coordinates[0] - 121.5) < 0.00001, "RFC 7946 output must transform projected X to longitude.");
  assert.ok(Math.abs(coordinates[1] - 31.2) < 0.00001, "RFC 7946 output must transform projected Y to latitude.");

  const utmSource = path.join(directory, "utm-central-meridian.geojson");
  const utmProjected = path.join(directory, "utm-zone-51n.gpkg");
  const utmWebMercator = path.join(directory, "utm-zone-51n-to-3857.gpkg");
  const utmGeoJsonPath = path.join(directory, "utm-zone-51n-rfc7946.geojson");
  await writeFile(utmSource, JSON.stringify({
    type: "FeatureCollection",
    features: [{
      type: "Feature",
      geometry: { type: "Point", coordinates: [123, 0] },
      properties: { name: "UTM central meridian" },
    }],
  }), "utf8");
  await gdal.convert(utmSource, utmProjected, { targetCrs: "EPSG:32651" });
  const utmProjectedLayer = (await gdal.inspect(utmProjected)).layers[0];
  assert.match(utmProjectedLayer?.crs ?? "", /32651/, "UTM output must retain EPSG:32651 metadata.");
  await gdal.convert(utmProjected, utmWebMercator, { targetCrs: "EPSG:3857" });
  const utmWebMercatorLayer = (await gdal.inspect(utmWebMercator)).layers[0];
  assert.match(utmWebMercatorLayer?.crs ?? "", /3857/, "Projected-to-projected output must retain EPSG:3857 metadata.");
  assert.ok(Math.abs((utmWebMercatorLayer?.extent?.minX ?? 0) - 13692297.367572648) < 0.05, "UTM-to-Web-Mercator must preserve the known longitude 123 easting.");
  assert.ok(Math.abs(utmWebMercatorLayer?.extent?.minY ?? Number.POSITIVE_INFINITY) < 0.05, "UTM-to-Web-Mercator must preserve the equator northing.");
  await gdal.convert(utmProjected, utmGeoJsonPath);
  const utmGeoJson = JSON.parse(await readFile(utmGeoJsonPath, "utf8"));
  const utmRoundTripCoordinates = utmGeoJson.features[0]?.geometry?.coordinates;
  assert.ok(Math.abs(utmRoundTripCoordinates?.[0] - 123) < 0.00000001, "UTM zone 51N central meridian must return to longitude 123.");
  assert.ok(Math.abs(utmRoundTripCoordinates?.[1] ?? Number.POSITIVE_INFINITY) < 0.00000001, "UTM equator must return to latitude 0.");

  const cgcsSource = path.join(directory, "cgcs2000-source.geojson");
  const cgcsGpkg = path.join(directory, "cgcs2000.gpkg");
  const cgcsRoundTrip = path.join(directory, "cgcs2000-roundtrip.geojson");
  const cgcsCoordinates = [116.397, 39.908];
  await writeFile(cgcsSource, JSON.stringify({
    type: "FeatureCollection",
    features: [{ type: "Feature", geometry: { type: "Point", coordinates: cgcsCoordinates }, properties: { name: "EPSG:4490 control point" } }],
  }), "utf8");
  await gdal.convert(cgcsSource, cgcsGpkg, { targetCrs: "EPSG:4490" });
  const cgcsLayer = (await gdal.inspect(cgcsGpkg)).layers[0];
  assert.match(cgcsLayer?.crs ?? "", /4490/, "GeoPackage must retain the EPSG:4490 target CRS.");
  await gdal.convert(cgcsGpkg, cgcsRoundTrip);
  const cgcsRoundTripCoordinates = JSON.parse(await readFile(cgcsRoundTrip, "utf8")).features[0]?.geometry?.coordinates;
  assert.ok(Math.abs(cgcsRoundTripCoordinates?.[0] - cgcsCoordinates[0]) < 0.00001, "EPSG:4490 round trip must preserve longitude within 1e-5 degrees.");
  assert.ok(Math.abs(cgcsRoundTripCoordinates?.[1] - cgcsCoordinates[1]) < 0.00001, "EPSG:4490 round trip must preserve latitude within 1e-5 degrees.");

  const customWkt = 'PROJCS["WGS 84 / UTM zone 51N",GEOGCS["WGS 84",DATUM["WGS_1984",SPHEROID["WGS 84",6378137,298.257223563]],PRIMEM["Greenwich",0],UNIT["degree",0.0174532925199433]],PROJECTION["Transverse_Mercator"],PARAMETER["latitude_of_origin",0],PARAMETER["central_meridian",123],PARAMETER["scale_factor",0.9996],PARAMETER["false_easting",500000],PARAMETER["false_northing",0],UNIT["metre",1],AXIS["Easting",EAST],AXIS["Northing",NORTH]]';
  const customWktSource = path.join(directory, "custom-wkt-source.geojson");
  const customWktOutput = path.join(directory, "custom-wkt-output.geojson");
  await writeFile(customWktSource, JSON.stringify({
    type: "FeatureCollection",
    features: [{ type: "Feature", geometry: { type: "Point", coordinates: [500000, 0] }, properties: { name: "custom WKT axis-order control" } }],
  }), "utf8");
  await gdal.convert(customWktSource, customWktOutput, { sourceCrs: customWkt, targetCrs: "EPSG:4326" });
  const customWktCoordinates = JSON.parse(await readFile(customWktOutput, "utf8")).features[0]?.geometry?.coordinates;
  assert.ok(Math.abs(customWktCoordinates?.[0] - 123) < 0.00000001, "Custom WKT easting/northing must transform to longitude 123 without axis reversal.");
  assert.ok(Math.abs(customWktCoordinates?.[1] ?? Number.POSITIVE_INFINITY) < 0.00000001, "Custom WKT equator must transform to latitude 0.");

  const preciseCoordinates = [121.12345678901234, 31.12345678901234, 12.345678901234567];
  const preciseInput = path.join(directory, "precise-input.geojson");
  const preciseOutput = path.join(directory, "precise-output.geojson");
  await writeFile(preciseInput, JSON.stringify({
    type: "FeatureCollection",
    features: [{
      type: "Feature",
      geometry: { type: "Point", coordinates: preciseCoordinates },
      properties: { name: "binary64 roundtrip" },
    }],
  }), "utf8");
  const preciseResult = await gdal.convert(preciseInput, preciseOutput);
  const preciseGeoJson = JSON.parse(await readFile(preciseOutput, "utf8"));
  assert.deepEqual(
    preciseGeoJson.features[0]?.geometry?.coordinates,
    preciseCoordinates,
    "RFC 7946 conversion must round-trip finite binary64 XYZ coordinates without default seven-place rounding.",
  );
  assert.ok(
    preciseResult.operationReport?.warnings.some((warning) => warning.includes("17 decimal places")),
    "The GeoJSON report should disclose its coordinate precision policy.",
  );
  await assert.rejects(
    gdal.convert(source, path.join(directory, "wrong-crs.geojson"), { targetCrs: "EPSG:3857" }),
    /RFC 7946 GeoJSON output uses WGS 84/,
  );

  const reversibleCsv = path.join(directory, "mojibake-reversible.csv");
  const reversibleCsvBytes = Buffer.from("\uFEFFname,note\r\n鍚堝苟杈撳嚭,正常中文\r\n", "utf8");
  await writeFile(reversibleCsv, reversibleCsvBytes);
  const reversiblePreview = await gdal.previewAttributes(reversibleCsv);
  assert.equal(reversiblePreview.requiresUserChoice, false);
  assert.equal(reversiblePreview.encodingIssue, undefined);
  assert.equal(reversiblePreview.rows[0]?.name, "合并输出");
  assert.equal(reversiblePreview.rows[0]?.note, "正常中文");
  assert.ok(reversiblePreview.warnings.some((warning) => /repaired/i.test(warning)));
  assert.equal(reversiblePreview.encoding.repair?.applied, true);
  assert.deepEqual(await readFile(reversibleCsv), reversibleCsvBytes, "Repaired CSV preview must leave source bytes untouched.");
  const reversibleConvertedPath = path.join(directory, "mojibake-reversible.geojson");
  const reversibleConverted = await gdal.convert(reversibleCsv, reversibleConvertedPath);
  assert.ok(reversibleConverted.operationReport?.warnings?.some((warning) => /repaired/i.test(warning)));
  const reversibleFeature = JSON.parse(await readFile(reversibleConvertedPath, "utf8")).features[0];
  assert.equal(reversibleFeature.properties.name, "合并输出");
  assert.equal(reversibleFeature.properties.note, "正常中文");
  assert.deepEqual(await readFile(reversibleCsv), reversibleCsvBytes, "Repaired CSV conversion must leave source bytes untouched.");
  const reversibleDatabase = path.join(directory, "mojibake-reversible.gpkg");
  const reversibleImport = await gdal.importToSqlite(reversibleCsv, reversibleDatabase, "reversible", "geopackage");
  assert.ok(reversibleImport.warnings?.some((warning) => /repaired/i.test(warning)));
  const reversibleDatabasePreview = await gdal.previewAttributes(reversibleDatabase, { sourceLayer: "reversible" });
  assert.equal(reversibleDatabasePreview.rows[0]?.name, "合并输出");
  assert.deepEqual(await readFile(reversibleCsv), reversibleCsvBytes, "Repaired CSV import must leave source bytes untouched.");
  results.push({ encodingRepair: { repaired: true, warnings: reversiblePreview.warnings.length } });

  const irrecoverableCsv = path.join(directory, "mojibake-irrecoverable.csv");
  const irrecoverableCsvBytes = Buffer.from('name,note\r\n"锟斤拷","ï¿½"\r\n', "utf8");
  await writeFile(irrecoverableCsv, irrecoverableCsvBytes);
  const irrecoverableInfo = await gdal.inspect(irrecoverableCsv, { sourceEncoding: "UTF-8" });
  assert.equal(irrecoverableInfo.encoding.issue?.status, "irrecoverable");
  assert.ok(irrecoverableInfo.warnings?.some((warning) => /garbled|irreversible/i.test(warning)));
  const irrecoverablePreview = await gdal.previewAttributes(irrecoverableCsv, { sourceEncoding: "UTF-8" });
  assert.equal(irrecoverablePreview.requiresUserChoice, true);
  assert.equal(irrecoverablePreview.encodingIssue?.code, "garbled-text-blocked");
  assert.equal(irrecoverablePreview.encodingIssue?.status, "irrecoverable");
  assert.ok(irrecoverablePreview.encodingIssue?.fields.includes("name"));
  assert.deepEqual(await readFile(irrecoverableCsv), irrecoverableCsvBytes);
  const blockedConvertPath = path.join(directory, "irrecoverable.geojson");
  await assert.rejects(
    gdal.convert(irrecoverableCsv, blockedConvertPath, { sourceEncoding: "UTF-8" }),
    (error) => error instanceof GisEncodingBlockedError && error.code === "garbled-text-blocked",
  );
  const acceptedConvertPath = path.join(directory, "irrecoverable-accepted.geojson");
  const acceptedConvertResult = await gdal.convert(irrecoverableCsv, acceptedConvertPath, {
    sourceEncoding: "UTF-8",
    acceptGarbledText: true,
  });
  assert.ok(acceptedConvertResult.operationReport?.warnings?.some((warning) => /garbled|irreversible/i.test(warning)));
  const acceptedFeature = JSON.parse(await readFile(acceptedConvertPath, "utf8")).features[0];
  assert.equal(acceptedFeature.properties.name, "锟斤拷");
  assert.deepEqual(await readFile(irrecoverableCsv), irrecoverableCsvBytes);
  const blockedDatabase = path.join(directory, "irrecoverable-blocked.gpkg");
  await assert.rejects(
    gdal.importToSqlite(irrecoverableCsv, blockedDatabase, "irrecoverable", "geopackage", { sourceEncoding: "UTF-8" }),
    GisEncodingBlockedError,
  );
  const acceptedDatabase = path.join(directory, "irrecoverable-accepted.gpkg");
  const acceptedImport = await gdal.importToSqlite(irrecoverableCsv, acceptedDatabase, "irrecoverable", "geopackage", {
    sourceEncoding: "UTF-8",
    acceptGarbledText: true,
  });
  assert.ok(acceptedImport.warnings?.some((warning) => /garbled|irreversible/i.test(warning)));
  assert.deepEqual(await readFile(irrecoverableCsv), irrecoverableCsvBytes);
  results.push({ encodingRepair: { irreversibleBlocked: true, acceptedWithWarning: true } });

  const rawContainerSource = path.join(directory, "raw-container-reversible.geojson");
  await writeFile(rawContainerSource, JSON.stringify({
    type: "FeatureCollection",
    features: [{
      type: "Feature",
      geometry: { type: "Point", coordinates: [121.5, 31.2] },
      properties: { name: "鍚堝苟杈撳嚭", note: "正常中文" },
    }],
  }), "utf8");
  const rawContainerSourceBytes = await readFile(rawContainerSource);
  const rawMojibakePreview = await gdal.previewAttributes(rawContainerSource);
  assert.equal(rawMojibakePreview.requiresUserChoice, false);
  assert.equal(rawMojibakePreview.encodingIssue, undefined);
  assert.equal(rawMojibakePreview.encoding.repair?.applied, true);
  assert.equal(rawMojibakePreview.rows[0]?.name, "合并输出");
  assert.equal(rawMojibakePreview.rows[0]?.note, "正常中文");
  assert.ok(rawMojibakePreview.warnings.some((warning) => /repaired/i.test(warning)));
  const rawMojibakeOutput = path.join(directory, "raw-mojibake-out.geojson");
  const rawMojibakeConverted = await gdal.convert(rawContainerSource, rawMojibakeOutput);
  assert.ok(rawMojibakeConverted.operationReport?.warnings?.some((warning) => /repaired/i.test(warning)));
  const rawMojibakeFeature = JSON.parse(await readFile(rawMojibakeOutput, "utf8")).features[0];
  assert.equal(rawMojibakeFeature.properties.name, "合并输出", "UTF-8 GeoJSON mojibake should be repaired in the output.");
  assert.deepEqual(await readFile(rawContainerSource), rawContainerSourceBytes, "GeoJSON repair must leave source bytes untouched.");
  results.push({ encodingRepair: { geojsonMojibakeRepaired: true } });
  const reversibleContainer = path.join(directory, "container-reversible.gpkg");
  await gdal.executeOgr2Ogr(["-f", "GPKG", reversibleContainer, rawContainerSource, "-nln", "roads"]);
  const reversibleContainerBytes = await readFile(reversibleContainer);
  const containerPreview = await gdal.previewAttributes(reversibleContainer);
  assert.equal(containerPreview.requiresUserChoice, false);
  assert.equal(containerPreview.encodingIssue, undefined);
  assert.equal(containerPreview.rows[0]?.name, "鍚堝苟杈撳嚭");
  assert.equal(containerPreview.encoding.repair?.applied, false);
  assert.ok(containerPreview.warnings.some((warning) => /non-rewritable/i.test(warning)));
  const containerConvertedPath = path.join(directory, "container-reversible-out.geojson");
  const containerConverted = await gdal.convert(reversibleContainer, containerConvertedPath);
  assert.ok(containerConverted.operationReport?.warnings?.some((warning) => /non-rewritable/i.test(warning)));
  const containerFeature = JSON.parse(await readFile(containerConvertedPath, "utf8")).features[0];
  assert.equal(containerFeature.properties.name, "鍚堝苟杈撳嚭", "Non-rewritable container values must not be rewritten in flight.");
  assert.deepEqual(await readFile(reversibleContainer), reversibleContainerBytes);
  const chinaReversiblePath = path.join(directory, "container-reversible-china.geojson");
  const chinaReversible = await gdal.convert(reversibleContainer, chinaReversiblePath, { targetCrs: "GCJ02" });
  assert.ok(chinaReversible.operationReport?.warnings?.some((warning) => /non-rewritable/i.test(warning)));
  assert.ok(!chinaReversible.operationReport?.warnings?.some((warning) => /Mojibake text was repaired/i.test(warning)));
  const chinaReversibleFeature = JSON.parse(await readFile(chinaReversiblePath, "utf8")).features[0];
  assert.equal(chinaReversibleFeature.properties.name, "鍚堝苟杈撳嚭", "China CRS staging must not auto-repair container values.");
  assert.deepEqual(await readFile(reversibleContainer), reversibleContainerBytes);
  results.push({ encodingRepair: { containerReversibleWarningOnly: true } });

  const rawContainerDamagedSource = path.join(directory, "raw-container-damaged.geojson");
  await writeFile(rawContainerDamagedSource, JSON.stringify({
    type: "FeatureCollection",
    features: [{
      type: "Feature",
      geometry: { type: "Point", coordinates: [121.5, 31.2] },
      properties: { name: "锟斤拷", note: "ï¿½" },
    }],
  }), "utf8");
  const damagedContainer = path.join(directory, "container-damaged.gpkg");
  await gdal.executeOgr2Ogr(["-f", "GPKG", damagedContainer, rawContainerDamagedSource, "-nln", "damaged"]);
  const damagedContainerBytes = await readFile(damagedContainer);
  const damagedContainerPreview = await gdal.previewAttributes(damagedContainer);
  assert.equal(damagedContainerPreview.requiresUserChoice, true);
  assert.equal(damagedContainerPreview.encodingIssue?.code, "garbled-text-blocked");
  assert.equal(damagedContainerPreview.encodingIssue?.status, "irrecoverable");
  assert.equal(damagedContainerPreview.encodingIssue?.layer, "damaged");
  const damagedContainerConvertedPath = path.join(directory, "container-damaged-out.geojson");
  await assert.rejects(
    gdal.convert(damagedContainer, damagedContainerConvertedPath),
    GisEncodingBlockedError,
  );
  const damagedContainerAcceptedPath = path.join(directory, "container-damaged-accepted.geojson");
  const damagedContainerAccepted = await gdal.convert(damagedContainer, damagedContainerAcceptedPath, { acceptGarbledText: true });
  assert.ok(damagedContainerAccepted.operationReport?.warnings?.some((warning) => /garbled|irreversible/i.test(warning)));
  await assert.rejects(
    gdal.convert(damagedContainer, path.join(directory, "container-damaged-china-blocked.geojson"), { targetCrs: "GCJ02" }),
    GisEncodingBlockedError,
  );
  const chinaDamagedAcceptedPath = path.join(directory, "container-damaged-china-accepted.geojson");
  const chinaDamagedAccepted = await gdal.convert(damagedContainer, chinaDamagedAcceptedPath, {
    targetCrs: "GCJ02",
    acceptGarbledText: true,
  });
  assert.ok(chinaDamagedAccepted.operationReport?.warnings?.some((warning) => /Layer "damaged":.*irreversible/i.test(warning)));
  const chinaDamagedFeature = JSON.parse(await readFile(chinaDamagedAcceptedPath, "utf8")).features[0];
  assert.equal(chinaDamagedFeature.properties.name, "锟斤拷", "China CRS staging must keep accepted container values unchanged.");
  const chinaDamagedImportDb = path.join(directory, "container-damaged-china-import.gpkg");
  const chinaDamagedImport = await gdal.importToSqlite(damagedContainer, chinaDamagedImportDb, "damaged", "geopackage", {
    targetCrs: "GCJ02",
    acceptGarbledText: true,
  });
  assert.ok(chinaDamagedImport.warnings?.some((warning) => /Layer "damaged":.*irreversible/i.test(warning)));
  assert.deepEqual(await readFile(damagedContainer), damagedContainerBytes);
  results.push({ encodingRepair: { containerIrreversibleBlocked: true, acceptedWithWarning: true } });

  const multiLayerGpkg = path.join(directory, "multi-layer.gpkg");
  await gdal.executeOgr2Ogr(["-f", "GPKG", multiLayerGpkg, source, "-nln", "clean"]);
  await gdal.executeOgr2Ogr(["-f", "GPKG", "-update", multiLayerGpkg, rawContainerDamagedSource, "-nln", "damaged"]);
  const multiLayerBytes = await readFile(multiLayerGpkg);
  const cleanLayerPreview = await gdal.previewAttributes(multiLayerGpkg, { sourceLayer: "clean" });
  assert.equal(cleanLayerPreview.requiresUserChoice, false);
  assert.equal(cleanLayerPreview.encodingIssue, undefined);
  const damagedLayerPreview = await gdal.previewAttributes(multiLayerGpkg, { sourceLayer: "damaged" });
  assert.equal(damagedLayerPreview.requiresUserChoice, true);
  assert.equal(damagedLayerPreview.encodingIssue?.layer, "damaged");
  const cleanLayerOutput = path.join(directory, "multi-layer-clean-out.geojson");
  await gdal.convert(multiLayerGpkg, cleanLayerOutput, { sourceLayer: "clean" });
  await assert.rejects(
    gdal.convert(multiLayerGpkg, path.join(directory, "multi-layer-damaged-out.geojson"), { sourceLayer: "damaged" }),
    GisEncodingBlockedError,
  );
  await assert.rejects(
    gdal.convert(multiLayerGpkg, path.join(directory, "multi-layer-all-out.geojson")),
    GisEncodingBlockedError,
  );
  assert.deepEqual(await readFile(multiLayerGpkg), multiLayerBytes);
  results.push({ encodingRepair: { multiLayerScoped: true } });

  console.log(JSON.stringify({ ok: true, gdalVersion: runtime.version, results, projectedCrs: projectedLayer.crs, rfc7946Coordinates: coordinates, utmCrs: utmProjectedLayer.crs, utmWebMercatorExtent: utmWebMercatorLayer.extent, utmRfc7946Coordinates: utmRoundTripCoordinates, cgcsCrs: cgcsLayer.crs, cgcsRoundTripCoordinates, customWktCoordinates, preciseRfc7946Coordinates: preciseGeoJson.features[0].geometry.coordinates }, null, 2));
} finally {
  await rm(directory, { recursive: true, force: true });
}
