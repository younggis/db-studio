/**
 * Runtime polyfills for the Windows Server 2012 R2 sidecar.
 *
 * That channel ships Node 18 (Node 20+ does not start on the R2 kernel), while
 * some dependencies already call ES2023/ES2024 helpers: `tedious` (SQL Server)
 * and the MongoDB driver use `Promise.withResolvers`, which arrived in Node 22.
 * Without these shims every SQL Server or MongoDB connection attempt fails
 * with "Promise.withResolvers is not a function" before a socket is opened.
 *
 * Import this module before anything that touches a driver.
 */

import { webcrypto } from "node:crypto";

function has(target: object, name: string): boolean {
  return typeof (target as unknown as Record<string, unknown>)[name] === "function";
}

function define(target: object, name: string, value: unknown): void {
  if (name in target) return;
  Object.defineProperty(target, name, { configurable: true, writable: true, value });
}

// Node 18 exposes Web Crypto through node:crypto, but a script does not
// necessarily have the global crypto object used by MongoDB authentication.
define(globalThis, "crypto", webcrypto);

if (!has(Promise, "withResolvers")) {
  define(Promise, "withResolvers", function withResolvers<T>() {
    let resolve!: (value: T | PromiseLike<T>) => void;
    let reject!: (reason?: unknown) => void;
    const promise = new Promise<T>((res, rej) => {
      resolve = res;
      reject = rej;
    });
    return { promise, resolve, reject };
  });
}

if (!has(Array.prototype, "toSorted")) {
  define(Array.prototype, "toSorted", function toSorted<T>(this: T[], compare?: (a: T, b: T) => number) {
    return [...this].sort(compare);
  });
}

if (!has(Array.prototype, "toReversed")) {
  define(Array.prototype, "toReversed", function toReversed<T>(this: T[]) {
    return [...this].reverse();
  });
}

if (!has(Array.prototype, "with")) {
  define(Array.prototype, "with", function withAt<T>(this: T[], index: number, value: T) {
    const copy = [...this];
    copy[index < 0 ? copy.length + index : index] = value;
    return copy;
  });
}

if (!has(Object, "groupBy")) {
  define(Object, "groupBy", function groupBy<T>(items: Iterable<T>, key: (item: T, index: number) => string) {
    const result: Record<string, T[]> = Object.create(null);
    let index = 0;
    for (const item of items) {
      const group = key(item, index++);
      (result[group] ??= []).push(item);
    }
    return result;
  });
}

if (!has(Map, "groupBy")) {
  define(Map, "groupBy", function groupBy<K, T>(items: Iterable<T>, key: (item: T, index: number) => K) {
    const result = new Map<K, T[]>();
    let index = 0;
    for (const item of items) {
      const group = key(item, index++);
      const bucket = result.get(group);
      if (bucket) bucket.push(item);
      else result.set(group, [item]);
    }
    return result;
  });
}

if (!has(String.prototype, "isWellFormed")) {
  define(String.prototype, "isWellFormed", function isWellFormed(this: string) {
    return !/[\uD800-\uDBFF](?![\uDC00-\uDFFF])|(^|[^\uD800-\uDBFF])[\uDC00-\uDFFF]/.test(this);
  });
}

if (!has(String.prototype, "toWellFormed")) {
  define(String.prototype, "toWellFormed", function toWellFormed(this: string) {
    return this.replace(
      /[\uD800-\uDBFF](?![\uDC00-\uDFFF])|(^|[^\uD800-\uDBFF])([\uDC00-\uDFFF])/g,
      (match, prefix: string, trailing: string) => (prefix ?? "") + "\uFFFD",
    );
  });
}

if (!has(AbortSignal, "timeout")) {
  define(AbortSignal, "timeout", function timeout(ms: number) {
    const controller = new AbortController();
    setTimeout(() => controller.abort(new Error("The operation timed out.")), ms);
    return controller.signal;
  });
}

if (!has(AbortSignal, "any")) {
  define(AbortSignal, "any", function any(signals: AbortSignal[]) {
    const controller = new AbortController();
    for (const signal of signals) {
      if (signal.aborted) {
        controller.abort(signal.reason);
        break;
      }
      signal.addEventListener("abort", () => controller.abort(signal.reason), { once: true });
    }
    return controller.signal;
  });
}

