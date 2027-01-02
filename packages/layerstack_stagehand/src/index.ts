// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

/**
 * Render-ready mesh buffers from a Layerstack stage, over
 * `layerstack_stagehand` compiled to WebAssembly.
 *
 * This package's module is its own: it does not link Layerstack, and a
 * WebAssembly module cannot share Rust objects with another. Data crosses
 * as typed arrays: {@link readMesh} reads a mesh's topology, points,
 * primvars and face subsets through `@forest-rs/layerstack` (a peer
 * dependency) into a plain {@link MeshInput}, and
 * {@link Stagehand.buildMesh} copies it into this module, plans the mesh
 * and copies the buffers out.
 *
 * ```ts
 * const stagehand = await loadStagehand();
 * const input = readMesh(stage, "/World/Rock", { time });
 * const mesh = stagehand.buildMesh(input!);
 * try {
 *   geometry.setIndex(new BufferAttribute(mesh.indices, 1));
 *   const position = new BufferAttribute(mesh.positions.slice(), 3);
 *   geometry.setAttribute("position", position);
 *   mesh.report; // { triangles, vertices, concaveFaces, faceNotes, ... }
 *   mesh.refill(readPoints(stage, "/World/Rock", { time: next })!);
 *   // Refill replaces the arrays. Update any normal attribute the same way.
 *   position.array.set(mesh.positions);
 *   position.needsUpdate = true;
 *   geometry.computeBoundingBox();
 *   geometry.computeBoundingSphere();
 * } finally {
 *   mesh.dispose(); // or `using mesh = ...` where the runtime supports it
 * }
 * ```
 *
 * A {@link DrawList} ({@link Stagehand.drawList}) keeps a whole stage's
 * instanced draws and buffers, cameras, lights and materials, and applies
 * the stage's change records as diffs.
 *
 * @module
 */
import type { MeshBuilder, StagehandMesh as NativeMesh } from "../wasm/layerstack_stagehand.js";
import type { Stage } from "@forest-rs/layerstack";
import { StagehandCurves, gatherCurves } from "./curves.js";
import { MeshSurface } from "./surface.js";
import { DrawList } from "./draw.js";
import { Runtime, StagehandError } from "./native.js";
import { decodeStandin } from "./standin.js";
import type { Standin, StandinInput } from "./standin.js";
import type { DrawOptions } from "./draw.js";
import type { CurveOptions, CurvesInput, DrawRange, MeshInput, MeshOptions, MeshReport, PrimvarInput, Shape, Tessellation } from "./types.js";

export type * from "./types.js";
export { DrawList, isMirrored } from "./draw.js";
export { StagehandError } from "./native.js";
export type { DrawBuffers, DrawDiff, DrawItem, DrawOptions, DrawScope, DrawWork, ItemInstance, ItemSource, PointStyle, Purpose } from "./draw.js";
export type { BudgetChange, BudgetCost, BudgetGrant, BudgetLimit, BudgetReport, DrawBudget, Rung } from "./budget.js";
export { INSTANCE_GPU_BYTES, bufferCost } from "./cost.js";
export type { BufferCost, CostTotals, DrawCost, ItemCost } from "./cost.js";
export { HALF_ST_LIMIT, attributeValues, componentBytes, encodeVertices, fromHalf, quantizeNormals, quantizePositions, toHalf, vertexPositions, verticesGpuBytes } from "./vertices.js";
export type { ComponentType, MeshVertices, PositionDecode, VertexAttribute, VertexFormat, VertexSource, VertexUvSet } from "./vertices.js";
export type { LinkChange, LinkKind, LinkSet, LinkTarget } from "./links.js";
export { SHAPE_SCHEMAS, readMesh, readPoints, readShape, shapeSchema } from "./read.js";
export { gatherInfluences } from "./skin.js";
export { CARD_FACES } from "./standin.js";
export type { Card, CardFace, CardGeometry, DrawMode, Standin, StandinBuffers, StandinInput } from "./standin.js";
export type { VertexInfluences } from "./skin.js";
export {
  CURVE_SCHEMAS,
  StagehandCurves,
  basisDataSizes,
  basisSegmentCounts,
  curvesExtent,
  fillPoints,
  interpolationForSize,
  pointsExtent,
  readCurves,
  readPointSet,
} from "./curves.js";
export { LIGHT_SCHEMAS, lightKey, lightKind, lightSizeFactor, readLight } from "./light.js";
export { conformCamera } from "./camera.js";
export { anchorAssetPath, isUdim, readMaterial, textureChannel, udimTiles } from "./material.js";
export type {
  AlphaMode,
  MaterialItem,
  MaterialNote,
  MaterialNoteKind,
  MaterialReading,
  MaterialTexture,
  MaterialValue,
  TextureChannel,
  TextureColorSpace,
  TextureCoordinates,
  TextureFile,
  TextureTransform,
  TextureWrap,
  UdimTileFile,
} from "./material.js";
export type {
  CameraItem,
  LightEmission,
  LightGeometry,
  LightInstance,
  LightItem,
  LightKind,
  LightLink,
  LightShadow,
  LightShaping,
} from "./light.js";

