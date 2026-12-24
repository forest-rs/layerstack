// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

// The retained draw list: what a renderer draws from a stage, grouped into
// instanced draws and kept up to date from change records. It mirrors
// `layerstack_stagehand::DrawList`, reading the stage through
// `@forest-rs/layerstack` and building buffers in this package's module.
import type { Changes, PointInstances, Prim, Stage } from "@forest-rs/layerstack";
import { Dependencies, parent, split, under } from "./dependencies.js";
import { StagehandError } from "./native.js";
import type { Stagehand, StagehandMesh } from "./index.js";
import { CURVE_SCHEMAS, fillPoints, readCurves, readPointSet } from "./curves.js";
import type { StagehandCurves } from "./curves.js";
import { CAMERA_INPUTS, LIGHT_INPUTS, lightKey, lightKind, readLight } from "./light.js";
import type { CameraItem, LightInstance, LightItem, LightKind } from "./light.js";
import { Links, linkKey } from "./links.js";
import type { LinkChange, LinkKind, LinkSet, LinkTarget } from "./links.js";
import { admissionOrder, admit, density } from "./budget.js";
import type { BudgetChange, BudgetGrant, BudgetReport, BudgetRequest, DrawBudget, Grant, Rung } from "./budget.js";
import { INSTANCE_GPU_BYTES, byBytes, bufferCost, estimateCurves, estimateMesh, estimatePoints, itemCost, totals } from "./cost.js";
import type { BufferCost, DrawCost, ItemCost } from "./cost.js";
import { fingerprint } from "./fingerprint.js";
import { readMaterial } from "./material.js";
import type { MaterialItem } from "./material.js";
import { readMesh, readShape, shapeSchema } from "./read.js";
import { CARD_FACES, flattenedDrawMode, inheritedDrawMode, readStandinInput, sameStandin, standinExtent, standinMode } from "./standin.js";
import type { StandinBuffers, StandinInput } from "./standin.js";
import { encodeVertices, releaseVertices } from "./vertices.js";
import type { MeshVertices, VertexFormat } from "./vertices.js";
import type {
  CurveOptions,
  CurvesInput,
  MeshInput,
  MeshOptions,
  PointBuffers,
  PointsInput,
  PrimvarInput,
  Shape,
  Tessellation,
} from "./types.js";

/** A `UsdGeomImageable` purpose. */
export type Purpose = "default" | "render" | "proxy" | "guide";

/** How a {@link DrawList} reads a stage. */
export interface DrawOptions {
  /** The time read; the default time when absent. */
  readonly time?: number;
  /** The purposes drawn; `default` and `proxy` (as usdview shows a stage) by default. */
  readonly purposes?: readonly Purpose[];
  /** How meshes are planned. */
  readonly mesh?: MeshOptions;
  /** How implicit shapes are cut. */
  readonly tessellation?: Tessellation;
  /**
   * The render contexts whose material outputs are read, in order
   * (`["mtlx"]` reads `outputs:mtlx:surface` first); the universal
   * `outputs:surface` after them, or alone when empty.
   */
  readonly renderContexts?: readonly string[];
  /** How curves are sampled and drawn: line segments (default), or swept into tubes and ribbons. */
  readonly curves?: CurveOptions;
  /** How points are drawn ({@link PointStyle}); `sprites` by default. */
  readonly points?: PointStyle;
  /** What of the stage is drawn ({@link DrawScope}); the whole stage, in world space, by default. */
  readonly scope?: DrawScope;
  /**
   * The most it draws ({@link DrawBudget}); everything when absent. Under
   * a budget each item is weighed from counts before it is built, admitted
   * in a fixed order, and stepped down to a stand-in or skipped when it
   * does not fit, as {@link DrawList.budgetReport} reports.
   */
  readonly budget?: DrawBudget;
  /**
   * How mesh vertices are stored for upload ({@link VertexFormat}):
   * `compact` (the default, 16 bytes per vertex with a position, normal
   * and `st`) or `float32` (32 bytes). Applies to every buffer's
   * {@link DrawBuffers.vertices}, and to {@link DrawList.cost},
   * {@link DrawList.estimate} and the budget's byte counts.
   */
  readonly vertexFormat?: VertexFormat;
}

/**
 * What of a stage a {@link DrawList} draws, and in which space.
 *
 * An item is in scope when the prim it is anchored at is one of `roots` or
 * beneath one: a gprim's path, a model's drawn by its draw mode, each
 * instance proxy of a native instancing prototype's gprim (instances
 * outside are left out of the item, and an item with none is not listed),
 * the point instancer of a point instancer's items. Cameras and lights are
 * listed by the same rule (a light a point instancer places, by its
 * instancer). Changes outside the roots are ignored; those inside are
 * applied as for a whole stage.
 *
 * A root beneath a point instancer (in one of its prototypes) or beneath a
 * model drawn by a stand-in is drawn as it is: its gprims once each, at
 * their own transforms, as an asset view shows one prototype. The
 * instancer's placement and the stand-in are anchored outside the scope.
 */
export interface DrawScope {
  /**
   * The prims whose subtrees are drawn: `["/"]` for the whole stage, `[]`
   * for nothing. A root beneath another adds nothing.
   */
  readonly roots: readonly string[];
  /**
   * The prim whose space the matrices are given in; `null` (the default)
   * for world space. Each matrix is then the world matrix times the
   * inverse of that prim's world matrix: the prim sits at the origin,
   * untransformed, wherever the stage places it, as an asset view frames
   * a subtree alone (`Stage.untransformedBounds` of the prim bounds it).
   * A list with a space lists no cameras or lights, which are placed in
   * the world.
   */
  readonly space?: string | null;
}

/** A scope with its roots sorted, without duplicates or roots beneath another. */
function normalizeScope(scope: DrawScope): { roots: string[]; space: string | null } {
  const sortedRoots = [...new Set(scope.roots)].sort();
  const roots = sortedRoots.filter((root) => !sortedRoots.some((other) => other !== root && under(root, other)));
  return { roots, space: scope.space ?? null };
}

/**
 * How a {@link DrawList} draws `Points`: `sprites` gives
 * {@link DrawBuffers.points} and an empty {@link DrawBuffers.mesh};
 * `shapes` also gives the unit sphere, or with normals the unit disc,
 * as the mesh, for a renderer to draw at each point scaled by its width.
 */
export type PointStyle = "sprites" | "shapes";

/** What an item draws, and why its instances are grouped. */
export type ItemSource =
  /** A gprim outside any instance, drawn once. */
  | { readonly kind: "gprim"; readonly path: string }
  /**
   * A gprim of a native instancing prototype, drawn once per instance
   * binding `material`: `prim` is the gprim in the prototype's first
   * instance ({@link Stage.prototypes}).
   */
  | { readonly kind: "prototype"; readonly prim: string; readonly material: string | null }
  /** A gprim a `PointInstancer` places: its prototype `index`, or a gprim inside it. */
  | { readonly kind: "pointInstancer"; readonly instancer: string; readonly index: number; readonly prim: string }
  /**
   * A model drawn by its draw mode instead of by what is beneath it: a prim
   * with `GeomModelAPI` whose `model:drawMode` (its own or inherited) is
   * `origin`, `bounds` or `cards` and which applies it
   * ({@link DrawBuffers.standin}). Nothing beneath it is drawn.
   */
  | { readonly kind: "drawMode"; readonly path: string };

/**
 * One instance of a point instancer's item: the item, and the instance's
 * id ({@link DrawItem.ids}): its `ids` entry, or its position in the
 * instancer's arrays when `ids` is unauthored.
 */
export interface ItemInstance {
  readonly item: number;
  readonly id: bigint;
}

/** One instanced draw: a retained buffer at one or more world matrices. */
export interface DrawItem {
  /** Its identity: stable while it exists, never reused. */
  readonly id: number;
  readonly source: ItemSource;
  /** The prim whose geometry, primvars and material are drawn. */
  readonly prim: string;
  /** The buffer drawn ({@link DrawList.buffers}). */
  readonly buffer: number;
  /**
   * Each drawn instance's local-to-world matrix, 16 numbers row by row
   * (OpenUSD's row-vector matrices; three.js's `Matrix4.fromArray` reads
   * them as they are). Empty when the item is {@link hidden}. Check
   * {@link isMirrored} for each matrix's effect on front-face winding.
   */
  readonly matrices: Float64Array;
  /** Each drawn instance's prim, in step with the matrices: the gprim, or its instance proxies; empty for a point instancer. */
  readonly instances: readonly string[];
  /** Each drawn instance's id, for a point instancer; `null` otherwise. */
  readonly ids: BigInt64Array | null;
  /** Whether nothing of it is drawn: invisible, of a purpose not drawn, or every instance masked. Its buffer is kept. */
  readonly hidden: boolean;
  /** The material bound to {@link prim} (`preview` purpose, else all-purpose), if any. */
  readonly material: string | null;
  /** Each face subset's bound material, in the order of {@link DrawBuffers.subsets}. */
  readonly subsetMaterials: readonly (string | null)[];
  /**
   * Whether both sides of its surfaces are meant to be drawn and lit:
   * {@link prim}'s `doubleSided`, `false` when unauthored and for a
   * stand-in. A renderer may cull a one-sided surface's back faces
   * (OpenUSD's `UsdGeomGprim::GetDoubleSidedAttr`; Storm culls them only
   * when asked to, as usdview's "Cull Backfaces" does).
   */
  readonly doubleSided: boolean;
  /**
   * The paths light links are matched against ({@link LinkTarget}): the
   * gprim; every instance proxy of a prototype's item, hidden ones
   * included; the point instancer, for its items.
   */
  readonly linkPaths: readonly string[];
}

/**
 * A retained buffer, owned by the {@link DrawList}: a mesh's planned
 * buffers or a shape's tessellation. Upload {@link vertices} before the
 * next diff, which may refill (new typed arrays on the same {@link mesh},
 * new {@link vertices}), rebuild (a new {@link mesh}) or free it (the mesh
 * disposed).
 */
export interface DrawBuffers {
  readonly key: number;
  /** The prim it was read from: the mesh, or the first prim drawn with this shape. */
  readonly prim: string;
  /**
   * The triangles drawn, and for a mesh its report: a mesh's, a shape's,
   * curves' swept tubes or ribbons, or the unit shape points are instanced
   * as; empty for curves drawn as lines and for point sprites. Its
   * ranges, report and `vertexPoints` are read here; its vertex and index
   * arrays are {@link vertices}' in the `float32` format, and released
   * (empty, {@link StagehandMesh.release}) in the `compact` one.
   */
  readonly mesh: StagehandMesh;
  /**
   * {@link mesh}'s vertices and indices in the list's vertex format
   * ({@link DrawOptions.vertexFormat}), to upload as they are. Their
   * arrays are emptied by {@link DrawList.release} once uploaded.
   */
  readonly vertices: MeshVertices;
  /** Curves' samples, line segments and report, for `BasisCurves`, `NurbsCurves` and `HermiteCurves`; their swept triangles are {@link mesh}. */
  readonly curves: StagehandCurves | null;
  /** A `Points`' per-point positions, widths, colors and ids, and report. */
  readonly points: PointBuffers | null;
  /** The mesh's face subsets, in the order of their draw ranges. */
  readonly subsets: readonly string[];
  /** Bumped each time the buffers are refilled or rebuilt. */
  readonly revision: number;
  /** The shape tessellated, for a shape. */
  readonly shape: Shape | null;
  /** A model's draw mode stand-in, for a `drawMode` item: its lines or cards, color and card textures; its {@link mesh} is empty. */
  readonly standin: StandinBuffers | null;
}

/** The work one diff did: what was read, reused, recomputed or rebuilt. */
export interface DrawWork {
  /** Namespace links and reader edges followed while routing property edits. */
  readonly dependencyVisits: number;
  /** Namespace links and subscriptions held after this update. */
  readonly dependencyEdges: number;
  /** Named primvar lookups in requested texture coordinates. */
  readonly channelLookups: number;
  /** Prims visited discovering items under resynced paths. */
  readonly primsTraversed: number;
  /** Items a change reached, whose inputs were read again. */
  readonly itemsRead: number;
  /** Items no change reached: nothing of them was read. */
  readonly itemsUntouched: number;
  /** Items {@link DrawList.setTime} did not read because nothing they read might differ at another time; counted in {@link itemsUntouched} too. */
  readonly itemsTimeInvariant: number;
  /**
   * Point instancers whose instances, and the lights they place, were
   * derived again: each one a change discovered, and each one
   * {@link DrawList.setTime} read because which instances it places might
   * differ at another time. One whose instances only move is not.
   */
  readonly instancersRederived: number;
  /** Instance world matrices computed. */
  readonly matricesComputed: number;
  /** Local transforms the stage's transform cache computed (the rest it reused). */
  readonly localTransforms: number;
  /** Meshes and shapes read again and found unchanged: their buffers reused. */
  readonly buffersReused: number;
  /** Buffers filled again by a kept plan: no triangulation. */
  readonly refills: number;
  /** Meshes planned: faces triangulated and vertices split. */
  readonly triangulations: number;
  /**
   * Plans freed once their buffers were copied out: meshes whose geometry
   * cannot vary, which a refill never reads, so they hold no module memory.
   */
  readonly plansFreed: number;
  /** Implicit shapes tessellated. */
  readonly tessellations: number;
  /** Cameras read: computed again. */
  readonly camerasRead: number;
  /** Lights read again. */
  readonly lightsRead: number;
  /** Materials read: their networks walked and their records built. */
  readonly materialsRead: number;
  /** Curves filled again by their kept plan, for new points, widths, normals or colors: no layout. Counted in {@link refills} too. */
  readonly curvesRefilled: number;
  /** Curves laid out: new, or a new `curveVertexCounts`, `type`, `basis`, `wrap`, `order`, `knots` or `ranges`. */
  readonly curvesLaidOut: number;
  /** Point sets filled again for new values of as many points. Counted in {@link refills} too. */
  readonly pointsRefilled: number;
  /** Point sets read anew: new, or their point count changed. */
  readonly pointsRebuilt: number;
  /** Light links (a light's `lightLink` or `shadowLink`) whose membership was computed: a new light's, and those whose collections, or collections they read, a change reached. */
  readonly linksEvaluated: number;
  /** Targets classified against a link category (`IsPathIncluded`): a new category's every target, and each new target (or one of an item read again entirely) against each category. */
  readonly linksClassified: number;
  /** Draw mode stand-ins read: built anew or read again for a change of their inputs. */
  readonly standinsRead: number;
  /** Prims whose draw mode inputs changed (`model:drawMode`, `model:applyDrawMode`, `kind`, `apiSchemas`): their subtrees discovered again. */
  readonly drawModeRoots: number;
  /** Under a budget: items weighed, their cost and importance read from counts and bounds (new, or a change reached their instances, visibility or geometry). */
  readonly itemsWeighed: number;
  /** Under a budget: items whose rung changed ({@link BudgetChange.changed}). */
  readonly itemsRegranted: number;
}

/**
 * What changed in a {@link DrawList} since the diff before, for a renderer
 * to apply instead of rebuilding; each list sorted. An added item is in no
 * other item list; a buffer added in this diff is in no other buffer list.
 */
export interface DrawDiff {
  readonly added: readonly number[];
  /** Ids that name nothing now. */
  readonly removed: readonly number[];
  /** Items whose matrices changed: moved, or instances shown or hidden. */
  readonly matrices: readonly number[];
  /** Items that became hidden or shown. */
  readonly visibility: readonly number[];
  /** Instances a point instancer's item draws now and did not before: new in its `protoIndices` or `ids`, unmasked, or shown; sorted by item, then id. Their items are in {@link matrices} too. */
  readonly instancesAdded: readonly ItemInstance[];
  /** Instances a point instancer's item no longer draws: gone from its arrays, masked (`invisibleIds`, `inactiveIds`) or hidden. Their items are in {@link matrices} too. */
  readonly instancesRemoved: readonly ItemInstance[];
  /** Items whose bound materials, or whether they are drawn double-sided ({@link DrawItem.doubleSided}), changed. */
  readonly materials: readonly number[];
  /** Items now drawing another buffer. */
  readonly rebound: readonly number[];
  readonly buffersAdded: readonly number[];
  /** Buffers filled again by their plan: same indices and ranges, new positions, normals, `st` or colors. */
  readonly refilled: readonly number[];
  /** Buffers planned again: new indices, ranges and vertices. */
  readonly rebuilt: readonly number[];
  /** Buffers no item draws any more: disposed. */
  readonly freed: readonly number[];
  readonly camerasAdded: readonly string[];
  readonly camerasRemoved: readonly string[];
  /** Cameras read again and found different: moved, or a lens changed. */
  readonly camerasChanged: readonly string[];
  /** New lights, by key ({@link LightItem.key}). */
  readonly lightsAdded: readonly string[];
  readonly lightsRemoved: readonly string[];
  /** Lights read again and found different. */
  readonly lightsChanged: readonly string[];
  /** Materials newly bound by an item. */
  readonly materialsAdded: readonly string[];
  /** Materials no item binds any more, or no longer materials. */
  readonly materialsRemoved: readonly string[];
  /** Materials read again and found different: an input, a connection, a texture's file or sampling. */
  readonly materialsChanged: readonly string[];
  /** Light links whose linked targets changed ({@link LinkChange}), by light then kind; a light whose category changed is in {@link lightsChanged} too. */
  readonly linksChanged: readonly LinkChange[];
  /** Under a budget, what the diff changed of what is admitted ({@link BudgetChange}); `null` without one. */
  readonly budget: BudgetChange | null;
  readonly work: DrawWork;
}

/** What a prim's schema makes of it for a draw list, by `IsA`: a drawn gprim, a point instancer, a face subset. */
interface Kind {
  readonly gprim: "mesh" | "shape" | "curves" | "points" | null;
  readonly instancer: boolean;
  readonly subset: boolean;
  readonly camera: boolean;
  readonly light: LightKind | null;
}

/** What a change may have changed of an item. */
interface Dirty {
  instances: boolean;
  transform: boolean;
  visibility: boolean;
  geometry: boolean;
  material: boolean;
  /** A draw mode stand-in's inputs: its extent and card settings. */
  standin: boolean;
}

const none = (): Dirty => ({ instances: false, transform: false, visibility: false, geometry: false, material: false, standin: false });
const all = (): Dirty => ({ instances: true, transform: true, visibility: true, geometry: true, material: true, standin: true });
const any = (d: Dirty) => d.instances || d.transform || d.visibility || d.geometry || d.material || d.standin;
function merge(into: Dirty, from: Dirty): void {
  into.standin ||= from.standin;
  into.instances ||= from.instances;
  into.transform ||= from.transform;
  into.visibility ||= from.visibility;
  into.geometry ||= from.geometry;
  into.material ||= from.material;
}

