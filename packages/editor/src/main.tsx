// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { loadLayerstack } from "@forest-rs/layerstack";
import { loadStagehand } from "@forest-rs/layerstack_stagehand";
import { App } from "./app/App.tsx";
import { EditorContext } from "./app/context.ts";
import { NoWebGPU } from "./app/NoWebGPU.tsx";
import { registerBuiltInPresentations } from "./app/presentations/builtins.ts";
import { initialSource } from "./app/scenes.ts";
import { registerMaterialXNodes } from "./model/shaderDefinitions.ts";
import { EditorStore } from "./store.ts";
import { webGpuMissing } from "./viewport/support.ts";
import "./index.css";

async function start(): Promise<void> {
  const [layerstack, stagehand] = await Promise.all([loadLayerstack(), loadStagehand()]);
  registerMaterialXNodes(layerstack.materialxAuthoringSignatures());
  const store = new EditorStore(layerstack, stagehand);
  registerBuiltInPresentations();
  // A module that traps outside an open (an edit, a frame, a draw) stops the
  // editor the same way: its instance is dead.
  window.addEventListener("error", (event) => store.lose(event.error));
  window.addEventListener("unhandledrejection", (event) => store.lose(event.reason));
  // A `?scene=` that names nothing openable is a failed open, said as one, not the sample opened unasked.
  const initial = initialSource();
  if ("fetch" in initial) void store.open(initial);
  else store.failOpen(initial.label, initial.message);

  createRoot(document.getElementById("root")!).render(
    <StrictMode>
      <EditorContext value={store}>
        <App />
      </EditorContext>
    </StrictMode>,
  );
}

// The viewport draws with WebGPU only: without it, the page says so and loads nothing more.
const missing = await webGpuMissing();
if (missing === null) await start();
else createRoot(document.getElementById("root")!).render(<NoWebGPU missing={missing} />);
