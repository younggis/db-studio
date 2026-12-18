export interface CompiledFieldExpression {
    sql: string;
    referencedFields: string[];
}
/** Compiles a small, side-effect-free SQLite expression after validating fields and functions. */
export declare function compileFieldExpression(expression: string, fields: string[]): CompiledFieldExpression;
//# sourceMappingURL=expression.d.ts.map