/** The attributes a mesh's or a shape's buffer is read from: points, normals, topology, the drawn primvars and their indices, a shape's size. */
const GEOMETRY_INPUTS = [
  "points",
  "normals",
  "faceVertexCounts",
  "faceVertexIndices",
  "holeIndices",
  "orientation",
  "subdivisionScheme",
  "size",
  "radius",
  "radiusTop",
  "radiusBottom",
  "height",
  "width",
  "length",
  "axis",
  "primvars:normals",
  "primvars:normals:indices",
  "primvars:st",
  "primvars:st:indices",
  "primvars:displayColor",
  "primvars:displayColor:indices",
  "primvars:displayOpacity",
  "primvars:displayOpacity:indices",
  "curveVertexCounts",
  "type",
  "basis",
  "wrap",
  "widths",
  "primvars:widths",
  "primvars:widths:indices",
  "order",
  "knots",
  "ranges",
  "pointWeights",
  "tangents",
  "ids",
];

/** A `GeomSubset`'s attributes, read by its mesh. */
const SUBSET_INPUTS = ["indices", "elementType", "familyName"];

/** The attributes a `PointInstancer` places its instances from. */
const INSTANCER_INPUTS = [
  "protoIndices",
  "ids",
  "positions",
  "orientations",
  "orientationsf",
  "scales",
  "velocities",
  "accelerations",
  "angularVelocities",
  "invisibleIds",
];

/**
 * The attributes that decide which instances a point instancer places, and
 * of which prototype, as `layerstack_stagehand` reads them: `protoIndices`,
 * `ids`, `positions` (none placed when their count is not
 * `protoIndices`') and `invisibleIds`. `prototypes` is a relationship and
 * `inactiveIds` prim metadata: neither has time samples.
 */
const INSTANCE_SET_INPUTS = ["protoIndices", "ids", "positions", "invisibleIds"];

const GEOMETRY = new Set([...GEOMETRY_INPUTS, ...SUBSET_INPUTS]);

/** Whether a camera or light reading `inputs` reads its own property `name`, as `layerstack_stagehand` decides it. */
function reads(inputs: readonly string[], name: string): boolean {
  return (
    inputs.includes(name) ||
    name === "treatAsPoint" ||
    name === "treatAsLine" ||
    name === "poleAxis" ||
    name.startsWith("collection:lightLink:") ||
    name.startsWith("collection:shadowLink:")
  );
}

/** What a property's change may change of the items under its prim, as `layerstack_stagehand` classifies it. */
function propertyDirt(name: string): Dirty {
  const dirty = none();
  if (name === "xformOpOrder" || name.startsWith("xformOp:")) dirty.transform = true;
  else if (name === "visibility" || name === "purpose" || (name.endsWith("Visibility") && !name.startsWith("model:"))) dirty.visibility = true;
  // A renderer draws one side or both through the item's material.
  else if (name.startsWith("material:binding") || name === "doubleSided") dirty.material = true;
  else if (GEOMETRY.has(name)) dirty.geometry = true;
  if (STANDIN_INPUTS.has(name)) dirty.standin = true;
  return dirty;
}

/** The attributes a draw mode stand-in is built from besides its draw mode, as `layerstack_stagehand` lists them. */
const STANDIN_INPUTS = new Set([
  "extent",
  "extentsHint",
  "model:cardGeometry",
  "model:cardVisibility",
  "model:drawModeColor",
  "model:cardTextureXPos",
  "model:cardTextureYPos",
  "model:cardTextureZPos",
  "model:cardTextureXNeg",
  "model:cardTextureYNeg",
  "model:cardTextureZNeg",
]);

/** The fields whose change may change which prims beneath their prim are drawn by a stand-in. */
const DRAW_MODE_FIELDS = new Set(["model:drawMode", "model:applyDrawMode", "kind", "apiSchemas"]);

/** What of an item might differ at another time, as last read: what {@link DrawList.setTime} reads again. */
interface Varies {
  /** Its matrices: a drawn instance's world transform, or an instancer's placement. */
  matrices: boolean;
  /** Whether it, or any instance, is shown. */
  visibility: boolean;
  /** Its buffer's inputs. */
  geometry: boolean;
}

function sourceKey(source: ItemSource): string {
  switch (source.kind) {
    case "gprim":
      return `g ${source.path}`;
    case "prototype":
      return `p ${source.prim} ${source.material ?? ""}`;
    case "pointInstancer":
      return `i ${source.instancer} ${source.index} ${source.prim}`;
    case "drawMode":
      return `d ${source.path}`;
  }
}

function sourcePath(source: ItemSource): string {
  return source.kind === "gprim" || source.kind === "drawMode" ? source.path : source.prim;
}

/** `a * b`, row-vector 4x4 matrices of 16 numbers row by row: `a` applies first. */
function multiply(a: ArrayLike<number>, b: ArrayLike<number>, out: Float64Array, at: number): void {
  for (let row = 0; row < 4; row++) {
    for (let column = 0; column < 4; column++) {
      let sum = 0;
      for (let k = 0; k < 4; k++) sum += a[4 * row + k]! * b[4 * k + column]!;
      out[at + 4 * row + column] = sum;
    }
  }
}

/** The determinant of the linear part of a row-vector affine transform. */
function determinant(m: ArrayLike<number>, at: number): number {
  const a = m[at]!, b = m[at + 1]!, c = m[at + 2]!;
  const d = m[at + 4]!, e = m[at + 5]!, f = m[at + 6]!;
  const g = m[at + 8]!, h = m[at + 9]!, i = m[at + 10]!;
  return a * (e * i - f * h) - b * (d * i - f * g) + c * (d * h - e * g);
}

/**
 * Whether the drawn instance at matrix index `index` reverses winding.
 * Uses the final transform in the draw scope's space. An odd number of
 * reflections reverses winding, a singular transform has no handedness.
 * Use the matrix index, not the point instancer's authored id.
 * Throws `argument.invalid` outside the drawn range.
 */
export function isMirrored(item: DrawItem, index: number): boolean {
  if (!Number.isInteger(index) || index < 0 || index >= item.matrices.length / 16) {
    throw new StagehandError("argument.invalid", "isMirrored", "instance index outside the drawn range");
  }
  return determinant(item.matrices, 16 * index) < 0;
}

/** The inverse of an affine row-vector matrix (last column 0, 0, 0, 1). */
function inverseAffine(m: ArrayLike<number>): Float64Array {
  const [a, b, c, , d, e, f, , g, h, i] = Array.from({ length: 11 }, (_, k) => m[k]!);
  const det = determinant(m, 0);
  const r = new Float64Array(16);
  r[0] = (e! * i! - f! * h!) / det;
  r[1] = (c! * h! - b! * i!) / det;
  r[2] = (b! * f! - c! * e!) / det;
  r[4] = (f! * g! - d! * i!) / det;
  r[5] = (a! * i! - c! * g!) / det;
  r[6] = (c! * d! - a! * f!) / det;
  r[8] = (d! * h! - e! * g!) / det;
  r[9] = (b! * g! - a! * h!) / det;
  r[10] = (a! * e! - b! * d!) / det;
  const [tx, ty, tz] = [m[12]!, m[13]!, m[14]!];
  r[12] = -(tx * r[0] + ty * r[4] + tz * r[8]);
  r[13] = -(tx * r[1] + ty * r[5] + tz * r[9]);
  r[14] = -(tx * r[2] + ty * r[6] + tz * r[10]);
  r[15] = 1;
  return r;
}

function sameArray(a: ArrayLike<number | bigint> | null | undefined, b: ArrayLike<number | bigint> | null | undefined): boolean {
  if (a == null || b == null) return a == b;
  if (a.length !== b.length) return false;
  for (let i = 0; i < a.length; i++) if (a[i] !== b[i]) return false;
  return true;
}

function samePrimvar(
  a: PrimvarInput | null | undefined,
  b: PrimvarInput | null | undefined,
  sameValues: (a: Float32Array, b: Float32Array) => boolean = sameArray,
): boolean {
  if (a == null || b == null) return a == b;
  return (
    a.interpolation === b.interpolation &&
    (a.elementSize ?? 1) === (b.elementSize ?? 1) &&
    sameArray(a.indices, b.indices) &&
    sameValues(a.values, b.values)
  );
}

function sameChannel(a: PrimvarInput | null | undefined, b: PrimvarInput | null | undefined): boolean {
  return samePrimvar(a, b, (a, b) =>
    sameArray(
      new Uint32Array(a.buffer, a.byteOffset, a.length),
      new Uint32Array(b.buffer, b.byteOffset, b.length),
    ),
  );
}

/**
 * As in the Rust draw list, face-varying and uniform channels can split a
 * shared vertex after an edit. A per-point or constant channel that
 * the plan draws can refill with the same interpolation.
 */
function canRefillChannel(
  old: PrimvarInput | null | undefined,
  next: PrimvarInput | null | undefined,
  drawn: boolean,
): boolean {
  if (sameChannel(old, next)) return true;
  return drawn && next != null && old?.interpolation === next.interpolation
    && (next.interpolation === "constant" || next.interpolation === "vertex" || next.interpolation === "varying");
}

/** Whether two curves inputs hold the same arrays, value for value. */
function sameCurves(a: CurvesInput, b: CurvesInput): boolean {
  const form = (input: CurvesInput): ArrayLike<number>[] =>
    input.form.kind === "nurbs"
      ? [input.form.order, input.form.knots, input.form.ranges, input.form.weights]
      : input.form.kind === "hermite"
        ? [input.form.tangents]
        : [];
  const tokens = (input: CurvesInput) => (input.form.kind === "basis" ? `${input.form.type} ${input.form.basis} ${input.form.wrap}` : input.form.kind);
  const [fa, fb] = [form(a), form(b)];
  return (
    tokens(a) === tokens(b) &&
    fa.length === fb.length &&
    fa.every((array, i) => sameArray(array, fb[i])) &&
    sameArray(a.curveVertexCounts, b.curveVertexCounts) &&
    sameArray(a.points, b.points) &&
    samePrimvar(a.widths, b.widths) &&
    samePrimvar(a.normals, b.normals) &&
    samePrimvar(a.displayColor, b.displayColor) &&
    samePrimvar(a.displayOpacity, b.displayOpacity)
  );
}

/** Whether two point sets hold the same arrays, value for value. */
function samePoints(a: PointsInput, b: PointsInput): boolean {
  return (
    sameArray(a.points, b.points) &&
    sameArray(a.ids, b.ids) &&
    samePrimvar(a.widths, b.widths) &&
    samePrimvar(a.normals, b.normals) &&
    samePrimvar(a.displayColor, b.displayColor) &&
    samePrimvar(a.displayOpacity, b.displayOpacity)
  );
}

/** Whether the plan built from `a` draws `b`: the same topology and subsets. */
function sameTopology(a: MeshInput, b: MeshInput): boolean {
  return (
    sameArray(a.faceVertexCounts, b.faceVertexCounts) &&
    sameArray(a.faceVertexIndices, b.faceVertexIndices) &&
    sameArray(a.holeIndices, b.holeIndices) &&
    (a.orientation ?? "rightHanded") === (b.orientation ?? "rightHanded") &&
    (a.subdivisionScheme ?? "catmullClark") === (b.subdivisionScheme ?? "catmullClark") &&
    (a.subsets ?? []).length === (b.subsets ?? []).length &&
    (a.subsets ?? []).every((s, i) => s.path === b.subsets![i]!.path && sameArray(s.faces, b.subsets![i]!.faces))
  );
}

/** What one discovery covers: everything under a path, a prototype's items, or an instancer's. */
type Scope = { kind: "resync"; root: string } | { kind: "prototype"; first: string } | { kind: "instancer"; path: string };

function covers(scope: Scope, source: ItemSource): boolean {
  switch (scope.kind) {
    case "resync":
      return source.kind === "pointInstancer" ? under(source.instancer, scope.root) : under(sourcePath(source), scope.root);
    case "prototype":
      return source.kind === "prototype" && under(source.prim, scope.first);
    case "instancer":
      return source.kind === "pointInstancer" && source.instancer === scope.path;
  }
}

/** A light discovery found: its path, the point instancer's instance placing it, its kind. */
interface FoundLight {
  readonly path: string;
  readonly instance: LightInstance | null;
  readonly kind: LightKind;
}

interface Found {
  sources: ItemSource[];
  scopes: Scope[];
  cameras: string[];
  /** By key ({@link lightKey}). */
  lights: Map<string, FoundLight>;
  instancers: Map<string, Instancer>;
  prims: number;
}

/** A point instancer's prototypes and its unmasked instances, by position: prototype index and matrix. */
interface Placed {
  readonly prototypes: readonly string[];
  /** By the instance's key ({@link instanceKey}): its prototype index, matrix and instance. */
  readonly instances: Map<string, [number, Float64Array, LightInstance]>;
}

/** A point instancer as last discovered: the lights inside its prototypes (prototype index, path, kind), and whether which instances it places might differ at another time. */
interface Instancer {
  readonly lights: readonly [number, string, LightKind][];
  readonly varies: boolean;
}

/**
 * Each of a point instancer's unmasked instances ({@link Stage.pointInstances}
 * at `time`) as a {@link LightInstance}: by its `ids` entry when the
 * instancer authors `ids` and they are distinct, by its position
 * otherwise, as `layerstack_stagehand` keys them.
 */
function placedInstances(stage: Stage, instancer: string, placed: PointInstances, time: number | undefined): LightInstance[] {
  // Whether `ids` has a value at `time`; its elements are `placed.ids`.
  const ids = stage.attribute(`${instancer}.ids`)?.get(time) ?? null;
  if (ids?.kind === "array") ids.array.release();
  const authored = ids !== null && new Set(placed.ids).size === placed.ids.length;
  return Array.from(placed.indices, (index, i) =>
    Object.freeze(authored ? { instancer, id: placed.ids[i]! } : { instancer, index }),
  );
}

/** An instance's part of its {@link lightKey}. */
function instanceKey(instance: LightInstance): string {
  return "id" in instance ? `#${instance.id}` : `[${instance.index}]`;
}

/**
 * A camera, a light or a material, whether what it reads might differ at
 * another time, and the other prims it reads (a light's connection
 * sources, a material's shaders and node graphs), as last read.
 */
interface Held<T> {
  item: T;
  varies: boolean;
  sources: readonly string[];
}

/** Whether a property name is a shading port or a shader's identity: what a material or a connected light input reads of a shading prim. */
function shadingProperty(name: string): boolean {
  return name.startsWith("inputs:") || name.startsWith("outputs:") || name.startsWith("info:");
}

/** Whether `changes` reach the shading properties of the prim at `prim`, as `layerstack_stagehand` decides it. */
function shadingTouched(changes: Pick<Changes, "changedInfoOnly" | "changedProperties" | "resyncedProperties">, roots: readonly string[], prim: string): boolean {
  return (
    roots.some((root) => under(prim, root)) ||
    changes.changedProperties.some((changed) => {
      const [owner, name] = split(changed.property);
      return owner === prim && shadingProperty(name);
    }) ||
    changes.resyncedProperties.some((property) => {
      const dot = property.lastIndexOf(".");
      return property.slice(0, dot) === prim && shadingProperty(property.slice(dot + 1));
    })
  );
}

/** Cameras or lights added, removed and changed in the diff being gathered. */
class Changed {
  added = new Set<string>();
  removed = new Set<string>();
  changed = new Set<string>();

  finish(): [string[], string[], string[]] {
    for (const path of this.added) this.changed.delete(path);
    const sortedPaths = (set: Set<string>) => [...set].sort();
    return [sortedPaths(this.added), sortedPaths(this.removed), sortedPaths(this.changed)];
  }
}

/** Whether two records hold the same values, typed arrays included. */
function sameRecord(a: unknown, b: unknown): boolean {
  const plain = (_: string, value: unknown) =>
    ArrayBuffer.isView(value) ? Array.from(value as Float64Array) : typeof value === "bigint" ? `${value}n` : value;
  return JSON.stringify(a, plain) === JSON.stringify(b, plain);
}

interface Entry {
  item: DrawItem;
  /** How it is drawn: `full` without a budget. */
  rung: Exclude<Rung, "skipped">;
  /** Every path whose change reaches the item. */
  depends: string[];
  /** Only targets that are not Materials yet. Resolved targets are on the item. */
  unresolvedTargets: string[] | null;
  /** What of it might differ at another time. */
  varies: Varies;
}

interface Retained {
  buffers: DrawBuffers;
  /**
   * The mesh as last read, for a mesh whose geometry might vary: a refill
   * compares it with the next read. `null` for a static mesh, which keeps
   * only its {@link fingerprint}, and for anything else.
   */
  input: MeshInput | null;
  /** The fingerprint of a static mesh's input, in place of the input: a read that returns the same input reuses the buffers. */
  fingerprint?: string;
  /** The curves as last read, for curves. */
  curvesInput?: CurvesInput;
  /** The points as last read, for points. */
  pointsInput?: PointsInput;
  /** The texture coordinate sets besides `st` its items' materials read, sorted: those it was read with. */
  uvSets: readonly string[];
  users: number;
  /** For a budget stand-in, the source key of the item it stands for. */
  standinKey?: string;
}

/** The diff being gathered. */
class Gather {
  added = new Set<number>();
  removed = new Set<number>();
  matrices = new Set<number>();
  visibility = new Set<number>();
  /** By `${item}#${id}`. */
  instancesAdded = new Map<string, ItemInstance>();
  instancesRemoved = new Map<string, ItemInstance>();
  materials = new Set<number>();
  rebound = new Set<number>();
  buffersAdded = new Set<number>();
  refilled = new Set<number>();
  rebuilt = new Set<number>();
  freed = new Set<number>();
  cameras = new Changed();
  lights = new Changed();
  shading = new Changed();
  /** Materials read in this diff, so none is read twice. */
  materialsRead = new Set<string>();
  /** The materials the native instancing prototype groups this diff adds bind, by gprim: a new mesh buffer is planned once with the sets all of its groups read. */
  groups = new Map<string, string[]>();
  links: LinkChange[] = [];
  /** The inverse of the scope's space prim's world matrix, once read in this diff. */
  spaceInverse: Float64Array | null = null;
  work = {
    primsTraversed: 0,
    dependencyVisits: 0,
    dependencyEdges: 0,
    channelLookups: 0,
    itemsRead: 0,
    itemsUntouched: 0,
    itemsTimeInvariant: 0,
    instancersRederived: 0,
    matricesComputed: 0,
    localTransforms: 0,
    buffersReused: 0,
    refills: 0,
    triangulations: 0,
    plansFreed: 0,
    tessellations: 0,
    camerasRead: 0,
    lightsRead: 0,
    materialsRead: 0,
    curvesRefilled: 0,
    curvesLaidOut: 0,
    pointsRefilled: 0,
    pointsRebuilt: 0,
    linksEvaluated: 0,
    linksClassified: 0,
    standinsRead: 0,
    drawModeRoots: 0,
    itemsWeighed: 0,
    itemsRegranted: 0,
  };
  /** Under a budget, the keys of the items whose grant changed. */
  regranted = new Set<string>();
}

