// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! OpenUSD's schemas for `layerstack`.
//!
//! The schemas OpenUSD defines, as [`SchemaDefinition`](layerstack::SchemaDefinition)s
//! for a [`SchemaRegistry`]: typed schemas such as `Mesh`, `Material` and
//! `SphereLight`, and applied schemas such as `CollectionAPI` and
//! `MaterialBindingAPI`, with their properties, fallbacks, built-ins and
//! auto-applies. They are generated from OpenUSD's own schema definitions
//! (see [`OPENUSD_VERSION`]), so nothing is parsed at run time.
//!
//! Rustdoc search accepts native names such as `UsdGeomMesh` and
//! `UsdGeomMesh::GetFaceVertexCountsAttr`. Generated aliases are verified against
//! registered classes and source headers. Getters return resolved values rather
//! than C++ property handles; setters collect transactional authoring. Nearby
//! docs describe differences, including explicit retained cache control.
//!
//! ```
//! use std::sync::Arc;
//!
//! use layerstack::{InMemoryStore, StageOptions};
//!
//! let mut store = InMemoryStore::default();
//! let schemas = layerstack_schemas::openusd(store.tokens());
//! assert!(schemas.issues().is_empty());
//!
//! let mesh = store.tokens().intern("Mesh");
//! let gprim = store.tokens().intern("Gprim");
//! assert!(schemas.is_a(mesh, gprim));
//!
//! // Compose stages from `store` with them.
//! let options = StageOptions {
//!     schemas: Some(Arc::new(schemas)),
//!     ..StageOptions::default()
//! };
//! # let _ = options;
//! ```
//!
//! The registry's tokens are interned in the interner passed in, which must
//! be the one of the store whose stages use it: composition does not use a
//! registry built on another interner, and reports
//! `CompositionError::ForeignSchemaRegistry`.
//!
//! Pick domains with [`registry`], or add OpenUSD's schemas to a builder
//! that also registers your own with [`register`]. A domain always brings
//! the domains it depends on ([`Domain::dependencies`]): `UsdLux`'s lights
//! derive from `UsdGeom`'s `Boundable`.
//!
//! # Views
//!
//! Each domain's module ([`usd_geom`], [`usd_lux`], …) has a typed view of
//! every schema, which reads a composed prim through a [`Scene`] (a stage
//! composed with these schemas, and its store):
//!
//! - a typed schema's view (`Mesh`) is had with `get`, which checks `IsA`,
//!   and derefs to the view of the schema it inherits from, down to
//!   [`PrimView`]; an abstract schema's view (`Gprim`) reads any prim
//!   derived from it;
//! - a single-apply schema's view (`MaterialBindingApi`) is had with `get`,
//!   which checks `HasAPI`; a multiple-apply schema's (`CollectionApi`) with
//!   `get(scene, path, instance)`, or every applied instance with
//!   `instances`;
//! - getters return the resolved value, with the schema's fallback, as a
//!   Rust value, or `None` when there is none; `_at` getters read a varying
//!   attribute at a time code; relationship getters return their targets;
//! - a token attribute with `allowedTokens` reads as an enum with an
//!   `Other` variant for any other token;
//! - accessors are named for each property's `apiName`, snake-cased, else
//!   for its USD name without a multiple-apply schema's instance prefix.
//!
//! Vectors are arrays, quaternions `[i, j, k, r]`, halves `f32`, strings,
//! assets and path expressions `Arc<str>`, and matrices arrays of rows
//! (`m[row][column]`, translation in the last row, as USD stores them).
//! Matching numeric array getters retain `Arc<Vec<T>>` storage. Borrow with
//! `as_slice()` or explicitly copy with `as_ref().clone()` for a mutable vector.
//! Half and matrix representation conversions still materialize vectors.
//! Slice setters copy; `_owned` and `_shared` setters transfer numeric buffers.
//! Array getters also offer `try_*` methods taking [`Time`](layerstack::Time): `Ok(None)` means
//! absent, blocked or incompatible, while `Err` preserves retained decode failure.
//! Geometry importers can use `Primvar::validated_values` to consume indexed
//! data directly and `PointInstancer::prepare_instance_transforms` for bounded
//! output. With geometry and shading enabled, material subset queries combine
//! validation and binding resolution without allocating renderer draw ranges.
//! Computed motion, skinning, mesh topology and checked subset validation retain
//! numeric decode failures instead of reporting missing or empty input.
//! [`extent::ExtentProviders`] lets hosts register custom Boundable geometry;
//! bounds caches retain its stage dependencies and explicit external revision.
//!
//! With `usd-proc`, `procedural::Procedural` binds a `UsdProc` recipe to a
//! caller-supplied evaluator, tracks composed input reads and retains its result.
//! Evaluation never implicitly publishes output; use an explicit edit target
//! and, for polygon geometry, `GeneratedMesh::prepare`.
//! With `usd-geom`, [`GeneratedMesh::prepare`] validates complete polygon-mesh
//! snapshots before collecting creation or update through an explicit edit target.
//! For anything a view does not offer, read the property by its USD name
//! through the generic handle (`PrimView::prim`, then `Prim::attribute`):
//! `Attribute::get` returns the raw resolved value with its provenance.
//!
//! Every view has an edit handle (`MeshEdit`) whose setters author through
//! a [`SchemaEdit`], which collects a `Transaction` for one explicit edit
//! target. For importing into a fresh layer, [`LayerBatch`] writes the
//! registered declarations and supplied values directly into layer records.
//! Call the setter on the schema declaring the property, for example
//! `Cube::set_size(prim, 2.0)?` inside [`LayerBatch::define`]. A multiple-apply
//! setter takes a [`BatchApi`] from [`BatchPrim::apply`] instead of the prim.
//! [`SchemaEdit::apply_api`] applies registered API schemas by name,
//! including runtime codeless schemas without generated Rust types.
//! A handle is had only for a prim that exists, on the stage or
//! defined earlier in the edit: from a concrete schema's `define`, an
//! applied schema's `apply` (which fails with [`ApplySchemaError::CannotApply`]
//! for a missing prim), or `new`, which returns `Ok(None)` for one; a view
//! reads, and its prim's handle is had from the edit by the same path. A typed handle's `new` (`MeshEdit::new(&edit, path)`)
//! also requires the prim to be of the schema as the edit leaves it
//! ([`SchemaEdit::is_a`]), as the view's `get` does; for an untyped prim,
//! `MeshEdit::from_prim` of a [`PrimEdit::new`] handle still authors.
//! Each of these refuses, with [`CannotEdit`], a prim beneath a native
//! instance or in a prototype when the edit target is a local layer that
//! maps its path to itself, where OpenUSD refuses every authoring call
//! with a coding error: the prim is checked once, when the handle is had,
//! so a handle's setters never author an instance proxy and stay
//! infallible. [`SchemaEdit::can_edit`] asks without authoring.
//! No edit but [`SchemaEdit::override_prim`] (OpenUSD's `OverridePrim`)
//! manufactures an `over` for a missing prim; [`SchemaEdit::create_class_prim`]
//! makes a class (`CreateClassPrim`).
//! Relationship targets are stage paths, mapped through the edit target
//! (through a reference, `/Instance/Light` is authored as `/Asset/Light`);
//! one it does not map rejects the transaction when it is applied.
//!
//! The views are built on public items alone, so a schema library of one's
//! own gets views of the same shape from `layerstack_schemagen`
//! (`compile --rust`), registered with its [`table::SchemaTables`]:
//! [`PrimView`] and [`InstanceView`] read properties by USD name
//! ([`PrimView::read_value`], [`PrimView::read_value_at`],
//! [`PrimView::try_read_value`], [`PrimView::read_targets`]) with the
//! conversions of [`value`], and [`PrimEdit`] and [`InstanceEdit`] author
//! them ([`PrimEdit::write_value`], [`PrimEdit::write_targets`]). A view
//! wraps the view of its base schema with `from_prim_unchecked` (a
//! multiple-apply view an [`InstanceView`] with `from_instance_unchecked`),
//! which skips the `IsA` or `HasAPI` check of its `get`; an edit
//! handle wraps a [`PrimEdit`] with `from_prim` (or an [`InstanceEdit`]
//! with `from_instance`). A [`PrimEdit`] is had for a prim that exists and
//! the edit may author ([`PrimEdit::new`], [`SchemaEdit::define_prim`],
//! [`SchemaEdit::override_prim`], [`SchemaEdit::create_class_prim`],
//! [`SchemaEdit::apply_api`]), or with [`PrimEdit::from_path_unchecked`],
//! which checks neither.
//!
//! ```
//! use std::sync::Arc;
//!
//! use layerstack::edit::EditTarget;
//! use layerstack::{InMemoryStore, Layer, LayerId, LiveStage, StageOptions, Time};
//! use layerstack_schemas::usd_geom::{Mesh, MeshSubdivisionScheme};
//! use layerstack_schemas::{Scene, SchemaEdit};
//!
//! let mut store = InMemoryStore::default();
//! store.insert_layer(Layer::new(LayerId(1)));
//! let options = StageOptions {
//!     schemas: Some(Arc::new(layerstack_schemas::openusd(store.tokens()))),
//!     ..StageOptions::default()
//! };
//! let mut live = LiveStage::compose(&mut store, LayerId(1), options);
//! let path = store.path("/Ground");
//!
//! let mut edit = SchemaEdit::new(live.stage(), &mut store, EditTarget::for_layer(LayerId(1))).unwrap();
//! Mesh::define(&mut edit, path).expect("outside any instance")
//!     .set_face_vertex_counts(&mut edit, &[4])
//!     .set_points_at(&mut edit, 1.0, &[[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [1.0, 0.0, 1.0], [0.0, 0.0, 1.0]]);
//! let transaction = edit.finish();
//! live.apply(&mut store, &transaction).expect("applies");
//!
//! let scene = Scene::new(live.stage(), &store);
//! let mesh = Mesh::get(&scene, path).expect("a mesh");
//! assert_eq!(mesh.face_vertex_counts(), Some(vec![4].into()));
//! assert_eq!(mesh.points_at(Time::held(1.0)).map(|p| p.len()), Some(4));
//! // Nothing authored: the schema's fallback.
//! assert_eq!(mesh.subdivision_scheme(), Some(MeshSubdivisionScheme::CatmullClark));
//! ```
//!
//! Each domain is a Cargo feature (`usd-geom`, `usd-lux`, …) that enables
//! the domains it depends on; `all`, the default, enables every one.
//!
//! # Standard shader nodes
//!
//! With `usd-shade`, [`shading::nodes`] provides typed views and edit handles
//! for the standard preview surface, UV texture, primvar readers and 2D
//! transform nodes. Views check both `Shader` inheritance and the composed
//! identifier-based `info:id`. Input getters read USD values; associated
//! `_default` functions return the node definition's defaults explicitly.
//! Typed input/output creation returns ordinary shading ports for connections.
//!
//! ```
//! use std::sync::Arc;
//! use layerstack::{InMemoryStore, Layer, LayerId, LiveStage, StageOptions, edit::EditTarget};
//! use layerstack_schemas::{Scene, SchemaEdit, shading::nodes::PreviewSurface};
//!
//! let mut store = InMemoryStore::default();
//! store.insert_layer(Layer::new(LayerId(1)));
//! let schemas = Arc::new(layerstack_schemas::openusd(store.tokens()));
//! let mut live = LiveStage::compose(&mut store, LayerId(1), StageOptions {
//!     schemas: Some(schemas), ..StageOptions::default()
//! });
//! let path = store.path("/Material/Surface");
//! let mut edit = SchemaEdit::new(live.stage(), &mut store, EditTarget::for_layer(LayerId(1))).unwrap();
//! let surface = PreviewSurface::define(&mut edit, path).expect("outside any instance");
//! surface.set_roughness(&mut edit, 0.25).expect("typed input");
//! let transaction = edit.finish();
//! live.apply(&mut store, &transaction).expect("applies");
//! let scene = Scene::new(live.stage(), &store);
//! assert_eq!(PreviewSurface::get(&scene, path).unwrap().roughness(), Some(0.25));
//! assert_eq!(PreviewSurface::roughness_default(), 0.5);
//! ```
//!
//! # Shader node definitions
//!
//! With `usd-shade`, [`sdr`] models shader node definitions as OpenUSD's
//! Sdr does: a [`sdr::ShaderNode`] for each shader a `Shader` prim can name,
//! with each input's Sdr and USD types, default, label, page, widget and
//! options. [`sdr::ShaderNodeRegistry::openusd`] holds the nodes a stock
//! OpenUSD install registers (the preview surface family and, with
//! `usd-lux`, the light types). [`sdr::parse_shader_definitions`] reads a
//! scene's own shader-definition prims. The registry is the caller's, and
//! [`sdr::ShaderNodeRegistry::node_for_shader`] finds the node a `Shader`
//! prim names.
//!
//! # Plugin metadata
//!
//! The registry also retains each enabled plugin's `SdfMetadata` declarations:
//! field types, applicable spec kinds, registered defaults and documentation.
//! Typed metadata readers are available on [`PrimMetadata`] (from
//! [`PrimView::metadata`]), [`PropertyMetadata`] (from
//! [`PrimView::property_metadata`]) and [`StageMetadata`] (from
//! [`Scene::metadata`]). Property readers compose authored opinions without
//! synthesizing registered field defaults. Stage readers use the primary
//! session and root layers, then registered layer defaults. Use
//! [`LiveStage::set_up_axis`](layerstack::LiveStage::set_up_axis) and
//! [`LiveStage::set_meters_per_unit`](layerstack::LiveStage::set_meters_per_unit)
//! to author checked geometry metrics on those layers.
//!
//! # Transforms, visibility and purpose
//!
//! With `usd-geom`, the views compute what `UsdGeom` defines to inherit
//! down namespace, as OpenUSD computes it, at a [`Time`](layerstack::Time) (the default
//! time, or a time code with linear or held interpolation):
//!
//! - `Xformable::local_transform`: the product of the prim's
//!   `xformOpOrder` ops (every op type and Euler order, in any precision,
//!   with inverse ops and `!resetXformStack!`), with the ops that could not
//!   contribute reported as [`XformProblem`]s rather than hidden;
//!   `Xformable::ordered_xform_ops` lists the ops. `transform_time_samples`
//!   returns their composed sample times in stage time;
//!   `transform_might_be_time_varying` detects numeric-time variability,
//!   including splines;
//! - `Imageable::compute_local_to_world` and `compute_parent_to_world`;
//!   for many prims, an [`XformCache`] owned by the caller shares each
//!   ancestor's work, reports what it computed ([`XformCacheStats`]), and
//!   is invalidated explicitly after edits. `relative_transform` composes
//!   local ops toward an ancestor and reports any intervening reset.
//!   [`XformSelection`] retains output rows in selection order for advancing
//!   frames and refreshes affected rows from live change reports;
//! - `bounds::BoundsCache` computes world, local, untransformed and relative
//!   bounds from authored extents or model extents hints, with purpose and
//!   visibility filtering. Relative bounds convert world coordinate frames,
//!   including across transform resets. Time changes preserve static results;
//!   built-in intrinsic extents and point-instancer prototype bounds are supported;
//!   other procedural extent providers return explicit errors.
//!   `compute_extents_hint` computes a model's per-purpose `extentsHint` as
//!   `UsdGeomModelAPI::ComputeExtentsHint` does, for
//!   `GeomModelApiEdit::set_extents_hint` to author ([`ExtentsHintError`]);
//! - `Imageable::compute_visibility`, `compute_effective_visibility` for a
//!   purpose (`VisibilityAPI`), and `compute_purpose_info`, which says
//!   which prim authors the inherited purpose.
//! - `Scene::compute_motion_blur_scale`, `compute_nonlinear_sample_count`
//!   and `compute_velocity_scale` inherit readable authored `MotionAPI`
//!   settings through any prim type; the API view offers the same methods.
//!
//! Matrices are `[[f64; 4]; 4]` rows that transform row vectors, as USD's
//! are: the translation is the last row, and a prim's local-to-world
//! transform is its local transform times its parent's.
//!
//! Transform ops are authored through `XformableEdit` (any `Xformable`'s
//! edit handle derefs to it), as `UsdGeomXformable` authors them:
//! `add_op` (and `add_translate_op`, `add_scale_op`, `add_rotate_xyz_op`,
//! `add_orient_op`, `add_transform_op`) creates the op's attribute in a
//! [`XformOpPrecision`] and appends the op to `xformOpOrder`, refusing an
//! op already listed ([`XformOpError`]); the [`XformOpEdit`] it returns
//! sets the op's value ([`XformOpValue`]) at the default time or a time
//! code. `clear_xform_op_order` and `set_reset_xform_stack` edit the order
//! itself. `set_common_transform` and `set_common_transform_at` author a
//! compatible translation/pivot/Euler rotation/scale stack from
//! [`CommonTransform`], and `set_common_component` one [`CommonComponent`],
//! as `UsdGeomXformCommonAPI` does: they refuse ([`CommonTransformError`])
//! exactly the stacks and value types OpenUSD refuses, before writing, and
//! keep the reset flag. `Xformable::common_transform` and
//! `common_transform_by_accumulation` read the values back, factoring or
//! reducing other stacks and saying which ([`CommonTransformReading`]);
//! `is_common_transform_compatible` says whether the stack is a common one.
//!
//! Each computation is a pure step over one prim's stage reads and its
//! parent's result: [`LocalTransformInputs`] (read once, then
//! `evaluate`d) with [`LocalTransform::local_to_world`];
//! [`VisibilityInputs`] with [`Visibility::inherit`] and
//! [`Visibility::effective`]; [`PurposeInputs`] with
//! [`PurposeInfo::inherit`]. Each inputs type gathers its reads in one
//! place and names them, so a caller that tracks dependencies can record
//! them; the views and [`XformCache`] are callers of the same steps.
//!
//! ```
//! use std::sync::Arc;
//!
//! use layerstack::edit::EditTarget;
//! use layerstack::{InMemoryStore, Layer, LayerId, LiveStage, StageOptions};
//! use layerstack_schemas::usd_geom::{ImageablePurpose, Scope, Sphere};
//! use layerstack::Time;
//! use layerstack_schemas::{Scene, SchemaEdit, Visibility, XformCache};
//!
//! let mut store = InMemoryStore::default();
//! store.insert_layer(Layer::new(LayerId(1)));
//! let options = StageOptions {
//!     schemas: Some(Arc::new(layerstack_schemas::openusd(store.tokens()))),
//!     ..StageOptions::default()
//! };
//! let mut live = LiveStage::compose(&mut store, LayerId(1), options);
//! let (group, ball) = (store.path("/Guides"), store.path("/Guides/Ball"));
//!
//! let mut edit = SchemaEdit::new(live.stage(), &mut store, EditTarget::for_layer(LayerId(1))).unwrap();
//! Scope::define(&mut edit, group).expect("outside any instance").set_purpose(&mut edit, ImageablePurpose::Guide);
//! Sphere::define(&mut edit, ball).expect("outside any instance");
//! let transaction = edit.finish();
//! live.apply(&mut store, &transaction).expect("applies");
//!
//! let scene = Scene::new(live.stage(), &store);
//! let sphere = Sphere::get(&scene, ball).expect("a sphere");
//! let info = sphere.compute_purpose_info();
//! assert_eq!(info.purpose, ImageablePurpose::Guide);
//! assert_eq!(info.authored_on, Some(group));
//! // Guides are hidden unless something makes them visible.
//! assert_eq!(
//!     sphere.compute_effective_visibility(&ImageablePurpose::Guide, Time::Default),
//!     Visibility::Invisible
//! );
//! let mut cache = XformCache::new(Time::at(1.0));
//! assert_eq!(cache.local_to_world(&scene, ball), Some(sphere.compute_local_to_world(Time::at(1.0))));
//! ```
//!
//! # Collections and material bindings
//!
//! With `usd`, `CollectionApi::membership_query` computes a collection's
//! membership as OpenUSD's `ComputeMembershipQuery` does (includes and
//! excludes, expansion rules, `includeRoot`, collections included by their
//! collection paths), and [`MembershipQuery::is_included`] answers for any
//! prim or property. A collection without includes or excludes is decided
//! by its `membershipExpression`: a path expression (see
//! `layerstack::path_expression`) whose references to other collections
//! resolve recursively, matched with OpenUSD's collection predicates
//! ([`CollectionPredicates`]: `isa`, `hasAPI`, `kind`, `model`, `group`,
//! `variant`, `specifier`, `abstract`, `defined`), with kinds from the
//! scene's [`KindRegistry`](kind::KindRegistry). [`MembershipQuery::included_paths`] lists every
//! member. [`MembershipQuery::to_path_expression`] exports the collection for
//! use in another expression. [`ExpressionEvaluator`] matches it against a scene.
//! [`MembershipIndex`] answers the reverse question, which collections on
//! the stage include a prim or property, from every collection compiled
//! once, and follows edits through `apply_changes`.
//! [`MembershipCache`] retains compiled queries and ordered candidate decisions.
//! Pass complete edit reports to `apply_changes`; separate query and decision
//! revisions, dependency scopes and work counters make reuse inspectable.
//! [`DanglingReport`] counts, by relationship and connection name and by
//! collection, the targets, connections, includes and excludes that name
//! nothing on the stage, and why (`layerstack::DanglingKind`).
//! [`LayerDanglingReport`] checks the same paths by the layer that authors
//! them, each mapped across the arcs that bring its spec in, so every
//! finding names a spec to edit.
//!
//! With `usd-geom`, [`bounds::BoundsCache`] computes oriented local and world
//! bounds from authored extents and model extent hints, partitioned by purpose.
//! It indexes cached namespace dependencies so edits evict the affected subtree
//! and its ancestors, including external point-instancer prototypes. Built-in
//! extents are computed when unauthored; other plugins return errors; see [`bounds`].
//!
//! With `usd-shade`, [`Scene::connected_sources`] reads composed shading
//! connections and [`Scene::shader_sources`] traces node-graph passthroughs.
//! [`usd_shade::Material::compute_surface_source`] selects a terminal through
//! ordered render contexts and universal fallback. Results retain candidate
//! endpoints, branch diagnostics and dependencies, including missing properties.
//! [`Scene::value_sources`] also finds authored values behind material and
//! node-graph interface inputs. [`shading::Port`] reads a provider's value at a
//! chosen time. [`PrimEdit::create_input`] and [`PrimEdit::create_output`] create
//! typed ports; [`shading::PortEdit`] sets values and replaces connections through
//! normal source transactions. Disconnecting authors an empty list; clearing
//! removes the source opinion to reveal weaker connections.
//!
//! With `usd-lux`, [`light::LightInputs`] captures owned emitter inputs with
//! shader readiness, source evidence, stage units and typed shape/photometric
//! accessors. [`light::LightCache`] retains discovery and inputs across explicit
//! edits, with component revisions for engine uploads. [`light::LightLinkMembership`]
//! captures ordered CPU link decisions for engine masks. `MembershipCache`'s
//! `capture_light_links` and `capture_filter_links` retain those decisions.
//! `LightInputs::shaping`, `shadow` and `environment` expose checked USD groups,
//! preserving units, sentinels and unresolved asset inputs. [`assets::AssetReference`]
//! captures an asset's winning source even when general provenance is disabled,
//! then asks the host resolver to anchor its identifier explicitly.
//! [`affine::AffineFactors`] preserves full affine stretch, shear and reflection;
//! optional `to_trs` conversion checks a caller-specified reconstruction tolerance.
//! GPU layouts, shader execution, asset loading and color management remain
//! engine responsibilities.
//! See `layerstack_examples`' `lighting_inputs` binary for the complete flow.
//!
//! With `usd-shade`, `PrimView::compute_bound_material` (every view derefs
//! to [`PrimView`]) resolves a prim's material for a [`MaterialPurpose`] as
//! `ComputeBoundMaterial` does: direct and collection bindings, binding
//! strength, the purpose's fallback to all-purpose and the walk up
//! namespace. It returns the material and the [`Binding`] that decided it,
//! including whether that binding's prim lacks `MaterialBindingAPI` (a
//! legacy binding, which [`BindingOptions`] allows by default as OpenUSD
//! 26.11 does).
//! [`BindingCache`] resolves many prims, sharing each ancestor's bindings and
//! each collection's membership; [`BindingInputs`] and
//! [`BoundMaterial::resolve`] are the pure steps it folds.
//!
//! # License
//!
//! The generated tables and views in `src/generated` are derived from
//! OpenUSD's schema definitions, licensed under the Tomorrow Open Source
//! Technology License 1.0 (a modified Apache License 2.0); see
//! `LICENSE-TOST-1.0` and `NOTICE`. Three private modules adapt OpenUSD
//! code under the same license: the Gf matrix decomposition
//! (`src/gf/decomposition.rs`), the physics inertia diagonalization
//! (`src/mass/diagonalize.rs`) and the blackbody table and conversion
//! (`src/light/helpers.rs`). The `MaterialX` `NodeDef`s
//! (`materialx/standard.mtlx`), their generated bindings
//! (`src/materialx/standard.rs`), signature table
//! (`src/materialx/library.rs`) and attribute table
//! (`src/materialx/attributes.txt`) are under Apache-2.0. The rest of the
//! crate is under Apache-2.0 OR MIT (`LICENSE-APACHE`, `LICENSE-MIT`).
//!
//! Spec: AOUSD Core §13 (schemas); §13.1 leaves how schemas are defined to
//! the implementation, and these are OpenUSD's.

