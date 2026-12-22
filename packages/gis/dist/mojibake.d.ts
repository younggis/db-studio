export type MojibakeStatus = "clean" | "repaired" | "uncertain" | "irrecoverable";
export interface MojibakeFinding {
    status: MojibakeStatus;
    kind?: string;
    repairedText?: string;
    confidence: number;
    reason?: string;
}
export interface MojibakeRepairSample {
    field?: string;
    before: string;
    after: string;
}
export interface EncodingRepairSummary {
    applied: boolean;
    kind?: string;
    layers?: string[];
    fields: string[];
    count: number;
    confidence?: number;
    samples: MojibakeRepairSample[];
}
export interface EncodingIssue {
    code: "garbled-text-blocked";
    layer?: string;
    status: "uncertain" | "irrecoverable";
    fields: string[];
    samples: Array<{
        field?: string;
        before: string;
    }>;
    message: string;
}
export declare class GisEncodingBlockedError extends Error {
    readonly issue: EncodingIssue;
    readonly code: "garbled-text-blocked";
    constructor(issue: EncodingIssue);
}
export declare function analyzeTextMojibake(text: string): MojibakeFinding;
export declare function planEncodingRepair(samples: Array<{
    field?: string;
    value: string;
}>, layer?: string): {
    repair?: EncodingRepairSummary;
    issue?: EncodingIssue;
};
//# sourceMappingURL=mojibake.d.ts.map