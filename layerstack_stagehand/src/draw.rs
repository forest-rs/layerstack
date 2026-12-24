// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The retained draw list: what a renderer draws from a stage, grouped
//! into instanced draws, kept up to date from change records.

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::string::String;
use alloc::vec::Vec;

use hashbrown::{HashMap, HashSet};
use layerstack::{Changes, PathId, Time};
use layerstack_schemas::assets::AssetReference;
use layerstack_schemas::point_instancer::{InstanceTransform, InstanceTransformOptions};
use layerstack_schemas::usd_geom::{
    Camera, GeomModelApi, GeomModelApiModelCardGeometry, GeomModelApiModelCardVisibility,
    GeomModelApiModelDrawMode, GeomSubsetElementType, Imageable, ImageablePurpose, PointInstancer,
};
use layerstack_schemas::{
    BindingOptions, MaterialPurpose, PrimView, Scene, Visibility, XformCache, is_transform_property,
};

use crate::camera::{CAMERA_INPUTS, CameraItem};
use crate::curves::{CurveBuffers, CurveOptions, CurvesPlan, CurvesReport};
use crate::dependencies::Dependencies;
use crate::draw_mode::{
    CardFace, CardGeometry, DrawMode, Standin, StandinInput, draw_mode_standin,
};
use crate::input::MeshInput;
use crate::light::{
    InstanceId, LIGHT_INPUTS, LightId, LightInstance, LightItem, LightKind, read_light,
};
use crate::links::{LinkCategory, LinkChange, LinkInputs, LinkKind, LinkSet, LinkTarget, Links};
use crate::material::{MaterialItem, TextureFile, read_material, texture_file};
use crate::plan::{MeshBuffers, MeshOptions, MeshPlan};
use crate::points::{PointBuffers, PointsReport, fill_points, point_shape};
use crate::report::MeshReport;
use crate::shapes::{Shape, Tessellation, tessellate};
use crate::stage::{StageMesh, read_shape};
use crate::stage_curves::{StageCurves, StagePoints};

#[cfg(test)]
mod tests;
mod types;

pub use types::*;

/// What a change may have changed of an item.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "one flag per input an item reads"
)]
struct Dirty {
    instances: bool,
    transform: bool,
    visibility: bool,
    geometry: bool,
    material: bool,
    /// A draw mode stand-in's inputs: its extent and card settings.
    standin: bool,
}

impl Dirty {
    const ALL: Self = Self {
        instances: true,
        transform: true,
        visibility: true,
        geometry: true,
        material: true,
        standin: true,
    };

    fn merge(&mut self, other: Self) {
        self.instances |= other.instances;
        self.transform |= other.transform;
        self.visibility |= other.visibility;
        self.geometry |= other.geometry;
        self.material |= other.material;
        self.standin |= other.standin;
    }

    fn any(self) -> bool {
        self.instances
            || self.transform
            || self.visibility
            || self.geometry
            || self.material
            || self.standin
    }
}

/// Whether a camera or light reading `inputs` reads its own property
/// `name`: one of them, `treatAsPoint`, `treatAsLine`, `poleAxis`, or a
/// property of its link collections.
fn reads(inputs: &[&str], name: &str) -> bool {
    inputs.contains(&name)
        || matches!(name, "treatAsPoint" | "treatAsLine" | "poleAxis")
        || name.starts_with("collection:lightLink:")
        || name.starts_with("collection:shadowLink:")
}

/// What a property's change may change of the items under its prim.
fn property_dirt(name: &str) -> Dirty {
    let mut dirty = Dirty::default();
    if is_transform_property(name) {
        dirty.transform = true;
    } else if name == "visibility"
        || name == "purpose"
        || (name.ends_with("Visibility") && !name.starts_with("model:"))
    {
        dirty.visibility = true;
    } else if name.starts_with("material:binding") || name == "doubleSided" {
        // A renderer draws one side or both through the item's material.
        dirty.material = true;
    } else if GEOMETRY_INPUTS.contains(&name) || SUBSET_INPUTS.contains(&name) {
        dirty.geometry = true;
        // An override can split or reunite native draw groups.
        dirty.material = matches!(name, "primvars:displayColor" | "primvars:displayOpacity");
    }
    if STANDIN_INPUTS.contains(&name) {
        dirty.standin = true;
    }
    dirty
}

/// The attributes a draw mode stand-in is built from besides its draw
/// mode: its extent and card settings. `model:cardVisibility` is inherited
/// as `model:drawMode` is, so it reaches the stand-ins beneath its prim.
/// OpenUSD 26.11: `UsdImaging_DrawModeStandin`'s `ProcessDirtyLocators`.
const STANDIN_INPUTS: &[&str] = &[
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
];

/// The fields whose change may change which prims beneath their prim are
/// drawn by a stand-in: its draw mode, whether it applies it, its kind
/// (a component applies it unless `model:applyDrawMode` says otherwise)
/// and its applied schemas (only a prim with `GeomModelAPI` has one).
/// OpenUSD 26.11: `UsdImagingDrawModeSceneIndex::_PrimsDirtied`.
const DRAW_MODE_FIELDS: &[&str] = &[
    "model:drawMode",
    "model:applyDrawMode",
    "kind",
    "apiSchemas",
];

/// The attributes a mesh's or a shape's buffer is read from: points,
/// normals, topology, the drawn primvars and their indices, and a shape's
/// size attributes.
const GEOMETRY_INPUTS: &[&str] = &[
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

/// A `GeomSubset`'s attributes, read by its mesh.
const SUBSET_INPUTS: &[&str] = &["indices", "elementType", "familyName"];

/// The attributes a `PointInstancer` places its instances from
/// (`UsdGeomPointInstancer::ComputeInstanceTransformsAtTime`).
const INSTANCER_INPUTS: &[&str] = &[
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

/// The attributes that decide which instances a point instancer places,
/// and of which prototype: its `protoIndices` and `ids`, its `positions`
/// (`ComputeInstanceTransformsAtTime` places none when their count is not
/// `protoIndices`'), and its `invisibleIds` (`ComputeMaskAtTime`). Its
/// `prototypes` are a relationship and its `inactiveIds` prim metadata
/// (an `int64` list op, read with `GetMetadata`): neither has time
/// samples, so only a change record changes them.
/// OpenUSD: `pxr/usd/usdGeom/pointInstancer.cpp`,
/// `_ComputePointInstancerAttributesPreamble`.
const INSTANCE_SET_INPUTS: &[&str] = &["protoIndices", "ids", "positions", "invisibleIds"];

/// Whether any of the prim's attributes `names` might hold another value
/// at another time, the default time included: time samples (even one), a
/// spline or value clips supply it, or clip metadata not loaded yet leaves
/// it unknown, which counts as varying.
/// OpenUSD: `UsdAttributeQuery::ValueSourceMightBeTimeVarying`.
fn inputs_might_vary(scene: &Scene<'_>, path: PathId, names: &[&str]) -> bool {
    scene.stage().prim(path, scene.store()).is_some_and(|prim| {
        names.iter().any(|name| {
            prim.attribute(*name)
                .is_some_and(layerstack::Attribute::value_source_might_be_time_varying)
        })
    })
}

/// Whether a property name is a shading port or a shader's identity:
/// what a material or a connected light input reads of a shading prim.
fn shading_property(name: &str) -> bool {
    name.starts_with("inputs:") || name.starts_with("outputs:") || name.starts_with("info:")
}

/// Whether `changes` reach the shading properties of the prim at `prim`:
/// a resync over it (one of `roots`), or a shading property of it changed
/// or resynced.
fn shading_touched(scene: &Scene<'_>, changes: &Changes, roots: &[PathId], prim: PathId) -> bool {
    let (paths, tokens) = (scene.store().paths(), scene.store().tokens());
    roots.iter().any(|&root| under(scene, prim, root))
        || changes
            .properties_of(prim, paths, tokens)
            .iter()
            .any(|changed| shading_property(tokens.resolve(changed.property.property())))
        || changes.resynced_properties.iter().any(|property| {
            property.prim_path() == prim && shading_property(tokens.resolve(property.property()))
        })
}

/// Whether any shading input or output of the prim might hold another
/// value at another time.
fn shading_might_vary(scene: &Scene<'_>, path: PathId) -> bool {
    scene.stage().prim(path, scene.store()).is_some_and(|prim| {
        prim.property_names().into_iter().any(|name| {
            shading_property(name)
                && prim
                    .attribute(name)
                    .is_some_and(layerstack::Attribute::value_source_might_be_time_varying)
        })
    })
}

/// Whether the prim's computed visibility might differ at another time:
/// its `visibility` or an ancestor's might. `purpose` is uniform.
fn visibility_might_vary(scene: &Scene<'_>, path: PathId) -> bool {
    let mut at = Some(path);
    while let Some(current) = at {
        if inputs_might_vary(scene, current, &["visibility"]) {
            return true;
        }
        at = parent(scene, current);
    }
    false
}

/// What of an item might differ at another time, as last read: what
/// [`DrawList::set_time`] reads again.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Varies {
    /// Its matrices: a drawn instance's world transform, or an instancer's
    /// placement.
    matrices: bool,
    /// Whether it, or any instance, is shown.
    visibility: bool,
    /// Its buffer's inputs.
    geometry: bool,
}

/// The drawn gprim types: a mesh, an implicit shape, curves or points.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Gprim {
    Mesh,
    Shape,
    Curves,
    Points,
}

fn gprim(scene: &Scene<'_>, path: PathId) -> Option<Gprim> {
    if scene.is_a(path, "Mesh") {
        return Some(Gprim::Mesh);
    }
    if ["BasisCurves", "NurbsCurves", "HermiteCurves"]
        .iter()
        .any(|schema| scene.is_a(path, schema))
    {
        return Some(Gprim::Curves);
    }
    if scene.is_a(path, "Points") {
        return Some(Gprim::Points);
    }
    [
        "Cube",
        "Sphere",
        "Cylinder",
        "Cone",
        "Capsule",
        "Plane",
        "Cylinder_1",
        "Capsule_1",
    ]
    .iter()
    .any(|schema| scene.is_a(path, schema))
    .then_some(Gprim::Shape)
}

/// A shape's bits, for sharing one tessellation between equal shapes.
type ShapeKey = (u8, [u32; 4], u8);

fn shape_key(shape: &Shape) -> ShapeKey {
    use crate::shapes::Axis;
    let axis = |axis: Axis| match axis {
        Axis::X => 0,
        Axis::Y => 1,
        Axis::Z => 2,
    };
    let bits = |values: [f32; 4]| values.map(f32::to_bits);
    match *shape {
        Shape::Cube { size } => (0, bits([size, 0.0, 0.0, 0.0]), 2),
        Shape::Sphere { radius } => (1, bits([radius, 0.0, 0.0, 0.0]), 2),
        Shape::Cylinder {
            radius,
            height,
            axis: a,
        } => (2, bits([radius, height, 0.0, 0.0]), axis(a)),
        Shape::Cone {
            radius,
            height,
            axis: a,
        } => (3, bits([radius, height, 0.0, 0.0]), axis(a)),
        Shape::Capsule {
            radius,
            height,
            axis: a,
        } => (4, bits([radius, height, 0.0, 0.0]), axis(a)),
        Shape::Plane {
            width,
            length,
            axis: a,
        } => (5, bits([width, length, 0.0, 0.0]), axis(a)),
        Shape::Cylinder1 {
            radius_top,
            radius_bottom,
            height,
            axis: a,
        } => (6, bits([radius_top, radius_bottom, height, 0.0]), axis(a)),
        Shape::Capsule1 {
            radius_top,
            radius_bottom,
            height,
            axis: a,
        } => (7, bits([radius_top, radius_bottom, height, 0.0]), axis(a)),
    }
}

/// An item and what the list keeps to refresh it.
#[derive(Clone, Debug)]
struct Entry {
    item: DrawItem,
    /// Every path whose change reaches the item: its instances (all of
    /// them, hidden ones included), its prim, and an instancer's
    /// prototype prims.
    depends: Vec<PathId>,
    /// What of it might differ at another time.
    varies: Varies,
}

/// A light inside a point instancer's prototype: the prototype's index in
/// its `prototypes`, the light's path and kind.
type PrototypeLight = (usize, PathId, LightKind);

/// A point instancer as last discovered: the lights inside its prototypes,
/// and whether which instances it places might differ at another time.
#[derive(Clone, Debug)]
struct Instancer {
    /// Each light inside a prototype: the prototype's index, its path and
    /// kind.
    lights: Vec<PrototypeLight>,
    /// Whether an attribute of [`INSTANCE_SET_INPUTS`] might vary: then
    /// [`DrawList::set_time`] derives its placed lights again.
    varies: bool,
}

