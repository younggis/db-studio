const base = require("./electron-builder.static-gdal-geos-msi-navicat-gis-20261201.cjs");

module.exports = {
  ...base,
  directories: {
    ...base.directories,
    output: "release-static-gdal-geos-msi-navicat-functions-20261201",
  },
};