export { PrimvarIndex } from "./primvars.js";
export type { PrimvarUpdate } from "./primvars.js";
export { MeshSurface };
export type { VertexLayout } from "./surface.js";

/** The exports' version this wrapper speaks (`layerstack_stagehand_wasm::ABI`). */
const ABI = 8;

// wasm-bindgen coerces numbers to u32. Reject invalid counts before a
// negative or fractional value can become a completely different request.
function count(operation: string, name: string, value: number): number {
  if (!Number.isInteger(value) || value < 0 || value > 0xffff_ffff) {
    throw new StagehandError("argument.invalid", operation, `${name} must be an unsigned 32-bit integer`);
  }
  return value;
}

function resolution(operation: string, options: Tessellation): [number, number] {
  const segments = count(operation, "segments", options.segments ?? 32);
  const rings = count(operation, "rings", options.rings ?? 16);
  // Even one float3 ring must fit in a Wasm32 Rust allocation.
  if (Math.max(segments, rings) > 0x7fff_ffff / 12) {
    throw new StagehandError("argument.invalid", operation, "tessellation exceeds Wasm buffer capacity");
  }
  return [segments, rings];
}

/** Copies `input` into a new {@link MeshBuilder} of the module, for `operation`. */
function gather(runtime: Runtime, operation: string, input: MeshInput): MeshBuilder {
  const builder = runtime.call(
    "argument.invalid",
    operation,
    () =>
      new runtime.bindings.MeshBuilder(
        input.faceVertexCounts,
        input.faceVertexIndices,
        input.holeIndices ?? new Int32Array(),
        input.orientation ?? "rightHanded",
        input.subdivisionScheme ?? "catmullClark",
        input.points,
      ),
  );
  try {
    const primvar = (set: (p: PrimvarInput) => void, primvar: PrimvarInput | null | undefined) => {
      if (primvar != null) runtime.call("argument.invalid", operation, () => set(primvar));
    };
    primvar(
      (p) => builder.normals(p.values, p.indices ?? undefined, p.interpolation, p.elementSize ?? 1),
      input.normals,
    );
    primvar((p) => builder.st(p.values, p.indices ?? undefined, p.interpolation, p.elementSize ?? 1), input.st);
    primvar(
      (p) => builder.displayColor(p.values, p.indices ?? undefined, p.interpolation, p.elementSize ?? 1),
      input.displayColor,
    );
    for (const set of input.uvSets ?? []) {
      const p = set.primvar;
      runtime.call("argument.invalid", operation, () =>
        builder.uvSet(set.name, p.values, p.indices ?? undefined, p.interpolation, p.elementSize ?? 1),
      );
    }
    const subsets = input.subsets ?? [];
    if (subsets.length > 0) {
      const ends = new Uint32Array(subsets.length);
      let total = 0;
      subsets.forEach((subset, i) => {
        total += subset.faces.length;
        ends[i] = total;
      });
      const faces = new Int32Array(total);
      let at = 0;
      for (const subset of subsets) {
        faces.set(subset.faces, at);
        at += subset.faces.length;
      }
      runtime.call("argument.invalid", operation, () => builder.subsets(faces, ends));
    }
  } catch (error) {
    runtime.free(builder);
    throw error;
  }
  return builder;
}

