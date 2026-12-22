import { mkdtemp, readFile, readdir, rm, writeFile } from "node:fs/promises";
import os from "node:os";
import path from "node:path";
import {
  analyzeTextMojibake,
  planEncodingRepair,
  type EncodingIssue,
  type EncodingRepairSummary,
} from "./mojibake.js";

export interface StagedTextResult {
  path: string;
  warnings: string[];
  repair?: EncodingRepairSummary;
  issue?: EncodingIssue;
  cleanup(): Promise<void>;
}

export interface StageTextFormatOptions {
  decoderLabel: string;
  encodingName: string;
  layer?: string;
}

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

export function isTextStagingExtension(extension: string): boolean {
  return TEXT_FORMAT_EXTENSIONS.has(extension.toLowerCase());
}

interface RepairSample {
  field?: string;
  value: string;
}

interface RepairAccumulator {
  samples: RepairSample[];
  repairs: number;
}

function repairTextValue(accumulator: RepairAccumulator, value: string, field?: string): string {
  if (value.length === 0) return value;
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

function repairObjectKey(accumulator: RepairAccumulator, key: string): string {
  if (key.length === 0) return key;
  const finding = analyzeTextMojibake(key);
  if (finding.status === "repaired" && finding.repairedText !== undefined) {
    accumulator.samples.push({ field: finding.repairedText, value: key });
    accumulator.repairs += 1;
    return finding.repairedText;
  }
  if (finding.status === "uncertain" || finding.status === "irrecoverable") {
    accumulator.samples.push({ field: key, value: key });
  }
  return key;
}

function decodeStrictText(bytes: Buffer, label: string, encodingName: string): string {
  try {
    return new TextDecoder(label, { fatal: true }).decode(bytes);
  } catch {
    throw new Error(`The source file contains byte sequences that are invalid for ${encodingName}.`);
  }
}

interface DelimitedCell {
  row: number;
  col: number;
  start: number;
  end: number;
  value: string;
  quoted: boolean;
}

function scanDelimitedCells(text: string, delimiter: string): DelimitedCell[] {
  const cells: DelimitedCell[] = [];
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
        const character = text[index]!;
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
        value += text[index]!;
        index += 1;
      }
    } else {
      while (index < text.length && text[index] !== delimiter && text[index] !== "\r" && text[index] !== "\n") {
        value += text[index]!;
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
      if (text[index] === "\r") index += text[index + 1] === "\n" ? 2 : 1;
      else if (text[index] === "\n") index += 1;
      row += 1;
      col = 0;
    }
  }
  return cells;
}

interface TextEdit {
  start: number;
  end: number;
  replacement: string;
}

function applyTextEdits(text: string, edits: TextEdit[]): string {
  if (edits.length === 0) return text;
  let result = "";
  let cursor = 0;
  for (const edit of edits) {
    result += text.slice(cursor, edit.start) + edit.replacement;
    cursor = edit.end;
  }
  return result + text.slice(cursor);
}

