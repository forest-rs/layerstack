// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

/** An independent mesh layout. Each vertex names one representative
 * offset in the surface's triangle stream. */
export interface VertexLayout {
  readonly vertices: Uint32Array;
  readonly indices: Uint32Array;
}

/** Source domains in triangle order. Survives compact upload, release
 * and disposal of the native plan. Treat the arrays as read-only. */
export class MeshSurface {
  /** Authored face-vertex offset at each triangle corner. */
  readonly corners: Uint32Array;
  /** Source point at each triangle corner. */
  readonly points: Uint32Array;
  /** Source face of each triangle. */
  readonly faces: Uint32Array;

  /** @internal */
  constructor(corners: Uint32Array, points: Uint32Array, faces: Uint32Array) {
    this.corners = corners;
    this.points = points;
    this.faces = faces;
  }

  /** Share vertices with the same point and key. Key equality is Map
   * equality. A face-varying field can use the value at each corner as
   * its key. The positions of the triangles and the draw ranges stay fixed. */
  packBy<K>(key: (point: number, face: number, corner: number) => K): VertexLayout {
    const indices = new Uint32Array(this.corners.length);
    const vertices: number[] = [];
    // Most points need only one key. Allocate a per-point map at seams.
    const first = new Map<number, number>();
    const keys: K[] = [];
    const splits = new Map<number, Map<K, number>>();
    for (let i = 0; i < indices.length; i++) {
      const point = this.points[i]!;
      const value = key(point, this.faces[Math.floor(i / 3)]!, this.corners[i]!);
      let vertex = first.get(point);
      if (vertex === undefined) {
        vertex = vertices.length;
        first.set(point, vertex);
        vertices.push(i);
        keys.push(value);
      } else if (keys[vertex] !== value && !Object.is(keys[vertex], value)) {
        let other = splits.get(point);
        if (other === undefined) splits.set(point, other = new Map());
        vertex = other.get(value);
        if (vertex === undefined) {
          vertex = vertices.length;
          other.set(value, vertex);
          vertices.push(i);
          keys.push(value);
        }
      }
      indices[i] = vertex;
    }
    return { indices, vertices: Uint32Array.from(vertices) };
  }
}