/// The items and buffers a renderer draws from a stage, retained and kept
/// up to date from change records.
///
/// - **Items** ([`DrawItem`]) are instanced draws: a gprim outside any
///   instance is one item drawn once; the gprims of a native instancing
///   prototype are one item each, drawn at every instance's world matrix;
///   each prototype of a `PointInstancer` (and each gprim inside one) is
///   one item, drawn at every unmasked instance. Hidden items (invisible,
///   of a purpose not drawn, or with every instance masked) stay listed
///   with no matrices, their buffers kept for when they are shown again.
/// - **Buffers** ([`DrawBuffers`]) are owned by the list and lent out by
///   [`Self::buffers`]. A mesh has one buffer, planned once
///   ([`MeshPlan`]) and filled again when its points or primvar values
///   change; equal implicit shapes share one tessellation. A buffer lives
///   while an item draws it and is freed, and listed in
///   [`DrawDiff::freed`], in the diff that drops its last item.
/// - **Diffs** ([`DrawDiff`]): [`Self::refresh`] reads the whole stage;
///   [`Self::apply_changes`] reads only what a change record reaches;
///   [`Self::set_time`] reads at the new time only the items whose
///   inputs might vary with time, and rebuilds nothing that did not
///   change. Each lists what changed and counts the work ([`DrawWork`]).
///
/// What a change record reaches (`layerstack::Changes`, OpenUSD's
/// `UsdNotice::ObjectsChanged`):
///
/// - a resynced path: every item under it is read again, and items are
///   discovered under it or dropped;
/// - a property changed info-only, or resynced: by property name,
///   `xformOp:*` and `xformOpOrder` recompute the matrices of the items
///   under the prim; `visibility`, `purpose` and
///   the purpose visibilities their visibility; `material:binding*` their
///   materials; `points`, `normals`, the topology, the drawn primvars
///   (`primvars:normals`, `primvars:st`, `primvars:displayColor`, and the
///   texture coordinate sets the items' materials read), a
///   shape's size attributes and a `GeomSubset`'s `indices` the geometry
///   of the items they belong to (a refill when the plan still fits, a new
///   plan when not). A point instancer's properties recompute its items'
///   instances. Other properties draw nothing and are ignored;
/// - a prim's own information changed info-only
///   (`layerstack::Changes::changed_info_only`): nothing is read. The prim
///   fields a draw list reads (`typeName`, `active`, `instanceable`,
///   `kind`, `apiSchemas`, variant selections and arcs) resync the prim
///   when they change; a prim listed with no field changed its spec stack
///   (an inert spec came or went, or a layer was read again), which
///   changes no value, the properties it changed being listed on their
///   own; and the rest compose nothing a draw reads (`documentation`,
///   `customData`, `hidden`). The pseudo-root's own fields are the stage's
///   metadata (`metersPerUnit`, `upAxis`, the start and end time codes, or
///   a sublayer's `subLayers`): no buffer, matrix, camera, light or
///   material reads them; the time codes bound what a caller animates, and
///   `metersPerUnit` and `upAxis` scale and orient a whole scene for a
///   renderer (a `DomeLight_1`'s `poleAxis = "scene"` follows `upAxis`),
///   which reads them off the stage again when the pseudo-root changes.
///
/// Cameras ([`CameraItem`]) and lights ([`LightItem`]) are listed beside
/// the items, by path (an instance proxy's inside a native instance, one
/// per instance) and, for a light a point instancer places, by instance
/// ([`LightId`]), and diffed by [`DrawDiff::cameras_changed`] and
/// [`DrawDiff::lights_changed`]: a change of an input it reads, of its
/// transform or visibility or one above it, or a resync over it, reads it
/// again; other properties of its prim (a lamp's `aim`) do not. Moving
/// one native instance reads its own lights and cameras again; a change of
/// a point instancer reads the lights it places. A light input connected
/// elsewhere is read again when a shading property of a prim its
/// connections reach changes.
///
/// Materials ([`MaterialItem`]) are held for the materials the items bind,
/// by path, and diffed by [`DrawDiff::materials_added`],
/// [`DrawDiff::materials_removed`] and [`DrawDiff::materials_changed`]: a
/// material is read when an item comes to bind it, and again when a
/// shading property (`inputs:*`, `outputs:*`, `info:*`) of it or of a
/// shader or node graph its network reads changes, or a resync covers one;
/// [`DrawWork::materials_read`] counts the reads. A time change reads only
/// those an input of which might vary.
///
/// Binding answers follow collection edits, forwarded relationships and
/// changes to previously unresolved material targets via [`crate::BindingIndex`].
/// Native instances share geometry when they read the same inherited
/// display channels. Each item's instance paths can also be queried
/// individually with [`crate::PrimvarIndex`].
#[derive(Debug)]
pub struct DrawList {
    options: DrawOptions,
    xforms: XformCache,
    entries: BTreeMap<ItemId, Entry>,
    dependencies: Dependencies<ItemId>,
    bindings: crate::BindingIndex,
    hidden_roots: BTreeSet<PathId>,
    /// Mesh buffers requesting each named UV, even when the data is missing.
    uv_users: HashMap<String, usize>,
    animated: BTreeSet<ItemId>,
    keys: HashMap<ItemSource, ItemId>,
    buffers: BTreeMap<BufferKey, DrawBuffers>,
    mesh_buffers: HashMap<PathId, BufferKey>,
    shape_buffers: HashMap<ShapeKey, BufferKey>,
    /// Each draw mode stand-in's buffer, by model.
    standin_buffers: HashMap<PathId, BufferKey>,
    cameras: BTreeMap<PathId, Held<CameraItem>>,
    lights: BTreeMap<LightId, Held<LightItem>>,
    materials: BTreeMap<PathId, Held<MaterialItem>>,
    /// The point instancers discovered, by path.
    instancers: BTreeMap<PathId, Instancer>,
    /// The lights' link categories and their members.
    links: Links,
    next_item: u32,
    next_buffer: u32,
}

/// A camera, a light or a material, whether what it reads might differ at
/// another time, and the other prims it reads (a light's connection
/// sources, a material's shaders and node graphs), as last read.
#[derive(Clone, Debug)]
struct Held<T> {
    item: T,
    varies: bool,
    sources: Vec<PathId>,
}

/// The diff being gathered, as sets.
#[derive(Default)]
struct Gather {
    binding_pass: crate::bindings::BindingPass,
    released: Vec<PathId>,
    added: BTreeSet<ItemId>,
    removed: BTreeSet<ItemId>,
    matrices: BTreeSet<ItemId>,
    visibility: BTreeSet<ItemId>,
    instances_added: BTreeSet<ItemInstance>,
    instances_removed: BTreeSet<ItemInstance>,
    materials: BTreeSet<ItemId>,
    rebound: BTreeSet<ItemId>,
    buffers_added: BTreeSet<BufferKey>,
    refilled: BTreeSet<BufferKey>,
    rebuilt: BTreeSet<BufferKey>,
    freed: BTreeSet<BufferKey>,
    cameras: Changed<PathId>,
    lights: Changed<LightId>,
    shading: Changed<PathId>,
    /// Materials read in this diff, so none is read twice.
    materials_read: BTreeSet<PathId>,
    /// The materials the native instancing prototype groups this diff
    /// adds bind, by gprim: a new mesh buffer is planned once with the
    /// sets all of its groups read.
    groups: HashMap<PathId, Vec<PathId>>,
    /// Proxies by draw group, computed once during discovery. Transform
    /// and visibility updates reuse the item's retained link paths.
    members: HashMap<ItemSource, (PathId, Vec<PathId>)>,
    links: Vec<LinkChange>,
    work: DrawWork,
    visibility_pass: crate::visibility::VisibilityPass,
}

/// Cameras, lights or materials added, removed and changed in the diff
/// being gathered.
struct Changed<K> {
    added: BTreeSet<K>,
    removed: BTreeSet<K>,
    changed: BTreeSet<K>,
}

impl<K> Default for Changed<K> {
    fn default() -> Self {
        Self {
            added: BTreeSet::new(),
            removed: BTreeSet::new(),
            changed: BTreeSet::new(),
        }
    }
}

impl<K: Ord + Copy> Changed<K> {
    fn finish(mut self) -> [Vec<K>; 3] {
        for path in &self.added {
            self.changed.remove(path);
        }
        [self.added, self.removed, self.changed].map(|set| set.into_iter().collect())
    }
}

impl Gather {
    fn finish(
        mut self,
        local_before: usize,
        list: &mut DrawList,
        read: &HashSet<ItemId>,
        scene: &Scene<'_>,
    ) -> DrawDiff {
        // A proxy may move between existing groups in either read order.
        for path in self.released {
            if !list.dependencies.has_reader(path) {
                list.bindings.unwatch(scene, path);
            }
        }
        self.work.binding_evaluations += count(self.binding_pass.evaluated);
        // An added item is only added; a buffer added in this diff is not
        // also refilled or rebuilt.
        for id in &self.added {
            self.matrices.remove(id);
            self.visibility.remove(id);
            self.materials.remove(id);
            self.rebound.remove(id);
        }
        // An added or removed item's instances are not listed.
        let listed = |instance: &ItemInstance| {
            !self.added.contains(&instance.item) && !self.removed.contains(&instance.item)
        };
        self.instances_added.retain(listed);
        self.instances_removed.retain(listed);
        for key in &self.buffers_added {
            self.refilled.remove(key);
            self.rebuilt.remove(key);
        }
        for key in &self.rebuilt {
            self.refilled.remove(key);
        }
        self.work.local_transforms = count(
            list.xforms
                .stats()
                .local_computed
                .saturating_sub(local_before),
        );
        self.work.visibility_reads = count(self.visibility_pass.reads);
        self.work.items_read = count(read.len());
        // Both edit and time updates discard reads of items since removed.
        self.work.items_untouched = count(list.entries.len() - read.len());
        self.work.dependency_edges = count(list.dependencies.len());
        let [cameras_added, cameras_removed, cameras_changed] = self.cameras.finish();
        let [lights_added, lights_removed, lights_changed] = self.lights.finish();
        let [materials_added, materials_removed, materials_changed] = self.shading.finish();
        DrawDiff {
            added: self.added.into_iter().collect(),
            removed: self.removed.into_iter().collect(),
            matrices: self.matrices.into_iter().collect(),
            visibility: self.visibility.into_iter().collect(),
            instances_added: self.instances_added.into_iter().collect(),
            instances_removed: self.instances_removed.into_iter().collect(),
            materials: self.materials.into_iter().collect(),
            rebound: self.rebound.into_iter().collect(),
            buffers_added: self.buffers_added.into_iter().collect(),
            refilled: self.refilled.into_iter().collect(),
            rebuilt: self.rebuilt.into_iter().collect(),
            freed: self.freed.into_iter().collect(),
            cameras_added,
            cameras_removed,
            cameras_changed,
            lights_added,
            lights_removed,
            lights_changed,
            materials_added,
            materials_removed,
            materials_changed,
            links_changed: self.links,
            work: self.work,
        }
    }
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "work counts saturate at `u32::MAX`"
)]
pub(crate) fn count(n: usize) -> u32 {
    n.min(u32::MAX as usize) as u32
}

/// What discovery covered and found: the items' sources, and the scopes
/// whose known items it would have found.
#[derive(Default)]
struct Found {
    sources: Vec<ItemSource>,
    scopes: Vec<Scope>,
    cameras: Vec<PathId>,
    lights: Vec<(LightId, LightKind)>,
    instancers: Vec<(PathId, Instancer)>,
    prims: u32,
}

/// What a diff hands the link pass besides the list's state.
struct LinkPass<'a> {
    changes: Option<&'a Changes>,
    roots: &'a [PathId],
    relink: BTreeSet<(LightId, LinkKind)>,
    reclassify: BTreeSet<ItemId>,
}

/// What one discovery covers.
#[derive(Clone, Copy, Debug)]
enum Scope {
    /// Everything under a path, prototypes and instancers reached
    /// included as their own scopes.
    Resync(PathId),
    /// A native instancing prototype's items, by its first instance.
    Prototype(PathId),
    /// A point instancer's items.
    Instancer(PathId),
}

impl Scope {
    fn covers(self, scene: &Scene<'_>, source: &ItemSource) -> bool {
        match (self, *source) {
            (Self::Resync(root), ItemSource::Gprim { path } | ItemSource::DrawMode { path }) => {
                under(scene, path, root)
            }
            (Self::Resync(root), ItemSource::PointInstancer { instancer, .. }) => {
                under(scene, instancer, root)
            }
            // A prototype whose first instance is gone is under the resync.
            (Self::Resync(root), ItemSource::Prototype { prim, .. }) => under(scene, prim, root),
            (Self::Prototype(root), ItemSource::Prototype { prim, .. }) => {
                let prototype = |root| {
                    scene
                        .stage()
                        .prim(root, scene.store())
                        .and_then(layerstack::Prim::prototype)
                };
                instance_root(scene, prim)
                    .and_then(prototype)
                    .is_some_and(|id| Some(id) == prototype(root))
            }
            (Self::Instancer(at), ItemSource::PointInstancer { instancer, .. }) => at == instancer,
            _ => false,
        }
    }
}

fn remember_uvs(users: &mut HashMap<String, usize>, names: &[String]) {
    for name in names {
        *users.entry(name.clone()).or_default() += 1;
    }
}

fn forget_uvs(users: &mut HashMap<String, usize>, names: &[String]) {
    for name in names {
        let count = users.get_mut(name).expect("registered UV set");
        *count -= 1;
        if *count == 0 {
            users.remove(name);
        }
    }
}

fn track_animation(animated: &mut BTreeSet<ItemId>, id: ItemId, v: Varies) {
    if v.geometry || v.matrices || v.visibility {
        animated.insert(id);
    } else {
        animated.remove(&id);
    }
}

impl DrawList {
    /// An empty list reading the stage as `options` says; fill it with
    /// [`Self::refresh`].
    #[must_use]
    pub fn new(options: DrawOptions) -> Self {
        Self {
            xforms: XformCache::new(options.time),
            options,
            entries: BTreeMap::new(),
            dependencies: Dependencies::default(),
            bindings: crate::BindingIndex::new(MaterialPurpose::Preview, BindingOptions::default()),
            hidden_roots: BTreeSet::new(),
            uv_users: HashMap::new(),
            animated: BTreeSet::new(),
            keys: HashMap::new(),
            buffers: BTreeMap::new(),
            mesh_buffers: HashMap::new(),
            shape_buffers: HashMap::new(),
            standin_buffers: HashMap::new(),
            cameras: BTreeMap::new(),
            lights: BTreeMap::new(),
            materials: BTreeMap::new(),
            instancers: BTreeMap::new(),
            links: Links::default(),
            next_item: 0,
            next_buffer: 0,
        }
    }

    /// The options it reads with; the time is the last one set.
    #[must_use]
    pub fn options(&self) -> &DrawOptions {
        &self.options
    }

    /// The items, in the order they were added.
    pub fn items(&self) -> impl Iterator<Item = &DrawItem> {
        self.entries.values().map(|entry| &entry.item)
    }

    /// The item `id`, while it exists.
    #[must_use]
    pub fn item(&self, id: ItemId) -> Option<&DrawItem> {
        self.entries.get(&id).map(|entry| &entry.item)
    }