#![no_std]
// With fewer domains, fewer of the shared view helpers and value types are
// used; the full build (`all`) is linted strictly.
#![cfg_attr(
    not(feature = "all"),
    allow(
        dead_code,
        unused_imports,
        unused_macros,
        unreachable_pub,
        reason = "a build with fewer domains uses fewer of the shared helpers"
    )
)]

extern crate alloc;

#[cfg(feature = "usd-mtlx")]
extern crate self as layerstack_schemas;

#[cfg(feature = "usd-geom")]
mod mesh_publication;
#[cfg(feature = "usd-geom")]
pub use mesh_publication::{
    GeneratedMesh, MeshPrimvar, MeshPublication, MeshPublicationError, MeshPublicationWork,
    MeshSites, MeshValidationWork, ValidatedMesh, validate_mesh_primvar_cardinality,
    validate_mesh_primvar_indices,
};

#[cfg(feature = "usd-geom")]
pub mod affine;
#[cfg(feature = "usd-shade")]
mod binding;
#[cfg(feature = "usd-geom")]
pub mod bounds;
#[cfg(feature = "usd-geom")]
pub mod camera;
#[cfg(feature = "usd")]
mod collection;
#[cfg(feature = "usd")]
pub mod color;
#[cfg(feature = "usd-geom")]
mod common_xform;
#[cfg(feature = "usd-shade")]
mod coord_sys;
mod diagnostic;
mod edit;
#[cfg(any(feature = "usd-geom", feature = "usd-lod"))]
pub mod frustum;
mod metadata;
#[cfg(feature = "usd")]
pub mod validation;
mod view;
pub use metadata::{PrimMetadata, PropertyMetadata, StageMetadata};
#[cfg(feature = "usd-media")]
pub mod asset_previews;
pub mod assets;
#[cfg(feature = "usd-media")]
mod authorship;
#[cfg(feature = "usd-geom")]
pub mod extent;
mod generated;
#[cfg(feature = "usd-geom")]
pub mod geometry;
#[cfg(any(feature = "usd-geom", feature = "usd-lod"))]
mod gf;
#[cfg(feature = "usd-geom")]
mod imageable;
pub mod kind;
#[cfg(feature = "usd-semantics")]
mod labels;
mod layer_batch;
#[cfg(feature = "usd-lux")]
pub mod light;
#[cfg(feature = "usd-lod")]
pub mod lod;
#[cfg(feature = "usd-physics")]
pub mod mass;
#[cfg(feature = "usd-shade")]
pub mod materialx;
#[cfg(feature = "usd-geom")]
mod model_extents;
#[cfg(feature = "usd-geom")]
mod motion;
#[cfg(feature = "usd-geom")]
mod motion_sampling;
#[cfg(feature = "usd-physics")]
pub mod physics;
#[cfg(feature = "usd-physics")]
pub mod physics_scene;
#[cfg(feature = "usd-geom")]
pub mod point_instancer;
#[cfg(feature = "usd-geom")]
pub mod point_motion;
#[cfg(feature = "usd")]
mod predicate;
#[cfg(feature = "usd-geom")]
pub mod primvar;
#[cfg(feature = "usd-proc")]
pub mod procedural;
#[cfg(feature = "usd")]
mod regex;
#[cfg(feature = "usd-render")]
pub mod render;
#[cfg(all(feature = "usd-geom", feature = "usd-shade"))]
pub mod retained;
#[cfg(feature = "usd-ri")]
pub mod ri_spline;
#[cfg(feature = "usd-shade")]
pub mod sdr;
#[cfg(feature = "usd-shade")]
pub mod shading;

