import { type ChatModelConfig } from "@db-studio/ai";
import { type DatasetHandle } from "@db-studio/gis-agent";
export { runGisMcpCli } from "@db-studio/gis-agent";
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
//# sourceMappingURL=gis-agent-cli.d.ts.map