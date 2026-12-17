import { type ChatModelConfig, type DatasetHandle } from "@db-studio/ai";
export interface GisAgentCliOptions {
    files: string[];
    prompt?: string;
    yes?: boolean;
    autoApproveTempSteps?: boolean;
    outputDir?: string;
    modelConfig: ChatModelConfig;
    streamJson?: boolean;
    env?: NodeJS.ProcessEnv;
    stdout?: NodeJS.WritableStream;
    stderr?: NodeJS.WritableStream;
    stdin?: NodeJS.ReadableStream;
}
export interface GisAgentCliResult {
    runId?: string;
    status: "completed" | "aborted" | "failed";
    error?: string;
    finalOutputs: DatasetHandle[];
    plan: Array<{
        stepId: string;
        toolName: string;
        status: string;
        outputHandle?: string;
        summary?: string;
    }>;
}
/**
 * CLI entry for the controlled GIS Agent: files must be selected before the
 * run; human logs stream to stderr (or NDJSON events to stdout with --stream).
 */
export declare function runGisAgentCli(options: GisAgentCliOptions): Promise<GisAgentCliResult>;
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
//# sourceMappingURL=gis-agent-cli.d.ts.map