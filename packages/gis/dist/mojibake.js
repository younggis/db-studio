export class GisEncodingBlockedError extends Error {
    issue;
    code = "garbled-text-blocked";
    constructor(issue) {
        super(issue.message);
        this.issue = issue;
        this.name = "GisEncodingBlockedError";
    }
}
const MIN_SCORE_GAIN = 3;
const MIN_CANDIDATE_MARGIN = 1.5;
const UTF8_DECODE_BONUS = 8;
const GARBLED_TEXT_ISSUE_THRESHOLD = 0;
const MAX_REPAIR_SAMPLES = 8;
const MAX_ISSUE_SAMPLES = 8;
// Simplified characters that are frequent in Chinese text, plus traditional
// characters common in place names and attributes. Characters that only occur
// in GB2312 level 1 are scored lower so cross-decoded CJK garbage cannot
// outrank a real repair.
const CORE_CJK_CHARS = new Set("的一是在不了有和人这中大为上个国我以要他时来用们生到作地于出就分对成会可主发年动同工也能下过子说产种面而方后多定行学法所民得经十三之进着等部度家电力里如水化高自二理起小物现实加量都两体制机当使点从业本去把性好应开它合还因由其些然前外天政四日那社义事平形相全表间样与关各重新线内数正心反你明看原又么利比或但质气第向道命此变条只没结解问意建月公无系军很情者最立代想已通并提直题党程展五果料象员革位入常文总次品式活设及管特件长求老头基资边流路级少图山统接知较将组见计别她手角期根论运农指几九区强放决西被干做必战先回则任取据处队南给色光门即保治北造百规热领七海口东导器压志世金增争济阶油思术极交受联什认六共权收证改清己美再采转更单风切打白教速花带安场身车例真务具万每目至达走积示议声报斗完类八离华名确才科张信马节话米整空元况今集温传土许步群广石记需段研界拉林律叫且究观越织装影算低持音众书布复容儿须际商非验连断深难近矿千周委素技备半办青省列习响约支般史感劳便团往酸历市克何除消构府称太准精值号率族维划选标写存候毛亲快效斯院查江型眼王按格养易置派层片始却专状育厂京识适属圆包火住调满县局照参红细引听该铁价严龙飞川村镇乡街桥湖公园风景名胜坝州藏羌彝"
    + "臺臺灣縣區鎮鄉號國東門長開關萬廣華龍飛車馬風雲電點線圖體學機發經實無義動點產種進著過這為時來們與關條結問建軍變總級統處給導壓濟術聯權證單場車務萬達積議聲報類離確張節話傳許廣記研織裝眾書復須際驗斷礦備辦響歷構稱準維劃標寫親院查養置層專廠識適圓調滿縣照參紅細聽鐵價嚴橋園景勝");
