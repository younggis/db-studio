import { isQueryStreamCell } from "@db-studio/shared";
export async function writeQueryResultNdjsonStream(batches, output, signal) {
    let rowCount = 0;
    for await (const batch of batches) {
        for (const row of batch.rows) {
            if (signal?.aborted)
                throw new Error("Query streaming was cancelled.");
            await writeNdjsonRow(row, output, signal);
            rowCount += 1;
        }
    }
    return rowCount;
}
async function writeNdjsonRow(row, output, signal) {
    if (!Object.values(row).some(isQueryStreamCell)) {
        await writeOutput(output, JSON.stringify(row) + "\n", signal);
        return;
    }
    await writeOutput(output, "{", signal);
    let first = true;
    for (const [key, value] of Object.entries(row)) {
        if (value === undefined || typeof value === "function" || typeof value === "symbol")
            continue;
        if (!first)
            await writeOutput(output, ",", signal);
        first = false;
        await writeOutput(output, JSON.stringify(key) + ":", signal);
        if (isQueryStreamCell(value))
            await writeQueryStreamCell(value, output, signal);
        else
            await writeOutput(output, JSON.stringify(value) ?? "null", signal);
    }
    await writeOutput(output, "}\n", signal);
}
async function writeQueryStreamCell(cell, output, signal) {
    try {
        if (cell.encoding === "utf8") {
            await writeOutput(output, "\"", signal);
            const decoder = new TextDecoder("utf-8", { fatal: true });
            for await (const chunk of cell.stream) {
                const text = typeof chunk === "string" ? chunk : decoder.decode(chunk, { stream: true });
                if (text)
                    await writeOutput(output, escapeJsonStringChunk(text), signal);
            }
            const remainder = decoder.decode();
            if (remainder)
                await writeOutput(output, escapeJsonStringChunk(remainder), signal);
            await writeOutput(output, "\"", signal);
        }
        else {
            await writeOutput(output, "{\"type\":\"Buffer\",\"data\":[", signal);
            let first = true;
            for await (const chunk of cell.stream) {
                if (typeof chunk === "string")
                    throw new Error("Oracle BLOB stream returned text data.");
                const bytes = Array.from(chunk, (value) => String(value));
                if (bytes.length) {
                    await writeOutput(output, (first ? "" : ",") + bytes.join(","), signal);
                    first = false;
                }
            }
            await writeOutput(output, "]}", signal);
        }
    }
    finally {
        cell.destroy();
    }
}
function escapeJsonStringChunk(value) {
    let escaped = "";
    for (const character of value) {
        switch (character) {
            case "\\":
                escaped += "\\\\";
                break;
            case "\"":
                escaped += "\\\"";
                break;
            case "\b":
                escaped += "\\b";
                break;
            case "\f":
                escaped += "\\f";
                break;
            case "\n":
                escaped += "\\n";
                break;
            case "\r":
                escaped += "\\r";
                break;
            case "\t":
                escaped += "\\t";
                break;
            default: {
                const codePoint = character.codePointAt(0);
                escaped += codePoint < 0x20 ? `\\u${codePoint.toString(16).padStart(4, "0")}` : character;
            }
        }
    }
    return escaped;
}
async function writeOutput(output, chunk, signal) {
    if (signal?.aborted)
        throw new Error("Query streaming was cancelled.");
    if (output.destroyed)
        throw output.errored ?? new Error("Query output stream closed before it could drain.");
    if (!output.write(chunk))
        await waitForWritableDrain(output, signal);
}
function waitForWritableDrain(output, signal) {
    if (signal?.aborted)
        return Promise.reject(new Error("Query streaming was cancelled."));
    return new Promise((resolve, reject) => {
        const cleanup = () => {
            output.removeListener("drain", onDrain);
            output.removeListener("error", onError);
            output.removeListener("close", onClose);
            signal?.removeEventListener("abort", onAbort);
        };
        const onDrain = () => {
            cleanup();
            resolve();
        };
        const onError = (error) => {
            cleanup();
            reject(error);
        };
        const onClose = () => {
            cleanup();
            reject(new Error("Query output stream closed before it could drain."));
        };
        const onAbort = () => {
            cleanup();
            reject(new Error("Query streaming was cancelled."));
        };
        output.once("drain", onDrain);
        output.once("error", onError);
        output.once("close", onClose);
        signal?.addEventListener("abort", onAbort, { once: true });
        if (signal?.aborted)
            onAbort();
    });
}
//# sourceMappingURL=query-ndjson.js.map