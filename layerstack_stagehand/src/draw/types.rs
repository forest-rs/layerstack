// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

use super::*;

/// Which `UsdGeomImageable` purposes a draw list draws.
///
/// The default draws `default` and `proxy`, as usdview shows a stage by
/// default.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "one switch per purpose the schema lists"
)]
pub struct Purposes {
    /// `default`.
    pub default: bool,
    /// `render`.
    pub render: bool,
    /// `proxy`.
    pub proxy: bool,
    /// `guide`.
    pub guide: bool,
}

impl Default for Purposes {
    fn default() -> Self {
        Self {
            default: true,
            render: false,
            proxy: true,
            guide: false,
        }
    }
}

impl Purposes {
    /// Whether `purpose` is drawn; a purpose the schema does not list is
    /// not.
    #[must_use]
    pub fn draws(&self, purpose: &ImageablePurpose) -> bool {
        match purpose {
            ImageablePurpose::Default => self.default,
            ImageablePurpose::Render => self.render,
            ImageablePurpose::Proxy => self.proxy,
            ImageablePurpose::Guide => self.guide,
            _ => false,
        }
    }
}

/// How a [`DrawList`] reads a stage. The default reads the default time
/// with the default purposes, mesh options and tessellation.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DrawOptions {
    /// The time read.
    pub time: Time,
    /// The purposes drawn.
    pub purposes: Purposes,
    /// How meshes are planned.
    pub mesh: MeshOptions,
    /// How implicit shapes are cut.
    pub tessellation: Tessellation,
    /// The render contexts whose material outputs are read, in order
    /// (`["mtlx"]` reads `outputs:mtlx:surface` first); the universal
    /// `outputs:surface` is read after them, or alone when empty
    /// (`UsdShadeMaterial::ComputeSurfaceSource`).
    pub render_contexts: &'static [&'static str],
    /// How curves are sampled and drawn: line segments, or swept into
    /// tubes and ribbons.
    pub curves: CurveOptions,
    /// How points are drawn.
    pub points: PointStyle,
}

/// How a [`DrawList`] draws `Points`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum PointStyle {
    /// Point sprites: [`DrawBuffers::points`] alone, and an empty
    /// [`DrawBuffers::buffers`].
    #[default]
    Sprites,
    /// Instanced shapes too: [`DrawBuffers::buffers`] holds the unit
    /// sphere, or, when normals are authored, the unit disc
    /// ([`crate::point_shape`] at [`DrawOptions::tessellation`]), for a
    /// renderer to draw at each point scaled by its width.
    Shapes,
}

impl Default for DrawOptions {
    fn default() -> Self {
        Self {
            time: Time::Default,
            purposes: Purposes::default(),
            mesh: MeshOptions::default(),
            tessellation: Tessellation::default(),
            render_contexts: &[],
            curves: CurveOptions::default(),
            points: PointStyle::Sprites,
        }
    }
}

/// An item's identity in a [`DrawList`]: stable while the item exists,
/// never reused for another.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ItemId(pub u32);

/// A retained buffer's identity in a [`DrawList`]: stable while any item
/// draws it, never reused for another.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BufferKey(pub u32);

/// One instance of a point instancer's item: the item, and the instance's
/// id ([`DrawItem::ids`]): its `ids` entry, or its position in the
/// instancer's arrays when `ids` is unauthored.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ItemInstance {
    /// The item.
    pub item: ItemId,
    /// The instance's id.
    pub id: i64,
}

