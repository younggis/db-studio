import type { GuardrailEvaluation } from "./guardrails.js";
import type { EditableFieldSpec, SessionScope } from "./types.js";
export declare function editableSchemaForTool(descriptor: {
    editableFields?: (args: Record<string, unknown>, scope: SessionScope) => EditableFieldSpec[];
}, args: Record<string, unknown>, scope: SessionScope, evaluation: GuardrailEvaluation): EditableFieldSpec[];
export declare function mergeModifiedToolArgs(original: Record<string, unknown>, modified: Record<string, unknown>, schema: EditableFieldSpec[]): Record<string, unknown>;
//# sourceMappingURL=args.d.ts.map