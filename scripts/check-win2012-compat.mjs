// Pure-Node PE32+ (x64) import-table gate for Windows Server 2012 R2 (NT 6.3).
//
// Parses the PE Optional Header + Import Directory directly (no dumpbin or
// external SDK needed) and fails if a compiled `.node` or `.exe` binary
// imports DLLs or Win32 symbols that do not exist on Windows Server 2012 R2.
//
// Usage:
//   node scripts/check-win2012-compat.mjs <path-to-pe-binary> [...]
import fs from "node:fs";
import path from "node:path";

// DLLs or API sets known to be absent on Windows Server 2012 R2 (NT 6.3).
const FORBIDDEN_DLL_PATTERNS = [
  /^api-ms-win-core-synch-l1-2-1\.dll$/i,
  /^api-ms-win-core-path-l1-1-0\.dll$/i,
  /^api-ms-win-core-heap-l2-1-0\.dll$/i,
  /^api-ms-win-shcore-scaling-l1-1-1\.dll$/i,
  /^icu\.dll$/i,
  /^ucrtbase_enclave\.dll$/i,
];

// Individual Win10+ APIs that break module loading on Windows Server 2012 R2.
const FORBIDDEN_IMPORTS = new Map([
  ["kernel32.dll", new Set([
    "GetSystemCpuSetInformation",
    "SetThreadDescription",
    "GetThreadDescription",
    "GetProcessDefaultCpuSets",
    "CompareStringOrdinal", // ok on 2012R2? Wait: CompareStringOrdinal is Vista+. Keep only true Win10+ below.
  ].filter((name) => name !== "CompareStringOrdinal"))],
  ["ntdll.dll", new Set([
    "RtlGetVersionEx",
    "NtCreateCrossVmEvent",
  ])],
  ["bcryptprimitives.dll", new Set([
    "ProcessPrng", // ProcessPrng on bcryptprimitives is Win10+ (Win8/2012R2 uses BCryptGenRandom in bcrypt.dll)
  ])],
  ["user32.dll", new Set([
    "SetProcessDpiAwarenessContext",
    "GetDpiForWindow",
    "GetDpiForSystem",
    "EnableNonClientDpiScaling",
  ])],
]);

function rvaToOffset(rva, sections) {
  for (const sec of sections) {
    if (rva >= sec.virtualAddress && rva < sec.virtualAddress + Math.max(sec.virtualSize, sec.rawSize)) {
      return rva - sec.virtualAddress + sec.rawPointer;
    }
  }
  return -1;
}

function readCString(buf, offset) {
  if (offset < 0 || offset >= buf.length) return "";
  let end = offset;
  while (end < buf.length && buf[end] !== 0) end += 1;
  return buf.subarray(offset, end).toString("ascii");
}

