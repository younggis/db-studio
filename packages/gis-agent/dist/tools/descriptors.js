import { POSTGIS_OUTPUT_SCHEMA_PROPERTIES, POSTGIS_PUSHDOWN_TOOL_MAP } from "./postgis.js";
import { appendCoreTools } from "./descriptors-core.js";
import { appendOverlayTools } from "./descriptors-overlay.js";
import { appendDataTools } from "./descriptors-data.js";
import { appendVectorAdvancedTools } from "./descriptors-vector-advanced.js";
import { appendRasterTools } from "./descriptors-raster.js";
import { appendSpatialHarnessTools } from "./descriptors-harness.js";
import { appendWhiteboxTools } from "./descriptors-whitebox.js";
export function buildToolDescriptors() {
    const tools = [];
    appendCoreTools(tools);
    appendOverlayTools(tools);
    appendDataTools(tools);
    appendVectorAdvancedTools(tools);
    appendRasterTools(tools);
    appendSpatialHarnessTools(tools);
    appendWhiteboxTools(tools);
    const postgisToolNames = new Set(Object.keys(POSTGIS_PUSHDOWN_TOOL_MAP));
    for (const tool of tools) {
        if (!postgisToolNames.has(tool.name))
            continue;
        const existingRisk = tool.riskForArgs;
        const baseRisk = tool.risk;
        tool.riskForArgs = (args) => {
            if (args.outputMode === "temp_table")
                return "L3";
            return existingRisk ? existingRisk(args) : baseRisk;
        };
        const existingProperties = (tool.inputSchema.properties ?? {});
        tool.inputSchema = {
            ...tool.inputSchema,
            properties: { ...existingProperties, ...POSTGIS_OUTPUT_SCHEMA_PROPERTIES },
        };
    }
    return tools;
}
//# sourceMappingURL=descriptors.js.map