import type { DatabaseEngine } from "./index.js";
export interface SqlSnippet {
    id: string;
    title: string;
    trigger: string;
    engineTags: string[];
    body: string;
    builtin?: boolean;
}
export declare const BUILTIN_SNIPPETS: readonly SqlSnippet[];
export declare function getSnippetsForEngine(engine: DatabaseEngine): SqlSnippet[];
//# sourceMappingURL=snippets.d.ts.map