export function inspectPeImports(filePath) {
  const buf = fs.readFileSync(filePath);
  if (buf.length < 0x40 || buf.readUInt16LE(0) !== 0x5a4d) {
    throw new Error(`Not a valid PE file (missing MZ header): ${filePath}`);
  }
  const peOffset = buf.readUInt32LE(0x3c);
  if (buf.readUInt32LE(peOffset) !== 0x00004550) {
    throw new Error(`Not a valid PE file (missing PE\\0\\0 signature): ${filePath}`);
  }
  const numberOfSections = buf.readUInt16LE(peOffset + 6);
  const sizeOfOptionalHeader = buf.readUInt16LE(peOffset + 20);
  const optionalHeaderOffset = peOffset + 24;
  const magic = buf.readUInt16LE(optionalHeaderOffset);
  if (magic !== 0x20b) {
    throw new Error(`Expected PE32+ (x64, magic 0x20b), got 0x${magic.toString(16)} in ${filePath}`);
  }

  const majorOsVersion = buf.readUInt16LE(optionalHeaderOffset + 40);
  const minorOsVersion = buf.readUInt16LE(optionalHeaderOffset + 42);
  const majorSubsystemVersion = buf.readUInt16LE(optionalHeaderOffset + 48);
  const minorSubsystemVersion = buf.readUInt16LE(optionalHeaderOffset + 50);

  // PE32+ DataDirectory starts at optionalHeaderOffset + 112; Import Table is index 1 (offset +8).
  const importDirRva = buf.readUInt32LE(optionalHeaderOffset + 112 + 8);
  const importDirSize = buf.readUInt32LE(optionalHeaderOffset + 112 + 12);

  const sectionTableOffset = optionalHeaderOffset + sizeOfOptionalHeader;
  const sections = [];
  for (let i = 0; i < numberOfSections; i += 1) {
    const off = sectionTableOffset + i * 40;
    sections.push({
      virtualSize: buf.readUInt32LE(off + 8),
      virtualAddress: buf.readUInt32LE(off + 12),
      rawSize: buf.readUInt32LE(off + 16),
      rawPointer: buf.readUInt32LE(off + 20),
    });
  }

  const imports = new Map();
  if (importDirRva !== 0 && importDirSize !== 0) {
    let descOffset = rvaToOffset(importDirRva, sections);
    while (descOffset >= 0 && descOffset + 20 <= buf.length) {
      const originalFirstThunk = buf.readUInt32LE(descOffset);
      const nameRva = buf.readUInt32LE(descOffset + 12);
      const firstThunk = buf.readUInt32LE(descOffset + 16);
      if (originalFirstThunk === 0 && nameRva === 0 && firstThunk === 0) break;

      const dllName = readCString(buf, rvaToOffset(nameRva, sections));
      const thunkRva = originalFirstThunk !== 0 ? originalFirstThunk : firstThunk;
      const functions = [];
      let thunkOffset = rvaToOffset(thunkRva, sections);
      while (thunkOffset >= 0 && thunkOffset + 8 <= buf.length) {
        const entry = buf.readBigUInt64LE(thunkOffset);
        if (entry === 0n) break;
        const isOrdinal = (entry & 0x8000000000000000n) !== 0n;
        if (isOrdinal) {
          functions.push(`#${(entry & 0xffffn).toString()}`);
        } else {
          const hintNameOffset = rvaToOffset(Number(entry & 0x7fffffffn), sections);
          if (hintNameOffset >= 0) {
            functions.push(readCString(buf, hintNameOffset + 2));
          }
        }
        thunkOffset += 8;
      }
      imports.set(dllName, functions);
      descOffset += 20;
    }
  }

  return {
    filePath,
    osVersion: `${majorOsVersion}.${minorOsVersion}`,
    subsystemVersion: `${majorSubsystemVersion}.${minorSubsystemVersion}`,
    majorSubsystemVersion,
    minorSubsystemVersion,
    imports,
  };
}

export function checkWin2012Compat(filePath) {
  const report = inspectPeImports(filePath);
  const violations = [];

  // Windows Server 2012 R2 is NT 6.3 (6.0 subsystem is Vista+, compatible with 2012/2012R2/Win10/11).
  if (report.majorSubsystemVersion > 6 || (report.majorSubsystemVersion === 6 && report.minorSubsystemVersion > 3)) {
    violations.push(`Subsystem version ${report.subsystemVersion} exceeds Windows Server 2012 R2 (6.3)`);
  }

  for (const [dll, funcs] of report.imports.entries()) {
    if (FORBIDDEN_DLL_PATTERNS.some((pattern) => pattern.test(dll))) {
      violations.push(`Imports Win10+ DLL: ${dll}`);
    }
    const forbiddenSet = FORBIDDEN_IMPORTS.get(dll.toLowerCase());
    if (forbiddenSet) {
      for (const fn of funcs) {
        if (forbiddenSet.has(fn)) {
          violations.push(`Imports Win10+ symbol: ${dll}!${fn}`);
        }
      }
    }
  }

  return { ...report, violations, compatible: violations.length === 0 };
}

if (process.argv[1] && path.resolve(process.argv[1]) === path.resolve(new URL(import.meta.url).pathname.replace(/^\/([A-Za-z]:)/, "$1"))) {
  const targets = process.argv.slice(2);
  if (targets.length === 0) {
    console.error("Usage: node scripts/check-win2012-compat.mjs <binary.node|binary.exe> [...]");
    process.exit(1);
  }
  let failed = false;
  for (const target of targets) {
    const res = checkWin2012Compat(path.resolve(target));
    const dllList = [...res.imports.keys()].join(", ");
    if (res.compatible) {
      console.log(`[win2012-compat] OK: ${path.basename(target)} (subsystem ${res.subsystemVersion}, DLLs: ${dllList})`);
    } else {
      failed = true;
      console.error(`[win2012-compat] FAIL: ${path.basename(target)} (subsystem ${res.subsystemVersion})`);
      for (const v of res.violations) console.error(`  - ${v}`);
    }
  }
  if (failed) process.exit(1);
}
