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
const members = ["init: __wbg_init", "initSync", ...exported];
writeFileSync(js, "export function createBindings() {\n" + body + "\nreturn { " + members.join(", ") + " };\n}\n");

const types = readFileSync(declarations, "utf8")
  .replace(/^export default function /gm, "declare function ")
  .replace(/^export (class|function) /gm, "declare $1 ");
const fields = ["init: typeof __wbg_init", "initSync: typeof initSync",
  ...exported.map((name) => name + ": typeof " + name)];
writeFileSync(declarations, types + "\nexport type { " + classes.join(", ") + " };\n" +
  "export function createBindings(): { " + fields.join("; ") + " };\n");
