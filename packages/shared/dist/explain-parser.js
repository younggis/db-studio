export function parsePostgresExplainJson(jsonStr) {
    const parsed = JSON.parse(jsonStr);
    const rootObj = parsed[0]?.Plan;
    if (!rootObj)
        throw new Error("PostgreSQL EXPLAIN JSON missing Plan node.");
    const warnings = [];
    const walk = (plan) => {
        const operation = String(plan["Node Type"] ?? "Unknown");
        const relation = typeof plan["Relation Name"] === "string" ? plan["Relation Name"] : undefined;
        let warning;
        if (operation === "Seq Scan") {
            warning = `全表扫描：${relation ?? "未知表"}`;
            warnings.push(warning);
        }
        const rawPlans = Array.isArray(plan.Plans) ? plan.Plans : [];
        return {
            operation,
            relation,
            estimatedRows: typeof plan["Plan Rows"] === "number" ? plan["Plan Rows"] : undefined,
            actualRows: typeof plan["Actual Rows"] === "number" ? plan["Actual Rows"] : undefined,
            totalCost: typeof plan["Total Cost"] === "number" ? plan["Total Cost"] : undefined,
            actualTimeMs: typeof plan["Actual Total Time"] === "number" ? plan["Actual Total Time"] : undefined,
            warning,
            children: rawPlans.map(walk),
        };
    };
    const root = walk(rootObj);
    return {
        mode: "structured-tree",
        summary: `根节点：${root.operation} · 预估代价 ${(root.totalCost ?? 0).toFixed(2)}${warnings.length ? ` · ${warnings.length} 项警告` : ""}`,
        rootNodes: [root],
        warnings,
        rawText: jsonStr,
    };
}
export function parseMysqlExplainJson(jsonStr) {
    const parsed = JSON.parse(jsonStr);
    const warnings = [];
    const rootNodes = [];
    const walk = (v) => {
        const tbl = v.table;
        if (tbl) {
            const access = String(tbl.access_type ?? "unknown");
            const name = typeof tbl.table_name === "string" ? tbl.table_name : undefined;
            let warning;
            if (access.toUpperCase() === "ALL") {
                warning = `全表扫描 (ALL)：${name ?? "未知表"}`;
                warnings.push(warning);
            }
            const costInfo = tbl.cost_info;
            const readCost = costInfo?.read_cost;
            rootNodes.push({
                operation: `Table Scan (${access})`,
                relation: name,
                estimatedRows: typeof tbl.rows_examined_per_scan === "number" ? tbl.rows_examined_per_scan : undefined,
                totalCost: typeof readCost === "number" ? readCost : typeof readCost === "string" ? Number.parseFloat(readCost) : undefined,
                warning,
                children: [],
            });
        }
        if (Array.isArray(v.nested_loop)) {
            for (const item of v.nested_loop)
                walk(item);
        }
        if (v.query_block && typeof v.query_block === "object") {
            walk(v.query_block);
        }
    };
    walk(parsed);
    return {
        mode: "structured-tree",
        summary: `MySQL 执行计划：${rootNodes.length} 个扫描节点${warnings.length ? ` · ${warnings.length} 项全表扫描警告` : ""}`,
        rootNodes,
        warnings,
        rawText: jsonStr,
    };
}
//# sourceMappingURL=explain-parser.js.map