import { useEffect, useState } from "react";
import { Alert, Button, Form, Input, InputNumber, Modal, Select, Switch } from "antd";
import {
  defaultPortForProtocol,
  parseRemoteError,
  protocolLabel,
  remoteApi,
  type EnvironmentTag,
  type RemoteAuthMode,
  type RemoteHostProfile,
  type RemoteProtocol,
} from "./remote-bridge";

interface RemoteHostModalProps {
  open: boolean;
  editing: RemoteHostProfile | null;
  onCancel: () => void;
  onSaved: (saved: RemoteHostProfile) => void;
}

const PROTOCOL_OPTIONS: { value: RemoteProtocol; label: string }[] = [
  { value: "ssh", label: "SSH 终端（可一键打开 SFTP）" },
  { value: "sftp", label: "SFTP 文件传输" },
  { value: "ftp", label: "FTP（明文）" },
  { value: "ftps_explicit", label: "FTPS Explicit (AUTH TLS)" },
  { value: "ftps_implicit", label: "FTPS Implicit (TLS)" },
];

const ENV_OPTIONS: { value: EnvironmentTag; label: string }[] = [
  { value: "prod", label: "生产 (Prod)" },
  { value: "staging", label: "预发 (Staging)" },
  { value: "test", label: "测试 (Test)" },
  { value: "dev", label: "开发 (Dev)" },
  { value: "local", label: "本地 (Local)" },
];

