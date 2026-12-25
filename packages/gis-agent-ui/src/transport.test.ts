import { describe, expect, it } from "vitest";
import { isPrimaryBrowserUpload } from "./transport";

describe("browser GIS upload selection", () => {
  it("registers MapInfo/SHP primary files but treats sidecars as companions only", () => {
    for (const name of ["甘孜318国道.tab", "roads.shp", "roads.geojson", "roads.gpkg", "dem.tif", "bundle.zip"]) {
      expect(isPrimaryBrowserUpload(name), name).toBe(true);
    }
    for (const name of ["甘孜318国道.dat", "甘孜318国道.map", "甘孜318国道.id", "甘孜318国道.qmd", "roads.dbf", "roads.shx", "roads.prj", "roads.shp.xml", "roads.cpg"]) {
      expect(isPrimaryBrowserUpload(name), name).toBe(false);
    }
  });
});
