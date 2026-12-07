import type { ChatModelConfig, EmbeddingModelConfig, RerankModelConfig } from "./types.js";
export declare class AiProviderError extends Error {
    readonly code: "configuration" | "network" | "timeout" | "cancelled" | "provider" | "response" | "unsupported_tools";
    constructor(message: string, code?: "configuration" | "network" | "timeout" | "cancelled" | "provider" | "response" | "unsupported_tools");
}
export declare function validateModelBaseUrl(value: string): Promise<URL>;
export declare function createChatCompletion(config: ChatModelConfig, messages: Array<{
    role: "system" | "user" | "assistant";
    content: string;
}>, options?: {
    signal?: AbortSignal;
    onDelta?: (value: string) => void;
    forceNonStreaming?: boolean;
    jsonMode?: boolean;
    disableThinking?: boolean;
}): Promise<string>;
export declare function testChatModel(config: ChatModelConfig, signal?: AbortSignal): Promise<void>;
export declare function createEmbedding(config: EmbeddingModelConfig, input: string | string[], signal?: AbortSignal): Promise<number[][]>;
export declare function rerank(config: RerankModelConfig, query: string, documents: string[], signal?: AbortSignal): Promise<Array<{
    index: number;
    relevanceScore: number;
}>>;
export declare function testEmbeddingModel(config: EmbeddingModelConfig, signal?: AbortSignal): Promise<number>;
export declare function testRerankModel(config: RerankModelConfig, signal?: AbortSignal): Promise<void>;
export interface ChatToolDefinition {
    type: "function";
    function: {
        name: string;
        description: string;
        parameters: Record<string, unknown>;
    };
}
export interface ChatToolCall {
    id: string;
    type: "function";
    function: {
        name: string;
        arguments: string;
    };
}
export type ChatToolMessage = {
    role: "system" | "user";
    content: string;
} | {
    role: "assistant";
    content: string | null;
    tool_calls?: ChatToolCall[];
} | {
    role: "tool";
    tool_call_id: string;
    content: string;
};
export interface ToolChatCompletionResult {
    content: string;
    toolCalls: ChatToolCall[];
}
export declare function createToolChatCompletion(config: ChatModelConfig, messages: ChatToolMessage[], tools: ChatToolDefinition[], options?: {
    signal?: AbortSignal;
    disableThinking?: boolean;
}): Promise<ToolChatCompletionResult>;
//# sourceMappingURL=provider.d.ts.map