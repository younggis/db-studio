const SECRET_KEY = /(api[-_]?key|password|passwd|pwd|secret|token|authorization|private[-_]?key)/gi;
const TOKEN_PATTERN = /\b(?:sk-[A-Za-z0-9_-]{8,}|ghp_[A-Za-z0-9]{8,}|xox[baprs]-[A-Za-z0-9-]{8,})\b/g;
const BEARER_PATTERN = /\bBearer\s+[A-Za-z0-9._~+/=-]{4,}/gi;
const URL_CREDENTIAL_PATTERN = /([a-z][a-z0-9+.-]*:\/\/)([^:@/\s]+):([^@/\s]+)@/gi;
const KEY_VALUE_PATTERN = /(\b[A-Za-z0-9_]*(?:password|passwd|pwd|user(?:name)?|token|api[_-]?key|secret|credential)[A-Za-z0-9_]*\s*=\s*)('[^']*'|"[^"]*"|[^\s;]+)/gi;
const CONFIG_SECRET_KEY = /(?:password|passwd|pwd|secret|token|api[-_]?key|credential|authorization|private[-_]?key)/i;

/** Removes credentials from arbitrary log/diagnostic text. */
export function sanitizeGdalLogText(value: string): string {
  return value
    .slice(0, 8_000)
    .replace(URL_CREDENTIAL_PATTERN, "$1$2:[redacted]@")
    .replace(BEARER_PATTERN, "Bearer [redacted]")
    .replace(TOKEN_PATTERN, "[redacted]")
    .replace(KEY_VALUE_PATTERN, "$1[redacted]");
}

/** Sanitizes an ogr2ogr argument vector for logs or UI export. */
export function sanitizeGdalArgs(args: readonly string[]): string[] {
  const output: string[] = [];
  const redactArg = (arg: string) => (arg.length > 2_000 ? `${arg.slice(0, 2_000)}…[truncated]` : sanitizeGdalLogText(arg));
  for (let index = 0; index < args.length; index += 1) {
    const arg = args[index]!;
    const previous = index > 0 ? args[index - 1] ?? "" : "";
    const beforePrevious = index > 1 ? args[index - 2] ?? "" : "";
    // GDAL --config KEY VALUE pairs can smuggle credentials (e.g. PGPASSWORD).
    if ((previous === "--config" || previous === "-oo") && CONFIG_SECRET_KEY.test(arg)) {
      output.push(redactArg(arg));
      const value = args[index + 1];
      if (value !== undefined) {
        output.push("[redacted]");
        index += 1;
      }
      continue;
    }
    if ((previous === "--config" || previous === "-oo") && /^[A-Za-z_][A-Za-z0-9_]*=/.test(arg)) {
      output.push(redactArg(arg));
      continue;
    }
    if ((beforePrevious === "--config" || beforePrevious === "-oo") && previous && CONFIG_SECRET_KEY.test(previous)) {
      output.push("[redacted]");
      continue;
    }
    output.push(redactArg(arg));
  }
  return output;
}

/** Quotes a sanitized argument vector into a copyable CLI command. */
export function formatGdalCommand(executable: string, args: readonly string[]): string {
  const quote = (value: string) => (/[\s"'`]/.test(value) ? `"${value.replaceAll('"', '\\"')}"` : value);
  return [executable, ...sanitizeGdalArgs(args)].map(quote).join(" ");
}

export function sanitizeSecretKey(key: string): string {
  return key.replace(SECRET_KEY, "[redacted]");
}

export type GdalLogLevel = "debug" | "info" | "warn" | "error";

export interface GdalStructuredLog {
  timestamp: string;
  level: GdalLogLevel;
  source: "gdal";
  event:
    | "ogr2ogr:start"
    | "ogr2ogr:stderr"
    | "ogr2ogr:done"
    | "capabilities"
    | `${string}:start`
    | `${string}:done`
    | `${string}:failed`;
  text: string;
  args?: string[];
  durationMs?: number;
}
