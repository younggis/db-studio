/** Dual-end tabular file import encoding & delimiter options (mirrors crates/app-native/src/table_file_import.rs). */
export declare const TABLE_IMPORT_ENCODING_OPTIONS: readonly [{
    readonly value: "AUTO";
    readonly label: "自动识别（UTF-8 / BOM / GDAL 默认）";
}, {
    readonly value: "UTF-8";
    readonly label: "UTF-8";
}, {
    readonly value: "CP936";
    readonly label: "GBK / CP936（简体中文）";
}, {
    readonly value: "GB18030";
    readonly label: "GB18030";
}, {
    readonly value: "BIG5";
    readonly label: "BIG5 / CP950（繁体中文）";
}, {
    readonly value: "CP1252";
    readonly label: "Windows-1252（西欧）";
}, {
    readonly value: "CP1251";
    readonly label: "Windows-1251（西里尔）";
}, {
    readonly value: "ISO-8859-1";
    readonly label: "ISO-8859-1 / Latin-1";
}, {
    readonly value: "CP932";
    readonly label: "Shift-JIS / CP932（日文）";
}, {
    readonly value: "CP949";
    readonly label: "EUC-KR / CP949（韩文）";
}, {
    readonly value: "ASCII";
    readonly label: "ASCII";
}];
export declare const TABLE_IMPORT_DELIMITER_OPTIONS: readonly [{
    readonly value: ",";
    readonly label: "逗号 (,)";
}, {
    readonly value: "\\t";
    readonly label: "制表符 (Tab)";
}, {
    readonly value: ";";
    readonly label: "分号 (;)";
}, {
    readonly value: "|";
    readonly label: "竖线 (|)";
}];
export declare function normalizeTableImportEncoding(value: string): string;
//# sourceMappingURL=table-import.d.ts.map