/// Retained renderer-neutral geometry, occurrence and material records.
#[cfg(all(feature = "usd-geom", feature = "usd-shade"))]
pub mod scene_records;
#[cfg(feature = "usd-skel")]
pub mod skel;
#[cfg(feature = "usd-geom")]
pub mod subset;
pub mod table;
#[cfg(feature = "usd-ui")]
pub mod ui_hints;
pub mod value;
#[cfg(feature = "usd-vol")]
pub mod volume;
#[cfg(feature = "usd-geom")]
mod xform;
#[cfg(feature = "usd-geom")]
mod xform_edit;
#[cfg(feature = "usd-geom")]
pub use common_xform::{
    CommonComponent, CommonTransform, CommonTransformError, CommonTransformReading,
    CommonTransformSource, RotationOrder,
};
pub use edit::{ApplySchemaError, AttributeWriteError, CannotEdit, ClassPrimError};

#[cfg(all(feature = "usd-geom", feature = "usd-shade"))]
mod material_subsets;
#[cfg(feature = "usd-shade")]
pub use binding::{
    Binding, BindingCache, BindingCacheStats, BindingInputs, BindingKind, BindingOptions,
    BindingStrength, BoundMaterial, CollectionBinding, DirectBinding, MaterialBindingError,
    MaterialPurpose,
};
#[cfg(feature = "usd")]
pub use collection::{
    AuthoredTargetProblem, CollectionIdentity, CollectionList, CollectionTargetProblem,
    DanglingCollection, DanglingCollectionTarget, DanglingReport, ExpansionRule,
    ExpressionEvaluator, ExpressionSearch, Inclusion, LayerDangling, LayerDanglingReport,
    LayerDanglingTarget, Membership, MembershipCache, MembershipCacheError, MembershipCacheMemory,
    MembershipCacheStats, MembershipDependencies, MembershipIndex, MembershipIndexStats,
    MembershipIndexUpdate, MembershipProblem, MembershipQuery, MembershipRevisions, MembershipRule,
    MembershipSample,
};
#[cfg(feature = "usd-shade")]
pub use coord_sys::{
    CoordSysBinding, CoordSysBindingForm, CoordSysCache, CoordSysCacheStats, CoordSysError,
    CoordSysMode, can_contain_coord_sys_property_name, coord_sys_api_instance_name,
    coord_sys_binding_base_name, has_local_coord_sys_bindings, local_coord_sys_bindings,
};
pub use edit::{MetadataError, SchemaEdit};
pub use generated::views::*;
pub use generated::{Domain, OPENUSD_VERSION};
#[cfg(feature = "usd-geom")]
pub use imageable::{PurposeInfo, PurposeInputs, Visibility, VisibilityInputs};
#[cfg(feature = "usd-semantics")]
pub use labels::{LabelInterval, LabelQueryError, LabelsQuery};
pub use layer_batch::{BatchApi, BatchError, BatchPrim, LayerBatch};
#[cfg(all(feature = "usd-geom", feature = "usd-shade"))]
pub use material_subsets::{MaterialBindingSubset, MaterialBindingSubsets, MaterialSubsetError};
#[cfg(feature = "usd-geom")]
pub use model_extents::ExtentsHintError;
#[cfg(feature = "usd")]
pub use predicate::{CollectionPredicate, CollectionPredicates};
pub use view::{InstanceEdit, InstanceView, PrimEdit, PrimView, Scene};
#[cfg(feature = "usd-geom")]
pub use xform::{
    INVERT_PREFIX, LocalTransform, LocalTransformInputs, RESET_XFORM_STACK, RelativeTransform,
    XformCache, XformCacheStats, XformOp, XformOpType, XformOps, XformProblem, XformProblemKind,
    XformSelection, is_transform_property, transform_change_paths,
};
#[cfg(feature = "usd-geom")]
pub use xform_edit::{MatrixXformError, XformOpEdit, XformOpError, XformOpPrecision, XformOpValue};