    /// The number of items.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether it has no items.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The buffer `key`, while an item draws it. Borrowed from the list:
    /// copy or upload it before the next diff, which may refill, rebuild
    /// or free it.
    #[must_use]
    pub fn buffers(&self, key: BufferKey) -> Option<&DrawBuffers> {
        self.buffers.get(&key)
    }

    /// Every retained buffer, by key.
    pub fn all_buffers(&self) -> impl Iterator<Item = &DrawBuffers> {
        self.buffers.values()
    }

    /// The cameras, by path id.
    pub fn cameras(&self) -> impl Iterator<Item = &CameraItem> {
        self.cameras.values().map(|held| &held.item)
    }

    /// The camera at `path`, while it is listed.
    #[must_use]
    pub fn camera(&self, path: PathId) -> Option<&CameraItem> {
        self.cameras.get(&path).map(|held| &held.item)
    }

    /// The lights, by [`LightId`]: a light inside a native instance once
    /// per instance (by its instance proxy's path), one inside a point
    /// instancer's prototype once per unmasked instance.
    pub fn lights(&self) -> impl Iterator<Item = &LightItem> {
        self.lights.values().map(|held| &held.item)
    }

    /// The light `id` (a [`PathId`] for one no point instancer places),
    /// while it is listed.
    #[must_use]
    pub fn light(&self, id: impl Into<LightId>) -> Option<&LightItem> {
        self.lights.get(&id.into()).map(|held| &held.item)
    }

    /// The light-link categories ([`LinkSet`]): one per distinct membership
    /// among the lights' `lightLink` and `shadowLink` collections that does
    /// not link everything.
    pub fn link_sets(&self) -> impl Iterator<Item = &LinkSet> {
        self.links.sets()
    }

    /// The link category `category`, while a light's link uses it.
    #[must_use]
    pub fn link_set(&self, category: LinkCategory) -> Option<&LinkSet> {
        self.links.set(category)
    }

    /// Whether the light `light`'s `kind` link links `target`: the light
    /// illuminates it ([`LinkKind::Light`]), or it casts the light's
    /// shadows ([`LinkKind::Shadow`]). A link with no category links every
    /// target. As a Hydra render delegate decides it: the light's
    /// `lightLink` (or `shadowLink`) category is empty or among the
    /// target's ([`Self::link_categories`]).
    #[must_use]
    pub fn is_linked(&self, light: impl Into<LightId>, kind: LinkKind, target: LinkTarget) -> bool {
        self.links.is_linked(light.into(), kind, target)
    }

    /// The link categories including `target`, sorted: what Hydra gives an
    /// rprim (`HdSceneDelegate::GetCategories`) or a native instance
    /// (`GetInstanceCategories`).
    #[must_use]
    pub fn link_categories(&self, target: LinkTarget) -> Vec<LinkCategory> {
        self.links.categories_of(target)
    }

    /// The materials the items bind, by path id.
    pub fn materials(&self) -> impl Iterator<Item = &MaterialItem> {
        self.materials.values().map(|held| &held.item)
    }

    /// The material at `path`, while an item binds it.
    #[must_use]
    pub fn material(&self, path: PathId) -> Option<&MaterialItem> {
        self.materials.get(&path).map(|held| &held.item)
    }