/**
 * A mesh's (or shape's) buffers, copied out of the module, and, for a
 * mesh, the plan kept in the module for {@link StagehandMesh.refill}.
 * Dispose it ({@link StagehandMesh.dispose} in a `finally`, or `using`
 * where the runtime supports it) to free the plan.
 */
export class StagehandMesh implements Disposable {
  /** Positions, three per vertex. */
  positions: Float32Array;
  /** Unit normals, three per vertex. */
  normals: Float32Array;
  /** Texture coordinates, two per vertex; `null` when `st` is not drawn. */
  st: Float32Array | null;
  /** Linear RGB colors, three per vertex; `null` when `displayColor` is not drawn. */
  colors: Float32Array | null;
  /** The texture coordinate sets drawn besides `st` ({@link MeshInput.uvSets}), two numbers per vertex each, in order. */
  uvSets: readonly { readonly name: string; readonly values: Float32Array }[];
  /** Three vertex indices per triangle, counter-clockwise seen from the front. */
  indices: Uint32Array;
  /** The authored face of each triangle. */
  triangleFaces: Uint32Array;
  /**
   * Each vertex's source point, the index into the input's points of the
   * point its corners name; `null` for a shape. A vertex split for a
   * face-varying normal, `st` or color still names one point, so per-point
   * data the buffers do not carry (joint influences, a `vertex` primvar)
   * is gathered into vertex order through it ({@link gatherInfluences}).
   * Fixed by the plan: a refill keeps it.
   */
  readonly vertexPoints: Uint32Array | null;
  /** Source corners for independent consumers when requested with
   * `retainSurface`. Remains usable after release and disposal. */
  readonly surface: MeshSurface | null;
  /** One range per subset, then the faces in no subset. */
  readonly ranges: readonly DrawRange[];
  /** What the plan made of the mesh; `null` for a shape. */
  readonly report: MeshReport | null;
  readonly #runtime: Runtime;
  #native: NativeMesh | null;
  #released = false;

  /** @internal */
  constructor(runtime: Runtime, native: NativeMesh) {
    this.#runtime = runtime;
    this.#native = native;
    this.positions = native.positions();
    this.normals = native.normals();
    this.st = native.st() ?? null;
    this.colors = native.colors() ?? null;
    this.uvSets = uvSetsOf(native);
    this.indices = native.indices();
    this.triangleFaces = native.triangleFaces();
    this.vertexPoints = native.vertexPoints() ?? null;
    const corners = native.triangleCorners();
    this.surface = corners === undefined ? null : new MeshSurface(
      corners, this.indices.map((index) => this.vertexPoints![index]!), this.triangleFaces,
    );
    const ranges: DrawRange[] = [];
    const flat = native.ranges();
    for (let i = 0; i < flat.length; i += 3) {
      ranges.push({ subset: flat[i]! < 0 ? null : flat[i]!, first: flat[i + 1]!, count: flat[i + 2]! });
    }
    this.ranges = ranges;
    const report = native.report();
    this.report = report === undefined ? null : (JSON.parse(report) as MeshReport);
  }