use alloc::{format, string::String, vec::Vec};

use layerstack::{SchemaRegistry, SchemaRegistryBuilder, TokenInterner};

/// Registers the schemas of `domains`, and of the domains they depend on,
/// with `builder`, interning their names and fallback tokens in `tokens`.
///
/// Use this to build one registry of OpenUSD's schemas and your own.
/// Returns an error when an already registered metadata declaration conflicts.
/// Registrations preceding the conflict remain in the builder.
pub fn register(
    builder: &mut SchemaRegistryBuilder,
    domains: &[Domain],
    tokens: &TokenInterner,
) -> Result<(), layerstack::MetadataConflict> {
    for domain in with_dependencies(domains) {
        domain.tables().register(builder, tokens)?;
    }
    Ok(())
}

/// A registry of the schemas of `domains` and of the domains they depend
/// on.
#[must_use]
pub fn registry(domains: &[Domain], tokens: &TokenInterner) -> SchemaRegistry {
    let mut builder = SchemaRegistry::builder();
    register(&mut builder, domains, tokens).expect("generated OpenUSD metadata declarations agree");
    builder.build(tokens)
}

/// A registry of every OpenUSD schema this crate has ([`Domain::ALL`]).
#[must_use]
pub fn openusd(tokens: &TokenInterner) -> SchemaRegistry {
    registry(Domain::ALL, tokens)
}