    /// Roots excluded from geometry in this view, including nested and
    /// currently absent paths. Pass these paths to [`Self::set_hidden`]
    /// with `false` to restore the stage's visibility.
    pub fn hidden_roots(&self) -> impl Iterator<Item = PathId> + '_ {
        self.hidden_roots.iter().copied()
    }

    /// The nearest local exclusion at or above `path`, independent of USD
    /// visibility and purpose. This follows the namespace even for missing paths.
    #[must_use]
    pub fn hidden_by(&self, scene: &Scene<'_>, path: PathId) -> Option<PathId> {
        if self.hidden_roots.is_empty() {
            return None;
        }
        core::iter::successors(Some(path), |&at| scene.store().paths().parent(at))
            .find(|at| self.hidden_roots.contains(at))
    }

    /// Hide or restore geometry in these subtrees for this draw list only.
    /// Synchronize the list before calling. This never edits the stage.
    /// Restoring a root leaves nested exclusions and authored visibility intact.
    ///
    /// Paths select ordinary prims, individual native instance proxies or
    /// entire point instancers. Lights and cameras are unaffected. Exclusions
    /// survive time changes, refresh and recreation at the same path.
    pub fn set_hidden(
        &mut self,
        scene: &Scene<'_>,
        paths: impl IntoIterator<Item = PathId>,
        hidden: bool,
    ) -> DrawDiff {
        let before = self.xforms.stats().local_computed;
        let mut gather = Gather::default();
        let mut pending = BTreeSet::new();
        let mut visits = 0;
        for root in paths {
            let changed = if hidden {
                self.hidden_roots.insert(root)
            } else {
                self.hidden_roots.remove(&root)
            };
            if changed {
                visits += self.dependencies.visit(root, |id| {
                    // A dependency can also name a subset or another
                    // material group's proxy. Only placements are hidden.
                    if self.entries[&id]
                        .item
                        .link_paths
                        .iter()
                        .any(|&p| under(scene, p, root))
                    {
                        pending.insert(id);
                    }
                });
            }
        }
        gather.work.dependency_visits = count(visits);
        let mut read = HashSet::new();
        let what = Dirty {
            visibility: true,
            ..Dirty::default()
        };
        for id in pending {
            let source = self.entries[&id].item.source;
            if self.read_item(scene, id, source, what, false, &mut gather) {
                read.insert(id);
            } else {
                self.remove(scene, id, &mut gather);
            }
        }
        gather.finish(before, self, &read, scene)
    }

    /// Reads the whole stage, as a resync of the pseudo-root: the first
    /// call adds every item; a later one reports what differs from what
    /// the list holds, reusing every buffer whose inputs are unchanged.
    pub fn refresh(&mut self, scene: &Scene<'_>) -> DrawDiff {
        self.xforms.clear();
        let root = scene.store().paths().intern(layerstack::Path::root());
        let mut changes = Changes::default();
        changes.resynced.push(root);
        self.apply_changes(scene, &changes)
    }

    /// Brings the list up to `scene`, which `changes` (from
    /// `LiveStage::apply` and the like) led to from the scene it last
    /// read: only the items the changes reach are read again. Pass every
    /// change record, in order.
    pub fn apply_changes(&mut self, scene: &Scene<'_>, changes: &Changes) -> DrawDiff {
        let local_before = self.xforms.stats().local_computed;
        self.xforms.apply_changes(scene, changes);
        let mut gather = Gather::default();
        let paths = scene.store().paths();
        let tokens = scene.store().tokens();
        let mut dirty: HashMap<ItemId, Dirty> = HashMap::new();
        let mut found = Found::default();
        let bindings = self.bindings.apply_changes(scene, changes);
        gather.work.binding_evaluations = count(bindings.evaluated);

        // A draw mode input changed: which prims beneath it are drawn, or
        // drawn by a stand-in, is discovered again, as for a resync.
        let mut resyncs: Vec<PathId> = changes.resynced.clone();
        let mut draw_mode_roots: Vec<PathId> = Vec::new();
        for changed in &changes.changed_properties {
            if DRAW_MODE_FIELDS.contains(&tokens.resolve(changed.property.property())) {
                draw_mode_roots.push(changed.property.prim_path());
            }
        }
        for property in &changes.resynced_properties {
            if DRAW_MODE_FIELDS.contains(&tokens.resolve(property.property())) {
                draw_mode_roots.push(property.prim_path());
            }
        }
        draw_mode_roots.retain(|&prim| !resyncs.iter().any(|&root| under(scene, prim, root)));
        draw_mode_roots.sort_unstable();
        draw_mode_roots.dedup();
        gather.work.draw_mode_roots = count(draw_mode_roots.len());
        resyncs.extend(draw_mode_roots);

        // Resyncs: discover the items under each root, and read again every
        // item depending on a path under it.
        let firsts = if resyncs.is_empty() {
            HashMap::new()
        } else {
            prototype_firsts(scene)
        };
        let mut visits = 0;
        for &root in &resyncs {
            self.discover(scene, root, &firsts, &mut found, &mut gather);
            visits += self.dependencies.visit(root, |id| {
                dirty.insert(id, Dirty::ALL);
            });
        }
        // Prims and properties: what their names reach, under the prim.
        let mut reached: Vec<(PathId, Dirty)> = Vec::new();
        // Properties: what each one's name reaches, a prim's run merged. A
        // prim whose changed properties the draw list reads none of
        // reaches nothing, nor does a prim's own information (see
        // `DrawList::apply_changes`).
        for changed in &changes.changed_properties {
            let prim = changed.property.prim_path();
            let what = self.property_dirt(
                tokens.resolve(changed.property.property()),
                &mut gather.work,
            );
            match reached.last_mut() {
                Some((last, merged)) if *last == prim => merged.merge(what),
                _ => reached.push((prim, what)),
            }
        }
        for property in &changes.resynced_properties {
            reached.push((
                property.prim_path(),
                self.property_dirt(tokens.resolve(property.property()), &mut gather.work),
            ));
        }
        reached.extend(bindings.changed.into_iter().map(|prim| {
            (
                prim,
                Dirty {
                    material: true,
                    ..Dirty::default()
                },
            )
        }));
        let mut prototypes: BTreeSet<PathId> = BTreeSet::new();
        for (prim, what) in reached {
            // A point instancer's own properties place its instances, and
            // may change its prototypes: discover its items again.
            let instancer = PointInstancer::get(scene, prim).is_some();
            if instancer {
                found.scopes.push(Scope::Instancer(prim));
                self.discover_instancer(scene, prim, &mut found);
            }
            if !instancer && !what.any() {
                continue;
            }
            // A new subset need not yet be in the mesh's dependencies.
            let subset_of = scene
                .is_a(prim, "GeomSubset")
                .then(|| paths.parent(prim))
                .flatten();
            let mut mark = |id| {
                let entry = &self.entries[&id];
                let mut what = what;
                if instancer
                    && matches!(entry.item.source, ItemSource::PointInstancer { instancer: at, .. } if at == prim)
                {
                    what.instances = true;
                }
                if !matches!(entry.item.source, ItemSource::DrawMode { .. }) {
                    what.standin = false;
                }
                if !what.any() {
                    return;
                }
                if what.material
                    && let ItemSource::Prototype { prim, .. } = entry.item.source
                    && let Some(first) = instance_root(scene, prim)
                {
                    prototypes.insert(first);
                }
                dirty.entry(id).or_default().merge(what);
            };
            visits += self.dependencies.visit(prim, &mut mark);
            if let Some(parent) = subset_of {
                visits += self.dependencies.visit(parent, |id| {
                    if self.entries[&id].item.prim == parent {
                        mark(id);
                    }
                });
            }
        }
        // A resync can remove a group's representative even though some
        // of its proxies live outside the resynced namespace.
        if !resyncs.is_empty() {
            for id in dirty.keys() {
                let item = &self.entries[id].item;
                if matches!(item.source, ItemSource::Prototype { .. })
                    && let Some(&first) = item
                        .link_paths
                        .iter()
                        .find_map(|&proxy| firsts.get(&instance_root(scene, proxy)?))
                {
                    prototypes.insert(first);
                }
            }
        }
        let mut discovered: BTreeSet<_> = found
            .scopes
            .iter()
            .filter_map(|scope| match scope {
                Scope::Prototype(root) => Some(*root),
                _ => None,
            })
            .collect();
        for root in prototypes {
            let Some(first) = prototype_first(scene, root) else {
                continue;
            };
            if !discovered.insert(first) {
                continue;
            }
            found.scopes.push(Scope::Prototype(first));
            self.discover_prototype(scene, first, false, &mut found, &mut gather);
        }
        gather.work.prims_traversed = found.prims;
        gather.work.instancers_rederived = count(found.instancers.len());
        let relink = self.apply_to_views(scene, changes, &found, &mut gather);
        // The instancers discovered replace those the discovery covered.
        self.instancers.retain(|&path, _| {
            !found.scopes.iter().any(|scope| match *scope {
                Scope::Resync(root) => under(scene, path, root),
                Scope::Instancer(at) => at == path,
                Scope::Prototype(_) => false,
            })
        });
        self.instancers.extend(found.instancers.iter().cloned());

        // Discovered items: new ones are added, known ones read again; known
        // items a discovery covers but did not find are gone. Added first,
        // so a buffer a gone item shares with a new one (a renamed prim's
        // shape) is kept rather than freed and made again.
        let roots: Vec<PathId> = found
            .scopes
            .iter()
            .filter_map(|scope| match scope {
                Scope::Resync(root) => Some(*root),
                _ => None,
            })
            .collect();
        let seen: HashSet<ItemSource> = found.sources.iter().copied().collect();
        let mut gone = BTreeSet::new();
        for scope in &found.scopes {
            let root = match *scope {
                Scope::Resync(root) | Scope::Instancer(root) | Scope::Prototype(root) => root,
            };
            visits += self.dependencies.visit(root, |id| {
                let source = &self.entries[&id].item.source;
                if !seen.contains(source) && scope.covers(scene, source) {
                    gone.insert(id);
                }
            });
        }
        gather.work.dependency_visits = count(visits);
        for source in &found.sources {
            if let ItemSource::Prototype {
                prim,
                material: Some(material),
            } = *source
                && !self.keys.contains_key(source)
            {
                let materials = gather.groups.entry(prim).or_default();
                if !materials.contains(&material) {
                    materials.push(material);
                }
            }
        }
        let mut read: HashSet<ItemId> = HashSet::new();
        let mut added: HashSet<ItemSource> = HashSet::new();
        for source in found.sources {
            match self.keys.get(&source) {
                Some(&id) => dirty.entry(id).or_default().merge(Dirty::ALL),
                None if added.insert(source) => {
                    let id = ItemId(self.next_item);
                    self.next_item += 1;
                    read.insert(id);
                    if self.read_item(scene, id, source, Dirty::ALL, true, &mut gather) {
                        gather.added.insert(id);
                    }
                }
                None => {}
            }
        }
        for id in gone {
            dirty.remove(&id);
            self.remove(scene, id, &mut gather);
        }
        // An item read again entirely may match a link's expression
        // differently: its predicates read the prim's type, schemas, kind
        // and specifier.
        let reclassify: BTreeSet<ItemId> = dirty
            .iter()
            .filter(|(_, what)| **what == Dirty::ALL)
            .map(|(id, _)| *id)
            .collect();
        let mut order: Vec<(ItemId, Dirty)> = dirty.into_iter().collect();
        order.sort_by_key(|(id, _)| *id);
        for (id, what) in order {
            let Some(entry) = self.entries.get(&id) else {
                continue;
            };
            let source = entry.item.source;
            read.insert(id);
            if !self.read_item(scene, id, source, what, false, &mut gather) {
                self.remove(scene, id, &mut gather);
            }
        }
        read.retain(|id| self.entries.contains_key(id));
        self.apply_to_materials(scene, changes, &roots, &mut gather);
        let links = LinkPass {
            changes: Some(changes),
            roots: &roots,
            relink,
            reclassify,
        };
        self.apply_to_links(scene, links, &read, &mut gather);
        gather.finish(local_before, self, &read, scene)
    }

    /// Reads at `time` the items whose inputs might differ at another
    /// time, and only what of them might: matrices, visibility and
    /// geometry are compared with the time before, and only what differs
    /// is listed; a mesh whose points changed is refilled by its plan,
    /// never triangulated again unless its topology changed.
    ///
    /// An item's inputs might vary when time samples (even one), a spline
    /// or value clips supply them (`UsdAttributeQuery::
    /// ValueSourceMightBeTimeVarying`): its geometry's attributes (and its
    /// face subsets' `indices`), the `visibility` of it or an ancestor, an
    /// op of its world transform's chain
    /// ([`XformCache::local_to_world_might_vary`]), or a point
    /// instancer's placement attributes. The rest are left untouched and
    /// counted in [`DrawWork::items_time_invariant`]. What might vary is
    /// found as the item is read, so [`Self::apply_changes`] keeps it up to
    /// date: a time sample authored on a static input makes its item read
    /// at the next time.
    ///
    /// A point instancer whose instances might differ at another time
    /// (its `protoIndices`, `ids`, `positions` or `invisibleIds` might
    /// vary) is derived again: its items' instances are read at `time`,
    /// listed in [`DrawDiff::instances_added`] and
    /// [`DrawDiff::instances_removed`], and the lights it places follow
    /// them, the lights of instances new at `time` added and those of
    /// instances gone or masked removed; counted in
    /// [`DrawWork::instancers_rederived`]. One whose instances only move
    /// has its matrices read again, and nothing derived.
    ///
    /// Cameras, lights and materials whose inputs might vary are read
    /// again too. A material's `UsdPrimvarReader_float2` `varname` (or the
    /// interface input it connects to) is one of them: when the sets the
    /// materials read differ at `time`, the meshes drawing them are
    /// planned again, listed in [`DrawDiff::rebuilt`].
    pub fn set_time(&mut self, scene: &Scene<'_>, time: Time) -> DrawDiff {
        let local_before = self.xforms.stats().local_computed;
        self.options.time = time;
        self.xforms.set_time(time);
        let mut gather = Gather::default();
        gather.work.items_time_invariant = count(self.entries.len() - self.animated.len());
        let ids: Vec<ItemId> = self.animated.iter().copied().collect();
        let mut read = HashSet::new();
        for id in ids {
            let entry = &self.entries[&id];
            let source = entry.item.source;
            let varies = entry.varies;
            let what = Dirty {
                instances: varies.matrices,
                transform: varies.matrices,
                visibility: varies.visibility,
                geometry: varies.geometry,
                material: false,
                standin: varies.geometry,
            };
            debug_assert!(what.any(), "animated items have a varying input");
            read.insert(id);
            if !self.read_item(scene, id, source, what, false, &mut gather) {
                self.remove(scene, id, &mut gather);
            }
        }
        let cameras: Vec<PathId> = self
            .cameras
            .iter()
            .filter(|(_, held)| held.varies)
            .map(|(path, _)| *path)
            .collect();
        for path in cameras {
            self.read_camera(scene, path, &mut gather);
        }
        // A point instancer whose instances might differ places its lights
        // again: those of instances gone or masked are removed, those of new
        // or unmasked ones added.
        let mut placements = Placements::default();
        let mut placing: BTreeMap<LightId, LightKind> = BTreeMap::new();
        let instancers: Vec<(PathId, Vec<PrototypeLight>)> = self
            .instancers
            .iter()
            .filter(|(_, instancer)| instancer.varies)
            .map(|(path, instancer)| (*path, instancer.lights.clone()))
            .collect();
        for (instancer, lights) in instancers {
            gather.work.instancers_rederived += 1;
            if lights.is_empty() {
                continue;
            }
            let placed = placements
                .entry(instancer)
                .or_insert_with(|| place_instances(scene, instancer, time));
            for (key, &(index, _)) in placed.iter().flat_map(|placed| &placed.instances) {
                for &(at, path, kind) in &lights {
                    if at == index {
                        let id = LightId {
                            path,
                            instance: Some(LightInstance {
                                instancer,
                                id: *key,
                            }),
                        };
                        placing.insert(id, kind);
                    }
                }
            }
            let gone: Vec<LightId> = self
                .lights
                .keys()
                .filter(|id| {
                    id.instance
                        .is_some_and(|instance| instance.instancer == instancer)
                        && !placing.contains_key(id)
                })
                .copied()
                .collect();
            for id in gone {
                self.lights.remove(&id);
                gather.lights.removed.insert(id);
            }
        }
        let mut lights: BTreeMap<LightId, LightKind> = self
            .lights
            .iter()
            .filter(|(_, held)| held.varies)
            .map(|(id, held)| (*id, held.item.kind))
            .collect();
        lights.extend(placing);
        for (id, kind) in lights {
            self.read_light(scene, id, kind, &mut placements, &mut gather);
        }
        let materials: Vec<PathId> = self
            .materials
            .iter()
            .filter(|(_, held)| held.varies)
            .map(|(path, _)| *path)
            .collect();
        for path in materials {
            self.read_material(scene, path, &mut gather);
        }
        // A `varname` read at the new time may name other sets.
        self.apply_to_uv_sets(scene, &mut gather);
        read.retain(|id| self.entries.contains_key(id));
        // Membership has no time: only lights and items a time change
        // adds or removes are linked.
        let links = LinkPass {
            changes: None,
            roots: &[],
            relink: BTreeSet::new(),
            reclassify: BTreeSet::new(),
        };
        self.apply_to_links(scene, links, &read, &mut gather);
        gather.finish(local_before, self, &read, scene)
    }

    /// Brings the cameras and lights up to `scene` after `changes`, given
    /// what discovery found: new ones are added and read, those a resync
    /// covers but did not find removed, and those a change reaches read
    /// again: a change of an input it reads, of its transform or
    /// visibility or those above it, or a resync over it.
    ///
    /// Returns the light links whose collections a change reached: a
    /// light's `collection:lightLink:*` or `collection:shadowLink:*`
    /// properties, or both for a resync over it.
    fn apply_to_views(
        &mut self,
        scene: &Scene<'_>,
        changes: &Changes,
        found: &Found,
        gather: &mut Gather,
    ) -> BTreeSet<(LightId, LinkKind)> {
        if self.cameras.is_empty()
            && self.lights.is_empty()
            && found.cameras.is_empty()
            && found.lights.is_empty()
        {
            return BTreeSet::new();
        }
        let tokens = scene.store().tokens();
        let roots: Vec<PathId> = found
            .scopes
            .iter()
            .filter_map(|scope| match scope {
                Scope::Resync(root) => Some(*root),
                _ => None,
            })
            .collect();
        let resynced = |path: PathId| roots.iter().any(|&root| under(scene, path, root));
        // The properties changed on each prim, its own information aside,
        // which reaches nothing (see `DrawList::apply_changes`).
        let mut reached: Vec<(PathId, Vec<&str>)> = Vec::new();
        for changed in &changes.changed_properties {
            let prim = changed.property.prim_path();
            let name = tokens.resolve(changed.property.property());
            match reached.last_mut() {
                Some((last, names)) if *last == prim => names.push(name),
                _ => reached.push((prim, alloc::vec![name])),
            }
        }
        for property in &changes.resynced_properties {
            reached.push((
                property.prim_path(),
                alloc::vec![tokens.resolve(property.property())],
            ));
        }
        // A camera or light reads its own inputs, and the transform and
        // visibility of its prim and the prims above it.
        let reaches = |path: PathId, inputs: &[&str]| {
            resynced(path)
                || reached.iter().any(|(prim, names)| {
                    let placement = |name: &&str| {
                        let dirt = property_dirt(name);
                        dirt.transform || dirt.visibility
                    };
                    if *prim == path {
                        names
                            .iter()
                            .any(|name| placement(name) || reads(inputs, name))
                    } else {
                        under(scene, path, *prim) && names.iter().any(placement)
                    }
                })
        };

        let cameras: BTreeSet<PathId> = found.cameras.iter().copied().collect();
        let gone: Vec<PathId> = self
            .cameras
            .keys()
            .filter(|path| resynced(**path) && !cameras.contains(path))
            .copied()
            .collect();
        for path in gone {
            self.cameras.remove(&path);
            gather.cameras.removed.insert(path);
        }
        let mut read: BTreeSet<PathId> = cameras;
        read.extend(
            self.cameras
                .keys()
                .copied()
                .filter(|&path| reaches(path, CAMERA_INPUTS)),
        );
        for path in read {
            self.read_camera(scene, path, gather);
        }

        let lights: BTreeMap<LightId, LightKind> = found.lights.iter().copied().collect();
        // A point instancer's discovery covers the lights it places.
        let instancers: Vec<PathId> = found
            .scopes
            .iter()
            .filter_map(|scope| match scope {
                Scope::Instancer(at) => Some(*at),
                _ => None,
            })
            .collect();
        let gone: Vec<LightId> = self
            .lights
            .keys()
            .filter(|id| {
                !lights.contains_key(id)
                    && (resynced(id.path)
                        || id
                            .instance
                            .is_some_and(|instance| instancers.contains(&instance.instancer)))
            })
            .copied()
            .collect();
        for id in gone {
            self.lights.remove(&id);
            gather.lights.removed.insert(id);
        }
        let mut read = lights;
        for (id, held) in &self.lights {
            if reaches(id.path, LIGHT_INPUTS)
                || held
                    .sources
                    .iter()
                    .any(|&source| shading_touched(scene, changes, &roots, source))
            {
                read.entry(*id).or_insert(held.item.kind);
            }
        }
        let links_reach = |path: PathId, kind: LinkKind| {
            let prefix = match kind {
                LinkKind::Light => "collection:lightLink:",
                LinkKind::Shadow => "collection:shadowLink:",
            };
            resynced(path)
                || reached.iter().any(|(prim, names)| {
                    *prim == path && names.iter().any(|name| name.starts_with(prefix))
                })
        };
        let relink: BTreeSet<(LightId, LinkKind)> = read
            .keys()
            .flat_map(|&id| LinkKind::ALL.map(|kind| (id, kind)))
            .filter(|&(id, kind)| links_reach(id.path, kind))
            .collect();
        let mut placements = Placements::default();
        for (id, kind) in read {
            self.read_light(scene, id, kind, &mut placements, gather);
        }
        relink
    }

    /// Brings the light links up to the lights and items now listed
    /// ([`Links`]): the links of new lights, and of lights `pass` names or
    /// whose categories read a collection a change reached, computed
    /// again; the targets of the items read, added and removed classified
    /// or dropped; [`DrawDiff::links_changed`] listed; the lights whose
    /// categories changed updated and listed as changed.
    fn apply_to_links(
        &mut self,
        scene: &Scene<'_>,
        pass: LinkPass<'_>,
        read: &HashSet<ItemId>,
        gather: &mut Gather,
    ) {
        let lights: BTreeSet<LightId> = self.lights.keys().copied().collect();
        let mut updates: BTreeMap<ItemId, Vec<PathId>> = BTreeMap::new();
        for id in read.iter().chain(&gather.added) {
            if let Some(entry) = self.entries.get(id) {
                updates.insert(*id, entry.item.link_paths.clone());
            }
        }
        for id in &gather.removed {
            updates.insert(*id, Vec::new());
        }
        let inputs = LinkInputs {
            changes: pass.changes,
            roots: pass.roots,
            relink: pass.relink,
            reclassify: pass.reclassify,
            added: &gather.added,
            removed: &gather.removed,
            lights_added: &gather.lights.added,
        };
        let outcome = self.links.apply(scene, &lights, updates, &inputs);
        gather.work.links_evaluated += outcome.evaluated;
        gather.work.links_classified += outcome.classified;
        for light in outcome.relinked {
            let category = |kind| self.links.category(light, kind).flatten();
            let (lit, shadowed) = (category(LinkKind::Light), category(LinkKind::Shadow));
            if let Some(held) = self.lights.get_mut(&light) {
                let changed = held.item.light_link.category != lit
                    || held.item.shadow_link.category != shadowed;
                held.item.light_link.category = lit;
                held.item.shadow_link.category = shadowed;
                if changed && !gather.lights.added.contains(&light) {
                    gather.lights.changed.insert(light);
                }
            }
        }
        gather.links = outcome.changes;
    }

    /// Brings the materials up to `scene` after `changes`, once the items
    /// are: a material no item binds any more is dropped, a newly bound one
    /// read, and a held one read again when a change reaches it: a
    /// shading property (`inputs:*`, `outputs:*`, `info:*`) of it or of a
    /// shader or node graph it reads, or a resync over one.
    fn apply_to_materials(
        &mut self,
        scene: &Scene<'_>,
        changes: &Changes,
        roots: &[PathId],
        gather: &mut Gather,
    ) {
        // Only changes to membership or bindings can change the bound set.
        let bindings_changed = !gather.added.is_empty()
            || !gather.removed.is_empty()
            || !gather.materials.is_empty()
            || !gather.shading.added.is_empty();
        if !bindings_changed {
            let ports_changed = || {
                changes
                    .changed_properties
                    .iter()
                    .map(|change| change.property)
                    .chain(changes.resynced_properties.iter().copied())
                    .any(|p| shading_property(scene.store().tokens().resolve(p.property())))
            };
            if self.materials.is_empty() || (roots.is_empty() && !ports_changed()) {
                return;
            }
        }
        let bound: BTreeSet<PathId> = if bindings_changed {
            self.entries
                .values()
                .flat_map(|entry| {
                    entry
                        .item
                        .material
                        .iter()
                        .chain(entry.item.subset_materials.iter().flatten())
                        .copied()
                })
                .collect()
        } else {
            self.materials.keys().copied().collect()
        };
        let gone: Vec<PathId> = self
            .materials
            .keys()
            .filter(|path| !bound.contains(path))
            .copied()
            .collect();
        for path in gone {
            self.materials.remove(&path);
            gather.shading.removed.insert(path);
        }
        let read: Vec<PathId> = bound
            .into_iter()
            .filter(|path| {
                self.materials.get(path).is_none_or(|held| {
                    core::iter::once(path)
                        .chain(&held.sources)
                        .any(|&prim| shading_touched(scene, changes, roots, prim))
                })
            })
            .collect();
        for path in read {
            if !gather.materials_read.contains(&path) {
                self.read_material(scene, path, gather);
            }
        }
        self.apply_to_uv_sets(scene, gather);
    }

    /// Plans again the meshes whose items' materials now read other
    /// texture coordinate sets besides `st` than the mesh was read with:
    /// listed in [`DrawDiff::rebuilt`]. Only when a material or an item's
    /// binding changed, or an item came.
    fn apply_to_uv_sets(&mut self, scene: &Scene<'_>, gather: &mut Gather) {
        if gather.shading.added.is_empty()
            && gather.shading.changed.is_empty()
            && gather.shading.removed.is_empty()
            && gather.materials.is_empty()
            && gather.added.is_empty()
            && gather.removed.is_empty()
        {
            return;
        }
        let mut wanted: BTreeMap<BufferKey, BTreeSet<String>> = BTreeMap::new();
        for entry in self.entries.values() {
            if self
                .buffers
                .get(&entry.item.buffer)
                .is_none_or(|buffer| buffer.mesh.is_none())
            {
                continue;
            }
            let names = wanted.entry(entry.item.buffer).or_default();
            for material in entry
                .item
                .material
                .iter()
                .chain(entry.item.subset_materials.iter().flatten())
            {
                if let Some(held) = self.materials.get(material) {
                    names.extend(uv_sets_read(&held.item));
                }
            }
        }
        let time = self.options.time;
        let mut planned = HashSet::new();
        for (key, names) in wanted {
            let names: Vec<String> = names.into_iter().collect();
            let Some(buffer) = self.buffers.get_mut(&key) else {
                continue;
            };
            if buffer.uv_sets == names {
                continue;
            }
            let Some(mesh) = StageMesh::read_with_uv_sets(scene, buffer.prim, time, &names) else {
                continue;
            };
            let uv_sets = mesh.uv_sets();
            let input = MeshInput {
                uv_sets: &uv_sets,
                ..mesh.input()
            };
            Self::repack_mesh(buffer, &mesh, &input, &self.options.mesh, &mut gather.work);
            gather.rebuilt.insert(key);
            drop(uv_sets);
            buffer.mesh = Some(mesh);
            forget_uvs(&mut self.uv_users, &buffer.uv_sets);
            remember_uvs(&mut self.uv_users, &names);
            buffer.uv_sets = names;
            planned.insert(key);
        }
        // The sets drawn now might vary where the old ones did not.
        for entry in self.entries.values_mut() {
            if planned.contains(&entry.item.buffer) {
                let buffer = self.buffers.get(&entry.item.buffer);
                entry.varies.geometry = geometry_might_vary(scene, entry.item.prim, buffer);
                track_animation(&mut self.animated, entry.item.id, entry.varies);
            }
        }
    }

    /// The texture coordinate sets besides `st` the materials bound to a
    /// new mesh item read: its own, or every prototype group's of its gprim
    /// the diff adds, and its `materialBind` subsets'. A material not held
    /// yet is read now, once for the diff, so the mesh is planned once with
    /// them.
    fn uv_sets_for(
        &mut self,
        scene: &Scene<'_>,
        item: &DrawItem,
        gather: &mut Gather,
    ) -> Vec<String> {
        let mut materials = alloc::vec![match item.source {
            ItemSource::Prototype { material, .. } => material,
            _ => gather
                .binding_pass
                .material(&self.bindings, scene, item.prim),
        }];
        if let ItemSource::Prototype { prim, .. } = item.source {
            let groups = gather.groups.get(&prim).into_iter().flatten();
            materials.extend(groups.map(|&material| Some(material)));
        }
        if let Some(imageable) = Imageable::get(scene, item.prim) {
            for subset in
                imageable.geom_subsets(Some(&GeomSubsetElementType::Face), Some("materialBind"))
            {
                materials.push(
                    gather
                        .binding_pass
                        .material(&self.bindings, scene, subset.path()),
                );
            }
        }
        let mut names = BTreeSet::new();
        for material in materials.into_iter().flatten() {
            if !self.materials.contains_key(&material) && !gather.materials_read.contains(&material)
            {
                self.read_material(scene, material, gather);
            }
            if let Some(held) = self.materials.get(&material) {
                names.extend(uv_sets_read(&held.item));
            }
        }
        names.into_iter().collect()
    }

    /// Reads the material at `path` again and records whether it changed;
    /// drops it when it is no longer a material.
    fn read_material(&mut self, scene: &Scene<'_>, path: PathId, gather: &mut Gather) {
        gather.work.materials_read += 1;
        gather.materials_read.insert(path);
        let Some(read) =
            read_material(scene, path, self.options.time, self.options.render_contexts)
        else {
            if self.materials.remove(&path).is_some() {
                gather.shading.removed.insert(path);
            }
            return;
        };
        let mut sources: Vec<PathId> = Vec::new();
        let mut varies = false;
        for dependency in &read.dependencies {
            if dependency.prim != path && !sources.contains(&dependency.prim) {
                sources.push(dependency.prim);
            }
            varies = varies
                || inputs_might_vary(scene, dependency.prim, &[dependency.property.as_str()]);
        }
        let held = Held {
            item: read.item,
            varies,
            sources,
        };
        match self.materials.insert(path, held) {
            None => {
                gather.shading.added.insert(path);
            }
            Some(old) if old.item != self.materials[&path].item => {
                gather.shading.changed.insert(path);
            }
            Some(_) => {}
        }
    }

    /// Computes the camera at `path` again and records whether it changed.
    fn read_camera(&mut self, scene: &Scene<'_>, path: PathId, gather: &mut Gather) {
        gather.work.cameras_read += 1;
        let Some(view) = Camera::get(scene, path) else {
            if self.cameras.remove(&path).is_some() {
                gather.cameras.removed.insert(path);
            }
            return;
        };
        let item = CameraItem {
            path,
            camera: view.compute_camera(&mut self.xforms),
        };
        let varies =
            self.world_might_vary(scene, path) || inputs_might_vary(scene, path, CAMERA_INPUTS);
        let held = Held {
            item,
            varies,
            sources: Vec::new(),
        };
        match self.cameras.insert(path, held) {
            None => {
                gather.cameras.added.insert(path);
            }
            Some(old) if old.item != self.cameras[&path].item => {
                gather.cameras.changed.insert(path);
            }
            Some(_) => {}
        }
    }

    /// Reads the light `id` again and records whether it changed; drops it
    /// when its prim, or the instance placing it, is gone.
    fn read_light(
        &mut self,
        scene: &Scene<'_>,
        id: LightId,
        kind: LightKind,
        placements: &mut Placements,
        gather: &mut Gather,
    ) {
        gather.work.lights_read += 1;
        let path = id.path;
        let time = self.options.time;
        let matrix = if scene.stage().prim(path, scene.store()).is_none() {
            None
        } else if let Some(instance) = id.instance {
            self.placed_matrix(scene, path, instance, placements)
        } else {
            Some(self.xforms.local_to_world(scene, path).unwrap_or(IDENTITY))
        };
        let Some(matrix) = matrix else {
            if self.lights.remove(&id).is_some() {
                gather.lights.removed.insert(id);
            }
            return;
        };
        let invisible = |at: PathId| {
            Imageable::get(scene, at).is_some_and(|imageable| {
                imageable.compute_visibility(time) == Visibility::Invisible
            })
        };
        let hidden = invisible(path)
            || id
                .instance
                .is_some_and(|instance| invisible(instance.instancer));
        let (mut item, sources) = read_light(scene, id, kind, time, matrix, hidden);
        // Its categories are the link pass's ([`Self::apply_to_links`]).
        if let Some(old) = self.lights.get(&id) {
            item.light_link.category = old.item.light_link.category;
            item.shadow_link.category = old.item.shadow_link.category;
        }
        // A connected input's source might vary as well as its own value;
        // a placed light moves with its instancer's placement.
        let varies = self.world_might_vary(scene, path)
            || visibility_might_vary(scene, path)
            || inputs_might_vary(scene, path, LIGHT_INPUTS)
            || sources
                .iter()
                .any(|&source| shading_might_vary(scene, source))
            || id.instance.is_some_and(|instance| {
                inputs_might_vary(scene, instance.instancer, INSTANCER_INPUTS)
                    || visibility_might_vary(scene, instance.instancer)
                    || self.world_might_vary(scene, instance.instancer)
            });
        match self.lights.insert(
            id,
            Held {
                item,
                varies,
                sources,
            },
        ) {
            None => {
                gather.lights.added.insert(id);
            }
            Some(old) if old.item != self.lights[&id].item => {
                gather.lights.changed.insert(id);
            }
            Some(_) => {}
        }
    }

    /// The world matrix of the light at `path` placed by `instance`: its
    /// transform relative to its prototype, the instance's
    /// (`UsdGeomPointInstancer::ComputeInstanceTransformsAtTime`, the
    /// prototype's own transform included, masked instances left out),
    /// then the instancer's world transform, as the instancer's draw items
    /// are placed. `None` when the instance is masked or gone, or no longer
    /// of a prototype holding the light.
    fn placed_matrix(
        &mut self,
        scene: &Scene<'_>,
        path: PathId,
        instance: LightInstance,
        placements: &mut Placements,
    ) -> Option<[[f64; 4]; 4]> {
        let time = self.options.time;
        let placed = placements
            .entry(instance.instancer)
            .or_insert_with(|| place_instances(scene, instance.instancer, time))
            .as_ref()?;
        let &(index, matrix) = placed.instances.get(&instance.id)?;
        let prototype = *placed.prototypes.get(index)?;
        if !under(scene, path, prototype) {
            return None;
        }
        let world = self
            .xforms
            .local_to_world(scene, instance.instancer)
            .unwrap_or(IDENTITY);
        let inner = if path == prototype {
            IDENTITY
        } else {
            self.xforms
                .relative_transform(scene, path, prototype)
                .map_or(IDENTITY, |relative| relative.matrix)
        };
        Some(multiply(&multiply(&inner, &matrix), &world))
    }

    /// Finds the items under `root`.
    fn discover(
        &self,
        scene: &Scene<'_>,
        root: PathId,
        firsts: &HashMap<PathId, PathId>,
        found: &mut Found,
        gather: &mut Gather,
    ) {
        let stage = scene.stage();
        let store = scene.store();
        // The root may be inside an instance, a point instancer or a model
        // drawn by a stand-in: discover from the outermost one then.
        let mut start = root;
        let mut at = parent(scene, root);
        while let Some(path) = at {
            if stage
                .prim(path, store)
                .is_some_and(layerstack::Prim::is_instance)
                || PointInstancer::get(scene, path).is_some()
                || standin_mode(
                    scene,
                    path,
                    flattened_draw_mode(scene, path, inherited_draw_mode(scene, path)),
                )
                .is_some()
            {
                start = path;
            }
            at = parent(scene, path);
        }
        found.scopes.push(Scope::Resync(start));
        let mut prototypes: BTreeSet<PathId> = BTreeSet::new();
        // Each prim with the draw mode its parent resolves to.
        let mut stack = alloc::vec![(start, inherited_draw_mode(scene, start))];
        while let Some((path, inherited)) = stack.pop() {
            let Some(prim) = stage.prim(path, store) else {
                continue;
            };
            found.prims += 1;
            if !prim.is_active() || !prim.is_defined() || prim.is_abstract() {
                continue;
            }
            let mode = flattened_draw_mode(scene, path, inherited);
            if standin_mode(scene, path, mode.clone()).is_some() {
                // Its stand-in replaces everything beneath it.
                found.sources.push(ItemSource::DrawMode { path });
                continue;
            }
            if PointInstancer::get(scene, path).is_some() {
                found.scopes.push(Scope::Instancer(path));
                self.discover_instancer(scene, path, found);
                continue;
            }
            if prim.is_instance() {
                if let Some(&first) = firsts.get(&path) {
                    prototypes.insert(first);
                }
                continue;
            }
            if gprim(scene, path).is_some() {
                found.sources.push(ItemSource::Gprim { path });
            }
            // A mesh light is a gprim drawn and a light listed.
            if scene.is_a(path, "Camera") {
                found.cameras.push(path);
            } else if let Some(kind) = LightKind::of(scene, path) {
                found.lights.push((path.into(), kind));
            }
            let children: Vec<PathId> = prim.all_children().map(|child| child.path()).collect();
            stack.extend(
                children
                    .into_iter()
                    .rev()
                    .map(|child| (child, mode.clone())),
            );
        }
        for first in prototypes {
            if found
                .scopes
                .iter()
                .any(|s| matches!(s, Scope::Prototype(at) if *at == first))
            {
                continue;
            }
            found.scopes.push(Scope::Prototype(first));
            self.discover_prototype(scene, first, true, found, gather);
        }
    }

    /// Finds a native instancing prototype's items, from its first
    /// instance: one per gprim and material its instances bind; with
    /// `views`, its cameras and lights too, once per instance, by their
    /// instance proxies' paths. Hydra lists them per instance as well:
    /// `UsdImagingInstanceAdapter::_Populate` gives each prim of a
    /// prototype its own adapter, lights included, and
    /// `GetLightParamValue` reads a light's parameters per instance.
    fn discover_prototype(
        &self,
        scene: &Scene<'_>,
        first: PathId,
        views: bool,
        found: &mut Found,
        gather: &mut Gather,
    ) {
        let stage = scene.stage();
        let store = scene.store();
        let Some(prototype) = stage
            .prim(first, store)
            .and_then(layerstack::Prim::prototype)
            .and_then(|id| stage.prototype(id))
        else {
            return;
        };
        let roots = prototype.instances();
        let mut stack: Vec<PathId> = stage
            .prim(first, store)
            .map(|prim| prim.all_children().map(|child| child.path()).collect())
            .unwrap_or_default();
        while let Some(path) = stack.pop() {
            let Some(prim) = stage.prim(path, store) else {
                continue;
            };
            found.prims += 1;
            if !prim.is_active() || !prim.is_defined() || prim.is_abstract() {
                continue;
            }
            if let Some(kind) = gprim(scene, path) {
                let mut representatives = HashMap::new();
                for (proxy, &root) in proxies(scene, first, path, roots).into_iter().zip(roots) {
                    let display = display_sources(scene, proxy, root, kind);
                    let prim = *representatives.entry(display).or_insert(proxy);
                    let material = gather.binding_pass.material(&self.bindings, scene, proxy);
                    let source = ItemSource::Prototype { prim, material };
                    let members = gather.members.entry(source).or_insert_with(|| {
                        found.sources.push(source);
                        (first, Vec::new())
                    });
                    members.1.push(proxy);
                }
            }
            if views {
                let camera = scene.is_a(path, "Camera");
                let light = if camera {
                    None
                } else {
                    LightKind::of(scene, path)
                };
                if camera || light.is_some() {
                    for proxy in proxies(scene, first, path, roots) {
                        match light {
                            Some(kind) => found.lights.push((proxy.into(), kind)),
                            None => found.cameras.push(proxy),
                        }
                    }
                }
            }
            stack.extend(prim.all_children().map(|child| child.path()));
        }
    }

    /// Finds a point instancer's items, each prototype's gprims, and the
    /// lights inside its prototypes, once per unmasked instance of their
    /// prototype. Cameras inside prototypes are not listed.
    fn discover_instancer(&self, scene: &Scene<'_>, instancer: PathId, found: &mut Found) {
        let Some(view) = PointInstancer::get(scene, instancer) else {
            return;
        };
        let stage = scene.stage();
        let store = scene.store();
        let mut lights: Vec<PrototypeLight> = Vec::new();
        for (index, target) in view.prototypes().iter().enumerate() {
            let prototype = target.prim_path();
            let mut stack = alloc::vec![prototype];
            while let Some(path) = stack.pop() {
                let Some(prim) = stage.prim(path, store) else {
                    continue;
                };
                found.prims += 1;
                if !prim.is_active() || !prim.is_defined() {
                    continue;
                }
                if gprim(scene, path).is_some() {
                    found.sources.push(ItemSource::PointInstancer {
                        instancer,
                        index: count(index),
                        prim: path,
                    });
                }
                if let Some(kind) = LightKind::of(scene, path) {
                    lights.push((index, path, kind));
                }
                stack.extend(prim.all_children().map(|child| child.path()));
            }
        }
        found.instancers.push((
            instancer,
            Instancer {
                lights: lights.clone(),
                varies: inputs_might_vary(scene, instancer, INSTANCE_SET_INPUTS),
            },
        ));
        if lights.is_empty() {
            return;
        }
        let time = self.options.time;
        let placed = view
            .compute_instance_transforms(time, time, InstanceTransformOptions::default())
            .unwrap_or_default();
        let ids = instance_ids(&view, time, &placed);
        for (instance, &key) in placed.iter().zip(&ids) {
            for &(index, path, kind) in &lights {
                if instance.prototype_index == index {
                    let id = LightId {
                        path,
                        instance: Some(LightInstance { instancer, id: key }),
                    };
                    found.lights.push((id, kind));
                }
            }
        }
    }

    /// Reads the item `id` of `source` again, for what `what` says may
    /// have changed, and records what did; `new` for an item not in the
    /// list yet. `false` when there is nothing to draw any more.
    #[expect(
        clippy::too_many_lines,
        reason = "one pass over an item's inputs, in the order they depend on each other"
    )]
    fn read_item(
        &mut self,
        scene: &Scene<'_>,
        id: ItemId,
        source: ItemSource,
        what: Dirty,
        new: bool,
        gather: &mut Gather,
    ) -> bool {
        let time = self.options.time;
        let previous = self.entries.get(&id).map(|entry| entry.item.clone());
        let mut item = previous.clone().unwrap_or(DrawItem {
            id,
            source,
            prim: source_path(&source),
            buffer: BufferKey(u32::MAX),
            matrices: Vec::new(),
            instances: Vec::new(),
            ids: Vec::new(),
            material: None,
            subset_materials: Vec::new(),
            double_sided: false,
            link_paths: Vec::new(),
        });
        let mut depends = self
            .entries
            .get(&id)
            .map(|entry| entry.depends.clone())
            .unwrap_or_default();
        let mut varies = self
            .entries
            .get(&id)
            .map(|entry| entry.varies)
            .unwrap_or_default();

        // Instances, visibility and matrices.
        if what.instances || what.transform || what.visibility || new {
            let mut matrices = Vec::new();
            let mut instances = Vec::new();
            let mut ids = Vec::new();
            let mut link_paths = Vec::new();
            varies.matrices = false;
            varies.visibility = false;
            let mut shown = |list: &Self, path| {
                if list.hidden_by(scene, path).is_some() {
                    return false;
                }
                gather
                    .visibility_pass
                    .sample(scene, path, time)
                    .is_some_and(|sample| {
                        varies.visibility |= sample.visibility_might_vary();
                        sample.shown(&list.options.purposes)
                    })
            };
            match source {
                ItemSource::Gprim { path } | ItemSource::DrawMode { path } => {
                    if scene.stage().prim(path, scene.store()).is_none() {
                        return false;
                    }
                    depends = alloc::vec![path];
                    link_paths.push(path);
                    if shown(self, path) {
                        gather.work.matrices_computed += 1;
                        matrices.push(self.xforms.local_to_world(scene, path).unwrap_or(IDENTITY));
                        instances.push(path);
                        varies.matrices = self.world_might_vary(scene, path);
                    }
                }
                ItemSource::Prototype { prim, .. } => {
                    if scene.stage().prim(prim, scene.store()).is_none() {
                        return false;
                    }
                    if let Some((first, members)) = gather.members.remove(&source) {
                        // All groups are reached when their prototype is rediscovered.
                        depends.clone_from(&members);
                        depends.push(first);
                        if !depends.contains(&prim) {
                            depends.push(prim);
                        }
                        link_paths = members;
                    } else {
                        link_paths.clone_from(&item.link_paths);
                    }
                    if link_paths.is_empty() {
                        return false;
                    }
                    for &proxy in &link_paths {
                        if !shown(self, proxy) {
                            continue;
                        }
                        gather.work.matrices_computed += 1;
                        matrices.push(self.xforms.local_to_world(scene, proxy).unwrap_or(IDENTITY));
                        instances.push(proxy);
                        varies.matrices |= self.world_might_vary(scene, proxy);
                    }
                }
                ItemSource::PointInstancer {
                    instancer,
                    index,
                    prim,
                } => {
                    let Some(view) = PointInstancer::get(scene, instancer) else {
                        return false;
                    };
                    let Some(prototype) = view
                        .prototypes()
                        .get(index as usize)
                        .map(|target| target.prim_path())
                    else {
                        return false;
                    };
                    if !under(scene, prim, prototype)
                        || scene.stage().prim(prim, scene.store()).is_none()
                    {
                        return false;
                    }
                    depends = alloc::vec![instancer, prototype, prim];
                    link_paths.push(instancer);
                    if shown(self, instancer) {
                        // The prim's world chain covers its transform
                        // relative to the prototype and the instancer's.
                        varies.matrices = inputs_might_vary(scene, instancer, INSTANCER_INPUTS)
                            || self.world_might_vary(scene, instancer)
                            || (prim != prototype && self.world_might_vary(scene, prim));
                        let placed = view.compute_instance_transforms(
                            time,
                            time,
                            InstanceTransformOptions::default(),
                        );
                        let world = self
                            .xforms
                            .local_to_world(scene, instancer)
                            .unwrap_or(IDENTITY);
                        let inner = if prim == prototype {
                            IDENTITY
                        } else {
                            self.xforms
                                .relative_transform(scene, prim, prototype)
                                .map_or(IDENTITY, |relative| relative.matrix)
                        };
                        for instance in placed.unwrap_or_default() {
                            if instance.prototype_index != index as usize {
                                continue;
                            }
                            gather.work.matrices_computed += 1;
                            matrices.push(multiply(&multiply(&inner, &instance.matrix), &world));
                            ids.push(instance.id);
                        }
                    }
                }
            }
            if !new {
                if matrices != item.matrices || ids != item.ids || instances != item.instances {
                    gather.matrices.insert(id);
                }
                if ids != item.ids {
                    let before: BTreeSet<i64> = item.ids.iter().copied().collect();
                    let after: BTreeSet<i64> = ids.iter().copied().collect();
                    let instance = |id_of: &i64| ItemInstance {
                        item: id,
                        id: *id_of,
                    };
                    gather
                        .instances_added
                        .extend(after.difference(&before).map(instance));
                    gather
                        .instances_removed
                        .extend(before.difference(&after).map(instance));
                }
                if matrices.is_empty() != item.matrices.is_empty() {
                    gather.visibility.insert(id);
                }
            }
            item.matrices = matrices;
            item.instances = instances;
            item.ids = ids;
            item.link_paths = link_paths;
        }

        // Geometry, or a stand-in.
        let standin = matches!(source, ItemSource::DrawMode { .. });
        if what.geometry || new || (standin && what.standin) {
            let Some(key) = self.read_geometry(scene, &item, gather) else {
                if !new {
                    self.release(item.buffer, gather);
                }
                return false;
            };
            if key != item.buffer {
                if !new {
                    gather.rebound.insert(id);
                    self.release(item.buffer, gather);
                }
                if let Some(buffer) = self.buffers.get_mut(&key) {
                    buffer.users += 1;
                }
                item.buffer = key;
            }
            varies.geometry = if standin {
                inputs_might_vary(scene, item.prim, STANDIN_INPUTS)
            } else {
                geometry_might_vary(scene, item.prim, self.buffers.get(&key))
            };
        }

        // Materials.
        if what.material || what.geometry || new {
            // A prototype's group binds its material by definition.
            let material = match source {
                ItemSource::Prototype { material, .. } => material,
                // A stand-in draws its own material, whatever the model binds.
                ItemSource::DrawMode { .. } => None,
                _ => gather
                    .binding_pass
                    .material(&self.bindings, scene, item.prim),
            };
            let subsets: Vec<Option<PathId>> = self
                .buffers
                .get(&item.buffer)
                .map(|buffer| {
                    buffer
                        .subsets
                        .iter()
                        .map(|&subset| gather.binding_pass.material(&self.bindings, scene, subset))
                        .collect()
                })
                .unwrap_or_default();
            let double_sided = !matches!(source, ItemSource::DrawMode { .. })
                && layerstack_schemas::usd_geom::Gprim::get(scene, item.prim)
                    .and_then(|gprim| gprim.double_sided())
                    == Some(true);
            if !new
                && (material != item.material
                    || subsets != item.subset_materials
                    || double_sided != item.double_sided)
            {
                gather.materials.insert(id);
            }
            item.material = material;
            item.subset_materials = subsets;
            item.double_sided = double_sided;
        }
        if let Some(buffer) = self.buffers.get(&item.buffer) {
            for &subset in &buffer.subsets {
                if !depends.contains(&subset) {
                    depends.push(subset);
                }
            }
        }
        if previous.is_none() {
            self.keys.insert(source, id);
        }
        if self
            .entries
            .get(&id)
            .is_none_or(|old| old.depends != depends)
        {
            let paths = scene.store().paths();
            if let Some(old) = self.entries.get(&id) {
                let kept: HashSet<_> = depends.iter().copied().collect();
                for &path in &old.depends {
                    if kept.contains(&path) {
                        continue;
                    }
                    self.dependencies.remove(paths, path, id);
                    gather.released.push(path);
                }
            }
            for &path in &depends {
                self.dependencies.insert(paths, path, id);
                gather.binding_pass.retain(&mut self.bindings, scene, path);
            }
        }
        track_animation(&mut self.animated, id, varies);
        self.entries.insert(
            id,
            Entry {
                item,
                depends,
                varies,
            },
        );
        true
    }

    /// What a property's change may change of the items under its prim
    /// ([`property_dirt`]); a texture coordinate set a buffer is drawn
    /// with (`primvars:<name>` and its `:indices`) is geometry too.
    fn property_dirt(&self, name: &str, work: &mut DrawWork) -> Dirty {
        let mut dirty = property_dirt(name);
        if let Some(set) = name.strip_prefix("primvars:") {
            let set = set.strip_suffix(":indices").unwrap_or(set);
            work.channel_lookups += 1;
            dirty.geometry |= self.uv_users.contains_key(set);
        }
        dirty
    }

    /// Whether the prim's local-to-world transform might differ at another
    /// time ([`XformCache::local_to_world_might_vary`]).
    fn world_might_vary(&mut self, scene: &Scene<'_>, path: PathId) -> bool {
        self.xforms
            .local_to_world_might_vary(scene, path)
            .unwrap_or(false)
    }

    fn repack_mesh(
        buffer: &mut DrawBuffers,
        mesh: &StageMesh,
        input: &MeshInput<'_>,
        options: &MeshOptions,
        work: &mut DrawWork,
    ) {
        let plan = buffer.plan.as_mut().expect("mesh plan");
        let old = buffer.mesh.as_ref().expect("source mesh");
        // Ear clipping depends on positions. Reuse only an unchanged
        // source surface and identical subset assignment.
        if plan.report().topology_problem.is_none()
            && plan.same_topology(&input.topology)
            && old.topology().subdivision_scheme == mesh.topology().subdivision_scheme
            && old.input().subsets == input.subsets
            && old.same_points(mesh)
        {
            plan.repack(input);
            work.repacks += 1;
        } else {
            *plan = MeshPlan::with_surface(input, options);
            work.triangulations += 1;
        }
        buffer.buffers = plan.buffers(input).expect("its own input");
        buffer.revision += 1;
        buffer.subsets = mesh.subset_paths().to_vec();
    }

    /// The buffer `item` draws, read again: kept, refilled or rebuilt in
    /// place for a mesh, shared or tessellated for a shape. `None` when
    /// the prim draws nothing.
    fn read_geometry(
        &mut self,
        scene: &Scene<'_>,
        item: &DrawItem,
        gather: &mut Gather,
    ) -> Option<BufferKey> {
        let time = self.options.time;
        if let ItemSource::DrawMode { path } = item.source {
            return self.read_standin(scene, path, gather);
        }
        match gprim(scene, item.prim)? {
            Gprim::Mesh => {
                let uv_sets = match self.mesh_buffers.get(&item.prim) {
                    Some(key) => self.buffers[key].uv_sets.clone(),
                    None => self.uv_sets_for(scene, item, gather),
                };
                let mesh = StageMesh::read_with_uv_sets(scene, item.prim, time, &uv_sets)?;
                let sets = mesh.uv_sets();
                if let Some(&key) = self.mesh_buffers.get(&item.prim) {
                    let buffer = self.buffers.get_mut(&key).expect("a kept buffer");
                    let old = buffer.mesh.as_ref().expect("a mesh's buffer");
                    let plan = buffer.plan.as_ref().expect("a mesh's buffer");
                    let input = MeshInput {
                        uv_sets: &sets,
                        ..mesh.input()
                    };
                    let same_shape = plan.same_topology(&input.topology)
                        && old.topology().subdivision_scheme == mesh.topology().subdivision_scheme
                        && old.input().subsets == input.subsets;
                    if same_shape && old.same_values(&mesh) {
                        buffer.subsets = mesh.subset_paths().to_vec();
                        gather.work.buffers_reused += 1;
                        drop(sets);
                        buffer.mesh = Some(mesh);
                        return Some(key);
                    }
                    if same_shape {
                        let old_sets = old.uv_sets();
                        let old_input = MeshInput {
                            uv_sets: &old_sets,
                            ..old.input()
                        };
                        let refilled = plan.can_refill(&old_input, &input)
                            && if old.same_primvars(&mesh) {
                                // Refill checks the inputs before mutating. Keep the index
                                // and material arrays in place on the animation path.
                                plan.refill(
                                    &mut buffer.buffers,
                                    input.points,
                                    input.normals.as_ref(),
                                )
                                .is_ok()
                            } else if let Ok(filled) = plan.buffers(&input) {
                                buffer.buffers = filled;
                                true
                            } else {
                                false
                            };
                        if refilled {
                            gather.work.refills += 1;
                            gather.refilled.insert(key);
                            buffer.revision += 1;
                            buffer.subsets = mesh.subset_paths().to_vec();
                            drop(sets);
                            buffer.mesh = Some(mesh);
                            return Some(key);
                        }
                    }
                    Self::repack_mesh(buffer, &mesh, &input, &self.options.mesh, &mut gather.work);
                    gather.rebuilt.insert(key);
                    drop(sets);
                    buffer.mesh = Some(mesh);
                    return Some(key);
                }
                let input = MeshInput {
                    uv_sets: &sets,
                    ..mesh.input()
                };
                let plan = MeshPlan::with_surface(&input, &self.options.mesh);
                gather.work.triangulations += 1;
                let key = self.next_key();
                gather.buffers_added.insert(key);
                remember_uvs(&mut self.uv_users, &uv_sets);
                self.buffers.insert(
                    key,
                    DrawBuffers {
                        key,
                        prim: item.prim,
                        buffers: plan.buffers(&input).expect("its own input"),
                        subsets: mesh.subset_paths().to_vec(),
                        revision: 0,
                        shape: None,
                        plan: Some(plan),
                        mesh: None,
                        curves: None,
                        points: None,
                        standin: None,
                        curve_plan: None,
                        stage_points: None,
                        uv_sets,
                        users: 0,
                    },
                );
                drop(sets);
                if let Some(buffer) = self.buffers.get_mut(&key) {
                    buffer.mesh = Some(mesh);
                }
                self.mesh_buffers.insert(item.prim, key);
                Some(key)
            }
            Gprim::Shape => {
                let shape = read_shape(scene, item.prim, time)?;
                let shape_key = shape_key(&shape);
                if let Some(&key) = self.shape_buffers.get(&shape_key) {
                    if key == item.buffer {
                        gather.work.buffers_reused += 1;
                    }
                    return Some(key);
                }
                gather.work.tessellations += 1;
                let key = self.next_key();
                gather.buffers_added.insert(key);
                self.buffers.insert(
                    key,
                    DrawBuffers {
                        key,
                        prim: item.prim,
                        buffers: tessellate(&shape, &self.options.tessellation),
                        subsets: Vec::new(),
                        revision: 0,
                        shape: Some(shape),
                        plan: None,
                        mesh: None,
                        curves: None,
                        points: None,
                        standin: None,
                        curve_plan: None,
                        stage_points: None,
                        uv_sets: Vec::new(),
                        users: 0,
                    },
                );
                self.shape_buffers.insert(shape_key, key);
                Some(key)
            }
            Gprim::Curves => self.read_curves(scene, item.prim, gather),
            Gprim::Points => self.read_points(scene, item.prim, gather),
        }
    }

    /// Reads curves: the kept plan refills when the topology holds, a new
    /// plan lays them out when it does not.
    fn read_curves(
        &mut self,
        scene: &Scene<'_>,
        prim: PathId,
        gather: &mut Gather,
    ) -> Option<BufferKey> {
        let curves = StageCurves::read(scene, prim, self.options.time)?;
        let options = self.options.curves;
        let fill = |plan: &CurvesPlan, curves: &StageCurves| {
            let mut filled = plan
                .buffers(&curves.input())
                .expect("the plan's own topology");
            let swept = filled.swept.take().unwrap_or_default();
            (filled, swept)
        };
        if let Some(&key) = self.mesh_buffers.get(&prim) {
            let buffer = self.buffers.get_mut(&key).expect("a kept buffer");
            let (plan, old) = buffer.curve_plan.as_ref().expect("a curves buffer");
            if old.same_values(&curves) {
                gather.work.buffers_reused += 1;
                return Some(key);
            }
            let plan = if plan.same_topology(&curves.input()) {
                gather.work.refills += 1;
                gather.work.curves_refilled += 1;
                gather.refilled.insert(key);
                plan.clone()
            } else {
                gather.work.curves_laid_out += 1;
                gather.rebuilt.insert(key);
                CurvesPlan::new(&curves.input(), &options)
            };
            let (filled, swept) = fill(&plan, &curves);
            buffer.curves = Some(filled);
            buffer.buffers = swept;
            buffer.revision += 1;
            buffer.curve_plan = Some((plan, curves));
            return Some(key);
        }
        let plan = CurvesPlan::new(&curves.input(), &options);
        gather.work.curves_laid_out += 1;
        let (filled, swept) = fill(&plan, &curves);
        let key = self.next_key();
        gather.buffers_added.insert(key);
        self.buffers.insert(
            key,
            DrawBuffers {
                key,
                prim,
                buffers: swept,
                subsets: Vec::new(),
                revision: 0,
                shape: None,
                plan: None,
                mesh: None,
                curves: Some(filled),
                points: None,
                standin: None,
                curve_plan: Some((plan, curves)),
                stage_points: None,
                uv_sets: Vec::new(),
                users: 0,
            },
        );
        self.mesh_buffers.insert(prim, key);
        Some(key)
    }

    /// Reads points: filled again for new values of as many points, read
    /// anew when their count changes.
    fn read_points(
        &mut self,
        scene: &Scene<'_>,
        prim: PathId,
        gather: &mut Gather,
    ) -> Option<BufferKey> {
        let points = StagePoints::read(scene, prim, self.options.time)?;
        let filled = fill_points(&points.input());
        let shape = match self.options.points {
            PointStyle::Sprites => MeshBuffers::default(),
            PointStyle::Shapes => point_shape(filled.report.shape, &self.options.tessellation),
        };
        if let Some(&key) = self.mesh_buffers.get(&prim) {
            let buffer = self.buffers.get_mut(&key).expect("a kept buffer");
            let old = buffer.stage_points.as_ref().expect("a points buffer");
            if old.same_values(&points) {
                gather.work.buffers_reused += 1;
                return Some(key);
            }
            let previous = buffer.points.as_ref().expect("a points buffer");
            if previous.positions.len() == filled.positions.len()
                && previous.report.shape == filled.report.shape
                && previous.normals.is_some() == filled.normals.is_some()
                && previous.colors.is_some() == filled.colors.is_some()
                && previous.opacities.is_some() == filled.opacities.is_some()
            {
                gather.work.refills += 1;
                gather.work.points_refilled += 1;
                gather.refilled.insert(key);
            } else {
                gather.work.points_rebuilt += 1;
                gather.rebuilt.insert(key);
                buffer.buffers = shape;
            }
            buffer.points = Some(filled);
            buffer.revision += 1;
            buffer.stage_points = Some(points);
            return Some(key);
        }
        gather.work.points_rebuilt += 1;
        let key = self.next_key();
        gather.buffers_added.insert(key);
        self.buffers.insert(
            key,
            DrawBuffers {
                key,
                prim,
                buffers: shape,
                subsets: Vec::new(),
                revision: 0,
                shape: None,
                plan: None,
                mesh: None,
                curves: None,
                points: Some(filled),
                standin: None,
                curve_plan: None,
                stage_points: Some(points),
                uv_sets: Vec::new(),
                users: 0,
            },
        );
        self.mesh_buffers.insert(prim, key);
        Some(key)
    }

    /// Reads the stand-in of the model at `path`: kept when what it is built
    /// from is unchanged, refilled in place when not.
    fn read_standin(
        &mut self,
        scene: &Scene<'_>,
        path: PathId,
        gather: &mut Gather,
    ) -> Option<BufferKey> {
        let mode = standin_mode(
            scene,
            path,
            flattened_draw_mode(scene, path, inherited_draw_mode(scene, path)),
        )?;
        let read = read_standin(scene, path, mode, self.options.time);
        gather.work.standins_read += 1;
        if let Some(&key) = self.standin_buffers.get(&path) {
            let buffer = self.buffers.get_mut(&key).expect("a kept buffer");
            if buffer.standin.as_ref() == Some(&read) {
                gather.work.buffers_reused += 1;
            } else {
                buffer.standin = Some(read);
                buffer.revision += 1;
                gather.refilled.insert(key);
            }
            return Some(key);
        }
        let key = self.next_key();
        gather.buffers_added.insert(key);
        self.buffers.insert(
            key,
            DrawBuffers {
                key,
                prim: path,
                buffers: MeshBuffers::default(),
                subsets: Vec::new(),
                revision: 0,
                shape: None,
                plan: None,
                mesh: None,
                curves: None,
                points: None,
                standin: Some(read),
                curve_plan: None,
                stage_points: None,
                uv_sets: Vec::new(),
                users: 0,
            },
        );
        self.standin_buffers.insert(path, key);
        Some(key)
    }

    fn next_key(&mut self) -> BufferKey {
        let key = BufferKey(self.next_buffer);
        self.next_buffer += 1;
        key
    }

    /// One item fewer draws `key`: freed when it was the last.
    fn release(&mut self, key: BufferKey, gather: &mut Gather) {
        let Some(buffer) = self.buffers.get_mut(&key) else {
            return;
        };
        buffer.users = buffer.users.saturating_sub(1);
        if buffer.users > 0 {
            return;
        }
        let buffer = self.buffers.remove(&key).expect("present");
        forget_uvs(&mut self.uv_users, &buffer.uv_sets);
        match &buffer.shape {
            Some(shape) => {
                self.shape_buffers.remove(&shape_key(shape));
            }
            None if buffer.standin.is_some() => {
                self.standin_buffers.remove(&buffer.prim);
            }
            None => {
                self.mesh_buffers.remove(&buffer.prim);
            }
        }
        gather.freed.insert(key);
        gather.buffers_added.remove(&key);
    }

    fn remove(&mut self, scene: &Scene<'_>, id: ItemId, gather: &mut Gather) {
        let Some(entry) = self.entries.remove(&id) else {
            return;
        };
        self.animated.remove(&id);
        for path in entry.depends {
            self.dependencies.remove(scene.store().paths(), path, id);
            gather.released.push(path);
        }
        self.keys.remove(&entry.item.source);
        self.release(entry.item.buffer, gather);
        if !gather.added.remove(&id) {
            gather.removed.insert(id);
        }
    }
}

