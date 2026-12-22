import { type EncodingIssue, type EncodingRepairSummary } from "./mojibake.js";
export interface StagedTextResult {
    path: string;
    warnings: string[];
    repair?: EncodingRepairSummary;
    issue?: EncodingIssue;
    cleanup(): Promise<void>;
}
export interface StageTextFormatOptions {
    decoderLabel: string;
    encodingName: string;
    layer?: string;
}
export declare function isTextStagingExtension(extension: string): boolean;
export declare function stageTextFormatInput(filePath: string, extension: string, options: StageTextFormatOptions): Promise<StagedTextResult>;
//# sourceMappingURL=encoding-staging.d.ts.map