/// A concrete typed schema a stage registers when it opens, besides
/// OpenUSD's: `name` is `base`, a registered typed schema (OpenUSD's, or
/// one declared before it), and has `base`'s properties and none of its
/// own, as a codeless schema whose `generatedSchema.usda` declares
/// `class "Name" (inherits = </Base>)` and nothing else. A prim of type
/// `name` is `base` to every `IsA` read (`UsdPrim::IsA`), so it draws,
/// bounds and binds as `base` does.
///
/// Spec: AOUSD Core §13.3.1 (typed schemas and their inheritance).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TypedSchema {
    /// The schema's name, an identifier no registered schema has.
    pub name: String,
    /// The typed schema it derives from.
    pub base: String,
}

/// OpenUSD's schemas (`openusd`), and `schemas`.
///
/// # Errors
///
/// Returns an explanation for a name that is not an identifier or is
/// registered already, or a base that is not a registered typed schema.
pub fn openusd_with_schemas(
    schemas: &[TypedSchema],
    tokens: &TokenInterner,
) -> Result<SchemaRegistry, String> {
    let openusd = openusd(tokens);
    if schemas.is_empty() {
        return Ok(openusd);
    }
    let mut builder = SchemaRegistry::builder();
    register(&mut builder, Domain::ALL, tokens)
        .expect("generated OpenUSD metadata declarations agree");
    let mut declared: Vec<&str> = Vec::new();
    for schema in schemas {
        let invalid = |why: String| format!("schemas: {why}");
        let identifier = schema
            .name
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
            && schema
                .name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_');
        if !identifier {
            return Err(invalid(format!("`{}` is not an identifier", schema.name)));
        }
        let name = tokens.intern(&schema.name);
        if openusd.schema(name).is_some() || declared.contains(&schema.name.as_str()) {
            return Err(invalid(format!("`{}` is registered already", schema.name)));
        }
        let base = tokens.intern(&schema.base);
        let typed = declared.contains(&schema.base.as_str())
            || openusd
                .schema(base)
                .is_some_and(|definition| definition.kind.is_typed());
        if !typed {
            return Err(invalid(format!(
                "`{}` is not a registered typed schema",
                schema.base
            )));
        }
        builder.register(layerstack::SchemaDefinition::typed(name).with_parent(base));
        declared.push(&schema.name);
    }
    Ok(builder.build(tokens))
}