/// The instances of the point instancers read in one diff, by instancer,
/// computed once for all the lights they place.
type Placements = HashMap<PathId, Option<Placed>>;

/// A point instancer's prototypes and its unmasked instances, by
/// [`InstanceId`]: their prototype index and matrix.
struct Placed {
    prototypes: Vec<PathId>,
    instances: HashMap<InstanceId, (usize, [[f64; 4]; 4])>,
}

/// The prototypes of the point instancer at `instancer` and its unmasked
/// instances at `time`; `None` when it is not one, or its arrays place
/// nothing.
fn place_instances(scene: &Scene<'_>, instancer: PathId, time: Time) -> Option<Placed> {
    let view = PointInstancer::get(scene, instancer)?;
    let instances = view
        .compute_instance_transforms(time, time, InstanceTransformOptions::default())
        .ok()?;
    let ids = instance_ids(&view, time, &instances);
    Some(Placed {
        prototypes: view
            .prototypes()
            .iter()
            .map(|target| target.prim_path())
            .collect(),
        instances: ids
            .into_iter()
            .zip(instances)
            .map(|(id, placed)| (id, (placed.prototype_index, placed.matrix)))
            .collect(),
    })
}

/// The [`InstanceId`] of each of `placed`, a point instancer's unmasked
/// instances at `time`: their `ids` entries when it authors `ids` and
/// they are distinct, their array positions otherwise.
fn instance_ids(
    view: &PointInstancer<'_>,
    time: Time,
    placed: &[InstanceTransform],
) -> Vec<InstanceId> {
    let authored = view.ids_at(time).is_some() && {
        let mut seen = HashSet::with_capacity(placed.len());
        placed.iter().all(|instance| seen.insert(instance.id))
    };
    placed
        .iter()
        .map(|instance| {
            if authored {
                InstanceId::Authored(instance.id)
            } else {
                InstanceId::Index(count(instance.index))
            }
        })
        .collect()
}

