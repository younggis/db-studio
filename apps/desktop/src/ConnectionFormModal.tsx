import { isCollectionEngine } from "./collection-browser";
// Reconstructed from vendor chunk ConnectionFormModal-CvGV5FvW.js.
import { Fragment, useLayoutEffect, useMemo, useState } from "react";
import { Alert, Button, Checkbox, Form, Input, InputNumber, Modal, Typography } from "antd";
import { Database } from "lucide-react";
import { getEngineDefaultPort, getEngineDisplayName } from "@db-studio/shared";
import type { DatabaseEngine, TlsCaCertificate, TlsMode } from "@db-studio/shared";
import type { ConnectionProfile } from "./contracts";
import EngineSelect from "./EngineSelect";
import InlineSelect from "./InlineSelect";
import { initialConnectionValues } from "./connection-form-values";

const TLS_MODE_OPTIONS: Array<{ value: TlsMode; label: string }> = [
  { value: "disable", label: "不使用 TLS（明文）" },
  { value: "require", label: "TLS（不校验服务器证书）" },
  { value: "verify-ca", label: "TLS + 校验证书链" },
  { value: "verify-full", label: "TLS + 校验证书链与主机名" },
];

function tlsModeHelp(mode: TlsMode | undefined): string {
  switch (mode) {
    case "disable":
      return "连接不加密，仅用于本机或受信任内网。";
    case "require":
      return "连接已加密，但不校验服务器证书。自签证书的集群（如托管 Citus）需要此模式。";
    case "verify-ca":
      return "校验证书链，但校验证书中的主机名。可在下方指定 CA 证书。";
    case "verify-full":
      return "完整校验证书链与主机名。可在下方指定 CA 证书。";
    default:
      return "TLS 模式决定连接是否加密，以及是否校验服务器证书。";
  }
}

/** Engines whose driver can honour every TLS mode. */
function supportsTlsMode(engine: DatabaseEngine): boolean {
  return engine === "postgres" || engine === "mysql" || engine === "mariadb" || engine === "oceanbase" || engine === "greenplum";
}

/**
 * "password authentication failed" is also what PostgreSQL answers when the
 * client sent no password at all, so the message alone sends people looking
 * for a wrong password. Report how many characters were submitted; an empty
 * or unexpected length identifies the input side of the round-trip instead of
 * the server.
 */
export function describeTestFailure(message: string, password: string, engine?: DatabaseEngine): string {
  if (!message) return "连接失败";
  if (/ssl_choose_client_version|unsupported protocol|wrong version number|EPROTO/i.test(message)) {
    return `${message}\n服务器不接受当前的 TLS 握手（旧版 SQL Server/PostgreSQL 常见）。请取消勾选“加密连接”（SQL Server）或改用 TLS 模式“不使用 TLS”后重试；要保留加密，需要在服务器上启用 TLS 1.2。`;
  }
  if (!/password authentication failed/i.test(message)) return message;
  if (password.length === 0) return `${message}\n本次没有提交密码（密码框为空），请重新输入后再测试。`;
  const nonAscii = Array.from(password).filter((character) => character.charCodeAt(0) > 127).length;
  const detail = nonAscii
    ? `（其中 ${nonAscii} 个非 ASCII 字符，可能是全角或不可见字符）`
    : "";
  return `${message}\n本次提交了 ${password.length} 个字符的密码${detail}；若与预期长度不符，说明输入时被输入法改写（例如全角字符），请重新输入。`;
}

/**
 * The form is seeded from a listed connection, whose public shape carries
 * `hasPassword` / `hasUri` instead of the secret itself. Those are view
 * metadata, not profile fields, and the IPC schema rejects unknown keys.
 */
