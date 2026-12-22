/**
 * 5-field local-time cron scheduler utilities aligned with
 * `crates/app-native/src/automation_runtime.rs`.
 */
export declare function cronMatchesLocal(scheduleCron: string, date: Date): boolean;
export declare function describeSchedule(scheduleCron: string): string;
export declare function isCronTaskDue(scheduleCron: string, now: Date, lastRunAt?: Date | null, enabled?: boolean): boolean;
//# sourceMappingURL=cron.d.ts.map