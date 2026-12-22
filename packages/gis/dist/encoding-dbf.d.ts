import { type EncodingIssue, type EncodingRepairSummary } from "./mojibake.js";
export interface StagedVectorRepairResult {
    path: string;
    warnings: string[];
    repair?: EncodingRepairSummary;
    issue?: EncodingIssue;
}
export declare function textDecoderLabel(encoding: string): string;
export declare function decodeTextStrict(bytes: Buffer, encoding: string): string | undefined;
export declare function decodesTextStrictly(bytes: Buffer, encoding: string): boolean;
export declare function undecodableTextSample(bytes: Buffer, encoding: string): string;
export declare function encodeTextStrict(text: string, encoding: string): Buffer | undefined;
export declare function buildRepairStagingWarnings(repair: EncodingRepairSummary | undefined, issue: EncodingIssue | undefined, copyLabel: string): string[];
export declare function mergeEncodingIssues(primary: EncodingIssue | undefined, fallback: Omit<EncodingIssue, "code" | "status" | "message"> & {
    status: EncodingIssue["status"];
    message: string;
}): EncodingIssue;
export declare function stageRepairedShapefile(filePath: string, outputDirectory: string, encoding: string): Promise<StagedVectorRepairResult>;
//# sourceMappingURL=encoding-dbf.d.ts.map