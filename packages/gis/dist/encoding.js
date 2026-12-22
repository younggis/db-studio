import chardet from "chardet";
import { createReadStream } from "node:fs";
import { copyFile, mkdtemp, open, readFile, readdir, rm, writeFile } from "node:fs/promises";
import os from "node:os";
import path from "node:path";
import { isTextStagingExtension, stageTextFormatInput } from "./encoding-staging.js";
import { stageRepairedShapefile } from "./encoding-dbf.js";
import { sampleMapInfoTabDatText, stageRepairedMapInfoTab } from "./encoding-tab.js";
import { loadGisNativeAddon, resolveGisEngineMode } from "./native.js";
import { analyzeTextMojibake, GisEncodingBlockedError, } from "./mojibake.js";
export function isVirtualZipPath(filePath) {
    return /^\/vsizip\//i.test(filePath);
}
function normalizeZipFilenameEncoding(value) {
    if (value === undefined || value.trim() === "")
        return undefined;
    const normalized = value.trim();
    if (normalized.length > 64 || !/^[A-Za-z0-9._-]+$/.test(normalized)) {
        throw new Error("ZIP filename encoding must be a GDAL/ICONV encoding name of at most 64 ASCII letters, digits, dots, underscores, or hyphens.");
    }
    return normalized;
}
const DBF_LDID_ENCODINGS = {
    0x01: "CP437", 0x02: "CP850", 0x03: "CP1252", 0x04: "MACINTOSH",
    0x08: "CP865", 0x09: "CP437", 0x0b: "CP437", 0x0d: "CP437", 0x0f: "CP437",
    0x10: "CP850", 0x11: "CP437", 0x12: "CP850", 0x13: "CP932", 0x14: "CP850",
    0x15: "CP437", 0x16: "CP850", 0x17: "CP865", 0x18: "CP437", 0x19: "CP437",
    0x1a: "CP850", 0x1b: "CP437", 0x1c: "CP863", 0x1d: "CP850", 0x1f: "CP852",
    0x22: "CP852", 0x23: "CP852", 0x24: "CP860", 0x25: "CP850", 0x26: "CP866",
    0x37: "CP850", 0x40: "CP852", 0x4d: "CP936", 0x4e: "CP949", 0x4f: "CP950",
    0x50: "CP874", 0x57: "ISO-8859-1", 0x58: "CP1252", 0x64: "CP852", 0x65: "CP866",
    0x66: "CP865", 0x67: "CP861", 0x68: "CP895", 0x69: "CP620", 0x6a: "CP737",
    0x6b: "CP857", 0x6c: "CP863", 0x78: "CP950", 0x79: "CP949", 0x7a: "CP936",
    0x7b: "CP932", 0x7c: "CP874", 0x7d: "CP1255", 0x7e: "CP1256", 0x86: "CP737",
    0x87: "CP852", 0x88: "CP857", 0x96: "CP10007", 0x97: "CP10006", 0x98: "CP10029",
    0xc8: "CP1250", 0xc9: "CP1251", 0xca: "CP1254", 0xcb: "CP1253", 0xcc: "CP1257",
    0xcd: "CP1258", 0xf0: "CP437", 0xf1: "CP850", 0xf2: "CP852", 0xf3: "CP860",
    0xf4: "CP863", 0xf5: "CP865", 0xf6: "CP866", 0xf7: "CP1257", 0xf8: "CP950",
    0xf9: "CP949", 0xfa: "CP936", 0xfb: "CP932", 0xfc: "CP874", 0xfd: "CP1255",
    0xfe: "CP1256",
};
const MAX_TEXT_ENCODING_SAMPLE_BYTES = 256 * 1024;
const ENCODING_ALIASES = {
    UTF8: "UTF-8", UTF8SIG: "UTF-8", 65001: "UTF-8",
    UTF16: "UTF-16", UTF16LE: "UTF-16LE", 1200: "UTF-16LE", UTF16BE: "UTF-16BE", 1201: "UTF-16BE",
    UTF32LE: "UTF-32LE", UTF32BE: "UTF-32BE",
    GBK: "CP936", CP936: "CP936", GB2312: "CP936", 936: "CP936",
    GB18030: "GB18030", 54936: "GB18030",
    BIG5: "CP950", CP950: "CP950", 950: "CP950",
    SHIFTJIS: "CP932", SJIS: "CP932", CP932: "CP932", 932: "CP932",
    EUCKR: "CP949", CP949: "CP949", 949: "CP949",
    WINDOWS1250: "CP1250", CP1250: "CP1250", 1250: "CP1250",
    WINDOWS1251: "CP1251", CP1251: "CP1251", 1251: "CP1251",
    WINDOWS1252: "CP1252", CP1252: "CP1252", 1252: "CP1252",
    WINDOWS1253: "CP1253", CP1253: "CP1253", 1253: "CP1253",
    WINDOWS1254: "CP1254", CP1254: "CP1254", 1254: "CP1254",
    WINDOWS1255: "CP1255", CP1255: "CP1255", 1255: "CP1255",
    WINDOWS1256: "CP1256", CP1256: "CP1256", 1256: "CP1256",
    WINDOWS1257: "CP1257", CP1257: "CP1257", 1257: "CP1257",
    WINDOWS1258: "CP1258", CP1258: "CP1258", 1258: "CP1258", MACROMAN: "MACINTOSH", MACINTOSH: "MACINTOSH",
    ISO88591: "ISO-8859-1", LATIN1: "ISO-8859-1", 28591: "ISO-8859-1",
    ISO88592: "ISO-8859-2", LATIN2: "ISO-8859-2", 28592: "ISO-8859-2",
    ISO88595: "ISO-8859-5", 28595: "ISO-8859-5",
    ISO88596: "ISO-8859-6", 28596: "ISO-8859-6",
    ISO88597: "ISO-8859-7", 28597: "ISO-8859-7",
    ISO88598: "ISO-8859-8", 28598: "ISO-8859-8",
    ISO88599: "ISO-8859-9", 28599: "ISO-8859-9",
    ASCII: "ASCII", USASCII: "ASCII",
};
const GDAL_ENCODING_NAMES = {
    CP1250: "WINDOWS-1250",
    CP1251: "WINDOWS-1251",
    CP1252: "WINDOWS-1252",
    CP1253: "WINDOWS-1253",
    CP1254: "WINDOWS-1254",
    CP1255: "WINDOWS-1255",
    CP1256: "WINDOWS-1256",
    CP1258: "WINDOWS-1258",
};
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
    "UTF-16": "utf-16le", "UTF-16LE": "utf-16le", "UTF-16BE": "utf-16be", "UTF-32LE": "utf-32le",
    "UTF-32BE": "utf-32be", GB18030: "gb18030",
    ASCII: "windows-1252",
};
const MAPINFO_CHARSETS = {
    "UTF-8": "UTF-8", CP936: "WindowsSimpChinese", CP950: "WindowsTradChinese",
    CP1252: "WindowsLatin1", "ISO-8859-1": "WindowsLatin1", CP1250: "WindowsLatin2", "ISO-8859-2": "WindowsLatin2",
    CP1251: "WindowsCyrillic", CP1253: "WindowsGreek", CP1254: "WindowsTurkish", CP1255: "WindowsHebrew",
    CP1256: "WindowsArabic", CP1257: "WindowsBalticRim", CP1258: "WindowsVietnamese", CP874: "WindowsThai",
};
const MAPINFO_NEUTRAL_SAMPLE_BYTES = 64 * 1024;
const MAPINFO_DAT_HEADER_BYTES = 32;
const MAPINFO_SUPPORTED_ENCODINGS = new Set(Object.keys(MAPINFO_CHARSETS));
// Formats whose attributes are Unicode or whose driver manages encoding
// internally. Without a metadata result these layers would be treated as
// "unknown" and previewAttributes would return an empty sample.
const SELF_DESCRIBING_VECTOR_EXTENSIONS = new Set([
    ".sqlite", ".db", ".gdb", ".fgb", ".parquet", ".arrow", ".feather", ".gml", ".gpx", ".osm",
    ".mvt", ".geojsonl", ".geojsons", ".topojson", ".kmz", ".vrt", ".ods", ".xlsx", ".xlsm",
    ".xls", ".dwg", ".pdf", ".e00", ".sxf", ".vfk", ".jml",
]);
export function normalizeTextEncoding(value) {
    const trimmed = value.trim().replace(/^['"]|['"]$/g, "");
    if (!trimmed)
        throw new Error("Source encoding cannot be empty.");
    const key = trimmed.toUpperCase().replace(/[^A-Z0-9]/g, "");
    const normalized = ENCODING_ALIASES[key] ?? ENCODING_ALIASES[trimmed.toUpperCase()] ?? trimmed.toUpperCase();
    const decoder = DECODER_LABELS[normalized] ?? normalized;
    if (DECODER_LABELS[normalized])
        return normalized;
    try {
        new TextDecoder(decoder);
    }
    catch {
        throw new Error(`Unsupported text encoding: ${value}`);
    }
    return normalized;
}
function textDecoderLabel(encoding) {
    return DECODER_LABELS[encoding] ?? encoding;
}
async function isFileValidEncoding(filePath, encoding) {
    const decoder = new TextDecoder(textDecoderLabel(encoding), { fatal: true });
    try {
        for await (const chunk of createReadStream(filePath)) {
            decoder.decode(chunk, { stream: true });
        }
        decoder.decode();
        return true;
    }
    catch (error) {
        if (error instanceof TypeError)
            return false;
        throw error;
    }
}
export function toGdalEncodingName(value) {
    const normalized = normalizeTextEncoding(value);
    return GDAL_ENCODING_NAMES[normalized] ?? normalized;
}
export async function detectGisEncoding(filePath, userOverride) {
    const automatic = isVirtualZipPath(filePath)
        ? encodingResult("unknown", undefined, null, userOverride?.trim()
            ? []
            : ["Source text encoding cannot be inspected directly inside a GDAL virtual ZIP path; specify --source-encoding when the layer has text fields."])
        : await detectDeclaredOrHeuristicEncoding(filePath);
    if (userOverride === undefined || userOverride.trim() === "")
        return automatic;
    const normalized = normalizeTextEncoding(userOverride);
    const extension = path.extname(filePath).toLowerCase();
    const supportsTextTranscoding = extension === ".geojson" || extension === ".json" || extension === ".csv";
    if (isVirtualZipPath(filePath) && supportsTextTranscoding && normalized !== "UTF-8") {
        throw new Error("A non-UTF-8 source encoding override cannot be transcoded from a GDAL virtual ZIP path; extract the member first or use UTF-8.");
    }
    if (extension === ".pbf") {
        if (normalized !== "UTF-8") {
            throw new Error("PBF input accepts only UTF-8 as an explicit source encoding.");
        }
        return {
            detectedEncoding: normalized,
            source: "user",
            confidence: 1,
            warnings: [...automatic.warnings, "Source encoding was explicitly set to UTF-8; verify the attribute preview before importing."],
        };
    }
    if (extension !== ".shp" && extension !== ".tab" && !supportsTextTranscoding &&
        (!automatic.declaredEncoding || normalizeTextEncoding(automatic.declaredEncoding) !== normalized)) {
        throw new Error(`${extension || "This"} format manages its text encoding internally and does not support a ${normalized} override.`);
    }
    return {
        ...(automatic.declaredEncoding ? { declaredEncoding: automatic.declaredEncoding } : {}),
        detectedEncoding: normalized,
        source: "user",
        confidence: 1,
        warnings: [
            ...automatic.warnings,
            "Source encoding was explicitly set to " + normalized + "; verify the attribute preview before importing.",
            ...(supportsTextTranscoding && normalized !== "UTF-8"
                ? [`The ${extension === ".csv" ? "CSV" : "JSON"} source will be transcoded into a UTF-8 temporary copy; the original file will not be changed.`]
                : []),
        ],
    };
}
export function effectiveSourceEncoding(result) {
    if (result.source === "metadata" || result.source === "format")
        return result.declaredEncoding;
    if (result.source === "heuristic" || result.source === "ascii-compatible")
        return result.detectedEncoding;
    if (result.source === "user")
        return result.detectedEncoding ?? result.declaredEncoding;
    return undefined;
}
export function encodingForGisDriver(driverShortName, result) {
    if (driverShortName.toLocaleUpperCase("en-US") !== "MVT" || result.source !== "unknown")
        return result;
    return encodingResult("format", "UTF-8", 1);
}
export async function prepareGisInput(filePath, encoding, baseEnvironment, zipFilenameEncoding, replaceIncompleteUtf8Tails = false, options = {}) {
    const extension = path.extname(filePath).toLowerCase();
    const normalized = encoding ? normalizeTextEncoding(encoding) : undefined;
    const normalizedZipEncoding = normalizeZipFilenameEncoding(zipFilenameEncoding);
    const env = normalizedZipEncoding
        ? { ...baseEnvironment, CPL_ZIP_ENCODING: normalizedZipEncoding }
        : baseEnvironment;
    if (replaceIncompleteUtf8Tails) {
        if (isVirtualZipPath(filePath)) {
            throw new Error("Incomplete UTF-8 tail replacement is available only for standalone Shapefile files, not virtual ZIP paths.");
        }
        if (extension !== ".shp") {
            throw new Error("Incomplete UTF-8 tail replacement is available only for standalone Shapefile input.");
        }
        if (normalized !== "UTF-8") {
            throw new Error("Choose UTF-8 explicitly before replacing incomplete UTF-8 tails in a Shapefile.");
        }
    }
    if (isVirtualZipPath(filePath)) {
        if (normalized && ![".shp", ".tab"].includes(extension) && normalized !== "UTF-8") {
            throw new Error(`The ${extension || "source"} format cannot apply a ${normalized} override directly inside a GDAL virtual ZIP path.`);
        }
        return {
            path: filePath,
            env,
            ...([".shp", ".tab"].includes(extension) && normalized
                ? { openOptions: [`ENCODING=${toGdalEncodingName(normalized)}`] }
                : {}),
            ...(extension === ".shp" && normalized === "UTF-8"
                ? { warnings: ["A Shapefile inside a GDAL virtual ZIP path is read directly; invalid DBF field-name descriptors cannot be rewritten in a temporary copy."] }
                : {}),
            cleanup: async () => undefined,
        };
    }
    if (extension === ".shp") {
        const shapefileEnvironment = { ...env };
        delete shapefileEnvironment.SHAPE_ENCODING;
        let repairedCopy;
        let repairStaged;
        let repairWarnings = [];
        let repairSummary;
        let repairIssue;
        let fieldNameCopy;
        try {
            repairedCopy = replaceIncompleteUtf8Tails
                ? await stageShapefileWithIncompleteUtf8Tails(filePath)
                : undefined;
            const repairSourcePath = repairedCopy?.path ?? filePath;
            if (normalized) {
                const outputDirectory = await mkdtemp(path.join(os.tmpdir(), "dbstudio-gis-dbf-"));
                let stagedResult;
                try {
                    stagedResult = await stageRepairedShapefile(repairSourcePath, outputDirectory, normalized);
                }
                catch (error) {
                    await rm(outputDirectory, { recursive: true, force: true });
                    throw error;
                }
                const stagedChanged = stagedResult.path !== repairSourcePath;
                if (!stagedChanged)
                    await rm(outputDirectory, { recursive: true, force: true });
                repairWarnings = stagedResult.warnings;
                repairSummary = stagedResult.repair;
                repairIssue = stagedResult.issue;
                if (stagedResult.issue && !options.acceptGarbledText && !options.reportOnly) {
                    if (stagedChanged)
                        await rm(outputDirectory, { recursive: true, force: true });
                    throw new GisEncodingBlockedError(stagedResult.issue);
                }
                if (stagedChanged) {
                    repairStaged = {
                        path: stagedResult.path,
                        cleanup: async () => rm(outputDirectory, { recursive: true, force: true }),
                    };
                }
            }
            const fieldNameSourcePath = repairStaged?.path ?? repairedCopy?.path ?? filePath;
            fieldNameCopy = normalized === "UTF-8"
                ? await stageShapefileWithSafeFieldNames(fieldNameSourcePath)
                : undefined;
        }
        catch (error) {
            await fieldNameCopy?.cleanup();
            await repairStaged?.cleanup();
            await repairedCopy?.cleanup();
            throw error;
        }
        const aliasSummary = fieldNameCopy?.aliases.slice(0, 8).map((field) => `${field.column}→${field.name}`).join(", ");
        const omittedAliases = Math.max(0, (fieldNameCopy?.aliases.length ?? 0) - 8);
        const warnings = [
            ...(repairedCopy ? [repairedCopy.warning] : []),
            ...repairWarnings,
            ...(fieldNameCopy ? [`Invalid UTF-8 DBF field-name descriptors were replaced in a temporary copy (${aliasSummary}${omittedAliases > 0 ? `, and ${omittedAliases} more` : ""}); source files are unchanged.`] : []),
        ];
        let openEncoding = normalized;
        if (repairStaged) {
            const cpgPath = await findCompanion(repairStaged.path, ".cpg");
            if (cpgPath) {
                try {
                    const cpg = (await readFile(cpgPath, "utf8")).replace(/^\uFEFF/, "").trim().split(/[\r\n;]/, 1)[0]?.trim();
                    if (cpg)
                        openEncoding = normalizeTextEncoding(cpg);
                }
                catch { /* Keep the selected encoding when the staged .cpg cannot be read. */ }
            }
        }
        return {
            path: fieldNameCopy?.path ?? repairStaged?.path ?? repairedCopy?.path ?? filePath,
            env: shapefileEnvironment,
            ...(openEncoding ? { openOptions: [`ENCODING=${toGdalEncodingName(openEncoding)}`] } : {}),
            ...(warnings.length ? { warnings } : {}),
            ...(repairSummary ? { repair: repairSummary } : {}),
            ...(repairIssue ? { encodingIssue: repairIssue } : {}),
            cleanup: async () => {
                await fieldNameCopy?.cleanup();
                await repairStaged?.cleanup();
                await repairedCopy?.cleanup();
            },
        };
    }
    if (!encoding && extension !== ".tab")
        return { path: filePath, env, cleanup: async () => undefined };
    if (normalized && isTextStagingExtension(extension)) {
        const layer = options.layers?.length === 1 ? options.layers[0] : undefined;
        const staged = await stageTextFormatInput(filePath, extension, {
            decoderLabel: textDecoderLabel(normalized),
            encodingName: normalized,
            ...(layer ? { layer } : {}),
        });
        if (staged.issue && !options.acceptGarbledText && !options.reportOnly) {
            await staged.cleanup();
            throw new GisEncodingBlockedError(staged.issue);
        }
        return {
            path: staged.path,
            env,
            ...(staged.warnings.length ? { warnings: staged.warnings } : {}),
            ...(staged.repair ? { repair: staged.repair } : {}),
            ...(staged.issue ? { encodingIssue: staged.issue } : {}),
            cleanup: staged.cleanup,
        };
    }
    if (extension === ".tab") {
        const charset = normalized ? MAPINFO_CHARSETS[normalized] : undefined;
        if (normalized && !charset)
            throw new Error(`MapInfo TAB cannot apply the ${normalized} encoding override. Choose UTF-8, GBK/CP936, Big5/CP950, or a supported Windows/ISO-8859 charset.`);
        const directory = await mkdtemp(path.join(os.tmpdir(), "dbstudio-gis-tab-"));
        let staged;
        try {
            staged = await stageRepairedMapInfoTab(filePath, directory, normalized);
        }
        catch (error) {
            await rm(directory, { recursive: true, force: true });
            throw error;
        }
        const isStaged = staged.path !== filePath;
        if (!isStaged)
            await rm(directory, { recursive: true, force: true });
        if (staged.issue && !options.acceptGarbledText && !options.reportOnly) {
            if (isStaged)
                await rm(directory, { recursive: true, force: true });
            throw new GisEncodingBlockedError(staged.issue);
        }
        return {
            path: staged.path,
            env,
            ...(staged.warnings.length ? { warnings: staged.warnings } : {}),
            ...(staged.repair ? { repair: staged.repair } : {}),
            ...(staged.issue ? { encodingIssue: staged.issue } : {}),
            cleanup: isStaged ? async () => rm(directory, { recursive: true, force: true }) : async () => undefined,
        };
    }
    if ([".geojson", ".json", ".kml", ".mif", ".gpkg", ...SELF_DESCRIBING_VECTOR_EXTENSIONS].includes(extension)) {
        return { path: filePath, env, cleanup: async () => undefined };
    }
    if (normalized !== "UTF-8") {
        throw new Error(`The ${extension || "source"} format manages text encoding internally and does not support a ${normalized} override.`);
    }
    return { path: filePath, env, cleanup: async () => undefined };
}
function encodingResult(source, encoding, confidence, warnings = []) {
    return {
        ...(encoding ? source === "metadata" || source === "format" ? { declaredEncoding: encoding } : { detectedEncoding: encoding } : {}),
        source,
        confidence,
        warnings,
    };
}
function mapInfoEncodingCandidate(value) {
    try {
        const normalized = normalizeTextEncoding(value);
        // GB18030 is a superset of GBK; MapInfo's WindowsSimpChinese is the closest match.
        if (normalized === "GB18030")
            return "CP936";
        return MAPINFO_SUPPORTED_ENCODINGS.has(normalized) ? normalized : undefined;
    }
    catch {
        return undefined;
    }
}
function decodesStrictly(bytes, encoding) {
    try {
        new TextDecoder(textDecoderLabel(encoding), { fatal: true }).decode(bytes);
        return true;
    }
    catch {
        return false;
    }
}
const COMMON_CJK_CHARS = new Set("的一是在不了有和人这中大为上个国我以要他时来用们生到作地于出就分对成会可主发年动同工也能下过子说产种面而方后多定行学法所民得经十三之进着等部度家电力里如水化高自二理起小物现实加量都两体制机当使点从业本去把性好应开它合还因由其些然前外天政四日那社义事平形相全表间样与关各重新线内数正心反你明看原又么利比或但质气第向道命此变条只没结解问意建月公无系军很情者最立代想已通并提直题党程展五果料象员革位入常文总次品式活设及管特件长求老头基资边流路级少图山统接知较将组见计别她手角期根论运农指几九区强放决西被干做必战先回则任取据处队南给色光门即保治北造百规热领七海口东导器压志世金增争济阶油思术极交受联什认六共权收证改清己美再采转更单风切打白教速花带安场身车例真务具万每目至达走积示议声报斗完类八离华名确才科张信马节话米整空元况今集温传土许步群广石记需段研界拉林律叫且究观越织装影算低持音众书布复容儿须际商非验连断深难近矿千周委素技备半办青省列习响约支般史感劳便团往酸历市克何除消构府称太准精值号率族维划选标写存候毛亲快效斯院查江型眼王按格养易置派层片始却专状育厂京识适属圆包火住调满县局照参红细引听该铁价严龙飞川村镇乡街桥湖公园风景名胜坝州藏羌彝"
    + "臺臺灣縣區鎮鄉號國東門長開關萬廣華龍飛車馬風雲電點線圖體學機發經實無義動點產種進著過這為時來們與關條結問建軍變總級統處給導壓濟術聯權證單場車務萬達積議聲報類離確張節話傳許廣記研織裝眾書復須際驗斷礦備辦響歷構稱準維劃標寫親院查養置層專廠識適圓調滿縣照參紅細聽鐵價嚴橋園景勝");
function decodedTextScore(bytes, encoding) {
    const sample = decodeStrictTextSample(bytes, encoding)?.bytes ?? bytes;
    const text = new TextDecoder(textDecoderLabel(encoding)).decode(sample);
    let score = 0;
    let consecutiveAccented = 0;
    for (const character of text) {
        const code = character.codePointAt(0);
        if (code === 0xfffd) {
            score -= 8;
            consecutiveAccented = 0;
            continue;
        }
        const isCjk = (code >= 0x4e00 && code <= 0x9fff)
            || (code >= 0x3400 && code <= 0x4dbf)
            || (code >= 0x3040 && code <= 0x30ff)
            || (code >= 0xac00 && code <= 0xd7a3)
            || (code >= 0x3000 && code <= 0x303f)
            || (code >= 0xff01 && code <= 0xff60);
        const isLatinExtended = code >= 0x00c0 && code <= 0x024f;
        const isOtherScript = code >= 0x0370 && code <= 0x04ff;
        if (isCjk) {
            // CJK characters consume 2-3 bytes per code point; reward common CJK
            // characters heavily so real GBK/Big5/UTF-8 text decisively outscores
            // obscure cross-decoded CJK mojibake or single-byte Latin mojibake.
            score += COMMON_CJK_CHARS.has(character) ? 9 : 4;
            consecutiveAccented = 0;
        }
        else if (isLatinExtended) {
            consecutiveAccented += 1;
            // Back-to-back accented Latin letters (e.g. "ËÄ") are a strong mojibake signal.
            score += consecutiveAccented >= 2 ? -2 : 1;
        }
        else if (isOtherScript) {
            score += 2;
            consecutiveAccented = 0;
        }
        else if (/[A-Za-z0-9 .,:;_\\/()\-]/.test(character)) {
            score += 1;
            consecutiveAccented = 0;
        }
        else if (code >= 0x0080 && code <= 0x00bf) {
            // Latin-1 symbols/modifiers (´ ¨ µ ¤ § etc.) frequently appear when GBK is misread as Latin.
            score -= 2;
            consecutiveAccented = 0;
        }
        else {
            consecutiveAccented = 0;
        }
    }
    if (encoding === "UTF-8" && decodesStrictly(sample, "UTF-8")) {
        score += 10;
    }
    return score;
}
const CONTENT_ENCODING_CANDIDATES = [
    "UTF-8", "CP936", "GB18030", "CP950", "CP932", "CP949",
    "CP1252", "ISO-8859-1", "CP1250", "CP1251", "CP1253", "CP1254",
    "CP1255", "CP1256", "CP1257", "CP1258", "CP874",
    "CP437", "CP850", "CP852", "CP866", "MACINTOSH",
];
const CSV_CONTENT_ENCODING_CANDIDATES = [
    "UTF-8", "GB18030", "CP936", "CP950", "CP932", "CP949",
    "CP1252", "ISO-8859-1", "CP1250", "CP1251", "CP1253", "CP1254",
    "CP1255", "CP1256", "CP1257", "CP1258", "CP874",
];
const MAPINFO_CONTENT_ENCODING_CANDIDATES = [
    "UTF-8", "CP936", "CP950", "CP1252", "ISO-8859-1", "CP1250", "ISO-8859-2",
    "CP1251", "CP1253", "CP1254", "CP1255", "CP1256", "CP1257", "CP1258", "CP874",
];
function decodeStrictText(bytes, encoding) {
    if (encoding === "ASCII") {
        return bytes.every((byte) => byte < 0x80) ? bytes.toString("ascii") : undefined;
    }
    try {
        return new TextDecoder(textDecoderLabel(encoding), { fatal: true }).decode(bytes);
    }
    catch {
        return undefined;
    }
}
// Bounded samples can end in the middle of a multibyte character. Drop up to
// three trailing bytes (the longest encoded character is 4 bytes) so a sample
// cut at a read cap is not mistaken for conflicting encoding content.
function decodeStrictTextSample(bytes, encoding) {
    for (let trim = 0; trim <= 3 && trim < bytes.length; trim += 1) {
        const sample = bytes.subarray(0, bytes.length - trim);
        const text = decodeStrictText(sample, encoding);
        if (text !== undefined)
            return { bytes: sample, text };
    }
    return undefined;
}
function selectContentEncoding(bytes, options = {}) {
    if (bytes.length === 0 || !bytes.some((byte) => byte >= 0x80))
        return undefined;
    const candidates = [];
    for (const raw of options.candidates ?? CONTENT_ENCODING_CANDIDATES) {
        try {
            const encoding = normalizeTextEncoding(raw);
            if (!candidates.includes(encoding))
                candidates.push(encoding);
        }
        catch { /* Ignore unsupported candidate labels. */ }
    }
    const seenText = new Set();
    const scored = [];
    candidates.forEach((encoding, order) => {
        const decodedSample = decodeStrictTextSample(bytes, encoding);
        if (decodedSample === undefined)
            return;
        const decoded = decodedSample.text;
        if (decoded.includes("\uFFFD"))
            return;
        // Equivalently decoding candidates (for example CP936 and GB18030 on GBK
        // bytes) are collapsed to the first preference in the candidate ordering.
        if (seenText.has(decoded))
            return;
        seenText.add(decoded);
        scored.push({ encoding, score: decodedTextScore(decodedSample.bytes, encoding), order });
    });
    scored.sort((left, right) => right.score - left.score || left.order - right.order);
    const best = scored[0];
    if (!best)
        return undefined;
    const margin = best.score - (scored[1]?.score ?? 0);
    if (best.score < (options.minScore ?? 20) || margin < (options.minMargin ?? 10))
        return undefined;
    const confidence = Math.round(Math.min(0.99, Math.max(0.8, 0.85 + Math.min(0.13, margin / 100))) * 100) / 100;
    return { encoding: best.encoding, confidence, score: best.score, margin };
}
function inspectDeclaredEncodingContent(sample, declaredEncoding, contentLabel, plural = true) {
    const decodedSample = decodeStrictTextSample(sample, declaredEncoding);
    if (decodedSample === undefined) {
        return {
            strictDecodable: false,
            garbled: false,
            reason: `${contentLabel} ${plural ? "are" : "is"} not valid ${declaredEncoding}`,
        };
    }
    const finding = analyzeTextMojibake(decodedSample.text);
    if (finding.status !== "clean" || finding.repairedText !== undefined) {
        return {
            strictDecodable: true,
            garbled: true,
            reason: `${contentLabel} ${plural ? "appear" : "appears"} garbled after decoding as ${declaredEncoding} (${finding.kind ?? finding.status})`,
        };
    }
    return { strictDecodable: true, garbled: false };
}
function conflictReselectionWarning(declaration, check, selection) {
    return `${declaration}, but ${check.reason}; the declaration conflicts with the content. Auto-selected ${selection.encoding} from the content sample (confidence ${Math.round(selection.confidence * 100)}%); verify the attribute preview before importing.`;
}
function trimDbfFieldSample(field) {
    let end = field.length;
    while (end > 0 && (field[end - 1] === 0x20 || field[end - 1] === 0x00))
        end -= 1;
    return field.subarray(0, end);
}
function joinDbfSampleFields(fields) {
    const parts = fields
        .map(trimDbfFieldSample)
        .filter((field) => field.length > 0);
    return Buffer.concat(parts.flatMap((field) => [field, Buffer.from(" ", "ascii")]));
}
// Real .DAT files begin with a fixed 32-byte binary header. Detect it from
// its binary/NUL prefix so synthetic headerless fixtures still scan as text.
function mapInfoDatSampleStart(bytes) {
    if (bytes.length <= MAPINFO_DAT_HEADER_BYTES)
        return 0;
    const header = bytes.subarray(0, MAPINFO_DAT_HEADER_BYTES);
    const firstNul = header.indexOf(0);
    const hasBinaryBytes = header.some((byte) => (byte < 0x20 && byte !== 0) || byte === 0x7f);
    return hasBinaryBytes || firstNul === 0 || firstNul === 1 ? MAPINFO_DAT_HEADER_BYTES : 0;
}
// MapInfo `Neutral` means "do not translate", so the TAB header field names may
// contain raw (and sometimes damaged) DBCS bytes. The .DAT header repeats the
// field names in the source encoding and its values are plain text records, so
// those NUL-terminated runs are a much better encoding sample than the header.
async function mapInfoTextSample(filePath, header) {
    if (path.extname(filePath).toLowerCase() === ".mif") {
        return readHeaderBytes(filePath, MAPINFO_NEUTRAL_SAMPLE_BYTES);
    }
    const companion = await findCompanion(filePath, ".dat");
    if (companion) {
        const bytes = await readHeaderBytes(companion, MAPINFO_NEUTRAL_SAMPLE_BYTES);
        if (path.extname(filePath).toLowerCase() === ".tab") {
            const structured = sampleMapInfoTabDatText(bytes, header);
            if (structured !== undefined)
                return structured;
        }
        const runs = [];
        // Use only complete NUL-terminated text runs inside the bounded read,
        // excluding the binary .DAT header. A run cut by the read cap (or by an
        // unterminated EOF) may end mid-character or include binary record bytes.
        let start = mapInfoDatSampleStart(bytes);
        for (let index = start; index < bytes.length; index += 1) {
            if (bytes[index] !== 0)
                continue;
            const run = bytes.subarray(start, index);
            start = index + 1;
            if (run.length < 2 || run.some((byte) => byte < 0x20 || byte === 0x7f))
                continue;
            runs.push(Buffer.concat([run, Buffer.from(" ", "ascii")]));
        }
        return runs.length > 0 ? Buffer.concat(runs) : Buffer.alloc(0);
    }
    const bytes = header.subarray(0, MAPINFO_NEUTRAL_SAMPLE_BYTES);
    const runs = [];
    let start = 0;
    for (let index = 0; index <= bytes.length; index += 1) {
        if (index !== bytes.length && bytes[index] !== 0)
            continue;
        const run = bytes.subarray(start, index);
        start = index + 1;
        if (run.length < 2 || run.some((byte) => byte < 0x20 || byte === 0x7f))
            continue;
        runs.push(Buffer.concat([run, Buffer.from(" ", "ascii")]));
    }
    return runs.length > 0 ? Buffer.concat(runs) : Buffer.alloc(0);
}
async function detectMapInfoNeutralEncoding(filePath, header) {
    const sample = await mapInfoTextSample(filePath, header);
    if (sample.length === 0 || !sample.some((byte) => byte >= 0x80)) {
        return encodingResult("unknown", undefined, null, [
            "MapInfo declares Charset \"Neutral\" and its attribute sample has no non-ASCII text. Specify the source encoding manually if the attribute preview is incorrect.",
        ]);
    }
    const candidates = chardet.analyse(sample)
        .map((item) => ({ encoding: mapInfoEncodingCandidate(item.name), confidence: Math.max(0, Math.min(1, item.confidence / 100)) }))
        .filter((item) => item.encoding !== undefined && item.encoding !== "ASCII")
        .reduce((unique, item) => {
        const existing = unique.find((candidate) => candidate.encoding === item.encoding);
        if (existing)
            existing.confidence = Math.max(existing.confidence, item.confidence);
        else
            unique.push(item);
        return unique;
    }, [])
        .sort((left, right) => right.confidence - left.confidence);
    const nextConfidenceOf = (encoding) => candidates.find((candidate) => candidate.encoding !== encoding)?.confidence ?? 0;
    const leading = candidates[0];
    let selected = leading;
    if (!leading || leading.confidence < 0.75 || leading.confidence - nextConfidenceOf(leading.encoding) < 0.25) {
        // Binary record headers inside the .DAT sample make strict decoding
        // unreliable, and chardet frequently omits CP936/UTF-8 on short CJK runs.
        // Seed common MapInfo CJK/UTF-8 encodings and pick the highest-scoring decode.
        const pool = [...candidates];
        for (const fallbackEncoding of ["UTF-8", "CP936", "CP950", "CP932", "CP949"]) {
            if (!pool.some((item) => item.encoding === fallbackEncoding)) {
                pool.push({ encoding: fallbackEncoding, confidence: 0.5 });
            }
        }
        const scored = pool
            .map((candidate) => ({ ...candidate, score: decodedTextScore(sample, candidate.encoding) }))
            .sort((left, right) => right.score - left.score);
        selected = scored[0];
        if (scored[0].score < 20 || scored[0].score - (scored[1]?.score ?? 0) < 10) {
            return encodingResult("unknown", undefined, null, [
                "MapInfo declares Charset \"Neutral\" and its attribute sample does not identify a MapInfo-compatible encoding reliably. Specify the source encoding manually.",
            ]);
        }
    }
    return encodingResult("heuristic", selected.encoding, selected.confidence, [
        `${selected.encoding} was inferred from MapInfo attribute samples because the TAB declares Charset "Neutral"; verify the attribute preview before importing.`,
    ]);
}
async function detectDeclaredOrHeuristicEncoding(filePath) {
    const extension = path.extname(filePath).toLowerCase();
    if (extension === ".shp") {
        const cpgPath = await findCompanion(filePath, ".cpg");
        if (cpgPath) {
            try {
                const cpg = (await readFile(cpgPath, "utf8")).replace(/^\uFEFF/, "").trim().split(/[\r\n;]/, 1)[0]?.trim();
                if (cpg) {
                    try {
                        const declaredEncoding = normalizeTextEncoding(cpg);
                        const warnings = [];
                        const declaration = `The Shapefile .cpg declares ${declaredEncoding}`;
                        const dbfPath = await findCompanion(filePath, ".dbf");
                        if (dbfPath) {
                            const ldid = await readDbfLdid(dbfPath);
                            const ldidEncoding = ldid === undefined || ldid === 0 ? undefined : DBF_LDID_ENCODINGS[ldid];
                            if (ldidEncoding && normalizeTextEncoding(ldidEncoding) !== declaredEncoding) {
                                warnings.push(`The Shapefile .cpg declares ${declaredEncoding}, but DBF LDID declares ${ldidEncoding}; .cpg takes precedence, so verify the attribute preview.`);
                            }
                            const sample = await readDbfCharacterSample(dbfPath);
                            if (sample.fields.length > 0 && declaredEncoding === "UTF-8" && isDbfSampleDecodable(sample.fields, declaredEncoding)) {
                                const invalidField = await findInvalidDbfUtf8Field(filePath);
                                if (invalidField) {
                                    return {
                                        declaredEncoding,
                                        source: "unknown",
                                        confidence: null,
                                        warnings: [`The Shapefile .cpg declares UTF-8, but DBF record ${invalidField.recordNumber}, field ${invalidField.fieldName}, contains invalid UTF-8 bytes. Specify the source encoding manually and verify the attribute preview.`],
                                    };
                                }
                            }
                            if (sample.fields.length > 0 && sample.hasNonAscii) {
                                const sampleBytes = joinDbfSampleFields(sample.fields);
                                const check = inspectDeclaredEncodingContent(sampleBytes, declaredEncoding, "sampled DBF character fields");
                                if (!check.strictDecodable || check.garbled) {
                                    const selection = selectContentEncoding(sampleBytes, {
                                        candidates: [declaredEncoding, ...CONTENT_ENCODING_CANDIDATES],
                                    });
                                    if (selection && selection.encoding !== declaredEncoding) {
                                        warnings.push(conflictReselectionWarning(declaration, check, selection));
                                        return {
                                            declaredEncoding,
                                            detectedEncoding: selection.encoding,
                                            source: "heuristic",
                                            confidence: selection.confidence,
                                            warnings,
                                        };
                                    }
                                    if (check.strictDecodable) {
                                        warnings.push(`${declaration}, but ${check.reason}; no other encoding scored significantly better, so verify the attribute preview.`);
                                        return encodingResult("metadata", declaredEncoding, 1, warnings);
                                    }
                                    return {
                                        declaredEncoding,
                                        source: "unknown",
                                        confidence: null,
                                        warnings: [
                                            ...warnings,
                                            `${declaration}, but ${check.reason}; the declaration conflicts with the content, and no reliable replacement encoding was identified. Specify the source encoding manually and verify the preview.`,
                                        ],
                                    };
                                }
                            }
                        }
                        return encodingResult("metadata", declaredEncoding, 1, warnings);
                    }
                    catch {
                        return encodingResult("unknown", undefined, null, [`The Shapefile .cpg declaration is not recognized: ${cpg}. Specify the source encoding manually.`]);
                    }
                }
            }
            catch { /* An unreadable .cpg is treated as absent. */ }
        }
        const dbfPath = await findCompanion(filePath, ".dbf");
        const ldid = dbfPath ? await readDbfLdid(dbfPath) : undefined;
        if (ldid !== undefined && ldid !== 0) {
            const mapped = DBF_LDID_ENCODINGS[ldid];
            if (mapped) {
                const declaredEncoding = normalizeTextEncoding(mapped);
                const ldidLabel = `DBF LDID 0x${ldid.toString(16).padStart(2, "0").toUpperCase()}`;
                const declaration = `${ldidLabel} maps to ${declaredEncoding}`;
                const warnings = [`Encoding came from ${ldidLabel}; LDID declarations can be inaccurate, so confirm the preview.`];
                const sample = await readDbfCharacterSample(dbfPath);
                if (sample.fields.length > 0 && sample.hasNonAscii) {
                    const sampleBytes = joinDbfSampleFields(sample.fields);
                    const check = inspectDeclaredEncodingContent(sampleBytes, declaredEncoding, "sampled character fields");
                    if (!check.strictDecodable || check.garbled) {
                        const selection = selectContentEncoding(sampleBytes, {
                            candidates: [declaredEncoding, ...CONTENT_ENCODING_CANDIDATES],
                        });
                        if (selection && selection.encoding !== declaredEncoding) {
                            return {
                                declaredEncoding,
                                detectedEncoding: selection.encoding,
                                source: "heuristic",
                                confidence: selection.confidence,
                                warnings: [...warnings, conflictReselectionWarning(declaration, check, selection)],
                            };
                        }
                        if (check.strictDecodable) {
                            return encodingResult("metadata", declaredEncoding, 0.95, [
                                ...warnings,
                                `${declaration}, but ${check.reason}; no other encoding scored significantly better, so verify the preview.`,
                            ]);
                        }
                        return {
                            declaredEncoding,
                            source: "unknown",
                            confidence: null,
                            warnings: [
                                ...warnings,
                                `${declaration}, but ${check.reason}; the declaration conflicts with the content, and no reliable replacement encoding was identified. Specify the source encoding manually and verify the preview.`,
                            ],
                        };
                    }
                }
                else if (sample.fields.length > 0 && !isDbfSampleDecodable(sample.fields, declaredEncoding)) {
                    return {
                        declaredEncoding,
                        source: "unknown",
                        confidence: null,
                        warnings: [`${ldidLabel} maps to ${declaredEncoding}, but sampled character fields are not valid ${declaredEncoding}. Specify the source encoding manually and verify the preview.`],
                    };
                }
                return encodingResult("metadata", declaredEncoding, 0.95, warnings);
            }
            return encodingResult("unknown", undefined, null, [`DBF LDID 0x${ldid.toString(16).padStart(2, "0").toUpperCase()} is not mapped. Specify the source encoding manually.`]);
        }
        return dbfPath
            ? detectDbfTextEncoding(dbfPath)
            : encodingResult("unknown", undefined, null, ["Shapefile DBF attributes are missing; specify the source encoding manually if attributes are required."]);
    }
    if (extension === ".tab" || extension === ".mif") {
        try {
            const headerBytes = await readHeaderBytes(filePath, 4096);
            const header = headerBytes.toString("latin1");
            const charset = header.match(/^\s*!charset\s+["']?([^\r\n"']+)/im)?.[1]
                ?? header.match(/\bCharset\s+["']([^"']+)["']/i)?.[1];
            if (charset) {
                const normalized = mapInfoCharsetToEncoding(charset.trim());
                if (normalized) {
                    const sample = await mapInfoTextSample(filePath, headerBytes);
                    if (sample.length > 0 && sample.some((byte) => byte >= 0x80)) {
                        const declaration = `${extension === ".tab" ? "MapInfo TAB" : "MapInfo MIF"} declares Charset "${charset.trim()}" (${normalized})`;
                        const check = inspectDeclaredEncodingContent(sample, normalized, "sampled MapInfo attribute text", false);
                        if (!check.strictDecodable || check.garbled) {
                            const selection = selectContentEncoding(sample, {
                                candidates: [normalized, ...MAPINFO_CONTENT_ENCODING_CANDIDATES],
                            });
                            if (selection && selection.encoding !== normalized) {
                                return {
                                    declaredEncoding: normalized,
                                    detectedEncoding: selection.encoding,
                                    source: "heuristic",
                                    confidence: selection.confidence,
                                    warnings: [conflictReselectionWarning(declaration, check, selection)],
                                };
                            }
                            if (check.strictDecodable) {
                                return encodingResult("metadata", normalized, 1, [
                                    `${declaration}, but ${check.reason}; no other MapInfo-compatible encoding scored significantly better, so verify the attribute preview.`,
                                ]);
                            }
                            return {
                                declaredEncoding: normalized,
                                source: "unknown",
                                confidence: null,
                                warnings: [
                                    `${declaration}, but ${check.reason}; the declaration conflicts with the attribute content, and no reliable replacement encoding was identified. Specify the source encoding manually and verify the preview.`,
                                ],
                            };
                        }
                    }
                    return encodingResult("metadata", normalized, 1);
                }
                const inferred = await detectMapInfoNeutralEncoding(filePath, headerBytes);
                return inferred.source === "heuristic"
                    ? inferred
                    : encodingResult("unknown", undefined, null, [
                        `MapInfo declares Charset "${charset.trim()}"; ${inferred.warnings[0] ?? "Specify the source encoding manually if the attribute preview is incorrect."}`,
                    ]);
            }
            const inferred = await detectMapInfoNeutralEncoding(filePath, headerBytes);
            return inferred.source === "heuristic"
                ? inferred
                : encodingResult("unknown", undefined, null, [
                    "MapInfo has no recognized Charset declaration. Specify the source encoding manually before importing.",
                    ...inferred.warnings,
                ]);
        }
        catch { /* Missing or unreadable header is reported below. */ }
        return encodingResult("unknown", undefined, null, ["MapInfo has no recognized Charset declaration. Specify the source encoding manually before importing."]);
    }
    if (extension === ".dxf") {
        try {
            const header = (await readHeaderBytes(filePath, 65_536)).toString("latin1");
            const codePage = header.match(/(?:^|\r?\n)\s*9\s*\r?\n\s*\$DWGCODEPAGE\s*\r?\n\s*3\s*\r?\n\s*([^\r\n]+)/i)?.[1]?.trim();
            if (codePage) {
                const normalized = mapDxfCodePageToEncoding(codePage);
                return normalized
                    ? encodingResult("metadata", normalized, 1)
                    : encodingResult("unknown", undefined, null, [`DXF declares an unsupported $DWGCODEPAGE value: ${codePage}. Specify the source encoding manually.`]);
            }
        }
        catch { /* Missing or unreadable header is reported below. */ }
        return encodingResult("unknown", undefined, null, ["DXF has no recognized $DWGCODEPAGE declaration. Specify the source encoding manually before importing."]);
    }
    if (extension === ".csv") {
        const headerBytes = await readHeaderBytes(filePath, 4096);
        const bomEncoding = detectBom(headerBytes);
        if (!bomEncoding) {
            return detectHeuristicTextEncoding(filePath);
        }
        if (!["UTF-8", "UTF-16LE", "UTF-16BE"].includes(bomEncoding)) {
            return encodingResult("unknown", undefined, null, [
                `CSV declares ${bomEncoding} with a byte-order mark, which is not supported for automatic CSV decoding. Choose a supported source encoding manually.`,
            ]);
        }
        if (!(await isFileValidEncoding(filePath, bomEncoding))) {
            return {
                declaredEncoding: bomEncoding,
                source: "unknown",
                confidence: null,
                warnings: [`CSV text contains invalid ${bomEncoding} byte sequences. Choose the source encoding manually before importing.`],
            };
        }
        const bomText = await readDecodedTextSample(filePath, bomEncoding);
        if (bomText) {
            const finding = analyzeTextMojibake(bomText);
            if (finding.status !== "clean" || finding.repairedText !== undefined) {
                return encodingResult("metadata", bomEncoding, 1, [
                    `CSV text contains a ${bomEncoding} byte-order mark, but the decoded sample appears garbled (${finding.kind ?? finding.status}). Verify the attribute preview before importing.`,
                ]);
            }
        }
        return encodingResult("metadata", bomEncoding, 1);
    }
    if (extension === ".geojson" || extension === ".json") {
        const headerBytes = await readHeaderBytes(filePath, 4096);
        const bomEncoding = detectBom(headerBytes);
        const detectedEncoding = bomEncoding ?? "UTF-8";
        if (!(await isFileValidEncoding(filePath, detectedEncoding))) {
            return {
                ...(bomEncoding ? { declaredEncoding: bomEncoding } : {}),
                source: "unknown",
                confidence: null,
                warnings: [
                    "JSON text contains invalid " + detectedEncoding + " byte sequences. Choose the source encoding manually before importing.",
                ],
            };
        }
        if (bomEncoding) {
            const bomText = await readDecodedTextSample(filePath, bomEncoding);
            if (bomText) {
                const finding = analyzeTextMojibake(bomText);
                if (finding.status !== "clean" || finding.repairedText !== undefined) {
                    return encodingResult("metadata", bomEncoding, 1, [
                        `JSON text contains a ${bomEncoding} byte-order mark, but the decoded sample appears garbled (${finding.kind ?? finding.status}). Verify the attribute preview before importing.`,
                    ]);
                }
            }
        }
        return encodingResult("metadata", detectedEncoding, 1);
    }
    if (extension === ".kml") {
        const headerBytes = await readHeaderBytes(filePath, 4096);
        const header = headerBytes.toString("latin1");
        const bom = detectBom(headerBytes);
        if (bom) {
            const bomText = await readDecodedTextSample(filePath, bom);
            if (bomText) {
                const finding = analyzeTextMojibake(bomText);
                if (finding.status !== "clean" || finding.repairedText !== undefined) {
                    return encodingResult("metadata", bom, 1, [
                        `KML text contains a ${bom} byte-order mark, but the decoded sample appears garbled (${finding.kind ?? finding.status}). Verify the attribute preview before importing.`,
                    ]);
                }
            }
            return encodingResult("metadata", bom, 1);
        }
        if (extension === ".kml") {
            const declared = header.match(/^\s*<\?xml[^>]*\bencoding\s*=\s*["']([^"']+)["']/i)?.[1];
            if (declared) {
                try {
                    return encodingResult("metadata", normalizeTextEncoding(declared), 1);
                }
                catch {
                    return encodingResult("unknown", undefined, null, [`KML XML declares an unsupported encoding: ${declared}.`]);
                }
            }
        }
        return encodingResult("metadata", "UTF-8", 1);
    }
    if (extension === ".gpkg") {
        const header = await readHeaderBytes(filePath, 64);
        const sqliteEncoding = header.length >= 60 ? header.readUInt32BE(56) : 1;
        if (sqliteEncoding === 2)
            return encodingResult("metadata", "UTF-16LE", 1);
        if (sqliteEncoding === 3)
            return encodingResult("metadata", "UTF-16BE", 1);
        return encodingResult("metadata", "UTF-8", 1);
    }
    if (SELF_DESCRIBING_VECTOR_EXTENSIONS.has(extension)) {
        return encodingResult("format", "UTF-8", 1, [
            `${extension.slice(1).toUpperCase()} stores text internally; a source encoding override is not applicable to this format.`,
        ]);
    }
    return encodingResult("unknown", undefined, null, ["No encoding metadata reader is available for this format."]);
}
async function findCompanion(filePath, suffix) {
    const directory = path.dirname(path.resolve(filePath));
    const baseName = path.basename(filePath, path.extname(filePath));
    const expected = `${baseName}${suffix}`.toLowerCase();
    const entry = (await readdir(directory)).find((candidate) => candidate.toLowerCase() === expected);
    return entry ? path.join(directory, entry) : undefined;
}
function findIncompleteUtf8Tail(bytes) {
    for (let offset = 0; offset < bytes.length;) {
        const first = bytes[offset];
        if (first <= 0x7f) {
            offset += 1;
            continue;
        }
        const sequenceLength = first >= 0xc2 && first <= 0xdf ? 2
            : first >= 0xe0 && first <= 0xef ? 3
                : first >= 0xf0 && first <= 0xf4 ? 4
                    : 0;
        if (sequenceLength === 0)
            throw new Error("Invalid UTF-8 lead or continuation byte.");
        const remaining = bytes.length - offset;
        const availableContinuationBytes = Math.min(sequenceLength - 1, remaining - 1);
        for (let index = 1; index <= availableContinuationBytes; index += 1) {
            const byte = bytes[offset + index];
            if (byte < 0x80 || byte > 0xbf)
                throw new Error("Invalid UTF-8 continuation byte.");
            if (index === 1 && first === 0xe0 && byte < 0xa0)
                throw new Error("Overlong UTF-8 sequence.");
            if (index === 1 && first === 0xed && byte > 0x9f)
                throw new Error("UTF-8 encoded surrogate value.");
            if (index === 1 && first === 0xf0 && byte < 0x90)
                throw new Error("Overlong UTF-8 sequence.");
            if (index === 1 && first === 0xf4 && byte > 0x8f)
                throw new Error("UTF-8 code point is out of range.");
        }
        if (remaining < sequenceLength)
            return offset;
        offset += sequenceLength;
    }
    return undefined;
}
async function stageShapefileWithIncompleteUtf8Tails(filePath) {
    const sourceDbf = await findCompanion(filePath, ".dbf");
    if (!sourceDbf)
        throw new Error("Could not find the DBF companion file needed to inspect UTF-8 text fields.");
    const directory = await mkdtemp(path.join(os.tmpdir(), "dbstudio-gis-utf8-tail-"));
    let handle;
    try {
        const sourceDirectory = path.dirname(path.resolve(filePath));
        const sourceBase = path.basename(filePath, path.extname(filePath));
        const stagedPath = path.join(directory, path.basename(filePath));
        const entries = await readdir(sourceDirectory, { withFileTypes: true });
        const companions = entries.filter((entry) => entry.isFile() && entry.name.toLowerCase().startsWith(`${sourceBase.toLowerCase()}.`));
        for (const entry of companions)
            await copyFile(path.join(sourceDirectory, entry.name), path.join(directory, entry.name));
        const stagedDbf = await findCompanion(stagedPath, ".dbf");
        if (!stagedDbf)
            throw new Error("The DBF companion file was not copied to the temporary Shapefile directory.");
        handle = await open(stagedDbf, "r+");
        const stats = await handle.stat();
        const header = Buffer.alloc(32);
        const headerRead = await handle.read(header, 0, header.length, 0);
        if (headerRead.bytesRead !== header.length)
            throw new Error("The DBF header is incomplete; UTF-8 tail replacement cannot continue.");
        const recordCount = header.readUInt32LE(4);
        const headerLength = header.readUInt16LE(8);
        const recordLength = header.readUInt16LE(10);
        if (headerLength < 33 || headerLength > 32_768 || recordLength < 1 || headerLength > stats.size) {
            throw new Error("The DBF header has invalid dimensions; UTF-8 tail replacement cannot continue.");
        }
        const descriptorLength = headerLength - 32;
        const descriptors = Buffer.alloc(descriptorLength);
        const descriptorRead = await handle.read(descriptors, 0, descriptorLength, 32);
        if (descriptorRead.bytesRead !== descriptorLength)
            throw new Error("The DBF field descriptors are incomplete; UTF-8 tail replacement cannot continue.");
        const terminator = descriptors.indexOf(0x0d);
        if (terminator < 0 || terminator % 32 !== 0)
            throw new Error("The DBF field descriptor terminator is invalid.");
        const characterFields = [];
        let fieldOffset = 1;
        let fieldIndex = 0;
        for (let offset = 0; offset < terminator; offset += 32, fieldIndex += 1) {
            const fieldType = String.fromCharCode(descriptors[offset + 11] ?? 0);
            const fieldLength = descriptors[offset + 16] ?? 0;
            if (fieldLength < 1)
                throw new Error("A DBF field has an invalid width; UTF-8 tail replacement cannot continue.");
            if (fieldType === "C") {
                const rawName = descriptors.subarray(offset, offset + 11);
                const nameEnd = rawName.indexOf(0);
                const nameBytes = rawName.subarray(0, nameEnd < 0 ? rawName.length : nameEnd);
                const name = [...nameBytes].every((byte) => byte >= 0x20 && byte <= 0x7e)
                    ? nameBytes.toString("ascii")
                    : `field ${fieldIndex + 1}`;
                characterFields.push({ offset: fieldOffset, length: fieldLength, name });
            }
            fieldOffset += fieldLength;
        }
        if (fieldOffset !== recordLength)
            throw new Error("The DBF field widths do not match the declared record width.");
        if (!characterFields.length)
            throw new Error("The DBF has no character fields to inspect for incomplete UTF-8 tails.");
        const requiredSize = headerLength + recordCount * recordLength;
        if (!Number.isSafeInteger(requiredSize) || requiredSize > stats.size) {
            throw new Error("The DBF record data is truncated; UTF-8 tail replacement cannot continue.");
        }
        const rowsPerChunk = Math.max(1, Math.floor((1024 * 1024) / recordLength));
        const recordBuffer = Buffer.alloc(rowsPerChunk * recordLength);
        const fieldCounts = new Map();
        for (let firstRow = 0; firstRow < recordCount; firstRow += rowsPerChunk) {
            const requestedRows = Math.min(rowsPerChunk, recordCount - firstRow);
            const requestedBytes = requestedRows * recordLength;
            const position = headerLength + firstRow * recordLength;
            const read = await handle.read(recordBuffer, 0, requestedBytes, position);
            if (read.bytesRead !== requestedBytes)
                throw new Error("The DBF record data became incomplete during UTF-8 validation.");
            let changed = false;
            for (let row = 0; row < requestedRows; row += 1) {
                const rowOffset = row * recordLength;
                if (recordBuffer[rowOffset] === 0x2a)
                    continue;
                for (const field of characterFields) {
                    const valueOffset = rowOffset + field.offset;
                    const valueEnd = valueOffset + field.length;
                    let contentEnd = valueEnd;
                    while (contentEnd > valueOffset && (recordBuffer[contentEnd - 1] === 0x20 || recordBuffer[contentEnd - 1] === 0x00))
                        contentEnd -= 1;
                    try {
                        const incompleteOffset = findIncompleteUtf8Tail(recordBuffer.subarray(valueOffset, contentEnd));
                        if (incompleteOffset === undefined)
                            continue;
                        const tailOffset = valueOffset + incompleteOffset;
                        recordBuffer[tailOffset] = 0x3f;
                        recordBuffer.fill(0x20, tailOffset + 1, contentEnd);
                        fieldCounts.set(field.name, (fieldCounts.get(field.name) ?? 0) + 1);
                        changed = true;
                    }
                    catch {
                        throw new Error(`DBF record ${firstRow + row + 1}, field "${field.name}" contains invalid UTF-8 before an incomplete terminal code point. Only incomplete terminal UTF-8 code points can be replaced.`);
                    }
                }
            }
            if (changed) {
                const write = await handle.write(recordBuffer, 0, requestedBytes, position);
                if (write.bytesWritten !== requestedBytes)
                    throw new Error("The temporary DBF record could not be written completely.");
            }
        }
        const total = [...fieldCounts.values()].reduce((sum, count) => sum + count, 0);
        if (total === 0) {
            await handle.close();
            handle = undefined;
            await rm(directory, { recursive: true, force: true });
            return undefined;
        }
        const summary = [...fieldCounts.entries()].map(([field, count]) => `${field}: ${count} record(s)`).join(", ");
        await handle.close();
        handle = undefined;
        return {
            path: stagedPath,
            warning: `Incomplete UTF-8 terminal code points were replaced with "?" in a temporary Shapefile copy (${summary}); source files are unchanged. Other invalid UTF-8 sequences are rejected.`,
            cleanup: async () => rm(directory, { recursive: true, force: true }),
        };
    }
    catch (error) {
        await handle?.close();
        await rm(directory, { recursive: true, force: true });
        throw error;
    }
}
async function stageShapefileWithSafeFieldNames(filePath) {
    const dbfPath = await findCompanion(filePath, ".dbf");
    if (!dbfPath)
        return undefined;
    let source;
    try {
        source = await open(dbfPath, "r");
        const header = Buffer.alloc(32);
        const headerRead = await source.read(header, 0, header.length, 0);
        if (headerRead.bytesRead !== header.length)
            return undefined;
        const headerLength = header.readUInt16LE(8);
        if (headerLength < 33 || headerLength > 32_768)
            return undefined;
        const descriptorLength = headerLength - 32;
        const descriptors = Buffer.alloc(descriptorLength);
        const descriptorRead = await source.read(descriptors, 0, descriptorLength, 32);
        if (descriptorRead.bytesRead !== descriptorLength)
            return undefined;
        const decoder = new TextDecoder("utf-8", { fatal: true });
        const fields = [];
        for (let offset = 0, fieldIndex = 0; offset + 32 <= descriptors.length && descriptors[offset] !== 0x0d; offset += 32, fieldIndex += 1) {
            const rawName = descriptors.subarray(offset, offset + 11);
            const terminator = rawName.indexOf(0);
            const nameBytes = rawName.subarray(0, terminator < 0 ? rawName.length : terminator);
            let decodedName = "";
            let validUtf8 = true;
            try {
                decodedName = decoder.decode(nameBytes);
            }
            catch {
                validUtf8 = false;
            }
            fields.push({ offset, name: decodedName, validUtf8 });
        }
        const usedNames = new Set(fields.filter((field) => field.validUtf8).map((field) => field.name.toLowerCase()));
        const aliases = [];
        fields.forEach((field, fieldIndex) => {
            if (field.validUtf8)
                return;
            const baseAlias = `DBF${fieldIndex + 1}`;
            let alias = baseAlias;
            let suffix = 2;
            while (usedNames.has(alias.toLowerCase()))
                alias = `${baseAlias.slice(0, 7)}_${suffix++}`;
            usedNames.add(alias.toLowerCase());
            aliases.push({ offset: field.offset, column: fieldIndex + 1, name: alias });
        });
        if (aliases.length === 0)
            return undefined;
        const directory = await mkdtemp(path.join(os.tmpdir(), "dbstudio-gis-shp-"));
        try {
            const sourceBase = path.basename(filePath, path.extname(filePath));
            const stagedPath = path.join(directory, `${sourceBase}.shp`);
            for (const suffix of [".shp", ".shx", ".dbf", ".prj", ".cpg"]) {
                const companion = await findCompanion(filePath, suffix);
                if (companion)
                    await copyFile(companion, path.join(directory, `${sourceBase}${suffix}`));
            }
            const stagedDbf = path.join(directory, `${sourceBase}.dbf`);
            let staged;
            try {
                staged = await open(stagedDbf, "r+");
                for (const alias of aliases) {
                    const fieldName = Buffer.alloc(11);
                    fieldName.write(alias.name, 0, 10, "ascii");
                    await staged.write(fieldName, 0, fieldName.length, 32 + alias.offset);
                }
            }
            finally {
                await staged?.close();
            }
            return {
                path: stagedPath,
                aliases: aliases.map(({ column, name }) => ({ column, name })),
                cleanup: async () => rm(directory, { recursive: true, force: true }),
            };
        }
        catch (error) {
            await rm(directory, { recursive: true, force: true });
            throw error;
        }
    }
    finally {
        await source?.close();
    }
}
async function readDbfLdid(filePath) {
    let handle;
    try {
        handle = await open(filePath, "r");
        const header = Buffer.alloc(32);
        const { bytesRead } = await handle.read(header, 0, header.length, 0);
        return bytesRead >= 30 ? header[29] : undefined;
    }
    catch {
        return undefined;
    }
    finally {
        await handle?.close();
    }
}
async function detectHeuristicTextEncoding(filePath) {
    const sample = await readHeaderBytes(filePath, MAX_TEXT_ENCODING_SAMPLE_BYTES);
    if (!sample.some((byte) => byte >= 0x80)) {
        if (await isEntireFileAsciiCompatible(filePath)) {
            return encodingResult("ascii-compatible", "UTF-8", null, [
                "The complete CSV contains only non-NUL ASCII bytes. UTF-8 and supported ASCII-compatible encodings decode its content identically; the original source encoding remains unknown.",
            ]);
        }
        return encodingResult("unknown", undefined, null, [
            "The initial CSV sample is ASCII-only, but complete-file validation found non-ASCII or NUL bytes. Specify the source encoding manually.",
        ]);
    }
    const candidates = chardet.analyse(sample)
        .map((item) => {
        try {
            return {
                encoding: normalizeTextEncoding(item.name),
                confidence: Math.max(0, Math.min(1, item.confidence / 100)),
            };
        }
        catch {
            return undefined;
        }
    })
        .filter((item) => item !== undefined && item.encoding !== "ASCII")
        .reduce((unique, item) => {
        const existing = unique.find((candidate) => candidate.encoding === item.encoding);
        if (existing)
            existing.confidence = Math.max(existing.confidence, item.confidence);
        else
            unique.push(item);
        return unique;
    }, [])
        .sort((left, right) => right.confidence - left.confidence);
    if (candidates.length === 0) {
        return encodingResult("unknown", undefined, null, [
            "Text sample has no usable encoding candidate. Specify the source encoding manually.",
        ]);
    }
    let validated;
    for (const candidate of candidates) {
        if (await isFileValidEncoding(filePath, candidate.encoding)) {
            validated = candidate;
            break;
        }
    }
    const candidate = validated ?? candidates[0];
    const nextConfidence = candidates.find((item) => item.encoding !== candidate.encoding)?.confidence ?? 0;
    const margin = candidate.confidence - nextConfidence;
    const highConfidence = validated !== undefined && candidate.confidence >= 0.9 && margin >= 0.15;
    const message = highConfidence
        ? `${candidate.encoding} was inferred from a bounded text sample and strict decoding validated the complete file; verify the attribute preview before importing.`
        : `${candidate.encoding} is the best full-file-decodable encoding candidate (${Math.round(candidate.confidence * 100)}%) from a bounded text sample, but the confidence margin or validation is insufficient. Specify the source encoding manually and verify the attribute preview.`;
    if (highConfidence)
        return encodingResult("heuristic", candidate.encoding, candidate.confidence, [message]);
    const selection = selectContentEncoding(sample, {
        candidates: CSV_CONTENT_ENCODING_CANDIDATES,
        minScore: 20,
        minMargin: 10,
    });
    if (selection && await isFileValidEncoding(filePath, selection.encoding)) {
        return encodingResult("heuristic", selection.encoding, selection.confidence, [
            `${selection.encoding} was inferred from a bounded text sample and strict decoding validated the complete file; verify the attribute preview before importing.`,
        ]);
    }
    return encodingResult("unknown", candidate.encoding, candidate.confidence, [message]);
}
async function isEntireFileAsciiCompatible(filePath) {
    try {
        for await (const chunk of createReadStream(filePath)) {
            if (chunk.some((byte) => byte === 0 || byte >= 0x80))
                return false;
        }
        return true;
    }
    catch {
        return false;
    }
}
async function isDbfAsciiCompatible(filePath) {
    let handle;
    try {
        handle = await open(filePath, "r");
        const stats = await handle.stat();
        const header = Buffer.alloc(32);
        const headerRead = await handle.read(header, 0, header.length, 0);
        if (headerRead.bytesRead !== header.length)
            return { compatible: false, hasNulPadding: false };
        const recordCount = header.readUInt32LE(4);
        const headerLength = header.readUInt16LE(8);
        const recordLength = header.readUInt16LE(10);
        if (recordCount === 0 || headerLength < 33 || recordLength < 1 || headerLength > stats.size ||
            headerLength + recordCount * recordLength > stats.size) {
            return { compatible: false, hasNulPadding: false };
        }
        const descriptors = Buffer.alloc(headerLength - 32);
        const descriptorRead = await handle.read(descriptors, 0, descriptors.length, 32);
        if (descriptorRead.bytesRead !== descriptors.length)
            return { compatible: false, hasNulPadding: false };
        const characterFields = [];
        let fieldOffset = 1;
        let foundTerminator = false;
        for (let offset = 0; offset < descriptors.length; offset += 32) {
            if (descriptors[offset] === 0x0d) {
                foundTerminator = true;
                break;
            }
            if (offset + 32 > descriptors.length)
                return { compatible: false, hasNulPadding: false };
            const fieldType = String.fromCharCode(descriptors[offset + 11] ?? 0);
            const fieldLength = descriptors[offset + 16] ?? 0;
            if (fieldType === "C" && fieldLength > 0)
                characterFields.push({ offset: fieldOffset, length: fieldLength });
            fieldOffset += fieldLength;
        }
        if (!foundTerminator || fieldOffset > recordLength || characterFields.length === 0) {
            return { compatible: false, hasNulPadding: false };
        }
        const rowsPerChunk = Math.max(1, Math.floor((1024 * 1024) / recordLength));
        const records = Buffer.alloc(rowsPerChunk * recordLength);
        let hasNulPadding = false;
        for (let firstRow = 0; firstRow < recordCount; firstRow += rowsPerChunk) {
            const rowCount = Math.min(rowsPerChunk, recordCount - firstRow);
            const byteCount = rowCount * recordLength;
            let bytesRead = 0;
            while (bytesRead < byteCount) {
                const result = await handle.read(records, bytesRead, byteCount - bytesRead, headerLength + firstRow * recordLength + bytesRead);
                if (result.bytesRead === 0)
                    return { compatible: false, hasNulPadding: false };
                bytesRead += result.bytesRead;
            }
            for (let row = 0; row < rowCount; row += 1) {
                const rowOffset = row * recordLength;
                if (records[rowOffset] === 0x2a)
                    continue;
                for (const field of characterFields) {
                    let reachedNulPadding = false;
                    for (let index = 0; index < field.length; index += 1) {
                        const byte = records[rowOffset + field.offset + index];
                        if (byte === 0) {
                            reachedNulPadding = true;
                            hasNulPadding = true;
                        }
                        else if (byte >= 0x80 || reachedNulPadding) {
                            return { compatible: false, hasNulPadding: false };
                        }
                    }
                }
            }
        }
        return { compatible: true, hasNulPadding };
    }
    catch {
        return { compatible: false, hasNulPadding: false };
    }
    finally {
        await handle?.close();
    }
}
async function detectDbfTextEncoding(filePath) {
    const sampleResult = await readDbfCharacterSample(filePath);
    const { fields, warning } = sampleResult;
    if (fields.length === 0) {
        return encodingResult("unknown", undefined, null, [warning ?? "No usable DBF character-field sample was available. Specify the source encoding manually."]);
    }
    if (!sampleResult.hasNonAscii) {
        const ascii = await isDbfAsciiCompatible(filePath);
        if (ascii.compatible) {
            return encodingResult("ascii-compatible", "UTF-8", null, [
                ascii.hasNulPadding
                    ? "Complete DBF character fields contain only ASCII bytes with trailing NUL padding; the original code page remains unknown."
                    : "Complete DBF character fields contain only ASCII bytes; the original code page remains unknown.",
            ]);
        }
        return encodingResult("unknown", undefined, null, ["DBF sample contains only ASCII text, but complete-file validation found non-ASCII bytes or unsafe NUL placement. Specify the source encoding manually."]);
    }
    const sample = Buffer.concat(fields);
    let validUtf8 = true;
    try {
        new TextDecoder("utf-8", { fatal: true }).decode(sample);
    }
    catch {
        validUtf8 = false;
    }
    const candidates = chardet.analyse(sample)
        .map((item) => {
        try {
            return { encoding: normalizeTextEncoding(item.name), confidence: Math.max(0, Math.min(1, item.confidence / 100)) };
        }
        catch {
            return undefined;
        }
    })
        .filter((item) => item !== undefined && item.encoding !== "ASCII");
    const top = candidates[0];
    const next = candidates.find((item) => item.encoding !== top?.encoding);
    if (top && top.confidence >= 0.8 && top.confidence - (next?.confidence ?? 0) >= 0.1 &&
        isDbfSampleDecodable(fields, top.encoding) &&
        ((validUtf8 && top.encoding === "UTF-8") || (!validUtf8 && top.encoding !== "UTF-8"))) {
        return encodingResult("heuristic", top.encoding, top.confidence, [`${top.encoding} was inferred from DBF character-field samples; detection is heuristic, so verify the preview.`]);
    }
    return encodingResult("unknown", top?.encoding, top?.confidence ?? null, ["DBF character-field samples do not identify one encoding with high confidence. Choose the source encoding manually before importing."]);
}
async function readDbfCharacterSample(filePath) {
    let handle;
    try {
        handle = await open(filePath, "r");
        const stats = await handle.stat();
        const header = Buffer.alloc(32);
        const { bytesRead } = await handle.read(header, 0, header.length, 0);
        if (bytesRead < 32)
            return { fields: [], hasNonAscii: false, warning: "Shapefile DBF is too short to inspect. Specify the source encoding manually." };
        const headerLength = header.readUInt16LE(8);
        const recordLength = header.readUInt16LE(10);
        if (headerLength < 33 || recordLength < 1 || headerLength > 65535) {
            return { fields: [], hasNonAscii: false, warning: "Shapefile DBF header is invalid; specify the source encoding manually." };
        }
        const descriptorLength = Math.min(headerLength - 32, 32768);
        const descriptors = Buffer.alloc(descriptorLength);
        const descriptorRead = await handle.read(descriptors, 0, descriptorLength, 32);
        const characterFields = [];
        let fieldOffset = 1; // DBF records begin with a deletion flag.
        for (let offset = 0; offset + 32 <= descriptorRead.bytesRead && descriptors[offset] !== 0x0d; offset += 32) {
            const fieldType = String.fromCharCode(descriptors[offset + 11] ?? 0);
            const fieldLength = descriptors[offset + 16] ?? 0;
            if (fieldType === "C" && fieldLength > 0)
                characterFields.push({ offset: fieldOffset, length: fieldLength });
            fieldOffset += fieldLength;
        }
        if (fieldOffset > recordLength) {
            return { fields: [], hasNonAscii: false, warning: "DBF field descriptors exceed the declared record length; specify the source encoding manually." };
        }
        if (!characterFields.length || headerLength >= stats.size) {
            return { fields: [], hasNonAscii: false, warning: "No DBF character fields are available for encoding detection. Specify the source encoding manually." };
        }
        const sampleSize = Math.min(stats.size - headerLength, 4 * 1024 * 1024);
        const records = Buffer.alloc(sampleSize);
        const recordRead = await handle.read(records, 0, sampleSize, headerLength);
        const fields = [];
        let sampledBytes = 0;
        let hasNonAscii = false;
        const maxRows = Math.min(Math.floor(recordRead.bytesRead / recordLength), 500);
        for (let row = 0; row < maxRows && sampledBytes < 64 * 1024; row += 1) {
            const rowOffset = row * recordLength;
            if (records[rowOffset] === 0x2a)
                continue;
            for (const field of characterFields) {
                const valueOffset = rowOffset + field.offset;
                if (valueOffset + field.length <= rowOffset + recordLength) {
                    const value = records.subarray(valueOffset, valueOffset + field.length);
                    if (sampledBytes + value.length > 64 * 1024)
                        break;
                    fields.push(value);
                    sampledBytes += value.length;
                    if (value.some((byte) => byte >= 0x80))
                        hasNonAscii = true;
                }
            }
        }
        return fields.length > 0
            ? { fields, hasNonAscii }
            : { fields: [], hasNonAscii: false, warning: "No usable DBF character-field sample was available. Specify the source encoding manually." };
    }
    catch {
        return { fields: [], hasNonAscii: false, warning: "No usable DBF character-field sample was available. Specify the source encoding manually." };
    }
    finally {
        await handle?.close();
    }
}
export async function findInvalidDbfUtf8Field(shapefilePath) {
    const dbfPath = await findCompanion(shapefilePath, ".dbf");
    if (!dbfPath)
        return undefined;
    const native = loadGisNativeAddon();
    if (native?.findInvalidDbfUtf8Json) {
        try {
            const parsed = JSON.parse(native.findInvalidDbfUtf8Json(JSON.stringify({ path: dbfPath })));
            return parsed ? { recordNumber: parsed.recordNumber, fieldName: parsed.fieldName } : undefined;
        }
        catch (error) {
            if (resolveGisEngineMode() === "rust")
                throw error;
        }
    }
    let handle;
    try {
        handle = await open(dbfPath, "r");
        const stats = await handle.stat();
        const header = Buffer.alloc(32);
        const headerRead = await handle.read(header, 0, header.length, 0);
        if (headerRead.bytesRead < header.length)
            return undefined;
        const recordCount = header.readUInt32LE(4);
        const headerLength = header.readUInt16LE(8);
        const recordLength = header.readUInt16LE(10);
        if (headerLength < 33 || recordLength < 1 || headerLength >= stats.size)
            return undefined;
        const descriptorLength = Math.min(headerLength - 32, 32768);
        const descriptors = Buffer.alloc(descriptorLength);
        const descriptorRead = await handle.read(descriptors, 0, descriptorLength, 32);
        const characterFields = [];
        let fieldOffset = 1;
        let fieldIndex = 0;
        for (let offset = 0; offset + 32 <= descriptorRead.bytesRead && descriptors[offset] !== 0x0d; offset += 32) {
            const fieldType = String.fromCharCode(descriptors[offset + 11] ?? 0);
            const fieldLength = descriptors[offset + 16] ?? 0;
            if (fieldType === "C" && fieldLength > 0) {
                const rawName = descriptors.subarray(offset, offset + 11);
                const terminator = rawName.indexOf(0);
                const nameBytes = rawName.subarray(0, terminator < 0 ? rawName.length : terminator);
                const name = [...nameBytes].every((byte) => byte >= 0x20 && byte <= 0x7e)
                    ? nameBytes.toString("ascii")
                    : `field ${fieldIndex + 1}`;
                characterFields.push({ offset: fieldOffset, length: fieldLength, name });
            }
            fieldOffset += fieldLength;
            fieldIndex += 1;
        }
        if (!characterFields.length || fieldOffset > recordLength)
            return undefined;
        const availableRecords = Math.floor((stats.size - headerLength) / recordLength);
        const rowsToScan = Math.min(recordCount, availableRecords);
        const rowsPerChunk = Math.max(1, Math.floor((1024 * 1024) / recordLength));
        const recordBuffer = Buffer.alloc(rowsPerChunk * recordLength);
        const bytesPerJoinedRow = characterFields.reduce((total, field) => total + field.length, 0) + characterFields.length + 1;
        const joinedBuffer = Buffer.alloc(rowsPerChunk * bytesPerJoinedRow);
        const decoder = new TextDecoder("utf-8", { fatal: true });
        for (let firstRow = 0; firstRow < rowsToScan; firstRow += rowsPerChunk) {
            const requestedRows = Math.min(rowsPerChunk, rowsToScan - firstRow);
            const requestedBytes = requestedRows * recordLength;
            const read = await handle.read(recordBuffer, 0, requestedBytes, headerLength + firstRow * recordLength);
            const readRows = Math.floor(read.bytesRead / recordLength);
            let joinedLength = 0;
            for (let row = 0; row < readRows; row += 1) {
                const rowOffset = row * recordLength;
                if (recordBuffer[rowOffset] === 0x2a)
                    continue;
                for (const field of characterFields) {
                    const valueOffset = rowOffset + field.offset;
                    recordBuffer.copy(joinedBuffer, joinedLength, valueOffset, valueOffset + field.length);
                    joinedLength += field.length;
                    joinedBuffer[joinedLength++] = 0x20;
                }
                joinedBuffer[joinedLength++] = 0x0a;
            }
            try {
                decoder.decode(joinedBuffer.subarray(0, joinedLength));
            }
            catch {
                for (let row = 0; row < readRows; row += 1) {
                    const rowOffset = row * recordLength;
                    if (recordBuffer[rowOffset] === 0x2a)
                        continue;
                    for (const field of characterFields) {
                        const valueOffset = rowOffset + field.offset;
                        try {
                            decoder.decode(recordBuffer.subarray(valueOffset, valueOffset + field.length));
                        }
                        catch {
                            return { recordNumber: firstRow + row + 1, fieldName: field.name };
                        }
                    }
                }
                return undefined;
            }
            if (readRows < requestedRows)
                break;
        }
        return undefined;
    }
    catch {
        return undefined;
    }
    finally {
        await handle?.close();
    }
}
function isDbfSampleDecodable(fields, encoding) {
    if (encoding === "ASCII")
        return fields.every((field) => field.every((byte) => byte < 0x80));
    const label = DECODER_LABELS[encoding] ?? encoding;
    try {
        const decoder = new TextDecoder(label, { fatal: true });
        for (const field of fields)
            decoder.decode(field);
        return true;
    }
    catch {
        return false;
    }
}
function mapInfoCharsetToEncoding(charset) {
    const key = charset.toUpperCase().replace(/[^A-Z0-9]/g, "");
    if (key === "NEUTRAL")
        return undefined;
    const names = {
        UTF8: "UTF-8", WINDOWSSIMPCHINESE: "CP936", WINDOWSCHINESESIMPLIFIED: "CP936",
        WINDOWSTRADCHINESE: "CP950", WINDOWSCHINESETRADITIONAL: "CP950",
        WINDOWSLATIN1: "CP1252", WINDOWSLATIN2: "CP1250", WINDOWSCYRILLIC: "CP1251",
        WINDOWSGREEK: "CP1253", WINDOWSTURKISH: "CP1254", WINDOWSHEBREW: "CP1255",
        WINDOWSARABIC: "CP1256", WINDOWSBALTICRIM: "CP1257", WINDOWSVIETNAMESE: "CP1258",
        WINDOWSTHAI: "CP874", CP936: "CP936", CP950: "CP950", CP1252: "CP1252", CP1251: "CP1251",
    };
    try {
        return normalizeTextEncoding(names[key] ?? charset);
    }
    catch {
        return undefined;
    }
}
function mapDxfCodePageToEncoding(codePage) {
    const value = codePage.trim();
    const label = /^ANSI[_-](\d+)$/i.exec(value)?.[1];
    if (!label)
        return undefined;
    try {
        return normalizeTextEncoding(`CP${label}`);
    }
    catch {
        return undefined;
    }
}
function detectBom(header) {
    if (header.length >= 4 && header[0] === 0x00 && header[1] === 0x00 && header[2] === 0xfe && header[3] === 0xff)
        return "UTF-32BE";
    if (header.length >= 4 && header[0] === 0xff && header[1] === 0xfe && header[2] === 0x00 && header[3] === 0x00)
        return "UTF-32LE";
    if (header.length >= 3 && header[0] === 0xef && header[1] === 0xbb && header[2] === 0xbf)
        return "UTF-8";
    if (header.length >= 2 && header[0] === 0xfe && header[1] === 0xff)
        return "UTF-16BE";
    if (header.length >= 2 && header[0] === 0xff && header[1] === 0xfe)
        return "UTF-16LE";
    return undefined;
}
async function readHeader(filePath) {
    return (await readHeaderBytes(filePath, 4096)).toString("latin1");
}
async function readDecodedTextSample(filePath, encoding, maxBytes = MAPINFO_NEUTRAL_SAMPLE_BYTES) {
    const bytes = await readHeaderBytes(filePath, maxBytes + 4);
    for (let trim = 0; trim <= 4 && bytes.length - trim > 0; trim += 1) {
        const text = decodeStrictText(bytes.subarray(0, bytes.length - trim), encoding);
        if (text !== undefined)
            return text;
    }
    return undefined;
}
async function readHeaderBytes(filePath, length) {
    const handle = await open(filePath, "r");
    try {
        const buffer = Buffer.alloc(length);
        const { bytesRead } = await handle.read(buffer, 0, length, 0);
        return buffer.subarray(0, bytesRead);
    }
    finally {
        await handle.close();
    }
}
function mapInfoCharsetForEncoding(encoding) {
    return MAPINFO_CHARSETS[encoding];
}
export * from "./mojibake.js";
//# sourceMappingURL=encoding.js.map