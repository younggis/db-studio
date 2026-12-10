import { spawn } from "node:child_process";
import { randomUUID } from "node:crypto";
import { mkdir, readFile, rename, rm, writeFile } from "node:fs/promises";
import path from "node:path";
import { connectionProfileSchema } from "@db-studio/shared/ipc-contracts";
const header = Buffer.from("DBSTUDIO\0CONNECTIONS\0V1\0DPAPI\0");
const maxBytes = 2 * 1024 * 1024;
const savedProfileSchema = connectionProfileSchema.extend({ id: connectionProfileSchema.shape.name }).strip();
function protect(operation, bytes) {
    if (bytes.length > maxBytes)
        throw new Error("连接配置超出安全存储大小限制。");
    const script = [
        "$ErrorActionPreference = 'Stop'",
        "Add-Type -AssemblyName System.Security",
        "$bytes = [Convert]::FromBase64String([Console]::In.ReadToEnd())",
        `$result = [Security.Cryptography.ProtectedData]::${operation}($bytes, $null, [Security.Cryptography.DataProtectionScope]::CurrentUser)`,
        "[Console]::Out.Write([Convert]::ToBase64String($result))",
    ].join("; ");
    const executable = path.join(process.env.SystemRoot ?? "C:\\Windows", "System32", "WindowsPowerShell", "v1.0", "powershell.exe");
    return new Promise((resolve, reject) => {
        const child = spawn(executable, ["-NoLogo", "-NoProfile", "-NonInteractive", "-EncodedCommand",
            Buffer.from(script, "utf16le").toString("base64")], {
            windowsHide: true,
            stdio: ["pipe", "pipe", "ignore"],
        });
        const chunks = [];
        let length = 0;
        const timer = setTimeout(() => child.kill(), 15_000);
        child.stdout.on("data", (chunk) => {
            length += chunk.length;
            if (length > 2 * maxBytes)
                child.kill();
            else
                chunks.push(chunk);
        });
        child.stdin.on("error", reject);
        child.on("error", reject);
        child.on("close", (code) => {
            clearTimeout(timer);
            if (code !== 0 || length === 0 || length > 2 * maxBytes) {
                reject(new Error("当前 Windows 用户无法通过 DPAPI 读写连接配置。"));
            }
            else {
                resolve(Buffer.from(Buffer.concat(chunks).toString("ascii"), "base64"));
            }
        });
        child.stdin.end(bytes.toString("base64"));
    });
}
async function readFileIfPresent(file) {
    try {
        return await readFile(file);
    }
    catch (error) {
        if (error.code === "ENOENT")
            return undefined;
        throw error;
    }
}
export class ConnectionProfiles {
    directory;
    legacyFile;
    pending = Promise.resolve();
    constructor(directory, legacyFile) {
        this.directory = directory;
        this.legacyFile = legacyFile;
    }
    async list() {
        if (process.platform !== "win32" || !this.directory)
            return [];
        let encrypted = await readFileIfPresent(path.join(this.directory, "connections.enc"));
        if (!encrypted && this.legacyFile) {
            const legacy = await readFileIfPresent(this.legacyFile);
            if (legacy?.subarray(0, header.length).equals(header))
                encrypted = legacy;
        }
        if (!encrypted)
            return [];
        if (!encrypted.subarray(0, header.length).equals(header)) {
            throw new Error("Tauri 连接配置的加密格式无法识别。");
        }
        const plaintext = await protect("Unprotect", encrypted.subarray(header.length));
        const records = JSON.parse(plaintext.toString("utf8"));
        if (!Array.isArray(records))
            throw new Error("连接配置解密后不是有效的连接列表。");
        return records.map((record) => savedProfileSchema.parse({
            engine: "postgres",
            ...record,
            // Electron stores SSH only when the tunnel was enabled.
            ssh: record?.ssh && { enabled: true, ...record.ssh },
        }));
    }
    change(update) {
        const write = this.pending.then(async () => {
            if (process.platform !== "win32" || !this.directory) {
                throw new Error("当前 Tauri 版本只能在 Windows 上加密保存连接配置。");
            }
            const profiles = await this.list();
            const result = update(profiles);
            const encrypted = await protect("Protect", Buffer.from(JSON.stringify(profiles)));
            await mkdir(this.directory, { recursive: true });
            const file = path.join(this.directory, "connections.enc");
            const temp = `${file}.${randomUUID()}.tmp`;
            try {
                await writeFile(temp, Buffer.concat([header, encrypted]), { flag: "wx" });
                await rename(temp, file);
            }
            finally {
                await rm(temp, { force: true }).catch(() => { });
            }
            return result;
        });
        this.pending = write.catch(() => { });
        return write;
    }
}
export function publicProfile(profile) {
    const { password, uri, ssh, tlsClientCertificate, ...metadata } = profile;
    let endpoint;
    let database = profile.database;
    if (profile.engine === "mongodb" && uri) {
        try {
            const parsed = new URL(uri);
            endpoint = `${parsed.protocol}//${parsed.host}${parsed.pathname === "/" ? "" : parsed.pathname}`;
            database ||= decodeURIComponent(parsed.pathname.replace(/^\/+/, "")) || undefined;
        }
        catch {
            endpoint = "MongoDB URI";
        }
    }
    let publicSsh;
    if (ssh?.enabled) {
        const { password: sshPassword, privateKey, passphrase, enabled, ...rest } = ssh;
        publicSsh = { ...rest, hasCredentials: Boolean(sshPassword || privateKey), hasPassphrase: Boolean(passphrase) };
    }
    return { ...metadata, database, endpoint, ssh: publicSsh, hasPassword: Boolean(password), hasUri: Boolean(uri) };
}
//# sourceMappingURL=connection-profiles.js.map