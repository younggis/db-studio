import { describe, expect, it } from "vitest";
import { countUtf8FffdBytes, diagnoseTextEncoding, recoveryGradeLabelZh } from "./encoding-diag.js";

describe("encoding-diag parity helpers", () => {
  it("classifies clean UTF-8 Chinese text", () => {
    const diag = diagnoseTextEncoding("甘孜藏族自治州318国道");
    expect(diag.grade).toBe("clean");
    expect(diag.fffdCount).toBe(0);
    expect(recoveryGradeLabelZh(diag.grade)).toBe("正常");
  });

  it("blocks partial loss and pure U+FFFD replacement markers", () => {
    const partial = diagnoseTextEncoding("甘孜\uFFFD\uFFFDβ\uFFFD");
    expect(partial.grade).toBe("partial_loss");
    expect(partial.fffdCount).toBe(3);
    expect(partial.warning).toContain("U+FFFD");

    const pure = diagnoseTextEncoding("\uFFFD\uFFFD\uFFFD");
    expect(pure.grade).toBe("unrecoverable");
    expect(recoveryGradeLabelZh(pure.grade)).toContain("物理不可恢复");

    const marker = diagnoseTextEncoding("锟斤拷");
    expect(marker.hasMojibakeMarker).toBe(true);
    expect(marker.grade).toBe("partial_loss");
  });

  it("counts raw UTF-8 EF BF BD sequences", () => {
    const bytes = new Uint8Array([0xef, 0xbf, 0xbd, 0x31, 0xef, 0xbf, 0xbd]);
    expect(countUtf8FffdBytes(bytes)).toBe(2);
  });
});