const IDENTITY: [[f64; 4]; 4] = [
    [1.0, 0.0, 0.0, 0.0],
    [0.0, 1.0, 0.0, 0.0],
    [0.0, 0.0, 1.0, 0.0],
    [0.0, 0.0, 0.0, 1.0],
];

/// `a * b`, row-vector matrices: `a` applies first.
fn multiply(a: &[[f64; 4]; 4], b: &[[f64; 4]; 4]) -> [[f64; 4]; 4] {
    let mut out = [[0.0; 4]; 4];
    for (row, out_row) in out.iter_mut().enumerate() {
        for (column, value) in out_row.iter_mut().enumerate() {
            *value = (0..4).map(|k| a[row][k] * b[k][column]).sum();
        }
    }
    out
}

/// Whether the geometry `prim` draws into `buffer` might differ at another
/// time: its geometry's attributes, its face subsets', or a texture
/// coordinate set the buffer draws.
fn geometry_might_vary(scene: &Scene<'_>, prim: PathId, buffer: Option<&DrawBuffers>) -> bool {
    inputs_might_vary(scene, prim, GEOMETRY_INPUTS)
        || [
            (
                "displayColor",
                ["primvars:displayColor", "primvars:displayColor:indices"],
            ),
            (
                "displayOpacity",
                ["primvars:displayOpacity", "primvars:displayOpacity:indices"],
            ),
        ]
        .iter()
        .any(|(name, inputs)| {
            PrimView::new(*scene, prim)
                .find_primvar_with_inheritance(name)
                .is_some_and(|field| {
                    let at = field.property().prim_path();
                    at != prim && inputs_might_vary(scene, at, inputs)
                })
        })
        || buffer.is_some_and(|buffer| {
            buffer
                .subsets
                .iter()
                .any(|&subset| inputs_might_vary(scene, subset, SUBSET_INPUTS))
                || buffer.uv_sets.iter().any(|name| {
                    let primvar = alloc::format!("primvars:{name}");
                    let indices = alloc::format!("primvars:{name}:indices");
                    inputs_might_vary(scene, prim, &[&primvar, &indices])
                })
        })
}

