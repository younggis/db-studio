export interface GisMcpCliOptions {
    files: string[];
    outputDir?: string;
    yes?: boolean;
    autoApproveTempSteps?: boolean;
    env?: NodeJS.ProcessEnv;
    stdin?: NodeJS.ReadableStream;
    stdout?: NodeJS.WritableStream;
    stderr?: NodeJS.WritableStream;
}
/**
 * Serves the controlled GIS tool registry as a local stdio MCP server for
 * Codex CLI/SDK. Only gis_* tools are exposed; L3 writes require --yes or an
 * external approval bridge, and temp workspaces are cleaned when stdin closes.
 */
export declare function runGisMcpCli(options: GisMcpCliOptions): Promise<{
    closed: true;
}>;
//# sourceMappingURL=mcp-cli.d.ts.map