export class PostgisPushdownError extends Error {
    code;
    constructor(message, code) {
        super(message);
        this.code = code;
        this.name = "PostgisPushdownError";
    }
}
//# sourceMappingURL=postgis-executor.js.map