import type { AgentToolDefinition } from "../types.js";
import type { GisToolDescriptor, GisToolRuntime, ToolOutcome } from "./contracts.js";
export declare function createGisToolRegistry(extraTools?: readonly GisToolDescriptor[]): GisToolRegistry;
export declare class GisToolRegistry {
    private readonly tools;
    constructor(extraTools?: readonly GisToolDescriptor[]);
    /**
     * Registers a custom/plugin tool. Names must stay inside the gis_* namespace
     * and may only override an existing tool when `replace` is explicit.
     */
    register(tool: GisToolDescriptor, options?: {
        replace?: boolean;
    }): void;
    unregister(name: string): boolean;
    list(): GisToolDescriptor[];
    get(name: string): GisToolDescriptor | undefined;
    has(name: string): boolean;
    toOpenAiTools(): AgentToolDefinition[];
    execute(name: string, args: Record<string, unknown>, ctx: GisToolRuntime): Promise<ToolOutcome>;
}
//# sourceMappingURL=registry.d.ts.map