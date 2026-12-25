import net from "node:net";
import { parseMongoUri } from "./mongodb.js";
const DEFAULT_PROBE_TIMEOUT_MS = 2_500;
const MONGO_MIN_WIRE_VERSION = 8; // MongoDB 4.2+ required by mongodb Node driver v7
const ENGINE_LABELS = {
    mongodb: "MongoDB",
    postgres: "PostgreSQL",
    mysql: "MySQL",
    mariadb: "MariaDB",
    sqlserver: "SQL Server",
    oracle: "Oracle",
    redis: "Redis",
    sqlite: "SQLite",
    duckdb: "DuckDB",
    clickhouse: "ClickHouse",
    trino: "Trino",
    elasticsearch: "Elasticsearch",
    dm8: "达梦 DM8",
    oceanbase: "OceanBase",
    greenplum: "Greenplum",
    tdengine: "TDengine",
    qdrant: "Qdrant",
    milvus: "Milvus",
    neo4j: "Neo4j",
};
const DEFAULT_PORTS = {
    mongodb: 27017,
    postgres: 5432,
    mysql: 3306,
    mariadb: 3306,
    sqlserver: 1433,
    oracle: 1521,
    redis: 6379,
    clickhouse: 8123,
    trino: 8080,
    elasticsearch: 9200,
    oceanbase: 2881,
    greenplum: 5432,
    tdengine: 6041,
    qdrant: 6333,
    milvus: 19530,
    neo4j: 7474,
};
function engineLabel(engine) {
    return ENGINE_LABELS[engine.toLowerCase()] ?? engine;
}
function stripIpv6Brackets(host) {
    return host.startsWith("[") && host.endsWith("]") ? host.slice(1, -1) : host;
}
function splitHostPort(entry, defaultPort) {
    const trimmed = entry.trim();
    if (!trimmed)
        return undefined;
    if (trimmed.startsWith("[")) {
        const match = /^\[([^\]]+)\](?::(\d+))?$/.exec(trimmed);
        if (!match)
            return undefined;
        const port = match[2] ? Number(match[2]) : defaultPort;
        return Number.isInteger(port) && port >= 1 && port <= 65535
            ? { host: match[1], port }
            : undefined;
    }
    const colonIndex = trimmed.lastIndexOf(":");
    if (colonIndex >= 0) {
        const host = trimmed.slice(0, colonIndex).trim();
        const portText = trimmed.slice(colonIndex + 1).trim();
        const port = Number(portText);
        if (!host || !/^\d+$/.test(portText) || !Number.isInteger(port) || port < 1 || port > 65535) {
            return undefined;
        }
        return { host, port };
    }
    return { host: trimmed, port: defaultPort };
}
function classifyNetworkCode(codeOrMessage) {
    const text = codeOrMessage.toUpperCase();
    if (text.includes("EHOSTUNREACH") || text.includes("ENETUNREACH") || text.includes("NO ROUTE TO HOST")) {
        return "host_unreachable";
    }
    if (text.includes("ECONNREFUSED") || text.includes("CONNECTION REFUSED")) {
        return "refused";
    }
    if (text.includes("ETIMEDOUT") || text.includes("TIMED OUT") || text.includes("TIMEOUT")) {
        return "timeout";
    }
    if (text.includes("ENOTFOUND")
        || text.includes("EAI_AGAIN")
        || text.includes("EAI_NONAME")
        || text.includes("GETADDRINFO")
        || text.includes("UNKNOWN HOST")
        || text.includes("NO SUCH HOST")) {
        return "dns_error";
    }
    return undefined;
}
function probeStatusLabel(probe) {
    switch (probe.status) {
        case "reachable":
            return `✓ TCP 可达（${probe.latencyMs} ms）`;
        case "refused":
            return "✗ 端口拒绝连接（ECONNREFUSED）";
        case "host_unreachable":
            return "✗ 路由不可达（No route to host / EHOSTUNREACH）";
        case "timeout":
            return `✗ 连接超时（>${probe.latencyMs} ms）`;
        case "dns_error":
            return "✗ DNS 解析失败（域名无法解析）";
        default:
            return `✗ 不可达（${probe.code ?? probe.message ?? "未知网络错误"}）`;
    }
}
export function probeTcpHost(host, port, timeoutMs = DEFAULT_PROBE_TIMEOUT_MS) {
    const cleanHost = stripIpv6Brackets(host.trim());
    const started = Date.now();
    return new Promise((resolve) => {
        let settled = false;
        const finish = (status, code, message) => {
            if (settled)
                return;
            settled = true;
            socket.destroy();
            resolve({
                host: cleanHost,
                port,
                status,
                latencyMs: Math.max(0, Date.now() - started),
                code,
                message,
            });
        };
        const socket = net.createConnection({ host: cleanHost, port });
        socket.setTimeout(timeoutMs);
        socket.once("connect", () => finish("reachable"));
        socket.once("timeout", () => finish("timeout", "ETIMEDOUT", `Timed out after ${timeoutMs} ms`));
        socket.once("error", (err) => {
            const code = err.code;
            const classified = classifyNetworkCode(`${code ?? ""} ${err.message ?? ""}`) ?? "error";
            finish(classified, code, err.message);
        });
    });
}
export function formatMongoUriValidationError(error) {
    const raw = error instanceof Error ? error.message : String(error ?? "");
    const lower = raw.toLowerCase();
    const example = "正确格式示例：mongodb://user:password@host1:27017,host2:27017/mydb?authSource=admin&replicaSet=rs0";
    let reason = "MongoDB URI 格式无效。";
    if (lower.includes("must use mongodb://")) {
        reason = "MongoDB URI 协议头错误，必须以 mongodb:// 或 mongodb+srv:// 开头。";
    }
    else if (lower.includes("whitespace")) {
        reason = "MongoDB URI 中包含未转义的空格或换行符。";
    }
    else if (lower.includes("at least one host")) {
        reason = "MongoDB URI 缺少主机地址（若密码包含 @、:、/、? 等特殊字符，请先进行 URL 编码，例如 @ 写为 %40）。";
    }
    else if (lower.includes("empty host")) {
        reason = "MongoDB URI 主机列表中存在空节点（例如末尾多写了逗号）。";
    }
    else if (lower.includes("invalid port") || lower.includes("invalid host or port")) {
        reason = "MongoDB URI 中存在非法的主机名或端口（端口必须是 1–65535 的整数；若密码包含 : 请编码为 %3A）。";
    }
    else if (lower.includes("invalid ipv6")) {
        reason = "MongoDB URI 中的 IPv6 地址格式无效（需使用方括号包裹，例如 [::1]:27017）。";
    }
    else if (lower.includes("exactly one host")) {
        reason = "mongodb+srv:// 协议只能填写一个 DNS 域名，多节点地址请改用 mongodb://。";
    }
    return `${reason}\n${example}`;
}
function redactCredentials(text) {
    return text.replace(/(mongodb(?:\+srv)?|postgres(?:ql)?|mysql|mariadb|redis(?:s)?|mssql|sqlserver):\/\/[^/@\s]+@/gi, "$1://***@");
}
function extractReplicaSetFromUri(uri) {
    const qIndex = uri.indexOf("?");
    if (qIndex < 0)
        return undefined;
    const query = uri.slice(qIndex + 1).split("#", 1)[0] ?? "";
    try {
        const value = new URLSearchParams(query).get("replicaSet");
        return value?.trim() || undefined;
    }
    catch {
        return undefined;
    }
}
function extractMongoServers(error) {
    if (!error || typeof error !== "object")
        return [];
    const reason = error.reason;
    if (!reason || typeof reason !== "object")
        return [];
    const servers = reason.servers;
    if (!(servers instanceof Map))
        return [];
    const results = [];
    for (const [address, desc] of servers.entries()) {
        if (!desc || typeof desc !== "object")
            continue;
        const d = desc;
        results.push({
            address: String(address),
            type: d.type,
            setName: d.setName,
            maxWireVersion: typeof d.maxWireVersion === "number" ? d.maxWireVersion : undefined,
            errorText: d.error?.message,
            errorCode: d.error?.code,
        });
    }
    return results;
}
function isAuthError(text) {
    const lower = text.toLowerCase();
    return lower.includes("authentication failed")
        || lower.includes("auth failed")
        || lower.includes("invalid password")
        || lower.includes("wrongpass")
        || lower.includes("noauth")
        || lower.includes("password authentication failed")
        || lower.includes("access denied for user")
        || lower.includes("login failed for user")
        || lower.includes("ora-01017")
        || lower.includes("code 18")
        || lower.includes("sasl")
        || lower.includes("unauthorized")
        || lower.includes("401");
}
function isTlsError(text) {
    const lower = text.toLowerCase();
    return lower.includes("self signed certificate")
        || lower.includes("unable to verify")
        || lower.includes("certificate")
        || lower.includes("ssl")
        || lower.includes("tls")
        || lower.includes("err_tls");
}
function isMissingDatabaseError(text) {
    const lower = text.toLowerCase();
    return /database ".*" does not exist/.test(lower)
        || lower.includes("unknown database")
        || lower.includes("ora-12514")
        || lower.includes("ora-12505")
        || lower.includes("cannot open database");
}
export async function diagnoseMongoConnectionError(error, uri, timeoutMs = 8_000, probeFn = probeTcpHost) {
    const rawMessage = redactCredentials(error instanceof Error ? error.message : String(error ?? "未知错误"));
    const lower = rawMessage.toLowerCase();
    if (lower.includes("invalid scheme") || lower.includes("uri malformed") || lower.includes("unrecognized option")) {
        return `${formatMongoUriValidationError(error)}\n原始信息：${rawMessage}`;
    }
    let parsedHosts = [];
    let replicaSet;
    let isSrv = false;
    try {
        const parsed = parseMongoUri(uri);
        parsedHosts = parsed.hosts;
        isSrv = parsed.protocol === "mongodb+srv:";
        replicaSet = extractReplicaSetFromUri(uri);
    }
    catch {
        return formatMongoUriValidationError(error);
    }
    if (isAuthError(rawMessage)) {
        return [
            "MongoDB 认证失败",
            `原始信息：${rawMessage}`,
            "",
            "可能原因与建议：",
            "1. 请检查用户名和密码是否正确；若密码含 @、:、/、? 等字符，需 URL 编码（如 @ 写为 %40）。",
            "2. 请核对 authSource（常见为 admin 或业务库名）与 authMechanism（如 SCRAM-SHA-1 / SCRAM-SHA-256）。",
        ].join("\n");
    }
    if (isTlsError(rawMessage)) {
        return [
            "MongoDB TLS/SSL 握手或证书校验失败",
            `原始信息：${rawMessage}`,
            "",
            "建议：确认服务端是否启用 TLS，并检查 URI 中的 tls / ssl / tlsAllowInvalidCertificates 参数与 CA 证书配置。",
        ].join("\n");
    }
    const servers = extractMongoServers(error);
    const isSelectionTimeout = lower.includes("server selection timed out")
        || (error instanceof Error && error.name === "MongoServerSelectionError");
    if (!isSelectionTimeout && servers.length === 0) {
        return diagnoseDatabaseConnectionError(error, {
            engine: "mongodb",
            uri,
            timeoutMs,
        }, probeFn);
    }
    // Prefer server descriptions reported by the driver; run lightweight TCP probes
    // for seed hosts when driver errors are missing/generic or incomplete.
    const serverLines = [];
    const incompatibleServers = [];
    const mismatchedSetNames = new Set();
    const reachableAddresses = new Set();
    const unreachableCountRef = { count: 0 };
    if (servers.length > 0) {
        const needProbe = servers.some((s) => !s.errorText && s.type === "Unknown");
        const probes = new Map();
        if (needProbe && !isSrv) {
            const targets = servers
                .map((s) => splitHostPort(s.address, 27017))
                .filter((t) => Boolean(t));
            const results = await Promise.all(targets.map((t) => probeFn(t.host, t.port, DEFAULT_PROBE_TIMEOUT_MS)));
            for (const r of results)
                probes.set(`${r.host}:${r.port}`, r);
        }
        for (const s of servers) {
            if (typeof s.maxWireVersion === "number" && s.maxWireVersion > 0 && s.maxWireVersion < MONGO_MIN_WIRE_VERSION) {
                incompatibleServers.push(s);
            }
            if (replicaSet && s.setName && s.setName !== replicaSet) {
                mismatchedSetNames.add(s.setName);
            }
            if (s.type && s.type !== "Unknown") {
                reachableAddresses.add(s.address);
                serverLines.push(`- ${s.address}  ✓ 已连接（节点类型：${s.type}${s.setName ? `，副本集：${s.setName}` : ""}）`);
            }
            else if (s.errorText || s.errorCode) {
                const netStatus = classifyNetworkCode(`${s.errorCode ?? ""} ${s.errorText ?? ""}`);
                if (netStatus) {
                    unreachableCountRef.count += 1;
                    serverLines.push(`- ${s.address}  ${probeStatusLabel({ host: s.address, port: 0, status: netStatus, latencyMs: DEFAULT_PROBE_TIMEOUT_MS, code: s.errorCode, message: s.errorText })}`);
                }
                else {
                    serverLines.push(`- ${s.address}  ✗ ${redactCredentials(s.errorText ?? s.errorCode ?? "未知错误")}`);
                }
            }
            else {
                const probe = probes.get(s.address);
                if (probe) {
                    if (probe.status === "reachable")
                        reachableAddresses.add(s.address);
                    else
                        unreachableCountRef.count += 1;
                    serverLines.push(`- ${s.address}  ${probeStatusLabel(probe)}`);
                }
                else {
                    serverLines.push(`- ${s.address}  ? 未返回节点状态`);
                }
            }
        }
    }
    else if (!isSrv && parsedHosts.length > 0) {
        const targets = parsedHosts
            .map((entry) => splitHostPort(entry, 27017))
            .filter((t) => Boolean(t));
        const results = await Promise.all(targets.map((t) => probeFn(t.host, t.port, DEFAULT_PROBE_TIMEOUT_MS)));
        for (const r of results) {
            const addr = `${r.host}:${r.port}`;
            if (r.status === "reachable")
                reachableAddresses.add(addr);
            else
                unreachableCountRef.count += 1;
            serverLines.push(`- ${addr}  ${probeStatusLabel(r)}`);
        }
    }
    const totalCount = serverLines.length;
    let headline = `MongoDB 连接超时（${timeoutMs} ms，无法选中可用节点）`;
    if (incompatibleServers.length > 0) {
        headline = `MongoDB 服务端版本与当前驱动不兼容（连接超时，${timeoutMs} ms）`;
    }
    else if (mismatchedSetNames.size > 0 && replicaSet) {
        headline = `MongoDB 副本集名称不匹配（期望 ${replicaSet}，实际 ${[...mismatchedSetNames].join(" / ")}）`;
    }
    else if (totalCount > 0 && unreachableCountRef.count === totalCount) {
        headline = `MongoDB 所有节点均不可达（连接超时，${timeoutMs} ms）`;
    }
    else if (totalCount > 1 && reachableAddresses.size > 0 && unreachableCountRef.count > 0) {
        headline = `MongoDB 副本集节点部分不可达（连接超时，${timeoutMs} ms）`;
    }
    const hints = [];
    if (incompatibleServers.length > 0) {
        hints.push(`当前 web 版内置 mongodb 驱动 v7 最低支持 MongoDB 4.2（wireVersion ≥ ${MONGO_MIN_WIRE_VERSION}）；检测到服务端 maxWireVersion = ${incompatibleServers.map((s) => s.maxWireVersion).join("/")}。请确认服务端版本或使用兼容驱动版本。`);
    }
    if (mismatchedSetNames.size > 0 && replicaSet) {
        hints.push(`请将 URI 中的 replicaSet=${replicaSet} 改为实际副本集名（${[...mismatchedSetNames].join(" / ")}）。`);
    }
    if (totalCount > 1 && reachableAddresses.size > 0 && unreachableCountRef.count > 0) {
        hints.push(`当前仅 ${reachableAddresses.size}/${totalCount} 个节点可达；若主节点（Primary）位于不可达节点上，replicaSet 模式将无法完成选主。`);
        hints.push("请联系网络/运维排查不可达节点的 27017 端口路由与防火墙策略。");
        hints.push("如需临时验证连通性，可仅保留可达节点并移除 replicaSet 参数、加上 directConnection=true（直连单个节点，注意区分主从）。");
    }
    else if (totalCount > 0 && unreachableCountRef.count === totalCount) {
        hints.push("请检查网络/VPN、防火墙放行规则及 MongoDB 服务是否已启动并监听对应地址。");
    }
    else if (replicaSet && reachableAddresses.size > 0) {
        hints.push("若部分节点可达但仍无法选主，请检查副本集 hello 返回的成员主机名是否能在本机解析，以及当前是否存在健康 Primary。");
    }
    if (hints.length === 0) {
        hints.push("请检查网络连通性、副本集名称、服务端版本（web 版要求 MongoDB 4.2+）与端口防火墙配置。");
    }
    const sections = [headline];
    if (serverLines.length > 0) {
        sections.push("", "节点状态：", ...serverLines);
    }
    sections.push("", "可能原因与建议：", ...hints.map((h, i) => `${i + 1}. ${h}`));
    return sections.join("\n");
}
export async function diagnoseDatabaseConnectionError(error, target, probeFn = probeTcpHost) {
    const label = engineLabel(target.engine);
    const rawMessage = redactCredentials(error instanceof Error ? error.message : String(error ?? "未知错误"));
    const engine = target.engine.toLowerCase();
    if (engine === "sqlite" || engine === "duckdb") {
        return [
            `${label} 文件打开失败`,
            `原始信息：${rawMessage}`,
            "建议：请检查文件路径是否存在、是否包含非法字符以及当前账号是否有读写权限。",
        ].join("\n");
    }
    if (isAuthError(rawMessage)) {
        const hints = ["请检查用户名和密码是否正确。"];
        if (engine === "postgres")
            hints.push("检查 PostgreSQL pg_hba.conf 是否允许当前来源 IP 与认证方式。");
        if (engine === "mysql" || engine === "mariadb")
            hints.push("检查该用户是否授权从当前 IP 访问（如 'user'@'%'）。");
        if (engine === "sqlserver")
            hints.push("确认 SQL Server 已启用 SQL 身份验证模式。");
        if (engine === "oracle")
            hints.push("核对 Oracle 用户名、密码及账号是否被锁定。");
        if (engine === "redis")
            hints.push("核对 Redis 密码 / ACL 用户名及 URI 中的凭据编码。");
        return [
            `${label} 认证失败`,
            `原始信息：${rawMessage}`,
            "",
            "可能原因与建议：",
            ...hints.map((h, i) => `${i + 1}. ${h}`),
        ].join("\n");
    }
    if (isMissingDatabaseError(rawMessage)) {
        return [
            `${label} 目标数据库或服务名不存在`,
            `原始信息：${rawMessage}`,
            "建议：请检查默认数据库 / 服务名拼写（例如 PostgreSQL 数据库名、Oracle 服务名 FREEPDB1）。",
        ].join("\n");
    }
    if (isTlsError(rawMessage)) {
        return [
            `${label} TLS/SSL 握手或证书校验失败`,
            `原始信息：${rawMessage}`,
            "建议：请检查 TLS 模式（关闭/优先/必需/校验证书）、自签名证书选项及 CA 证书路径。",
        ].join("\n");
    }
    const netStatus = classifyNetworkCode(rawMessage);
    const host = target.host?.trim();
    const port = target.port ?? DEFAULT_PORTS[engine];
    if (netStatus && host && port) {
        const probe = await probeFn(host, port, DEFAULT_PROBE_TIMEOUT_MS);
        const headline = netStatus === "dns_error" ? `${label} 主机名解析失败`
            : netStatus === "refused" ? `${label} 端口拒绝连接`
                : netStatus === "host_unreachable" ? `${label} 路由不可达`
                    : `${label} 连接超时`;
        return [
            headline,
            `目标节点：${probe.host}:${probe.port}  ${probeStatusLabel(probe)}`,
            `原始信息：${rawMessage}`,
            "",
            "可能原因与建议：",
            "1. 请确认主机地址和端口是否正确，以及目标数据库服务是否已启动。",
            "2. 请检查本机网络/VPN 及防火墙策略是否放行该端口。",
        ].join("\n");
    }
    return `${label} 连接失败：${rawMessage}`;
}
//# sourceMappingURL=connection-diagnostics.js.map