export function RemoteHostModal({ open, editing, onCancel, onSaved }: RemoteHostModalProps) {
  const [form] = Form.useForm();
  const [saving, setSaving] = useState(false);
  const [testing, setTesting] = useState(false);
  const [testBanner, setTestBanner] = useState<{ ok: boolean; text: string } | null>(null);

  const protocol = Form.useWatch("protocol", form) as RemoteProtocol | undefined;
  const authMode = Form.useWatch("authMode", form) as RemoteAuthMode | undefined;
  const isFtp = protocol === "ftp" || protocol === "ftps_explicit" || protocol === "ftps_implicit";

  useEffect(() => {
    if (!open) return;
    setTestBanner(null);
    if (editing) {
      form.setFieldsValue({
        name: editing.name,
        group: editing.group ?? "",
        protocol: editing.protocol,
        host: editing.host,
        port: editing.port,
        username: editing.username,
        authMode: editing.authMode,
        password: "",
        privateKeyPath: editing.privateKeyPath ?? "",
        privateKeyPem: "",
        passphrase: "",
        initialRemoteDir: editing.initialRemoteDir ?? "",
        ftpPassive: editing.ftpPassive,
        ftpEncoding: editing.ftpEncoding ?? "utf-8",
        keepaliveSecs: editing.keepaliveSecs,
        environment: editing.environment,
      });
    } else {
      form.resetFields();
      form.setFieldsValue({
        name: "新 SSH 主机",
        protocol: "ssh",
        host: "127.0.0.1",
        port: 22,
        username: "root",
        authMode: "password",
        ftpPassive: true,
        ftpEncoding: "utf-8",
        keepaliveSecs: 30,
      });
    }
  }, [open, editing, form]);

  function buildProfile(values: Record<string, unknown>): RemoteHostProfile {
    const now = new Date().toISOString();
    const proto = (values.protocol as RemoteProtocol) ?? "ssh";
    return {
      id: editing?.id ?? "",
      name: String(values.name ?? "").trim() || `${protocolLabel(proto)} 主机`,
      group: String(values.group ?? "").trim() || undefined,
      protocol: proto,
      host: String(values.host ?? "").trim(),
      port: Number(values.port ?? defaultPortForProtocol(proto)),
      username: String(values.username ?? "").trim(),
      authMode: (values.authMode as RemoteAuthMode) ?? "password",
      password: (values.password as string) || undefined,
      privateKeyPath: String(values.privateKeyPath ?? "").trim() || undefined,
      privateKeyPem: (values.privateKeyPem as string) || undefined,
      passphrase: (values.passphrase as string) || undefined,
      initialRemoteDir: String(values.initialRemoteDir ?? "").trim() || undefined,
      ftpPassive: Boolean(values.ftpPassive ?? true),
      ftpEncoding:
        values.ftpEncoding && values.ftpEncoding !== "utf-8"
          ? String(values.ftpEncoding)
          : undefined,
      keepaliveSecs: Number(values.keepaliveSecs ?? 30),
      environment: (values.environment as EnvironmentTag) || undefined,
      knownHostFingerprint: editing?.knownHostFingerprint,
      linkedDbConnectionId: editing?.linkedDbConnectionId,
      createdAt: editing?.createdAt ?? now,
      updatedAt: now,
    };
  }

  async function handleTest() {
    try {
      const values = await form.validateFields();
      setTesting(true);
      setTestBanner(null);
      const profile = buildProfile(values);
      const res = await remoteApi.testHost(profile);
      setTestBanner({ ok: res.ok, text: res.message });
    } catch (err) {
      const payload = parseRemoteError(err);
      setTestBanner({
        ok: false,
        text: payload.actualFingerprint
          ? `${payload.message}（指纹: ${payload.actualFingerprint}）`
          : payload.message,
      });
    } finally {
      setTesting(false);
    }
  }

  async function handleSave() {
    const values = await form.validateFields();
    setSaving(true);
    try {
      const saved = await remoteApi.saveHost(buildProfile(values));
      onSaved(saved);
    } finally {
      setSaving(false);
    }
  }

  return (
    <Modal
      open={open}
      title={editing ? "编辑远程主机" : "新建远程主机"}
      onCancel={onCancel}
      width={560}
      footer={[
        <Button key="test" loading={testing} onClick={handleTest}>
          测试连接
        </Button>,
        <Button key="cancel" onClick={onCancel}>
          取消
        </Button>,
        <Button key="save" type="primary" loading={saving} onClick={handleSave}>
          保存
        </Button>,
      ]}
    >
      <Form form={form} layout="vertical" size="small">
        <div style={{ display: "grid", gridTemplateColumns: "1fr 1fr", gap: 10 }}>
          <Form.Item name="name" label="名称" rules={[{ required: true, message: "请输入名称" }]}>
            <Input placeholder="例如：生产 PostgreSQL 宿主机" />
          </Form.Item>
          <Form.Item name="group" label="分组">
            <Input placeholder="可选，如：生产集群" />
          </Form.Item>
          <Form.Item name="protocol" label="协议" rules={[{ required: true }]}>
            <Select
              options={PROTOCOL_OPTIONS}
              onChange={(next: RemoteProtocol) => {
                form.setFieldValue("port", defaultPortForProtocol(next));
                if (next === "ssh" || next === "sftp") {
                  if (form.getFieldValue("authMode") === "anonymous") {
                    form.setFieldValue("authMode", "password");
                  }
                }
              }}
            />
          </Form.Item>
          <Form.Item name="environment" label="环境标签">
            <Select allowClear placeholder="可选" options={ENV_OPTIONS} />
          </Form.Item>
          <Form.Item name="host" label="主机地址" rules={[{ required: true, message: "请输入主机地址" }]}>
            <Input placeholder="10.0.0.10 或 hostname" />
          </Form.Item>
          <Form.Item name="port" label="端口" rules={[{ required: true }]}>
            <InputNumber min={1} max={65535} style={{ width: "100%" }} />
          </Form.Item>
        </div>

        <div style={{ display: "grid", gridTemplateColumns: "1fr 1fr", gap: 10 }}>
          <Form.Item name="authMode" label="认证方式">
            <Select
              options={
                isFtp
                  ? [
                      { value: "password", label: "用户名 / 密码" },
                      { value: "anonymous", label: "匿名登录 (Anonymous)" },
                    ]
                  : [
                      { value: "password", label: "密码" },
                      { value: "private_key", label: "SSH 私钥" },
                    ]
              }
            />
          </Form.Item>
          <Form.Item name="username" label="用户名">
            <Input disabled={authMode === "anonymous"} placeholder={isFtp ? "anonymous" : "root"} />
          </Form.Item>
        </div>

        {authMode === "password" && (
          <Form.Item name="password" label={editing ? "密码（留空表示保留原密码）" : "密码"}>
            <Input.Password placeholder="输入密码" />
          </Form.Item>
        )}

        {authMode === "private_key" && !isFtp && (
          <>
            <Form.Item name="privateKeyPath" label="私钥文件路径">
              <Input placeholder="例如：C:\Users\me\.ssh\id_ed25519" />
            </Form.Item>
            <Form.Item name="privateKeyPem" label={editing ? "或粘贴私钥正文（留空保留）" : "或粘贴私钥正文 (PEM/OpenSSH)"}>
              <Input.TextArea rows={3} placeholder="-----BEGIN OPENSSH PRIVATE KEY-----" />
            </Form.Item>
            <Form.Item name="passphrase" label={editing ? "私钥口令（留空保留）" : "私钥口令 (Passphrase)"}>
              <Input.Password placeholder="无口令可留空" />
            </Form.Item>
          </>
        )}

        <div style={{ display: "grid", gridTemplateColumns: "1fr 1fr", gap: 10 }}>
          <Form.Item name="initialRemoteDir" label="初始远程目录">
            <Input placeholder="留空默认主目录" />
          </Form.Item>
          {!isFtp ? (
            <Form.Item name="keepaliveSecs" label="心跳保活 (秒，0 关闭)">
              <InputNumber min={0} max={600} style={{ width: "100%" }} />
            </Form.Item>
          ) : (
            <Form.Item name="ftpEncoding" label="文件名编码">
              <Select
                options={[
                  { value: "utf-8", label: "UTF-8（推荐）" },
                  { value: "gbk", label: "GBK / GB18030（兼容旧 Windows FTP）" },
                ]}
              />
            </Form.Item>
          )}
        </div>

        {isFtp && (
          <Form.Item name="ftpPassive" label="被动模式 (PASV)" valuePropName="checked">
            <Switch />
          </Form.Item>
        )}

        {testBanner && (
          <Alert
            type={testBanner.ok ? "success" : "error"}
            showIcon
            message={testBanner.text}
            style={{ marginBottom: 8 }}
          />
        )}
      </Form>
    </Modal>
  );
}
