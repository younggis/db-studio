import { BuiltinTsAgentEngine, type BuiltinTsAgentEngineOptions } from "./engine.js";
import { LocalGisMcpServer, type LocalGisMcpServerOptions } from "./mcp/server.js";
import { GisAgentSessionManager, type GisAgentSessionManagerOptions } from "./session.js";
import { createGisToolRegistry, type GisToolDescriptor, type GisToolRegistry } from "./tools.js";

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
export class GisAgentPlugin {
  readonly id: string;
  readonly version: string;
  readonly registry: GisToolRegistry;
  readonly sessions: GisAgentSessionManager;
  private readonly options: GisAgentPluginOptions;

  constructor(options: GisAgentPluginOptions) {
    this.options = options;
    this.id = options.id?.trim() || "dbstudio.gis-agent";
    this.version = options.version?.trim() || "0.1.0";
    this.registry = createGisToolRegistry(options.tools ?? []);
    this.sessions = this.createSessionManager();
  }

  private sessionOptions(): GisAgentSessionManagerOptions {
    const { id: _id, version: _version, tools: _tools, ...core } = this.options;
    return core;
  }

  registerTool(tool: GisToolDescriptor, options: { replace?: boolean } = {}): this {
    this.registry.register(tool, options);
    return this;
  }

  createEngine(overrides: Partial<BuiltinTsAgentEngineOptions> = {}): BuiltinTsAgentEngine {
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

  createSessionManager(overrides: Partial<GisAgentSessionManagerOptions> = {}): GisAgentSessionManager {
    return new GisAgentSessionManager({
      ...this.sessionOptions(),
      registry: this.registry,
      ...overrides,
    });
  }

  createMcpServer(options: Omit<LocalGisMcpServerOptions, "registry">): LocalGisMcpServer {
    return new LocalGisMcpServer({ ...options, registry: this.registry });
  }

  runtimeInfo(): ReturnType<GisAgentSessionManager["runtimeInfo"]> {
    return this.sessions.runtimeInfo();
  }

  describe(): GisAgentPluginDescriptor {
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

  async dispose(): Promise<void> {
    await this.sessions.dispose();
  }
}

export function createGisAgentPlugin(options: GisAgentPluginOptions): GisAgentPlugin {
  return new GisAgentPlugin(options);
}