/// What an item draws, and why its instances are grouped.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ItemSource {
    /// A gprim outside any instance, drawn once.
    Gprim {
        /// The gprim.
        path: PathId,
    },
    /// A gprim of a native instancing prototype, drawn once per instance
    /// that binds the same material: `prim` is the gprim in the
    /// prototype's first instance (`layerstack::Stage::prototypes`), and
    /// the item's [`DrawItem::instances`] are its instance proxies.
    /// Instances of one prototype bound to different materials are
    /// separate items, as Hydra splits them.
    Prototype {
        /// The gprim in the prototype's first instance.
        prim: PathId,
        /// The material its instances bind.
        material: Option<PathId>,
    },
    /// A gprim a `PointInstancer` places: one of its prototypes, or a
    /// gprim inside one, drawn once per instance of that prototype.
    PointInstancer {
        /// The instancer.
        instancer: PathId,
        /// The prototype's index in the instancer's `prototypes`.
        index: u32,
        /// The gprim: the prototype or a descendant of it.
        prim: PathId,
    },
    /// A model drawn by its draw mode instead of by what is beneath it: a
    /// prim with `GeomModelAPI` whose `model:drawMode` (its own, or
    /// inherited) is `origin`, `bounds` or `cards` and which applies it
    /// ([`DrawBuffers::standin`]). Nothing beneath it is drawn.
    DrawMode {
        /// The model.
        path: PathId,
    },
}

/// One instanced draw: a retained buffer at one or more world matrices.
#[derive(Clone, Debug, PartialEq)]
pub struct DrawItem {
    /// Its identity.
    pub id: ItemId,
    /// What it draws.
    pub source: ItemSource,
    /// The prim whose geometry, primvars and material are drawn.
    pub prim: PathId,
    /// The buffer drawn ([`DrawList::buffers`]).
    pub buffer: BufferKey,
    /// Each drawn instance's local-to-world matrix: row-vector, as
    /// OpenUSD's (`row[3]` is the translation). Empty when nothing of the
    /// item is drawn: it is [`Self::hidden`].
    pub matrices: Vec<[[f64; 4]; 4]>,
    /// Each drawn instance's prim, in step with [`Self::matrices`]: the
    /// gprim, or its instance proxies; empty for a point instancer.
    pub instances: Vec<PathId>,
    /// Each drawn instance's id (`ids`, else its position), in step with
    /// [`Self::matrices`], for a point instancer; empty otherwise.
    pub ids: Vec<i64>,
    /// The material bound to [`Self::prim`] (`preview` purpose, falling
    /// back to all-purpose bindings), if any.
    pub material: Option<PathId>,
    /// The material bound to each face subset, in the order of the
    /// buffer's [`DrawBuffers::subsets`].
    pub subset_materials: Vec<Option<PathId>>,
    /// Whether both sides of its surfaces are meant to be drawn and lit:
    /// [`Self::prim`]'s `doubleSided`, `false` when unauthored and for a
    /// stand-in. A renderer may cull a one-sided surface's back faces.
    ///
    /// OpenUSD: `UsdGeomGprim::GetDoubleSidedAttr`. Storm culls a one-sided
    /// gprim's back faces only when asked to
    /// (`HdCullStyleBackUnlessDoubleSided`, usdview's "Cull Backfaces").
    pub double_sided: bool,
    /// The paths light links are matched against ([`LinkTarget`]): the
    /// gprim; every instance proxy of a prototype's item, hidden ones
    /// included; the point instancer, for its items.
    pub link_paths: Vec<PathId>,
}

impl DrawItem {
    /// Whether nothing of it is drawn: invisible, of a purpose not drawn,
    /// or every instance masked. Its buffer is kept.
    #[must_use]
    pub fn hidden(&self) -> bool {
        self.matrices.is_empty()
    }
}

