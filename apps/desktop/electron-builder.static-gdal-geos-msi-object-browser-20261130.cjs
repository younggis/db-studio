const base = require("./electron-builder.static-gdal-geos-msi-stacked-20261126.cjs");

module.exports = {
  ...base,
  directories: {
    ...base.directories,
    output: "release-static-gdal-geos-msi-object-browser-20261130",
  },
};