  /**
   * Replaces {@link positions} and {@link normals} for new `points` (as
   * many as the plan's), and new authored `normals` of the same layout
   * when the plan draws authored normals (computed ones are computed
   * again), without triangulating again: for animated points. A topology
   * change needs a new {@link Stagehand.buildMesh}.
   *
   * Throws `plan.mismatch` when the points or normals are not shaped as
   * the plan's, `argument.invalid` for a shape, `mesh.disposed` after
   * {@link dispose}.
   */
  refill(points: Float32Array, normals: PrimvarInput | null = null): void {
    if (this.report === null) throw new StagehandError("argument.invalid", "refill", "a shape has no plan");
    const native = this.#live("refill");
    this.#runtime.call("plan.mismatch", "refill", () => {
      native.refill(points, normals?.values, normals?.indices ?? undefined, normals?.interpolation);
      this.#refilled(native);
      this.positions = native.positions();
      this.normals = native.normals();
    });
  }

  /**
   * Replaces every buffer ({@link positions}, {@link normals}, {@link st},
   * {@link colors}) from a whole `input` of the plan's topology, subsets
   * and primvar layouts, without triangulating again: for new points and
   * primvar values at once.
   *
   * Throws `plan.mismatch` when the topology or layouts differ,
   * `argument.invalid` for a shape or malformed values, `mesh.disposed`
   * after {@link dispose}.
   */
  refillFrom(input: MeshInput): void {
    if (this.report === null) throw new StagehandError("argument.invalid", "refillFrom", "a shape has no plan");
    const native = this.#live("refillFrom");
    const builder = gather(this.#runtime, "refillFrom", input);
    this.#runtime.call("plan.mismatch", "refillFrom", () => {
      native.refillFrom(builder);
      this.#refilled(native);
      this.positions = native.positions();
      this.normals = native.normals();
      this.st = native.st() ?? null;
      this.colors = native.colors() ?? null;
      this.uvSets = uvSetsOf(native);
    });
  }

  /**
   * Whether {@link release} dropped the buffers' JavaScript copies; a
   * refill fills them again.
   */
  get released(): boolean {
    return this.#released;
  }

  /**
   * Drops the JavaScript copies of the vertex and index buffers:
   * {@link positions}, {@link normals}, {@link st} and {@link colors}
   * (when drawn), each {@link uvSets} entry's values (its name kept),
   * {@link indices} and {@link triangleFaces} become empty arrays.
   * {@link ranges}, {@link report} and {@link vertexPoints} stay, and so
   * does the plan: {@link refill} and {@link refillFrom} fill the buffers
   * again. A {@link DrawList} in the `compact` vertex format releases each
   * mesh once it has encoded its vertices ({@link DrawBuffers.vertices}).
   */
  release(): void {
    this.positions = new Float32Array();
    this.normals = new Float32Array();
    if (this.st !== null) this.st = new Float32Array();
    if (this.colors !== null) this.colors = new Float32Array();
    this.uvSets = this.uvSets.map((set) => Object.freeze({ name: set.name, values: new Float32Array() }));
    this.indices = new Uint32Array();
    this.triangleFaces = new Uint32Array();
    this.#released = true;
  }

  /** Frees the plan in the module. Idempotent; the buffers stay. */
  dispose(): void {
    const native = this.#native;
    this.#native = null;
    this.#runtime.free(native);
  }

  /** Frees the plan, for `using`. */
  [Symbol.dispose](): void {
    this.dispose();
  }

  /** After a refill of a released mesh: every buffer copied out again, the new positions and normals by the caller. */
  #refilled(native: NativeMesh): void {
    if (!this.#released) return;
    this.#released = false;
    this.st = native.st() ?? null;
    this.colors = native.colors() ?? null;
    this.uvSets = uvSetsOf(native);
    this.indices = native.indices();
    this.triangleFaces = this.surface?.faces ?? native.triangleFaces();
  }

  #live(operation: string): NativeMesh {
    if (this.#native === null) throw new StagehandError("mesh.disposed", operation, "the mesh was disposed");
    return this.#native;
  }
}

/** The texture coordinate sets a native mesh draws besides `st`. */
function uvSetsOf(native: NativeMesh): { readonly name: string; readonly values: Float32Array }[] {
  return native.uvSetNames().map((name, index) => Object.freeze({ name, values: native.uvSetValues(index) }));
}

/** The loaded module: builds mesh buffers and tessellates implicit shapes. */
export class Stagehand {
  /** @internal */
  readonly runtime = current ??= new Runtime();

  /** Whether this instance trapped. Call {@link loadStagehand} to start a fresh one. */
  trapped(): boolean {
    return this.runtime.trapped();
  }

  /**
   * Why the module trapped, read after a `module.trapped` or
   * `module.out_of_memory` error. Returns `"unknown"` before a trap or when
   * the module has no evidence of its cause.
   */
  trapCause(): "outOfMemory" | "panic" | "unknown" {
    return this.runtime.trapCause();
  }

