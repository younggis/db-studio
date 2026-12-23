/**
 * Three-tier encoding/mojibake diagnosis helpers aligned with `crates/gis-core/src/encoding_diag.rs`
 * and RecodeX's safety boundary principle:
 * - `clean`: no replacement markers or mojibake detected
 * - `reversible_candidate`: strict reversible inverse hint available
 * - `partial_loss`: replacement markers (`U+FFFD` / `锟斤拷`) alongside surviving characters
 * - `unrecoverable`: zero-residual replacement artifacts; never auto-overwrite
 */

export type RecoveryGrade = "clean" | "reversible_candidate" | "partial_loss" | "unrecoverable";

export const REPLACEMENT_MOJIBAKE_MARKER = "锟斤拷";

export interface TextRecoveryDiagnosis {
  grade: RecoveryGrade;
  fffdCount: number;
  hasMojibakeMarker: boolean;
  warning?: string;
}

export function recoveryGradeLabelZh(grade: RecoveryGrade): string {
  switch (grade) {
    case "clean":
      return "正常";
    case "reversible_candidate":
      return "可逆乱码候选";
    case "partial_loss":
      return "部分有损（含残留字节）";
    case "unrecoverable":
      return "物理不可恢复（含 U+FFFD 替换符）";
  }
}

export function diagnoseTextEncoding(text: string): TextRecoveryDiagnosis {
  let fffdCount = 0;
  let nonLoss = 0;
  for (const ch of text) {
    if (ch === "\uFFFD") {
      fffdCount += 1;
    } else if (!/\s/.test(ch)) {
      nonLoss += 1;
    }
  }
  const hasMojibakeMarker = text.includes(REPLACEMENT_MOJIBAKE_MARKER);
  if (fffdCount > 0 || hasMojibakeMarker) {
    const grade: RecoveryGrade = nonLoss === 0 ? "unrecoverable" : "partial_loss";
    return {
      grade,
      fffdCount,
      hasMojibakeMarker,
      warning: `检测到 ${fffdCount} 个 U+FFFD 替换符${hasMojibakeMarker ? "及「锟斤拷」标记" : ""}；原字节在替换时已物理丢失，禁止自动盲推覆写。`,
    };
  }
  return {
    grade: "clean",
    fffdCount: 0,
    hasMojibakeMarker: false,
  };
}

/** Count UTF-8 replacement sequences (`0xEF 0xBF 0xBD`) in raw bytes. */
export function countUtf8FffdBytes(bytes: Uint8Array): number {
  let count = 0;
  for (let i = 0; i + 2 < bytes.length; i += 1) {
    if (bytes[i] === 0xef && bytes[i + 1] === 0xbf && bytes[i + 2] === 0xbd) {
      count += 1;
    }
  }
  return count;
}
