"use strict";

const { resolve } = require("node:path");

/*
 * Path of the addon built by a source checkout.
 *
 * `native/index.js` looks for a checkout build only when this file exists, and
 * the `files` list in package.json keeps it out of the npm tarball. In a
 * packed install the same relative path is `node_modules/crates/...`, which
 * belongs to an unrelated package. Do not move this file into `native/` or
 * `dist/`, which are shipped.
 */
module.exports = resolve(
  __dirname,
  "..",
  "..",
  "crates",
  "ferric-rules-napi",
  "ferric-rules-napi.node",
);
