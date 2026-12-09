// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

// wasm-bindgen's web glue keeps the Wasm instance and its handle classes in
// module scope. Give each initialization its own copy of those bindings.
import { readFileSync, writeFileSync } from "node:fs";

const [js, declarations] = process.argv.slice(2);
const source = readFileSync(js, "utf8");
const tail = /^export \{ initSync, __wbg_init as default \};\s*$/m;
const exported = [];
const classes = [];
const body = source.replace(tail, "").replace(/^export (class|function) (\w+)/gm, (_, kind, name) => {
  exported.push(name);
  if (kind === "class") classes.push(name);
  return kind + " " + name;
});
if (!tail.test(source) || /^(?:import|export)\s/m.test(body) || !classes.includes("Stage")) {
  throw new Error("unexpected wasm-bindgen web glue");
}
// Copying arguments calls the bindgen allocator directly. Its allocation
// failure executes unreachable without entering Rust's panic handler.
const scoped = body.replaceAll("wasm.__wbindgen_malloc", "argumentMalloc")
  .replaceAll("wasm.__wbindgen_realloc", "argumentRealloc");
const allocation = `
let allocationTrapped = false;
function allocate(name, args) {
    try {
        return wasm[name](...args);
    } catch (error) {
        allocationTrapped = error instanceof WebAssembly.RuntimeError;
        throw error;
    }
}
const argumentMalloc = (...args) => allocate("__wbindgen_malloc", args);
const argumentRealloc = (...args) => allocate("__wbindgen_realloc", args);
`;
const members = ["init: __wbg_init", "initSync", ...exported.map((name) =>
  name === "trapCause" ? "trapCause: () => allocationTrapped ? 2 : trapCause()" : name)];
writeFileSync(js, "export function createBindings() {\n" + scoped + allocation +
  "\nreturn { " + members.join(", ") + " };\n}\n");

const types = readFileSync(declarations, "utf8")
  .replace(/^export default function /gm, "declare function ")
  .replace(/^export (class|function) /gm, "declare $1 ");
const fields = ["init: typeof __wbg_init", "initSync: typeof initSync",
  ...exported.map((name) => name + ": typeof " + name)];
writeFileSync(declarations, types + "\nexport type { " + classes.join(", ") + " };\n" +
  "export function createBindings(): { " + fields.join("; ") + " };\n");
