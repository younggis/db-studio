import { copyFile, mkdir, readdir, readFile, writeFile } from "node:fs/promises";
import path from "node:path";
import { analyzeTextMojibake, planEncodingRepair, } from "./mojibake.js";
const DECODER_LABELS = {
    CP437: "ibm437", CP620: "ibm852", CP737: "ibm737", CP852: "ibm852", CP857: "ibm857",
    CP860: "ibm860", CP861: "ibm861", CP863: "ibm863", CP865: "ibm865", CP866: "ibm866",
    CP895: "windows-1250", CP932: "shift_jis", CP936: "gbk", CP949: "euc-kr", CP950: "big5",
    CP10006: "macintosh", CP10007: "x-mac-cyrillic", CP10029: "x-mac-ce",
    CP1250: "windows-1250", CP1251: "windows-1251", CP1252: "windows-1252", CP1253: "windows-1253",
    CP1254: "windows-1254", CP1255: "windows-1255", CP1256: "windows-1256", CP1257: "windows-1257", CP1258: "windows-1258",
    CP874: "windows-874", MACINTOSH: "macintosh",
    "ISO-8859-1": "iso-8859-1", "ISO-8859-2": "iso-8859-2",
    "ISO-8859-5": "iso-8859-5", "ISO-8859-6": "iso-8859-6", "ISO-8859-7": "iso-8859-7",
    "ISO-8859-8": "iso-8859-8", "ISO-8859-9": "iso-8859-9", "UTF-8": "utf-8",
    GB18030: "gb18030", "UTF-16": "utf-16le", "UTF-16LE": "utf-16le", "UTF-16BE": "utf-16be",
    "UTF-32LE": "utf-32le", "UTF-32BE": "utf-32be",
};
const DBCS_SPECS = {
    gbk: {
        leads: range(0x81, 0xfe),
        trails: [...range(0x40, 0x7e), ...range(0x80, 0xfe)],
    },
    big5: {
        leads: range(0x81, 0xfe),
        trails: [...range(0x40, 0x7e), ...range(0xa1, 0xfe)],
    },
    sjis: {
        leads: [...range(0x81, 0x9f), ...range(0xe0, 0xfc)],
        trails: [...range(0x40, 0x7e), ...range(0x80, 0xfc)],
    },
    euckr: {
        leads: range(0x81, 0xfe),
        trails: [...range(0x41, 0x5a), ...range(0x61, 0x7a), ...range(0x81, 0xfe)],
    },
};
const DBCS_ENCODINGS = {
    CP936: "gbk",
    GB18030: "gbk",
    CP950: "big5",
    CP932: "sjis",
    CP949: "euckr",
};
function range(from, to) {
    return Array.from({ length: to - from + 1 }, (_, index) => from + index);
}
export function textDecoderLabel(encoding) {
    return DECODER_LABELS[encoding] ?? encoding;
}
export function decodeTextStrict(bytes, encoding) {
    if (encoding === "ASCII") {
        return bytes.some((byte) => byte >= 0x80) ? undefined : bytes.toString("ascii");
    }
    try {
        return new TextDecoder(textDecoderLabel(encoding), { fatal: true }).decode(bytes);
    }
    catch {
        return undefined;
    }
}
export function decodesTextStrictly(bytes, encoding) {
    return decodeTextStrict(bytes, encoding) !== undefined;
}
export function undecodableTextSample(bytes, encoding) {
    let text = "";
    try {
        text = new TextDecoder(textDecoderLabel(encoding)).decode(bytes);
    }
    catch { /* Use the replacement marker below. */ }
    return text.includes("\uFFFD") ? text : `\uFFFD${text}`;
}
const charMaps = new Map();
function charMapForEncoding(encoding) {
    if (charMaps.has(encoding))
        return charMaps.get(encoding);
    let map;
    try {
        const decoder = new TextDecoder(textDecoderLabel(encoding), { fatal: true });
        map = new Map();
        const single = new Uint8Array(1);
        for (let byte = 0; byte <= 0xff; byte += 1) {
            single[0] = byte;
            try {
                const decoded = decoder.decode(single);
                if (decoded.length === 1 && !map.has(decoded))
                    map.set(decoded, [byte]);
            }
            catch { /* Not a valid single-byte sequence in this encoding. */ }
        }
        const dbcsName = DBCS_ENCODINGS[encoding];
        if (dbcsName) {
            const spec = DBCS_SPECS[dbcsName];
            const pair = new Uint8Array(2);
            for (const lead of spec.leads) {
                pair[0] = lead;
                for (const trail of spec.trails) {
                    pair[1] = trail;
                    try {
                        const decoded = decoder.decode(pair);
                        if (decoded.length === 1 && !map.has(decoded))
                            map.set(decoded, [lead, trail]);
                    }
                    catch { /* Invalid two-byte sequence. */ }
                }
            }
        }
    }
    catch {
        map = undefined;
    }
    charMaps.set(encoding, map);
    return map;
}
export function encodeTextStrict(text, encoding) {
    if (encoding === "UTF-8") {
        for (const character of text) {
            const codePoint = character.codePointAt(0);
            if (codePoint >= 0xd800 && codePoint <= 0xdfff)
                return undefined;
        }
        return Buffer.from(new TextEncoder().encode(text));
    }
    if (encoding === "ASCII") {
        return [...text].every((character) => character.codePointAt(0) < 0x80)
            ? Buffer.from(text, "ascii")
            : undefined;
    }
    if (encoding === "UTF-16LE" || encoding === "UTF-16BE") {
        for (let index = 0; index < text.length; index += 1) {
            const codeUnit = text.charCodeAt(index);
            if (codeUnit >= 0xd800 && codeUnit <= 0xdbff) {
                const low = text.charCodeAt(index + 1);
                if (!(low >= 0xdc00 && low <= 0xdfff))
                    return undefined;
                index += 1;
            }
            else if (codeUnit >= 0xdc00 && codeUnit <= 0xdfff) {
                return undefined;
            }
        }
        const bytes = Buffer.alloc(text.length * 2);
        for (let index = 0; index < text.length; index += 1) {
            const codeUnit = text.charCodeAt(index);
            if (encoding === "UTF-16LE")
                bytes.writeUInt16LE(codeUnit, index * 2);
            else
                bytes.writeUInt16BE(codeUnit, index * 2);
        }
        return bytes;
    }
    const map = charMapForEncoding(encoding);
    if (!map)
        return undefined;
    const output = [];
    for (const character of text) {
        const bytes = map.get(character);
        if (!bytes)
            return undefined;
        output.push(...bytes);
    }
    return Buffer.from(output);
}
const CPG_NAMES = {
    CP1250: "WINDOWS-1250",
    CP1251: "WINDOWS-1251",
    CP1252: "WINDOWS-1252",
    CP1253: "WINDOWS-1253",
    CP1254: "WINDOWS-1254",
    CP1255: "WINDOWS-1255",
    CP1256: "WINDOWS-1256",
    CP1258: "WINDOWS-1258",
};
const LDID_FOR_ENCODING = {
    CP437: 0x01,
    CP850: 0x02,
    CP1252: 0x03,
    MACINTOSH: 0x04,
    CP866: 0x26,
    CP936: 0x4d,
    CP949: 0x4e,
    CP950: 0x4f,
    CP874: 0x50,
    "ISO-8859-1": 0x57,
    CP1250: 0xc8,
    CP1251: 0xc9,
    CP1254: 0xca,
    CP1253: 0xcb,
    CP1257: 0xcc,
    CP1258: 0xcd,
};
export function buildRepairStagingWarnings(repair, issue, copyLabel) {
    const warnings = [];
    if (repair) {
        const fields = repair.fields.length > 0 ? repair.fields.join(", ") : "unknown fields";
        warnings.push(`Mojibake text was repaired in a temporary ${copyLabel} copy (${repair.count} value(s) in ${fields}`
            + `${repair.kind ? ` via ${repair.kind}` : ""}); source files are unchanged.`);
    }
    if (issue) {
        warnings.push(`${issue.message} Original values were kept unchanged; source files are unchanged.`);
    }
    return warnings;
}
export function mergeEncodingIssues(primary, fallback) {
    const fields = [...new Set([...(primary?.fields ?? []), ...fallback.fields])];
    const samples = [...(primary?.samples ?? [])];
    for (const sample of fallback.samples) {
        if (samples.length >= 8)
            break;
        samples.push(sample);
    }
    return {
        code: "garbled-text-blocked",
        ...(primary?.layer ? { layer: primary.layer } : {}),
        status: primary?.status === "irrecoverable" ? "irrecoverable" : fallback.status,
        fields,
        samples,
        message: primary ? `${primary.message} ${fallback.message}` : fallback.message,
    };
}
function dbfFieldName(descriptor, encoding, index) {
    const rawName = descriptor.subarray(0, 11);
    const terminator = rawName.indexOf(0);
    const nameBytes = rawName.subarray(0, terminator < 0 ? rawName.length : terminator);
    if (nameBytes.every((byte) => byte >= 0x20 && byte <= 0x7e))
        return nameBytes.toString("ascii");
    const decoded = decodeTextStrict(Buffer.from(nameBytes), encoding);
    if (decoded && decoded.trim().length > 0)
        return decoded.trim();
    return `field ${index + 1}`;
}
function parseDbf(bytes, encoding) {
    if (bytes.length < 33)
        return undefined;
    const recordCount = bytes.readUInt32LE(4);
    const headerLength = bytes.readUInt16LE(8);
    const recordLength = bytes.readUInt16LE(10);
    if (headerLength < 33 || headerLength > bytes.length || recordLength < 1)
        return undefined;
    const fields = [];
    let descriptorOffset = 32;
    let fieldOffset = 1;
    let foundTerminator = false;
    while (descriptorOffset < headerLength) {
        if (bytes[descriptorOffset] === 0x0d) {
            foundTerminator = true;
            break;
        }
        if (descriptorOffset + 32 > headerLength)
            return undefined;
        const type = String.fromCharCode(bytes[descriptorOffset + 11]);
        const length = bytes[descriptorOffset + 16];
        if (length < 1)
            return undefined;
        fields.push({
            index: fields.length,
            descriptorOffset,
            name: dbfFieldName(bytes.subarray(descriptorOffset, descriptorOffset + 32), encoding, fields.length),
            type,
            length,
            offset: fieldOffset,
        });
        fieldOffset += length;
        descriptorOffset += 32;
    }
    if (!foundTerminator || fieldOffset !== recordLength)
        return undefined;
    const dataEnd = headerLength + recordCount * recordLength;
    if (!Number.isSafeInteger(dataEnd) || dataEnd > bytes.length)
        return undefined;
    return {
        bytes,
        headerLength,
        recordLength,
        recordCount,
        fields,
        trailer: bytes.subarray(dataEnd),
    };
}
function cpgNameForEncoding(encoding) {
    return CPG_NAMES[encoding] ?? encoding;
}
function ldidForEncoding(encoding) {
    return LDID_FOR_ENCODING[encoding] ?? 0;
}
function trimmedFieldEnd(raw) {
    let end = raw.length;
    while (end > 0 && (raw[end - 1] === 0x20 || raw[end - 1] === 0x00))
        end -= 1;
    return end;
}
function encodeDbfDescriptorName(name, encoding, fallback, usedNames) {
    const encodeWithinLimit = (text) => {
        const output = [];
        for (const character of text) {
            const encoded = encodeTextStrict(character, encoding);
            if (!encoded)
                return undefined;
            if (output.length + encoded.length > 11)
                break;
            output.push(...encoded);
        }
        return output.length > 0 ? Buffer.from(output) : undefined;
    };
    let encodedName = encodeWithinLimit(name);
    if (!encodedName || usedNames.has(encodedName.toString("latin1").toLowerCase())) {
        encodedName = encodeWithinLimit(fallback) ?? Buffer.from(fallback.slice(0, 11), "ascii");
    }
    usedNames.add(encodedName.toString("latin1").toLowerCase());
    const descriptor = Buffer.alloc(11);
    encodedName.copy(descriptor, 0, 0, Math.min(encodedName.length, 11));
    return descriptor;
}
async function findCompanionFile(directory, baseName, suffix) {
    const entries = await readdir(directory, { withFileTypes: true });
    const expected = `${baseName.toLowerCase()}${suffix.toLowerCase()}`;
    const match = entries.find((entry) => entry.isFile() && entry.name.toLowerCase() === expected);
    return match ? path.join(directory, match.name) : undefined;
}
export async function stageRepairedShapefile(filePath, outputDirectory, encoding) {
    const sourceDirectory = path.dirname(path.resolve(filePath));
    const inputExtension = path.extname(filePath);
    const baseName = path.basename(filePath, inputExtension);
    let dbfPath;
    try {
        dbfPath = await findCompanionFile(sourceDirectory, baseName, ".dbf");
    }
    catch {
        return { path: filePath, warnings: [] };
    }
    if (!dbfPath)
        return { path: filePath, warnings: [] };
    const bytes = await readFile(dbfPath);
    const parsed = parseDbf(bytes, encoding);
    if (!parsed)
        return { path: filePath, warnings: [] };
    const characterFields = parsed.fields.filter((field) => field.type === "C");
    if (characterFields.length === 0)
        return { path: filePath, warnings: [] };
    const samples = [];
    const undecodable = [];
    const repairs = new Map();
    for (let row = 0; row < parsed.recordCount; row += 1) {
        const rowStart = parsed.headerLength + row * parsed.recordLength;
        if (bytes[rowStart] === 0x2a)
            continue;
        for (const field of characterFields) {
            const raw = bytes.subarray(rowStart + field.offset, rowStart + field.offset + field.length);
            const end = trimmedFieldEnd(raw);
            if (end === 0)
                continue;
            const rawText = raw.subarray(0, end);
            const text = decodeTextStrict(rawText, encoding);
            if (text === undefined) {
                // Keep scanning later rows, but do not turn a legacy malformed source
                // with no other findings into a staged copy.
                undecodable.push({ field: field.name, value: undecodableTextSample(rawText, encoding) });
                continue;
            }
            const finding = analyzeTextMojibake(text);
            if (finding.status === "repaired" && finding.repairedText !== undefined) {
                repairs.set(`${row}:${field.index}`, finding.repairedText);
                samples.push({ field: field.name, value: text });
            }
            else if (finding.status === "uncertain" || finding.status === "irrecoverable") {
                samples.push({ field: field.name, value: text });
            }
        }
    }
    if (samples.length > 0) {
        samples.push(...undecodable);
    }
    else if (undecodable.length > 0) {
        return { path: filePath, warnings: [] };
    }
    if (samples.length === 0)
        return { path: filePath, warnings: [] };
    const plan = planEncodingRepair(samples);
    if (!plan.repair) {
        // No lossless rewrite is needed for issue-only input, but a staged copy
        // with a matching .cpg keeps the report/accept contract identical to text staging.
        const staged = await copyStagedShapefile(sourceDirectory, baseName, inputExtension, outputDirectory, dbfPath);
        if (!staged)
            return { path: filePath, warnings: [] };
        await writeFile(await stagedCpgPath(outputDirectory, baseName), cpgNameForEncoding(encoding));
        return {
            path: staged,
            warnings: buildRepairStagingWarnings(undefined, plan.issue, "Shapefile DBF"),
            ...(plan.issue ? { issue: plan.issue } : {}),
        };
    }
    const sourceWidths = new Map();
    let sourceFits = true;
    for (const field of characterFields) {
        sourceWidths.set(field.index, field.length);
    }
    for (const [key, text] of repairs) {
        const fieldIndex = Number(key.slice(key.indexOf(":") + 1));
        const encoded = encodeTextStrict(text, encoding);
        if (!encoded) {
            sourceFits = false;
            break;
        }
        const nextWidth = Math.max(sourceWidths.get(fieldIndex) ?? 0, encoded.length);
        if (nextWidth > 254) {
            sourceFits = false;
            break;
        }
        sourceWidths.set(fieldIndex, nextWidth);
    }
    let newRecordLength = 1 + parsed.fields.reduce((total, field) => total + (field.type === "C" ? sourceWidths.get(field.index) ?? field.length : field.length), 0);
    if (newRecordLength > 65535)
        sourceFits = false;
    let targetEncoding = encoding;
    let widths = sourceWidths;
    if (!sourceFits) {
        targetEncoding = "UTF-8";
        widths = new Map();
        for (const field of characterFields)
            widths.set(field.index, field.length);
        let utf8Fits = true;
        for (let row = 0; row < parsed.recordCount && utf8Fits; row += 1) {
            const rowStart = parsed.headerLength + row * parsed.recordLength;
            if (bytes[rowStart] === 0x2a)
                continue;
            for (const field of characterFields) {
                const repaired = repairs.get(`${row}:${field.index}`);
                let text;
                if (repaired !== undefined) {
                    text = repaired;
                }
                else {
                    const raw = bytes.subarray(rowStart + field.offset, rowStart + field.offset + field.length);
                    const end = trimmedFieldEnd(raw);
                    if (end === 0)
                        continue;
                    const decoded = decodeTextStrict(raw.subarray(0, end), encoding);
                    if (decoded === undefined) {
                        utf8Fits = false;
                        break;
                    }
                    text = decoded;
                }
                const encoded = encodeTextStrict(text, targetEncoding);
                if (!encoded) {
                    utf8Fits = false;
                    break;
                }
                const nextWidth = Math.max(widths.get(field.index) ?? 0, encoded.length);
                if (nextWidth > 254) {
                    utf8Fits = false;
                    break;
                }
                widths.set(field.index, nextWidth);
            }
        }
        newRecordLength = 1 + parsed.fields.reduce((total, field) => total + (field.type === "C" ? widths.get(field.index) ?? field.length : field.length), 0);
        if (utf8Fits && newRecordLength > 65535)
            utf8Fits = false;
        if (!utf8Fits) {
            const repairSummary = plan.repair;
            const fallback = mergeEncodingIssues(plan.issue, {
                status: "uncertain",
                fields: repairSummary.fields,
                samples: repairSummary.samples.map((sample) => ({
                    ...(sample.field ? { field: sample.field } : {}),
                    before: sample.before,
                })),
                message: "Mojibake repair for Shapefile DBF cannot be written losslessly without truncation because a repaired field exceeds the DBF width or record-size limit. Original values were kept and no truncated copy was written; source files are unchanged.",
            });
            return {
                path: filePath,
                warnings: [`${fallback.message}`],
                issue: fallback,
            };
        }
    }
    const staged = await copyStagedShapefile(sourceDirectory, baseName, inputExtension, outputDirectory, dbfPath);
    if (!staged)
        return { path: filePath, warnings: [] };
    const header = Buffer.from(bytes.subarray(0, parsed.headerLength));
    header.writeUInt16LE(newRecordLength, 10);
    header[29] = ldidForEncoding(targetEncoding);
    if (targetEncoding !== encoding) {
        const usedNames = new Set();
        for (const field of parsed.fields) {
            const descriptor = bytes.subarray(field.descriptorOffset, field.descriptorOffset + 11);
            if (!descriptor.some((byte) => byte >= 0x80))
                usedNames.add(field.name.toLowerCase());
        }
        for (const field of parsed.fields) {
            const descriptor = bytes.subarray(field.descriptorOffset, field.descriptorOffset + 11);
            if (!descriptor.some((byte) => byte >= 0x80))
                continue;
            const encodedName = encodeDbfDescriptorName(field.name, targetEncoding, `field ${field.index + 1}`, usedNames);
            header.fill(0, field.descriptorOffset, field.descriptorOffset + 11);
            encodedName.copy(header, field.descriptorOffset);
        }
    }
    for (const field of characterFields) {
        const width = widths.get(field.index) ?? field.length;
        if (width !== field.length)
            header[field.descriptorOffset + 16] = width;
    }
    const records = [];
    for (let row = 0; row < parsed.recordCount; row += 1) {
        const rowStart = parsed.headerLength + row * parsed.recordLength;
        const originalRow = bytes.subarray(rowStart, rowStart + parsed.recordLength);
        const nextRow = Buffer.alloc(newRecordLength, 0x20);
        nextRow[0] = originalRow[0];
        let newOffset = 1;
        for (const field of parsed.fields) {
            const originalRaw = originalRow.subarray(field.offset, field.offset + field.length);
            const width = field.type === "C" ? widths.get(field.index) ?? field.length : field.length;
            if (field.type !== "C" || originalRow[0] === 0x2a) {
                nextRow.set(originalRaw, newOffset);
            }
            else {
                const repaired = repairs.get(`${row}:${field.index}`);
                if (targetEncoding === encoding && repaired === undefined) {
                    nextRow.set(originalRaw, newOffset);
                }
                else {
                    let text;
                    if (repaired !== undefined) {
                        text = repaired;
                    }
                    else {
                        const end = trimmedFieldEnd(originalRaw);
                        const decoded = end === 0 ? "" : decodeTextStrict(originalRaw.subarray(0, end), encoding);
                        if (decoded === undefined) {
                            throw new Error("The staged DBF field could not be decoded again.");
                        }
                        text = decoded;
                    }
                    const encoded = encodeTextStrict(text, targetEncoding);
                    if (!encoded || encoded.length > width) {
                        throw new Error("The staged DBF field could not be rewritten within the widened field width.");
                    }
                    nextRow.set(encoded, newOffset);
                }
            }
            newOffset += width;
        }
        records.push(nextRow);
    }
    const stagedDbfPath = path.join(outputDirectory, path.basename(dbfPath));
    await writeFile(stagedDbfPath, Buffer.concat([header, ...records, parsed.trailer]));
    await writeFile(await stagedCpgPath(outputDirectory, baseName), cpgNameForEncoding(targetEncoding));
    return {
        path: staged,
        warnings: buildRepairStagingWarnings(plan.repair, plan.issue, "Shapefile DBF"),
        ...(plan.repair ? { repair: plan.repair } : {}),
        ...(plan.issue ? { issue: plan.issue } : {}),
    };
}
async function stagedCpgPath(outputDirectory, baseName) {
    const entries = await readdir(outputDirectory);
    const existing = entries.find((entry) => entry.toLowerCase() === `${baseName.toLowerCase()}.cpg`);
    return path.join(outputDirectory, existing ?? `${baseName}.cpg`);
}
async function copyStagedShapefile(sourceDirectory, baseName, inputExtension, outputDirectory, dbfPath) {
    await mkdir(outputDirectory, { recursive: true });
    const entries = await readdir(sourceDirectory, { withFileTypes: true });
    const prefix = `${baseName.toLowerCase()}.`;
    const companions = entries.filter((entry) => entry.isFile() && entry.name.toLowerCase().startsWith(prefix));
    if (!companions.some((entry) => entry.name.toLowerCase() === `${baseName.toLowerCase()}${inputExtension.toLowerCase()}`)) {
        return undefined;
    }
    for (const entry of companions) {
        await copyFile(path.join(sourceDirectory, entry.name), path.join(outputDirectory, entry.name));
    }
    if (!companions.some((entry) => entry.name.toLowerCase() === path.basename(dbfPath).toLowerCase())) {
        return undefined;
    }
    return path.join(outputDirectory, `${baseName}${inputExtension}`);
}
//# sourceMappingURL=encoding-dbf.js.map