import type { TableInfo } from "@db-studio/shared";
import { MySqlAdapter } from "./mysql.js";
import { PostgresAdapter } from "./postgres.js";
export declare class OceanBaseAdapter extends MySqlAdapter {
    listTenants(): Promise<Record<string, unknown>[]>;
    testConnection(): Promise<{
        database: string;
        serverVersion: string;
    }>;
}
export declare class GreenplumAdapter extends PostgresAdapter {
    protected get legacyCatalog(): boolean;
    listTables(schema?: string, options?: {
        limit?: number;
    }): Promise<TableInfo[]>;
    findTable(table: string, schema?: string): Promise<TableInfo | undefined>;
    private withDistribution;
    listFunctions(schema?: string): Promise<{
        schema: string;
        name: string;
        signature: string;
        returnType: string;
    }[]>;
}
//# sourceMappingURL=distributed.d.ts.map