/// `domains` and everything they depend on, in [`Domain::ALL`] order.
fn with_dependencies(domains: &[Domain]) -> Vec<Domain> {
    let mut wanted: Vec<Domain> = domains.to_vec();
    let mut i = 0;
    while i < wanted.len() {
        for &dependency in wanted[i].dependencies() {
            if !wanted.contains(&dependency) {
                wanted.push(dependency);
            }
        }
        i += 1;
    }
    Domain::ALL
        .iter()
        .copied()
        .filter(|domain| wanted.contains(domain))
        .collect()
}

// The tests name domains across the crate.
#[cfg(all(test, feature = "all"))]
mod tests {
    use super::*;

    #[test]
    fn a_domain_brings_its_dependencies() {
        let tokens = TokenInterner::default();
        let lights = registry(&[Domain::UsdLux], &tokens);
        assert!(lights.issues().is_empty(), "{:?}", lights.issues());
        let sphere_light = tokens.intern("SphereLight");
        let boundable = tokens.intern("Boundable");
        assert!(lights.is_a(sphere_light, boundable));
        assert!(with_dependencies(&[Domain::UsdLux]).contains(&Domain::UsdGeom));
    }

    #[test]
    fn every_domain_registers_without_issues() {
        let tokens = TokenInterner::default();
        let all = openusd(&tokens);
        assert!(all.issues().is_empty(), "{:?}", all.issues());
        assert!(all.schema(tokens.intern("Mesh")).is_some());
    }

    #[test]
    fn application_limits_come_from_plug_info() {
        let tokens = TokenInterner::default();
        let volumes = registry(&[Domain::UsdVol], &tokens);
        let [radius_api, field, mesh] =
            ["ParticleFieldOpacityAttributeAPI", "ParticleField", "Mesh"].map(|n| tokens.intern(n));
        assert_eq!(
            volumes.can_only_apply_to(radius_api, None, &tokens),
            [field]
        );
        assert!(
            volumes
                .can_apply(
                    &volumes.prim_definition(Some(field), &[], &tokens),
                    radius_api,
                    None,
                    &tokens,
                )
                .is_ok()
        );
        assert!(
            volumes
                .can_apply(
                    &volumes.prim_definition(Some(mesh), &[], &tokens),
                    radius_api,
                    None,
                    &tokens,
                )
                .is_err()
        );
    }
}