/// The texture coordinate sets besides `st` a material's textures read
/// (their `UsdPrimvarReader_float2`'s `varname`).
fn uv_sets_read(material: &MaterialItem) -> impl Iterator<Item = String> + '_ {
    material
        .textures
        .iter()
        .filter_map(|texture| texture.coordinates.primvar.clone())
        .filter(|name| name != "st")
}

/// The path an item is discovered at.
fn source_path(source: &ItemSource) -> PathId {
    match *source {
        ItemSource::Gprim { path } | ItemSource::DrawMode { path } => path,
        ItemSource::Prototype { prim, .. } | ItemSource::PointInstancer { prim, .. } => prim,
    }
}

/// The draw mode the prim at `path` resolves to, given `inherited`, its
/// parent's: its own `model:drawMode` when it has `GeomModelAPI` applied
/// and that is not `inherited` (the attribute's fallback), else its
/// parent's. `None` when no prim above authors one.
///
/// OpenUSD 26.11 resolves it this way for Hydra: only a prim with the API
/// applied has a `geomModel` data source
/// (`UsdImagingGeomModelAPIAdapter`), and
/// `UsdImagingFlattenedGeomModelDataSourceProvider` inherits `drawMode`
/// down every prim, models or not. `UsdGeomModelAPI::ComputeModelDrawMode`
/// differs: it reads the attribute on models only, applied or not.
fn flattened_draw_mode(
    scene: &Scene<'_>,
    path: PathId,
    inherited: Option<GeomModelApiModelDrawMode>,
) -> Option<GeomModelApiModelDrawMode> {
    let own = GeomModelApi::get(scene, path).and_then(|api| api.model_draw_mode());
    match own {
        Some(GeomModelApiModelDrawMode::Inherited) | None => inherited,
        Some(GeomModelApiModelDrawMode::Other(token)) if token.is_empty() => inherited,
        Some(mode) => Some(mode),
    }
}

