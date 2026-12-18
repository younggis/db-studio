import { createToolChatCompletion, type ChatModelConfig } from "@db-studio/ai";
import {
  GisAgentSessionManager as CoreGisAgentSessionManager,
  type GisAgentSessionManagerOptions as CoreGisAgentSessionManagerOptions,
  type AgentModelClient,
} from "@db-studio/gis-agent";

export type {
  CreateGisAgentSessionInput,
  GisAgentSessionFileInput,
  StartGisAgentRunInput,
} from "@db-studio/gis-agent";

export interface GisAgentSessionManagerOptions extends Omit<CoreGisAgentSessionManagerOptions, "resolveModelClient"> {
  /** Host-specific model settings resolver; adapted to a generic AgentModelClient here. */
  modelConfigProvider?: (modelId?: string) => Promise<ChatModelConfig | undefined>;
}

/**
 * Sidecar/Electron host adapter around the standalone GIS Agent session
 * manager. The only host-specific concern left here is translating the
 * desktop AI model settings into the generic AgentModelClient contract.
 */
export class GisAgentSessionManager extends CoreGisAgentSessionManager {
  constructor(options: GisAgentSessionManagerOptions) {
    const { modelConfigProvider, ...coreOptions } = options;
    super({
      ...coreOptions,
      resolveModelClient: async (modelId): Promise<AgentModelClient | undefined> => {
        const config = await modelConfigProvider?.(modelId);
        if (!config) return undefined;
        return (request) =>
          createToolChatCompletion(config, request.messages, request.tools, { signal: request.signal });
      },
    });
  }
}

export function publicError(error: unknown): Error {
  return error instanceof Error ? error : new Error(String(error));
}
