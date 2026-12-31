/** Dual-end tabular file import encoding & delimiter options (mirrors crates/app-native/src/table_file_import.rs). */
export const TABLE_IMPORT_ENCODING_OPTIONS = [
    { value: "AUTO", label: "自动识别（UTF-8 / BOM / GDAL 默认）" },
    { value: "UTF-8", label: "UTF-8" },
    { value: "CP936", label: "GBK / CP936（简体中文）" },
    { value: "GB18030", label: "GB18030" },
    { value: "BIG5", label: "BIG5 / CP950（繁体中文）" },
    { value: "CP1252", label: "Windows-1252（西欧）" },
    { value: "CP1251", label: "Windows-1251（西里尔）" },
    { value: "ISO-8859-1", label: "ISO-8859-1 / Latin-1" },
    { value: "CP932", label: "Shift-JIS / CP932（日文）" },
    { value: "CP949", label: "EUC-KR / CP949（韩文）" },
    { value: "ASCII", label: "ASCII" },
];
export const TABLE_IMPORT_DELIMITER_OPTIONS = [
    { value: ",", label: "逗号 (,)" },
    { value: "\\t", label: "制表符 (Tab)" },
    { value: ";", label: "分号 (;)" },
    { value: "|", label: "竖线 (|)" },
];
export function normalizeTableImportEncoding(value) {
    const upper = value.trim().toUpperCase().replace(/_/g, "-");
    const aliases = {
        GBK: "CP936", "GB-2312": "CP936", GB2312: "CP936", "936": "CP936",
        "WINDOWS-936": "CP936", MS936: "CP936",
        UTF8: "UTF-8", "UTF-8-SIG": "UTF-8",
        BIG5: "CP950", CP950: "CP950",
        "SHIFT-JIS": "CP932", SJIS: "CP932", CP932: "CP932",
        "EUC-KR": "CP949", CP949: "CP949",
        LATIN1: "ISO-8859-1", "ISO8859-1": "ISO-8859-1",
        "WINDOWS-1252": "CP1252", CP1252: "CP1252",
        "WINDOWS-1251": "CP1251", CP1251: "CP1251",
    };
    return aliases[upper] ?? upper;
}
//# sourceMappingURL=table-import.js.map