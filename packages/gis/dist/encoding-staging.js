import { mkdtemp, readFile, readdir, rm, writeFile } from "node:fs/promises";
import os from "node:os";
import path from "node:path";
import { analyzeTextMojibake, planEncodingRepair, } from "./mojibake.js";
const TEXT_FORMAT_EXTENSIONS = new Set([
    ".csv",
    ".tsv",
    ".geojson",
    ".json",
    ".geojsonl",
    ".geojsonseq",
    ".kml",
    ".gml",
    ".dxf",
    ".mif",
]);
export function isTextStagingExtension(extension) {
    return TEXT_FORMAT_EXTENSIONS.has(extension.toLowerCase());
}
function repairTextValue(accumulator, value, field) {
    if (value.length === 0)
        return value;
    const finding = analyzeTextMojibake(value);
    if (finding.status === "repaired" && finding.repairedText !== undefined) {
        accumulator.samples.push({ ...(field ? { field } : {}), value });
        accumulator.repairs += 1;
        return finding.repairedText;
    }
    if (finding.status === "uncertain" || finding.status === "irrecoverable") {
        accumulator.samples.push({ ...(field ? { field } : {}), value });
    }
    return value;
}
function analyzeTextOnly(accumulator, value, field) {
    if (value.length === 0)
        return;
    const finding = analyzeTextMojibake(value);
    if (finding.status === "uncertain" || finding.status === "irrecoverable") {
        accumulator.samples.push({ ...(field ? { field } : {}), value });
    }
}
function decodeStrictText(bytes, label, encodingName) {
    try {
        return new TextDecoder(label, { fatal: true }).decode(bytes);
    }
    catch {
        throw new Error(`The source file contains byte sequences that are invalid for ${encodingName}.`);
    }
}
function scanDelimitedCells(text, delimiter) {
    const cells = [];
    let index = 0;
    let row = 0;
    let col = 0;
    while (index < text.length) {
        const start = index;
        let value = "";
        let quoted = false;
        if (text[index] === '"') {
            quoted = true;
            index += 1;
            while (index < text.length) {
                const character = text[index];
                if (character === '"') {
                    if (text[index + 1] === '"') {
                        value += '"';
                        index += 2;
                        continue;
                    }
                    index += 1;
                    break;
                }
                value += character;
                index += 1;
            }
            while (index < text.length && text[index] !== delimiter && text[index] !== "\r" && text[index] !== "\n") {
                value += text[index];
                index += 1;
            }
        }
        else {
            while (index < text.length && text[index] !== delimiter && text[index] !== "\r" && text[index] !== "\n") {
                value += text[index];
                index += 1;
            }
        }
        cells.push({ row, col, start, end: index, value, quoted });
        if (index < text.length) {
            if (text[index] === delimiter) {
                index += 1;
                col += 1;
                continue;
            }
            if (text[index] === "\r")
                index += text[index + 1] === "\n" ? 2 : 1;
            else if (text[index] === "\n")
                index += 1;
            row += 1;
            col = 0;
        }
    }
    return cells;
}
function applyTextEdits(text, edits) {
    if (edits.length === 0)
        return text;
    let result = "";
    let cursor = 0;
    for (const edit of edits) {
        result += text.slice(cursor, edit.start) + edit.replacement;
        cursor = edit.end;
    }
    return result + text.slice(cursor);
}
function encodeDelimitedCell(value, delimiter, quoted) {
    const needsQuote = quoted || value.includes(delimiter) || /["\r\n]/.test(value);
    if (!needsQuote)
        return value;
    return `"${value.replaceAll('"', '""')}"`;
}
function repairDelimitedTable(text, delimiter, accumulator, options) {
    const cells = scanDelimitedCells(text, delimiter);
    const edits = [];
    const fields = options.fields ? [...options.fields] : [];
    if (options.headerRow) {
        for (const cell of cells) {
            if (cell.row !== 0)
                continue;
            const repaired = repairTextValue(accumulator, cell.value, "header");
            if (repaired !== cell.value) {
                edits.push({
                    start: cell.start,
                    end: cell.end,
                    replacement: encodeDelimitedCell(repaired, delimiter, cell.quoted),
                });
            }
            fields[cell.col] = repaired;
        }
    }
    for (const cell of cells) {
        if (options.headerRow && cell.row === 0)
            continue;
        const field = fields[cell.col] || `column ${cell.col + 1}`;
        const repaired = repairTextValue(accumulator, cell.value, field);
        if (repaired !== cell.value) {
            edits.push({
                start: cell.start,
                end: cell.end,
                replacement: encodeDelimitedCell(repaired, delimiter, cell.quoted),
            });
        }
    }
    return applyTextEdits(text, edits);
}
const GEOJSON_OPAQUE_KEYS = new Set(["geometry", "geometries", "coordinates", "crs", "bbox"]);
class JsonSyntaxParser {
    text;
    index = 0;
    constructor(text) {
        this.text = text;
    }
    parse() {
        this.skipWhitespace();
        const value = this.parseValue();
        this.skipWhitespace();
        if (this.index !== this.text.length)
            this.fail("Unexpected trailing content");
        return value;
    }
    fail(message) {
        throw new SyntaxError(`Invalid JSON at position ${this.index}: ${message}`);
    }
    skipWhitespace() {
        while (this.index < this.text.length) {
            const character = this.text[this.index];
            if (character === " " || character === "\t" || character === "\r" || character === "\n") {
                this.index += 1;
            }
            else {
                break;
            }
        }
    }
    parseValue() {
        if (this.index >= this.text.length)
            this.fail("Unexpected end of input");
        const character = this.text[this.index];
        if (character === '"')
            return this.parseString();
        if (character === "{")
            return this.parseObject();
        if (character === "[")
            return this.parseArray();
        if (character === "-" || (character >= "0" && character <= "9"))
            return this.parseNumber();
        if (this.text.startsWith("true", this.index)) {
            const start = this.index;
            this.index += 4;
            return { kind: "literal", start, end: this.index };
        }
        if (this.text.startsWith("false", this.index)) {
            const start = this.index;
            this.index += 5;
            return { kind: "literal", start, end: this.index };
        }
        if (this.text.startsWith("null", this.index)) {
            const start = this.index;
            this.index += 4;
            return { kind: "literal", start, end: this.index };
        }
        this.fail(`Unexpected character ${JSON.stringify(character)}`);
    }
    parseString() {
        const start = this.index;
        this.index += 1;
        let value = "";
        while (this.index < this.text.length) {
            const character = this.text[this.index];
            if (character === '"') {
                this.index += 1;
                return { kind: "string", start, end: this.index, value };
            }
            if (character === "\\") {
                this.index += 1;
                if (this.index >= this.text.length)
                    this.fail("Unterminated escape sequence");
                const escaped = this.text[this.index];
                this.index += 1;
                if (escaped === '"')
                    value += '"';
                else if (escaped === "\\")
                    value += "\\";
                else if (escaped === "/")
                    value += "/";
                else if (escaped === "b")
                    value += "\b";
                else if (escaped === "f")
                    value += "\f";
                else if (escaped === "n")
                    value += "\n";
                else if (escaped === "r")
                    value += "\r";
                else if (escaped === "t")
                    value += "\t";
                else if (escaped === "u") {
                    const hex = this.text.slice(this.index, this.index + 4);
                    if (!/^[0-9a-fA-F]{4}$/.test(hex))
                        this.fail("Invalid unicode escape");
                    value += String.fromCharCode(Number.parseInt(hex, 16));
                    this.index += 4;
                }
                else {
                    this.fail("Invalid escape sequence");
                }
                continue;
            }
            if (character.charCodeAt(0) < 0x20)
                this.fail("Unescaped control character");
            value += character;
            this.index += 1;
        }
        this.fail("Unterminated string");
    }
    parseNumber() {
        const start = this.index;
        const match = /-?(?:0|[1-9]\d*)(?:\.\d+)?(?:[eE][+-]?\d+)?/y;
        match.lastIndex = this.index;
        const result = match.exec(this.text);
        if (!result)
            this.fail("Invalid number");
        this.index = match.lastIndex;
        return { kind: "number", start, end: this.index };
    }
    parseArray() {
        const start = this.index;
        this.index += 1;
        this.skipWhitespace();
        const elements = [];
        if (this.text[this.index] === "]") {
            this.index += 1;
            return { kind: "array", start, end: this.index, elements };
        }
        while (this.index < this.text.length) {
            this.skipWhitespace();
            elements.push(this.parseValue());
            this.skipWhitespace();
            const separator = this.text[this.index];
            if (separator === ",") {
                this.index += 1;
                continue;
            }
            if (separator === "]") {
                this.index += 1;
                return { kind: "array", start, end: this.index, elements };
            }
            this.fail("Expected ',' or ']'");
        }
        this.fail("Unterminated array");
    }
    parseObject() {
        const start = this.index;
        this.index += 1;
        this.skipWhitespace();
        const entries = [];
        if (this.text[this.index] === "}") {
            this.index += 1;
            return { kind: "object", start, end: this.index, entries };
        }
        while (this.index < this.text.length) {
            this.skipWhitespace();
            if (this.text[this.index] !== '"')
                this.fail("Expected property name");
            const keyNode = this.parseString();
            this.skipWhitespace();
            if (this.text[this.index] !== ":")
                this.fail("Expected ':'");
            this.index += 1;
            this.skipWhitespace();
            const value = this.parseValue();
            entries.push({ key: keyNode.value, keyStart: keyNode.start, keyEnd: keyNode.end, value });
            this.skipWhitespace();
            const separator = this.text[this.index];
            if (separator === ",") {
                this.index += 1;
                continue;
            }
            if (separator === "}") {
                this.index += 1;
                return { kind: "object", start, end: this.index, entries };
            }
            this.fail("Expected ',' or '}'");
        }
        this.fail("Unterminated object");
    }
}
function analyzeJsonNodeOnly(node, accumulator, field) {
    if (node.kind === "string") {
        analyzeTextOnly(accumulator, node.value, field);
        return;
    }
    if (node.kind === "array") {
        for (const element of node.elements)
            analyzeJsonNodeOnly(element, accumulator, field);
        return;
    }
    if (node.kind === "object") {
        for (const entry of node.entries) {
            analyzeTextOnly(accumulator, entry.key, entry.key);
            analyzeJsonNodeOnly(entry.value, accumulator, entry.key);
        }
    }
}
function classifyJsonEntry(entry, structural) {
    if (!structural)
        return "normal";
    if (entry.key === "properties")
        return "properties";
    if (entry.key === "features")
        return "features";
    if (GEOJSON_OPAQUE_KEYS.has(entry.key) || entry.key === "type")
        return "opaque";
    return "normal";
}
function repairJsonAstNode(node, geoJson, accumulator, field, inProperties, edits) {
    if (node.kind === "string") {
        const repaired = repairTextValue(accumulator, node.value, field);
        if (repaired !== node.value) {
            edits.push({ start: node.start, end: node.end, replacement: JSON.stringify(repaired) });
        }
        return;
    }
    if (node.kind === "array") {
        for (const element of node.elements) {
            repairJsonAstNode(element, geoJson, accumulator, field, inProperties, edits);
        }
        return;
    }
    if (node.kind !== "object")
        return;
    const structural = geoJson && !inProperties;
    const kinds = node.entries.map((entry) => classifyJsonEntry(entry, structural));
    const finalKeys = node.entries.map((entry, index) => {
        if (kinds[index] !== "normal" || entry.key.length === 0)
            return entry.key;
        const finding = analyzeTextMojibake(entry.key);
        return finding.status === "repaired" && finding.repairedText !== undefined ? finding.repairedText : entry.key;
    });
    const finalKeyCounts = new Map();
    for (const key of finalKeys)
        finalKeyCounts.set(key, (finalKeyCounts.get(key) ?? 0) + 1);
    for (let index = 0; index < node.entries.length; index += 1) {
        const entry = node.entries[index];
        const kind = kinds[index];
        if (kind === "opaque") {
            analyzeJsonNodeOnly(entry.value, accumulator, entry.key);
            continue;
        }
        if (kind === "properties") {
            repairJsonAstNode(entry.value, geoJson, accumulator, undefined, true, edits);
            continue;
        }
        if (kind === "features") {
            repairJsonAstNode(entry.value, true, accumulator, undefined, false, edits);
            continue;
        }
        let effectiveKey = entry.key;
        if (entry.key.length > 0) {
            const finding = analyzeTextMojibake(entry.key);
            if (finding.status === "repaired" && finding.repairedText !== undefined) {
                const repairedKey = finding.repairedText;
                if ((finalKeyCounts.get(repairedKey) ?? 0) > 1) {
                    accumulator.collisions.push({ field: entry.key, value: entry.key });
                }
                else {
                    accumulator.samples.push({ field: repairedKey, value: entry.key });
                    accumulator.repairs += 1;
                    edits.push({ start: entry.keyStart, end: entry.keyEnd, replacement: JSON.stringify(repairedKey) });
                    effectiveKey = repairedKey;
                }
            }
            else if (finding.status === "uncertain" || finding.status === "irrecoverable") {
                accumulator.samples.push({ field: entry.key, value: entry.key });
            }
        }
        repairJsonAstNode(entry.value, geoJson, accumulator, effectiveKey, inProperties, edits);
    }
}
function looksLikeGeoJsonNode(node) {
    if (node.kind !== "object")
        return false;
    const lastProperty = (name) => {
        let found;
        for (const entry of node.entries) {
            if (entry.key === name)
                found = entry.value;
        }
        return found;
    };
    const type = lastProperty("type");
    if (type?.kind === "string"
        && /^(?:FeatureCollection|Feature|Point|MultiPoint|LineString|MultiLineString|Polygon|MultiPolygon|GeometryCollection)$/i.test(type.value)) {
        return true;
    }
    const features = lastProperty("features");
    if (features?.kind === "array")
        return true;
    const geometry = lastProperty("geometry");
    if (geometry && (geometry.kind === "object" || geometry.kind === "array"))
        return true;
    const coordinates = lastProperty("coordinates");
    return coordinates?.kind === "array";
}
function repairJsonDocument(text, forceGeoJson, accumulator) {
    const root = new JsonSyntaxParser(text).parse();
    const geoJson = forceGeoJson || looksLikeGeoJsonNode(root);
    const edits = [];
    repairJsonAstNode(root, geoJson, accumulator, undefined, !geoJson, edits);
    if (edits.length === 0)
        return text;
    edits.sort((left, right) => left.start - right.start);
    return applyTextEdits(text, edits);
}
function repairJsonLines(text, accumulator) {
    const parts = text.split(/(\r\n|\r|\n)/);
    for (let index = 0; index < parts.length; index += 2) {
        const content = parts[index];
        if (content.trim() === "")
            continue;
        parts[index] = repairJsonDocument(content, true, accumulator);
    }
    return parts.join("");
}
function escapeXmlAmpersands(value) {
    return value.replace(/&(?!(?:amp|lt|gt|quot|apos|#\d+|#x[0-9a-fA-F]+);)/g, "&amp;");
}
function escapeXmlText(value) {
    return escapeXmlAmpersands(value).replaceAll("<", "&lt;").replaceAll(">", "&gt;");
}
function escapeXmlAttribute(value, quote) {
    let escaped = escapeXmlAmpersands(value).replaceAll("<", "&lt;");
    escaped = quote === '"' ? escaped.replaceAll('"', "&quot;") : escaped.replaceAll("'", "&apos;");
    return escaped;
}
function repairXmlTextSegment(segment, accumulator, field, escapeEntities) {
    if (segment.length === 0)
        return segment;
    const leading = /^\s*/.exec(segment)?.[0] ?? "";
    const trailing = /\s*$/.exec(segment)?.[0] ?? "";
    const end = segment.length - trailing.length;
    if (end <= leading.length)
        return segment;
    const core = segment.slice(leading.length, end);
    const repaired = repairTextValue(accumulator, core, field);
    if (repaired === core)
        return segment;
    return leading + (escapeEntities ? escapeXmlText(repaired) : repaired) + trailing;
}
function repairXmlAttributes(tag, accumulator) {
    if (tag.startsWith("</"))
        return tag;
    let nameEnd = 1;
    while (nameEnd < tag.length && !/[\s/>]/.test(tag[nameEnd]))
        nameEnd += 1;
    let result = tag.slice(0, nameEnd);
    let cursor = nameEnd;
    const attributePattern = /\s+([^\s=/>]+)\s*=\s*("([^"]*)"|'([^']*)')/g;
    attributePattern.lastIndex = nameEnd;
    let match;
    while ((match = attributePattern.exec(tag)) !== null) {
        result += tag.slice(cursor, match.index);
        const attributeName = match[1];
        const quotedValue = match[2];
        const rawValue = match[3] ?? match[4] ?? "";
        const quote = quotedValue[0];
        const repaired = repairTextValue(accumulator, rawValue, attributeName);
        if (repaired === rawValue) {
            result += match[0];
        }
        else {
            const prefix = match[0].slice(0, match[0].length - quotedValue.length);
            result += prefix + quote + escapeXmlAttribute(repaired, quote) + quote;
        }
        cursor = match.index + match[0].length;
    }
    return result + tag.slice(cursor);
}
function repairXmlDocument(text, accumulator) {
    let output = "";
    let index = 0;
    while (index < text.length) {
        const tagStart = text.indexOf("<", index);
        if (tagStart === -1) {
            output += repairXmlTextSegment(text.slice(index), accumulator, "text", true);
            break;
        }
        if (tagStart > index) {
            output += repairXmlTextSegment(text.slice(index, tagStart), accumulator, "text", true);
        }
        if (text.startsWith("<!--", tagStart)) {
            const end = text.indexOf("-->", tagStart + 4);
            if (end === -1) {
                output += text.slice(tagStart);
                break;
            }
            output += text.slice(tagStart, end + 3);
            index = end + 3;
            continue;
        }
        if (text.startsWith("<![CDATA[", tagStart)) {
            const end = text.indexOf("]]>", tagStart + 9);
            if (end === -1) {
                output += text.slice(tagStart);
                break;
            }
            output += "<![CDATA["
                + repairXmlTextSegment(text.slice(tagStart + 9, end), accumulator, "text", false)
                + "]]>";
            index = end + 3;
            continue;
        }
        if (text.startsWith("<?", tagStart)) {
            const end = text.indexOf("?>", tagStart + 2);
            if (end === -1) {
                output += text.slice(tagStart);
                break;
            }
            let instruction = text.slice(tagStart, end + 2);
            if (/^<\?xml\b/i.test(instruction)) {
                instruction = instruction.replace(/(\bencoding\s*=\s*)(["'])[^"']*\2/i, "$1$2UTF-8$2");
            }
            output += instruction;
            index = end + 2;
            continue;
        }
        if (text.startsWith("<!", tagStart)) {
            let depth = 0;
            let end = -1;
            for (let cursor = tagStart + 2; cursor < text.length; cursor += 1) {
                const character = text[cursor];
                if (character === "[")
                    depth += 1;
                else if (character === "]")
                    depth = Math.max(0, depth - 1);
                else if (character === ">" && depth === 0) {
                    end = cursor;
                    break;
                }
            }
            if (end === -1) {
                output += text.slice(tagStart);
                break;
            }
            output += text.slice(tagStart, end + 1);
            index = end + 1;
            continue;
        }
        let end = -1;
        let quote;
        for (let cursor = tagStart + 1; cursor < text.length; cursor += 1) {
            const character = text[cursor];
            if (quote) {
                if (character === quote)
                    quote = undefined;
                continue;
            }
            if (character === '"' || character === "'") {
                quote = character;
                continue;
            }
            if (character === ">") {
                end = cursor;
                break;
            }
        }
        if (end === -1) {
            output += text.slice(tagStart);
            break;
        }
        const tag = text.slice(tagStart, end + 1);
        output += repairXmlAttributes(tag, accumulator);
        index = end + 1;
    }
    return output;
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
function extractDxfCodePage(text) {
    return /(?:^|\r?\n)[ \t]*9[ \t]*\r?\n[ \t]*\$DWGCODEPAGE[ \t]*\r?\n[ \t]*3[ \t]*\r?\n([^\r\n]+)/i.exec(text)?.[1]?.trim();
}
function normalizeDxfCodePage(codePage) {
    const value = codePage.trim();
    if (/^UTF-?8$/i.test(value))
        return "UTF-8";
    const digits = /^ANSI[_-](\d+)$/i.exec(value)?.[1];
    if (!digits)
        return undefined;
    const numeric = Number(digits);
    if (numeric === 65001)
        return "UTF-8";
    if (numeric >= 1250 && numeric <= 1258)
        return `CP${numeric}`;
    if ([437, 850, 852, 866, 874, 932, 936, 949, 950].includes(numeric))
        return `CP${numeric}`;
    return undefined;
}
function repairDxfDocument(text, accumulator, ensureCodePage) {
    const lines = splitTextLines(text);
    const output = [];
    let expectCodePageValue = false;
    let sawCodePage = false;
    for (let index = 0; index < lines.length; index += 2) {
        const codeLine = lines[index];
        const valueLine = lines[index + 1];
        if (!valueLine) {
            output.push(codeLine);
            break;
        }
        const code = codeLine.content.trim();
        let value = valueLine.content;
        if (expectCodePageValue && code === "3") {
            value = "UTF-8";
            expectCodePageValue = false;
        }
        else {
            const isCodePageDeclaration = code === "9" && value.trim().toUpperCase() === "$DWGCODEPAGE";
            if (isCodePageDeclaration)
                sawCodePage = true;
            expectCodePageValue = isCodePageDeclaration;
            if (!isCodePageDeclaration) {
                value = repairTextValue(accumulator, value, `group ${code}`);
            }
        }
        output.push(codeLine, { content: value, ending: valueLine.ending });
    }
    if (ensureCodePage && !sawCodePage) {
        const eol = lines.find((line) => line.ending.length > 0)?.ending ?? "\n";
        const makeLine = (content) => ({ content, ending: eol });
        let headerSectionStart = -1;
        for (let index = 0; index + 3 < output.length; index += 2) {
            if (output[index].content.trim() === "0"
                && output[index + 1].content.trim().toUpperCase() === "SECTION"
                && output[index + 2].content.trim() === "2"
                && output[index + 3].content.trim().toUpperCase() === "HEADER") {
                headerSectionStart = index + 4;
                break;
            }
        }
        if (headerSectionStart >= 0) {
            output.splice(headerSectionStart, 0, makeLine("9"), makeLine("$DWGCODEPAGE"), makeLine("3"), makeLine("UTF-8"));
        }
        else {
            output.unshift(makeLine("0"), makeLine("SECTION"), makeLine("2"), makeLine("HEADER"), makeLine("9"), makeLine("$DWGCODEPAGE"), makeLine("3"), makeLine("UTF-8"), makeLine("0"), makeLine("ENDSEC"));
        }
    }
    return output.map((line) => line.content + line.ending).join("");
}
function repairMifQuotedStrings(line, accumulator) {
    if (!line.includes('"'))
        return line;
    let output = "";
    let index = 0;
    while (index < line.length) {
        const quote = line.indexOf('"', index);
        if (quote === -1) {
            output += line.slice(index);
            break;
        }
        output += line.slice(index, quote + 1);
        let cursor = quote + 1;
        let value = "";
        while (cursor < line.length) {
            if (line[cursor] === '"') {
                if (line[cursor + 1] === '"') {
                    value += '"';
                    cursor += 2;
                    continue;
                }
                break;
            }
            value += line[cursor];
            cursor += 1;
        }
        if (cursor >= line.length) {
            output += line.slice(quote + 1);
            break;
        }
        const repaired = repairTextValue(accumulator, value, "text");
        output += repaired === value ? line.slice(quote + 1, cursor) : repaired.replaceAll('"', '""');
        output += '"';
        index = cursor + 1;
    }
    return output;
}
function detectMifDelimiter(text) {
    const match = /\bDelimiter\s+"([^"]*)"/i.exec(text);
    if (!match?.[1])
        return ",";
    if (match[1] === "\\t")
        return "\t";
    return match[1][0] ?? ",";
}
function repairMifDocument(text, accumulator) {
    const lines = splitTextLines(text);
    const columns = [];
    const headerLines = [];
    let dataLine;
    let dataLineIndex = -1;
    for (let index = 0; index < lines.length; index += 1) {
        const line = lines[index];
        if (/^\s*Data\s*$/i.test(line.content)) {
            dataLine = line;
            dataLineIndex = index;
            break;
        }
        let content = line.content;
        if (/^\s*Charset\s+"/i.test(content)) {
            content = content.replace(/^(\s*Charset\s+")[^"]*(")/i, "$1UTF-8$2");
        }
        else {
            const columnMatch = /^(\s*)("(?:[^"]|"")*"|\S+)(\s+(?:Char|Integer|SmallInt|LargeInt|Decimal|Float|DateTime|Date|Time|Logical|Blob)\b.*)$/i
                .exec(content);
            if (columnMatch) {
                const rawName = columnMatch[2];
                const isQuoted = rawName.startsWith('"');
                const name = isQuoted ? rawName.slice(1, -1).replaceAll('""', '"') : rawName;
                const repaired = repairTextValue(accumulator, name, "column");
                if (repaired !== name) {
                    const encodedName = isQuoted || /\s/.test(repaired)
                        ? `"${repaired.replaceAll('"', '""')}"`
                        : repaired;
                    content = `${columnMatch[1]}${encodedName}${columnMatch[3]}`;
                }
                columns.push(repaired);
            }
            else {
                content = repairMifQuotedStrings(content, accumulator);
            }
        }
        headerLines.push(content + line.ending);
    }
    if (!dataLine)
        return { text: headerLines.join(""), columns };
    const dataLines = lines.slice(dataLineIndex);
    const headerEnd = dataLine.content.length + dataLine.ending.length;
    const remainder = dataLines.map((line) => line.content + line.ending).join("").slice(headerEnd);
    const repairedRemainder = repairDelimitedTable(remainder, detectMifDelimiter(text), accumulator, {
        headerRow: false,
        fields: columns,
    });
    return {
        text: headerLines.join("") + dataLine.content + dataLine.ending + repairedRemainder,
        columns,
    };
}
async function findCompanionCaseInsensitive(filePath, suffix) {
    const directory = path.dirname(path.resolve(filePath));
    const baseName = path.basename(filePath, path.extname(filePath)).toLowerCase();
    const expected = `${baseName}${suffix.toLowerCase()}`;
    const entries = await readdir(directory);
    const match = entries.find((entry) => entry.toLowerCase() === expected);
    return match ? path.join(directory, match) : undefined;
}
function buildWarnings(repair, issue) {
    const warnings = [];
    if (repair) {
        const fields = repair.fields.length > 0 ? repair.fields.join(", ") : "unknown fields";
        warnings.push(`Mojibake text was repaired in a UTF-8 temporary copy (${repair.count} value(s) in ${fields}`
            + `${repair.kind ? ` via ${repair.kind}` : ""}); source files are unchanged.`);
    }
    if (issue) {
        warnings.push(`${issue.message} Original values were kept unchanged; source files are unchanged.`);
    }
    return warnings;
}
function mergeCollisionIssues(planIssue, collisions, layer) {
    if (collisions.length === 0)
        return planIssue;
    const fields = new Set(planIssue?.fields ?? []);
    const samples = [...(planIssue?.samples ?? [])];
    for (const collision of collisions) {
        if (collision.field)
            fields.add(collision.field);
        if (samples.length < 8) {
            samples.push({
                ...(collision.field ? { field: collision.field } : {}),
                before: collision.value,
            });
        }
    }
    const resolvedLayer = planIssue?.layer ?? layer;
    const collisionMessage = `${collisions.length} property name repair(s) would collide with an existing key and were not applied; the original names and values were kept.`;
    return {
        code: "garbled-text-blocked",
        ...(resolvedLayer ? { layer: resolvedLayer } : {}),
        status: planIssue?.status === "irrecoverable" ? "irrecoverable" : "uncertain",
        fields: [...fields],
        samples,
        message: planIssue
            ? `${planIssue.message} ${collisionMessage}`
            : `Detected garbled text with ambiguous property name repairs: ${collisionMessage} Verify the source encoding or explicitly confirm continuing.`,
    };
}
export async function stageTextFormatInput(filePath, extension, options) {
    const ext = extension.toLowerCase();
    const sourceBytes = await readFile(filePath);
    const decodedMain = decodeStrictText(sourceBytes, options.decoderLabel, options.encodingName);
    const accumulator = { samples: [], repairs: 0, collisions: [] };
    const dxfCodePage = ext === ".dxf" ? extractDxfCodePage(decodedMain) : undefined;
    let outputMain = decodedMain;
    const companionOutputs = [];
    if (ext === ".csv" || ext === ".tsv") {
        outputMain = repairDelimitedTable(decodedMain, ext === ".tsv" ? "\t" : ",", accumulator, { headerRow: true });
    }
    else if (ext === ".json" || ext === ".geojson") {
        outputMain = repairJsonDocument(decodedMain, ext === ".geojson", accumulator);
    }
    else if (ext === ".geojsonl" || ext === ".geojsonseq") {
        outputMain = repairJsonLines(decodedMain, accumulator);
    }
    else if (ext === ".kml" || ext === ".gml") {
        outputMain = repairXmlDocument(decodedMain, accumulator);
    }
    else if (ext === ".dxf") {
        const ensureCodePage = dxfCodePage === undefined && options.encodingName !== "UTF-8";
        outputMain = repairDxfDocument(decodedMain, accumulator, ensureCodePage);
    }
    else if (ext === ".mif") {
        const mifResult = repairMifDocument(decodedMain, accumulator);
        outputMain = mifResult.text;
        const midPath = await findCompanionCaseInsensitive(filePath, ".mid");
        if (midPath) {
            const midBytes = await readFile(midPath);
            const decodedMid = decodeStrictText(midBytes, options.decoderLabel, options.encodingName);
            const repairedMid = repairDelimitedTable(decodedMid, detectMifDelimiter(decodedMain), accumulator, {
                headerRow: false,
                fields: mifResult.columns,
            });
            companionOutputs.push({ name: path.basename(midPath), content: repairedMid });
        }
    }
    const plan = planEncodingRepair(accumulator.samples, options.layer);
    const repair = plan.repair;
    const issue = mergeCollisionIssues(plan.issue, accumulator.collisions, options.layer);
    const warnings = buildWarnings(repair, issue);
    const declaredDxfEncoding = dxfCodePage !== undefined ? normalizeDxfCodePage(dxfCodePage) : undefined;
    const dxfDeclarationMatches = declaredDxfEncoding !== undefined && declaredDxfEncoding === options.encodingName;
    const dxfNeedsEncodingStage = ext === ".dxf" && (options.encodingName !== "UTF-8"
        ? !dxfDeclarationMatches
        : dxfCodePage !== undefined && !dxfDeclarationMatches);
    const shouldStage = ext === ".dxf"
        ? dxfNeedsEncodingStage || Boolean(repair) || Boolean(issue)
        : options.encodingName !== "UTF-8" || Boolean(repair) || Boolean(issue);
    if (!shouldStage) {
        return {
            path: filePath,
            warnings,
            ...(repair ? { repair } : {}),
            ...(issue ? { issue } : {}),
            cleanup: async () => undefined,
        };
    }
    const directory = await mkdtemp(path.join(os.tmpdir(), "dbstudio-gis-text-"));
    try {
        const stagedPath = path.join(directory, path.basename(filePath));
        await writeFile(stagedPath, Buffer.from(outputMain, "utf8"));
        for (const companion of companionOutputs) {
            await writeFile(path.join(directory, companion.name), Buffer.from(companion.content, "utf8"));
        }
        return {
            path: stagedPath,
            warnings,
            ...(repair ? { repair } : {}),
            ...(issue ? { issue } : {}),
            cleanup: async () => rm(directory, { recursive: true, force: true }),
        };
    }
    catch (error) {
        await rm(directory, { recursive: true, force: true });
        throw error;
    }
}
//# sourceMappingURL=encoding-staging.js.map