const CP1252_SPECIAL = new Set([
    0x20ac, 0x201a, 0x0192, 0x201e, 0x2026, 0x2020, 0x2021, 0x02c6, 0x2030, 0x0160, 0x2039, 0x0152, 0x017d,
    0x2018, 0x2019, 0x201c, 0x201d, 0x2022, 0x2013, 0x2014, 0x02dc, 0x2122, 0x0161, 0x203a, 0x0153, 0x017e, 0x0178,
]);
let gb2312Level1Chars;
function gb2312Level1Set() {
    if (gb2312Level1Chars)
        return gb2312Level1Chars;
    const chars = new Set();
    const decoder = new TextDecoder("gbk");
    for (let high = 0xb0; high <= 0xd7; high += 1) {
        for (let low = 0xa1; low <= 0xfe; low += 1) {
            if (high === 0xd7 && low > 0xf9)
                break;
            const character = decoder.decode(Uint8Array.of(high, low));
            if ([...character].length === 1)
                chars.add(character);
        }
    }
    gb2312Level1Chars = chars;
    return chars;
}
function codePointLength(text) {
    let count = 0;
    for (const _character of text)
        count += 1;
    return count;
}
function hasNonAscii(text) {
    for (const character of text) {
        if (character.codePointAt(0) >= 0x80)
            return true;
    }
    return false;
}
function scoreText(text) {
    let total = 0;
    let count = 0;
    let consecutiveAccented = 0;
    const level1 = gb2312Level1Set();
    for (const character of text) {
        count += 1;
        const code = character.codePointAt(0);
        if (code === 0xfffd) {
            total -= 8;
            consecutiveAccented = 0;
            continue;
        }
        const isLatinExtended = code >= 0x00c0 && code <= 0x024f;
        const isOtherScript = code >= 0x0370 && code <= 0x04ff;
        if (code >= 0x3040 && code <= 0x30ff) {
            total += 4;
            consecutiveAccented = 0;
        }
        else if (code >= 0xff61 && code <= 0xff9f) {
            total += 2;
            consecutiveAccented = 0;
        }
        else if (code >= 0xac00 && code <= 0xd7a3) {
            total += 4;
            consecutiveAccented = 0;
        }
        else if ((code >= 0x4e00 && code <= 0x9fff) || (code >= 0x3400 && code <= 0x4dbf)) {
            total += CORE_CJK_CHARS.has(character) ? 9 : level1.has(character) ? 5 : 0;
            consecutiveAccented = 0;
        }
        else if ((code >= 0x3000 && code <= 0x303f) || (code >= 0xff00 && code <= 0xff60)) {
            total += 2;
            consecutiveAccented = 0;
        }
        else if (isLatinExtended) {
            consecutiveAccented += 1;
            total += consecutiveAccented >= 2 ? -2 : 1;
        }
        else if (isOtherScript) {
            total += 2;
            consecutiveAccented = 0;
        }
        else if (/[A-Za-z0-9 .,:;_\\/()\-]/.test(character)) {
            total += 1;
            consecutiveAccented = 0;
        }
        else if (code >= 0x0080 && code <= 0x009f) {
            total -= 4;
            consecutiveAccented = 0;
        }
        else if (code >= 0x00a0 && code <= 0x00bf) {
            total -= 2;
            consecutiveAccented = 0;
        }
        else {
            consecutiveAccented = 0;
        }
    }
    return count === 0 ? 0 : total / count;
}
function hasMojibakeSignal(text) {
    const characters = [...text];
    for (const character of characters) {
        const code = character.codePointAt(0);
        if (code >= 0x80 && code <= 0x9f)
            return true;
    }
    let extended = 0;
    let symbol = 0;
    for (const character of characters) {
        const code = character.codePointAt(0);
        if (code >= 0x00c0 && code <= 0x024f)
            extended += 1;
        if ((code >= 0x00a1 && code <= 0x00bf) || CP1252_SPECIAL.has(code))
            symbol += 1;
    }
    if ((extended >= 1 && symbol >= 1) || symbol >= 2 || extended >= 2)
        return true;
    const cjk = characters.filter((character) => {
        const code = character.codePointAt(0);
        return (code >= 0x4e00 && code <= 0x9fff) || (code >= 0x3400 && code <= 0x4dbf);
    });
    if (cjk.length >= 2) {
        const level1 = gb2312Level1Set();
        const uncommon = cjk.filter((character) => !CORE_CJK_CHARS.has(character) && !level1.has(character)).length;
        if (uncommon >= 2 && uncommon / cjk.length >= 0.5)
            return true;
    }
    return false;
}
function mixesIncompatibleScripts(text) {
    let hasCjk = false;
    let hasKana = false;
    let hasHangul = false;
    let hasOther = false;
    for (const character of text) {
        const code = character.codePointAt(0);
        if (code >= 0xac00 && code <= 0xd7a3)
            hasHangul = true;
        else if ((code >= 0x3040 && code <= 0x30ff) || (code >= 0xff61 && code <= 0xff9f))
            hasKana = true;
        else if ((code >= 0x4e00 && code <= 0x9fff) || (code >= 0x3400 && code <= 0x4dbf))
            hasCjk = true;
        else if (code >= 0x0370 && code <= 0x04ff)
            hasOther = true;
    }
    if (hasHangul && (hasCjk || hasKana || hasOther))
        return true;
    if (hasOther && (hasCjk || hasKana))
        return true;
    return false;
}
const strictDecoderCache = new Map();
function strictDecode(bytes, label) {
    let decoder = strictDecoderCache.get(label);
    if (!decoder) {
        decoder = new TextDecoder(label, { fatal: true });
        strictDecoderCache.set(label, decoder);
    }
    try {
        return decoder.decode(bytes);
    }
    catch {
        strictDecoderCache.delete(label);
        return undefined;
    }
}
const range = (from, to) => Array.from({ length: to - from + 1 }, (_, index) => from + index);
const DBCS_SPECS = {
    gbk: {
        label: "gbk",
        leads: range(0x81, 0xfe),
        trails: [...range(0x40, 0x7e), ...range(0x80, 0xfe)],
    },
    big5: {
        label: "big5",
        leads: range(0x81, 0xfe),
        trails: [...range(0x40, 0x7e), ...range(0xa1, 0xfe)],
    },
    sjis: {
        label: "shift_jis",
        leads: [...range(0x81, 0x9f), ...range(0xe0, 0xfc)],
        trails: [...range(0x40, 0x7e), ...range(0x80, 0xfc)],
    },
    euckr: {
        label: "euc-kr",
        leads: range(0x81, 0xfe),
        trails: [...range(0x41, 0x5a), ...range(0x61, 0x7a), ...range(0x81, 0xfe)],
    },
};
const reverseMaps = new Map();
function dbcsReverseMap(name) {
    const cached = reverseMaps.get(name);
    if (cached)
        return cached;
    const spec = DBCS_SPECS[name];
    const map = new Map();
    for (let byte = 0; byte < 0x80; byte += 1)
        map.set(String.fromCharCode(byte), byte);
    for (let byte = 0x80; byte <= 0xff; byte += 1) {
        const decoded = strictDecode(Uint8Array.of(byte), spec.label);
        if (decoded !== undefined && [...decoded].length === 1 && !map.has(decoded))
            map.set(decoded, byte);
    }
    const decoder = new TextDecoder(spec.label, { fatal: true });
    for (const lead of spec.leads) {
        for (const trail of spec.trails) {
            let decoded;
            try {
                decoded = decoder.decode(Uint8Array.of(lead, trail));
            }
            catch {
                continue;
            }
            if ([...decoded].length === 1 && !map.has(decoded))
                map.set(decoded, (lead << 8) | trail);
        }
    }
    reverseMaps.set(name, map);
    return map;
}
let cp1252ReverseMapCache;
function cp1252ReverseMap() {
    if (cp1252ReverseMapCache)
        return cp1252ReverseMapCache;
    const map = new Map();
    const decoder = new TextDecoder("windows-1252");
    for (let byte = 0; byte <= 0xff; byte += 1) {
        const decoded = decoder.decode(Uint8Array.of(byte));
        if ([...decoded].length === 1 && !map.has(decoded))
            map.set(decoded, byte);
    }
    cp1252ReverseMapCache = map;
    return map;
}
function encodeFromReverseMap(text, map) {
    const bytes = [];
    for (const character of text) {
        const value = map.get(character);
        if (value === undefined)
            return undefined;
        if (value <= 0xff) {
            bytes.push(value);
        }
        else {
            bytes.push((value >> 8) & 0xff, value & 0xff);
        }
    }
    return Uint8Array.from(bytes);
}
let cachedCodecs;
function getCodecs() {
    if (cachedCodecs)
        return cachedCodecs;
    const utf8Encoder = new TextEncoder();
    const dbcsCodec = (name, mapName, label) => ({
        name,
        encodeStrict: (text) => encodeFromReverseMap(text, dbcsReverseMap(mapName)),
        decodeStrict: (bytes) => strictDecode(bytes, label),
    });
    cachedCodecs = [
        {
            name: "utf8",
            encodeStrict: (text) => {
                for (const character of text) {
                    const code = character.codePointAt(0);
                    if (code >= 0xd800 && code <= 0xdfff)
                        return undefined;
                }
                return utf8Encoder.encode(text);
            },
            decodeStrict: (bytes) => strictDecode(bytes, "utf-8"),
        },
        dbcsCodec("gbk", "gbk", "gbk"),
        // The GB18030 decoder handles four-byte sequences; its encoder uses the
        // shared two-byte GBK plane, which covers common CJK and mojibake input.
        dbcsCodec("gb18030", "gbk", "gb18030"),
        dbcsCodec("big5", "big5", "big5"),
        dbcsCodec("sjis", "sjis", "shift_jis"),
        dbcsCodec("euckr", "euckr", "euc-kr"),
        {
            name: "latin1",
            encodeStrict: (text) => {
                const bytes = [];
                for (const character of text) {
                    const code = character.codePointAt(0);
                    if (code > 0xff)
                        return undefined;
                    bytes.push(code);
                }
                return Uint8Array.from(bytes);
            },
            decodeStrict: (bytes) => {
                let decoded = "";
                for (const byte of bytes)
                    decoded += String.fromCharCode(byte);
                return decoded;
            },
        },
        {
            name: "cp1252",
            encodeStrict: (text) => encodeFromReverseMap(text, cp1252ReverseMap()),
            decodeStrict: (bytes) => strictDecode(bytes, "windows-1252"),
        },
    ];
    return cachedCodecs;
}
function findRepairCandidates(text) {
    const codecs = getCodecs();
    const originalLength = codePointLength(text);
    let frontier = [{ text, path: [] }];
    const seen = new Set([text]);
    const bestByText = new Map();
    for (let depth = 0; depth < 2; depth += 1) {
        const next = [];
        for (const state of frontier) {
            const stateLength = codePointLength(state.text);
            for (const encoder of codecs) {
                if (encoder.name === "utf8")
                    continue;
                const bytes = encoder.encodeStrict(state.text);
                if (bytes === undefined)
                    continue;
                const hasHighByte = bytes.some((byte) => byte >= 0x80);
                if (!hasHighByte)
                    continue;
                for (const decoder of codecs) {
                    if (decoder.name === encoder.name)
                        continue;
                    const decoded = decoder.decodeStrict(bytes);
                    if (decoded === undefined || decoded === state.text || decoded === text)
                        continue;
                    if (!hasNonAscii(decoded) || decoded.includes("\uFFFD"))
                        continue;
                    if (codePointLength(decoded) > stateLength || codePointLength(decoded) > originalLength)
                        continue;
                    if (mixesIncompatibleScripts(decoded))
                        continue;
                    const path = [...state.path, `${encoder.name}->${decoder.name}`];
                    const score = scoreText(decoded) + (decoder.name === "utf8" ? UTF8_DECODE_BONUS : 0);
                    const existing = bestByText.get(decoded);
                    if (!existing) {
                        bestByText.set(decoded, { text: decoded, score, path });
                    }
                    else if (path.length < existing.path.length) {
                        existing.path = path;
                    }
                    if (depth === 0 && !seen.has(decoded) && hasMojibakeSignal(decoded)) {
                        seen.add(decoded);
                        next.push({ text: decoded, path });
                    }
                }
            }
        }
        frontier = next;
    }
    return [...bestByText.values()].sort((left, right) => right.score - left.score || left.path.length - right.path.length);
}
export function analyzeTextMojibake(text) {
    if (text.length === 0)
        return { status: "clean", confidence: 1, reason: "Empty text." };
    if (!hasNonAscii(text))
        return { status: "clean", confidence: 1, reason: "ASCII-only text." };
    if (/\uFFFD{2,}/.test(text)) {
        return {
            status: "irrecoverable",
            kind: "replacement-character-run",
            confidence: 1,
            reason: "Consecutive U+FFFD replacement characters cannot be repaired.",
        };
    }
    if (text.includes("锟斤拷")) {
        return {
            status: "irrecoverable",
            kind: "gbk-replacement-artifact",
            confidence: 1,
            reason: "The text contains the GBK replacement artifact 锟斤拷, which cannot be repaired.",
        };
    }
    if (text.includes("ï¿½")) {
        return {
            status: "irrecoverable",
            kind: "latin1-replacement-artifact",
            confidence: 1,
            reason: "The text contains the Latin-1 replacement artifact ï¿½, which cannot be repaired.",
        };
    }
    if (text.includes("\uFFFD")) {
        return {
            status: "irrecoverable",
            kind: "replacement-character",
            confidence: 1,
            reason: "The text contains a U+FFFD replacement character, which cannot be repaired.",
        };
    }
    if (!hasMojibakeSignal(text)) {
        return { status: "clean", confidence: 0.9, reason: "No mojibake signal detected." };
    }
    const currentScore = scoreText(text);
    const candidates = findRepairCandidates(text);
    if (candidates.length === 0) {
        return { status: "clean", confidence: 0.8, reason: "No valid encoding repair candidate." };
    }
    const best = candidates[0];
    const second = candidates[1];
    const gain = best.score - currentScore;
    const margin = best.score - (second ? second.score : currentScore);
    if (gain < MIN_SCORE_GAIN) {
        return { status: "clean", confidence: 0.8, reason: "Encoding repair score gain is too small." };
    }
    if (margin < MIN_CANDIDATE_MARGIN) {
        return {
            status: "uncertain",
            confidence: 0.5,
            reason: "Ambiguous encoding repair candidates; refusing to guess.",
        };
    }
    const confidence = Math.min(0.99, Math.max(0, Math.round((0.6 + gain / 20 + margin / 10) * 100) / 100));
    return {
        status: "repaired",
        kind: best.path.join("+"),
        repairedText: best.text,
        confidence,
        reason: `Re-encoded mojibake repaired via ${best.path.join("+")}.`,
    };
}
export function planEncodingRepair(samples, layer) {
    const repairFields = new Set();
    const repairKinds = new Set();
    const repairSamples = [];
    const repairConfidences = [];
    let repairCount = 0;
    const issueFields = new Set();
    const issueSamples = [];
    let issueCount = 0;
    let hasIrrecoverable = false;
    for (const sample of samples) {
        const finding = analyzeTextMojibake(sample.value);
        const field = sample.field;
        if (finding.status === "repaired" && finding.repairedText !== undefined) {
            repairCount += 1;
            if (field)
                repairFields.add(field);
            if (finding.kind)
                repairKinds.add(finding.kind);
            repairConfidences.push(finding.confidence);
            if (repairSamples.length < MAX_REPAIR_SAMPLES) {
                repairSamples.push({
                    ...(field ? { field } : {}),
                    before: sample.value,
                    after: finding.repairedText,
                });
            }
        }
        else if (finding.status === "uncertain" || finding.status === "irrecoverable") {
            issueCount += 1;
            if (field)
                issueFields.add(field);
            if (finding.status === "irrecoverable")
                hasIrrecoverable = true;
            if (issueSamples.length < MAX_ISSUE_SAMPLES) {
                issueSamples.push({
                    ...(field ? { field } : {}),
                    before: sample.value,
                });
            }
        }
    }
    const plan = {};
    if (repairCount > 0) {
        const kinds = [...repairKinds];
        const averageConfidence = repairConfidences.reduce((total, value) => total + value, 0) / repairConfidences.length;
        plan.repair = {
            applied: true,
            ...(kinds.length === 1 ? { kind: kinds[0] } : {}),
            ...(layer ? { layers: [layer] } : {}),
            fields: [...repairFields],
            count: repairCount,
            confidence: Math.round(averageConfidence * 100) / 100,
            samples: repairSamples,
        };
    }
    if (issueCount > GARBLED_TEXT_ISSUE_THRESHOLD) {
        const status = hasIrrecoverable ? "irrecoverable" : "uncertain";
        const message = hasIrrecoverable
            ? `Detected ${issueCount} garbled text sample(s) containing irreversible replacement artifacts. Provide a clean source file or explicitly confirm continuing.`
            : `Detected ${issueCount} garbled text sample(s) with ambiguous repairs. Verify the source encoding or explicitly confirm continuing.`;
        plan.issue = {
            code: "garbled-text-blocked",
            ...(layer ? { layer } : {}),
            status,
            fields: [...issueFields],
            samples: issueSamples,
            message,
        };
    }
    return plan;
}
//# sourceMappingURL=mojibake.js.map