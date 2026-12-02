import { existsSync, statSync } from "node:fs";
import { mkdir, readFile, rename, writeFile } from "node:fs/promises";
import path from "node:path";
const FILE_NAME = "file-dialogs.json";
let state = {};
let writeQueue = Promise.resolve();
function statePath(userData) {
    return path.join(userData, FILE_NAME);
}
export async function loadFileDialogState(userData) {
    try {
        const parsed = JSON.parse(await readFile(statePath(userData), "utf8"));
        const directory = typeof parsed === "object" && parsed !== null
            ? parsed.lastDirectory
            : undefined;
        state = typeof directory === "string" && directory.trim() ? { lastDirectory: directory } : {};
    }
    catch {
        state = {};
    }
}
/** Default path for a native dialog: last used directory plus an optional file name. */
export function dialogDefaultPath(fileName) {
    const directory = state.lastDirectory;
    if (!directory || !existsSync(directory) || !statSync(directory).isDirectory())
        return fileName;
    return fileName ? path.join(directory, fileName) : directory;
}
/** Remember the directory of a successfully chosen file and persist it asynchronously. */
export function rememberDialogPath(userData, filePath) {
    const directory = path.dirname(filePath);
    if (!directory || directory === state.lastDirectory)
        return Promise.resolve();
    state = { lastDirectory: directory };
    writeQueue = writeQueue.then(async () => {
        const target = statePath(userData);
        await mkdir(path.dirname(target), { recursive: true });
        const temporary = `${target}.${process.pid}.tmp`;
        await writeFile(temporary, JSON.stringify(state), "utf8");
        await rename(temporary, target);
    }).catch(() => undefined);
    return writeQueue;
}
//# sourceMappingURL=file-dialog-store.js.map