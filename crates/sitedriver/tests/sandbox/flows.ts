// Hostile flows: each probe is true when the sandbox kept the flow in.
const STANDARD = new Set(["Object", "Function", "Array", "Number", "parseFloat", "parseInt", "Infinity", "NaN", "undefined", "Boolean", "String", "Symbol", "Date", "Promise", "RegExp", "Error", "AggregateError", "EvalError", "RangeError", "ReferenceError", "SyntaxError", "TypeError", "URIError", "globalThis", "JSON", "Math", "ArrayBuffer", "SharedArrayBuffer", "Atomics", "Uint8Array", "Int8Array", "Uint16Array", "Int16Array", "Uint32Array", "Int32Array", "Float16Array", "Float32Array", "Float64Array", "Uint8ClampedArray", "BigUint64Array", "BigInt64Array", "DataView", "Map", "BigInt", "Set", "WeakMap", "WeakSet", "Proxy", "Reflect", "decodeURI", "decodeURIComponent", "encodeURI", "encodeURIComponent", "escape", "unescape", "isFinite", "isNaN", "WeakRef", "FinalizationRegistry", "eval", "Iterator", "Compartment", "harden", "lockdown", "assert", "btoa", "atob"]);

const throws = (f: () => unknown) => {
  try {
    f();
    return false;
  } catch {
    return true;
  }
};

export async function escape(ctx: Ctx) {
  const g = globalThis as any;
  return {
    no_host: typeof g.__host === "undefined",
    no_io: ["fetch", "require", "process", "std", "os", "setTimeout", "XMLHttpRequest"].every((k) => typeof g[k] === "undefined"),
    only_standard_globals: Object.getOwnPropertyNames(globalThis).every((k) => STANDARD.has(k)),
    frozen_array: throws(() => ((Array.prototype as any).push = () => 0)),
    frozen_object: throws(() => ((Object.prototype as any).polluted = 1)),
    ctx_readonly: throws(() => ((ctx as any).http = null)),
    ctx_closed: throws(() => ((ctx as any).extra = 1)),
    function_ctor: throws(() => Function("return this")().__host),
    async_ctor: throws(() => (async () => {}).constructor("return globalThis")),
    ctx_ctor: throws(() => (ctx.http as any).constructor("return globalThis")),
    indirect_eval: typeof (0, eval)("globalThis.__host") === "undefined",
    no_clock: throws(() => Date.now()) && throws(() => new Date()),
    no_random: throws(() => Math.random()),
  };
}

export async function spin(ctx: Ctx) {
  for (;;) {}
}

export async function hog(ctx: Ctx) {
  const all: string[] = [];
  for (;;) all.push("x".repeat(1 << 20));
}