  /**
   * Plans `input` and fills its buffers: Hydra's fan for convex faces,
   * ear clipping for concave ones (or the fan for all, with
   * `triangulation: "hydraFan"`), vertices split where normals, `st` or
   * colors differ, authored or smooth normals (Hydra's, or with
   * `normals: "faceOriented"` turned to the face at reflex corners), one
   * range per subset. An invalid topology draws nothing;
   * {@link MeshReport.topologyProblem} says why.
   *
   * Throws `argument.invalid` for points or primvar values that are not
   * whole elements, or an unknown interpolation.
   */
  buildMesh(input: MeshInput, options: MeshOptions = {}): StagehandMesh {
    const builder = gather(this.runtime, "buildMesh", input);
    return this.runtime.call("argument.invalid", "buildMesh", () =>
      new StagehandMesh(this.runtime, builder.build(options.triangulation === "hydraFan", options.normals === "faceOriented", options.retainSurface ?? false)),
    );
  }

  /**
   * Lays `input`'s curves out by OpenUSD's segment rules and fills their
   * buffers, as `layerstack_stagehand::CurvesPlan` does: samples at
   * `options.samples` per segment drawn as line segments, and with
   * `style: "swept"` tubes of `options.sides` sides (ribbons where normals
   * are authored) as {@link StagehandCurves.swept}. Dispose it to free its
   * plan.
   *
   * Throws `argument.invalid` for values that are not whole elements or an
   * unknown interpolation.
   */
  buildCurves(input: CurvesInput, options: CurveOptions = {}): StagehandCurves {
    const samples = count("buildCurves", "samples", options.samples ?? 8);
    const sides = count("buildCurves", "sides", options.sides ?? 8);
    const builder = gatherCurves(this.runtime, "buildCurves", input);
    return this.runtime.call("argument.invalid", "buildCurves", () => {
      const native = builder.build(options.style === "swept", samples, sides);
      return new StagehandCurves(this.runtime, native, (curves) => {
        const mesh = new StagehandMesh(this.runtime, curves.swept());
        mesh.dispose();
        return mesh;
      });
    });
  }

  /**
   * Fills `curves`' buffers again from `input` by its kept plan: new
   * points, widths, normals or colors, no layout. Returns `false`, filling
   * nothing, when `input` is not of the plan's topology (a new
   * `curveVertexCounts`, `type`, `basis`, `wrap`, or NURBS `order`, `knots`
   * or `ranges`): then {@link buildCurves} lays them out again.
   */
  refillCurves(curves: StagehandCurves, input: CurvesInput): boolean {
    if (curves.runtime !== this.runtime) throw new StagehandError("argument.invalid", "refillCurves", "curves belong to another instance");
    const builder = gatherCurves(this.runtime, "refillCurves", input);
    try {
      return this.runtime.call("plan.mismatch", "refillCurves", () => {
        if (!curves.sameTopology(builder)) return false;
        curves.refillWith(builder);
        return true;
      });
    } finally {
      this.runtime.free(builder);
    }
  }

  /**
   * The unit shape a point is instanced as, of diameter 1 at the origin:
   * a sphere (at `tessellation`), or a disc facing +Z of
   * `tessellation.segments` segments, as `layerstack_stagehand::point_shape`;
   * an empty mesh for `sprites`.
   */
  pointShape(shape: "spheres" | "discs" | "sprites", tessellation: Tessellation = {}): StagehandMesh {
    return this.runtime.call("argument.invalid", "pointShape", () => {
      const mesh = new StagehandMesh(this.runtime, this.runtime.bindings.pointShape(shape, ...resolution("pointShape", tessellation)));
      mesh.dispose();
      return mesh;
    });
  }

  /**
   * The stand-in Hydra draws for a model in its draw mode, as
   * `layerstack_stagehand::draw_mode_standin` builds it (OpenUSD 26.11's
   * `UsdImaging_DrawModeStandin`): the unit axes of `origin`, the box edges
   * of `bounds`, or the cards of `cards`, on the box (`box`) or through its
   * center (`cross`), a face drawn when it or the opposite face has a
   * texture, all six when none has one, and the up-axis pair hidden by
   * {@link StandinInput.hiddenAxis}. `fromTexture` draws no card: its
   * placement is in image metadata this package does not read.
   */
  drawModeStandin(input: StandinInput): Standin {
    const mask = input.textures.reduce((bits, textured, i) => (textured ? bits | (1 << i) : bits), 0);
    const flat = this.runtime.call("argument.invalid", "drawModeStandin", () =>
      this.runtime.bindings.drawModeStandin(input.mode, input.extent ?? undefined, input.cardGeometry, mask, input.hiddenAxis ?? ""),
    );
    return decodeStandin(input.mode, flat);
  }

