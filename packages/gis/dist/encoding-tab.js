import { copyFile, mkdir, readFile, readdir, writeFile } from "node:fs/promises";
import path from "node:path";
import { isUtf8 } from "node:buffer";
import { analyzeTextMojibake, planEncodingRepair, } from "./mojibake.js";
import { buildRepairStagingWarnings, decodeTextStrict, decodesTextStrictly, encodeTextStrict, mergeEncodingIssues, undecodableTextSample, } from "./encoding-dbf.js";
const MAPINFO_CHARSETS = {
    "UTF-8": "UTF-8", CP936: "WindowsSimpChinese", CP950: "WindowsTradChinese",
    CP1252: "WindowsLatin1", "ISO-8859-1": "WindowsLatin1", CP1250: "WindowsLatin2", "ISO-8859-2": "WindowsLatin2",
    CP1251: "WindowsCyrillic", CP1253: "WindowsGreek", CP1254: "WindowsTurkish", CP1255: "WindowsHebrew",
    CP1256: "WindowsArabic", CP1257: "WindowsBalticRim", CP1258: "WindowsVietnamese", CP874: "WindowsThai",
};
const MAPINFO_COMPANION_SUFFIXES = new Set([".tab", ".dat", ".map", ".id", ".ind"]);
const PUNCTUATION_WARNING = "MapInfo TAB field names contained unsupported ASCII characters; an isolated copy replaces punctuation with underscores and prefixes leading digits. The source files are unchanged.";
function normalizeMapInfoFieldNames(header, encoding) {
    const text = header.toString("latin1");
    const usedNames = new Set();
    let changed = false;
    const normalized = text.replace(/^([\t ]*)([^\r\n]*?)([\t ]+(?:Char|Integer|SmallInt|LargeInt|Decimal|Float|DateTime|Date|Time|Logical|Blob)\b[^\r\n]*;[\t ]*)$/gim, (_line, indent, originalName, typeAndTerminator) => {
        // Bytes below 0x40 cannot be trailing bytes in GBK, Big5, or Shift-JIS;
        // preserve 0x40-0x7e because those ranges can occur inside multibyte names.
        let name = originalName;
        if (encoding === "UTF-8" && /[\x80-\xff]/.test(originalName)) {
            const rawBytes = Buffer.from(originalName, "latin1");
            if (!isUtf8(rawBytes)) {
                // Keep ASCII letters/digits and use safe placeholders for
                // undecodable bytes; valid UTF-8 field names stay byte-preserved.
                name = Array.from(rawBytes, (byte) => byte >= 0x20 && byte <= 0x7e ? String.fromCharCode(byte) : "_").join("");
            }
        }
        name = name.replace(/[\x20-\x3f]/g, (character) => /[A-Za-z0-9_]/.test(character) ? character : "_");
        if (/^[0-9]/.test(name))
            name = `_${name}`;
        if (name === "")
            name = "_field";
        const baseName = name;
        let suffix = 2;
        while (usedNames.has(name.toLowerCase())) {
            name = `${baseName}_${suffix++}`;
        }
        usedNames.add(name.toLowerCase());
        if (name !== originalName)
            changed = true;
        return `${indent}${name}${typeAndTerminator}`;
    });
    return { header: changed ? Buffer.from(normalized, "latin1") : header, changed };
}
function mapInfoFieldNamesFromDat(bytes, count) {
    const names = [];
    for (let index = 0; index < count; index += 1) {
        const offset = 32 + index * 32;
        if (offset + 32 > bytes.length)
            break;
        const descriptor = bytes.subarray(offset, offset + 32);
        const terminator = descriptor.indexOf(0);
        if (terminator < 1)
            break;
        const name = descriptor.subarray(0, terminator).toString("latin1");
        if (/[\x00-\x1f";]/.test(name))
            break;
        names.push(name);
    }
    return names;
}
function replaceMapInfoFieldNames(header, names) {
    let index = 0;
    return header.replace(/^([\t ]*)([^\r\n]*?)([\t ]+(?:Char|Integer|SmallInt|LargeInt|Decimal|Float|DateTime|Date|Time|Logical|Blob)\b[^\r\n]*;[\t ]*)$/gim, (line, indent, originalName, typeAndTerminator) => {
        const replacement = names[index++];
        // .DAT truncates ASCII names to 10 characters; only replace names that
        // actually contain undecodable DBCS bytes in the TAB header.
        if (!replacement || /^[\x20-\x7e]*$/.test(originalName))
            return line;
        return `${indent}${replacement}${typeAndTerminator}`;
    });
}
function splitTextLines(text) {
    const lines = [];
    let index = 0;
    while (index < text.length) {
        const start = index;
        while (index < text.length && text[index] !== "\r" && text[index] !== "\n")
            index += 1;
        const content = text.slice(start, index);
        let ending = "";
        if (index < text.length) {
            if (text[index] === "\r" && text[index + 1] === "\n") {
                ending = "\r\n";
                index += 2;
            }
            else {
                ending = text[index];
                index += 1;
            }
        }
        lines.push({ content, ending });
    }
    return lines;
}
function joinTextLines(lines) {
    return lines.map((line) => line.content + line.ending).join("");
}
const TAB_FIELD_LINE = /^([\t ]*)([^\r\n]*?)([\t ]+(Char|Integer|SmallInt|LargeInt|Decimal|Float|DateTime|Date|Time|Logical|Blob)\b[^\r\n]*;[\t ]*)$/i;
function parseTabFieldLines(lines) {
    const fieldLines = [];
    lines.forEach((line, lineIndex) => {
        const match = TAB_FIELD_LINE.exec(line.content);
        if (!match)
            return;
        const typeWord = match[4];
        const typeAndTerminator = match[3];
        let charWidth;
        if (typeWord.toLowerCase() === "char") {
            const widthMatch = /(\bChar\b\s*\(\s*)(\d+)(\s*\))/i.exec(typeAndTerminator);
            if (widthMatch)
                charWidth = Number(widthMatch[2]);
        }
        fieldLines.push({
            lineIndex,
            indent: match[1],
            rawName: match[2],
            typeWord,
            typeAndTerminator,
            ...(charWidth !== undefined ? { charWidth } : {}),
        });
    });
    return fieldLines;
}
function rewriteTabCharset(text, charset, isUtf8) {
    const eol = text.includes("\r\n") ? "\r\n" : "\n";
    let rewritten = text;
    const hadCharsetLine = /^[ \t]*!charset\b/im.test(rewritten);
    if (hadCharsetLine) {
        rewritten = rewritten.replace(/^([ \t]*!charset[ \t]+)[^\r\n]*$/im, `$1${charset}`);
    }
    rewritten = rewritten.replace(/(\bCharset\s+")[^"]*(")/gi, `$1${charset}$2`);
    if (!hadCharsetLine) {
        const versionLine = /(^[ \t]*!version[^\r\n]*(?:\r?\n|$))/im;
        if (versionLine.test(rewritten)) {
            rewritten = rewritten.replace(versionLine, `$1!charset ${charset}${eol}`);
        }
        else {
            rewritten = `!charset ${charset}${eol}${rewritten}`;
        }
    }
    if (isUtf8) {
        const versionMatch = /^([ \t]*!version[ \t]+)(\d+)([^\r\n]*)$/im.exec(rewritten);
        if (versionMatch) {
            const nextVersion = Math.max(Number(versionMatch[2]), 1520);
            if (nextVersion !== Number(versionMatch[2])) {
                rewritten = rewritten.replace(/^([ \t]*!version[ \t]+)\d+([^\r\n]*)$/im, `$1${nextVersion}$2`);
            }
        }
        else {
            const charsetLine = /(^[ \t]*!charset[^\r\n]*(?:\r?\n|$))/im;
            if (charsetLine.test(rewritten))
                rewritten = rewritten.replace(charsetLine, `!version 1520${eol}$1`);
            else
                rewritten = `!version 1520${eol}${rewritten}`;
        }
    }
    return rewritten;
}
export async function enforceMapInfoTabCharset(filePath, encoding) {
    if (path.extname(filePath).toLowerCase() !== ".tab")
        return;
    const charset = MAPINFO_CHARSETS[encoding];
    if (!charset)
        return;
    const header = await readFile(filePath, "latin1").catch(() => undefined);
    if (!header || !header.trim())
        return;
    const rewritten = rewriteTabCharset(header, charset, encoding === "UTF-8");
    if (rewritten !== header)
        await writeFile(filePath, Buffer.from(rewritten, "latin1"));
    await normalizeMapInfoDatFieldNames(filePath, encoding, header);
}
/**
 * GDAL 3.12 writes MapInfo .dat field names in UTF-8 even when -lco ENCODING=CP936
 * (or another legacy MapInfo charset) is set, while the .tab header declares the
 * legacy charset. Transcode those UTF-8 field-name slots to match the declared
 * charset so exported field names round-trip without mojibake.
 */
async function normalizeMapInfoDatFieldNames(filePath, encoding, tabHeader) {
    if (encoding === "UTF-8")
        return;
    const fieldsMatch = /^\s*Fields\s+(\d+)/im.exec(tabHeader);
    const fieldCount = fieldsMatch ? Number(fieldsMatch[1]) : 0;
    if (!Number.isFinite(fieldCount) || fieldCount <= 0)
        return;
    const datPath = filePath.slice(0, -4) + ".dat";
    const datBytes = await readFile(datPath).catch(() => undefined);
    if (!datBytes || datBytes.length < 32 + fieldCount * 32)
        return;
    const utf8Decoder = new TextDecoder("utf-8", { fatal: true });
    // The .tab header keeps the full field names in the declared charset; .dat
    // slots are limited to 10 bytes and GDAL 3.12 may truncate UTF-8 names there.
    const tabFieldNames = [...tabHeader.matchAll(/^[ \t]+(.+?)[ \t]+(?:Char|Integer|Real|Date|DateTime|Time|Decimal|Logical|Float)\b/gim)]
        .map((match) => decodeTextStrict(Buffer.from(match[1] ?? "", "latin1"), encoding));
    const next = Buffer.from(datBytes);
    let changed = false;
    for (let index = 0; index < fieldCount; index += 1) {
        const slot = 32 + index * 32;
        const rawName = next.subarray(slot, slot + 10);
        let used = rawName.indexOf(0);
        if (used < 0)
            used = 10;
        let encoded;
        if (used > 0) {
            try {
                const decoded = utf8Decoder.decode(rawName.subarray(0, used));
                encoded = encodeTextStrict(decoded, encoding);
                if (encoded && encoded.length > 10)
                    encoded = undefined;
            }
            catch { /* UTF-8 bytes truncated by the 10-byte .dat slot; fall back to .tab name */ }
        }
        if (!encoded && tabFieldNames[index]) {
            const fallback = encodeTextStrict(tabFieldNames[index], encoding);
            if (fallback && fallback.length <= 10)
                encoded = fallback;
        }
        if (!encoded)
            continue;
        const updated = Buffer.concat([encoded, Buffer.alloc(10 - encoded.length)]);
        if (!updated.equals(rawName)) {
            updated.copy(next, slot);
            changed = true;
        }
    }
    if (changed)
        await writeFile(datPath, next);
}
const TAB_SUFFIX_SET = new Set([".tab", ".dat", ".map", ".id", ".ind"]);
async function companionEntries(filePath) {
    const sourceDirectory = path.dirname(path.resolve(filePath));
    const baseName = path.basename(filePath, path.extname(filePath)).toLowerCase();
    const directoryEntries = await readdir(sourceDirectory);
    const prefix = `${baseName}.`;
    const entries = directoryEntries.filter((entry) => {
        const lower = entry.toLowerCase();
        return lower.startsWith(prefix) && TAB_SUFFIX_SET.has(lower.slice(prefix.length - 1));
    });
    return { sourceDirectory, entries };
}
async function copyCompanions(sourceDirectory, entries, outputDirectory) {
    await mkdir(outputDirectory, { recursive: true });
    for (const entry of entries) {
        await copyFile(path.join(sourceDirectory, entry), path.join(outputDirectory, entry));
    }
}
function parseTabDat(bytes, fieldCount) {
    const headerLength = 32 + fieldCount * 32 + 1;
    if (bytes.length < headerLength)
        return undefined;
    if (bytes[headerLength - 1] !== 0x0d)
        return undefined;
    const fieldWidths = [];
    for (let index = 0; index < fieldCount; index += 1) {
        // Byte 16 stores the field's stored width; byte 17 carries Decimal scale.
        const width = bytes[32 + index * 32 + 16];
        if (width < 1)
            return undefined;
        fieldWidths.push(width);
    }
    const recordWidth = 1 + fieldWidths.reduce((total, width) => total + width, 0);
    if (recordWidth < 2 || recordWidth > 65535)
        return undefined;
    const remaining = bytes.length - headerLength;
    let recordCount;
    let trailer;
    if (remaining === 0) {
        recordCount = 0;
        trailer = Buffer.alloc(0);
    }
    else if (remaining % recordWidth === 0) {
        recordCount = remaining / recordWidth;
        trailer = Buffer.alloc(0);
    }
    else if (remaining >= 1 && bytes[bytes.length - 1] === 0x1a && (remaining - 1) % recordWidth === 0) {
        recordCount = (remaining - 1) / recordWidth;
        trailer = bytes.subarray(bytes.length - 1);
    }
    else {
        return undefined;
    }
    return {
        bytes,
        fieldWidths,
        recordsStart: headerLength,
        recordWidth,
        recordCount,
        trailer,
    };
}
function recoverTabDatForFallback(bytes, fieldCount, tabFields) {
    if (fieldCount <= 0 || fieldCount > 256 || tabFields.length !== fieldCount)
        return undefined;
    const headerLength = 32 + fieldCount * 32 + 1;
    if (bytes.length < headerLength || bytes[headerLength - 1] !== 0x0d)
        return undefined;
    const fieldWidths = [];
    for (let index = 0; index < fieldCount; index += 1) {
        // Byte 16 stores the field's stored width; byte 17 carries Decimal scale.
        const width = bytes[32 + index * 32 + 16];
        if (width < 1)
            return undefined;
        fieldWidths.push(width);
    }
    const recordWidth = 1 + fieldWidths.reduce((total, width) => total + width, 0);
    if (recordWidth < 2 || recordWidth > 65535)
        return undefined;
    const remaining = bytes.length - headerLength;
    let usable = remaining;
    if (remaining > 0 && bytes[bytes.length - 1] === 0x1a && (remaining - 1) % recordWidth === 0) {
        usable = remaining - 1;
    }
    return {
        bytes,
        fieldWidths,
        recordsStart: headerLength,
        recordWidth,
        recordCount: Math.floor(usable / recordWidth),
        trailer: usable < remaining ? bytes.subarray(bytes.length - (remaining - usable)) : Buffer.alloc(0),
    };
}
function trimmedTabValueEnd(bytes, offset, width) {
    let end = offset + width;
    while (end > offset && bytes[end - 1] === 0)
        end -= 1;
    return end;
}
/**
 * Extracts text runs from a bounded real MapInfo .dat sample without crossing
 * fixed-width field or record boundaries. Returns undefined when the header or
 * .dat layout cannot be interpreted so callers can keep the legacy fallback.
 */
export function sampleMapInfoTabDatText(datBytes, header) {
    const headerText = header.toString("latin1");
    const fieldCount = Number(/^\s*Fields\s+(\d+)/im.exec(headerText)?.[1] ?? 0);
    if (!Number.isInteger(fieldCount) || fieldCount <= 0 || fieldCount > 256)
        return undefined;
    const fieldLines = parseTabFieldLines(splitTextLines(headerText));
    if (fieldLines.length !== fieldCount)
        return undefined;
    const headerLength = 32 + fieldCount * 32 + 1;
    if (datBytes.length < headerLength || datBytes[headerLength - 1] !== 0x0d)
        return undefined;
    const widths = [];
    for (let index = 0; index < fieldCount; index += 1) {
        const width = datBytes[32 + index * 32 + 16];
        if (width < 1)
            return undefined;
        widths.push(width);
    }
    const recordWidth = 1 + widths.reduce((total, width) => total + width, 0);
    if (recordWidth < 2 || recordWidth > 65535)
        return undefined;
    const runs = [];
    const appendRun = (run) => {
        if (run.length < 2 || run.some((byte) => byte < 0x20 || byte === 0x7f))
            return;
        runs.push(run, Buffer.from(" ", "ascii"));
    };
    for (let index = 0; index < fieldCount; index += 1) {
        const descriptor = datBytes.subarray(32 + index * 32, 32 + (index + 1) * 32);
        const terminator = descriptor.indexOf(0);
        appendRun(descriptor.subarray(0, terminator < 0 ? descriptor.length : terminator));
    }
    const charFieldIndexes = [];
    fieldLines.forEach((field, index) => {
        if (field.typeWord.toLowerCase() === "char")
            charFieldIndexes.push(index);
    });
    for (let recordStart = headerLength; recordStart + recordWidth <= datBytes.length; recordStart += recordWidth) {
        if (datBytes[recordStart] === 0x2a)
            continue;
        let fieldOffset = recordStart + 1;
        for (let index = 0; index < fieldCount; index += 1) {
            const width = widths[index];
            if (charFieldIndexes.includes(index)) {
                const end = trimmedTabValueEnd(datBytes, fieldOffset, width);
                appendRun(datBytes.subarray(fieldOffset, end));
            }
            fieldOffset += width;
        }
    }
    return Buffer.concat(runs);
}
function mergeWithFallbackIssue(planIssue, repair, message) {
    return mergeEncodingIssues(planIssue, {
        status: "uncertain",
        fields: repair.fields,
        samples: repair.samples.map((sample) => ({
            ...(sample.field ? { field: sample.field } : {}),
            before: sample.before,
        })),
        message,
    });
}
async function stageHeaderOnly(sourceDirectory, entries, tabEntry, outputDirectory, header, targetEncoding, charset, warnings = []) {
    await copyCompanions(sourceDirectory, entries, outputDirectory);
    const tabPath = path.join(outputDirectory, tabEntry);
    const rewritten = rewriteTabCharset(header.toString("latin1"), charset, targetEncoding === "UTF-8");
    await writeFile(tabPath, Buffer.from(rewritten, "latin1"));
    return {
        path: tabPath,
        warnings,
    };
}
export async function stageRepairedMapInfoTab(filePath, outputDirectory, encoding) {
    const originalHeader = await readFile(filePath);
    const { sourceDirectory, entries } = await companionEntries(filePath);
    const tabEntry = entries.find((entry) => entry.toLowerCase().endsWith(".tab"));
    if (!tabEntry)
        throw new Error("MapInfo TAB header was not found.");
    const datEntry = entries.find((entry) => entry.toLowerCase().endsWith(".dat"));
    let datBytes;
    if (datEntry) {
        try {
            datBytes = await readFile(path.join(sourceDirectory, datEntry));
        }
        catch {
            datBytes = undefined;
        }
    }
    const originalHeaderText = originalHeader.toString("latin1");
    const fieldCount = Number(/^\s*Fields\s+(\d+)/im.exec(originalHeaderText)?.[1] ?? 0);
    let headerForRewrite = originalHeader;
    if (encoding && MAPINFO_CHARSETS[encoding] && datEntry && datBytes) {
        if (fieldCount > 0 && fieldCount <= 256) {
            const names = mapInfoFieldNamesFromDat(datBytes.subarray(0, 4096), fieldCount);
            if (names.length === fieldCount && decodesTextStrictly(Buffer.from(names.join(" "), "latin1"), encoding)) {
                headerForRewrite = Buffer.from(replaceMapInfoFieldNames(originalHeaderText, names), "latin1");
            }
        }
    }
    if (!encoding) {
        const normalizedHeader = normalizeMapInfoFieldNames(headerForRewrite, undefined);
        if (!normalizedHeader.changed)
            return { path: filePath, warnings: [] };
        await copyCompanions(sourceDirectory, entries, outputDirectory);
        const tabPath = path.join(outputDirectory, tabEntry);
        await writeFile(tabPath, normalizedHeader.header);
        return { path: tabPath, warnings: [PUNCTUATION_WARNING] };
    }
    const sourceCharset = MAPINFO_CHARSETS[encoding];
    if (!sourceCharset)
        throw new Error(`MapInfo TAB cannot apply the ${encoding} encoding override.`);
    const headerLines = splitTextLines(headerForRewrite.toString("latin1"));
    const tabFields = parseTabFieldLines(headerLines);
    let parsedDat;
    let parsedCandidate;
    if (fieldCount > 0 && fieldCount <= 256 && datBytes && tabFields.length === fieldCount) {
        const candidate = parseTabDat(datBytes, fieldCount);
        if (candidate) {
            parsedCandidate = candidate;
            let compatible = true;
            for (let index = 0; index < fieldCount; index += 1) {
                const fieldLine = tabFields[index];
                if (fieldLine.typeWord.toLowerCase() === "char") {
                    if (fieldLine.charWidth === undefined || fieldLine.charWidth !== candidate.fieldWidths[index]) {
                        compatible = false;
                        break;
                    }
                }
            }
            if (compatible)
                parsedDat = candidate;
        }
    }
    const charFieldIndexes = new Set();
    for (let index = 0; index < fieldCount; index += 1) {
        if (tabFields[index]?.typeWord.toLowerCase() === "char")
            charFieldIndexes.add(index);
    }
    const fallbackFieldName = (index) => `field ${index + 1}`;
    if (!parsedDat || !datBytes) {
        const normalizedHeader = normalizeMapInfoFieldNames(headerForRewrite, encoding);
        const warnings = [];
        if (datEntry) {
            warnings.push(datBytes
                ? (parsedCandidate
                    ? "The MapInfo TAB .dat file does not match the .tab field schema; attribute values were not scanned for encoding repair and the isolated copy was not fully validated. Source files are unchanged."
                    : "The MapInfo TAB .dat file could not be parsed; attribute values were not scanned for encoding repair and the isolated copy was not fully validated. Source files are unchanged.")
                : "The MapInfo TAB .dat file could not be read; attribute values were not scanned for encoding repair and the isolated copy was not fully validated. Source files are unchanged.");
        }
        let fallbackIssue;
        const fallbackDat = parsedCandidate ?? (datBytes ? recoverTabDatForFallback(datBytes, fieldCount, tabFields) : undefined);
        if (fallbackDat && datBytes) {
            const fallbackSamples = [];
            for (let row = 0; row < fallbackDat.recordCount; row += 1) {
                const recordStart = fallbackDat.recordsStart + row * fallbackDat.recordWidth;
                if (datBytes[recordStart] === 0x2a)
                    continue;
                let fieldOffset = recordStart + 1;
                for (let index = 0; index < fieldCount; index += 1) {
                    const width = fallbackDat.fieldWidths[index];
                    if (charFieldIndexes.has(index)) {
                        const end = trimmedTabValueEnd(datBytes, fieldOffset, width);
                        if (end > fieldOffset) {
                            const rawValue = datBytes.subarray(fieldOffset, end);
                            const decoded = decodeTextStrict(rawValue, encoding);
                            if (decoded === undefined) {
                                fallbackSamples.push({
                                    field: fallbackFieldName(index),
                                    value: undecodableTextSample(rawValue, encoding),
                                });
                            }
                            else {
                                const finding = analyzeTextMojibake(decoded);
                                if (finding.status !== "clean") {
                                    fallbackSamples.push({ field: fallbackFieldName(index), value: decoded });
                                }
                            }
                        }
                    }
                    fieldOffset += width;
                }
            }
            const fallbackPlan = planEncodingRepair(fallbackSamples);
            fallbackIssue = fallbackPlan.issue;
            if (fallbackIssue) {
                warnings.push(...buildRepairStagingWarnings(undefined, fallbackIssue, "MapInfo TAB"));
            }
            else if (fallbackPlan.repair) {
                warnings.push("MapInfo TAB attribute values contain mojibake that was not repaired because the .dat file could not be rewritten losslessly; source files are unchanged.");
            }
        }
        if (normalizedHeader.changed)
            warnings.push(PUNCTUATION_WARNING);
        const staged = await stageHeaderOnly(sourceDirectory, entries, tabEntry, outputDirectory, normalizedHeader.header, encoding, sourceCharset, warnings);
        return { ...staged, ...(fallbackIssue ? { issue: fallbackIssue } : {}) };
    }
    const samples = [];
    const fieldNameRepairs = new Map();
    const decodedFieldNames = [];
    for (let index = 0; index < fieldCount; index += 1) {
        const fieldLine = tabFields[index];
        const rawName = Buffer.from(fieldLine.rawName, "latin1");
        const decoded = decodeTextStrict(rawName, encoding);
        decodedFieldNames[index] = decoded;
        if (decoded === undefined) {
            samples.push({ field: "field name", value: undecodableTextSample(rawName, encoding) });
            continue;
        }
        if (decoded.length === 0)
            continue;
        const finding = analyzeTextMojibake(decoded);
        if (finding.status === "repaired" && finding.repairedText !== undefined) {
            fieldNameRepairs.set(index, finding.repairedText);
            samples.push({ field: "field name", value: decoded });
        }
        else if (finding.status === "uncertain" || finding.status === "irrecoverable") {
            samples.push({ field: "field name", value: decoded });
        }
    }
    const dataRepairs = new Map();
    for (let row = 0; row < parsedDat.recordCount; row += 1) {
        const recordStart = parsedDat.recordsStart + row * parsedDat.recordWidth;
        if (datBytes[recordStart] === 0x2a)
            continue;
        let fieldOffset = recordStart + 1;
        for (let index = 0; index < fieldCount; index += 1) {
            const width = parsedDat.fieldWidths[index];
            if (charFieldIndexes.has(index)) {
                const end = trimmedTabValueEnd(datBytes, fieldOffset, width);
                if (end > fieldOffset) {
                    const field = decodedFieldNames[index] || `field ${index + 1}`;
                    const rawValue = datBytes.subarray(fieldOffset, end);
                    const decoded = decodeTextStrict(rawValue, encoding);
                    if (decoded === undefined) {
                        samples.push({ field, value: undecodableTextSample(rawValue, encoding) });
                    }
                    else if (decoded.length > 0) {
                        const finding = analyzeTextMojibake(decoded);
                        if (finding.status === "repaired" && finding.repairedText !== undefined) {
                            dataRepairs.set(`${row}:${index}`, finding.repairedText);
                            samples.push({ field, value: decoded });
                        }
                        else if (finding.status === "uncertain" || finding.status === "irrecoverable") {
                            samples.push({ field, value: decoded });
                        }
                    }
                }
            }
            fieldOffset += width;
        }
    }
    const plan = planEncodingRepair(samples);
    if (!plan.repair && !plan.issue) {
        const normalizedHeader = normalizeMapInfoFieldNames(headerForRewrite, encoding);
        return stageHeaderOnly(sourceDirectory, entries, tabEntry, outputDirectory, normalizedHeader.header, encoding, sourceCharset, normalizedHeader.changed ? [PUNCTUATION_WARNING] : []);
    }
    if (!plan.repair) {
        const normalizedHeader = normalizeMapInfoFieldNames(headerForRewrite, encoding);
        const warnings = [
            ...buildRepairStagingWarnings(undefined, plan.issue, "MapInfo TAB"),
            ...(normalizedHeader.changed ? [PUNCTUATION_WARNING] : []),
        ];
        const staged = await stageHeaderOnly(sourceDirectory, entries, tabEntry, outputDirectory, normalizedHeader.header, encoding, sourceCharset, warnings);
        return { ...staged, ...(plan.issue ? { issue: plan.issue } : {}) };
    }
    const computeTarget = (targetEncoding) => {
        const widths = [...parsedDat.fieldWidths];
        if (targetEncoding === encoding) {
            for (const [key, text] of dataRepairs) {
                const fieldIndex = Number(key.slice(key.indexOf(":") + 1));
                const encoded = encodeTextStrict(text, targetEncoding);
                if (!encoded)
                    return undefined;
                const nextWidth = Math.max(widths[fieldIndex], encoded.length);
                if (nextWidth > 254)
                    return undefined;
                widths[fieldIndex] = nextWidth;
            }
        }
        else {
            for (let row = 0; row < parsedDat.recordCount; row += 1) {
                const recordStart = parsedDat.recordsStart + row * parsedDat.recordWidth;
                if (datBytes[recordStart] === 0x2a)
                    continue;
                let fieldOffset = recordStart + 1;
                for (let index = 0; index < fieldCount; index += 1) {
                    const width = parsedDat.fieldWidths[index];
                    if (charFieldIndexes.has(index)) {
                        const repaired = dataRepairs.get(`${row}:${index}`);
                        let text;
                        if (repaired !== undefined) {
                            text = repaired;
                        }
                        else {
                            const end = trimmedTabValueEnd(datBytes, fieldOffset, width);
                            const decoded = end === fieldOffset ? "" : decodeTextStrict(datBytes.subarray(fieldOffset, end), encoding);
                            if (decoded === undefined)
                                return undefined;
                            text = decoded;
                        }
                        const encoded = encodeTextStrict(text, targetEncoding);
                        if (!encoded)
                            return undefined;
                        const nextWidth = Math.max(widths[index], encoded.length);
                        if (nextWidth > 254)
                            return undefined;
                        widths[index] = nextWidth;
                    }
                    fieldOffset += width;
                }
            }
        }
        const encodedNames = new Array(fieldCount);
        for (let index = 0; index < fieldCount; index += 1) {
            const repaired = fieldNameRepairs.get(index);
            if (repaired !== undefined) {
                const encoded = encodeTextStrict(repaired, targetEncoding);
                if (!encoded)
                    return undefined;
                encodedNames[index] = encoded.toString("latin1");
            }
            else if (targetEncoding !== encoding) {
                const decoded = decodedFieldNames[index];
                if (decoded !== undefined) {
                    const encoded = encodeTextStrict(decoded, targetEncoding);
                    if (!encoded)
                        return undefined;
                    encodedNames[index] = encoded.toString("latin1");
                }
            }
        }
        const newRecordWidth = 1 + widths.reduce((total, width) => total + width, 0);
        if (newRecordWidth > 65535)
            return undefined;
        return { widths, encodedNames };
    };
    let targetEncoding = encoding;
    let targetPlan = computeTarget(targetEncoding);
    if (!targetPlan && encoding !== "UTF-8") {
        targetEncoding = "UTF-8";
        targetPlan = computeTarget(targetEncoding);
    }
    if (!targetPlan) {
        const fallback = mergeWithFallbackIssue(plan.issue, plan.repair, "Mojibake repair for MapInfo TAB cannot be written losslessly without truncation because a repaired field cannot be encoded or exceeds the MapInfo field width or record-size limit. Original values were kept and no truncated copy was written; source files are unchanged.");
        return {
            path: filePath,
            warnings: [fallback.message],
            issue: fallback,
        };
    }
    const newWidths = targetPlan.widths;
    const oldWidths = parsedDat.fieldWidths;
    const recordsStart = parsedDat.recordsStart;
    const newRecordWidth = 1 + newWidths.reduce((total, width) => total + width, 0);
    const headerAndDescriptors = Buffer.from(datBytes.subarray(0, recordsStart));
    headerAndDescriptors.writeUInt16LE(newRecordWidth, 10);
    for (let index = 0; index < fieldCount; index += 1) {
        if (newWidths[index] !== oldWidths[index]) {
            // MapInfo DAT field descriptor byte 16 holds the 1-byte stored width and
            // byte 17 the decimal scale (0 for Char); bytes 18-19 are reserved. Write
            // only the width byte and zero the scale, preserving the reserved bytes.
            const widthOffset = 32 + index * 32 + 16;
            headerAndDescriptors[widthOffset] = newWidths[index];
            headerAndDescriptors[widthOffset + 1] = 0;
        }
    }
    const records = [];
    for (let row = 0; row < parsedDat.recordCount; row += 1) {
        const recordStart = recordsStart + row * parsedDat.recordWidth;
        const flag = datBytes[recordStart];
        const newRecord = Buffer.alloc(newRecordWidth, 0);
        newRecord[0] = flag;
        let oldOffset = recordStart + 1;
        let newOffset = 1;
        for (let index = 0; index < fieldCount; index += 1) {
            const oldWidth = oldWidths[index];
            const newWidth = newWidths[index];
            const originalRaw = datBytes.subarray(oldOffset, oldOffset + oldWidth);
            if (!charFieldIndexes.has(index)) {
                originalRaw.copy(newRecord, newOffset);
            }
            else if (flag === 0x2a) {
                originalRaw.copy(newRecord, newOffset, 0, Math.min(oldWidth, newWidth));
            }
            else {
                const repaired = dataRepairs.get(`${row}:${index}`);
                if (repaired === undefined && targetEncoding === encoding) {
                    originalRaw.copy(newRecord, newOffset);
                }
                else {
                    let text;
                    if (repaired !== undefined) {
                        text = repaired;
                    }
                    else {
                        const end = trimmedTabValueEnd(datBytes, oldOffset, oldWidth);
                        const decoded = end === oldOffset ? "" : decodeTextStrict(datBytes.subarray(oldOffset, end), encoding);
                        if (decoded === undefined)
                            throw new Error("The staged MapInfo TAB value could not be decoded again.");
                        text = decoded;
                    }
                    const encoded = encodeTextStrict(text, targetEncoding);
                    if (!encoded || encoded.length > newWidth) {
                        throw new Error("The staged MapInfo TAB value could not be rewritten within the widened field width.");
                    }
                    encoded.copy(newRecord, newOffset);
                }
            }
            oldOffset += oldWidth;
            newOffset += newWidth;
        }
        records.push(newRecord);
    }
    const newDat = Buffer.concat([headerAndDescriptors, ...records, parsedDat.trailer]);
    for (let index = 0; index < fieldCount; index += 1) {
        const fieldLine = tabFields[index];
        const encodedName = targetPlan.encodedNames[index] ?? fieldLine.rawName;
        let typeAndTerminator = fieldLine.typeAndTerminator;
        if (charFieldIndexes.has(index) && newWidths[index] !== oldWidths[index]) {
            typeAndTerminator = typeAndTerminator.replace(/(\bChar\b\s*\(\s*)\d+(\s*\))/i, `$1${newWidths[index]}$2`);
        }
        headerLines[fieldLine.lineIndex].content = `${fieldLine.indent}${encodedName}${typeAndTerminator}`;
    }
    const assembledHeader = joinTextLines(headerLines);
    const normalizedHeader = normalizeMapInfoFieldNames(Buffer.from(assembledHeader, "latin1"), targetEncoding === "UTF-8" ? "UTF-8" : undefined);
    const targetCharset = MAPINFO_CHARSETS[targetEncoding] ?? targetEncoding;
    const rewrittenTab = rewriteTabCharset(normalizedHeader.header.toString("latin1"), targetCharset, targetEncoding === "UTF-8");
    await copyCompanions(sourceDirectory, entries, outputDirectory);
    const stagedTabPath = path.join(outputDirectory, tabEntry);
    await writeFile(stagedTabPath, Buffer.from(rewrittenTab, "latin1"));
    if (datEntry) {
        await writeFile(path.join(outputDirectory, datEntry), newDat);
    }
    const warnings = [
        ...buildRepairStagingWarnings(plan.repair, plan.issue, "MapInfo TAB"),
        ...(normalizedHeader.changed ? [PUNCTUATION_WARNING] : []),
    ];
    return {
        path: stagedTabPath,
        warnings,
        ...(plan.repair ? { repair: plan.repair } : {}),
        ...(plan.issue ? { issue: plan.issue } : {}),
    };
}
//# sourceMappingURL=encoding-tab.js.map