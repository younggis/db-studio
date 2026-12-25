// Limit decompressed bytes before JSON parsing, including chunked responses.
export async function readRestJson(response, engine) {
    const reader = response.body?.getReader();
    if (!reader)
        throw new Error(engine + " returned an empty response.");
    const chunks = [];
    let bytes = 0;
    for (;;) {
        const { done, value } = await reader.read();
        if (done)
            break;
        bytes += value.byteLength;
        if (bytes > 32 * 1024 * 1024) {
            await reader.cancel();
            throw new Error(engine + " response exceeds 32 MiB. Reduce the query limit.");
        }
        chunks.push(value);
    }
    return JSON.parse(Buffer.concat(chunks).toString("utf8"));
}
//# sourceMappingURL=rest-json.js.map