function encodeDelimitedCell(value: string, delimiter: string, quoted: boolean): string {
  const needsQuote = quoted || value.includes(delimiter) || /["\r\n]/.test(value);
  if (!needsQuote) return value;
  return `"${value.replaceAll('"', '""')}"`;
}

function repairDelimitedTable(
  text: string,
  delimiter: string,
  accumulator: RepairAccumulator,
  options: { headerRow: boolean; fields?: string[] },
): string {
  const cells = scanDelimitedCells(text, delimiter);
  const edits: TextEdit[] = [];
  const fields = options.fields ? [...options.fields] : [];
  if (options.headerRow) {
    for (const cell of cells) {
      if (cell.row !== 0) continue;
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
    if (options.headerRow && cell.row === 0) continue;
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

function repairJsonPropertyObject(value: unknown, accumulator: RepairAccumulator): unknown {
  return repairJsonValue(value, false, accumulator, undefined, true);
}

function repairJsonValue(
  value: unknown,
  geoJson: boolean,
  accumulator: RepairAccumulator,
  field: string | undefined,
  inProperties: boolean,
): unknown {
  if (typeof value === "string") {
    return repairTextValue(accumulator, value, field);
  }
  if (Array.isArray(value)) {
    return value.map((entry) => repairJsonValue(entry, geoJson, accumulator, field, inProperties));
  }
  if (value !== null && typeof value === "object") {
    const result: Record<string, unknown> = {};
    for (const [key, entry] of Object.entries(value as Record<string, unknown>)) {
      if (geoJson && !inProperties) {
        if (key === "properties") {
          result[key] = repairJsonPropertyObject(entry, accumulator);
          continue;
        }
        if (GEOJSON_OPAQUE_KEYS.has(key) || key === "type") {
          result[key] = entry;
          continue;
        }
        if (key === "features") {
          result[key] = repairJsonValue(entry, true, accumulator, undefined, false);
          continue;
        }
      }
      const repairedKey = repairObjectKey(accumulator, key);
      result[repairedKey] = repairJsonValue(entry, geoJson, accumulator, repairedKey, inProperties);
    }
    return result;
  }
  return value;
}

function looksLikeGeoJson(value: unknown): boolean {
  if (value === null || typeof value !== "object" || Array.isArray(value)) return false;
  const record = value as Record<string, unknown>;
  if (typeof record.type === "string"
    && /^(?:FeatureCollection|Feature|Point|MultiPoint|LineString|MultiLineString|Polygon|MultiPolygon|GeometryCollection)$/i.test(record.type)) {
    return true;
  }
  return Array.isArray(record.features)
    || (record.geometry !== null && typeof record.geometry === "object")
    || Array.isArray(record.coordinates);
}

function repairJsonDocument(text: string, geoJson: boolean, accumulator: RepairAccumulator): string {
  const parsed: unknown = JSON.parse(text);
  const repairsBefore = accumulator.repairs;
  const processed = repairJsonValue(parsed, geoJson, accumulator, undefined, !geoJson);
  return accumulator.repairs > repairsBefore ? JSON.stringify(processed) : text;
}

function repairJsonLines(text: string, accumulator: RepairAccumulator): string {
  const parts = text.split(/(\r\n|\r|\n)/);
  for (let index = 0; index < parts.length; index += 2) {
    const content = parts[index]!;
    if (content.trim() === "") continue;
    const parsed: unknown = JSON.parse(content);
    const repairsBefore = accumulator.repairs;
    const processed = repairJsonValue(parsed, true, accumulator, undefined, false);
    if (accumulator.repairs > repairsBefore) {
      parts[index] = JSON.stringify(processed);
    }
  }
  return parts.join("");
}

function escapeXmlAmpersands(value: string): string {
  return value.replace(/&(?!(?:amp|lt|gt|quot|apos|#\d+|#x[0-9a-fA-F]+);)/g, "&amp;");
}

function escapeXmlText(value: string): string {
  return escapeXmlAmpersands(value).replaceAll("<", "&lt;").replaceAll(">", "&gt;");
}

function escapeXmlAttribute(value: string, quote: string): string {
  let escaped = escapeXmlAmpersands(value).replaceAll("<", "&lt;");
  escaped = quote === '"' ? escaped.replaceAll('"', "&quot;") : escaped.replaceAll("'", "&apos;");
  return escaped;
}

function repairXmlTextSegment(
  segment: string,
  accumulator: RepairAccumulator,
  field: string,
  escapeEntities: boolean,
): string {
  if (segment.length === 0) return segment;
  const leading = /^\s*/.exec(segment)?.[0] ?? "";
  const trailing = /\s*$/.exec(segment)?.[0] ?? "";
  const end = segment.length - trailing.length;
  if (end <= leading.length) return segment;
  const core = segment.slice(leading.length, end);
  const repaired = repairTextValue(accumulator, core, field);
  if (repaired === core) return segment;
  return leading + (escapeEntities ? escapeXmlText(repaired) : repaired) + trailing;
}

function repairXmlAttributes(tag: string, accumulator: RepairAccumulator): string {
  if (tag.startsWith("</")) return tag;
  let nameEnd = 1;
  while (nameEnd < tag.length && !/[\s/>]/.test(tag[nameEnd]!)) nameEnd += 1;
  let result = tag.slice(0, nameEnd);
  let cursor = nameEnd;
  const attributePattern = /\s+([^\s=/>]+)\s*=\s*("([^"]*)"|'([^']*)')/g;
  attributePattern.lastIndex = nameEnd;
  let match: RegExpExecArray | null;
  while ((match = attributePattern.exec(tag)) !== null) {
    result += tag.slice(cursor, match.index);
    const attributeName = match[1]!;
    const quotedValue = match[2]!;
    const rawValue = match[3] ?? match[4] ?? "";
    const quote = quotedValue[0]!;
    const repaired = repairTextValue(accumulator, rawValue, attributeName);
    if (repaired === rawValue) {
      result += match[0]!;
    } else {
      const prefix = match[0]!.slice(0, match[0]!.length - quotedValue.length);
      result += prefix + quote + escapeXmlAttribute(repaired, quote) + quote;
    }
    cursor = match.index + match[0]!.length;
  }
  return result + tag.slice(cursor);
}

function repairXmlDocument(text: string, accumulator: RepairAccumulator): string {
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
        const character = text[cursor]!;
        if (character === "[") depth += 1;
        else if (character === "]") depth = Math.max(0, depth - 1);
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
    let quote: string | undefined;
    for (let cursor = tagStart + 1; cursor < text.length; cursor += 1) {
      const character = text[cursor]!;
      if (quote) {
        if (character === quote) quote = undefined;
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

interface TextLine {
  content: string;
  ending: string;
}

function splitTextLines(text: string): TextLine[] {
  const lines: TextLine[] = [];
  let index = 0;
  while (index < text.length) {
    const start = index;
    while (index < text.length && text[index] !== "\r" && text[index] !== "\n") index += 1;
    const content = text.slice(start, index);
    let ending = "";
    if (index < text.length) {
      if (text[index] === "\r" && text[index + 1] === "\n") {
        ending = "\r\n";
        index += 2;
      } else {
        ending = text[index]!;
        index += 1;
      }
    }
    lines.push({ content, ending });
  }
  return lines;
}

function repairDxfDocument(text: string, accumulator: RepairAccumulator): string {
  const lines = splitTextLines(text);
  const output: TextLine[] = [];
  let expectCodePageValue = false;
  for (let index = 0; index < lines.length; index += 2) {
    const codeLine = lines[index]!;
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
    } else {
      expectCodePageValue = code === "9" && value.trim().toUpperCase() === "$DWGCODEPAGE";
      if (!(code === "9" && value.trim().toUpperCase() === "$DWGCODEPAGE")) {
        value = repairTextValue(accumulator, value, `group ${code}`);
      }
    }
    output.push(codeLine, { content: value, ending: valueLine.ending });
  }
  return output.map((line) => line.content + line.ending).join("");
}

function repairMifQuotedStrings(line: string, accumulator: RepairAccumulator): string {
  if (!line.includes('"')) return line;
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
      value += line[cursor]!;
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

function detectMifDelimiter(text: string): string {
  const match = /\bDelimiter\s+"([^"]*)"/i.exec(text);
  if (!match?.[1]) return ",";
  if (match[1] === "\\t") return "\t";
  return match[1][0] ?? ",";
}

function repairMifDocument(
  text: string,
  accumulator: RepairAccumulator,
): { text: string; columns: string[] } {
  const lines = splitTextLines(text);
  const columns: string[] = [];
  const headerLines: string[] = [];
  let dataLine: TextLine | undefined;
  let dataLineIndex = -1;
  for (let index = 0; index < lines.length; index += 1) {
    const line = lines[index]!;
    if (/^\s*Data\s*$/i.test(line.content)) {
      dataLine = line;
      dataLineIndex = index;
      break;
    }
    let content = line.content;
    if (/^\s*Charset\s+"/i.test(content)) {
      content = content.replace(/^(\s*Charset\s+")[^"]*(")/i, "$1UTF-8$2");
    } else {
      const columnMatch = /^(\s*)("(?:[^"]|"")*"|\S+)(\s+(?:Char|Integer|SmallInt|Decimal|Float|DateTime|Date|Time|Logical|Blob)\b.*)$/i
        .exec(content);
      if (columnMatch) {
        const rawName = columnMatch[2]!;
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
      } else {
        content = repairMifQuotedStrings(content, accumulator);
      }
    }
    headerLines.push(content + line.ending);
  }
  if (!dataLine) return { text: headerLines.join(""), columns };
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

async function findCompanionCaseInsensitive(filePath: string, suffix: string): Promise<string | undefined> {
  const directory = path.dirname(path.resolve(filePath));
  const baseName = path.basename(filePath, path.extname(filePath)).toLowerCase();
  const expected = `${baseName}${suffix.toLowerCase()}`;
  const entries = await readdir(directory);
  const match = entries.find((entry) => entry.toLowerCase() === expected);
  return match ? path.join(directory, match) : undefined;
}

function buildWarnings(repair?: EncodingRepairSummary, issue?: EncodingIssue): string[] {
  const warnings: string[] = [];
  if (repair) {
    const fields = repair.fields.length > 0 ? repair.fields.join(", ") : "unknown fields";
    warnings.push(
      `Mojibake text was repaired in a UTF-8 temporary copy (${repair.count} value(s) in ${fields}`
      + `${repair.kind ? ` via ${repair.kind}` : ""}); source files are unchanged.`,
    );
  }
  if (issue) {
    warnings.push(`${issue.message} Original values were kept unchanged; source files are unchanged.`);
  }
  return warnings;
}

export async function stageTextFormatInput(
  filePath: string,
  extension: string,
  options: StageTextFormatOptions,
): Promise<StagedTextResult> {
  const ext = extension.toLowerCase();
  const sourceBytes = await readFile(filePath);
  const decodedMain = decodeStrictText(sourceBytes, options.decoderLabel, options.encodingName);
  const accumulator: RepairAccumulator = { samples: [], repairs: 0 };
  let outputMain = decodedMain;
  const companionOutputs: Array<{ name: string; content: string }> = [];

  if (ext === ".csv" || ext === ".tsv") {
    outputMain = repairDelimitedTable(decodedMain, ext === ".tsv" ? "\t" : ",", accumulator, { headerRow: true });
  } else if (ext === ".json" || ext === ".geojson") {
    const parsed: unknown = JSON.parse(decodedMain);
    const geoJson = ext === ".geojson" || looksLikeGeoJson(parsed);
    const repairsBefore = accumulator.repairs;
    const processed = repairJsonValue(parsed, geoJson, accumulator, undefined, !geoJson);
    outputMain = accumulator.repairs > repairsBefore ? JSON.stringify(processed) : decodedMain;
  } else if (ext === ".geojsonl" || ext === ".geojsonseq") {
    outputMain = repairJsonLines(decodedMain, accumulator);
  } else if (ext === ".kml" || ext === ".gml") {
    outputMain = repairXmlDocument(decodedMain, accumulator);
  } else if (ext === ".dxf") {
    outputMain = repairDxfDocument(decodedMain, accumulator);
  } else if (ext === ".mif") {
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
  const issue = plan.issue;
  const warnings = buildWarnings(repair, issue);
  const shouldStage = ext === ".dxf"
    ? Boolean(repair) || Boolean(issue)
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
  } catch (error) {
    await rm(directory, { recursive: true, force: true });
    throw error;
  }
}
