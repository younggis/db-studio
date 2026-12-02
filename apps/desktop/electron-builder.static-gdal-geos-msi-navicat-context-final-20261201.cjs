const base = require("./electron-builder.static-gdal-geos-msi-navicat-acceptance-20261130.cjs");

module.exports = {
  ...base,
  directories: {
    ...base.directories,
    output: "release-static-gdal-geos-msi-navicat-context-final-20261201",
  },
};
