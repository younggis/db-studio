const base = require("./electron-builder.static-gdal-geos-msi-navicat-maintenance-20261130.cjs");

module.exports = {
  ...base,
  directories: {
    ...base.directories,
    output: "release-static-gdal-geos-msi-navicat-search-20261130",
  },
};
