// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

/** Whether `path` is `root` or beneath it. */
export function under(path: string, root: string): boolean {
  return root === "/" || path === root || path.startsWith(`${root}/`);
}

export function parent(path: string): string | null {
  if (path === "/") return null;
  const at = path.lastIndexOf("/");
  return at <= 0 ? "/" : path.slice(0, at);
}

/** A property path's prim path and property name. */
export function split(property: string): [string, string] {
  const dot = property.lastIndexOf(".");
  return [property.slice(0, dot), property.slice(dot + 1)];
}

// Only retain the paths to readers, including hidden instances. Link each
// namespace edge once. Pruning uses strings even after a prim disappears.
export class Dependencies<T extends number | object = number> {
  readonly #nodes = new Map<string, Set<string | T>>();
  edges = 0;

  add(path: string, reader: T): void {
    let at: string | null = path;
    let edge: string | T = reader;
    while (at !== null) {
      const node = this.#nodes.get(at);
      if (node !== undefined) {
        if (!node.has(edge)) {
          node.add(edge);
          this.edges++;
        }
        return;
      }
      this.#nodes.set(at, new Set([edge]));
      this.edges++;
      edge = at;
      at = parent(at);
    }
  }

  remove(path: string, reader: T): void {
    let at: string | null = path;
    let edge: string | T = reader;
    while (at !== null) {
      const node = this.#nodes.get(at);
      if (!node?.delete(edge)) return;
      this.edges--;
      if (node.size !== 0) return;
      this.#nodes.delete(at);
      edge = at;
      at = parent(at);
    }
  }

  visit(root: string, read: (id: T) => void): number {
    const stack = [root];
    let visits = 0;
    while (stack.length > 0) {
      const node = this.#nodes.get(stack.pop()!);
      if (node === undefined) continue;
      visits += node.size;
      for (const edge of node) {
        if (typeof edge === "string") stack.push(edge);
        else read(edge);
      }
    }
    return visits;
  }
}