const sorted = (set: Set<number>) => [...set].sort((a, b) => a - b);

/** The instances, sorted by item then id, but those of the items in `skip`. */
function sortedInstances(instances: Map<string, ItemInstance>, skip: (item: number) => boolean): ItemInstance[] {
  return [...instances.values()]
    .filter((instance) => !skip(instance.item))
    .sort((a, b) => a.item - b.item || (a.id < b.id ? -1 : a.id > b.id ? 1 : 0));
}

/**
 * The items and buffers a renderer draws from a stage, retained and kept
 * up to date from change records: the TypeScript mirror of
 * `layerstack_stagehand::DrawList`, with the same items, diffs and work
 * counts.
 *
 * - Items ({@link DrawItem}) are instanced draws: a gprim outside any
 *   instance is drawn once; each gprim of a native instancing prototype is
 *   one item drawn at every instance binding the same material; each
 *   prototype of a `PointInstancer` is one item drawn at every unmasked
 *   instance. Hidden items stay listed, with no matrices, their buffers
 *   kept.
 * - Buffers ({@link DrawBuffers}) are owned by the list: one per mesh,
 *   planned once and refilled when its points or primvars change; equal
 *   implicit shapes share one. A buffer is disposed, and listed in
 *   {@link DrawDiff.freed}, in the diff that drops its last item;
 *   {@link dispose} frees them all.
 * - Cameras ({@link CameraItem}) and lights ({@link LightItem}) are held
 *   by path beside the items, and diffed as added, removed and changed.
 * - Light links: each light's `lightLink` and `shadowLink` evaluated over
 *   the items' {@link DrawItem.linkPaths} by light-link category, as
 *   Hydra does ({@link linkSets}, {@link isLinked},
 *   {@link linkCategories}), diffed by {@link DrawDiff.linksChanged}.
 * - Materials ({@link MaterialItem}) are held for the materials the items
 *   bind, by path, and diffed the same way: one is read when an item comes
 *   to bind it, and again only when a shading property (`inputs:*`,
 *   `outputs:*`, `info:*`) of it or of a prim its network reads changes.
 * - Budget ({@link DrawOptions.budget}, {@link setBudget}): each item
 *   weighed from counts before it is built and drawn in full, as a box of
 *   its extent, or skipped, admitted in a fixed order, with
 *   {@link promote}d items first ({@link budgetReport},
 *   {@link DrawDiff.budget}). Without one every item is drawn in full.
 * - Diffs ({@link DrawDiff}): {@link refresh} reads the whole stage;
 *   {@link applyChanges} reads what a change record reaches (resynced
 *   paths rediscover their subtree; changed properties are classified by
 *   name into transform, visibility, material and geometry work under
 *   their prim; the pseudo-root changed info-only, which is the stage's
 *   metadata, reads nothing); {@link setTime} reads at a new time only the items
 *   whose inputs might vary with time, and rebuilds only what changed.
 *
 * ```ts
 * const list = stagehand.drawList(stage, { time });
 * apply(list.refresh());                                     // every item added
 * stage.onChange((changes) => apply(list.applyChanges(changes)));
 * apply(list.setTime(next));                                 // animated meshes refilled
 * list.dispose();                                            // or `using list = ...`
 * ```
 */
export class DrawList implements Disposable {
  readonly #stagehand: Stagehand;
  readonly #stage: Stage;
  #time: number | undefined;
  readonly #hiddenRoots = new Set<string>();
  readonly #purposes: ReadonlySet<string>;
  readonly #meshOptions: MeshOptions;
  readonly #tessellation: Tessellation;
  readonly #curveOptions: CurveOptions;
  readonly #pointStyle: PointStyle;
  readonly #vertexFormat: VertexFormat;
  #scope: { roots: string[]; space: string | null };
  readonly #entries = new Map<number, Entry>();
  #dependencies = new Dependencies();
  readonly #uvUsers = new Map<string, number>();
  readonly #animated = new Set<number>();
  readonly #keys = new Map<string, number>();
  readonly #buffers = new Map<number, Retained>();
  readonly #meshBuffers = new Map<string, number>();
  readonly #shapeBuffers = new Map<string, number>();
  /** Each draw mode stand-in's buffer, by model. */
  readonly #standinBuffers = new Map<string, number>();
  /** Each budget stand-in's buffer, by the item prim it stands for. */
  readonly #budgetStandins = new Map<string, number>();
  /** The budget; `null` draws everything. */
  #budget: DrawBudget | null;
  /** Under a budget, every item in scope weighed, listed or not, by source key. */
  readonly #requests = new Map<string, BudgetRequest>();
  /** Under a budget, each request's grant, by source key. */
  #grants = new Map<string, Grant>();
  /** The requests' keys in admission order, until a request's place or the promoted paths change. */
  #order: string[] | null = null;
  /** Each request's promotion, as of {@link #order}. */
  #promotedKeys = new Set<string>();
  /** The paths promoted ({@link promote}), sorted. */
  #promoted: string[] = [];
  /** Prims drawn from a resident level-of-detail set, and what each set holds ({@link setResidentCosts}). */
  #resident: ReadonlyMap<string, BufferCost> = new Map();
  /** The totals of the last admission. */
  #admitted: { requested: BudgetChange["requested"]; granted: BudgetChange["granted"]; degraded: number } | null = null;
  readonly #cameras = new Map<string, Held<CameraItem>>();
  readonly #lights = new Map<string, Held<LightItem>>();
  readonly #materials = new Map<string, Held<MaterialItem>>();
  /** The point instancers discovered, by path. */
  readonly #instancers = new Map<string, Instancer>();
  /** The lights' link categories and their members. */
  #links = new Links();
  readonly #contexts: readonly string[];
  /** Each prim type's {@link Kind}: `IsA` depends on the type alone. */
  readonly #kinds = new Map<string, Kind>();
  #disposed = false;
  #nextItem = 0;
  #nextBuffer = 0;

  /** @internal Use {@link Stagehand.drawList}. */
  constructor(stagehand: Stagehand, stage: Stage, options: DrawOptions = {}) {
    this.#stagehand = stagehand;
    this.#stage = stage;
    this.#time = options.time;
    this.#purposes = new Set(options.purposes ?? ["default", "proxy"]);
    this.#meshOptions = options.mesh ?? {};
    this.#tessellation = options.tessellation ?? {};
    this.#curveOptions = options.curves ?? {};
    this.#pointStyle = options.points ?? "sprites";
    this.#vertexFormat = options.vertexFormat ?? "compact";
    this.#contexts = [...(options.renderContexts ?? [])];
    this.#scope = normalizeScope(options.scope ?? { roots: ["/"] });
    this.#budget = options.budget ?? null;
  }

  /** The budget it draws under ({@link DrawBudget}); `null` when it draws everything. */
  get budget(): DrawBudget | null {
    return this.#budget;
  }

