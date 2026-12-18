const EDITABLE_HANDLE_KEYS = new Set([
    "handle", "sourceHandle", "inputHandle", "maskHandle", "leftHandle", "rightHandle",
    "eraseHandle", "predicateHandle", "targetHandle", "joinHandle", "nearHandle", "clipExtentHandle",
]);
export function editableSchemaForTool(descriptor, args, scope, evaluation) {
    const fields = new Map();
    const handles = [...scope.activeInputs.values(), ...scope.tempLayers.values()];
    const options = handles.map((handle) => ({ label: `${handle.handleId} · ${handle.displayName}`, value: handle.handleId }));
    const handleKeySet = EDITABLE_HANDLE_KEYS;
    for (const [key, value] of Object.entries(args)) {
        if (key.startsWith("__"))
            continue;
        if (handleKeySet.has(key) && typeof value === "string") {
            fields.set(key, { key, label: `输入句柄 ${key}`, type: "select", value, options, required: true });
        }
        else if (key === "sourceHandles")
            continue;
        else if (typeof value === "number")
            fields.set(key, { key, label: key, type: "number", value });
        else if (typeof value === "boolean")
            fields.set(key, { key, label: key, type: "boolean", value });
        else if (typeof value === "string" && value.length <= 300)
            fields.set(key, { key, label: key, type: "text", value });
    }
    for (const field of descriptor.editableFields?.(args, scope) ?? [])
        fields.set(field.key, field);
    if (evaluation.reprojections.length > 0) {
        fields.set("__projectionTargetCrs", {
            key: "__projectionTargetCrs",
            label: "护栏推荐投影坐标系（可修改）",
            type: "text",
            value: evaluation.reprojections[0].targetCrs,
            help: "地理坐标系下无法直接计算米制距离/面积；执行前会先重投影到该 EPSG 代码。",
        });
    }
    return [...fields.values()];
}
export function mergeModifiedToolArgs(original, modified, schema) {
    const allowed = new Set(schema.map((field) => field.key));
    const output = { ...original };
    for (const [key, raw] of Object.entries(modified)) {
        if (!allowed.has(key))
            continue;
        const previous = output[key];
        if (key.startsWith("__")) {
            output[key] = raw;
            continue;
        }
        if (typeof previous === "number") {
            const numeric = Number(raw);
            if (!Number.isFinite(numeric))
                throw new Error(`修改后的参数 '${key}' 必须是数字。`);
            output[key] = numeric;
        }
        else if (typeof previous === "boolean") {
            if (typeof raw === "string")
                output[key] = raw === "true";
            else if (typeof raw === "boolean")
                output[key] = raw;
            else
                throw new Error(`修改后的参数 '${key}' 必须是布尔值。`);
        }
        else if (typeof previous === "string") {
            if (typeof raw !== "string" || raw.length > 4096)
                throw new Error(`修改后的参数 '${key}' 必须是字符串。`);
            output[key] = raw;
        }
        else if (Array.isArray(previous) || (previous && typeof previous === "object")) {
            if (typeof raw === "string") {
                try {
                    output[key] = JSON.parse(raw);
                }
                catch {
                    throw new Error(`修改后的参数 '${key}' 必须是合法 JSON。`);
                }
            }
            else {
                output[key] = raw;
            }
        }
        else if (typeof raw === "string" || typeof raw === "number" || typeof raw === "boolean") {
            output[key] = raw;
        }
    }
    return output;
}
//# sourceMappingURL=args.js.map