import { BuiltinTsAgentEngine, type BuiltinTsAgentEngineOptions } from "./engine.js";
import { LocalGisMcpServer, type LocalGisMcpServerOptions } from "./mcp/server.js";
import { GisAgentSessionManager, type GisAgentSessionManagerOptions } from "./session.js";
import { type GisToolDescriptor, type GisToolRegistry } from "./tools.js";
export interface GisAgentPluginOptions extends Omit<GisAgentSessionManagerOptions, "registry"> {
    id?: string;
    version?: string;
    /** Extra gis_* tools contributed by the host/plugin. */
    tools?: readonly GisToolDescriptor[];
}
export interface GisAgentPluginDescriptor {
    id: string;
    version: string;
    capabilities: {
        sessions: boolean;
        mcp: boolean;
        postgisPushdown: boolean;
        tools: boolean;
    };
    toolCount: number;
    toolNames: string[];
}
/**
 * Host-neutral facade for embedding the GIS Agent module in another app,
 * service or desktop shell. It owns a tool registry (built-ins + host tools),
 * a session manager and factories for engines/MCP servers.
 */
export declare class GisAgentPlugin {
    readonly id: string;
    readonly version: string;
    readonly registry: GisToolRegistry;
    readonly sessions: GisAgentSessionManager;
    private readonly options;
    constructor(options: GisAgentPluginOptions);
    private sessionOptions;
    registerTool(tool: GisToolDescriptor, options?: {
        replace?: boolean;
    }): this;
    createEngine(overrides?: Partial<BuiltinTsAgentEngineOptions>): BuiltinTsAgentEngine;
    createSessionManager(overrides?: Partial<GisAgentSessionManagerOptions>): GisAgentSessionManager;
    createMcpServer(options: Omit<LocalGisMcpServerOptions, "registry">): LocalGisMcpServer;
    runtimeInfo(): ReturnType<GisAgentSessionManager["runtimeInfo"]>;
    describe(): GisAgentPluginDescriptor;
    dispose(): Promise<void>;
}
export declare function createGisAgentPlugin(options: GisAgentPluginOptions): GisAgentPlugin;
//# sourceMappingURL=plugin.d.ts.map