  /**
   * Draws under `budget` from now on (`null` draws everything) and reports
   * what that changed. Nothing is read again but, when a budget is first
   * set, each listed item's counts: items newly admitted are built, those
   * stepped down rebound to a stand-in or removed.
   */
  setBudget(budget: DrawBudget | null): DrawDiff {
    this.#assertLive("setBudget");
    const before = this.#stage.transformCache().localComputed;
    const gather = new Gather();
    const read = new Set<number>();
    const dirty = new Map<number, Dirty>();
    const was = this.#budget;
    this.#budget = budget;
    // Worth per share of the budget ranks the items: a new budget orders them anew.
    this.#order = null;
    if (budget === null) {
      if (was !== null) {
        // Everything is drawn: withheld items listed, stand-ins drawn full.
        for (const [key, request] of [...this.#requests].sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0))) {
          const id = this.#keys.get(key);
          if (id === undefined) {
            this.#create(request.source, "full", read, gather);
          } else if (this.#entries.get(id)!.rung !== "full") {
            this.#entries.get(id)!.rung = "full";
            dirty.set(id, all());
          }
        }
        this.#readDirty(dirty, read, gather);
        this.#requests.clear();
        this.#grants.clear();
        this.#order = null;
        this.#admitted = null;
      }
    } else {
      if (was === null) this.#weighAll([...this.#entries.values()].map((entry) => entry.item.source), gather);
      this.#regrant(dirty, read, gather);
      this.#readDirty(dirty, read, gather);
    }
    return this.#settle(read, gather, before);
  }

  /**
   * Admits the items at or beneath `paths` (an item's prim, a native
   * instance's proxy, a point instancer, a model drawn by its draw mode)
   * before every other from now on, replacing the paths promoted before:
   * a selection drawn in full first. Promoted items are still bounded by
   * the budget, in their own order. Reads nothing; reports what the new
   * order changed. Without a budget it only records the paths.
   */
  promote(paths: readonly string[]): DrawDiff {
    this.#assertLive("promote");
    const before = this.#stage.transformCache().localComputed;
    const gather = new Gather();
    const read = new Set<number>();
    this.#promoted = [...new Set(paths)].sort();
    this.#order = null;
    if (this.#budget !== null) {
      const dirty = new Map<number, Dirty>();
      this.#regrant(dirty, read, gather);
      this.#readDirty(dirty, read, gather);
    }
    return this.#settle(read, gather, before);
  }

  /**
   * Weighs the meshes at `costs`' prims (an item's {@link DrawItem.prim})
   * as the host draws them: from a resident level-of-detail set, every
   * level held at once and each frame drawing the levels it chooses. Such
   * an item costs the budget the set's bytes and triangles once, however
   * many instances draw it (plus {@link INSTANCE_GPU_BYTES} an instance),
   * instead of its triangles times its instances; the triangles a frame
   * draws are the host's to report. Replaces the costs given before, and
   * admits every item again under them. Reads nothing but the items'
   * counts.
   */
  setResidentCosts(costs: ReadonlyMap<string, BufferCost>): DrawDiff {
    this.#assertLive("setResidentCosts");
    const before = this.#stage.transformCache().localComputed;
    const gather = new Gather();
    const read = new Set<number>();
    this.#resident = new Map(costs);
    if (this.#budget !== null) {
      this.#weighAll([...this.#requests.values()].map((request) => request.source), gather);
      this.#order = null;
      const dirty = new Map<number, Dirty>();
      this.#regrant(dirty, read, gather);
      this.#readDirty(dirty, read, gather);
    }
    return this.#settle(read, gather, before);
  }

  /** The resident sets' costs, by prim ({@link setResidentCosts}). */
  get residentCosts(): ReadonlyMap<string, BufferCost> {
    return this.#resident;
  }

  /** The paths promoted ({@link promote}), sorted. */
  get promoted(): readonly string[] {
    return [...this.#promoted];
  }

  /**
   * Where it stands against its budget ({@link BudgetReport}): what every
   * item would cost in full, what was granted, and every item stepped
   * down, in admission order; `null` without a budget.
   */
  budgetReport(): BudgetReport | null {
    if (this.#budget === null) return null;
    const order = this.#ordered();
    const degraded: BudgetGrant[] = [];
    let items = 0;
    for (const request of order) {
      const grant = this.#grants.get(request.key);
      if (grant === undefined || request.instances === 0) continue;
      items++;
      if (grant.rung !== "full") degraded.push(this.#grantOf(request, grant));
    }
    const nothing = { gpuBytes: 0, triangles: 0, instances: 0 };
    return {
      budget: { ...this.#budget },
      requested: this.#admitted?.requested ?? nothing,
      granted: this.#admitted?.granted ?? nothing,
      items,
      degraded,
    };
  }

  /** What of the stage it draws, and in which space ({@link DrawScope}): its roots sorted, none beneath another. */
  get scope(): DrawScope {
    return { roots: [...this.#scope.roots], space: this.#scope.space };
  }

  /** The time it reads; `undefined` for the default time. */
  get time(): number | undefined {
    return this.#time;
  }

  /** The items, in the order they were added. */
  items(): DrawItem[] {
    return [...this.#entries.values()].map((entry) => entry.item);
  }

  /** The item `id`, while it exists. */
  item(id: number): DrawItem | null {
    return this.#entries.get(id)?.item ?? null;
  }

  /** The buffer `key`, while an item draws it. */
  buffers(key: number): DrawBuffers | null {
    return this.#buffers.get(key)?.buffers ?? null;
  }

  /** The cameras ({@link CameraItem}), by path. */
  cameras(): CameraItem[] {
    return [...this.#cameras.values()].map((held) => held.item);
  }

  /** The camera at `path`, while it is listed. */
  camera(path: string): CameraItem | null {
    return this.#cameras.get(path)?.item ?? null;
  }

  /**
   * The lights ({@link LightItem}), by key: a light inside a native
   * instance once per instance (its instance proxy's path), one inside a
   * point instancer's prototype once per unmasked instance.
   */
  lights(): LightItem[] {
    return [...this.#lights.values()].map((held) => held.item);
  }

  /** The light of `key` ({@link LightItem.key}: its path, for one no point instancer places), while it is listed. */
  light(key: string): LightItem | null {
    return this.#lights.get(key)?.item ?? null;
  }

  /** The materials the items bind ({@link MaterialItem}), by path. */
  materials(): MaterialItem[] {
    return [...this.#materials.values()].map((held) => held.item);
  }

  /** The material at `path`, while an item binds it. */
  material(path: string): MaterialItem | null {
    return this.#materials.get(path)?.item ?? null;
  }

  /** The light-link categories ({@link LinkSet}): one per distinct membership among the lights' links that does not link everything. */
  linkSets(): LinkSet[] {
    return this.#links.sets();
  }

  /** The link category `category`, while a light's link uses it. */
  linkSet(category: number): LinkSet | null {
    return this.#links.set(category);
  }

  /**
   * Whether the light `light` (by key) links `target` by `kind`: it
   * illuminates it (`light`), or the target casts its shadows (`shadow`).
   * A link with no category ({@link LightLink.category} `null`) links every
   * target, as a Hydra render delegate decides it.
   */
  isLinked(light: string, kind: LinkKind, target: LinkTarget): boolean {
    return this.#links.isLinked(light, kind, target);
  }

  /** The link categories including `target`, sorted: what Hydra gives an rprim (`GetCategories`) or a native instance (`GetInstanceCategories`). */
  linkCategories(target: LinkTarget): number[] {
    return this.#links.categoriesOf(target).sort((a, b) => a - b);
  }

  /** Exact geometry exclusions in this view, including absent paths. */
  hiddenRoots(): string[] {
    return [...this.#hiddenRoots].sort();
  }

  /** Nearest local exclusion at or above a path, independent of USD visibility. */
  hiddenBy(path: string): string | null {
    if (this.#hiddenRoots.size === 0) return null;
    for (let at: string | null = path; at !== null; at = parent(at)) {
      if (this.#hiddenRoots.has(at)) return at;
    }
    return null;
  }

  /**
   * Hide or restore geometry beneath these prim paths in this view only.
   * Whole point instancers and individual native instance proxies can be
   * selected. Lights and cameras are unaffected. Exclusions follow paths
   * through refresh, scope changes and recreation. Removing an exclusion
   * respects nested exclusions, purpose and current stage visibility.
   * A budget can reuse the space or evict items on restoration.
   */
  setHidden(paths: readonly string[], hidden: boolean): DrawDiff {
    this.#assertLive("setHidden");
    const roots = new Set(paths);
    for (const root of roots) {
      if (this.#stage.layerstack.pathKind(root) !== "prim") {
        throw new StagehandError("argument.invalid", "setHidden", `invalid prim path ${root}`);
      }
      if (this.#hiddenRoots.has(root) === hidden) roots.delete(root);
    }
    const before = this.#stage.transformCache().localComputed;
    const gather = new Gather();
    const dirty = new Map<number, Dirty>();
    const read = new Set<number>();
    for (const root of roots) {
      if (hidden) this.#hiddenRoots.add(root);
      else this.#hiddenRoots.delete(root);
      gather.work.dependencyVisits += this.#dependencies.visit(root, (id) => {
        const { linkPaths } = this.#entries.get(id)!.item;
        if (linkPaths.some((path) => under(path, root))) dirty.set(id, { ...none(), visibility: true });
      });
    }
    if (this.#budget !== null && roots.size > 0) {
      // A withheld item has no draw ID. Include its request when restoring
      // a root. Walk each request's ancestors once for the entire batch.
      const affected = (path: string) => {
        for (let at: string | null = path; at !== null; at = parent(at)) {
          if (roots.has(at)) return true;
        }
        return false;
      };
      const weigh: ItemSource[] = [];
      for (const request of this.#requests.values()) {
        const id = this.#keys.get(request.key);
        if (id === undefined ? request.depends.some(affected) : dirty.has(id)) weigh.push(request.source);
      }
      if (weigh.length > 0) {
        this.#weighAll(weigh, gather);
        this.#regrant(dirty, read, gather);
      }
    }
    this.#readDirty(dirty, read, gather);
    return this.#settle(read, gather, before);
  }

  /** Reads the whole stage: the first call adds every item; a later one reports what differs, reusing what did not change. */
  refresh(): DrawDiff {
    this.#assertLive("refresh");
    return this.#apply({ resynced: ["/"], changedInfoOnly: [], changedProperties: [], resyncedProperties: [] });
  }

  /**
   * Brings the list up to the stage after `changes`, one record its
   * change listeners heard ({@link Stage.onChange}); pass every record, in
   * order. Only the items the changes reach are read again.
   */
  applyChanges(changes: Changes): DrawDiff {
    this.#assertLive("applyChanges");
    return this.#apply(changes);
  }

  /**
   * Reads at `time` (`undefined` for the default time) the items whose
   * inputs might differ at another time, and only what of them might; an
   * animated mesh is refilled, never triangulated again unless its topology
   * changed. An item's inputs might vary when time samples (even one), a
   * spline or value clips supply them
   * ({@link Stage.valueSourcesMightBeTimeVarying}): its geometry's
   * attributes (and its face subsets'), the `visibility` of it or an
   * ancestor, its world transform's chain
   * ({@link Stage.worldTransformsMightVary}), or a point instancer's
   * placement attributes. The rest are left untouched and counted in
   * {@link DrawWork.itemsTimeInvariant}. What might vary is found as the
   * item is read, so {@link applyChanges} keeps it up to date. Cameras,
   * lights and materials whose inputs might vary are read again too; when
   * a material's `UsdPrimvarReader_float2` `varname` names other sets at
   * `time`, the meshes drawing them are planned again, listed in
   * {@link DrawDiff.rebuilt}.
   */
  setTime(time: number | undefined): DrawDiff {
    this.#assertLive("setTime");
    const before = this.#stage.transformCache().localComputed;
    this.#time = time;
    const gather = new Gather();
    const read = new Set<number>();
    gather.work.itemsTimeInvariant = this.#entries.size - this.#animated.size;
    for (const id of [...this.#animated].sort((a, b) => a - b)) {
      const entry = this.#entries.get(id)!;
      const { matrices, visibility, geometry } = entry.varies;
      const what: Dirty = { instances: matrices, transform: matrices, visibility, geometry, material: false, standin: geometry };
      read.add(id);
      if (!this.#read(id, entry.item.source, what, false, gather)) this.#remove(id, gather);
    }
    if (this.#budget !== null) {
      // Items whose cost might differ at the new time are weighed again.
      const weigh: ItemSource[] = [];
      for (const request of this.#requests.values()) if (request.varies) weigh.push(request.source);
      if (weigh.length > 0) {
        this.#weighAll(weigh, gather);
        const dirty = new Map<number, Dirty>();
        this.#regrant(dirty, read, gather);
        this.#readDirty(dirty, read, gather);
      }
    }
    for (const [path, held] of [...this.#cameras]) if (held.varies) this.#readCamera(path, gather);
    // A point instancer whose instances might differ places its lights
    // again: those of instances gone or masked are removed, those of new or
    // unmasked ones added.
    const placements = new Map<string, Placed | null>();
    const placing = new Map<string, FoundLight>();
    for (const [instancer, held] of [...this.#instancers]) {
      if (!held.varies) continue;
      gather.work.instancersRederived++;
      if (held.lights.length === 0) continue;
      const mine = new Map<string, FoundLight>();
      this.#placeLights(instancer, held.lights, placements, mine);
      for (const [key, light] of [...this.#lights]) {
        if (light.item.instance?.instancer === instancer && !mine.has(key)) {
          this.#lights.delete(key);
          gather.lights.removed.add(key);
        }
      }
      for (const [key, light] of mine) placing.set(key, light);
    }
    const lights = new Map<string, FoundLight>();
    for (const [key, held] of this.#lights) {
      const { path, instance, kind } = held.item;
      if (held.varies) lights.set(key, { path, instance, kind });
    }
    for (const [key, light] of placing) lights.set(key, light);
    for (const [, light] of [...lights].sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0))) this.#readLight(light, placements, gather);
    for (const [path, held] of [...this.#materials]) if (held.varies) this.#readMaterial(path, gather);
    // A `varname` read at the new time may name other sets.
    this.#applyToUvSets(gather);
    // Membership has no time: only lights and items a time change adds or
    // removes are linked.
    this.#applyToLinks({ changes: null, roots: [], relink: new Set(), reclassify: new Set() }, read, gather);
    return this.#finish(gather, read, before);
  }

  /**
   * Draws `scope` from now on ({@link DrawScope}) and reports what that
   * changed: items, cameras and lights it leaves out are removed (their
   * buffers freed), those beneath its roots discovered and read again (as a
   * resync of each root; a buffer whose input is unchanged is reused).
   */
  setScope(scope: DrawScope): DrawDiff {
    this.#assertLive("setScope");
    const before = this.#stage.transformCache().localComputed;
    const gather = new Gather();
    this.#scope = normalizeScope(scope);
    const spaced = this.#scope.space !== null;
    for (const [id, entry] of [...this.#entries]) if (!this.#keeps(entry.item.source)) this.#remove(id, gather);
    for (const [key, request] of this.#requests) {
      if (!this.#keys.has(key) && !this.#keeps(request.source)) {
        this.#requests.delete(key);
        this.#grants.delete(key);
        this.#order = null;
      }
    }
    for (const path of [...this.#cameras.keys()]) {
      if (spaced || !this.#inScope(path)) {
        this.#cameras.delete(path);
        gather.cameras.removed.add(path);
      }
    }
    for (const [key, held] of [...this.#lights]) {
      if (spaced || !this.#inScope(held.item.instance?.instancer ?? held.item.path)) {
        this.#lights.delete(key);
        gather.lights.removed.add(key);
      }
    }
    for (const path of [...this.#instancers.keys()]) if (!this.#inScope(path)) this.#instancers.delete(path);
    return this.#apply({ resynced: [...this.#scope.roots], changedInfoOnly: [], changedProperties: [], resyncedProperties: [] }, gather, before);
  }

  /**
   * What its items cost as built ({@link DrawCost}, `measured`): each
   * item's buffer and instances, and totals counting each buffer once.
   */
  cost(): DrawCost {
    const items: ItemCost[] = [];
    let matrixBytes = 0;
    for (const { item } of this.#entries.values()) {
      const buffers = this.#buffers.get(item.buffer)?.buffers;
      if (buffers === undefined) continue;
      items.push(itemCost(item.id, item.source, item.prim, item.buffer, bufferCost(buffers), item.matrices.length / 16));
      matrixBytes += item.matrices.byteLength;
    }
    return { basis: "measured", time: this.#time, total: totals(items, (cost) => String(cost.buffer), matrixBytes), items: items.sort(byBytes) };
  }

  /**
   * Drops the list's JavaScript copies of buffer `key`'s vertices and
   * indices once a renderer has uploaded them, as three.js's
   * `BufferAttribute.onUpload` drops its own: its {@link DrawBuffers.vertices}
   * arrays (and its mesh's, {@link StagehandMesh.release}) are emptied in
   * place, {@link MeshVertices.released} is set, and {@link cost} counts
   * them no more. Only a static mesh's or a shape's buffer is released, and
   * only at `revision` ({@link DrawBuffers.revision}): curves, points,
   * stand-ins and meshes whose geometry might vary refill, and a buffer
   * refilled or rebuilt since keeps its new arrays. Returns whether it
   * released them.
   *
   * A renderer that loses what it uploaded (a lost WebGL context) gets the
   * arrays back from {@link restore}.
   */
  release(key: number, revision: number): boolean {
    this.#assertLive("release");
    const retained = this.#buffers.get(key);
    if (retained === undefined || retained.buffers.revision !== revision) return false;
    const buffers = retained.buffers;
    if (buffers.vertices.released || buffers.curves !== null || buffers.points !== null || buffers.standin !== null) return false;
    if (buffers.shape === null && retained.input !== null) return false;
    releaseVertices(buffers.vertices);
    buffers.mesh.release();
    return true;
  }

  /**
   * Fills the released buffers ({@link release}) named by `keys`, or
   * every one, again, for a renderer to upload anew (after a lost WebGL
   * context, or to read a buffer's vertices on the CPU once more): a shape
   * is tessellated again, a mesh read at the list's time and planned again
   * (its plan was freed with its geometry static). Each is listed in the
   * diff's `rebuilt`, with new {@link DrawBuffers.mesh} and
   * {@link DrawBuffers.vertices}; nothing else is read. A key that is not
   * a released buffer is passed over, and a mesh whose prim no longer
   * reads as one stays released until the change that did it is applied.
   */
  restore(keys?: Iterable<number>): DrawDiff {
    this.#assertLive("restore");
    const before = this.#stage.transformCache().localComputed;
    const gather = new Gather();
    const at = this.#time === undefined ? {} : { time: this.#time };
    const wanted = keys === undefined ? null : new Set(keys);
    for (const [key, retained] of this.#buffers) {
      const buffers = retained.buffers;
      if (!buffers.vertices.released || (wanted !== null && !wanted.has(key))) continue;
      let mesh: StagehandMesh;
      if (buffers.shape !== null) {
        mesh = this.#stagehand.tessellate(buffers.shape, this.#tessellation);
        gather.work.tessellations++;
      } else {
        const input = readMesh(this.#stage, buffers.prim, { ...at, uvSets: retained.uvSets });
        if (input === null) continue;
        mesh = this.#stagehand.buildMesh(input, this.#meshOptions);
        gather.work.triangulations++;
        retained.input = input;
      }
      buffers.mesh.dispose();
      retained.buffers = { ...buffers, ...this.#meshed(mesh), revision: buffers.revision + 1 };
      if (buffers.shape === null) this.#keepPlan(buffers.prim, key, gather);
      gather.rebuilt.add(key);
    }
    return this.#finish(gather, new Set(), before);
  }

  /**
   * What drawing `scope` (the list's own by default) would cost, read from
   * counts at the list's time and building nothing ({@link DrawCost},
   * `estimated`): the items discovered as {@link refresh} would discover
   * them, each mesh's triangles and vertices from its `faceVertexCounts`
   * and `faceVertexIndices` lengths, each item's instances counted. For
   * deciding what to draw before paying for it; the list is left as it
   * is.
   */
  estimate(scope?: DrawScope): DrawCost {
    this.#assertLive("estimate");
    const saved = this.#scope;
    if (scope !== undefined) this.#scope = normalizeScope(scope);
    try {
      return this.#estimate();
    } finally {
      this.#scope = saved;
    }
  }

  #estimate(): DrawCost {
    const found: Found = { sources: [], scopes: [], cameras: [], lights: new Map(), instancers: new Map(), prims: 0 };
    const firsts = this.#firsts();
    for (const root of this.#scope.roots) this.#discover(root, firsts, found);
    const keys = new Set<string>();
    const sources = found.sources.filter((source) => {
      const key = sourceKey(source);
      if (keys.has(key) || !this.#reaches(source)) return false;
      keys.add(key);
      return true;
    });
    const items: ItemCost[] = [];
    const bufferKeys = new Map<ItemCost, string>();
    for (const request of this.#weigh(sources, false)) {
      const item = itemCost(null, request.source, request.prim, null, request.geometry, request.instances);
      bufferKeys.set(item, request.buffer);
      items.push(item);
    }
    const instances = items.reduce((sum, item) => sum + item.instances, 0);
    return { basis: "estimated", time: this.#time, total: totals(items, (item) => bufferKeys.get(item)!, instances * 128), items: items.sort(byBytes) };
  }

  /**
   * Weighs `sources` from counts, building nothing: each one's buffer cost
   * and what shares it, its instances drawn, the paths whose change may
   * change them; and, for the budget (`budget`), its world bound's
   * diagonal and purpose rank. As {@link DrawCost} describes the counts.
   */
  #weigh(sources: readonly ItemSource[], budget: boolean): BudgetRequest[] {
    const stage = this.#stage;
    const at = this.#time;
    // Each prototype's instances by its first, read once.
    let byFirst: Map<string, readonly string[]> | null = null;
    const instancesOf = (first: string) => {
      byFirst ??= new Map(stage.prototypes().map((prototype) => [prototype.instances[0]!, prototype.instances]));
      return byFirst.get(first) ?? [];
    };
    // Each source's instance prims (then which are shown, in one batch),
    // and what a change must reach to change its cost.
    const groups = new Map<string, string[]>();
    const anchors: string[][] = [];
    const depends: string[][] = [];
    for (const source of sources) {
      if (source.kind === "gprim" || source.kind === "drawMode") {
        anchors.push([source.path]);
        depends.push([source.path]);
      } else if (source.kind === "pointInstancer") {
        anchors.push([source.instancer]);
        depends.push([source.instancer, source.prim]);
      } else {
        if (source.material !== null) {
          const group = groups.get(source.prim);
          if (group === undefined) groups.set(source.prim, [source.material]);
          else group.push(source.material);
        }
        const first = this.#instanceRoot(source.prim);
        const roots = first === null ? [] : instancesOf(first);
        const every = first === null ? [] : proxies(first, source.prim, roots);
        anchors.push(every.filter((proxy) => this.#inScope(proxy) && this.#material(proxy) === source.material));
        depends.push([source.prim, ...every, ...roots]);
      }
    }
    const flat = [...new Set(anchors.flat())];
    const shown = new Map(this.#shown(flat).map((visible, i) => [flat[i]!, visible]));
    const geometry = new Map<string, BufferCost>();
    // An estimate can precede refresh or cover a different scope. Keep its
    // shading reads local, including all groups sharing a prototype mesh.
    const textures = new Map<string, readonly string[]>();
    const textureSets = (path: string) => {
      let names = textures.get(path);
      if (names === undefined) {
        const reading = readMaterial(stage, path, at, this.#contexts);
        names = reading === null ? [] : uvSetsRead(reading.item);
        textures.set(path, names);
      }
      return names;
    };
    const instancerCounts = new Map<string, Map<number, number>>();
    const empty: BufferCost = { triangles: 0, vertices: 0, cpuBytes: 0, gpuBytes: 0 };
    const paths = sources.map(sourcePath);
    const sizes = budget ? this.#sizes(paths) : null;
    const purposes = budget ? this.#purposeRanks(paths) : null;
    // Whether what it costs might differ at another time: its own
    // visibility or counts, or its instancer's.
    let varies: boolean[] | null = null;
    if (budget && sources.length > 0) {
      const inputs = sources.map((source, i) =>
        source.kind === "pointInstancer"
          ? [`${source.instancer}.visibility`, `${source.instancer}.protoIndices`, `${source.prim}.faceVertexCounts`, `${source.prim}.points`]
          : [`${paths[i]}.visibility`, `${paths[i]}.faceVertexCounts`, `${paths[i]}.points`],
      );
      let answers: boolean[];
      try {
        answers = this.#stage.valueSourcesMightBeTimeVarying(inputs.flat());
      } catch {
        answers = inputs.flat().map(() => false);
      }
      let at = 0;
      varies = inputs.map((names) => {
        let any = false;
        for (let k = 0; k < names.length; k++) any ||= answers[at + k]!;
        at += names.length;
        return any;
      });
    }
    return sources.map((source, i): BudgetRequest => {
      const prim = paths[i]!;
      let instances = 0;
      for (const anchor of anchors[i]!) if (shown.get(anchor)) instances++;
      if (source.kind === "pointInstancer" && instances > 0) {
        let counts = instancerCounts.get(source.instancer);
        if (counts === undefined) {
          counts = new Map();
          const value = stage.attribute(`${source.instancer}.protoIndices`)?.get(at) ?? null;
          if (value?.kind === "array") {
            const indices = value.array.copy() as ArrayLike<number>;
            value.array.release();
            for (let k = 0; k < indices.length; k++) counts.set(indices[k]!, (counts.get(indices[k]!) ?? 0) + 1);
          }
          instancerCounts.set(source.instancer, counts);
        }
        instances = counts.get(source.index) ?? 0;
      }
      let key = `m ${prim}`;
      let cost: BufferCost = empty;
      if (source.kind === "drawMode") {
        key = `d ${prim}`;
      } else {
        const gprim = this.#kind(stage.prim(prim)).gprim;
        if (gprim === "shape") {
          const shape = readShape(stage, prim, at === undefined ? {} : { time: at });
          key = JSON.stringify(shape);
          if (shape !== null && !geometry.has(key)) {
            const mesh = this.#stagehand.tessellate(shape, this.#tessellation);
            geometry.set(key, bufferCost({ key: -1, prim, ...this.#meshed(mesh), curves: null, points: null, subsets: [], revision: 0, shape, standin: null }));
            mesh.dispose();
          }
        } else if (!geometry.has(key)) {
          const read =
            gprim === "mesh"
              ? estimateMesh(stage, prim, at, () => this.#textureSets(prim, source, groups.get(prim) ?? [], textureSets), this.#vertexFormat, this.#meshOptions.retainSurface)
              : gprim === "curves"
                ? estimateCurves(stage, prim, at, this.#curveOptions, this.#vertexFormat)
                : gprim === "points"
                  ? estimatePoints(stage, prim, at)
                  : null;
          geometry.set(key, read ?? empty);
        }
        cost = geometry.get(key) ?? empty;
      }
      const resident = source.kind === "drawMode" ? undefined : this.#resident.get(prim);
      return {
        key: sourceKey(source),
        source,
        prim,
        geometry: resident ?? cost,
        buffer: key,
        instances,
        resident: resident !== undefined,
        size: sizes?.[i] ?? 0,
        purpose: purposes?.[i] ?? 0,
        standinInstances: source.kind === "drawMode" ? 0 : source.kind === "pointInstancer" ? Math.min(instances, 1) : instances,
        depends: depends[i]!,
        varies: varies?.[i] ?? false,
      };
    });
  }

  /**
   * The diagonal of each prim's world bound at the list's time, every
   * purpose counted and invisible geometry too (`UsdGeomBBoxCache`); 0 for
   * a prim whose bound is empty or cannot be computed.
   */
  #sizes(paths: readonly string[]): number[] {
    if (paths.length === 0) return [];
    const options = { ...(this.#time === undefined ? {} : { time: this.#time }), purposes: ["default", "render", "proxy", "guide"], ignoreVisibility: true };
    const diagonals = (ranges: Float64Array, count: number, out: number[]) => {
      for (let i = 0; i < count; i++) {
        const [dx, dy, dz] = [ranges[6 * i + 3]! - ranges[6 * i]!, ranges[6 * i + 4]! - ranges[6 * i + 1]!, ranges[6 * i + 5]! - ranges[6 * i + 2]!];
        out.push(dx >= 0 && dy >= 0 && dz >= 0 ? Math.hypot(dx, dy, dz) : 0);
      }
      return out;
    };
    try {
      const boxes = this.#stage.worldBounds(paths, options);
      return diagonals(boxes.alignedRanges, boxes.count, []);
    } catch {
      // One prim's bound cannot be computed: bound each alone.
      return paths.map((path) => {
        try {
          return diagonals(this.#stage.worldBounds([path], options).alignedRanges, 1, [])[0]!;
        } catch {
          return 0;
        }
      });
    }
  }

  /** Each prim's computed purpose as the budget ranks it: `default` and `render` 0, `proxy` 1, `guide` 2. */
  #purposeRanks(paths: readonly string[]): number[] {
    const rank = (info: { readonly purpose: string } | null) => (info?.purpose === "proxy" ? 1 : info?.purpose === "guide" ? 2 : 0);
    try {
      return this.#stage.purposeInfos(paths).map(rank);
    } catch {
      return paths.map((path) => (this.#stage.prim(path) === null ? 0 : rank(this.#stage.purposeInfos([path])[0] ?? null)));
    }
  }

  /** Weighs `sources` for the budget, replacing their requests; the order is sorted again only when one's place may have moved. */
  #weighAll(sources: readonly ItemSource[], gather: Gather): void {
    // A source whose prim is gone is dropped by the resync that removed it.
    const unique = new Map(sources.filter((source) => this.#stage.prim(sourcePath(source)) !== null).map((source) => [sourceKey(source), source]));
    for (const request of this.#weigh([...unique.values()], true)) {
      const before = this.#requests.get(request.key);
      const moved =
        before === undefined ||
        before.size !== request.size ||
        before.instances !== request.instances ||
        before.purpose !== request.purpose ||
        before.geometry.gpuBytes !== request.geometry.gpuBytes ||
        before.geometry.triangles !== request.geometry.triangles;
      if (moved) this.#order = null;
      this.#requests.set(request.key, request);
    }
    gather.work.itemsWeighed += unique.size;
  }

  /** The requests in admission order ({@link admissionOrder}), sorted again only after a request, the budget or the promoted paths change. */
  #ordered(): BudgetRequest[] {
    if (this.#order !== null) return this.#order.map((key) => this.#requests.get(key)!);
    const promoted = new Set<string>();
    if (this.#promoted.length > 0) {
      for (const request of this.#requests.values()) {
        const reaches = (path: string) => under(request.prim, path) || under(path, request.prim) || request.depends.some((at) => under(at, path));
        if (this.#promoted.some(reaches)) promoted.add(request.key);
      }
    }
    this.#promotedKeys = promoted;
    const budget = this.#budget ?? {};
    const worth = new Map<string, number>();
    for (const request of this.#requests.values()) worth.set(request.key, density(request, budget));
    const order = [...this.#requests.values()].sort((a, b) => admissionOrder(a, b, promoted.has(a.key), promoted.has(b.key), worth.get(a.key)!, worth.get(b.key)!));
    this.#order = order.map((request) => request.key);
    return order;
  }

  /**
   * Admits every request again ({@link admit}) and brings the items to
   * their rungs: a request newly granted a drawn rung is listed and built,
   * one whose rung changed is marked in `dirty` to be read again (its
   * buffer rebound), one now skipped is removed. Only the items whose
   * rung changed are read or built.
   */
  #regrant(dirty: Map<number, Dirty>, read: Set<number>, gather: Gather): void {
    const order = this.#ordered();
    const admission = admit(order, (request) => this.#promotedKeys.has(request.key), this.#budget!);
    const removed: number[] = [];
    for (const request of order) {
      const grant = admission.grants.get(request.key)!;
      const before = this.#grants.get(request.key);
      if (before === undefined ? grant.rung !== "full" : before.rung !== grant.rung) gather.regranted.add(request.key);
      const id = this.#keys.get(request.key);
      if (grant.rung === "skipped") {
        if (id !== undefined) removed.push(id);
      } else if (id === undefined) {
        this.#create(request.source, grant.rung, read, gather);
      } else {
        const entry = this.#entries.get(id)!;
        if (entry.rung !== grant.rung) {
          entry.rung = grant.rung;
          dirty.set(id, all());
        }
      }
    }
    // Removed after, so a buffer a removed item shares with a new one is kept.
    for (const id of removed) {
      dirty.delete(id);
      this.#remove(id, gather);
    }
    this.#grants = admission.grants;
    this.#admitted = { requested: admission.requested, granted: admission.granted, degraded: admission.degraded };
    gather.work.itemsRegranted = gather.regranted.size;
  }

  /** Lists and builds a new item of `source`, drawn at `rung`. */
  #create(source: ItemSource, rung: Exclude<Rung, "skipped">, read: Set<number>, gather: Gather): void {
    const id = this.#nextItem++;
    read.add(id);
    if (this.#read(id, source, all(), true, gather, rung)) gather.added.add(id);
  }

  /** Reads the items of `dirty` again, in id order, for what each may have changed. */
  #readDirty(dirty: Map<number, Dirty>, read: Set<number>, gather: Gather): void {
    for (const [id, what] of [...dirty].sort(([a], [b]) => a - b)) {
      const entry = this.#entries.get(id);
      if (entry === undefined) continue;
      read.add(id);
      if (!this.#read(id, entry.item.source, what, false, gather)) this.#remove(id, gather);
    }
  }

  /**
   * Under a budget, brings the requests up to a change record and admits
   * again: every source discovery found, every listed item whose
   * instances, visibility or geometry a change reached, and every withheld
   * one a change reached is weighed again; those gone, or covered by the
   * discovery but not found, are dropped. Then {@link #regrant}, and the
   * gone items removed.
   */
  #admitChanges(found: Found, gone: readonly number[], seen: ReadonlySet<string>, dirty: Map<number, Dirty>, withheld: ReadonlySet<string>, read: Set<number>, gather: Gather): void {
    const weigh = new Map<string, ItemSource>();
    for (const source of found.sources) {
      const key = sourceKey(source);
      weigh.set(key, source);
      const known = this.#keys.get(key);
      if (known !== undefined) dirty.set(known, all());
    }
    for (const [id, what] of dirty) {
      const entry = this.#entries.get(id);
      if (entry !== undefined && (what.instances || what.visibility || what.geometry)) weigh.set(sourceKey(entry.item.source), entry.item.source);
    }
    for (const key of withheld) weigh.set(key, this.#requests.get(key)!.source);
    const drop = (key: string) => {
      this.#requests.delete(key);
      weigh.delete(key);
      this.#order = null;
    };
    for (const id of gone) drop(sourceKey(this.#entries.get(id)!.item.source));
    for (const [key, request] of this.#requests) {
      if (!this.#keys.has(key) && !seen.has(key) && found.scopes.some((scope) => covers(scope, request.source))) drop(key);
    }
    this.#weighAll([...weigh.values()], gather);
    this.#regrant(dirty, read, gather);
    for (const id of gone) {
      dirty.delete(id);
      this.#remove(id, gather);
    }
  }

  /** Brings materials and links up to the items a diff that read no change record listed, and finishes it. */
  #settle(read: Set<number>, gather: Gather, before: number): DrawDiff {
    this.#applyToMaterials({ changedInfoOnly: [], changedProperties: [], resyncedProperties: [] }, [], gather);
    this.#applyToLinks({ changes: null, roots: [], relink: new Set(), reclassify: new Set() }, read, gather);
    return this.#finish(gather, read, before);
  }

  /** The public record of `request`'s grant. */
  #grantOf(request: BudgetRequest, grant: Grant): BudgetGrant {
    return {
      item: grant.rung === "skipped" ? null : (this.#keys.get(request.key) ?? null),
      source: request.source,
      prim: request.prim,
      rung: grant.rung,
      requested: { gpuBytes: request.geometry.gpuBytes + request.instances * INSTANCE_GPU_BYTES, triangles: request.geometry.triangles * request.instances, instances: request.instances },
      granted: grant.granted,
      over: grant.over,
      promoted: grant.promoted,
      order: grant.order,
    };
  }

  /** Whether `path` is one of the scope's roots or beneath one. */
  #inScope(path: string): boolean {
    return this.#scope.roots.some((root) => under(path, root));
  }

  /**
   * Whether `source` may be in scope as discovered: its anchor is, or, for
   * a native prototype's gprim, decided by its instances as it is read.
   */
  #reaches(source: ItemSource): boolean {
    switch (source.kind) {
      case "gprim":
      case "drawMode":
        return this.#inScope(source.path);
      case "pointInstancer":
        return this.#inScope(source.instancer);
      case "prototype":
        return true;
    }
  }

  /** Whether an item of `source` stays in scope: {@link #reaches}, and for a prototype's gprim an instance in scope. */
  #keeps(source: ItemSource): boolean {
    if (source.kind !== "prototype") return this.#reaches(source);
    const first = this.#instanceRoot(source.prim);
    return first !== null && proxies(first, source.prim, this.#instancesOf(first)).some((proxy) => this.#inScope(proxy));
  }

  /** The paths a discovery of `root` covers in scope: `root` when in scope, else the scope's roots beneath it. */
  #clip(root: string): string[] {
    if (this.#inScope(root)) return [root];
    return this.#scope.roots.filter((scoped) => under(scoped, root));
  }

  /** Each native instance's prototype's first instance, by instance. */
  #firsts(): Map<string, string> {
    const firsts = new Map<string, string>();
    for (const prototype of this.#stage.prototypes()) {
      for (const instance of prototype.instances) firsts.set(instance, prototype.instances[0]!);
    }
    return firsts;
  }

  #assertLive(operation: string): void {
    if (this.#disposed) throw new StagehandError("draw_list.disposed", operation, "the draw list was disposed");
  }

  /**
   * Frees every retained mesh and curve plan. Idempotent. Unsubscribe
   * from stage changes first. Later updates and estimates throw
   * `draw_list.disposed`. The caller still owns the stage.
   */
  dispose(): void {
    if (this.#disposed) return;
    this.#disposed = true;
    for (const { buffers } of this.#buffers.values()) {
      buffers.mesh.dispose();
      buffers.curves?.dispose();
    }
    this.#buffers.clear();
    this.#entries.clear();
    this.#hiddenRoots.clear();
    this.#dependencies = new Dependencies();
    this.#uvUsers.clear();
    this.#animated.clear();
    this.#keys.clear();
    this.#meshBuffers.clear();
    this.#shapeBuffers.clear();
    this.#standinBuffers.clear();
    this.#links = new Links();
    this.#cameras.clear();
    this.#lights.clear();
    this.#materials.clear();
    this.#instancers.clear();
    this.#budgetStandins.clear();
    this.#requests.clear();
    this.#grants.clear();
    this.#promotedKeys.clear();
    this.#promoted = [];
    this.#resident = new Map();
    this.#order = null;
    this.#admitted = null;
  }

  [Symbol.dispose](): void {
    this.dispose();
  }

  #apply(
    changes: Pick<Changes, "resynced" | "changedInfoOnly" | "changedProperties" | "resyncedProperties">,
    gather = new Gather(),
    before = this.#stage.transformCache().localComputed,
  ): DrawDiff {
    const stage = this.#stage;
    const dirty = new Map<number, Dirty>();
    const mark = (id: number, what: Dirty) => {
      const at = dirty.get(id);
      if (at === undefined) dirty.set(id, { ...what });
      else merge(at, what);
    };
    const found: Found = { sources: [], scopes: [], cameras: [], lights: new Map(), instancers: new Map(), prims: 0 };
    // A draw mode input changed: which prims beneath it are drawn, or drawn
    // by a stand-in, is discovered again, as for a resync.
    const drawModeRoots = new Set<string>();
    for (const changed of changes.changedProperties) {
      const [prim, name] = split(changed.property);
      if (DRAW_MODE_FIELDS.has(name)) drawModeRoots.add(prim);
    }
    for (const property of changes.resyncedProperties) {
      const dot = property.lastIndexOf(".");
      if (DRAW_MODE_FIELDS.has(property.slice(dot + 1))) drawModeRoots.add(property.slice(0, dot));
    }
    const extra = [...drawModeRoots].filter((prim) => !changes.resynced.some((root) => under(prim, root))).sort();
    gather.work.drawModeRoots = extra.length;
    // Under a budget, the items not listed (skipped, or drawing nothing)
    // that a change reaches: weighed again.
    const withheld = new Set<string>();
    const reachWithheld = (hit: (depends: readonly string[]) => boolean) => {
      for (const [key, request] of this.#requests) if (!this.#keys.has(key) && hit(request.depends)) withheld.add(key);
    };
    const prototypes = new Set<string>();
    const firsts = changes.resynced.length || extra.length ? this.#firsts() : new Map<string, string>();
    for (const root of [...changes.resynced, ...extra]) {
      // Only what is in scope is discovered.
      for (const clipped of this.#clip(root)) this.#discover(clipped, firsts, found);
      for (const [id, entry] of this.#entries) {
        if (entry.depends.some((path) => under(path, root))) {
          mark(id, all());
        } else if (
          (entry.item.material !== null && under(entry.item.material, root)) ||
          entry.item.subsetMaterials.some((path) => path !== null && under(path, root)) ||
          entry.unresolvedTargets?.some((path) => under(path, root))
        ) {
          // Binding targets can change type outside the draw scope. Instance
          // groups are keyed by the resolved material (UsdShadeMaterialBindingAPI::ComputeBoundMaterial).
          mark(id, { ...none(), material: true });
          if (entry.item.source.kind === "prototype") {
            const first = this.#instanceRoot(entry.item.source.prim);
            if (first !== null) prototypes.add(first);
          }
        }
      }
      reachWithheld((depends) => depends.some((path) => under(path, root)));
    }
    const reached: [string, Dirty][] = [];
    // Properties: what each one's name reaches, a prim's run merged. A
    // prim's own information reaches nothing, as `layerstack_stagehand`
    // decides it: what a draw reads of it resyncs it when it changes.
    for (const changed of changes.changedProperties) {
      const [prim, name] = split(changed.property);
      const last = reached.at(-1);
      if (last !== undefined && last[0] === prim) merge(last[1], this.#propertyDirt(name, gather));
      else reached.push([prim, this.#propertyDirt(name, gather)]);
    }
    for (const property of changes.resyncedProperties) {
      const dot = property.lastIndexOf(".");
      reached.push([property.slice(0, dot), this.#propertyDirt(property.slice(dot + 1), gather)]);
    }
    for (const [prim, what] of reached) {
      const kind = this.#kind(stage.prim(prim));
      const instancer = kind.instancer && this.#inScope(prim);
      if (instancer) {
        found.scopes.push({ kind: "instancer", path: prim });
        this.#discoverInstancer(prim, found);
      }
      if (!instancer && !any(what)) continue;
      const subsetOf = kind.subset ? parent(prim) : null;
      if (what.instances || what.visibility || what.geometry || instancer) {
        reachWithheld((depends) => depends.some((path) => under(path, prim)) || (instancer && depends[0] === prim) || (subsetOf !== null && depends[0] === subsetOf));
      }
      const route = (id: number) => {
        const entry = this.#entries.get(id)!;
        const reach = { ...what };
        const source = entry.item.source;
        if (instancer && source.kind === "pointInstancer" && source.instancer === prim) {
          reach.instances = true;
        }
        // Only a stand-in reads its card settings and extent.
        if (source.kind !== "drawMode" && entry.rung !== "standin") reach.standin = false;
        if (!any(reach)) return;
        if (reach.material && source.kind === "prototype") {
          const first = this.#instanceRoot(source.prim);
          if (first !== null) prototypes.add(first);
        }
        mark(id, reach);
      };
      gather.work.dependencyVisits += this.#dependencies.visit(prim, route);
      if (subsetOf !== null) {
        gather.work.dependencyVisits += this.#dependencies.visit(subsetOf, (id) => {
          if (this.#entries.get(id)!.item.prim === subsetOf) route(id);
        });
      }
    }
    for (const first of prototypes) {
      found.scopes.push({ kind: "prototype", first });
      this.#discoverPrototype(first, found, false);
    }
    // What discovery found from an instance, a point instancer or a model
    // above a root is anchored outside: left out.
    found.sources = found.sources.filter((source) => this.#reaches(source));
    for (const path of [...found.instancers.keys()]) if (!this.#inScope(path)) found.instancers.delete(path);
    if (this.#scope.space !== null) {
      found.cameras = [];
      found.lights.clear();
      for (const [path, instancer] of found.instancers) found.instancers.set(path, { ...instancer, lights: [] });
    } else {
      found.cameras = found.cameras.filter((path) => this.#inScope(path));
      for (const [key, light] of [...found.lights]) if (!this.#inScope(light.instance?.instancer ?? light.path)) found.lights.delete(key);
    }
    gather.work.primsTraversed = found.prims;
    gather.work.instancersRederived = found.instancers.size;
    const relink = this.#applyToViews(changes, found, gather);
    // The instancers discovered replace those the discovery covered.
    for (const path of [...this.#instancers.keys()]) {
      const covered = found.scopes.some((scope) => (scope.kind === "resync" ? under(path, scope.root) : scope.kind === "instancer" && scope.path === path));
      if (covered) this.#instancers.delete(path);
    }
    for (const [path, instancer] of found.instancers) this.#instancers.set(path, instancer);
    // New items first, so a buffer a gone item shares with a new one (a
    // renamed prim's shape) is kept rather than freed and made again.
    const seen = new Set(found.sources.map(sourceKey));
    const gone = found.scopes.length === 0 ? [] : [...this.#entries]
      .filter(([, entry]) => !seen.has(sourceKey(entry.item.source)) && found.scopes.some((scope) => covers(scope, entry.item.source)))
      .map(([id]) => id);
    for (const source of found.sources) {
      if (source.kind !== "prototype" || source.material === null || this.#keys.has(sourceKey(source))) continue;
      const materials = gather.groups.get(source.prim) ?? [];
      if (!materials.includes(source.material)) gather.groups.set(source.prim, [...materials, source.material]);
    }
    const read = new Set<number>();
    if (this.#budget !== null) {
      this.#admitChanges(found, gone, seen, dirty, withheld, read, gather);
    } else {
      const added = new Set<string>();
      for (const source of found.sources) {
        const key = sourceKey(source);
        const known = this.#keys.get(key);
        if (known !== undefined) {
          mark(known, all());
        } else if (!added.has(key)) {
          added.add(key);
          this.#create(source, "full", read, gather);
        }
      }
      for (const id of gone) {
        dirty.delete(id);
        this.#remove(id, gather);
      }
    }
    // An item read again entirely may match a link's expression
    // differently: its predicates read the prim's type, schemas, kind and
    // specifier.
    const reclassify = new Set([...dirty].filter(([, what]) => what.instances && what.transform && what.visibility && what.geometry && what.material).map(([id]) => id));
    this.#readDirty(dirty, read, gather);
    const roots = found.scopes.flatMap((scope) => (scope.kind === "resync" ? [scope.root] : []));
    this.#applyToMaterials(changes, roots, gather);
    this.#applyToLinks({ changes, roots, relink, reclassify }, read, gather);
    return this.#finish(gather, read, before);
  }

  /**
   * Brings the materials up to the stage once the items are, as
   * `layerstack_stagehand` does: one no item binds any more is dropped, a
   * newly bound one read, and a held one read again when a shading
   * property of it, or of a prim its network reads, changes.
   */
  #applyToMaterials(changes: Pick<Changes, "changedInfoOnly" | "changedProperties" | "resyncedProperties">, roots: readonly string[], gather: Gather): void {
    const changed = gather.added.size + gather.removed.size + gather.materials.size + gather.shading.added.size > 0;
    if (!changed) {
      if (this.#materials.size === 0) return;
      if (roots.length === 0 &&
          !changes.changedProperties.some((change) => shadingProperty(split(change.property)[1])) &&
          !changes.resyncedProperties.some((path) => shadingProperty(split(path)[1]))) return;
    }
    const bound = new Set<string>(changed ? [] : this.#materials.keys());
    if (changed) for (const entry of this.#entries.values()) {
      if (entry.item.material !== null) bound.add(entry.item.material);
      for (const material of entry.item.subsetMaterials) if (material !== null) bound.add(material);
    }
    for (const path of [...this.#materials.keys()]) {
      if (!bound.has(path)) {
        this.#materials.delete(path);
        gather.shading.removed.add(path);
      }
    }
    for (const path of [...bound].sort()) {
      if (gather.materialsRead.has(path)) continue;
      const held = this.#materials.get(path);
      if (held === undefined || [path, ...held.sources].some((prim) => shadingTouched(changes, roots, prim))) this.#readMaterial(path, gather);
    }
    this.#applyToUvSets(gather);
  }

  /**
   * Plans again the meshes whose items' materials now read other texture
   * coordinate sets besides `st`, listed as rebuilt, as
   * `layerstack_stagehand` does; only when a material or a binding
   * changed, or an item came.
   */
  #applyToUvSets(gather: Gather): void {
    const { added, changed, removed } = gather.shading;
    if (added.size + changed.size + removed.size + gather.materials.size + gather.added.size + gather.removed.size === 0) return;
    const wanted = new Map<number, Set<string>>();
    for (const entry of this.#entries.values()) {
      const retained = this.#buffers.get(entry.item.buffer);
      if (retained === undefined || (retained.input === null && retained.fingerprint === undefined)) continue;
      let names = wanted.get(entry.item.buffer);
      if (names === undefined) wanted.set(entry.item.buffer, (names = new Set()));
      for (const material of [entry.item.material, ...entry.item.subsetMaterials]) {
        const held = material === null ? undefined : this.#materials.get(material);
        for (const name of held === undefined ? [] : uvSetsRead(held.item)) names.add(name);
      }
    }
    const at = this.#time === undefined ? {} : { time: this.#time };
    const planned = new Set<number>();
    for (const [key, set] of wanted) {
      const names = [...set].sort();
      const retained = this.#buffers.get(key)!;
      if (names.join("\n") === retained.uvSets.join("\n")) continue;
      const input = readMesh(this.#stage, retained.buffers.prim, { ...at, uvSets: names });
      if (input === null) continue;
      retained.buffers.mesh.dispose();
      gather.work.triangulations++;
      gather.rebuilt.add(key);
      retained.input = input;
      this.#trackUvs(retained.uvSets, -1);
      this.#trackUvs(names, 1);
      retained.uvSets = names;
      retained.buffers = {
        ...retained.buffers,
        ...this.#meshed(this.#stagehand.buildMesh(input, this.#meshOptions)),
        subsets: (input.subsets ?? []).map((subset) => subset.path ?? ""),
        revision: retained.buffers.revision + 1,
      };
      this.#keepPlan(retained.buffers.prim, key, gather);
      planned.add(key);
    }
    // The sets drawn now might vary where the old ones did not.
    for (const entry of this.#entries.values()) {
      if (planned.has(entry.item.buffer)) {
        entry.varies = { ...entry.varies, geometry: this.#geometryMightVary(entry.item.prim, entry.item.buffer) };
        this.#trackAnimation(entry.item.id, entry.varies);
      }
    }
  }

  /**
   * The texture coordinate sets besides `st` the materials bound to a new
   * mesh item read (its own or its prototype group's, and its
   * `materialBind` subsets'); a material not held yet is read now, once
   * for the diff, so the mesh is planned once with them.
   */
  #uvSetsFor(item: DrawItem, gather: Gather): string[] {
    return this.#textureSets(item.prim, item.source, gather.groups.get(item.prim) ?? [], (material) => {
      if (!this.#materials.has(material) && !gather.materialsRead.has(material)) this.#readMaterial(material, gather);
      const held = this.#materials.get(material);
      return held === undefined ? [] : uvSetsRead(held.item);
    });
  }

  #textureSets(path: string, source: ItemSource, groups: readonly string[], read: (path: string) => readonly string[]): string[] {
    const prim = this.#stage.prim(path);
    const materials = new Set(source.kind === "prototype" ? [source.material, ...groups] : [this.#material(path)]);
    for (const subset of prim?.geomSubsets({ elementType: "face", familyName: "materialBind" }) ?? []) {
      materials.add(this.#material(subset.path));
      subset.indices?.release();
    }
    const names = new Set<string>();
    for (const material of materials) {
      if (material !== null) for (const name of read(material)) names.add(name);
    }
    return [...names].sort();
  }

  /** Whether the geometry `prim` draws into the buffer `key` might differ at another time: its attributes, its face subsets', or a texture coordinate set the buffer draws. */
  /**
   * Frees the module's side of the mesh buffer `key` unless its geometry
   * might vary: its buffers are copied out already, and only a refill
   * ({@link StagehandMesh.refill}) reads the plan. Its input goes too,
   * replaced by a fingerprint that tells a later read of the same input. A static mesh then holds
   * no module memory, so a scene's meshes need not fit in the module's
   * address space together, only one at a time; an edit that changes one
   * builds it again (one triangulation), and keeps the plan if its
   * geometry might vary by then.
   */
  #keepPlan(prim: string, key: number, gather: Gather): void {
    const retained = this.#buffers.get(key)!;
    if (this.#geometryMightVary(prim, key)) {
      delete retained.fingerprint;
      return;
    }
    retained.buffers.mesh.dispose();
    // Nor is its input compared again: its fingerprint stands in for it.
    retained.fingerprint = fingerprint(retained.input);
    retained.input = null;
    gather.work.plansFreed++;
  }

  #geometryMightVary(prim: string, key: number): boolean {
    const retained = this.#buffers.get(key);
    const uvSets = retained?.uvSets ?? [];
    return (
      this.#inputsMightVary([prim], GEOMETRY_INPUTS) ||
      this.#inputsMightVary(retained?.buffers.subsets ?? [], SUBSET_INPUTS) ||
      this.#inputsMightVary([prim], uvSets.flatMap((name) => [`primvars:${name}`, `primvars:${name}:indices`]))
    );
  }

  /** Reads the material at `path` again ({@link readMaterial}) and records whether it changed. */
  #readMaterial(path: string, gather: Gather): void {
    gather.work.materialsRead++;
    gather.materialsRead.add(path);
    const reading = readMaterial(this.#stage, path, this.#time, this.#contexts);
    if (reading === null) {
      if (this.#materials.delete(path)) gather.shading.removed.add(path);
      return;
    }
    const attributes = reading.attributes;
    const varies = attributes.length > 0 && this.#stage.valueSourcesMightBeTimeVarying(attributes).includes(true);
    const old = this.#materials.get(path);
    this.#materials.set(path, { item: reading.item, varies, sources: reading.sources });
    if (old === undefined) gather.shading.added.add(path);
    else if (!sameRecord(old.item, reading.item)) gather.shading.changed.add(path);
  }

  #finish(gather: Gather, read: Set<number>, localBefore: number): DrawDiff {
    for (const id of gather.added) {
      gather.matrices.delete(id);
      gather.visibility.delete(id);
      gather.materials.delete(id);
      gather.rebound.delete(id);
    }
    for (const key of gather.buffersAdded) {
      gather.refilled.delete(key);
      gather.rebuilt.delete(key);
    }
    for (const key of gather.rebuilt) gather.refilled.delete(key);
    // An added or removed item's instances are not listed.
    const skip = (item: number) => gather.added.has(item) || gather.removed.has(item);
    const [camerasAdded, camerasRemoved, camerasChanged] = gather.cameras.finish();
    const [lightsAdded, lightsRemoved, lightsChanged] = gather.lights.finish();
    const [materialsAdded, materialsRemoved, materialsChanged] = gather.shading.finish();
    const live = [...read].filter((id) => this.#entries.has(id));
    gather.work.itemsRead = live.length;
    gather.work.itemsUntouched = this.#entries.size - live.length;
    gather.work.dependencyEdges = this.#dependencies.edges;
    gather.work.localTransforms = this.#stage.transformCache().localComputed - localBefore;
    return {
      added: sorted(gather.added),
      removed: sorted(gather.removed),
      matrices: sorted(gather.matrices),
      visibility: sorted(gather.visibility),
      instancesAdded: sortedInstances(gather.instancesAdded, skip),
      instancesRemoved: sortedInstances(gather.instancesRemoved, skip),
      materials: sorted(gather.materials),
      rebound: sorted(gather.rebound),
      buffersAdded: sorted(gather.buffersAdded),
      refilled: sorted(gather.refilled),
      rebuilt: sorted(gather.rebuilt),
      freed: sorted(gather.freed),
      camerasAdded,
      camerasRemoved,
      camerasChanged,
      lightsAdded,
      lightsRemoved,
      lightsChanged,
      materialsAdded,
      materialsRemoved,
      materialsChanged,
      linksChanged: gather.links,
      budget: this.#budgetChange(gather),
      work: { ...gather.work },
    };
  }

  /** What `gather` changed under the budget: the grants whose rung changed, of items that draw something. */
  #budgetChange(gather: Gather): BudgetChange | null {
    if (this.#budget === null) return null;
    const changed: BudgetGrant[] = [];
    for (const key of gather.regranted) {
      const request = this.#requests.get(key);
      const grant = this.#grants.get(key);
      if (request === undefined || grant === undefined || (request.instances === 0 && grant.rung === "skipped")) continue;
      changed.push(this.#grantOf(request, grant));
    }
    changed.sort((a, b) => a.order - b.order);
    const nothing = { gpuBytes: 0, triangles: 0, instances: 0 };
    return {
      requested: this.#admitted?.requested ?? nothing,
      granted: this.#admitted?.granted ?? nothing,
      degraded: this.#admitted?.degraded ?? 0,
      changed,
    };
  }

  /**
   * What `prim`'s schema makes of it, by `IsA`, as `layerstack_stagehand`
   * classifies a prim: a schema derived from `Mesh` or a shape is drawn
   * as one. Cached by type name and the schema it types the prim by,
   * which the stage's `fallbackPrimTypes` can change for one type name.
   */
  #kind(prim: Prim | null): Kind {
    if (prim === null) return { gprim: null, instancer: false, subset: false, camera: false, light: null };
    const key = `${prim.typeName ?? ""}\u0000${prim.schemaTypeName ?? ""}`;
    let kind = this.#kinds.get(key);
    if (kind === undefined) {
      const mesh = prim.typeName === "Mesh" || prim.isA("Mesh");
      const curves = CURVE_SCHEMAS.some((schema) => prim.typeName === schema || prim.isA(schema));
      const points = prim.typeName === "Points" || prim.isA("Points");
      kind = {
        gprim: mesh ? "mesh" : shapeSchema(prim) !== null ? "shape" : curves ? "curves" : points ? "points" : null,
        instancer: prim.typeName === "PointInstancer" || prim.isA("PointInstancer"),
        subset: prim.typeName === "GeomSubset" || prim.isA("GeomSubset"),
        camera: prim.typeName === "Camera" || prim.isA("Camera"),
        light: lightKind(prim),
      };
      this.#kinds.set(key, kind);
    }
    // A mesh is a light by its applied API schemas, not its type.
    return kind.gprim === "mesh" ? { ...kind, light: lightKind(prim) } : kind;
  }

  /** {@link propertyDirt}, and a texture coordinate set a buffer is drawn with (`primvars:<name>`, its `:indices`) as geometry. */
  #propertyDirt(name: string, gather: Gather): Dirty {
    const dirty = propertyDirt(name);
    if (name.startsWith("primvars:")) {
      const set = name.slice("primvars:".length).replace(/:indices$/, "");
      gather.work.channelLookups++;
      if (this.#uvUsers.has(set)) dirty.geometry = true;
    }
    return dirty;
  }

  #drawn(prim: Prim): boolean {
    return this.#kind(prim).gprim !== null;
  }

  #discover(root: string, firsts: Map<string, string>, found: Found): void {
    const stage = this.#stage;
    // The root may be inside an instance, a point instancer or a model drawn
    // by a stand-in: discover from the outermost one. A point instancer or
    // a stand-in above the scope's root holding it is outside the scope:
    // what is beneath the root is drawn as it is.
    const ceiling = this.#scope.roots.find((scoped) => scoped !== "/" && under(root, scoped)) ?? null;
    let start = root;
    for (let at = parent(root); at !== null; at = parent(at)) {
      const prim = stage.prim(at);
      if (prim === null) continue;
      const outside = ceiling !== null && !under(at, ceiling);
      if (prim.instance || (!outside && (this.#kind(prim).instancer || standinMode(prim, flattenedDrawMode(prim, inheritedDrawMode(stage, at))) !== null))) start = at;
    }
    found.scopes.push({ kind: "resync", root: start });
    const prototypes = new Set<string>();
    // Each prim with the draw mode its parent resolves to.
    const stack: [string, string | null][] = [[start, inheritedDrawMode(stage, start)]];
    while (stack.length > 0) {
      const [path, inherited] = stack.pop()!;
      const prim = stage.prim(path);
      if (prim === null) continue;
      found.prims++;
      if (!prim.active || !prim.defined || prim.abstract) continue;
      const mode = flattenedDrawMode(prim, inherited);
      if (standinMode(prim, mode) !== null) {
        // Its stand-in replaces everything beneath it.
        found.sources.push({ kind: "drawMode", path });
        continue;
      }
      if (this.#kind(prim).instancer) {
        found.scopes.push({ kind: "instancer", path });
        this.#discoverInstancer(path, found);
        continue;
      }
      if (prim.instance) {
        const first = firsts.get(path);
        if (first !== undefined) prototypes.add(first);
        continue;
      }
      const kind = this.#kind(prim);
      if (kind.gprim !== null) found.sources.push({ kind: "gprim", path });
      // A mesh light is a gprim drawn and a light listed.
      if (kind.camera) found.cameras.push(path);
      else if (kind.light !== null) found.lights.set(path, { path, instance: null, kind: kind.light });
      stack.push(...prim.children().reverse().map((child): [string, string | null] => [child, mode]));
    }
    for (const first of prototypes) {
      found.scopes.push({ kind: "prototype", first });
      this.#discoverPrototype(first, found, true);
    }
  }

  /**
   * Brings the cameras and lights up to the stage after `changes`, given
   * what discovery found, as `layerstack_stagehand` does: new ones are
   * added, those a resync covers but did not find removed, and those a
   * change reaches read again (an input it reads, its transform or
   * visibility or one above it, a resync over it).
   */
  #applyToViews(
    changes: Pick<Changes, "resynced" | "changedInfoOnly" | "changedProperties" | "resyncedProperties">,
    found: Found,
    gather: Gather,
  ): Set<string> {
    if (!this.#cameras.size && !this.#lights.size && !found.cameras.length && !found.lights.size) return new Set();
    const roots = found.scopes.flatMap((scope) => (scope.kind === "resync" ? [scope.root] : []));
    const resynced = (path: string) => roots.some((root) => under(path, root));
    // The properties changed on each prim, its own information aside,
    // which reaches nothing.
    const reached: [string, string[]][] = [];
    for (const changed of changes.changedProperties) {
      const [prim, name] = split(changed.property);
      const last = reached.at(-1);
      if (last !== undefined && last[0] === prim) last[1].push(name);
      else reached.push([prim, [name]]);
    }
    for (const property of changes.resyncedProperties) {
      const dot = property.lastIndexOf(".");
      reached.push([property.slice(0, dot), [property.slice(dot + 1)]]);
    }
    const placement = (name: string) => {
      const dirt = propertyDirt(name);
      return dirt.transform || dirt.visibility;
    };
    // A camera or light reads its own inputs, and the transform and
    // visibility of its prim and the prims above it.
    const reaches = (path: string, inputs: readonly string[]) =>
      resynced(path) ||
      reached.some(([prim, names]) =>
        prim === path ? names.some((name) => placement(name) || reads(inputs, name)) : under(path, prim) && names.some(placement),
      );

    const cameras = new Set(found.cameras);
    for (const path of [...this.#cameras.keys()]) {
      if (resynced(path) && !cameras.has(path)) {
        this.#cameras.delete(path);
        gather.cameras.removed.add(path);
      }
    }
    for (const path of this.#cameras.keys()) if (reaches(path, CAMERA_INPUTS)) cameras.add(path);
    for (const path of [...cameras].sort()) this.#readCamera(path, gather);

    // A point instancer's discovery covers the lights it places.
    const instancers = new Set(found.scopes.flatMap((scope) => (scope.kind === "instancer" ? [scope.path] : [])));
    const lights = new Map(found.lights);
    for (const [key, held] of [...this.#lights]) {
      const { path, instance } = held.item;
      if (!lights.has(key) && (resynced(path) || (instance !== null && instancers.has(instance.instancer)))) {
        this.#lights.delete(key);
        gather.lights.removed.add(key);
      }
    }
    for (const [key, held] of this.#lights) {
      const touched = reaches(held.item.path, LIGHT_INPUTS) || held.sources.some((source) => shadingTouched(changes, roots, source));
      if (touched && !lights.has(key)) lights.set(key, { path: held.item.path, instance: held.item.instance, kind: held.item.kind });
    }
    // The light links whose collections a change reached: a light's
    // `collection:lightLink:*` or `collection:shadowLink:*`, both for a
    // resync over it.
    const relink = new Set<string>();
    for (const [key, light] of lights) {
      for (const [kind, prefix] of [
        ["light", "collection:lightLink:"],
        ["shadow", "collection:shadowLink:"],
      ] as const) {
        const reach =
          resynced(light.path) ||
          reached.some(([prim, names]) => prim === light.path && names.some((name) => name.startsWith(prefix)));
        if (reach) relink.add(linkKey(key, kind));
      }
    }
    const placements = new Map<string, Placed | null>();
    for (const [, light] of [...lights].sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0))) this.#readLight(light, placements, gather);
    return relink;
  }

  /**
   * Brings the light links up to the lights and items now listed, as
   * `layerstack_stagehand` does ({@link Links}): new lights' links, and
   * those `pass` names or whose categories read a collection a change
   * reached, computed again; the targets of the items read, added and
   * removed classified or dropped; {@link DrawDiff.linksChanged} listed;
   * the lights whose categories changed updated and listed as changed.
   */
  #applyToLinks(
    pass: {
      changes: Pick<Changes, "changedInfoOnly" | "changedProperties" | "resyncedProperties"> | null;
      roots: readonly string[];
      relink: ReadonlySet<string>;
      reclassify: ReadonlySet<number>;
    },
    read: ReadonlySet<number>,
    gather: Gather,
  ): void {
    const lights = new Map([...this.#lights].map(([key, held]) => [key, held.item.path]));
    const updates = new Map<number, readonly string[]>();
    for (const id of [...read, ...gather.added]) {
      const entry = this.#entries.get(id);
      if (entry !== undefined) updates.set(id, entry.item.linkPaths);
    }
    for (const id of gather.removed) updates.set(id, []);
    const outcome = this.#links.apply(this.#stage, lights, updates, {
      ...pass,
      added: gather.added,
      removed: gather.removed,
      lightsAdded: gather.lights.added,
    });
    gather.work.linksEvaluated += outcome.evaluated;
    gather.work.linksClassified += outcome.classified;
    for (const key of outcome.relinked) {
      const held = this.#lights.get(key);
      if (held === undefined) continue;
      const lit = this.#links.category(key, "light") ?? null;
      const shadowed = this.#links.category(key, "shadow") ?? null;
      if (held.item.lightLink.category === lit && held.item.shadowLink.category === shadowed) continue;
      held.item = Object.freeze({
        ...held.item,
        lightLink: Object.freeze({ ...held.item.lightLink, category: lit }),
        shadowLink: Object.freeze({ ...held.item.shadowLink, category: shadowed }),
      });
      if (!gather.lights.added.has(key)) gather.lights.changed.add(key);
    }
    gather.links = outcome.changes;
  }

  /** Computes the camera at `path` again ({@link Stage.camera}) and records whether it changed. */
  #readCamera(path: string, gather: Gather): void {
    gather.work.camerasRead++;
    const prim = this.#stage.prim(path);
    if (prim === null || !this.#kind(prim).camera) {
      if (this.#cameras.delete(path)) gather.cameras.removed.add(path);
      return;
    }
    let item: CameraItem;
    try {
      item = Object.freeze({ path, camera: this.#stage.camera(path, this.#time === undefined ? {} : { time: this.#time }), error: null });
    } catch (error) {
      if ((error as { code?: string }).code !== "camera.invalid") throw error;
      item = Object.freeze({ path, camera: null, error: (error as Error).message });
    }
    const varies = this.#worldMightVary([path]) || this.#inputsMightVary([path], CAMERA_INPUTS);
    const old = this.#cameras.get(path);
    this.#cameras.set(path, { item, varies, sources: [] });
    if (old === undefined) gather.cameras.added.add(path);
    else if (!sameRecord(old.item, item)) gather.cameras.changed.add(path);
  }

  /**
   * Reads the light `light` again ({@link readLight}) and records whether
   * it changed; drops it when its prim, or the instance placing it, is
   * gone.
   */
  #readLight(light: FoundLight, placements: Map<string, Placed | null>, gather: Gather): void {
    gather.work.lightsRead++;
    const { path, instance, kind } = light;
    const key = lightKey(path, instance);
    const matrix =
      this.#stage.prim(path) === null ? null : instance === null ? this.#world([path]) : this.#placedMatrix(path, instance, placements);
    if (matrix === null) {
      if (this.#lights.delete(key)) gather.lights.removed.add(key);
      return;
    }
    const at = this.#time === undefined ? {} : { time: this.#time };
    const visibility = this.#stage.visibilities(instance === null ? [path] : [path, instance.instancer], at);
    const hidden = visibility.includes("invisible");
    const sources: string[] = [];
    let item = readLight(this.#stage, path, kind, this.#time, matrix, hidden, sources, instance);
    // Its categories are the link pass's ({@link DrawList.#applyToLinks}).
    const kept = this.#lights.get(key)?.item;
    if (kept !== undefined) {
      item = Object.freeze({
        ...item,
        lightLink: Object.freeze({ ...item.lightLink, category: kept.lightLink.category }),
        shadowLink: Object.freeze({ ...item.shadowLink, category: kept.shadowLink.category }),
      });
    }
    // A connected input's source might vary as well as its own value; a
    // placed light moves with its instancer's placement.
    const varies =
      this.#worldMightVary([path]) ||
      this.#visibilityMightVary([path]) ||
      this.#inputsMightVary([path], LIGHT_INPUTS) ||
      this.#shadingMightVary(sources) ||
      (instance !== null &&
        (this.#inputsMightVary([instance.instancer], INSTANCER_INPUTS) ||
          this.#visibilityMightVary([instance.instancer]) ||
          this.#worldMightVary([instance.instancer])));
    const old = this.#lights.get(key);
    this.#lights.set(key, { item, varies, sources });
    if (old === undefined) gather.lights.added.add(key);
    else if (!sameRecord(old.item, item)) gather.lights.changed.add(key);
  }

  /**
   * The world matrix of the light at `path` placed by `instance`, as
   * `layerstack_stagehand` places it: its transform relative to its
   * prototype, the instance's (the prototype's own transform included,
   * masked instances left out), then the instancer's world transform;
   * `null` when the instance is masked or gone, or not of a prototype
   * holding the light.
   */
  #placedMatrix(path: string, instance: LightInstance, placements: Map<string, Placed | null>): Float64Array | null {
    const placed = this.#placed(instance.instancer, placements);
    const found = placed?.instances.get(instanceKey(instance));
    const prototype = found === undefined ? undefined : placed!.prototypes[found[0]];
    if (found === undefined || prototype === undefined || !under(path, prototype)) return null;
    const world = this.#world([instance.instancer]);
    const out = new Float64Array(16);
    if (path === prototype) {
      multiply(found[1], world, out, 0);
      return out;
    }
    const both = this.#world([path, prototype]);
    const inner = new Float64Array(16);
    multiply(both.subarray(0, 16), inverseAffine(both.subarray(16, 32)), inner, 0);
    const scratch = new Float64Array(16);
    multiply(inner, found[1], scratch, 0);
    multiply(scratch, world, out, 0);
    return out;
  }

  /**
   * The point instancer `instancer`'s prototypes and unmasked instances at
   * the list's time, once per diff in `placements`; `null` when it is not
   * one, or its arrays place nothing.
   */
  #placed(instancer: string, placements: Map<string, Placed | null>): Placed | null {
    let placed = placements.get(instancer);
    if (placed !== undefined) return placed;
    placed = null;
    try {
      const read = this.#stage.pointInstances(instancer, this.#time === undefined ? {} : { time: this.#time });
      const instances = new Map<string, [number, Float64Array, LightInstance]>();
      placedInstances(this.#stage, instancer, read, this.#time).forEach((placed, i) =>
        instances.set(instanceKey(placed), [read.prototypeIndices[i]!, read.matrices.subarray(16 * i, 16 * i + 16), placed]),
      );
      placed = { prototypes: read.prototypes, instances };
    } catch (error) {
      if (!String((error as { code?: string }).code).startsWith("instancer.") && (error as { code?: string }).code !== "prim.not_found") throw error;
    }
    placements.set(instancer, placed);
    return placed;
  }

  /** Adds to `into` each light of `lights` (inside `instancer`'s prototypes) once per unmasked instance of its prototype. */
  #placeLights(
    instancer: string,
    lights: readonly [number, string, LightKind][],
    placements: Map<string, Placed | null>,
    into: Map<string, FoundLight>,
  ): void {
    for (const [prototype, , instance] of this.#placed(instancer, placements)?.instances.values() ?? []) {
      for (const [index, path, kind] of lights) {
        if (index === prototype) into.set(lightKey(path, instance), { path, instance, kind });
      }
    }
  }

  /**
   * Finds a native instancing prototype's items from its first instance;
   * with `views`, its cameras and lights too, once per instance, by their
   * instance proxies' paths, as `layerstack_stagehand` lists them.
   */
  #discoverPrototype(first: string, found: Found, views: boolean): void {
    const stage = this.#stage;
    const roots = this.#instancesOf(first);
    const stack = stage.prim(first)?.children() ?? [];
    while (stack.length > 0) {
      const path = stack.pop()!;
      const prim = stage.prim(path);
      if (prim === null) continue;
      found.prims++;
      if (!prim.active || !prim.defined || prim.abstract) continue;
      if (this.#drawn(prim)) {
        const materials: (string | null)[] = [];
        for (const proxy of proxies(first, path, roots)) {
          const material = this.#material(proxy);
          if (!materials.includes(material)) materials.push(material);
        }
        for (const material of materials) found.sources.push({ kind: "prototype", prim: path, material });
      }
      const kind = this.#kind(prim);
      if (views && (kind.camera || kind.light !== null)) {
        for (const proxy of proxies(first, path, roots)) {
          if (kind.camera) found.cameras.push(proxy);
          else found.lights.set(proxy, { path: proxy, instance: null, kind: kind.light! });
        }
      }
      stack.push(...prim.children());
    }
  }

  /** Finds a point instancer's items, and the lights inside its prototypes once per unmasked instance. */
  #discoverInstancer(instancer: string, found: Found): void {
    const stage = this.#stage;
    const prototypes = stage.relationship(`${instancer}.prototypes`)?.targets() ?? [];
    const lights: [number, string, LightKind][] = [];
    prototypes.forEach((prototype, index) => {
      const stack = [prototype];
      while (stack.length > 0) {
        const path = stack.pop()!;
        const prim = stage.prim(path);
        if (prim === null) continue;
        found.prims++;
        if (!prim.active || !prim.defined) continue;
        if (this.#drawn(prim)) found.sources.push({ kind: "pointInstancer", instancer, index, prim: path });
        const light = this.#kind(prim).light;
        if (light !== null) lights.push([index, path, light]);
        stack.push(...prim.children());
      }
    });
    found.instancers.set(instancer, { lights, varies: this.#inputsMightVary([instancer], INSTANCE_SET_INPUTS) });
    if (lights.length > 0) this.#placeLights(instancer, lights, new Map(), found.lights);
  }

  #instancesOf(first: string): readonly string[] {
    return this.#stage.prototypes().find((prototype) => prototype.instances.includes(first))?.instances ?? [];
  }

  #instanceRoot(path: string): string | null {
    for (let at = parent(path); at !== null; at = parent(at)) {
      if (this.#stage.prim(at)?.instance === true) return at;
    }
    return null;
  }

  #material(path: string): string | null {
    return this.#stage.prim(path)?.boundMaterial({ purpose: "preview" })?.material ?? null;
  }

  /** Whether the gprim at `path` authors `doubleSided` true: a uniform attribute, read at the default time. */
  #doubleSided(path: string): boolean {
    const value = this.#stage.attribute(`${path}.doubleSided`)?.get() ?? null;
    return value?.kind === "scalar" && value.value === true;
  }

  /** Which of `paths` are drawn: visible, of a drawn purpose. */
  #shown(paths: readonly string[]): boolean[] {
    if (paths.length === 0) return [];
    const at = this.#time === undefined ? {} : { time: this.#time };
    const visibility = this.#stage.visibilities(paths, at);
    const purposes = this.#stage.purposeInfos(paths);
    return paths.map(
      (path, i) => this.hiddenBy(path) === null && visibility[i] !== null && visibility[i] !== "invisible" && this.#purposes.has(purposes[i]?.purpose ?? ""),
    );
  }

  #world(paths: readonly string[]): Float64Array {
    if (paths.length === 0) return new Float64Array();
    return this.#stage.worldTransforms(paths, this.#time === undefined ? {} : { time: this.#time });
  }

  /** Whether any of `paths`' world transforms might differ at another time. */
  #worldMightVary(paths: readonly string[]): boolean {
    if (paths.length === 0) return false;
    const at = this.#time === undefined ? {} : { time: this.#time };
    return this.#stage.worldTransformsMightVary(paths, at).includes(true);
  }

  /** Whether any of the attributes `names` of any of `prims` might hold another value at another time. */
  #inputsMightVary(prims: readonly string[], names: readonly string[]): boolean {
    const paths = prims.flatMap((prim) => names.map((name) => `${prim}.${name}`));
    return paths.length > 0 && this.#stage.valueSourcesMightBeTimeVarying(paths).includes(true);
  }

  /** Whether any shading input or output of `prims` might hold another value at another time. */
  #shadingMightVary(prims: readonly string[]): boolean {
    const paths = prims.flatMap((prim) =>
      (this.#stage.prim(prim)?.attributeNames() ?? []).filter(shadingProperty).map((name) => `${prim}.${name}`),
    );
    return paths.length > 0 && this.#stage.valueSourcesMightBeTimeVarying(paths).includes(true);
  }

  /** Whether any of `paths`' computed visibility might differ at another time: its `visibility`, or an ancestor's, might. */
  #visibilityMightVary(paths: readonly string[]): boolean {
    const chain = new Set<string>();
    for (const path of paths) {
      for (let at: string | null = path; at !== null && at !== "/"; at = parent(at)) chain.add(at);
    }
    return this.#inputsMightVary([...chain], ["visibility"]);
  }

  /** Reads item `id` of `source` again for what `what` says may have changed; `false` when it draws nothing any more. */
  #read(id: number, source: ItemSource, what: Dirty, isNew: boolean, gather: Gather, rung: Exclude<Rung, "skipped"> = "full"): boolean {
    const stage = this.#stage;
    const previous = this.#entries.get(id);
    const budgetStandin = (previous?.rung ?? rung) === "standin";
    // A point instancer's stand-in bounds its instances: placed again whenever it is built again.
    if (budgetStandin && source.kind === "pointInstancer" && (what.geometry || what.standin)) what = { ...what, instances: true };
    let box: Float32Array | null | undefined;
    let item: DrawItem = previous?.item ?? {
      id,
      source,
      prim: sourcePath(source),
      buffer: -1,
      matrices: new Float64Array(),
      instances: [],
      ids: null,
      hidden: true,
      material: null,
      subsetMaterials: [],
      doubleSided: false,
      linkPaths: [],
    };
    let depends = previous?.depends ?? [];
    const varies: Varies = { ...(previous?.varies ?? { matrices: false, visibility: false, geometry: false }) };
    if (what.instances || what.transform || what.visibility || isNew) {
      let matrices: Float64Array = new Float64Array();
      let instances: string[] = [];
      let ids: BigInt64Array | null = null;
      let linkPaths: readonly string[];
      varies.matrices = false;
      if (source.kind === "gprim" || source.kind === "drawMode") {
        if (stage.prim(source.path) === null) return false;
        depends = [source.path];
        linkPaths = [source.path];
        varies.visibility = this.#visibilityMightVary([source.path]);
        if (this.#shown([source.path])[0]) {
          gather.work.matricesComputed++;
          matrices = this.#world([source.path]);
          instances = [source.path];
          varies.matrices = this.#worldMightVary([source.path]);
        }
      } else if (source.kind === "prototype") {
        const first = this.#instanceRoot(source.prim);
        if (first === null || stage.prim(source.prim) === null) return false;
        const roots = this.#instancesOf(first);
        if (roots[0] !== first) return false;
        const everyProxy = proxies(first, source.prim, roots);
        const members = everyProxy.filter((proxy) => this.#inScope(proxy) && this.#material(proxy) === source.material);
        if (members.length === 0) return false;
        linkPaths = members;
        const shown = this.#shown(members);
        instances = members.filter((_, i) => shown[i]);
        gather.work.matricesComputed += instances.length;
        matrices = this.#world(instances);
        varies.visibility = this.#visibilityMightVary(members);
        varies.matrices = this.#worldMightVary(instances);
        depends = [...everyProxy, ...roots];
      } else {
        const targets = stage.relationship(`${source.instancer}.prototypes`)?.targets() ?? [];
        const prototype = targets[source.index];
        if (prototype === undefined || !under(source.prim, prototype) || stage.prim(source.prim) === null) return false;
        depends = [source.instancer, prototype, source.prim];
        linkPaths = [source.instancer];
        ids = new BigInt64Array();
        varies.visibility = this.#visibilityMightVary([source.instancer]);
        if (this.#shown([source.instancer])[0]) {
          // The prim's world chain covers its transform relative to the
          // prototype and the instancer's.
          varies.matrices =
            this.#inputsMightVary([source.instancer], INSTANCER_INPUTS) ||
            this.#worldMightVary([source.instancer]) ||
            (source.prim !== prototype && this.#worldMightVary([source.prim]));
          // Arrays that place nothing (none at this time, or of unequal
          // lengths) draw no instance, as `layerstack_stagehand` reads them.
          let placed: Pick<PointInstances, "prototypeIndices" | "matrices" | "ids"> = {
            prototypeIndices: new Int32Array(),
            matrices: new Float64Array(),
            ids: new BigInt64Array(),
          };
          try {
            placed = stage.pointInstances(source.instancer, this.#time === undefined ? {} : { time: this.#time });
          } catch (error) {
            if (!String((error as { code?: string }).code).startsWith("instancer.")) throw error;
          }
          const world = this.#world([source.instancer]);
          // A gprim inside the prototype: its transform relative to the
          // prototype's, which the instance matrices already hold.
          let inner: Float64Array | null = null;
          if (source.prim !== prototype) {
            const both = this.#world([source.prim, prototype]);
            inner = new Float64Array(16);
            multiply(both.subarray(0, 16), inverseAffine(both.subarray(16, 32)), inner, 0);
          }
          const mine: number[] = [];
          placed.prototypeIndices.forEach((index, i) => {
            if (index === source.index) mine.push(i);
          });
          if (budgetStandin) {
            // One box over the prototype's instances, at the instancer.
            box = mine.length === 0 ? null : instancesBox(this.#extentOf(source.prim), inner, placed.matrices, mine);
            matrices = mine.length === 0 ? new Float64Array() : Float64Array.from(world);
            ids = null;
            gather.work.matricesComputed += mine.length === 0 ? 0 : 1;
          } else {
            matrices = new Float64Array(16 * mine.length);
            const scratch = new Float64Array(16);
            mine.forEach((i, k) => {
              const instance = placed.matrices.subarray(16 * i, 16 * i + 16);
              if (inner === null) {
                multiply(instance, world, matrices, 16 * k);
              } else {
                multiply(inner, instance, scratch, 0);
                multiply(scratch, world, matrices, 16 * k);
              }
            });
            ids = BigInt64Array.from(mine.map((i) => placed.ids[i]!));
            gather.work.matricesComputed += mine.length;
          }
        }
      }
      if (this.#scope.space !== null && matrices.length > 0) matrices = this.#rebase(matrices, gather);
      if (!isNew) {
        if (!sameArray(matrices, item.matrices) || !sameArray(ids, item.ids) || instances.join("\n") !== item.instances.join("\n")) {
          gather.matrices.add(id);
        }
        if ((matrices.length === 0) !== item.hidden) gather.visibility.add(id);
        if (!sameArray(ids, item.ids)) {
          const before = new Set(item.ids ?? []);
          const after = new Set(ids ?? []);
          for (const at of after) if (!before.has(at)) gather.instancesAdded.set(`${id}#${at}`, { item: id, id: at });
          for (const at of before) if (!after.has(at)) gather.instancesRemoved.set(`${id}#${at}`, { item: id, id: at });
        }
      }
      item = { ...item, matrices, instances, ids, hidden: matrices.length === 0, linkPaths };
    }
    const standin = source.kind === "drawMode" || budgetStandin;
    if (what.geometry || isNew || (standin && what.standin)) {
      const key = budgetStandin ? this.#budgetStandin(item, box, gather) : standin ? this.#standin(item.prim, gather) : this.#geometry(item, gather);
      if (key === null) {
        if (!isNew) this.#release(item.buffer, gather);
        return false;
      }
      if (key !== item.buffer) {
        if (!isNew) {
          gather.rebound.add(id);
          this.#release(item.buffer, gather);
        }
        this.#buffers.get(key)!.users++;
        item = { ...item, buffer: key };
      }
      varies.geometry = standin ? this.#inputsMightVary([item.prim], budgetStandin ? ["extent"] : [...STANDIN_INPUTS]) : this.#geometryMightVary(item.prim, key);
    }
    let unresolvedTargets: string[] | null = previous?.unresolvedTargets ?? null;
    if (what.material || what.geometry || isNew) {
      unresolvedTargets = null;
      const resolve = (path: string) => {
        const binding = stage.prim(path)?.boundMaterial({ purpose: "preview" });
        if (binding == null) return null;
        if (binding.material === null) (unresolvedTargets ??= []).push(binding.target);
        return binding.material;
      };
      // A stand-in draws its own material, whatever the model binds.
      const material = standin ? null : source.kind === "prototype" ? source.material : resolve(item.prim);
      if (!standin && source.kind === "prototype" && material === null) {
        for (const proxy of item.linkPaths) resolve(proxy);
      }
      const subsets = (this.#buffers.get(item.buffer)?.buffers.subsets ?? []).map(resolve);
      const doubleSided = !standin && this.#doubleSided(item.prim);
      if (!isNew && (material !== item.material || subsets.join("\n") !== item.subsetMaterials.join("\n") || doubleSided !== item.doubleSided)) {
        gather.materials.add(id);
      }
      item = { ...item, material, subsetMaterials: subsets, doubleSided };
    }
    for (const subset of this.#buffers.get(item.buffer)?.buffers.subsets ?? []) {
      if (!depends.includes(subset)) depends = [...depends, subset];
    }
    if (previous === undefined) this.#keys.set(sourceKey(source), id);
    if (previous?.depends !== depends) {
      for (const path of previous?.depends ?? []) this.#dependencies.remove(path, id);
      for (const path of depends) this.#dependencies.add(path, id);
    }
    this.#trackAnimation(id, varies);
    this.#entries.set(id, { item, depends, unresolvedTargets, varies, rung: previous?.rung ?? rung });
    return true;
  }

  /** World matrices `world` in the scope's space: each times the inverse of the space prim's world matrix (once per diff). */
  #rebase(world: Float64Array, gather: Gather): Float64Array {
    if (gather.spaceInverse === null) {
      const space = this.#scope.space!;
      gather.spaceInverse = this.#stage.prim(space) === null ? new Float64Array([1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1]) : inverseAffine(this.#world([space]));
    }
    const out = new Float64Array(world.length);
    for (let at = 0; at < world.length; at += 16) multiply(world.subarray(at, at + 16), gather.spaceInverse, out, at);
    return out;
  }

  /** The buffer `item` draws, read again; `null` when its prim draws nothing. */
  #geometry(item: DrawItem, gather: Gather): number | null {
    const stage = this.#stage;
    const at = this.#time === undefined ? {} : { time: this.#time };
    if (this.#kind(stage.prim(item.prim)).gprim === "mesh") {
      const known = this.#meshBuffers.get(item.prim);
      const uvSets = known === undefined ? this.#uvSetsFor(item, gather) : this.#buffers.get(known)!.uvSets;
      const input = readMesh(stage, item.prim, { ...at, uvSets });
      if (input === null) return null;
      const subsets = (input.subsets ?? []).map((subset) => subset.path ?? "");
      if (known !== undefined) {
        const retained = this.#buffers.get(known)!;
        const old = retained.input;
        const mesh = retained.buffers.mesh;
        if (old === null) {
          // A static mesh: only its input's fingerprint is kept.
          if (retained.fingerprint === fingerprint(input)) {
            gather.work.buffersReused++;
            return known;
          }
        } else if (sameTopology(old, input)) {
          const samePoints = sameArray(old.points, input.points) && sameChannel(old.normals, input.normals);
          const oldUvs = old.uvSets ?? [];
          const newUvs = input.uvSets ?? [];
          const samePrimvars =
            sameChannel(old.st, input.st) &&
            sameChannel(old.displayColor, input.displayColor) &&
            oldUvs.length === newUvs.length &&
            oldUvs.every((set, i) => set.name === newUvs[i]!.name && sameChannel(set.primvar, newUvs[i]!.primvar));
          if (samePoints && samePrimvars) {
            gather.work.buffersReused++;
            retained.input = input;
            return known;
          }
          const stableNormals = canRefillChannel(old.normals, input.normals, mesh.report?.normals === "authored");
          if (stableNormals && (samePrimvars || (
            canRefillChannel(old.displayColor, input.displayColor, mesh.colors !== null)
            && canRefillChannel(old.st, input.st, mesh.st !== null)
            && oldUvs.length === newUvs.length
            && oldUvs.every((set, i) =>
              set.name === newUvs[i]!.name
              && canRefillChannel(set.primvar, newUvs[i]!.primvar, mesh.uvSets.some((drawn) => drawn.name === set.name)),
            )
          ))) {
            try {
              if (samePrimvars) mesh.refill(input.points, input.normals ?? null);
              else mesh.refillFrom(input);
              gather.work.refills++;
              gather.refilled.add(known);
              retained.input = input;
              retained.buffers = { ...retained.buffers, vertices: this.#encode(mesh, retained.buffers.vertices), revision: retained.buffers.revision + 1 };
              return known;
            } catch (error) {
              // A mesh whose plan was freed ({@link #keepPlan}) is built again.
              const code = (error as { code?: string }).code;
              if (code !== "plan.mismatch" && code !== "mesh.disposed") throw error;
            }
          }
        }
        mesh.dispose();
        gather.work.triangulations++;
        gather.rebuilt.add(known);
        retained.input = input;
        retained.buffers = {
          ...retained.buffers,
          ...this.#meshed(this.#stagehand.buildMesh(input, this.#meshOptions)),
          subsets,
          revision: retained.buffers.revision + 1,
        };
        this.#keepPlan(item.prim, known, gather);
        return known;
      }
      gather.work.triangulations++;
      const key = this.#nextBuffer++;
      gather.buffersAdded.add(key);
      this.#buffers.set(key, {
        buffers: { key, prim: item.prim, ...this.#meshed(this.#stagehand.buildMesh(input, this.#meshOptions)), subsets, revision: 0, shape: null, curves: null, points: null, standin: null },
        input,
        uvSets,
        users: 0,
      });
      this.#trackUvs(uvSets, 1);
      this.#keepPlan(item.prim, key, gather);
      this.#meshBuffers.set(item.prim, key);
      return key;
    }
    const gprim = this.#kind(stage.prim(item.prim)).gprim;
    if (gprim === "curves") return this.#curves(item.prim, gather);
    if (gprim === "points") return this.#points(item.prim, gather);
    const shape = readShape(stage, item.prim, at);
    if (shape === null) return null;
    const shapeKey = JSON.stringify(shape);
    const shared = this.#shapeBuffers.get(shapeKey);
    if (shared !== undefined) {
      if (shared === item.buffer) gather.work.buffersReused++;
      return shared;
    }
    gather.work.tessellations++;
    const key = this.#nextBuffer++;
    gather.buffersAdded.add(key);
    this.#buffers.set(key, {
      buffers: { key, prim: item.prim, ...this.#meshed(this.#stagehand.tessellate(shape, this.#tessellation)), subsets: [], revision: 0, shape, curves: null, points: null, standin: null },
      input: null,
      uvSets: [],
      users: 0,
    });
    this.#shapeBuffers.set(shapeKey, key);
    return key;
  }

  /** Curves' buffer: the kept plan refills when the topology holds, a new plan lays them out when not. */
  #curves(prim: string, gather: Gather): number | null {
    const input = readCurves(this.#stage, prim, this.#time === undefined ? {} : { time: this.#time });
    if (input === null) return null;
    const known = this.#meshBuffers.get(prim);
    if (known !== undefined) {
      const retained = this.#buffers.get(known)!;
      const old = retained.curvesInput!;
      const curves = retained.buffers.curves!;
      if (sameCurves(old, input)) {
        gather.work.buffersReused++;
        retained.curvesInput = input;
        return known;
      }
      retained.curvesInput = input;
      if (this.#stagehand.refillCurves(curves, input)) {
        gather.work.refills++;
        gather.work.curvesRefilled++;
        gather.refilled.add(known);
        retained.buffers = { ...retained.buffers, ...this.#meshed(curves.swept), revision: retained.buffers.revision + 1 };
        return known;
      }
      curves.dispose();
      curves.swept.dispose();
      const rebuilt = this.#stagehand.buildCurves(input, this.#curveOptions);
      gather.work.curvesLaidOut++;
      gather.rebuilt.add(known);
      retained.buffers = { ...retained.buffers, curves: rebuilt, ...this.#meshed(rebuilt.swept), revision: retained.buffers.revision + 1 };
      return known;
    }
    const curves = this.#stagehand.buildCurves(input, this.#curveOptions);
    gather.work.curvesLaidOut++;
    const key = this.#nextBuffer++;
    gather.buffersAdded.add(key);
    this.#buffers.set(key, {
      buffers: { key, prim, ...this.#meshed(curves.swept), subsets: [], revision: 0, shape: null, curves, points: null, standin: null },
      input: null,
      curvesInput: input,
      uvSets: [],
      users: 0,
    });
    this.#meshBuffers.set(prim, key);
    return key;
  }

  /** Points' buffer: filled again for new values of as many points, read anew when their count changes. */
  #points(prim: string, gather: Gather): number | null {
    const input = readPointSet(this.#stage, prim, this.#time === undefined ? {} : { time: this.#time });
    if (input === null) return null;
    const filled = fillPoints(input);
    const shape = () =>
      this.#pointStyle === "shapes"
        ? this.#stagehand.pointShape(filled.report.shape, this.#tessellation)
        : this.#stagehand.pointShape("sprites");
    const known = this.#meshBuffers.get(prim);
    if (known !== undefined) {
      const retained = this.#buffers.get(known)!;
      if (samePoints(retained.pointsInput!, input)) {
        gather.work.buffersReused++;
        retained.pointsInput = input;
        return known;
      }
      const previous = retained.buffers.points!;
      retained.pointsInput = input;
      if (
        previous.positions.length === filled.positions.length &&
        previous.report.shape === filled.report.shape &&
        (previous.normals === null) === (filled.normals === null) &&
        (previous.colors === null) === (filled.colors === null) &&
        (previous.opacities === null) === (filled.opacities === null)
      ) {
        gather.work.refills++;
        gather.work.pointsRefilled++;
        gather.refilled.add(known);
        retained.buffers = { ...retained.buffers, points: filled, revision: retained.buffers.revision + 1 };
      } else {
        gather.work.pointsRebuilt++;
        gather.rebuilt.add(known);
        retained.buffers.mesh.dispose();
        retained.buffers = { ...retained.buffers, points: filled, ...this.#meshed(shape()), revision: retained.buffers.revision + 1 };
      }
      return known;
    }
    gather.work.pointsRebuilt++;
    const key = this.#nextBuffer++;
    gather.buffersAdded.add(key);
    this.#buffers.set(key, {
      buffers: { key, prim, ...this.#meshed(shape()), subsets: [], revision: 0, shape: null, curves: null, points: filled, standin: null },
      input: null,
      pointsInput: input,
      uvSets: [],
      users: 0,
    });
    this.#meshBuffers.set(prim, key);
    return key;
  }

  /** The stand-in of the model at `prim`, read again: kept when what it is built from is unchanged, refilled when not; `null` when it is drawn so no more. */
  #standin(prim: string, gather: Gather): number | null {
    const stage = this.#stage;
    const at = stage.prim(prim);
    const mode = at === null ? null : standinMode(at, flattenedDrawMode(at, inheritedDrawMode(stage, prim)));
    if (at === null || mode === null) return null;
    const { input, color, textures } = readStandinInput(stage, at, mode, this.#time);
    gather.work.standinsRead++;
    const known = this.#standinBuffers.get(prim);
    const retained = known === undefined ? undefined : this.#buffers.get(known);
    if (retained !== undefined && retained.buffers.standin !== null && sameStandin(retained.buffers.standin, input, color, textures)) {
      gather.work.buffersReused++;
      return known!;
    }
    const standin: StandinBuffers = Object.freeze({ ...this.#stagehand.drawModeStandin(input), input, color, textures });
    if (retained !== undefined) {
      retained.buffers = { ...retained.buffers, standin, revision: retained.buffers.revision + 1 };
      gather.refilled.add(known!);
      return known!;
    }
    const key = this.#nextBuffer++;
    gather.buffersAdded.add(key);
    const mesh = this.#stagehand.buildMesh({ faceVertexCounts: new Int32Array(), faceVertexIndices: new Int32Array(), points: new Float32Array() });
    this.#buffers.set(key, {
      buffers: { key, prim, ...this.#meshed(mesh), subsets: [], revision: 0, shape: null, curves: null, points: null, standin },
      input: null,
      uvSets: [],
      users: 0,
    });
    this.#standinBuffers.set(prim, key);
    return key;
  }

  /** The extent of the prim at `path` in its own space: its authored `extent` (or `extentsHint`), else its bound; `null` when it has neither. */
  #extentOf(path: string): Float32Array | null {
    const prim = this.#stage.prim(path);
    if (prim === null) return null;
    const extent = standinExtent(prim, this.#time);
    if (extent !== null) return extent;
    try {
      const ranges = this.#stage.untransformedBounds([path], this.#time === undefined ? {} : { time: this.#time }).ranges;
      return ranges[0]! <= ranges[3]! ? Float32Array.from(ranges.subarray(0, 6)) : null;
    } catch {
      return null;
    }
  }

  /**
   * The budget's stand-in for `item`: a `bounds` box, in Hydra's default
   * draw mode color, of its prim's extent ({@link #extentOf}), or of `box`
   * for a point instancer's item (its instances' bound, kept from the last
   * build when `undefined`). Kept while the box is unchanged.
   */
  #budgetStandin(item: DrawItem, box: Float32Array | null | undefined, gather: Gather): number | null {
    if (this.#stage.prim(item.prim) === null) return null;
    const standinKey = sourceKey(item.source);
    const known = this.#budgetStandins.get(standinKey);
    const retained = known === undefined ? undefined : this.#buffers.get(known);
    const extent = item.source.kind !== "pointInstancer" ? this.#extentOf(item.prim) : box !== undefined ? box : (retained?.buffers.standin?.input.extent ?? null);
    const input: StandinInput = Object.freeze({ mode: "bounds", extent, cardGeometry: "cross", textures: Object.freeze(CARD_FACES.map(() => false)), hiddenAxis: null });
    const color = [0.18, 0.18, 0.18] as const;
    const textures = Object.freeze(CARD_FACES.map(() => null));
    gather.work.standinsRead++;
    if (retained !== undefined && retained.buffers.standin !== null && sameStandin(retained.buffers.standin, input, color, textures)) {
      gather.work.buffersReused++;
      return known!;
    }
    const standin: StandinBuffers = Object.freeze({ ...this.#stagehand.drawModeStandin(input), input, color, textures });
    if (retained !== undefined) {
      retained.buffers = { ...retained.buffers, standin, revision: retained.buffers.revision + 1 };
      gather.refilled.add(known!);
      return known!;
    }
    const key = this.#nextBuffer++;
    gather.buffersAdded.add(key);
    const mesh = this.#stagehand.buildMesh({ faceVertexCounts: new Int32Array(), faceVertexIndices: new Int32Array(), points: new Float32Array() });
    this.#buffers.set(key, {
      buffers: { key, prim: item.prim, ...this.#meshed(mesh), subsets: [], revision: 0, shape: null, curves: null, points: null, standin },
      input: null,
      uvSets: [],
      users: 0,
      standinKey,
    });
    this.#budgetStandins.set(standinKey, key);
    return key;
  }

  /** `mesh` with its vertices encoded in the list's format ({@link #encode}). */
  #meshed(mesh: StagehandMesh): { mesh: StagehandMesh; vertices: MeshVertices } {
    return { mesh, vertices: this.#encode(mesh, null) };
  }

  /**
   * `mesh`'s vertices in the list's format; in `compact`, the mesh's own
   * arrays then released, so each buffer is held once. A refill passes the
   * `previous` vertices, whose indices it keeps when they are not released
   * (a refill keeps the topology).
   */
  #encode(mesh: StagehandMesh, previous: MeshVertices | null): MeshVertices {
    if (this.#vertexFormat === "float32") return encodeVertices(mesh, "float32");
    const kept = previous !== null && !previous.released ? previous.indices : null;
    const { positions, normals, st, colors, uvSets } = mesh;
    const vertices = encodeVertices({ positions, normals, st, colors, uvSets, indices: kept === null ? mesh.indices : new Uint32Array() }, "compact");
    mesh.release();
    return kept === null ? vertices : { ...vertices, triangles: previous!.triangles, indices: kept };
  }

  #trackAnimation(id: number, varies: Varies): void {
    if (varies.geometry || varies.matrices || varies.visibility) this.#animated.add(id);
    else this.#animated.delete(id);
  }

  #trackUvs(names: readonly string[], delta: 1 | -1): void {
    for (const name of names) {
      const count = (this.#uvUsers.get(name) ?? 0) + delta;
      if (count === 0) this.#uvUsers.delete(name);
      else this.#uvUsers.set(name, count);
    }
  }

  #release(key: number, gather: Gather): void {
    const retained = this.#buffers.get(key);
    if (retained === undefined) return;
    retained.users = Math.max(0, retained.users - 1);
    if (retained.users > 0) return;
    this.#trackUvs(retained.uvSets, -1);
    this.#buffers.delete(key);
    retained.buffers.mesh.dispose();
    retained.buffers.curves?.dispose();
    if (retained.buffers.shape !== null) this.#shapeBuffers.delete(JSON.stringify(retained.buffers.shape));
    else if (retained.buffers.standin !== null) {
      const prim = retained.buffers.prim;
      if (retained.standinKey !== undefined) this.#budgetStandins.delete(retained.standinKey);
      else if (this.#standinBuffers.get(prim) === key) this.#standinBuffers.delete(prim);
    }
    else this.#meshBuffers.delete(retained.buffers.prim);
    gather.freed.add(key);
    gather.buffersAdded.delete(key);
  }

  #remove(id: number, gather: Gather): void {
    const entry = this.#entries.get(id);
    if (entry === undefined) return;
    for (const path of entry.depends) this.#dependencies.remove(path, id);
    this.#animated.delete(id);
    this.#entries.delete(id);
    this.#keys.delete(sourceKey(entry.item.source));
    this.#release(entry.item.buffer, gather);
    if (!gather.added.delete(id)) gather.removed.add(id);
  }
}

/** The texture coordinate sets besides `st` a material's textures read (their primvar readers' `varname`). */
function uvSetsRead(material: MaterialItem): string[] {
  return material.textures.flatMap((texture) => {
    const name = texture.coordinates.primvar;
    return name === null || name === "st" ? [] : [name];
  });
}

/**
 * The bound, in the instancer's space, of `extent` (a prototype gprim's,
 * placed by `inner` within its prototype) at each of the instances
 * `which` of `placed` (matrices laid out as {@link Stage.pointInstances}
 * gives them); `null` without an extent.
 */
function instancesBox(extent: Float32Array | null, inner: Float64Array | null, placed: Float64Array, which: readonly number[]): Float32Array | null {
  if (extent === null) return null;
  const box = [Infinity, Infinity, Infinity, -Infinity, -Infinity, -Infinity];
  const scratch = new Float64Array(16);
  for (const i of which) {
    let m: ArrayLike<number> = placed.subarray(16 * i, 16 * i + 16);
    if (inner !== null) {
      multiply(inner, m, scratch, 0);
      m = scratch;
    }
    for (let corner = 0; corner < 8; corner++) {
      const x = extent[corner & 1 ? 3 : 0]!;
      const y = extent[corner & 2 ? 4 : 1]!;
      const z = extent[corner & 4 ? 5 : 2]!;
      for (let axis = 0; axis < 3; axis++) {
        const v = x * m[axis]! + y * m[4 + axis]! + z * m[8 + axis]! + m[12 + axis]!;
        if (v < box[axis]!) box[axis] = v;
        if (v > box[3 + axis]!) box[3 + axis] = v;
      }
    }
  }
  return Float32Array.from(box);
}

/** The prim at `path` (under the instance root `first`) in each instance of `roots`. */
function proxies(first: string, path: string, roots: readonly string[]): string[] {
  const relative = path.slice(first.length);
  return roots.map((root) => `${root}${relative}`);
}
