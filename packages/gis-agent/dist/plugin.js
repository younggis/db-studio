import { BuiltinTsAgentEngine } from "./engine.js";
import { LocalGisMcpServer } from "./mcp/server.js";
import { GisAgentSessionManager } from "./session.js";
import { createGisToolRegistry } from "./tools.js";
/**
 * Host-neutral facade for embedding the GIS Agent module in another app,
 * service or desktop shell. It owns a tool registry (built-ins + host tools),
 * a session manager and factories for engines/MCP servers.
 */
export class GisAgentPlugin {
    id;
    version;
    registry;
    sessions;
    options;
    constructor(options) {
        this.options = options;
        this.id = options.id?.trim() || "dbstudio.gis-agent";
        this.version = options.version?.trim() || "0.1.0";
        this.registry = createGisToolRegistry(options.tools ?? []);
        this.sessions = this.createSessionManager();
    }
    sessionOptions() {
        const { id: _id, version: _version, tools: _tools, ...core } = this.options;
        return core;
    }
    registerTool(tool, options = {}) {
        this.registry.register(tool, options);
        return this;
    }
    createEngine(overrides = {}) {
        return new BuiltinTsAgentEngine({
            env: this.options.env,
            modelClient: this.options.modelClient,
            resolveConnection: this.options.resolveConnection,
            createPostgisExecutor: this.options.createPostgisExecutor,
            databaseTransfer: this.options.databaseTransfer,
            createRuntime: this.options.createRuntime,
            systemPrompt: this.options.systemPrompt,
            now: this.options.now,
            registry: this.registry,
            ...overrides,
        });
    }
    createSessionManager(overrides = {}) {
        return new GisAgentSessionManager({
            ...this.sessionOptions(),
            registry: this.registry,
            ...overrides,
        });
    }
    createMcpServer(options) {
        return new LocalGisMcpServer({ ...options, registry: this.registry });
    }
    runtimeInfo() {
        return this.sessions.runtimeInfo();
    }
    describe() {
        const tools = this.registry.list();
        return {
            id: this.id,
            version: this.version,
            capabilities: {
                sessions: true,
                mcp: true,
                postgisPushdown: true,
                tools: true,
            },
            toolCount: tools.length,
            toolNames: tools.map((tool) => tool.name),
        };
    }
    async dispose() {
        await this.sessions.dispose();
    }
}
export function createGisAgentPlugin(options) {
    return new GisAgentPlugin(options);
}
//# sourceMappingURL=plugin.js.map