/// A retained buffer: a mesh's planned buffers or a shape's tessellation,
/// owned by the [`DrawList`] and lent to the caller.
#[derive(Clone, Debug)]
pub struct DrawBuffers {
    /// Its key.
    pub key: BufferKey,
    /// The prim it was read from: the mesh, or the first prim drawn with
    /// this shape.
    pub prim: PathId,
    /// The triangles drawn: a mesh's, a shape's, curves' swept tubes or
    /// ribbons, or the unit shape points are instanced as
    /// ([`PointStyle::Shapes`]); empty for curves drawn as lines and for
    /// point sprites.
    pub buffers: MeshBuffers,
    /// Curves' samples, line segments and report
    /// ([`crate::CurveBuffers`]), for `BasisCurves`, `NurbsCurves` and
    /// `HermiteCurves`; their swept triangles are [`Self::buffers`].
    pub curves: Option<CurveBuffers>,
    /// A `Points`' per-point positions, widths, colors and ids, and report.
    pub points: Option<PointBuffers>,
    /// A model's draw mode stand-in, for an [`ItemSource::DrawMode`] item:
    /// its lines or cards, color and card textures; its
    /// [`Self::buffers`] are empty.
    pub standin: Option<StandinBuffers>,
    /// The mesh's face subsets, in the order of their draw ranges.
    pub subsets: Vec<PathId>,
    /// Bumped each time the buffers are filled again or rebuilt.
    pub revision: u32,
    /// The shape tessellated, for a shape.
    pub shape: Option<Shape>,
    /// The mesh's plan, for a mesh.
    pub(super) plan: Option<MeshPlan>,
    /// The mesh as last read, for a mesh.
    pub(super) mesh: Option<StageMesh>,
    /// The curves' plan and the curves as last read, for curves.
    pub(super) curve_plan: Option<(CurvesPlan, StageCurves)>,
    /// The points as last read, for points.
    pub(super) stage_points: Option<StagePoints>,
    /// The texture coordinate sets besides `st` the materials its items
    /// bind read, sorted: those it was read with.
    pub(super) uv_sets: Vec<String>,
    /// Items drawing it.
    pub(super) users: u32,
}

/// A model's draw mode stand-in as read off the stage
/// ([`ItemSource::DrawMode`]).
#[derive(Clone, Debug, PartialEq)]
pub struct StandinBuffers {
    /// Its geometry, in the model's space.
    pub standin: Standin,
    /// What it was built from: the extent read (`extent`, else the
    /// `extentsHint` of the `default`, `render` and `proxy` purposes), the
    /// card geometry and which faces have textures.
    pub input: StandinInput,
    /// `model:drawModeColor`: the lines' color, and the cards' when no
    /// face has a texture or a texture cannot be read.
    pub color: [f32; 3],
    /// Each face's texture (`model:cardTexture*`), in [`CardFace::ALL`]
    /// order: the asset path anchored to the layer authoring it. Drawn
    /// with `clamp` wrapping, its color as the diffuse color and its alpha
    /// as the opacity, cut out below 0.1 (Hydra's card material,
    /// `_CardsSurfaceNode` and `_CardsTextureNode`).
    pub textures: [Option<TextureFile>; 6],
}

impl DrawBuffers {
    /// What the plan made of the mesh; `None` for a shape.
    #[must_use]
    pub fn report(&self) -> Option<&MeshReport> {
        self.plan.as_ref().map(MeshPlan::report)
    }

    /// Source mesh before vertex packing, including authored indices and
    /// interpolation. Shapes, curves and points have no source mesh.
    #[must_use]
    pub fn source_mesh(&self) -> Option<&StageMesh> {
        self.mesh.as_ref()
    }

    /// The mesh's triangulation in authored corner space, independent of
    /// how many vertices the preview material needs.
    #[must_use]
    pub fn surface(&self) -> Option<crate::MeshSurface<'_>> {
        self.plan.as_ref()?.surface()
    }

    /// Each vertex's source point, for a mesh ([`MeshPlan::vertex_points`]):
    /// how a renderer gathers per-point data, such as joint influences,
    /// into [`Self::buffers`]' vertex order. `None` for a shape, curves or
    /// points.
    #[must_use]
    pub fn vertex_points(&self) -> Option<&[u32]> {
        self.plan.as_ref().map(MeshPlan::vertex_points)
    }

    /// What the curves plan made of the curves, for curves: segments per
    /// curve, the evaluation and fallbacks, samples, primvars and notes.
    #[must_use]
    pub fn curves_report(&self) -> Option<&CurvesReport> {
        self.curves.as_ref().map(|curves| &curves.report)
    }

    /// What was made of the points, for points.
    #[must_use]
    pub fn points_report(&self) -> Option<&PointsReport> {
        self.points.as_ref().map(|points| &points.report)
    }
}

