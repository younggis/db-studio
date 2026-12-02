import { existsSync, statSync } from "node:fs";
import { mkdir, readFile, rename, writeFile } from "node:fs/promises";
import path from "node:path";

export interface FileDialogState {
  lastDirectory?: string;
}

const FILE_NAME = "file-dialogs.json";
let state: FileDialogState = {};
let writeQueue: Promise<void> = Promise.resolve();

function statePath(userData: string): string {
  return path.join(userData, FILE_NAME);
}

export async function loadFileDialogState(userData: string): Promise<void> {
  try {
    const parsed: unknown = JSON.parse(await readFile(statePath(userData), "utf8"));
    const directory = typeof parsed === "object" && parsed !== null
      ? (parsed as FileDialogState).lastDirectory
      : undefined;
    state = typeof directory === "string" && directory.trim() ? { lastDirectory: directory } : {};
  } catch {
    state = {};
  }
}

/** Default path for a native dialog: last used directory plus an optional file name. */
export function dialogDefaultPath(fileName?: string): string | undefined {
  const directory = state.lastDirectory;
  if (!directory || !existsSync(directory) || !statSync(directory).isDirectory()) return fileName;
  return fileName ? path.join(directory, fileName) : directory;
}

/** Remember the directory of a successfully chosen file and persist it asynchronously. */
export function rememberDialogPath(userData: string, filePath: string): Promise<void> {
  const directory = path.dirname(filePath);
  if (!directory || directory === state.lastDirectory) return Promise.resolve();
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