export function draftProfile(values: ConnectionValues): Partial<ConnectionProfile> & { engine: DatabaseEngine } {
  const keys = [
    "id", "name", "engine", "host", "port", "database", "user", "password", "uri",
    "path", "encrypt", "trustServerCertificate", "ssl", "tlsMode", "tlsCaCertificates",
    "tlsClientCertificate", "ssh",
  ] as const;
  const source = values as unknown as Record<string, unknown>;
  const draft: Record<string, unknown> = {};
  for (const key of keys) {
    if (source[key] !== undefined) draft[key] = source[key];
  }
  return draft as Partial<ConnectionProfile> & { engine: DatabaseEngine };
}

/**
 * Drop empty CA entries and collapse the form's `tlsCaCertificates[0].pem`
 * shape into the stored array form. A blank CA field must not turn into an
 * empty certificate, which would make the TLS handshake fail in a way the
 * user cannot diagnose.
 */
export function normalizeTlsValues(values: ConnectionValues): ConnectionValues {
  if (values.engine === "tdengine" || values.engine === "neo4j" || isCollectionEngine(values.engine)) {
    return { ...values, tlsMode: values.ssl ? "verify-full" : "disable", tlsCaCertificates: undefined };
  }
  const mode = values.tlsMode ?? "disable";
  const certificates = (values.tlsCaCertificates ?? [])
    .map((certificate) => ({ pem: (certificate?.pem ?? "").trim(), label: certificate?.label }))
    .filter((certificate) => certificate.pem.length > 0);
  return {
    ...values,
    tlsMode: mode,
    tlsCaCertificates: certificates.length ? certificates : undefined,
    // The boolean is superseded by the TLS mode; do not persist both.
    ssl: undefined,
  };
}

export interface ConnectionSummary {
  id: string;
  name: string;
  engine: DatabaseEngine;
  host?: string;
  port?: number;
  database?: string;
  user?: string;
  endpoint?: string;
  hasUri: boolean;
  encrypt?: boolean;
  trustServerCertificate?: boolean;
  ssl?: boolean;
  tlsMode?: TlsMode;
  tlsCaCertificates?: TlsCaCertificate[];
  tlsClientCertificate?: { cert: string; key: string; passphrase?: string };
  path?: string;
  hasPassword: boolean;
  ssh?: {
    host: string;
    port: number;
    username: string;
    authentication: "password" | "privateKey";
    hostFingerprint: string;
    hasCredentials: boolean;
    hasPassphrase: boolean;
  };
}

export interface ConnectionValues {
  id?: string;
  name: string;
  engine: DatabaseEngine;
  host?: string;
  port?: number;
  database?: string;
  user?: string;
  password?: string;
  uri?: string;
  encrypt?: boolean;
  trustServerCertificate?: boolean;
  ssl?: boolean;
  tlsMode?: TlsMode;
  tlsCaCertificates?: TlsCaCertificate[];
  tlsClientCertificate?: { cert: string; key: string; passphrase?: string };
  path?: string;
  ssh?: {
    enabled: boolean;
    host?: string;
    port?: number;
    username?: string;
    authentication?: "password" | "privateKey";
    hostFingerprint?: string;
    password?: string;
    privateKey?: string;
    passphrase?: string;
  };
}

interface ConnectionFormModalProps {
  open: boolean;
  editingConnection?: ConnectionSummary;
  error?: string;
  desktopEngines: readonly DatabaseEngine[];
  engineLabels: Partial<Record<DatabaseEngine, string>>;
  defaultPorts: Partial<Record<DatabaseEngine, number>>;
  onCancel: () => void;
  onSave: (values: ConnectionValues) => void;
}

const { Text } = Typography;