/// The work a [`DrawList`] did for one diff: what it read, reused,
/// recomputed or rebuilt. A caller verifies incrementality from these
/// counts without reading the list.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DrawWork {
    /// Material bindings evaluated, including unchanged results.
    pub binding_evaluations: u32,
    /// Namespace links and subscriptions visited routing changes to draw items.
    /// Multiple paths can reach the same item. Item reads are coalesced.
    pub dependency_visits: u32,
    /// Retained namespace links and subscriptions after the update.
    pub dependency_edges: u32,
    /// Local visibility and purpose evaluations for draw placements.
    /// Siblings reuse their shared ancestors within one update.
    pub visibility_reads: u32,
    /// Lookups of named primvars in the requested texture coordinate sets.
    pub channel_lookups: u32,
    /// Prims visited discovering items under resynced paths.
    pub prims_traversed: u32,
    /// Items a change reached, whose inputs were read again.
    pub items_read: u32,
    /// Items no change reached: nothing of them was read.
    pub items_untouched: u32,
    /// Items [`DrawList::set_time`] did not read because nothing they read
    /// might differ at another time; counted in [`Self::items_untouched`]
    /// too.
    pub items_time_invariant: u32,
    /// Point instancers whose instances, and the lights they place, were
    /// derived again: each one a change discovered, and each one
    /// [`DrawList::set_time`] read because which instances it places might
    /// differ at another time. One whose instances only move is not.
    pub instancers_rederived: u32,
    /// Instance world matrices computed.
    pub matrices_computed: u32,
    /// Local transforms the transform cache computed (the rest it reused).
    pub local_transforms: u32,
    /// Meshes read again and found unchanged: their buffers reused.
    pub buffers_reused: u32,
    /// Buffers filled again by a kept plan, for new points, normals or
    /// primvar values: no triangulation.
    pub refills: u32,
    /// Meshes planned: faces triangulated and vertices split. A new mesh,
    /// or a new topology, subset or primvar layout.
    pub triangulations: u32,
    /// Vertex layouts rebuilt from retained triangles without triangulating.
    pub repacks: u32,
    /// Implicit shapes tessellated.
    pub tessellations: u32,
    /// Cameras read: computed again.
    pub cameras_read: u32,
    /// Lights read again.
    pub lights_read: u32,
    /// Materials read: their networks captured and their records built.
    pub materials_read: u32,
    /// Curves filled again by their kept plan, for new points, widths,
    /// normals or colors: no layout. Counted in [`Self::refills`] too.
    pub curves_refilled: u32,
    /// Curves laid out: segments and samples planned, for new curves or a
    /// new `curveVertexCounts`, `type`, `basis`, `wrap`, `order`, `knots`
    /// or `ranges`.
    pub curves_laid_out: u32,
    /// Point sets filled again for new values of as many points. Counted
    /// in [`Self::refills`] too.
    pub points_refilled: u32,
    /// Point sets read anew: new, or their point count changed.
    pub points_rebuilt: u32,
    /// Light links (a light's `lightLink` or `shadowLink`) whose membership
    /// query was computed: a new light's, and those of lights whose link
    /// collections, or collections they read, a change reached.
    pub links_evaluated: u32,
    /// Targets classified against a link category (`IsPathIncluded`): a
    /// new category's every target, and each new target (or one of an item
    /// read again entirely) against each category.
    pub links_classified: u32,
    /// Draw mode stand-ins read ([`ItemSource::DrawMode`]): built anew or
    /// read again for a change of their inputs.
    pub standins_read: u32,
    /// Prims whose draw mode inputs changed (`model:drawMode`,
    /// `model:applyDrawMode`, `kind`, `apiSchemas`): which prims beneath
    /// each are drawn, or drawn by a stand-in, is discovered again.
    pub draw_mode_roots: u32,
}

