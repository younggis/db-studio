/**
 * Three-tier encoding/mojibake diagnosis helpers aligned with `crates/gis-core/src/encoding_diag.rs`
 * and RecodeX's safety boundary principle:
 * - `clean`: no replacement markers or mojibake detected
 * - `reversible_candidate`: strict reversible inverse hint available
 * - `partial_loss`: replacement markers (`U+FFFD` / `锟斤拷`) alongside surviving characters
 * - `unrecoverable`: zero-residual replacement artifacts; never auto-overwrite
 */
export type RecoveryGrade = "clean" | "reversible_candidate" | "partial_loss" | "unrecoverable";
export declare const REPLACEMENT_MOJIBAKE_MARKER = "\u951F\u65A4\u62F7";
export interface TextRecoveryDiagnosis {
    grade: RecoveryGrade;
    fffdCount: number;
    hasMojibakeMarker: boolean;
    warning?: string;
}
export declare function recoveryGradeLabelZh(grade: RecoveryGrade): string;
export declare function diagnoseTextEncoding(text: string): TextRecoveryDiagnosis;
/** Count UTF-8 replacement sequences (`0xEF 0xBF 0xBD`) in raw bytes. */
export declare function countUtf8FffdBytes(bytes: Uint8Array): number;
//# sourceMappingURL=encoding-diag.d.ts.map