/// The draw mode the parent of the prim at `path` resolves to
/// ([`flattened_draw_mode`]): the nearest ancestor's own.
fn inherited_draw_mode(scene: &Scene<'_>, path: PathId) -> Option<GeomModelApiModelDrawMode> {
    let mut at = parent(scene, path);
    while let Some(current) = at {
        if let Some(mode) = flattened_draw_mode(scene, current, None) {
            return Some(mode);
        }
        at = parent(scene, current);
    }
    None
}

/// The stand-in the prim at `path` is drawn by, its draw mode resolving to
/// `mode`: `origin`, `bounds` or `cards` on a prim with `GeomModelAPI`
/// applied that applies its draw mode. It applies it when it authors
/// `model:applyDrawMode = true`, or authors none and its kind is a
/// `component` (`UsdModelAPI::IsKind`).
///
/// OpenUSD 26.11: `UsdImagingDrawModeSceneIndex` (`_GetDrawMode`,
/// `_RecursePrims`) and `UsdImaging_GetDrawModeStandin`, with the
/// component fallback the schema documents for `model:drawMode` and
/// `UsdImagingDelegate::_IsDrawModeApplied` implements. (The scene index's
/// `UsdImagingGeomModelAPIAdapter` overlays `applyDrawMode = true` on a
/// component even over an authored `false`, against the schema; stagehand
/// keeps the authored value.)
fn standin_mode(
    scene: &Scene<'_>,
    path: PathId,
    mode: Option<GeomModelApiModelDrawMode>,
) -> Option<DrawMode> {
    let mode = DrawMode::from_token(mode?.as_str())?;
    GeomModelApi::get(scene, path)?;
    let authored = scene
        .stage()
        .prim(path, scene.store())?
        .attribute("model:applyDrawMode")
        .and_then(|attribute| attribute.authored_value(Time::Default))
        .and_then(|resolved| match resolved.value {
            layerstack::Value::Bool(apply) => Some(apply),
            _ => None,
        });
    let applies = authored.unwrap_or_else(|| {
        scene.kind(path).is_some_and(|kind| {
            scene
                .kinds()
                .is_a(kind, layerstack_schemas::kind::COMPONENT)
        })
    });
    applies.then_some(mode)
}

/// The model's extent as Hydra's stand-in reads it: its authored `extent`
/// when it is a `Boundable`, else the union of its `extentsHint` for the
/// `default`, `render` and `proxy` purposes it lists. `None` when it has
/// neither, or they bound nothing.
///
/// OpenUSD 26.11: `UsdImagingExtentResolvingSceneIndex` with the purposes
/// `_ExtentResolvingSceneIndexCreateArgs` (`sceneIndices.cpp`) gives it,
/// and `UsdImagingDataSourceExtentsHint` (one extent per purpose, in
/// `default`, `render`, `proxy`, `guide` order).
fn standin_extent(scene: &Scene<'_>, path: PathId, time: Time) -> Option<[[f32; 3]; 2]> {
    if scene.is_a(path, "Boundable")
        && let Some(extent) = layerstack_schemas::usd_geom::Boundable::get(scene, path)
            .and_then(|boundable| boundable.extent_at(time))
        && let [min, max] = extent.as_slice()
    {
        return Some([*min, *max]);
    }
    let hint = GeomModelApi::from_prim_unchecked(PrimView::new(*scene, path)).extents_hint(time)?;
    let mut min = [f32::MAX; 3];
    let mut max = [f32::MIN; 3];
    for [low, high] in hint.iter().take(3) {
        for axis in 0..3 {
            min[axis] = min[axis].min(low[axis]);
            max[axis] = max[axis].max(high[axis]);
        }
    }
    (0..3)
        .all(|axis| min[axis] <= max[axis])
        .then_some([min, max])
}

/// Reads the stand-in of the model at `path`, drawn in `mode`, at `time`.
///
/// OpenUSD 26.11: `UsdImaging_DrawModeStandin` (`drawModeStandin.cpp`);
/// `model:cardVisibility` is inherited as `model:drawMode` is
/// (`UsdImagingFlattenedGeomModelDataSourceProvider`), and `simple` hides
/// the cards facing the stage's `upAxis` (`_CardsDataCache::_SchemaValues`).
fn read_standin(scene: &Scene<'_>, path: PathId, mode: DrawMode, time: Time) -> StandinBuffers {
    let api = GeomModelApi::from_prim_unchecked(PrimView::new(*scene, path));
    let card_geometry = api
        .model_card_geometry()
        .map_or(CardGeometry::Cross, |geometry| match geometry {
            GeomModelApiModelCardGeometry::Box => CardGeometry::Box,
            GeomModelApiModelCardGeometry::FromTexture => CardGeometry::FromTexture,
            _ => CardGeometry::Cross,
        });
    let mut visibility = None;
    let mut at = Some(path);
    while let Some(current) = at {
        let own = GeomModelApi::get(scene, current).and_then(|api| api.model_card_visibility());
        match own {
            Some(GeomModelApiModelCardVisibility::Inherited) | None => {}
            Some(own) => {
                visibility = Some(own);
                break;
            }
        }
        at = parent(scene, current);
    }
    let hidden_axis = match visibility {
        Some(GeomModelApiModelCardVisibility::Simple) => {
            crate::shapes::Axis::from_token(scene.metadata().up_axis().unwrap_or("Y"))
        }
        _ => None,
    };
    let textures: [Option<TextureFile>; 6] = CardFace::ALL.map(|face| {
        let name = scene.store().tokens().lookup(face.texture_attribute())?;
        AssetReference::read(scene, layerstack::PropertyPath::new(path, name), time)
            .ok()
            .flatten()
            .filter(|asset| !asset.asset_path.is_empty())
            .map(|asset| texture_file(scene, &asset))
    });
    let input = StandinInput {
        mode,
        extent: standin_extent(scene, path, time),
        card_geometry,
        textures: textures.each_ref().map(Option::is_some),
        hidden_axis,
    };
    StandinBuffers {
        standin: draw_mode_standin(&input),
        input,
        color: api.model_draw_mode_color().unwrap_or([0.18; 3]),
        textures,
    }
}

/// The parent prim's path; `None` for the pseudo-root.
fn parent(scene: &Scene<'_>, path: PathId) -> Option<PathId> {
    scene.store().paths().parent(path)
}

/// Whether `path` is `root` or beneath it.
pub(crate) use crate::dependencies::under;

/// `UsdGeomPrimvarsAPI::FindPrimvarWithInheritance`. An opinion below
/// the root belongs to the shared prototype. At or above the root,
/// group by source, since even equal samples may diverge at another time.
fn display_sources(
    scene: &Scene<'_>,
    proxy: PathId,
    root: PathId,
    kind: Gprim,
) -> [Option<PathId>; 2] {
    let view = PrimView::new(*scene, proxy);
    let external = |name| {
        let source = view
            .find_primvar_with_inheritance(name)?
            .property()
            .prim_path();
        (source == root || !under(scene, source, root)).then_some(source)
    };
    match kind {
        Gprim::Shape => [None, None],
        Gprim::Mesh => [external("displayColor"), None],
        Gprim::Curves | Gprim::Points => [external("displayColor"), external("displayOpacity")],
    }
}

/// Each native instance root's prototype's first instance root.
fn prototype_firsts(scene: &Scene<'_>) -> HashMap<PathId, PathId> {
    let mut firsts = HashMap::new();
    for prototype in scene.stage().prototypes() {
        if let Some(&first) = prototype.instances().first() {
            for &instance in prototype.instances() {
                firsts.insert(instance, first);
            }
        }
    }
    firsts
}

fn prototype_first(scene: &Scene<'_>, root: PathId) -> Option<PathId> {
    let id = scene.stage().prim(root, scene.store())?.prototype()?;
    scene.stage().prototype(id)?.instances().first().copied()
}

/// The nearest instance root above `path`.
fn instance_root(scene: &Scene<'_>, path: PathId) -> Option<PathId> {
    let stage = scene.stage();
    let mut at = parent(scene, path);
    while let Some(current) = at {
        if stage
            .prim(current, scene.store())
            .is_some_and(layerstack::Prim::is_instance)
        {
            return Some(current);
        }
        at = parent(scene, current);
    }
    None
}

/// The prim at `path` (under the instance root `first`) in each instance
/// of `roots`.
fn proxies(scene: &Scene<'_>, first: PathId, path: PathId, roots: &[PathId]) -> Vec<PathId> {
    let paths = scene.store().paths();
    let relative = paths
        .resolve(path)
        .strip_prefix(paths.resolve(first))
        .map(<[_]>::to_vec)
        .unwrap_or_default();
    roots
        .iter()
        .map(|&root| paths.intern(paths.resolve(root).join(&relative)))
        .collect()
}
