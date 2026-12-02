export interface FileDialogState {
    lastDirectory?: string;
}
export declare function loadFileDialogState(userData: string): Promise<void>;
/** Default path for a native dialog: last used directory plus an optional file name. */
export declare function dialogDefaultPath(fileName?: string): string | undefined;
/** Remember the directory of a successfully chosen file and persist it asynchronously. */
export declare function rememberDialogPath(userData: string, filePath: string): Promise<void>;
//# sourceMappingURL=file-dialog-store.d.ts.map