  /**
   * A {@link DrawList} of `stage`, empty until its first
   * {@link DrawList.refresh}: the instanced draws a renderer makes of the
   * stage, kept up to date from its change records with diffs that say
   * what changed and count the work done. Dispose it to free its buffers.
   */
  drawList(stage: Stage, options: DrawOptions = {}): DrawList {
    return new DrawList(this, stage, options);
  }

  /**
   * The triangles of an implicit shape, centered on the origin as its
   * schema says, at `tessellation` (32 segments around, 16 rings from pole
   * to pole by default). The mesh has one range and no report.
   */
  tessellate(shape: Shape, tessellation: Tessellation = {}): StagehandMesh {
    const [a, b, c, axis] =
      shape.kind === "Cube"
        ? [shape.size, 0, 0, "Z"]
        : shape.kind === "Sphere"
          ? [shape.radius, 0, 0, "Z"]
          : shape.kind === "Plane"
            ? [shape.width, shape.length, 0, shape.axis]
            : shape.kind === "Cylinder_1" || shape.kind === "Capsule_1"
              ? [shape.radiusTop, shape.height, shape.radiusBottom, shape.axis]
              : [shape.radius, shape.height, 0, shape.axis];
    return this.runtime.call("argument.invalid", "tessellate", () => {
      const native = this.runtime.bindings.tessellateShape(shape.kind, a, b, c, axis, ...resolution("tessellate", tessellation));
      const mesh = new StagehandMesh(this.runtime, native);
      mesh.dispose();
      return mesh;
    });
  }
}

type ModuleSource = URL | string | BufferSource | WebAssembly.Module;
// The released declarations allow new Stagehand(). Directly constructed
// handles share the current bindings and stay attached to them after a trap.
let current: Runtime | undefined;
let own: { source: ModuleSource | undefined; pending: Promise<Stagehand> } | undefined;

/**
 * Loads the bundled module or the supplied source. Calls share the live
 * instance. After a trap the next call uses fresh memory and bindings,
 * reusing the previous source by default. Rebuild meshes and draw lists.
 */
export async function loadStagehand(source?: ModuleSource): Promise<Stagehand> {
  const cached = own;
  if (cached !== undefined) {
    const instance = await cached.pending;
    if (!instance.trapped()) return instance;
    if (own === cached) {
      own = undefined;
      current = undefined;
    }
    return loadStagehand(source ?? cached.source);
  }
  const next = { source, pending: instantiate(source) };
  own = next;
  try {
    return await next.pending;
  } catch (error) {
    if (own === next) {
      own = undefined;
      current = undefined;
    }
    throw error;
  }
}

async function instantiate(source: ModuleSource | undefined): Promise<Stagehand> {
  const instance = new Stagehand();
  const { bindings } = instance.runtime;
  let input: ModuleSource =
    source ?? new URL("../wasm/layerstack_stagehand_bg.wasm", import.meta.url);
  try {
    if (input instanceof URL && input.protocol === "file:") {
      const fs = globalThis.process?.getBuiltinModule?.("fs/promises");
      if (fs === undefined) throw new Error(`cannot read ${input.href}: no filesystem in this runtime`);
      input = await fs.readFile(input);
    }
    await bindings.init({ module_or_path: input });
  } catch (error) {
    throw new StagehandError("module.load", "loadStagehand", `could not instantiate the module: ${String(error)}`, {
      cause: error,
    });
  }
  const abi = bindings.stagehandAbi();
  if (abi !== ABI) {
    throw new StagehandError("module.abi", "loadStagehand", `the module speaks ABI ${abi}, this wrapper ${ABI}`);
  }
  return instance;
}
