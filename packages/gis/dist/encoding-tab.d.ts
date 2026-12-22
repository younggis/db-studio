import { type StagedVectorRepairResult } from "./encoding-dbf.js";
export declare function enforceMapInfoTabCharset(filePath: string, encoding: string): Promise<void>;
/**
 * Extracts text runs from a bounded real MapInfo .dat sample without crossing
 * fixed-width field or record boundaries. Returns undefined when the header or
 * .dat layout cannot be interpreted so callers can keep the legacy fallback.
 */
export declare function sampleMapInfoTabDatText(datBytes: Buffer, header: Buffer): Buffer | undefined;
export declare function stageRepairedMapInfoTab(filePath: string, outputDirectory: string, encoding?: string): Promise<StagedVectorRepairResult>;
//# sourceMappingURL=encoding-tab.d.ts.map