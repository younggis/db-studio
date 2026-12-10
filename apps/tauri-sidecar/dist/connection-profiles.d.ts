import { connectionProfileSchema } from "@db-studio/shared/ipc-contracts";
export type ConnectionProfile = ReturnType<typeof connectionProfileSchema.parse> & {
    id: string;
};
export declare class ConnectionProfiles {
    private readonly directory?;
    private readonly legacyFile?;
    private pending;
    constructor(directory?: string | undefined, legacyFile?: string | undefined);
    list(): Promise<ConnectionProfile[]>;
    change<T>(update: (profiles: ConnectionProfile[]) => T): Promise<T>;
}
export declare function publicProfile(profile: ConnectionProfile): {
    id: string;
    name: string;
    engine: "mariadb" | "mongodb" | "mysql" | "oracle" | "postgres" | "sqlite" | "sqlserver";
    host?: string | undefined;
    port?: number | undefined;
    user?: string | undefined;
    path?: string | undefined;
    ssl?: boolean | undefined;
    tlsMode?: "disable" | "require" | "verify-ca" | "verify-full" | undefined;
    tlsCaCertificates?: {
        pem: string;
        label?: string | undefined;
    }[] | undefined;
    encrypt?: boolean | undefined;
    trustServerCertificate?: boolean | undefined;
    database: string | undefined;
    endpoint: string | undefined;
    ssh: {
        host?: string | undefined;
        port?: number | undefined;
        username?: string | undefined;
        authentication?: "password" | "privateKey" | undefined;
        hostFingerprint?: string | undefined;
        hasCredentials: boolean;
        hasPassphrase: boolean;
    } | undefined;
    hasPassword: boolean;
    hasUri: boolean;
};
//# sourceMappingURL=connection-profiles.d.ts.map