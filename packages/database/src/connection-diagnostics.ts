import { MongoClient } from "mongodb";

class InvalidMongoUri extends Error {}

export function formatMongoUriValidationError(error: unknown): string {
  return error instanceof InvalidMongoUri ? error.message :
    "MongoDB URI 无效。请检查主机列表、端口和数据库名，并对用户名或密码中的特殊字符进行百分号编码。";
}

export function parseMongoUri(input: string) {
  const uri = input.trim();
  const prefix = /^(mongodb(?:\+srv)?):\/\//i.exec(uri);
  if (!prefix) throw new InvalidMongoUri("MongoDB URI 必须以 mongodb:// 或 mongodb+srv:// 开头。");
  try {
    // The driver validates credentials, seeds and SRV options synchronously.
    // Never expose raw credentials, query strings or parser exceptions to IPC.
    const { hosts, srvHost, dbName } = new MongoClient(uri).options;
    const hostList = srvHost || hosts.map(String).join(",");
    if (!hostList) throw new Error();
    const hasDatabase = /^[^/?]+\/[^/?]/.test(uri.slice(prefix[0].length));
    return { protocol: prefix[1].toLowerCase() + ":", hostList, database: hasDatabase ? dbName : undefined };
  } catch {
    throw new InvalidMongoUri(formatMongoUriValidationError(undefined));
  }
}

interface DiagnosticTarget {
  engine: string;
  host?: string;
  port?: number;
  database?: string;
  path?: string;
  timeoutMs?: number;
}

// Classify the driver's existing error without re-probing the endpoint or
// copying potentially credential-bearing driver messages into the UI.
function reason(error: unknown): string {
  let description = "";
  for (let i = 0; i < 4 && error; i++) {
    const item = error as { code?: unknown; message?: unknown; cause?: unknown };
    description += " " + String(item.code ?? "") + " " + String(item.message ?? error);
    error = item.cause;
  }
  if (/ENOTFOUND|EAI_AGAIN|querySrv|DNS/i.test(description)) return "域名解析失败，请检查主机名与 DNS 配置。";
  if (/ECONNREFUSED|connection refused/i.test(description)) return "连接被拒绝，请检查数据库服务和监听端口。";
  if (/authenticat|access denied|28P01|password|unauthorized|HTTP 40[13]|登录失败/i.test(description)) return "认证失败，请检查账号、密码与授权范围。";
  if (/TLS|SSL|certificate|CERT_/i.test(description)) return "TLS 握手失败，请检查加密模式、证书和主机名。";
  if (/ETIMEDOUT|time[ d]*out|超时/i.test(description)) return "连接超时，请检查网络、防火墙及隧道配置。";
  if (/ENOENT|EACCES|unable to open database/i.test(description)) return "无法打开文件，请检查路径与读写权限。";
  if (/3D000|unknown database|database .*does not exist/i.test(description)) return "数据库不存在，请检查数据库名称。";
  return "连接失败，请检查连接参数和数据库服务日志。";
}

export function diagnoseDatabaseConnectionError(error: unknown, target: DiagnosticTarget): string {
  return target.engine + " · " + reason(error);
}

export function diagnoseMongoConnectionError(error: unknown, uri: string, _timeoutMs?: number): string {
  try {
    parseMongoUri(uri);
  } catch (invalid) {
    return formatMongoUriValidationError(invalid);
  }
  return diagnoseDatabaseConnectionError(error, { engine: "MongoDB" });
}
