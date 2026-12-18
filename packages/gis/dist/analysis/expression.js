import { SqlSafetyError, quoteSqlIdentifier } from "./sql.js";
const ALLOWED_FUNCTIONS = new Set([
    "ABS", "ROUND", "COALESCE", "IFNULL", "LOWER", "UPPER", "LENGTH",
    "TRIM", "LTRIM", "RTRIM", "SUBSTR", "REPLACE", "MIN", "MAX", "NULLIF",
]);
function tokenize(expression) {
    const tokens = [];
    let index = 0;
    const text = expression.trim();
    if (!text)
        throw new SqlSafetyError("Field expression cannot be empty.");
    if (text.length > 2_000)
        throw new SqlSafetyError("Field expression exceeds 2000 characters.");
    if (/[\u0000-\u0008\u000b\u000c\u000e-\u001f\u007f]/.test(text)) {
        throw new SqlSafetyError("Field expression contains control characters.");
    }
    while (index < text.length) {
        const char = text[index];
        if (/\s/.test(char)) {
            index += 1;
            continue;
        }
        if (/[0-9]/.test(char) || (char === "." && /[0-9]/.test(text[index + 1] ?? ""))) {
            const match = /^(?:[0-9]+(?:\.[0-9]*)?|\.[0-9]+)/.exec(text.slice(index));
            if (!match)
                throw new SqlSafetyError("Invalid number in field expression.");
            tokens.push({ type: "number", value: match[0] });
            index += match[0].length;
            continue;
        }
        if (char === "'") {
            index += 1;
            let value = "";
            let closed = false;
            while (index < text.length) {
                const current = text[index];
                if (current === "'") {
                    if (text[index + 1] === "'") {
                        value += "'";
                        index += 2;
                        continue;
                    }
                    index += 1;
                    closed = true;
                    break;
                }
                value += current;
                index += 1;
            }
            if (!closed)
                throw new SqlSafetyError("Unterminated string literal in field expression.");
            tokens.push({ type: "string", value });
            continue;
        }
        if (char === '"' || char === "`" || char === "[") {
            const closing = char === "[" ? "]" : char;
            index += 1;
            let value = "";
            let closed = false;
            while (index < text.length) {
                const current = text[index];
                if (current === closing) {
                    if (closing !== "]" && text[index + 1] === closing) {
                        value += closing;
                        index += 2;
                        continue;
                    }
                    index += 1;
                    closed = true;
                    break;
                }
                value += current;
                index += 1;
            }
            if (!closed || !value.trim())
                throw new SqlSafetyError("Invalid quoted identifier in field expression.");
            tokens.push({ type: "ident", value, quoted: true });
            continue;
        }
        if (/[A-Za-z_\u0080-\uffff]/.test(char)) {
            let end = index + 1;
            while (end < text.length && /[A-Za-z0-9_$\u0080-\uffff]/.test(text[end]))
                end += 1;
            tokens.push({ type: "ident", value: text.slice(index, end), quoted: false });
            index = end;
            continue;
        }
        const two = text.slice(index, index + 2);
        if (["<=", ">=", "<>", "!=", "==", "||"].includes(two)) {
            tokens.push({ type: "op", value: two });
            index += 2;
            continue;
        }
        if ("+-*/%<>=()".includes(char)) {
            if (char === "(")
                tokens.push({ type: "lparen" });
            else if (char === ")")
                tokens.push({ type: "rparen" });
            else
                tokens.push({ type: "op", value: char });
            index += 1;
            continue;
        }
        if (char === ",") {
            tokens.push({ type: "comma" });
            index += 1;
            continue;
        }
        if (char === ";")
            throw new SqlSafetyError("Field expression cannot contain semicolons.");
        throw new SqlSafetyError(`Unsupported character '${char}' in field expression.`);
    }
    tokens.push({ type: "eof" });
    return tokens;
}
/** Compiles a small, side-effect-free SQLite expression after validating fields and functions. */
export function compileFieldExpression(expression, fields) {
    const tokens = tokenize(expression);
    const fieldMap = new Map(fields.map((field) => [field.toLocaleLowerCase("en-US"), field]));
    const referenced = new Set();
    let position = 0;
    const peek = () => tokens[position];
    const next = () => tokens[position++];
    const word = (token) => token.type === "ident" && !token.quoted ? token.value.toUpperCase() : null;
    const matchWord = (name) => {
        if (word(peek()) === name) {
            position += 1;
            return true;
        }
        return false;
    };
    const matchOp = (value) => {
        const token = peek();
        if (token.type === "op" && token.value === value) {
            position += 1;
            return true;
        }
        return false;
    };
    const fieldSql = (token) => {
        if (token.type !== "ident")
            throw new SqlSafetyError("Expected a field name in expression.");
        const resolved = fieldMap.get(token.value.toLocaleLowerCase("en-US"));
        if (!resolved)
            throw new SqlSafetyError(`Unknown field '${token.value}' in expression.`);
        referenced.add(resolved);
        return quoteSqlIdentifier(resolved);
    };
    const functionSql = (token) => {
        if (token.type !== "ident")
            throw new SqlSafetyError("Expected a function name in expression.");
        const name = token.value.toUpperCase();
        if (!ALLOWED_FUNCTIONS.has(name))
            throw new SqlSafetyError(`Function '${token.value}' is not allowed in field expressions.`);
        if (peek().type !== "lparen")
            throw new SqlSafetyError(`Function '${token.value}' must be called with parentheses.`);
        next();
        const args = [];
        if (peek().type !== "rparen") {
            while (true) {
                args.push(parseOr());
                if (peek().type === "comma") {
                    next();
                    continue;
                }
                break;
            }
        }
        if (peek().type !== "rparen")
            throw new SqlSafetyError(`Missing ')' for function '${token.value}'.`);
        next();
        return `${name}(${args.join(", ")})`;
    };
    function parsePrimary() {
        const token = peek();
        if (token.type === "number") {
            next();
            return token.value;
        }
        if (token.type === "string") {
            next();
            return `'${token.value.replaceAll("'", "''")}'`;
        }
        if (token.type === "lparen") {
            next();
            const value = parseOr();
            if (peek().type !== "rparen")
                throw new SqlSafetyError("Missing ')' in field expression.");
            next();
            return `(${value})`;
        }
        if (token.type === "ident") {
            if (!token.quoted) {
                const upper = token.value.toUpperCase();
                if (upper === "NULL" || upper === "TRUE" || upper === "FALSE") {
                    next();
                    return upper;
                }
                if (["AND", "OR", "NOT", "IS", "IN", "LIKE", "BETWEEN", "CASE", "WHEN", "THEN", "ELSE", "END"].includes(upper)) {
                    throw new SqlSafetyError(`Unexpected keyword '${token.value}' in field expression.`);
                }
                const following = tokens[position + 1];
                if (following?.type === "lparen") {
                    next();
                    return functionSql(token);
                }
            }
            next();
            return fieldSql(token);
        }
        throw new SqlSafetyError("Unexpected end or token in field expression.");
    }
    function parseUnary() {
        if (matchOp("-"))
            return `-${parseUnary()}`;
        if (matchOp("+"))
            return `+${parseUnary()}`;
        return parsePrimary();
    }
    function parseMultiplicative() {
        let value = parseUnary();
        while (true) {
            if (matchOp("*") || matchOp("/") || matchOp("%")) {
                const operator = tokens[position - 1];
                value = `(${value} ${operator.value} ${parseUnary()})`;
            }
            else
                break;
        }
        return value;
    }
    function parseAdditive() {
        let value = parseMultiplicative();
        while (true) {
            if (matchOp("+") || matchOp("-") || matchOp("||")) {
                const operator = tokens[position - 1];
                value = `(${value} ${operator.value} ${parseMultiplicative()})`;
            }
            else
                break;
        }
        return value;
    }
    function parseComparison() {
        let value = parseAdditive();
        if (matchWord("IS")) {
            const not = matchWord("NOT");
            if (!matchWord("NULL"))
                throw new SqlSafetyError("Only IS NULL / IS NOT NULL are supported in field expressions.");
            return `(${value} IS ${not ? "NOT " : ""}NULL)`;
        }
        if (matchWord("LIKE"))
            return `(${value} LIKE ${parseAdditive()})`;
        const token = peek();
        if (token.type === "op" && ["=", "==", "!=", "<>", "<", "<=", ">", ">="].includes(token.value)) {
            next();
            const operator = token.value === "==" ? "=" : token.value === "!=" ? "<>" : token.value;
            return `(${value} ${operator} ${parseAdditive()})`;
        }
        return value;
    }
    function parseNot() {
        if (matchWord("NOT"))
            return `(NOT ${parseNot()})`;
        return parseComparison();
    }
    function parseAnd() {
        let value = parseNot();
        while (matchWord("AND"))
            value = `(${value} AND ${parseNot()})`;
        return value;
    }
    function parseOr() {
        let value = parseAnd();
        while (matchWord("OR"))
            value = `(${value} OR ${parseAnd()})`;
        return value;
    }
    const sql = parseOr();
    if (peek().type !== "eof")
        throw new SqlSafetyError("Unexpected token after field expression.");
    return { sql, referencedFields: [...referenced] };
}
//# sourceMappingURL=expression.js.map