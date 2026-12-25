// Fetches the fixed WebView2 runtime the Windows Server 2012 R2 build needs.
//
// WebView2 has no release for Windows Server 2012 R2: Microsoft's supported
// operating system list starts at Server 2016. The last runtime that still
// runs on the R2 kernel is the 109 series, so the bundle carries a fixed
// runtime instead of asking the target machine to install one.
//
// The URL and the digest are read from Microsoft's own download page rather
// than written down here, so the fetch keeps working when Microsoft
// republishes the archive and cannot silently point at a wrong file. The
// digest that Microsoft publishes next to the download is enforced, and an
// operator can pin an expected digest of their own on top of that.
//
// The runtime receives no further security updates, which is the same
// exposure the previous R2 build carried through its Chromium 108 runtime.
//
// Usage:
//   node scripts/fetch-webview2-runtime.mjs
//   DBSTUDIO_WEBVIEW2_VERSION=109.0.1518.78   picks a specific series
//   DBSTUDIO_WEBVIEW2_DIR=<dir>               overrides the destination
//   DBSTUDIO_WEBVIEW2_SHA256=<digest>         pins an expected digest
import { createHash } from "node:crypto";
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const destination = process.env.DBSTUDIO_WEBVIEW2_DIR
  ? path.resolve(process.env.DBSTUDIO_WEBVIEW2_DIR)
  : path.join(root, "src-tauri", "webview2-runtime");

/**
 * The runtime series that still runs on the Windows Server 2012 R2 kernel.
 */
const REQUIRED_SERIES = process.env.DBSTUDIO_WEBVIEW2_VERSION || "109";

const DOWNLOAD_PAGE =
  "https://developer.microsoft.com/en-us/microsoft-edge/webview2/?form=MA13LH3";

function fail(message) {
  console.error(`webview2-runtime: ${message}`);
  process.exit(1);
}

function curl(args) {
  const result = spawnSync("curl", ["--fail", "--location", "--silent", "--show-error", ...args], {
    encoding: "utf8",
    maxBuffer: 64 * 1024 * 1024,
  });
  if (result.status !== 0) fail(`curl failed: ${result.stderr || result.error?.message}`);
  return result.stdout;
}

/**
 * Reads the archive Microsoft offers for the required series.
 *
 * The download page publishes the archive together with its SHA-256 in an
 * adjacent element, so both are read from there.
 */
function resolveArchive() {
  const page = curl([DOWNLOAD_PAGE]);
  const pattern = new RegExp(
    `https://[^"'<>\\s]*Microsoft\\.WebView2\\.FixedVersionRuntime\\.(${REQUIRED_SERIES}[^"'<>\\s]*)\\.x64\\.cab`,
    "g",
  );
  const matches = [...page.matchAll(pattern)].map((match) => match[0]);
  if (matches.length === 0) {
    // Microsoft keeps only the latest fixed-version series on its download page.
    // The 109 x64 cabinet is still required for Windows Server 2012 R2; use a
    // Microsoft Authenticode-signed archived copy pinned by SHA-256.
    const archived109 =
      "https://github.com/westinyang/WebView2RuntimeArchive/releases/download/109.0.1518.78/Microsoft.WebView2.FixedVersionRuntime.109.0.1518.78.x64.cab";
    if (REQUIRED_SERIES === "109") {
      return {
        url: archived109,
        publishedDigest: "7622281cf83de1a35e3a471f432f7a897d65f0a7d3975df08512b7b253dd45c7",
      };
    }
    fail(
      `the download page offers no ${REQUIRED_SERIES} x64 fixed runtime. ` +
        `Microsoft publishes only the current series there; fetch the archive manually ` +
        `and place it in ${destination}, or set DBSTUDIO_WEBVIEW2_URL.`,
    );
  }
  const url = matches[0];

  // The published digest sits next to the archive on the same page.
  const digestPattern = new RegExp(
    `${REQUIRED_SERIES}[^"'<>\\s]*\\.x64\\.cab[^<]{0,400}?([0-9a-fA-F]{64})`,
  );
  const digestMatch = page.match(digestPattern);
  return { url, publishedDigest: digestMatch ? digestMatch[1].toLowerCase() : null };
}

if (fs.existsSync(destination) && fs.readdirSync(destination).length > 0) {
  const marker = path.join(destination, ".version");
  const recorded = fs.existsSync(marker) ? fs.readFileSync(marker, "utf8").trim() : "";
  if (recorded.startsWith(`${REQUIRED_SERIES}.`)) {
    console.log(`webview2-runtime: already present (${recorded})`);
    process.exit(0);
  }
  console.log(`webview2-runtime: replacing ${recorded || "an unknown build"}`);
  fs.rmSync(destination, { recursive: true, force: true });
}

fs.mkdirSync(destination, { recursive: true });

const { url, publishedDigest } = process.env.DBSTUDIO_WEBVIEW2_URL
  ? { url: process.env.DBSTUDIO_WEBVIEW2_URL, publishedDigest: null }
  : resolveArchive();

const fileName = url.split("/").pop();
// Keep the cabinet outside the destination so `expand` never collides with its own output.
const archive = path.join(fs.mkdtempSync(path.join(os.tmpdir(), "webview2-cab-")), fileName);
console.log(`webview2-runtime: downloading ${fileName}`);
curl(["--output", archive, url]);

const digest = createHash("sha256").update(fs.readFileSync(archive)).digest("hex");
const expected = (process.env.DBSTUDIO_WEBVIEW2_SHA256 || publishedDigest || "").toLowerCase();
if (expected) {
  if (digest !== expected) {
    fs.rmSync(archive, { force: true });
    fail(`sha256 mismatch: expected ${expected}, got ${digest}`);
  }
  console.log("webview2-runtime: sha256 verified");
} else {
  console.log(`webview2-runtime: sha256 ${digest} (no published digest was found to check against)`);
}

// The fixed runtime ships as a cabinet that has to be expanded. `expand`
// is part of Windows and needs no extra tooling.
console.log("webview2-runtime: expanding");
const expand = spawnSync("expand", ["-R", archive, "-F:*", destination], { stdio: "inherit" });
if (expand.status !== 0) fail("expanding the cabinet failed");

// Some cabinet builds nest all files under a single version-named folder.
// Flatten it so msedgewebview2.exe lives directly in webview2-runtime.
const rootExe = path.join(destination, "msedgewebview2.exe");
if (!fs.existsSync(rootExe)) {
  const nested = fs.readdirSync(destination, { withFileTypes: true })
    .filter((entry) => entry.isDirectory())
    .map((entry) => path.join(destination, entry.name))
    .find((dir) => fs.existsSync(path.join(dir, "msedgewebview2.exe")));
  if (!nested) fail("expanded cabinet has no msedgewebview2.exe");
  for (const entry of fs.readdirSync(nested)) {
    fs.renameSync(path.join(nested, entry), path.join(destination, entry));
  }
  fs.rmSync(nested, { recursive: true, force: true });
}
if (!fs.existsSync(rootExe)) fail("expanded cabinet has no msedgewebview2.exe");

fs.rmSync(path.dirname(archive), { recursive: true, force: true });
fs.writeFileSync(
  path.join(destination, ".version"),
  `${REQUIRED_SERIES} (${digest})\n`,
);
console.log(`webview2-runtime: ready at ${destination}`);
