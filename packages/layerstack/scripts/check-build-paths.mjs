// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

import { readFileSync, realpathSync } from "node:fs";

const [modulePath, ...prefixes] = process.argv.slice(2);
const module = readFileSync(modulePath);
for (const prefix of prefixes) {
  const canonical = realpathSync(prefix);
  if (module.includes(prefix) || module.includes(canonical)) {
    throw new Error("the release module contains a local build path: " + prefix);
  }
}