/// What changed in a [`DrawList`] since the diff before, for a renderer to
/// apply instead of rebuilding: each list sorted, without duplicates.
///
/// An item in [`Self::added`] is in no other item list. A buffer's
/// changes are in the buffer lists: an item drawing a rebuilt or refilled
/// buffer is not listed for it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DrawDiff {
    /// New items.
    pub added: Vec<ItemId>,
    /// Items gone; their ids name nothing now.
    pub removed: Vec<ItemId>,
    /// Items whose matrices changed: moved, or instances shown or hidden.
    pub matrices: Vec<ItemId>,
    /// Items that became hidden or shown ([`DrawItem::hidden`]).
    pub visibility: Vec<ItemId>,
    /// Instances a point instancer's item draws now and did not before:
    /// new in its `protoIndices` or `ids`, unmasked, or shown. Their items
    /// are in [`Self::matrices`] too.
    pub instances_added: Vec<ItemInstance>,
    /// Instances a point instancer's item no longer draws: gone from its
    /// arrays, masked (`invisibleIds`, `inactiveIds`) or hidden. Their
    /// items are in [`Self::matrices`] too.
    pub instances_removed: Vec<ItemInstance>,
    /// Items whose bound materials, or whether they are drawn double-sided
    /// ([`DrawItem::double_sided`]), changed.
    pub materials: Vec<ItemId>,
    /// Items now drawing another buffer: a shape resized to one another
    /// item already draws, or newly tessellated.
    pub rebound: Vec<ItemId>,
    /// New buffers.
    pub buffers_added: Vec<BufferKey>,
    /// Buffers filled again by their kept plan: same indices, ranges and
    /// vertex count; positions, normals, `st` or colors rewritten.
    pub refilled: Vec<BufferKey>,
    /// Buffers planned again: new indices, ranges and vertices; also when
    /// the texture coordinate sets its items' materials read change
    /// ([`crate::MeshBuffers::uv_sets`]).
    pub rebuilt: Vec<BufferKey>,
    /// Buffers no item draws any more: dropped.
    pub freed: Vec<BufferKey>,
    /// New cameras.
    pub cameras_added: Vec<PathId>,
    /// Cameras gone.
    pub cameras_removed: Vec<PathId>,
    /// Cameras read again and found different: moved, or a lens changed.
    pub cameras_changed: Vec<PathId>,
    /// New lights.
    pub lights_added: Vec<LightId>,
    /// Lights gone.
    pub lights_removed: Vec<LightId>,
    /// Lights read again and found different.
    pub lights_changed: Vec<LightId>,
    /// Materials newly bound by an item.
    pub materials_added: Vec<PathId>,
    /// Materials no item binds any more, or no longer materials.
    pub materials_removed: Vec<PathId>,
    /// Materials read again and found different: an input, a connection,
    /// a texture's file or sampling changed.
    pub materials_changed: Vec<PathId>,
    /// Light links whose linked targets changed, by light and link
    /// ([`LinkChange`]); the light is in [`Self::lights_changed`] too when
    /// its category changed.
    pub links_changed: Vec<LinkChange>,
    /// The work done.
    pub work: DrawWork,
}

impl DrawDiff {
    /// Whether nothing changed.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.added.is_empty()
            && self.removed.is_empty()
            && self.matrices.is_empty()
            && self.visibility.is_empty()
            && self.instances_added.is_empty()
            && self.instances_removed.is_empty()
            && self.materials.is_empty()
            && self.rebound.is_empty()
            && self.buffers_added.is_empty()
            && self.refilled.is_empty()
            && self.rebuilt.is_empty()
            && self.freed.is_empty()
            && self.cameras_added.is_empty()
            && self.cameras_removed.is_empty()
            && self.cameras_changed.is_empty()
            && self.lights_added.is_empty()
            && self.lights_removed.is_empty()
            && self.lights_changed.is_empty()
            && self.materials_added.is_empty()
            && self.materials_removed.is_empty()
            && self.materials_changed.is_empty()
            && self.links_changed.is_empty()
    }
}
