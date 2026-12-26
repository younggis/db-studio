import { randomUUID } from "node:crypto";
import { mkdir, readFile, rename, rm, writeFile } from "node:fs/promises";
import path from "node:path";

export interface StandaloneModelConfig {
  baseURL: string;
  model: string;
  apiKey: string;
  temperature: number;
  maxOutputTokens: number;
  timeoutMs: number;
}

const DEFAULT_BASE_URL = "https://dashscope.aliyuncs.com/compatible-mode/v1";
const DEFAULT_MODEL = "qwen3.6-flash";

function defaultEnvConfig(env: NodeJS.ProcessEnv): StandaloneModelConfig {
  const gisKey = env.GIS_AGENT_API_KEY?.trim();
  const openAIKey = env.OPENAI_API_KEY?.trim();
  const baseURL = env.GIS_AGENT_BASE_URL?.trim() || env.OPENAI_BASE_URL?.trim()
    || (!gisKey && openAIKey ? "https://api.openai.com/v1" : DEFAULT_BASE_URL);
  const acceptsOpenAIKey = baseURL === (env.OPENAI_BASE_URL?.trim() || "https://api.openai.com/v1");
  return {
    baseURL,
    model: (env.GIS_AGENT_MODEL || env.OPENAI_MODEL || DEFAULT_MODEL).trim(),
    apiKey: gisKey || (acceptsOpenAIKey && openAIKey) || "",
    temperature: env.GIS_AGENT_TEMPERATURE?.trim() && Number.isFinite(Number(env.GIS_AGENT_TEMPERATURE)) ? Number(env.GIS_AGENT_TEMPERATURE) : 0.2,
    maxOutputTokens: Number(env.GIS_AGENT_MAX_TOKENS ?? 2048) || 2048,
    timeoutMs: Number(env.GIS_AGENT_TIMEOUT_MS ?? 60_000) || 60_000,
  };
}

function merge(base: StandaloneModelConfig, patch: Partial<StandaloneModelConfig>): StandaloneModelConfig {
  const baseURL = typeof patch.baseURL === "string" && patch.baseURL.trim() || base.baseURL;
  const key = typeof patch.apiKey === "string" && patch.apiKey.trim();
  return {
    baseURL,
    model: typeof patch.model === "string" && patch.model.trim() || base.model,
    apiKey: key || (baseURL === base.baseURL ? base.apiKey : ""),
    temperature: Number.isFinite(patch.temperature) ? patch.temperature! : base.temperature,
    maxOutputTokens: Number.isFinite(patch.maxOutputTokens) ? patch.maxOutputTokens! : base.maxOutputTokens,
    timeoutMs: Number.isFinite(patch.timeoutMs) ? patch.timeoutMs! : base.timeoutMs,
  };
}

// Only explicit file / UI credentials may be persisted. Never copy an inherited
// environment secret into config.json or reuse it with a different endpoint.
export async function openModelConfig(file: string, env: NodeJS.ProcessEnv) {
  const defaults = defaultEnvConfig(env);
  let saved: Partial<StandaloneModelConfig> = {};
  try {
    saved = JSON.parse(await readFile(file, "utf8"));
    if (!saved || typeof saved !== "object" || Array.isArray(saved)) throw new Error();
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code !== "ENOENT") {
      throw new Error("模型配置文件不可读或格式错误，请检查配置。");
    }
  }
  let current = merge(defaults, saved);
  let hasSavedKey = typeof saved.apiKey === "string" && !!saved.apiKey.trim();
  let queue = Promise.resolve();
  async function save(patch: Partial<StandaloneModelConfig>) {
    const next = merge(current, patch);
    const persistKey = !!next.apiKey && (hasSavedKey || (typeof patch.apiKey === "string" && !!patch.apiKey.trim()));
    const temp = file + "." + randomUUID() + ".tmp";
    await mkdir(path.dirname(file), { recursive: true });
    try {
      const data = { ...next, apiKey: persistKey ? next.apiKey : undefined };
      await writeFile(temp, JSON.stringify(data, null, 2), { mode: 0o600, flag: "wx" });
      await rename(temp, file);
    } finally {
      await rm(temp, { force: true });
    }
    hasSavedKey = persistKey;
    current = next;
    return current;
  }
  return {
    current: () => current,
    update(patch: Partial<StandaloneModelConfig>) {
      const result = queue.then(() => save(patch));
      queue = result.then(() => undefined, () => undefined);
      return result;
    },
  };
}
