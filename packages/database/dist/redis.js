import { isIP } from "node:net";
import net from "node:net";
import tls from "node:tls";
import { batchBufferedQueryResult, normalizeTableListLimit, throwIfQueryAborted, } from "./adapter.js";
import { SshTunnelManager } from "./ssh-tunnel.js";
const WEB_PREVIEW_MAX_ROWS = 1_000;
const WEB_FULL_MAX_ROWS = 10_000;
const WEB_PREVIEW_MAX_BYTES = 16 * 1024 * 1024;
const MAX_RESP_DEPTH = 64;
const MAX_RESP_BULK_BYTES = 64 * 1024 * 1024;
const MAX_RESP_ARRAY_LEN = 1_000_000;
const DEFAULT_CONNECT_TIMEOUT_MS = 10_000;
const DEFAULT_COMMAND_TIMEOUT_MS = 60_000;
const SCAN_BATCH_COUNT = 200;
const TYPE_PIPELINE_CHUNK = 100;
export function parseRedisDatabaseIndex(raw) {
    if (raw === undefined)
        return 0;
    if (typeof raw === "number") {
        if (!Number.isSafeInteger(raw) || raw < 0 || raw > 1_000_000) {
            throw new Error(`Invalid Redis database index: ${raw}`);
        }
        return raw;
    }
    const trimmed = raw.trim();
    if (!trimmed)
        return 0;
    const normalized = /^db(\d+)$/i.test(trimmed) ? trimmed.slice(2) : trimmed;
    if (!/^\d+$/.test(normalized)) {
        throw new Error(`Invalid Redis database selector '${raw}'; expected an integer or 'dbN'.`);
    }
    const parsed = Number.parseInt(normalized, 10);
    if (!Number.isSafeInteger(parsed) || parsed < 0 || parsed > 1_000_000) {
        throw new Error(`Invalid Redis database index '${raw}'.`);
    }
    return parsed;
}
export function resolveRedisConfig(config) {
    let host = config.host?.trim() || "127.0.0.1";
    let port = config.port ?? 6379;
    let user = config.user?.trim() || undefined;
    let password = config.password;
    let databaseIndex = config.database !== undefined ? parseRedisDatabaseIndex(config.database) : 0;
    let tlsMode = config.tlsMode ?? (config.ssl ? "require" : "disable");
    const rawUri = config.uri?.trim();
    if (rawUri) {
        let parsed;
        try {
            parsed = new URL(rawUri);
        }
        catch {
            throw new Error("Redis connection URI is invalid.");
        }
        if (parsed.protocol !== "redis:" && parsed.protocol !== "rediss:") {
            throw new Error("Redis connection URI must use the redis:// or rediss:// protocol.");
        }
        if (parsed.protocol === "rediss:" && tlsMode === "disable") {
            tlsMode = "require";
        }
        if (parsed.hostname) {
            host = parsed.hostname.startsWith("[") && parsed.hostname.endsWith("]")
                ? parsed.hostname.slice(1, -1)
                : parsed.hostname;
        }
        if (parsed.port) {
            port = Number(parsed.port);
        }
        if (!config.user?.trim()) {
            const decodedUser = parsed.username ? decodeURIComponent(parsed.username) : "";
            user = decodedUser || undefined;
        }
        if (password === undefined && parsed.password) {
            password = decodeURIComponent(parsed.password);
        }
        if (config.database === undefined && parsed.pathname && parsed.pathname !== "/") {
            const segment = parsed.pathname.replace(/^\/+/, "").split("/", 1)[0];
            if (segment) {
                databaseIndex = parseRedisDatabaseIndex(segment);
            }
        }
    }
    if (!Number.isInteger(port) || port < 1 || port > 65_535) {
        throw new Error(`Invalid Redis port: ${port}`);
    }
    const connectTimeoutMs = config.connectTimeoutMs ?? DEFAULT_CONNECT_TIMEOUT_MS;
    const commandTimeoutMs = config.commandTimeoutMs ?? DEFAULT_COMMAND_TIMEOUT_MS;
    if (!Number.isFinite(connectTimeoutMs) || connectTimeoutMs <= 0) {
        throw new Error("Redis connectTimeoutMs must be a positive number.");
    }
    if (!Number.isFinite(commandTimeoutMs) || commandTimeoutMs <= 0) {
        throw new Error("Redis commandTimeoutMs must be a positive number.");
    }
    const ssh = config.ssh && config.ssh.enabled !== false ? config.ssh : undefined;
    return {
        host,
        port,
        user,
        password,
        databaseIndex,
        tlsMode,
        tlsCaCertificates: config.tlsCaCertificates,
        tlsClientCertificate: config.tlsClientCertificate,
        connectTimeoutMs,
        commandTimeoutMs,
        ssh,
    };
}
export function redisConfigFromEnvironment(env = process.env) {
    const uri = (env.DBSTUDIO_REDIS_URL || env.REDIS_URL || "").trim();
    const sslModeRaw = (env.REDIS_TLS_MODE || "").trim().toLowerCase();
    const tlsMode = sslModeRaw === "disable" ? "disable"
        : sslModeRaw === "require" ? "require"
            : sslModeRaw === "verify-ca" ? "verify-ca"
                : sslModeRaw === "verify-full" ? "verify-full"
                    : env.REDIS_SSL === "true" || env.REDIS_TLS === "true" ? "require"
                        : undefined;
    if (uri) {
        return {
            uri,
            ...(env.REDIS_USER?.trim() ? { user: env.REDIS_USER.trim() } : {}),
            ...(env.REDIS_PASSWORD !== undefined && env.REDIS_PASSWORD !== "" ? { password: env.REDIS_PASSWORD } : {}),
            ...(env.REDIS_DATABASE?.trim() ? { database: env.REDIS_DATABASE.trim() } : {}),
            ...(tlsMode ? { tlsMode } : {}),
        };
    }
    const port = env.REDIS_PORT ? Number(env.REDIS_PORT) : 6379;
    if (!Number.isInteger(port) || port < 1 || port > 65_535) {
        throw new Error("REDIS_PORT must be an integer between 1 and 65535.");
    }
    return {
        host: env.REDIS_HOST?.trim() || "127.0.0.1",
        port,
        user: env.REDIS_USER?.trim() || undefined,
        password: env.REDIS_PASSWORD !== undefined && env.REDIS_PASSWORD !== "" ? env.REDIS_PASSWORD : undefined,
        database: env.REDIS_DATABASE?.trim() || "0",
        ...(tlsMode ? { tlsMode } : {}),
    };
}
export function encodeRespCommand(args) {
    const parts = [Buffer.from(`*${args.length}\r\n`, "ascii")];
    for (const arg of args) {
        const buf = Buffer.isBuffer(arg) ? arg : Buffer.from(arg, "utf8");
        parts.push(Buffer.from(`$${buf.length}\r\n`, "ascii"));
        parts.push(buf);
        parts.push(Buffer.from("\r\n", "ascii"));
    }
    return Buffer.concat(parts);
}
export class RespIncrementalDecoder {
    buffer = Buffer.alloc(0);
    push(chunk) {
        if (chunk.length > 0) {
            this.buffer = this.buffer.length === 0 ? chunk : Buffer.concat([this.buffer, chunk]);
        }
        const frames = [];
        let offset = 0;
        while (offset < this.buffer.length) {
            const parsed = this.parseFrame(offset, 0);
            if (!parsed)
                break;
            frames.push(parsed.value);
            offset = parsed.nextOffset;
        }
        if (offset > 0) {
            this.buffer = offset >= this.buffer.length ? Buffer.alloc(0) : this.buffer.subarray(offset);
        }
        return frames;
    }
    hasPendingBytes() {
        return this.buffer.length > 0;
    }
    parseFrame(offset, depth) {
        if (depth > MAX_RESP_DEPTH) {
            throw new Error(`RESP2 nesting depth exceeded maximum (${MAX_RESP_DEPTH}).`);
        }
        if (offset >= this.buffer.length)
            return null;
        const lineEnd = this.buffer.indexOf("\r\n", offset + 1);
        if (lineEnd === -1)
            return null;
        const prefix = this.buffer[offset];
        const line = this.buffer.toString("utf8", offset + 1, lineEnd);
        let cursor = lineEnd + 2;
        switch (prefix) {
            case 0x2b: // '+'
                return { value: { type: "simple", value: line }, nextOffset: cursor };
            case 0x2d: // '-'
                return { value: { type: "error", message: line }, nextOffset: cursor };
            case 0x3a: { // ':'
                if (!/^-?\d+$/.test(line)) {
                    throw new Error(`Malformed RESP2 integer: '${line}'.`);
                }
                const value = Number.parseInt(line, 10);
                return { value: { type: "integer", value }, nextOffset: cursor };
            }
            case 0x24: { // '$'
                if (!/^-?\d+$/.test(line)) {
                    throw new Error(`Malformed RESP2 bulk string length: '${line}'.`);
                }
                const len = Number.parseInt(line, 10);
                if (len === -1) {
                    return { value: { type: "bulk", value: null }, nextOffset: cursor };
                }
                if (len < -1 || len > MAX_RESP_BULK_BYTES) {
                    throw new Error(`Invalid RESP2 bulk string length: ${len}.`);
                }
                if (cursor + len + 2 > this.buffer.length)
                    return null;
                if (this.buffer[cursor + len] !== 0x0d || this.buffer[cursor + len + 1] !== 0x0a) {
                    throw new Error("Malformed RESP2 bulk string: missing CRLF terminator.");
                }
                const payload = Buffer.from(this.buffer.subarray(cursor, cursor + len));
                return { value: { type: "bulk", value: payload }, nextOffset: cursor + len + 2 };
            }
            case 0x2a: { // '*'
                if (!/^-?\d+$/.test(line)) {
                    throw new Error(`Malformed RESP2 array length: '${line}'.`);
                }
                const count = Number.parseInt(line, 10);
                if (count === -1) {
                    return { value: { type: "array", value: null }, nextOffset: cursor };
                }
                if (count < -1 || count > MAX_RESP_ARRAY_LEN) {
                    throw new Error(`Invalid RESP2 array length: ${count}.`);
                }
                const items = [];
                for (let i = 0; i < count; i += 1) {
                    const item = this.parseFrame(cursor, depth + 1);
                    if (!item)
                        return null;
                    items.push(item.value);
                    cursor = item.nextOffset;
                }
                return { value: { type: "array", value: items }, nextOffset: cursor };
            }
            default:
                throw new Error(`Unsupported RESP2 reply prefix byte: 0x${(prefix ?? 0).toString(16)}.`);
        }
    }
}
const BLOCKING_COMMANDS = new Set([
    "SUBSCRIBE",
    "PSUBSCRIBE",
    "SSUBSCRIBE",
    "MONITOR",
    "BLPOP",
    "BRPOP",
    "BLMOVE",
    "BZPOPMIN",
    "BZPOPMAX",
]);
export function splitRedisCommands(input) {
    const normalized = input.replace(/\r\n/g, "\n").replace(/\r/g, "\n");
    const commands = [];
    let tokens = [];
    let current = null;
    let quote = null;
    let atLineStart = true;
    for (let i = 0; i < normalized.length; i += 1) {
        const ch = normalized[i];
        if (quote === null && atLineStart) {
            if (ch === " " || ch === "\t")
                continue;
            if (ch === "\n") {
                atLineStart = true;
                continue;
            }
            const next = normalized[i + 1];
            if (ch === "#" || (ch === "-" && next === "-") || (ch === "/" && next === "/")) {
                while (i < normalized.length && normalized[i] !== "\n")
                    i += 1;
                atLineStart = true;
                continue;
            }
            atLineStart = false;
        }
        if (quote === null) {
            if (ch === " " || ch === "\t") {
                if (current !== null) {
                    tokens.push(current);
                    current = null;
                }
                continue;
            }
            if (ch === "\n") {
                if (current !== null) {
                    tokens.push(current);
                    current = null;
                }
                if (tokens.length > 0) {
                    commands.push(tokens);
                    tokens = [];
                }
                atLineStart = true;
                continue;
            }
            if (ch === '"' || ch === "'") {
                quote = ch;
                if (current === null)
                    current = "";
                continue;
            }
            current = (current ?? "") + ch;
            continue;
        }
        if (quote === "'") {
            if (ch === "\\") {
                const next = normalized[i + 1];
                if (next === "'" || next === "\\") {
                    current = (current ?? "") + next;
                    i += 1;
                    continue;
                }
            }
            if (ch === "'") {
                quote = null;
                continue;
            }
            current = (current ?? "") + ch;
            continue;
        }
        // Double-quoted string
        if (ch === "\\") {
            const next = normalized[i + 1];
            if (next !== undefined) {
                if (next === '"' || next === "\\") {
                    current = (current ?? "") + next;
                    i += 1;
                    continue;
                }
                if (next === "n") {
                    current = (current ?? "") + "\n";
                    i += 1;
                    continue;
                }
                if (next === "r") {
                    current = (current ?? "") + "\r";
                    i += 1;
                    continue;
                }
                if (next === "t") {
                    current = (current ?? "") + "\t";
                    i += 1;
                    continue;
                }
                if (next === "0") {
                    current = (current ?? "") + "\u0000";
                    i += 1;
                    continue;
                }
                if (next === "x") {
                    const hex = normalized.slice(i + 2, i + 4);
                    if (/^[0-9a-fA-F]{2}$/.test(hex)) {
                        current = (current ?? "") + String.fromCharCode(Number.parseInt(hex, 16));
                        i += 3;
                        continue;
                    }
                }
            }
            current = (current ?? "") + ch;
            continue;
        }
        if (ch === '"') {
            quote = null;
            continue;
        }
        current = (current ?? "") + ch;
    }
    if (quote !== null) {
        throw new Error("Syntax error: unclosed quote in Redis command.");
    }
    if (current !== null) {
        tokens.push(current);
    }
    if (tokens.length > 0) {
        commands.push(tokens);
    }
    return commands;
}
function assertNotBlockingCommand(args) {
    const cmd = (args[0] ?? "").toUpperCase();
    if (BLOCKING_COMMANDS.has(cmd)) {
        throw new Error(`Interactive or blocking Redis command '${cmd}' is not supported on request-response connections.`);
    }
    if (cmd === "WAIT") {
        const timeoutRaw = args[2];
        const timeoutVal = timeoutRaw !== undefined ? Number(timeoutRaw) : 0;
        if (args.length < 3 || !Number.isFinite(timeoutVal) || timeoutVal <= 0) {
            throw new Error("Blocking Redis command 'WAIT' without a positive timeout is not supported.");
        }
    }
}
const READ_ONLY_SINGLE_COMMANDS = new Set([
    "PING",
    "ECHO",
    "INFO",
    "DBSIZE",
    "TYPE",
    "TTL",
    "PTTL",
    "EXISTS",
    "GET",
    "MGET",
    "STRLEN",
    "GETRANGE",
    "HGET",
    "HMGET",
    "HGETALL",
    "HKEYS",
    "HVALS",
    "HLEN",
    "HEXISTS",
    "LRANGE",
    "LLEN",
    "LINDEX",
    "SMEMBERS",
    "SCARD",
    "SISMEMBER",
    "SMISMEMBER",
    "ZRANGE",
    "ZREVRANGE",
    "ZRANGEBYSCORE",
    "ZREVRANGEBYSCORE",
    "ZSCORE",
    "ZCARD",
    "ZRANK",
    "ZREVRANK",
    "ZCOUNT",
    "ZLEXCOUNT",
    "XLEN",
    "XRANGE",
    "XREVRANGE",
    "XINFO",
    "SCAN",
    "HSCAN",
    "SSCAN",
    "ZSCAN",
    "SELECT",
    "TIME",
    "COMMAND",
    "OBJECT",
    "KEYS",
    "RANDOMKEY",
    "DUMP",
    "EVAL_RO",
    "EVALSHA_RO",
    "FCALL_RO",
    "PFCOUNT",
    "GEOPOS",
    "GEODIST",
    "GEOHASH",
    "GEOSEARCH",
    "BITCOUNT",
    "BITPOS",
    "GETBIT",
    "HELLO",
    "ROLE",
    "READONLY",
]);
const WRITE_COMMANDS = new Set([
    "SET",
    "SETEX",
    "PSETEX",
    "MSET",
    "MSETNX",
    "SETNX",
    "SETRANGE",
    "APPEND",
    "INCR",
    "INCRBY",
    "INCRBYFLOAT",
    "DECR",
    "DECRBY",
    "GETSET",
    "GETDEL",
    "HSET",
    "HMSET",
    "HSETNX",
    "HINCRBY",
    "HINCRBYFLOAT",
    "HDEL",
    "LPUSH",
    "RPUSH",
    "LPOP",
    "RPOP",
    "LSET",
    "LTRIM",
    "LREM",
    "LINSERT",
    "SADD",
    "SREM",
    "SPOP",
    "SMOVE",
    "ZADD",
    "ZREM",
    "ZINCRBY",
    "XADD",
    "XDEL",
    "XTRIM",
    "XACK",
    "EXPIRE",
    "PEXPIRE",
    "EXPIREAT",
    "PEXPIREAT",
    "PERSIST",
    "RENAME",
    "RENAMENX",
    "COPY",
    "RESTORE",
    "PUBLISH",
]);
const DESTRUCTIVE_COMMANDS = new Set([
    "DEL",
    "UNLINK",
    "FLUSHDB",
    "FLUSHALL",
    "SWAPDB",
    "SHUTDOWN",
    "SLAVEOF",
    "REPLICAOF",
    "BGSAVE",
    "SAVE",
    "MIGRATE",
    "DEBUG",
]);
function classifySingleCommandRisk(tokens) {
    const cmd = (tokens[0] ?? "").toUpperCase();
    const sub = (tokens[1] ?? "").toUpperCase();
    if (!cmd)
        return "read-only";
    if (cmd === "CLIENT") {
        if (sub === "LIST" || sub === "ID" || sub === "INFO" || sub === "GETNAME")
            return "read-only";
        if (sub === "KILL")
            return "destructive";
        return "write";
    }
    if (cmd === "CONFIG") {
        if (sub === "GET")
            return "read-only";
        if (sub === "SET" || sub === "REWRITE" || sub === "RESETSTAT")
            return "destructive";
        return "write";
    }
    if (cmd === "ACL") {
        if (sub === "LIST" || sub === "WHOAMI" || sub === "CAT" || sub === "USERS" || sub === "GETUSER")
            return "read-only";
        if (sub === "SETUSER" || sub === "DELUSER" || sub === "LOAD" || sub === "SAVE")
            return "destructive";
        return "write";
    }
    if (cmd === "SCRIPT") {
        if (sub === "EXISTS")
            return "read-only";
        if (sub === "FLUSH")
            return "destructive";
        return "write";
    }
    if (cmd === "MEMORY") {
        return sub === "PURGE" ? "destructive" : "read-only";
    }
    if (cmd === "CLUSTER") {
        if (sub === "INFO" || sub === "NODES" || sub === "SLOTS" || sub === "KEYSLOT")
            return "read-only";
        return "destructive";
    }
    if (DESTRUCTIVE_COMMANDS.has(cmd))
        return "destructive";
    if (READ_ONLY_SINGLE_COMMANDS.has(cmd))
        return "read-only";
    if (WRITE_COMMANDS.has(cmd))
        return "write";
    return "write";
}
export function classifyRedisCommandRisk(commandLineOrScript) {
    let parsed;
    try {
        parsed = splitRedisCommands(commandLineOrScript);
    }
    catch {
        // Fallback on unclosed quotes so risk checks on drafts remain safe.
        parsed = commandLineOrScript
            .split(/\r?\n/)
            .map((line) => line.trim())
            .filter((line) => line && !line.startsWith("#") && !line.startsWith("--") && !line.startsWith("//"))
            .map((line) => line.split(/\s+/));
    }
    let highest = "read-only";
    for (const tokens of parsed) {
        const risk = classifySingleCommandRisk(tokens);
        if (risk === "destructive")
            return "destructive";
        if (risk === "write")
            highest = "write";
    }
    return highest;
}
function formatRedisArg(value) {
    if (/^[A-Za-z0-9_.:/*+-]+$/.test(value))
        return value;
    return JSON.stringify(value);
}
export function buildRedisPreviewCommand(key, keyType, limit = 100) {
    const safeLimit = Math.max(1, Math.min(WEB_PREVIEW_MAX_ROWS, Math.floor(limit)));
    const q = formatRedisArg(key);
    switch (keyType.toLowerCase()) {
        case "string":
            return `GET ${q}`;
        case "hash":
            return `HSCAN ${q} 0 COUNT ${safeLimit}`;
        case "list":
            return `LRANGE ${q} 0 ${safeLimit - 1}`;
        case "set":
            return `SSCAN ${q} 0 COUNT ${safeLimit}`;
        case "zset":
            return `ZRANGE ${q} 0 ${safeLimit - 1} WITHSCORES`;
        case "stream":
            return `XRANGE ${q} - + COUNT ${safeLimit}`;
        default:
            return `TYPE ${q}`;
    }
}
function formatRespError(message) {
    if (/^(?:MOVED|ASK)\s+\d+\s+\S+/i.test(message)) {
        return new Error(`Redis Cluster redirect (${message}) is out of scope for standalone Redis connections; connect directly to the target standalone node.`);
    }
    return new Error(`Redis error: ${message}`);
}
function respToScalar(value) {
    switch (value.type) {
        case "simple":
            return value.value;
        case "integer":
            return value.value;
        case "bulk":
            return value.value === null ? null : value.value.toString("utf8");
        case "error":
            throw formatRespError(value.message);
        case "array":
            return value.value === null ? null : JSON.stringify(value.value.map(respToScalar));
    }
}
function respToString(value) {
    const scalar = respToScalar(value);
    return scalar === null || scalar === undefined ? null : String(scalar);
}
function parseInfoText(text) {
    const rows = [];
    let section = "default";
    for (const rawLine of text.split(/\r?\n/)) {
        const line = rawLine.trim();
        if (!line)
            continue;
        if (line.startsWith("#")) {
            section = line.slice(1).trim() || "default";
            continue;
        }
        const colon = line.indexOf(":");
        if (colon === -1)
            continue;
        rows.push({
            section,
            key: line.slice(0, colon),
            value: line.slice(colon + 1),
        });
    }
    return rows;
}
function parseClientListText(text) {
    const records = [];
    const preferred = ["id", "addr", "user", "db", "cmd", "age", "idle"];
    const extraKeys = [];
    const seenKeys = new Set();
    for (const rawLine of text.split(/\r?\n/)) {
        const line = rawLine.trim();
        if (!line)
            continue;
        const record = {};
        for (const part of line.split(" ")) {
            if (!part)
                continue;
            const eq = part.indexOf("=");
            if (eq === -1)
                continue;
            const k = part.slice(0, eq);
            const v = part.slice(eq + 1);
            record[k] = v;
            if (!seenKeys.has(k)) {
                seenKeys.add(k);
                if (!preferred.includes(k))
                    extraKeys.push(k);
            }
        }
        if (Object.keys(record).length > 0)
            records.push(record);
    }
    const columns = [...preferred.filter((k) => seenKeys.has(k)), ...extraKeys];
    if (columns.length === 0)
        return { columns: ["result"], rows: [] };
    const rows = records.map((rec) => {
        const out = {};
        for (const col of columns)
            out[col] = rec[col] ?? null;
        return out;
    });
    return { columns, rows };
}
function truncateRowsForWeb(columns, rows, maxRows, maxBytes) {
    const kept = [];
    let bytes = 0;
    let omittedRows = 0;
    for (let i = 0; i < rows.length; i += 1) {
        if (kept.length >= maxRows) {
            omittedRows = rows.length - kept.length;
            break;
        }
        const row = rows[i];
        let rowBytes = 16;
        for (const col of columns) {
            const val = row[col];
            if (typeof val === "string")
                rowBytes += Buffer.byteLength(val, "utf8");
            else if (val !== null && val !== undefined)
                rowBytes += 16;
        }
        if (kept.length > 0 && bytes + rowBytes > maxBytes) {
            omittedRows = rows.length - kept.length;
            break;
        }
        bytes += rowBytes;
        kept.push(row);
    }
    return { rows: kept, omittedRows, omittedCells: 0 };
}
export function normalizeRedisReply(args, reply, maxRows, startedMs) {
    if (reply.type === "error") {
        throw formatRespError(reply.message);
    }
    const upperCmd = (args[0] ?? "").toUpperCase();
    const subCmd = (args[1] ?? "").toUpperCase();
    let columns = ["result"];
    let allRows = [];
    let commandLabel = upperCmd || "REDIS";
    if (upperCmd === "INFO" && reply.type === "bulk" && reply.value !== null) {
        columns = ["section", "key", "value"];
        allRows = parseInfoText(reply.value.toString("utf8"));
    }
    else if (upperCmd === "CLIENT" && subCmd === "LIST" && reply.type === "bulk" && reply.value !== null) {
        const parsed = parseClientListText(reply.value.toString("utf8"));
        columns = parsed.columns;
        allRows = parsed.rows;
        commandLabel = "CLIENT LIST";
    }
    else if ((upperCmd === "SCAN" || upperCmd === "SSCAN" || upperCmd === "HSCAN" || upperCmd === "ZSCAN")
        && reply.type === "array"
        && reply.value
        && reply.value.length >= 2) {
        const cursor = respToString(reply.value[0]) ?? "0";
        const listReply = reply.value[1];
        const items = listReply.type === "array" && listReply.value ? listReply.value : [];
        commandLabel = `${upperCmd} cursor=${cursor}`;
        if (upperCmd === "HSCAN") {
            columns = ["cursor", "field", "value"];
            for (let i = 0; i < items.length; i += 2) {
                allRows.push({
                    cursor,
                    field: respToScalar(items[i]),
                    value: i + 1 < items.length ? respToScalar(items[i + 1]) : null,
                });
            }
            if (allRows.length === 0)
                allRows.push({ cursor, field: null, value: null });
        }
        else if (upperCmd === "ZSCAN") {
            columns = ["cursor", "member", "score"];
            for (let i = 0; i < items.length; i += 2) {
                allRows.push({
                    cursor,
                    member: respToScalar(items[i]),
                    score: i + 1 < items.length ? respToScalar(items[i + 1]) : null,
                });
            }
            if (allRows.length === 0)
                allRows.push({ cursor, member: null, score: null });
        }
        else {
            columns = ["cursor", "item"];
            for (const item of items) {
                allRows.push({ cursor, item: respToScalar(item) });
            }
            if (allRows.length === 0)
                allRows.push({ cursor, item: null });
        }
    }
    else if (upperCmd === "HGETALL" && reply.type === "array") {
        columns = ["field", "value"];
        const items = reply.value ?? [];
        for (let i = 0; i < items.length; i += 2) {
            allRows.push({
                field: respToScalar(items[i]),
                value: i + 1 < items.length ? respToScalar(items[i + 1]) : null,
            });
        }
    }
    else if (["ZRANGE", "ZREVRANGE", "ZRANGEBYSCORE", "ZREVRANGEBYSCORE"].includes(upperCmd)
        && args.slice(1).some((arg) => arg.toUpperCase() === "WITHSCORES")
        && reply.type === "array") {
        columns = ["member", "score"];
        const items = reply.value ?? [];
        for (let i = 0; i < items.length; i += 2) {
            allRows.push({
                member: respToScalar(items[i]),
                score: i + 1 < items.length ? respToScalar(items[i + 1]) : null,
            });
        }
    }
    else if ((upperCmd === "XRANGE" || upperCmd === "XREVRANGE") && reply.type === "array") {
        columns = ["id", "fields"];
        for (const entry of reply.value ?? []) {
            if (entry.type === "array" && entry.value && entry.value.length >= 2) {
                const id = respToScalar(entry.value[0]);
                const fieldList = entry.value[1];
                const fieldMap = {};
                if (fieldList.type === "array" && fieldList.value) {
                    for (let i = 0; i < fieldList.value.length; i += 2) {
                        const k = String(respToScalar(fieldList.value[i]) ?? "");
                        fieldMap[k] = i + 1 < fieldList.value.length ? respToScalar(fieldList.value[i + 1]) : null;
                    }
                }
                allRows.push({ id, fields: JSON.stringify(fieldMap) });
            }
            else {
                allRows.push({ id: null, fields: JSON.stringify(respToScalar(entry)) });
            }
        }
    }
    else if (reply.type === "array") {
        if (reply.value === null) {
            columns = ["result"];
            allRows = [{ result: null }];
        }
        else {
            columns = ["index", "value"];
            allRows = reply.value.map((item, index) => ({ index, value: respToScalar(item) }));
        }
    }
    else {
        columns = ["result"];
        allRows = [{ result: respToScalar(reply) }];
    }
    const { rows, omittedRows, omittedCells } = truncateRowsForWeb(columns, allRows, maxRows, WEB_PREVIEW_MAX_BYTES);
    const endTime = new Date();
    return {
        columns,
        rows,
        rowCount: rows.length,
        command: commandLabel,
        ...(omittedRows > 0 ? { preview: { hasMore: true, omittedRows, omittedCells } } : {}),
        metrics: {
            startTime: new Date(startedMs),
            endTime,
            duration: Math.max(0, endTime.getTime() - startedMs),
            rowCount: rows.length,
            status: "success",
        },
    };
}
class RedisSocketSession {
    config;
    connectHost;
    connectPort;
    socket;
    decoder = new RespIncrementalDecoder();
    waiters = [];
    closed = false;
    currentDb = 0;
    constructor(config, connectHost, connectPort) {
        this.config = config;
        this.connectHost = connectHost;
        this.connectPort = connectPort;
    }
    get activeDb() {
        return this.currentDb;
    }
    get isOpen() {
        return Boolean(this.socket && !this.socket.destroyed && !this.closed);
    }
    async open(signal) {
        if (this.isOpen)
            return;
        throwIfQueryAborted(signal);
        this.closed = false;
        const socket = await this.connectSocket(signal);
        this.socket = socket;
        this.bindSocket(socket);
        try {
            if (this.config.user) {
                if (this.config.password !== undefined) {
                    const authReply = await this.sendCommand(["AUTH", this.config.user, this.config.password], signal);
                    if (authReply.type === "error")
                        throw formatRespError(authReply.message);
                }
            }
            else if (this.config.password !== undefined && this.config.password !== "") {
                const authReply = await this.sendCommand(["AUTH", this.config.password], signal);
                if (authReply.type === "error")
                    throw formatRespError(authReply.message);
            }
            if (this.config.databaseIndex !== 0) {
                const selectReply = await this.sendCommand(["SELECT", String(this.config.databaseIndex)], signal);
                if (selectReply.type === "error")
                    throw formatRespError(selectReply.message);
                this.currentDb = this.config.databaseIndex;
            }
            else {
                this.currentDb = 0;
            }
        }
        catch (error) {
            await this.close();
            throw error;
        }
    }
    async sendCommand(args, signal) {
        const [reply] = await this.sendPipeline([args], signal);
        return reply;
    }
    async sendPipeline(commands, signal) {
        if (commands.length === 0)
            return [];
        throwIfQueryAborted(signal);
        if (!this.socket || this.socket.destroyed || this.closed) {
            throw new Error("Redis connection is closed.");
        }
        const encoded = Buffer.concat(commands.map((cmd) => encodeRespCommand(cmd)));
        const promises = [];
        const timerWaiters = [];
        for (let i = 0; i < commands.length; i += 1) {
            promises.push(new Promise((resolve, reject) => {
                const waiter = { resolve, reject };
                this.waiters.push(waiter);
                timerWaiters.push(waiter);
            }));
        }
        let timeoutId;
        let onAbort;
        const failPending = (error) => {
            for (const w of timerWaiters) {
                const idx = this.waiters.indexOf(w);
                if (idx >= 0)
                    this.waiters.splice(idx, 1);
                w.reject(error);
            }
        };
        try {
            const timeoutPromise = new Promise((_, reject) => {
                timeoutId = setTimeout(() => {
                    const err = new Error(`Redis command timed out after ${this.config.commandTimeoutMs}ms.`);
                    failPending(err);
                    this.socket?.destroy(err);
                    reject(err);
                }, this.config.commandTimeoutMs);
            });
            const abortPromise = signal
                ? new Promise((_, reject) => {
                    onAbort = () => {
                        const err = new Error("Redis query was cancelled.");
                        failPending(err);
                        this.socket?.destroy(err);
                        reject(err);
                    };
                    if (signal.aborted)
                        onAbort();
                    else
                        signal.addEventListener("abort", onAbort, { once: true });
                })
                : undefined;
            this.socket.write(encoded, (writeError) => {
                if (writeError) {
                    failPending(writeError instanceof Error ? writeError : new Error(String(writeError)));
                }
            });
            const allReplies = Promise.all(promises);
            const racers = [allReplies, timeoutPromise];
            if (abortPromise)
                racers.push(abortPromise);
            const results = await Promise.race(racers);
            for (let i = 0; i < commands.length; i += 1) {
                const cmd = commands[i];
                const reply = results[i];
                if ((cmd[0] ?? "").toUpperCase() === "SELECT" && reply.type !== "error" && cmd[1] !== undefined) {
                    const parsedDb = Number.parseInt(cmd[1], 10);
                    if (Number.isSafeInteger(parsedDb) && parsedDb >= 0) {
                        this.currentDb = parsedDb;
                    }
                }
            }
            return results;
        }
        finally {
            if (timeoutId)
                clearTimeout(timeoutId);
            if (signal && onAbort)
                signal.removeEventListener("abort", onAbort);
        }
    }
    async close() {
        this.closed = true;
        this.failAll(new Error("Redis connection closed."));
        const sock = this.socket;
        this.socket = undefined;
        if (sock && !sock.destroyed) {
            await new Promise((resolve) => {
                const fallback = setTimeout(() => {
                    if (!sock.destroyed)
                        sock.destroy();
                    resolve();
                }, 150);
                sock.once("close", () => {
                    clearTimeout(fallback);
                    resolve();
                });
                sock.end();
            });
        }
    }
    connectSocket(signal) {
        return new Promise((resolve, reject) => {
            let settled = false;
            let socket;
            const timer = setTimeout(() => {
                fail(new Error(`Timed out connecting to Redis at ${this.connectHost}:${this.connectPort}.`));
            }, this.config.connectTimeoutMs);
            const onAbort = () => {
                fail(new Error("Redis connection was cancelled."));
            };
            if (signal) {
                if (signal.aborted) {
                    clearTimeout(timer);
                    reject(new Error("Redis connection was cancelled."));
                    return;
                }
                signal.addEventListener("abort", onAbort, { once: true });
            }
            const cleanup = () => {
                clearTimeout(timer);
                if (signal)
                    signal.removeEventListener("abort", onAbort);
                socket.removeListener("error", onError);
                socket.removeListener("connect", onConnect);
                socket.removeListener("secureConnect", onConnect);
            };
            const fail = (err) => {
                if (settled)
                    return;
                settled = true;
                cleanup();
                if (socket && !socket.destroyed)
                    socket.destroy();
                reject(err);
            };
            const onError = (err) => fail(err);
            const onConnect = () => {
                if (settled)
                    return;
                settled = true;
                cleanup();
                resolve(socket);
            };
            if (this.config.tlsMode === "disable") {
                socket = net.connect({ host: this.connectHost, port: this.connectPort });
                socket.once("error", onError);
                socket.once("connect", onConnect);
            }
            else {
                const ca = this.config.tlsCaCertificates?.map((item) => item.pem).filter(Boolean);
                const originalHost = this.config.host;
                const tlsOpts = {
                    host: this.connectHost,
                    port: this.connectPort,
                    rejectUnauthorized: this.config.tlsMode !== "require",
                    ...(ca?.length ? { ca } : {}),
                    ...(this.config.tlsClientCertificate
                        ? {
                            cert: this.config.tlsClientCertificate.cert,
                            key: this.config.tlsClientCertificate.key,
                            ...(this.config.tlsClientCertificate.passphrase
                                ? { passphrase: this.config.tlsClientCertificate.passphrase }
                                : {}),
                        }
                        : {}),
                    ...(!isIP(originalHost) ? { servername: originalHost } : {}),
                    ...(this.config.tlsMode === "verify-ca"
                        ? { checkServerIdentity: () => undefined }
                        : this.config.tlsMode === "verify-full" && this.connectHost !== originalHost
                            ? { checkServerIdentity: (_host, cert) => tls.checkServerIdentity(originalHost, cert) }
                            : {}),
                };
                socket = tls.connect(tlsOpts);
                socket.once("error", onError);
                socket.once("secureConnect", onConnect);
            }
        });
    }
    bindSocket(socket) {
        socket.on("data", (chunk) => {
            try {
                const frames = this.decoder.push(chunk);
                for (const frame of frames) {
                    const waiter = this.waiters.shift();
                    waiter?.resolve(frame);
                }
            }
            catch (error) {
                const err = error instanceof Error ? error : new Error(String(error));
                this.failAll(err);
                socket.destroy(err);
            }
        });
        socket.on("error", (err) => {
            this.failAll(err);
        });
        socket.on("close", () => {
            this.closed = true;
            this.failAll(new Error("Redis connection closed unexpectedly."));
        });
    }
    failAll(error) {
        while (this.waiters.length > 0) {
            const waiter = this.waiters.shift();
            waiter?.reject(error);
        }
    }
}
export class RedisAdapter {
    rawConfig;
    resolved;
    sshManager = new SshTunnelManager();
    session;
    mutex = Promise.resolve();
    closed = false;
    constructor(rawConfig) {
        this.rawConfig = rawConfig;
        this.resolved = resolveRedisConfig(rawConfig);
    }
    withLock(task) {
        const run = this.mutex.then(task, task);
        this.mutex = run.then(() => undefined, () => undefined);
        return run;
    }
    async ensureSession(signal) {
        if (this.closed) {
            throw new Error("RedisAdapter has been closed.");
        }
        if (this.session?.isOpen)
            return this.session;
        let connectHost = this.resolved.host;
        let connectPort = this.resolved.port;
        if (this.resolved.ssh) {
            const endpoint = await this.sshManager.endpointFor("redis", this.resolved.ssh, { host: this.resolved.host, port: this.resolved.port });
            connectHost = endpoint.host;
            connectPort = endpoint.port;
        }
        const session = new RedisSocketSession(this.resolved, connectHost, connectPort);
        await session.open(signal);
        this.session = session;
        return session;
    }
    async selectDb(session, dbIndex, signal) {
        if (session.activeDb === dbIndex)
            return;
        const reply = await session.sendCommand(["SELECT", String(dbIndex)], signal);
        if (reply.type === "error")
            throw formatRespError(reply.message);
    }
    async testConnection() {
        return this.withLock(async () => {
            const started = Date.now();
            const session = await this.ensureSession();
            await this.selectDb(session, this.resolved.databaseIndex);
            const [pingReply, infoReply] = await session.sendPipeline([["PING"], ["INFO", "server"]]);
            if (pingReply?.type === "error")
                throw formatRespError(pingReply.message);
            if (infoReply?.type === "error")
                throw formatRespError(infoReply.message);
            let version = "unknown";
            const infoText = infoReply ? respToString(infoReply) ?? "" : "";
            for (const item of parseInfoText(infoText)) {
                if (item.key === "redis_version") {
                    version = item.value;
                    break;
                }
            }
            return {
                database: `db${session.activeDb}`,
                serverVersion: `Redis ${version}`,
                latencyMs: Math.max(0, Date.now() - started),
            };
        });
    }
    async query(sql, _parameters = [], options = {}) {
        throwIfQueryAborted(options.signal);
        const commands = splitRedisCommands(sql);
        if (commands.length === 0) {
            throw new Error("Redis command input is empty.");
        }
        for (const cmd of commands) {
            assertNotBlockingCommand(cmd);
        }
        const maxRows = options.preview ? WEB_PREVIEW_MAX_ROWS : WEB_FULL_MAX_ROWS;
        return this.withLock(async () => {
            const session = await this.ensureSession(options.signal);
            await this.selectDb(session, this.resolved.databaseIndex, options.signal);
            let lastResult;
            try {
                for (const cmd of commands) {
                    const startedMs = Date.now();
                    const reply = await session.sendCommand(cmd, options.signal);
                    lastResult = normalizeRedisReply(cmd, reply, maxRows, startedMs);
                }
                return lastResult;
            }
            finally {
                if (session.isOpen && session.activeDb !== this.resolved.databaseIndex) {
                    await this.selectDb(session, this.resolved.databaseIndex).catch(() => undefined);
                }
            }
        });
    }
    async *queryStream(sql, parameters = [], options = {}) {
        const result = await this.query(sql, parameters, { signal: options.signal, preview: false });
        yield* batchBufferedQueryResult(result, options);
    }
    async updateRows() {
        throw new Error("Redis does not support SQL row-level UPDATE transactions.");
    }
    async listDatabases() {
        return this.withLock(async () => {
            const session = await this.ensureSession();
            let configuredCount = 16;
            try {
                const cfgReply = await session.sendCommand(["CONFIG", "GET", "databases"]);
                if (cfgReply.type === "array" && cfgReply.value && cfgReply.value.length >= 2) {
                    const parsed = Number.parseInt(respToString(cfgReply.value[1]) ?? "", 10);
                    if (Number.isSafeInteger(parsed) && parsed > 0) {
                        configuredCount = parsed;
                    }
                }
            }
            catch {
                // CONFIG may be restricted via ACL on managed Redis; fall back to 16.
            }
            let maxKeyspaceDb = -1;
            try {
                const infoReply = await session.sendCommand(["INFO", "keyspace"]);
                if (infoReply.type === "bulk" && infoReply.value) {
                    for (const item of parseInfoText(infoReply.value.toString("utf8"))) {
                        const match = item.key.match(/^db(\d+)$/i);
                        if (match) {
                            const idx = Number.parseInt(match[1], 10);
                            if (Number.isSafeInteger(idx) && idx > maxKeyspaceDb)
                                maxKeyspaceDb = idx;
                        }
                    }
                }
            }
            catch {
                // Ignore if INFO keyspace is restricted.
            }
            const maxDb = Math.max(configuredCount - 1, 15, maxKeyspaceDb, this.resolved.databaseIndex);
            return Array.from({ length: maxDb + 1 }, (_, index) => `db${index}`);
        });
    }
    async listSchemas() {
        return this.listDatabases();
    }
    async listTables(schema, options) {
        const dbIndex = schema ? parseRedisDatabaseIndex(schema) : this.resolved.databaseIndex;
        const dbName = `db${dbIndex}`;
        const rawLimit = normalizeTableListLimit(options?.limit);
        const effectiveLimit = rawLimit === 0 ? Number.MAX_SAFE_INTEGER : rawLimit;
        return this.withLock(async () => {
            const session = await this.ensureSession();
            const previousDb = session.activeDb;
            await this.selectDb(session, dbIndex);
            try {
                const seen = new Set();
                const tables = [];
                let cursor = "0";
                do {
                    const scanReply = await session.sendCommand(["SCAN", cursor, "MATCH", "*", "COUNT", String(SCAN_BATCH_COUNT)]);
                    if (scanReply.type === "error")
                        throw formatRespError(scanReply.message);
                    if (scanReply.type !== "array" || !scanReply.value || scanReply.value.length < 2)
                        break;
                    cursor = respToString(scanReply.value[0]) ?? "0";
                    const keysReply = scanReply.value[1];
                    const rawKeys = keysReply.type === "array" && keysReply.value ? keysReply.value : [];
                    const freshKeys = [];
                    for (const item of rawKeys) {
                        const key = respToString(item);
                        if (key !== null && !seen.has(key)) {
                            seen.add(key);
                            freshKeys.push(key);
                        }
                    }
                    for (let i = 0; i < freshKeys.length && tables.length < effectiveLimit; i += TYPE_PIPELINE_CHUNK) {
                        const slice = freshKeys.slice(i, i + TYPE_PIPELINE_CHUNK);
                        const typeReplies = await session.sendPipeline(slice.map((key) => ["TYPE", key]));
                        for (let j = 0; j < slice.length && tables.length < effectiveLimit; j += 1) {
                            const typeReply = typeReplies[j];
                            if (typeReply.type === "error")
                                continue;
                            const keyType = (respToString(typeReply) ?? "none").toLowerCase();
                            if (keyType === "none")
                                continue;
                            tables.push({
                                schema: dbName,
                                name: slice[j],
                                type: "table",
                                comment: `type=${keyType}`,
                            });
                        }
                    }
                } while (cursor !== "0" && tables.length < effectiveLimit);
                return tables.sort((a, b) => a.name.localeCompare(b.name));
            }
            finally {
                if (session.isOpen && session.activeDb !== previousDb) {
                    await this.selectDb(session, previousDb).catch(() => undefined);
                }
            }
        });
    }
    async findTable(table, schema) {
        if (!table)
            return undefined;
        const dbIndex = schema ? parseRedisDatabaseIndex(schema) : this.resolved.databaseIndex;
        const dbName = `db${dbIndex}`;
        return this.withLock(async () => {
            const session = await this.ensureSession();
            const previousDb = session.activeDb;
            await this.selectDb(session, dbIndex);
            try {
                const reply = await session.sendCommand(["TYPE", table]);
                if (reply.type === "error")
                    throw formatRespError(reply.message);
                const keyType = (respToString(reply) ?? "none").toLowerCase();
                if (keyType === "none")
                    return undefined;
                return {
                    schema: dbName,
                    name: table,
                    type: "table",
                    comment: `type=${keyType}`,
                };
            }
            finally {
                if (session.isOpen && session.activeDb !== previousDb) {
                    await this.selectDb(session, previousDb).catch(() => undefined);
                }
            }
        });
    }
    async listTablePartitions() {
        return [];
    }
    async listFunctions() {
        return [];
    }
    async getTableColumns(table, schema) {
        const dbIndex = schema ? parseRedisDatabaseIndex(schema) : this.resolved.databaseIndex;
        return this.withLock(async () => {
            const session = await this.ensureSession();
            const previousDb = session.activeDb;
            await this.selectDb(session, dbIndex);
            try {
                const [typeReply, ttlReply, encodingReply] = await session.sendPipeline([
                    ["TYPE", table],
                    ["TTL", table],
                    ["OBJECT", "ENCODING", table],
                ]);
                if (typeReply?.type === "error")
                    throw formatRespError(typeReply.message);
                const keyType = (typeReply ? respToString(typeReply) : "none")?.toLowerCase() ?? "none";
                if (keyType === "none")
                    return [];
                const ttl = ttlReply && ttlReply.type !== "error" ? String(respToScalar(ttlReply) ?? "-1") : "-1";
                const encoding = encodingReply && encodingReply.type !== "error"
                    ? respToString(encodingReply)
                    : null;
                let lengthCmd;
                if (keyType === "string")
                    lengthCmd = ["STRLEN", table];
                else if (keyType === "hash")
                    lengthCmd = ["HLEN", table];
                else if (keyType === "list")
                    lengthCmd = ["LLEN", table];
                else if (keyType === "set")
                    lengthCmd = ["SCARD", table];
                else if (keyType === "zset")
                    lengthCmd = ["ZCARD", table];
                else if (keyType === "stream")
                    lengthCmd = ["XLEN", table];
                let lengthValue = null;
                if (lengthCmd) {
                    const lenReply = await session.sendCommand(lengthCmd);
                    if (lenReply.type !== "error") {
                        lengthValue = respToString(lenReply);
                    }
                }
                const columns = [
                    {
                        name: "key",
                        dataType: "string",
                        nullable: false,
                        defaultValue: table,
                        primaryKey: true,
                        ordinalPosition: 1,
                    },
                    {
                        name: "type",
                        dataType: keyType,
                        nullable: false,
                        defaultValue: keyType,
                        primaryKey: false,
                        ordinalPosition: 2,
                    },
                    {
                        name: "ttl_seconds",
                        dataType: "integer",
                        nullable: false,
                        defaultValue: ttl,
                        primaryKey: false,
                        ordinalPosition: 3,
                    },
                    {
                        name: "length",
                        dataType: "integer",
                        nullable: true,
                        defaultValue: lengthValue,
                        primaryKey: false,
                        ordinalPosition: 4,
                    },
                    {
                        name: "encoding",
                        dataType: "string",
                        nullable: true,
                        defaultValue: encoding,
                        primaryKey: false,
                        ordinalPosition: 5,
                    },
                ];
                if (keyType === "hash") {
                    const hscanReply = await session.sendCommand(["HSCAN", table, "0", "COUNT", "50"]);
                    if (hscanReply.type === "array" && hscanReply.value && hscanReply.value.length >= 2) {
                        const pairArray = hscanReply.value[1];
                        if (pairArray.type === "array" && pairArray.value) {
                            const sampleLimit = Math.min(pairArray.value.length, 100);
                            for (let i = 0; i < sampleLimit; i += 2) {
                                const fieldName = respToString(pairArray.value[i]) ?? "";
                                const fieldValue = i + 1 < pairArray.value.length ? respToString(pairArray.value[i + 1]) : null;
                                columns.push({
                                    name: `field:${fieldName}`,
                                    dataType: "hash-field",
                                    nullable: true,
                                    defaultValue: fieldValue,
                                    primaryKey: false,
                                    ordinalPosition: columns.length + 1,
                                });
                            }
                        }
                    }
                }
                return columns;
            }
            finally {
                if (session.isOpen && session.activeDb !== previousDb) {
                    await this.selectDb(session, previousDb).catch(() => undefined);
                }
            }
        });
    }
    async getTableForeignKeys() {
        return [];
    }
    async getTableIndexes() {
        return [];
    }
    async readTable(table, schema, limit = WEB_PREVIEW_MAX_ROWS) {
        const dbIndex = schema ? parseRedisDatabaseIndex(schema) : this.resolved.databaseIndex;
        const safeLimit = Math.max(1, Math.min(WEB_PREVIEW_MAX_ROWS, Math.floor(limit)));
        return this.withLock(async () => {
            const session = await this.ensureSession();
            const previousDb = session.activeDb;
            await this.selectDb(session, dbIndex);
            try {
                const startedMs = Date.now();
                const typeReply = await session.sendCommand(["TYPE", table]);
                if (typeReply.type === "error")
                    throw formatRespError(typeReply.message);
                const keyType = (respToString(typeReply) ?? "none").toLowerCase();
                let cmdArgs;
                switch (keyType) {
                    case "string":
                        cmdArgs = ["GET", table];
                        break;
                    case "hash":
                        cmdArgs = ["HSCAN", table, "0", "COUNT", String(safeLimit)];
                        break;
                    case "list":
                        cmdArgs = ["LRANGE", table, "0", String(safeLimit - 1)];
                        break;
                    case "set":
                        cmdArgs = ["SSCAN", table, "0", "COUNT", String(safeLimit)];
                        break;
                    case "zset":
                        cmdArgs = ["ZRANGE", table, "0", String(safeLimit - 1), "WITHSCORES"];
                        break;
                    case "stream":
                        cmdArgs = ["XRANGE", table, "-", "+", "COUNT", String(safeLimit)];
                        break;
                    default:
                        return normalizeRedisReply(["TYPE", table], typeReply, safeLimit, startedMs);
                }
                const reply = await session.sendCommand(cmdArgs);
                return normalizeRedisReply(cmdArgs, reply, safeLimit, startedMs);
            }
            finally {
                if (session.isOpen && session.activeDb !== previousDb) {
                    await this.selectDb(session, previousDb).catch(() => undefined);
                }
            }
        });
    }
    async readTablePage() {
        throw new Error("Redis does not support relational table transfer pages.");
    }
    async createTable() {
        throw new Error("Redis keys cannot be created through the relational table importer.");
    }
    async insertRows() {
        throw new Error("Redis does not support relational row insertion.");
    }
    async close() {
        this.closed = true;
        await this.withLock(async () => {
            if (this.session) {
                await this.session.close();
                this.session = undefined;
            }
            await this.sshManager.closeAll();
        });
    }
}
//# sourceMappingURL=redis.js.map