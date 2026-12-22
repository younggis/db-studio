import type { DatabaseEngine } from "./index.js";
export interface PrivilegeDiff {
    principal: string;
    schema: string;
    table: string;
    grants: string[];
    revokes: string[];
}
export declare function buildGrantRevokeSql(engine: DatabaseEngine, diff: PrivilegeDiff): string;
//# sourceMappingURL=rbac.d.ts.map