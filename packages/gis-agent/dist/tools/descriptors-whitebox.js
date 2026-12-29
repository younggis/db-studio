import { execFile } from "node:child_process";
import { existsSync } from "node:fs";
import { mkdir, rm } from "node:fs/promises";
import path from "node:path";
import { promisify } from "node:util";
import { datasetHandleFromInfo, datasetHandleFromRasterInfo } from "../scope.js";
import { optionalNumber, optionalString, requireString, schema, } from "./common.js";
const execFileAsync = promisify(execFile);
const BINARY_NAMES = process.platform === "win32" ? ["whitebox_tools.exe", "whitebox_tools"] : ["whitebox_tools"];
export function findWhiteboxBinary() {
    for (const key of ["DBSTUDIO_WHITEBOX_BIN", "WHITEBOX_TOOLS_BIN"]) {
        const raw = process.env[key]?.trim();
        if (!raw)
            continue;
        if (existsSync(raw)) {
            for (const name of BINARY_NAMES) {
                const inside = path.join(raw, name);
                if (existsSync(inside))
                    return inside;
            }
            if (/\bwhitebox_tools(\.exe)?$/i.test(raw))
                return raw;
        }
    }
    const dirs = [];
    const pushAncestors = (base) => {
        let cur = base;
        for (let i = 0; i < 6; i += 1) {
            dirs.push(path.join(cur, "whitebox"));
            dirs.push(path.join(cur, "whitebox", "WBT"));
            dirs.push(path.join(cur, "resources", "whitebox"));
            dirs.push(path.join(cur, "apps", "desktop", "resources", "whitebox"));
            const parent = path.dirname(cur);
            if (parent === cur)
                break;
            cur = parent;
        }
    };
    pushAncestors(path.dirname(process.execPath));
    pushAncestors(process.cwd());
    for (const part of (process.env.PATH ?? "").split(path.delimiter)) {
        if (part.trim())
            dirs.push(part.trim());
    }
    for (const dir of dirs) {
        for (const name of BINARY_NAMES) {
            const candidate = path.join(dir, name);
            if (existsSync(candidate))
                return candidate;
        }
    }
    return undefined;
}
function missingBinaryHint() {
    return ("未检测到 WhiteboxTools 可执行程序（whitebox_tools.exe）。" +
        "如需使用 440+ 水文/地形/LiDAR/遥感专业算子，请从 https://www.whiteboxgeo.com/download-whiteboxtools/ 下载 MIT 开源版，" +
        "将 whitebox_tools.exe 放入程序同级 whitebox/ 目录（或 apps/desktop/resources/whitebox/），" +
        "或设置环境变量 DBSTUDIO_WHITEBOX_BIN 指向 whitebox_tools.exe 后重试。");
}
export function validateWhiteboxToolName(raw) {
    const trimmed = raw.trim();
    if (!/^[A-Za-z][A-Za-z0-9_]{0,79}$/.test(trimmed)) {
        throw new Error(`非法 Whitebox 工具名 '${raw}'：只允许以英文字母开头的字母、数字和下划线。`);
    }
    return trimmed;
}
function validateFlagName(raw) {
    const cleaned = raw.trim().replace(/^-+/, "");
    if (!/^[A-Za-z0-9_-]{1,64}$/.test(cleaned)) {
        throw new Error(`非法 Whitebox 参数名 '${raw}'。`);
    }
    return cleaned;
}
function parseListTools(stdout) {
    const out = [];
    for (const line of stdout.split(/\r?\n/)) {
        const trimmed = line.trim();
        if (!trimmed || trimmed.startsWith("All ") || trimmed.startsWith("Available Tools") || trimmed.startsWith("===")) {
            continue;
        }
        const colon = trimmed.indexOf(":");
        if (colon <= 0)
            continue;
        const name = trimmed.slice(0, colon).trim();
        const description = trimmed.slice(colon + 1).trim();
        if (/^[A-Za-z][A-Za-z0-9_]*$/.test(name)) {
            out.push({ name, description });
        }
    }
    return out;
}
function inferOutputExt(toolName, explicitExt) {
    if (explicitExt) {
        const cleaned = explicitExt.trim().replace(/^\./, "").toLowerCase();
        if (["tif", "tiff", "shp", "geojson", "gpkg", "las", "laz", "html", "txt", "csv"].includes(cleaned)) {
            return cleaned;
        }
    }
    const lower = toolName.toLowerCase();
    if (lower.includes("vector") ||
        lower.includes("polygon") ||
        lower.includes("polyline") ||
        lower.includes("streams_to_vector") ||
        lower.includes("raster_to_vector") ||
        lower.includes("contours")) {
        return "shp";
    }
    if (lower.includes("lidar") && !lower.includes("grid") && !lower.includes("dem") && !lower.includes("tin")) {
        return "las";
    }
    if (lower.includes("report") || lower.includes("histogram") || lower.includes("hypsometric")) {
        return "html";
    }
    return "tif";
}
function resolveHandleOrLiteral(ctx, value, flag) {
    const trimmed = value.trim();
    if (/^[LT]\d+$/i.test(trimmed)) {
        try {
            const id = trimmed.toUpperCase();
            const handle = ctx.guard.resolveHandle(id);
            if (handle.kind !== "local_file" && handle.kind !== "temp_layer") {
                throw new Error(`WhiteboxTools 仅支持本地文件，句柄 '${trimmed}' 为数据库表，请先导出或查询为临时图层。`);
            }
            return ctx.guard.resolveLocalPath(id);
        }
        catch (err) {
            if (err instanceof Error && err.message.includes("仅支持本地文件"))
                throw err;
        }
    }
    if (trimmed.includes("..") && (trimmed.includes("/") || trimmed.includes("\\"))) {
        throw new Error(`参数 '--${flag}' 包含非法路径穿越片段 '..'。`);
    }
    return trimmed;
}
export function appendWhiteboxTools(tools) {
    tools.push({
        name: "gis_whitebox_search",
        risk: "L1",
        rasterAware: true,
        description: "按需检索 WhiteboxTools 440+ 专业算子（水文/地形/LiDAR/遥感）并查询参数定义",
        inputSchema: schema({
            keyword: { type: "string", description: "英文关键词（如 watershed / breach / flow / slope / curvature / viewshed / lidar）" },
            toolName: { type: "string", description: "精确算子名（如 BreachDepressions），传入后返回完整参数定义" },
            limit: { type: "integer", description: "最多返回算子条数（默认 15，最大 40）" },
        }, []),
        execute: async (args) => {
            const bin = findWhiteboxBinary();
            if (!bin)
                throw new Error(missingBinaryHint());
            const exactTool = optionalString(args, "toolName") ?? optionalString(args, "tool");
            if (exactTool) {
                const toolName = validateWhiteboxToolName(exactTool);
                const { stdout } = await execFileAsync(bin, [`--toolparameters=${toolName}`], {
                    windowsHide: true,
                    timeout: 30_000,
                    maxBuffer: 2 * 1024 * 1024,
                });
                const clipped = stdout.trim().slice(0, 2400);
                return {
                    summary: `Whitebox 工具 '${toolName}' 参数定义：\n${clipped}`,
                    warnings: [],
                    data: { toolName, parameters: clipped },
                };
            }
            const keyword = (optionalString(args, "keyword") ?? optionalString(args, "query") ?? "").trim();
            const limit = Math.min(40, Math.max(1, Math.round(optionalNumber(args, "limit") ?? 15)));
            const { stdout } = await execFileAsync(bin, ["--listtools"], {
                windowsHide: true,
                timeout: 30_000,
                maxBuffer: 4 * 1024 * 1024,
            });
            const allTools = parseListTools(stdout);
            const terms = keyword.toLowerCase().split(/\s+/).filter(Boolean);
            const matches = terms.length === 0
                ? allTools
                : allTools.filter((t) => {
                    const hay = `${t.name} ${t.description}`.toLowerCase();
                    return terms.every((term) => hay.includes(term));
                });
            if (matches.length === 0) {
                return {
                    summary: `未找到匹配关键词「${keyword}」的 WhiteboxTools 算子（可尝试英文关键词如 slope / watershed / breach / flow / lidar / curvature）。`,
                    warnings: [],
                    data: { total: 0, tools: [] },
                };
            }
            const shown = matches.slice(0, limit);
            const summary = `匹配到 ${matches.length} 个 WhiteboxTools 算子（展示前 ${shown.length} 个）：\n${shown
                .map((t) => `- ${t.name}: ${t.description}`)
                .join("\n")}`;
            return {
                summary,
                warnings: [],
                data: { total: matches.length, tools: shown },
            };
        },
    });
    tools.push({
        name: "gis_whitebox_run",
        risk: "L2",
        rasterAware: true,
        description: "在工作集沙箱内受控执行 WhiteboxTools 算子（自动解析图层句柄并产出 T* 临时图层）",
        inputSchema: schema({
            toolName: { type: "string", description: "WhiteboxTools 算子名（如 BreachDepressions、D8FlowAccumulation）" },
            sourceHandle: { type: "string", description: "主输入图层句柄（可选，自动映射至 dem 或 input）" },
            params: { type: "object", description: "算子参数键值对（不带 -- 前缀，值可直接传图层句柄 L1/T1，output 将自动沙箱化）" },
            outputExt: { type: "string", description: "可选输出扩展名（tif / shp / las / html）" },
        }, ["toolName"]),
        execute: async (args, ctx) => {
            const bin = findWhiteboxBinary();
            if (!bin)
                throw new Error(missingBinaryHint());
            const toolName = validateWhiteboxToolName(requireString(args, "toolName"));
            const ext = inferOutputExt(toolName, optionalString(args, "outputExt"));
            const isVectorOut = ext === "shp" || ext === "geojson" || ext === "gpkg";
            const isRasterOut = ext === "tif" || ext === "tiff";
            await mkdir(ctx.scope.sessionTempDir, { recursive: true });
            const handleId = ctx.guard.nextTempHandleId();
            const short = toolName.replace(/[^a-z0-9_]/gi, "_").toLowerCase();
            const outputPath = ctx.guard.resolveTempPath(`${handleId}_wb_${short}.${ext}`);
            await rm(outputPath, { force: true }).catch(() => undefined);
            const rawParams = args.params && typeof args.params === "object" && !Array.isArray(args.params)
                ? { ...args.params }
                : {};
            const src = optionalString(args, "sourceHandle");
            if (src) {
                const hasInput = Object.keys(rawParams).some((k) => ["input", "i", "dem", "inputs"].includes(k.toLowerCase()));
                if (!hasInput) {
                    const lower = toolName.toLowerCase();
                    const key = /breach|fill|slope|aspect|hillshade|flow|watershed/.test(lower) ? "dem" : "input";
                    rawParams[key] = src;
                }
            }
            const cliArgs = [`--wd=${ctx.scope.sessionTempDir}`, `--run=${toolName}`];
            let hasOutputFlag = false;
            for (const [k, v] of Object.entries(rawParams)) {
                if (v === null || v === undefined)
                    continue;
                const flag = validateFlagName(k);
                if (["output", "o", "out"].includes(flag.toLowerCase())) {
                    hasOutputFlag = true;
                    cliArgs.push(`--output=${outputPath}`);
                    continue;
                }
                if (typeof v === "boolean") {
                    if (v)
                        cliArgs.push(`--${flag}`);
                }
                else if (typeof v === "number") {
                    cliArgs.push(`--${flag}=${v}`);
                }
                else if (typeof v === "string") {
                    if (v.trim())
                        cliArgs.push(`--${flag}=${resolveHandleOrLiteral(ctx, v, flag)}`);
                }
                else if (Array.isArray(v)) {
                    const joined = v.map((item) => (typeof item === "string" ? resolveHandleOrLiteral(ctx, item, flag) : String(item))).join(";");
                    cliArgs.push(`--${flag}=${joined}`);
                }
                else {
                    throw new Error(`Whitebox 参数 '--${flag}' 不支持嵌套 JSON 对象。`);
                }
            }
            if (!hasOutputFlag) {
                cliArgs.push(`--output=${outputPath}`);
            }
            cliArgs.push("-v");
            try {
                const { stdout } = await execFileAsync(bin, cliArgs, {
                    windowsHide: true,
                    timeout: 300_000,
                    maxBuffer: 8 * 1024 * 1024,
                });
                if (existsSync(outputPath)) {
                    if (isVectorOut) {
                        const info = await ctx.gdal.inspect(outputPath);
                        const handle = datasetHandleFromInfo(handleId, "temp_layer", outputPath, info);
                        ctx.guard.registerTempLayer(handle);
                        return {
                            summary: `Whitebox '${toolName}' 执行完成 → ${handleId}`,
                            outputHandle: handleId,
                            warnings: [],
                            data: { toolName, handleId },
                        };
                    }
                    if (isRasterOut) {
                        const info = await ctx.gdal.inspectRaster(outputPath);
                        const handle = datasetHandleFromRasterInfo(handleId, "temp_layer", outputPath, info);
                        ctx.guard.registerTempLayer(handle);
                        return {
                            summary: `Whitebox '${toolName}' 执行完成 → ${handleId}`,
                            outputHandle: handleId,
                            warnings: [],
                            data: { toolName, handleId },
                        };
                    }
                }
                return {
                    summary: `Whitebox '${toolName}' 执行完成：${stdout.trim().slice(-400)}`,
                    warnings: [],
                    data: { toolName, outputPath },
                };
            }
            catch (err) {
                const msg = err instanceof Error ? err.message : String(err);
                throw new Error(`WhiteboxTools '${toolName}' 执行失败：${msg.slice(0, 1000)}（可调用 gis_whitebox_search 核对参数）`);
            }
        },
    });
}
//# sourceMappingURL=descriptors-whitebox.js.map