export default function ConnectionFormModal({
  open,
  editingConnection,
  error,
  desktopEngines,
  engineLabels,
  defaultPorts,
  onCancel,
  onSave,
}: ConnectionFormModalProps) {
  // The compiled shell still passes its original engine list. Merge here so
  // reconstructed and legacy shells use the same labels and port defaults.
  const engines = useMemo(() => [...new Set<DatabaseEngine>([
    ...desktopEngines, "oceanbase", "greenplum", "tdengine", "qdrant", "milvus", "neo4j",
  ])], [desktopEngines]);
  const [form] = Form.useForm<ConnectionValues>();
  const initialValues = useMemo(() => initialConnectionValues(editingConnection), [editingConnection]);
  const [testing, setTesting] = useState(false);
  const [testState, setTestState] = useState<{ kind: "ok" | "err"; text: string } | null>(null);

  /**
   * The password field lives inside a `shouldUpdate` subtree. If a legacy
   * renderer drops the value from the form store before the round-trip, the
   * server answers with "password authentication failed" for a password the
   * user did type. Re-read the mounted input as a fallback so a stale store
   * cannot silently send an empty password; the length reported below also
   * makes that state obvious instead of guessing at the server's answer.
   */
  function submittedPassword(values: ConnectionValues): string {
    if (typeof values.password === "string" && values.password.length > 0) return values.password;
    const input = document.getElementById("password");
    return input instanceof HTMLInputElement ? input.value : "";
  }

  async function handleTestConnection() {
    setTesting(true);
    setTestState(null);
    let password = "";
    let engine: DatabaseEngine | undefined;
    try {
      const raw = normalizeTlsValues(form.getFieldsValue(true) as ConnectionValues);
      password = submittedPassword(raw);
      const values: ConnectionValues = password === raw.password ? raw : { ...raw, password };
      engine = values.engine;
      const details = await window.dbStudio.connections.testDraft({
        ...draftProfile(values),
        id: editingConnection?.id,
      });
      const engineLabel = engineLabels[values.engine] ?? getEngineDisplayName(values.engine);
      const version = details.serverVersion ? ` · ${details.serverVersion}` : "";
      setTestState({ kind: "ok", text: `连接成功 · ${engineLabel}${version} · ${details.database}` });
    } catch (error) {
      const text = error instanceof Error ? error.message : String(error);
      setTestState({ kind: "err", text: describeTestFailure(text, password, engine) });
    } finally {
      setTesting(false);
    }
  }

  // Clear a stale result when any field changes.
  function handleValuesChange(changed: Partial<ConnectionValues>) {
    setTestState(null);
    if (changed.engine && changed.engine !== "sqlite" && changed.engine !== "duckdb") {
      const port = defaultPorts[changed.engine] ?? getEngineDefaultPort(changed.engine) ?? undefined;
      if (port !== undefined) form.setFieldValue("port", port);
      if (changed.engine === "tdengine" || changed.engine === "oceanbase") {
        if (form.getFieldValue("database") === "postgres") form.setFieldValue("database", "");
        if (form.getFieldValue("user") === "postgres") form.setFieldValue("user", "");
      }
      if (isCollectionEngine(changed.engine)) {
        form.setFieldsValue({ user: "", database: changed.engine === "milvus" ? "default" : "", password: "" });
      }
      if (changed.engine === "neo4j") {
        form.setFieldsValue({ database: "neo4j", user: "neo4j", password: "" });
      }
      if (changed.engine === "oracle") form.setFieldValue("database", "FREEPDB1");
      if (changed.engine === "dm8") form.setFieldValue("database", "DAMENG");
      if (changed.engine === "clickhouse") form.setFieldValue("database", "default");
      if (changed.engine === "trino") form.setFieldValue("database", "tiny");
    }
    if (changed.engine === "sqlite" || changed.engine === "duckdb" || changed.engine === "mongodb") {
      form.setFieldValue(["ssh", "enabled"], false);
    }
  }

  useLayoutEffect(() => {
    if (!open) return;
    form.resetFields();
    form.setFieldsValue(initialValues);
  }, [form, initialValues, open]);

  return (
    <Modal rootClassName="wb-surface"
      title={
        <div className="modal-title">
          <div className="modal-icon"><Database size={17} /></div>
          <div>
            <b>{editingConnection ? "编辑数据库连接" : "新建数据库连接"}</b>
            <span>选择引擎并填写连接参数，保存前可测试连接</span>
          </div>
        </div>
      }
      open={open}
      onCancel={onCancel}
      footer={null}
      destroyOnHidden
      width={500}
    >
      {error && (
        <Alert
          showIcon
          type="error"
          className="connection-save-error"
          message="连接保存失败"
          description={error}
          style={{ marginBottom: 16 }}
        />
      )}
      <Form
        form={form}
        layout="vertical"
        className="connection-form"
        initialValues={initialValues}
        onValuesChange={(changed) => handleValuesChange(changed)}
        onFinish={(values) => onSave({ ...normalizeTlsValues(values), id: editingConnection?.id })}
      >
        <Form.Item name="id" hidden><Input /></Form.Item>
        <Form.Item name="name" label="连接名称" rules={[{ required: true }]}>
          <Input placeholder="例如：开发数据库" />
        </Form.Item>
        <Form.Item name="engine" label="数据库类型" rules={[{ required: true }]}>
          <EngineSelect options={engines.map((engine) => ({ value: engine, label: engineLabels[engine] ?? getEngineDisplayName(engine) }))} />
        </Form.Item>

        <Form.Item
          noStyle
          shouldUpdate={(previous, current) => previous.engine !== current.engine
            || previous.tlsMode !== current.tlsMode}
        >
          {({ getFieldValue }) => {
            const engine = getFieldValue("engine") ?? "postgres";
            const tlsModeValue = getFieldValue("tlsMode") as TlsMode | undefined;
            if (engine === "mongodb") {
              return (
                <Fragment>
                  <Form.Item
                    name="uri"
                    label="MongoDB URI"
                    rules={editingConnection?.hasUri ? [] : [{ required: true, message: "请输入 MongoDB URI。" }]}
                  >
                    <Input.Password
                      autoComplete="new-password"
                      placeholder={editingConnection?.hasUri ? "URI 已加密保存，留空则保持不变" : "mongodb://user:password@127.0.0.1:27017/?authSource=admin"}
                    />
                  </Form.Item>
                  <Form.Item name="database" label="默认数据库（可选）">
                    <Input placeholder="也可使用 URI 路径中的数据库名" />
                  </Form.Item>
                  <Alert
                    showIcon
                    type="info"
                    className="security-note"
                    message="MongoDB URI（包含认证信息）由本机系统安全存储加密，解密仅在主进程中进行，不会发送到渲染界面。"
                  />
                </Fragment>
              );
            }
            if (engine === "sqlite" || engine === "duckdb") {
              return (
                <Form.Item name="path" label="数据库文件" rules={[{ required: true, message: "请选择或填写 SQLite 数据库文件路径。" }]}>
                  <Input placeholder="C:\\data\\sample.sqlite" />
                </Form.Item>
              );
            }
            const isPostgres = engine === "postgres" || engine === "kingbase" || engine === "opengauss" || engine === "greenplum";
            const isOracle = engine === "oracle";
            const collection = isCollectionEngine(engine);
            return (
              <Fragment>
                <div className="form-grid">
                  <Form.Item name="host" label="主机" rules={[{ required: true }]}>
                    <Input placeholder="127.0.0.1" />
                  </Form.Item>
                  <Form.Item name="port" label="端口" rules={[{ required: true }]}>
                    <InputNumber min={1} max={65535} className="wide-control" />
                  </Form.Item>
                </div>
                {engine !== "qdrant" && <div className="form-grid">
                  <Form.Item
                    name="database"
                    label={isOracle ? "服务名" : engine === "neo4j" ? "数据库" : "默认数据库"}
                    rules={isPostgres || isOracle ? [{ required: true }] : []}
                  >
                    <Input placeholder={isOracle ? "FREEPDB1" : isPostgres ? "postgres" : engine === "neo4j" ? "neo4j" : "留空以选择数据库"} />
                  </Form.Item>
                  <Form.Item name="user" label={engine === "oceanbase" ? "用户名（MySQL 租户）" : engine === "neo4j" ? "用户名（Basic 认证）" : "用户名"} rules={collection ? [] : [{ required: true }]}>
                    <Input placeholder={engine === "milvus" ? "使用 Token 时留空" : engine === "oceanbase" ? "user@tenant#cluster" : isPostgres ? "postgres" : isOracle ? "SYSTEM 或普通用户" : engine === "neo4j" ? "neo4j" : "数据库用户"} />
                  </Form.Item>
                </div>}
                <Form.Item
                  name="password"
                  label={<span>{engine === "qdrant" ? "API Key" : engine === "milvus" ? "Token 或密码" : engine === "neo4j" ? "密码（Basic 认证）" : "密码"} <Text type="secondary">· 留空保留现有密码</Text></span>}
                  rules={(engine === "oracle" || engine === "sqlserver") && !editingConnection?.hasPassword ? [{ required: true }] : []}
                >
                  <Input.Password
                    autoComplete="new-password"
                    placeholder={editingConnection?.hasPassword ? "已安全保存，留空则保持不变" : "密码将由系统安全存储加密"}
                  />
                </Form.Item>

                {(engine === "tdengine" || engine === "neo4j" || collection) && (
                  <Form.Item name="ssl" valuePropName="checked" extra={engine === "neo4j" ? "连接 HTTP Transactional Cypher 端点。关闭 HTTPS 时，Basic 认证凭据将以明文传输。" : "连接 REST 服务。关闭 HTTPS 时，认证信息将以明文传输。"}>
                    <Checkbox>使用 HTTPS 并验证服务证书</Checkbox>
                  </Form.Item>
                )}

                {supportsTlsMode(engine) && (
                  <Fragment>
                    <Form.Item
                      name="tlsMode"
                      label="TLS 模式"
                      extra={tlsModeHelp(tlsModeValue)}
                    >
                      <InlineSelect options={TLS_MODE_OPTIONS} placeholder="选择 TLS 模式" listLabel="TLS 模式" />
                    </Form.Item>
                    {tlsModeValue === "verify-ca" || tlsModeValue === "verify-full" ? (
                      <Form.Item
                        name={["tlsCaCertificates", 0, "pem"]}
                        label={<span>证书颁发机构 (CA) <Text type="secondary">· PEM</Text></span>}
                        extra="粘贴集群使用的 CA 证书。留空时使用系统信任库。"
                      >
                        <Input.TextArea rows={3} autoSize={{ minRows: 3, maxRows: 8 }} placeholder="-----BEGIN CERTIFICATE-----" />
                      </Form.Item>
                    ) : null}
                    {tlsModeValue === "require" ? (
                      <Alert
                        showIcon
                        type="warning"
                        className="security-note"
                        message="TLS 已加密，但不校验服务器证书。适用于使用自签证书的集群（如托管 Citus），无法防止主动中间人攻击。"
                      />
                    ) : null}
                  </Fragment>
                )}

                {engine === "sqlserver" && (
                  <Fragment>
                    <Form.Item name="encrypt" valuePropName="checked">
                      <Checkbox>加密连接</Checkbox>
                    </Form.Item>
                    <Form.Item name="trustServerCertificate" valuePropName="checked">
                      <Checkbox>信任服务器证书（适用于本地测试证书）</Checkbox>
                    </Form.Item>
                  </Fragment>
                )}

                <Form.Item name={["ssh", "enabled"]} valuePropName="checked">
                  <Checkbox>通过 SSH 隧道连接</Checkbox>
                </Form.Item>
                <Form.Item
                  noStyle
                  shouldUpdate={(previous, current) =>
                    previous.ssh?.enabled !== current.ssh?.enabled
                    || previous.ssh?.authentication !== current.ssh?.authentication
                  }
                >
                  {({ getFieldValue }) => {
                    if (!getFieldValue(["ssh", "enabled"])) return null;
                    const authentication = getFieldValue(["ssh", "authentication"]) ?? "password";
                    const hasCredentials = editingConnection?.engine === engine
                      && editingConnection?.ssh?.authentication === authentication
                      && editingConnection?.ssh?.hasCredentials;
                    return (
                      <div className="ssh-tunnel-form">
                        <div className="form-grid">
                          <Form.Item
                            name={["ssh", "host"]}
                            label="SSH 主机"
                            rules={[{ required: true, message: "请输入 SSH 主机。" }]}
                          >
                            <Input placeholder="bastion.example.com" />
                          </Form.Item>
                          <Form.Item
                            name={["ssh", "port"]}
                            label="SSH 端口"
                            rules={[{ required: true, message: "请输入 SSH 端口。" }]}
                          >
                            <InputNumber min={1} max={65535} className="wide-control" />
                          </Form.Item>
                        </div>
                        <Form.Item
                          name={["ssh", "username"]}
                          label="SSH 用户名"
                          rules={[{ required: true, message: "请输入 SSH 用户名。" }]}
                        >
                          <Input autoComplete="username" />
                        </Form.Item>
                        <Form.Item
                          name={["ssh", "hostFingerprint"]}
                          label="已核验的主机指纹"
                          rules={[{ required: true, message: "请输入服务器 SHA256 主机指纹。" }]}
                        >
                          <Input placeholder="SHA256:…（从可信的服务器管理员或已验证的 known_hosts 获取）" />
                        </Form.Item>
                        <Form.Item name={["ssh", "authentication"]} label="SSH 认证方式" rules={[{ required: true }]}>
                          <InlineSelect options={[{ value: "password", label: "密码" }, { value: "privateKey", label: "私钥" }]} placeholder="选择认证方式" listLabel="SSH 认证方式" />
                        </Form.Item>
                        {authentication === "password" ? (
                          <Form.Item
                            name={["ssh", "password"]}
                            label="SSH 密码"
                            rules={hasCredentials ? [] : [{ required: true, message: "请输入 SSH 密码。" }]}
                          >
                            <Input.Password
                              autoComplete="new-password"
                              placeholder={hasCredentials ? "已安全保存，留空则保持不变" : "SSH 密码将加密保存在本机"}
                            />
                          </Form.Item>
                        ) : (
                          <Fragment>
                            <Form.Item
                              name={["ssh", "privateKey"]}
                              label="SSH 私钥"
                              rules={hasCredentials ? [] : [{ required: true, message: "请输入 SSH 私钥。" }]}
                            >
                              <Input.TextArea
                                rows={4}
                                autoSize={{ minRows: 3, maxRows: 7 }}
                                placeholder={hasCredentials ? "私钥已安全保存，留空则保持不变" : "粘贴 OpenSSH 格式私钥；密钥将加密保存在本机"}
                              />
                            </Form.Item>
                            <Form.Item name={["ssh", "passphrase"]} label="私钥口令（如有）">
                              <Input.Password
                                autoComplete="new-password"
                                placeholder={editingConnection?.engine === engine && editingConnection?.ssh?.hasPassphrase ? "已安全保存，留空则保持不变" : "可留空"}
                              />
                            </Form.Item>
                          </Fragment>
                        )}
                        <Alert
                          showIcon
                          type="info"
                          className="security-note"
                          message="隧道只监听本机 127.0.0.1，并固定转发到上方数据库端点；必须提供已核验的 SHA256 SSH 主机指纹。凭据随连接配置加密保存在本机。"
                        />
                      </div>
                    );
                  }}
                </Form.Item>

                <Alert
                  showIcon
                  type="info"
                  className="security-note"
                  message="连接配置由本机系统安全存储加密后保存在用户目录。"
                />
              </Fragment>
            );
          }}
        </Form.Item>

        {testState && (
          <Alert
            showIcon
            type={testState.kind === "ok" ? "success" : "error"}
            className="connection-test-result"
            message={testState.kind === "ok" ? "连接测试通过" : "连接测试失败"}
            description={<span style={{ whiteSpace: "pre-line" }}>{testState.text}</span>}
            style={{ marginBottom: 12 }}
          />
        )}
        <div className="modal-actions">
          <Button onClick={onCancel}>取消</Button>
          <Button onClick={() => void handleTestConnection()} loading={testing} disabled={testing}>测试连接</Button>
          <Button type="primary" htmlType="submit">保存连接</Button>
        </div>
      </Form>
    </Modal>
  );
}
