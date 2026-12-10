// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Renderer-ready `UsdLux` lights: the inputs a renderer reads, and the
//! emission, world placement and size they come to.
//!
//! The quantities follow the `UsdLux` schema documentation of OpenUSD 26.11
//! (`pxr/usd/usdLux/schema.usda`, `LightAPI`'s "Quantities and Units",
//! `inputs:intensity`, `inputs:exposure`, `inputs:color`,
//! `inputs:colorTemperature` and `inputs:normalize`):
//!
//! - **Emission** is `color * blackbody(colorTemperature) * intensity *
//!   2^exposure / sizeFactor`: luminance in nits (cd/m²) for a light seen
//!   directly, in the rendering color space. The blackbody color is
//!   `UsdLuxBlackbodyTemperatureAsRgb` (D65 white at 6500 K, unit
//!   luminance), applied only with `enableColorTemperature`.
//! - **`sizeFactor`** is 1 unless `normalize` is on. With it, an area
//!   light's is its world-space surface area, scale and shear of its
//!   transform included; a distant light's comes from its `angle`; a dome
//!   or portal light ignores `normalize`.
//!
//! `UsdLux` leaves the world-space area of a sphere or a cylinder under a
//! non-uniform transform to the renderer; the rule this module applies is
//! stated on [`LightEmission::size_factor`].

use alloc::sync::Arc;
use alloc::vec::Vec;
use core::cell::RefCell;

use layerstack::{PathId, PropertyPath, TargetPath, Time, TokenInterner, Value};
use layerstack_schemas::assets::AssetReference;
use layerstack_schemas::light::blackbody_temperature_rgb;
use layerstack_schemas::shading::ValueSourceKind;
use layerstack_schemas::value::{read_asset, read_bool, read_float, read_float3, read_token};
use layerstack_schemas::{PrimView, Scene};

use crate::material::{TextureFile, texture_file};

/// The `UsdLux` light a [`LightItem`] is: a built-in light by its typed
/// schema, or a mesh made a light by an applied API schema.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LightKind {
    /// `DistantLight`: parallel light along the light's -Z axis.
    Distant,
    /// `SphereLight`: a sphere emitting outward.
    Sphere,
    /// `RectLight`: one side of a rectangle in the XY plane, emitting
    /// along -Z.
    Rect,
    /// `DiskLight`: one side of a disk in the XY plane, emitting along -Z.
    Disk,
    /// `CylinderLight`: a cylinder along X, emitting outward, not from its
    /// end caps.
    Cylinder,
    /// `DomeLight` or `DomeLight_1`: light from an environment at
    /// infinity.
    Dome,
    /// `PortalLight`: a rectangle in the XY plane guiding a dome's light.
    Portal,
    /// A `Mesh` with `MeshLightAPI` (or `LightAPI` itself) applied: its
    /// faces emit (`UsdLuxMeshLightAPI`). The mesh is drawn as an item too;
    /// its geometry is the item's buffer.
    Mesh,
    /// `GeometryLight` (deprecated in `UsdLux` for `MeshLightAPI`): the prim
    /// its `geometry` relationship targets emits. Listed as data: the
    /// target is not drawn as an emitter.
    Geometry,
}

impl LightKind {
    /// The kind of the prim at `path`: a built-in light by `IsA`, a `Mesh`
    /// with `MeshLightAPI` or `LightAPI` applied (`HasAPI`); `None` for
    /// anything else (volume lights, `LightAPI` on other gprims and plugin
    /// lights are not listed yet).
    #[must_use]
    pub fn of(scene: &Scene<'_>, path: PathId) -> Option<Self> {
        if scene.is_a(path, "Mesh") {
            return (scene.has_api(path, "MeshLightAPI", None)
                || scene.has_api(path, "LightAPI", None))
            .then_some(Self::Mesh);
        }
        [
            ("DistantLight", Self::Distant),
            ("SphereLight", Self::Sphere),
            ("RectLight", Self::Rect),
            ("DiskLight", Self::Disk),
            ("CylinderLight", Self::Cylinder),
            ("DomeLight", Self::Dome),
            ("DomeLight_1", Self::Dome),
            ("PortalLight", Self::Portal),
            ("GeometryLight", Self::Geometry),
        ]
        .into_iter()
        .find(|(schema, _)| scene.is_a(path, schema))
        .map(|(_, kind)| kind)
    }
}

/// A light's emission: its photometric inputs and what they come to.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LightEmission {
    /// `inputs:color`, in the rendering color space.
    pub color: [f32; 3],
    /// `inputs:intensity`: luminance in nits before exposure.
    pub intensity: f32,
    /// `inputs:exposure`, in stops.
    pub exposure: f32,
    /// `inputs:normalize`.
    pub normalize: bool,
    /// `inputs:colorTemperature` in kelvin when `inputs:enableColorTemperature`
    /// is on; `None` when off.
    pub color_temperature: Option<f32>,
    /// The blackbody color of [`Self::color_temperature`]
    /// (`UsdLuxBlackbodyTemperatureAsRgb`), white when off or not finite.
    pub temperature_color: [f32; 3],
    /// `inputs:diffuse`: a non-physical multiplier of the diffuse response.
    pub diffuse: f32,
    /// `inputs:specular`: a non-physical multiplier of the specular
    /// response.
    pub specular: f32,
    /// What the luminance is divided by: 1 without `normalize`; with it,
    /// for a `RectLight` its world-space area (`width * height * |X × Y|`
    /// of the transform's axes), a `DiskLight` its world-space area
    /// (`π r² |X × Y|`), a `SphereLight` the area of the ellipsoid the
    /// transform makes of it (semi-axes `radius` times the singular values
    /// of the transform's linear part, area by Knud Thomsen's formula, exact
    /// for a sphere and within 1.1% otherwise), a `CylinderLight` its side's
    /// area (its world length times the perimeter of its world cross-section
    /// perpendicular to its axis, by Ramanujan's second formula, exact for a
    /// circle), a `DistantLight` `π sin²θ` (or `π (2 - sin²θ)` past a
    /// hemisphere) for `θ` half its `angle`, 1 at angle 0, a mesh light the
    /// world-space area of its faces (each fanned from its first vertex,
    /// holes left out), and a dome, portal or geometry light 1.
    /// `treatAsPoint` and `treatAsLine` do not change it.
    pub size_factor: f64,
    /// `color * temperature_color * intensity * 2^exposure / size_factor`:
    /// the luminance in nits, per channel, that a renderer emits.
    pub radiance: [f64; 3],
}

/// A light's shape, in its own space (scene units), before its transform.
#[derive(Clone, Debug, PartialEq)]
pub enum LightGeometry {
    /// A `DistantLight`'s angular size.
    Distant {
        /// `inputs:angle`: the angular diameter, in degrees.
        angle: f32,
    },
    /// A `SphereLight`.
    Sphere {
        /// `inputs:radius`.
        radius: f32,
        /// `treatAsPoint`: a hint that it may be drawn as a point.
        treat_as_point: bool,
    },
    /// A `RectLight`.
    Rect {
        /// `inputs:width`, along X.
        width: f32,
        /// `inputs:height`, along Y.
        height: f32,
        /// `inputs:texture:file`, the asset path as authored, if any.
        texture: Option<Arc<str>>,
        /// That texture's file, anchored to the layer authoring it, as a
        /// material's texture's is ([`TextureFile`]).
        file: Option<TextureFile>,
    },
    /// A `DiskLight`.
    Disk {
        /// `inputs:radius`.
        radius: f32,
    },
    /// A `CylinderLight`.
    Cylinder {
        /// `inputs:radius`.
        radius: f32,
        /// `inputs:length`, along X.
        length: f32,
        /// `treatAsLine`: a hint that it may be drawn as a line.
        treat_as_line: bool,
    },
    /// A `DomeLight` or `DomeLight_1`.
    Dome {
        /// `inputs:texture:file`, the asset path as authored, if any.
        texture: Option<Arc<str>>,
        /// That texture's file, anchored to the layer authoring it, as a
        /// material's texture's is ([`TextureFile`]).
        file: Option<TextureFile>,
        /// `inputs:texture:format`: `automatic`, `latlong`,
        /// `mirroredBall`, `angular` or `cubeMapVerticalCross`.
        format: Arc<str>,
        /// `DomeLight_1`'s `poleAxis` (`scene`, `Y` or `Z`); `None` for a
        /// `DomeLight`, whose orientation is its transform's alone.
        pole_axis: Option<Arc<str>>,
    },
    /// A `PortalLight`.
    Portal {
        /// `inputs:width`, along X.
        width: f32,
        /// `inputs:height`, along Y.
        height: f32,
    },
    /// A mesh light: the mesh's own faces, which the draw list draws as
    /// the item of the same prim.
    Mesh {
        /// The world-space area of its faces.
        area: f64,
    },
    /// A `GeometryLight`.
    Geometry {
        /// The prim its `geometry` relationship targets, if any.
        geometry: Option<PathId>,
    },
}

/// `ShapingAPI`'s controls, as authored: a spot light's cone and an IES
/// profile.
#[derive(Clone, Debug, PartialEq)]
pub struct LightShaping {
    /// `inputs:shaping:cone:angle`: the cone's half-angle, in degrees.
    pub cone_angle: f32,
    /// `inputs:shaping:cone:softness`: the fraction of the cone over which
    /// emission fades.
    pub cone_softness: f32,
    /// `inputs:shaping:focus`: the exponent narrowing emission toward -Z.
    pub focus: f32,
    /// `inputs:shaping:focusTint`: the color off-axis emission fades to.
    pub focus_tint: [f32; 3],
    /// `inputs:shaping:ies:file`, the asset path as authored, if any.
    pub ies_file: Option<Arc<str>>,
    /// `inputs:shaping:ies:angleScale`.
    pub ies_angle_scale: f32,
    /// `inputs:shaping:ies:normalize`.
    pub ies_normalize: bool,
}

/// `ShadowAPI`'s controls, as authored.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LightShadow {
    /// `inputs:shadow:enable`.
    pub enable: bool,
    /// `inputs:shadow:color`.
    pub color: [f32; 3],
    /// `inputs:shadow:distance`; -1 for unlimited.
    pub distance: f32,
    /// `inputs:shadow:falloff`; nonpositive for none.
    pub falloff: f32,
    /// `inputs:shadow:falloffGamma`.
    pub falloff_gamma: f32,
}

/// A light-linking collection (`CollectionAPI`): its rule as authored, and
/// its evaluated category in the draw list.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LightLink {
    /// `collection:<name>:includeRoot` (`true` by the `UsdLux` fallback:
    /// everything is lit).
    pub include_root: bool,
    /// `collection:<name>:includes` targets.
    pub includes: Vec<TargetPath>,
    /// `collection:<name>:excludes` targets.
    pub excludes: Vec<TargetPath>,
    /// Its link category ([`crate::DrawList::link_set`]): the targets it
    /// links. `None` when it links everything: its membership is `/` with
    /// `expandPrims` alone, as the `includeRoot` fallback makes it
    /// (`UsdImaging`'s trivial collection, an empty category token).
    pub category: Option<crate::LinkCategory>,
}

/// Which instance of a point instancer places a light: the instancer and
/// the instance's [`InstanceId`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LightInstance {
    /// The `PointInstancer`.
    pub instancer: PathId,
    /// The instance's identity in the instancer.
    pub id: InstanceId,
}

/// A point instancer's instance as a draw list tells it apart: by its
/// authored id when the instancer authors `ids`, by its position in the
/// arrays otherwise.
///
/// `UsdGeomPointInstancer`'s `ids` exist for identity tracking: a
/// simulation may reuse array positions as instances are born and die,
/// and "the 64 bit integer ID of the particle at each index" follows the
/// instance (`pxr/usd/usdGeom/pointInstancer.h`, "Varying Instance
/// Identity over Time"). Keyed by it, reordering or compacting the arrays
/// moves a light rather than removing one and adding another. Hydra does
/// not track identity: `UsdImagingPointInstancerAdapter` hands a
/// prototype's light (`GetLightParamValue`) to the instancer, whose
/// instances are array positions (`HdInstancerTopologySchema`'s
/// `instanceIndices` and `mask`), `ids` used only to compute the mask
/// (`ComputeMaskAtTime`).
///
/// Ids repeated among the unmasked instances, which would give two
/// instances one key, make the whole instancer keyed by position.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum InstanceId {
    /// Its `ids` entry, when the instancer authors `ids` at the list's
    /// time, each unmasked instance's distinct.
    Authored(i64),
    /// Its position in the instancer's arrays (`protoIndices`,
    /// `positions`), masked instances included in the count, when the
    /// instancer authors no `ids` (or repeats one).
    Index(u32),
}

/// A light's identity in a [`crate::DrawList`]: its prim's path, and for a
/// light a point instancer places, the instance.
///
/// - A light outside any instance: its path.
/// - A light inside a native instance: its instance proxy's path (the
///   instance's path joined with the light's path in the prototype), one
///   per instance, as `Usd.PrimRange` with instance proxies walks it.
/// - A light inside a point instancer's prototype: the light's path under
///   the prototype, and [`LightInstance`], one per unmasked instance of
///   that prototype.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LightId {
    /// The light prim, or its instance proxy.
    pub path: PathId,
    /// The point instancer's instance, for a light it places.
    pub instance: Option<LightInstance>,
}

impl LightItem {
    /// Its identity in the draw list.
    #[must_use]
    pub fn id(&self) -> LightId {
        LightId {
            path: self.path,
            instance: self.instance,
        }
    }
}

impl From<PathId> for LightId {
    fn from(path: PathId) -> Self {
        Self {
            path,
            instance: None,
        }
    }
}

/// One light, read at the list's time: what a renderer needs to light the
/// scene with it.
#[derive(Clone, Debug, PartialEq)]
pub struct LightItem {
    /// The light prim, or its instance proxy inside a native instance.
    pub path: PathId,
    /// The point instancer's instance placing it, for a light inside a
    /// point instancer's prototype.
    pub instance: Option<LightInstance>,
    /// Its kind.
    pub kind: LightKind,
    /// Its local-to-world matrix, row-vector as OpenUSD's (`row[3]` is the
    /// translation): `UsdGeomXformable::ComputeLocalToWorldTransform` (of
    /// the instance proxy, inside a native instance); for a light a point
    /// instancer places, its transform relative to the prototype, then the
    /// instance's (`ComputeInstanceTransformsAtTime`, the prototype's own
    /// transform included), then the instancer's world transform.
    pub matrix: [[f64; 4]; 4],
    /// Whether it is invisible (`ComputeVisibility`, of the instancer and
    /// what is above it too for one a point instancer places); a renderer
    /// leaves it out. It stays listed.
    pub hidden: bool,
    /// Its world position: the matrix's translation.
    pub position: [f64; 3],
    /// The world direction it emits along: its -Z axis, normalized (what a
    /// distant light shines along and a shaped light's cone points at);
    /// zero when the transform collapses Z.
    pub direction: [f64; 3],
    /// Its emission.
    pub emission: LightEmission,
    /// Its shape.
    pub geometry: LightGeometry,
    /// Its `ShapingAPI` controls, when the API is applied.
    pub shaping: Option<LightShaping>,
    /// Its `ShadowAPI` controls, when the API is applied.
    pub shadow: Option<LightShadow>,
    /// Its `lightLink` collection: the prims it lights.
    pub light_link: LightLink,
    /// Its `shadowLink` collection: the prims that cast its shadows.
    pub shadow_link: LightLink,
}

/// The attributes a light is read from, besides its transform and
/// visibility: what [`crate::DrawList::set_time`] asks to vary.
pub(crate) const LIGHT_INPUTS: &[&str] = &[
    "inputs:color",
    "inputs:intensity",
    "inputs:exposure",
    "inputs:normalize",
    "inputs:enableColorTemperature",
    "inputs:colorTemperature",
    "inputs:diffuse",
    "inputs:specular",
    "inputs:angle",
    "inputs:radius",
    "inputs:width",
    "inputs:height",
    "inputs:length",
    "inputs:texture:file",
    "inputs:texture:format",
    "inputs:shaping:cone:angle",
    "inputs:shaping:cone:softness",
    "inputs:shaping:focus",
    "inputs:shaping:focusTint",
    "inputs:shaping:ies:file",
    "inputs:shaping:ies:angleScale",
    "inputs:shaping:ies:normalize",
    "inputs:shadow:enable",
    "inputs:shadow:color",
    "inputs:shadow:distance",
    "inputs:shadow:falloff",
    "inputs:shadow:falloffGamma",
    // A normalized mesh light's area.
    "points",
    "faceVertexCounts",
    "faceVertexIndices",
    "holeIndices",
];

/// Reads the light `id` of `kind` at `time`, given its world matrix and
/// visibility, and the prims its connected inputs read. Inputs are read
/// with the schema fallbacks; a connected input reads its source
/// ([`input_at`]).
pub(crate) fn read_light(
    scene: &Scene<'_>,
    id: LightId,
    kind: LightKind,
    time: Time,
    matrix: [[f64; 4]; 4],
    hidden: bool,
) -> (LightItem, Vec<PathId>) {
    let path = id.path;
    let prim = PrimView::new(*scene, path);
    let sources = RefCell::new(Vec::new());
    let float = |name: &str, fallback: f32| {
        input_at(
            scene,
            path,
            name,
            time,
            read_float,
            &mut sources.borrow_mut(),
        )
        .filter(|v| v.is_finite())
        .unwrap_or(fallback)
    };
    let boolean = |name: &str, fallback: bool| {
        input_at(
            scene,
            path,
            name,
            time,
            read_bool,
            &mut sources.borrow_mut(),
        )
        .unwrap_or(fallback)
    };
    let float3 = |name: &str, fallback: [f32; 3]| {
        input_at(
            scene,
            path,
            name,
            time,
            read_float3,
            &mut sources.borrow_mut(),
        )
        .unwrap_or(fallback)
    };
    let color = |name: &str| float3(name, [1., 1., 1.]);
    let asset = |name: &str| {
        input_at(
            scene,
            path,
            name,
            time,
            read_asset,
            &mut sources.borrow_mut(),
        )
        .filter(|asset| !asset.is_empty())
    };
    // A texture's file: the attribute the input reads (its own, or the one
    // authored value it is connected to), anchored to the layer authoring
    // it, as a material's texture's is.
    let asset_file = |name: &str| {
        let property = match connected_source(scene, path, name, &mut sources.borrow_mut()) {
            Connected::Not => PrimView::new(*scene, path).property_path(name)?,
            Connected::To(property) => property,
            Connected::Nothing => return None,
        };
        AssetReference::read(scene, property, time)
            .ok()
            .flatten()
            .filter(|asset| !asset.asset_path.is_empty())
            .map(|asset| texture_file(scene, &asset))
    };
    let token = |name: &str, fallback: &str| -> Arc<str> {
        input_at(
            scene,
            path,
            name,
            time,
            read_token,
            &mut sources.borrow_mut(),
        )
        .unwrap_or(fallback)
        .into()
    };
    let geometry = match kind {
        LightKind::Distant => LightGeometry::Distant {
            angle: float("inputs:angle", 0.53),
        },
        LightKind::Sphere => LightGeometry::Sphere {
            radius: float("inputs:radius", 0.5),
            treat_as_point: boolean("treatAsPoint", false),
        },
        LightKind::Rect => LightGeometry::Rect {
            width: float("inputs:width", 1.),
            height: float("inputs:height", 1.),
            texture: asset("inputs:texture:file"),
            file: asset_file("inputs:texture:file"),
        },
        LightKind::Disk => LightGeometry::Disk {
            radius: float("inputs:radius", 0.5),
        },
        LightKind::Cylinder => LightGeometry::Cylinder {
            radius: float("inputs:radius", 0.5),
            length: float("inputs:length", 1.),
            treat_as_line: boolean("treatAsLine", false),
        },
        LightKind::Dome => LightGeometry::Dome {
            texture: asset("inputs:texture:file"),
            file: asset_file("inputs:texture:file"),
            format: token("inputs:texture:format", "automatic"),
            pole_axis: scene
                .is_a(path, "DomeLight_1")
                .then(|| token("poleAxis", "scene")),
        },
        LightKind::Portal => LightGeometry::Portal {
            width: float("inputs:width", 1.),
            height: float("inputs:height", 1.),
        },
        LightKind::Mesh => LightGeometry::Mesh {
            area: mesh_area(scene, path, time, &matrix),
        },
        LightKind::Geometry => LightGeometry::Geometry {
            geometry: prim
                .read_targets("geometry")
                .first()
                .map(|target| target.prim_path()),
        },
    };
    let color_temperature = boolean("inputs:enableColorTemperature", false)
        .then(|| float("inputs:colorTemperature", 6500.));
    let mut emission = LightEmission {
        color: color("inputs:color"),
        intensity: float(
            "inputs:intensity",
            if kind == LightKind::Distant {
                50000.
            } else {
                1.
            },
        ),
        exposure: float("inputs:exposure", 0.),
        normalize: boolean("inputs:normalize", false),
        color_temperature,
        temperature_color: color_temperature
            .and_then(|kelvin| blackbody_temperature_rgb(kelvin).ok())
            .unwrap_or([1., 1., 1.]),
        diffuse: float("inputs:diffuse", 1.),
        specular: float("inputs:specular", 1.),
        size_factor: 1.,
        radiance: [0.; 3],
    };
    emission.size_factor = if emission.normalize {
        size_factor(&geometry, &matrix)
    } else {
        1.
    };
    emission.radiance = radiance(&emission);
    let shaping = scene
        .has_api(path, "ShapingAPI", None)
        .then(|| LightShaping {
            cone_angle: float("inputs:shaping:cone:angle", 90.),
            cone_softness: float("inputs:shaping:cone:softness", 0.),
            focus: float("inputs:shaping:focus", 0.),
            focus_tint: float3("inputs:shaping:focusTint", [0., 0., 0.]),
            ies_file: asset("inputs:shaping:ies:file"),
            ies_angle_scale: float("inputs:shaping:ies:angleScale", 0.),
            ies_normalize: boolean("inputs:shaping:ies:normalize", false),
        });
    let shadow = scene.has_api(path, "ShadowAPI", None).then(|| LightShadow {
        enable: boolean("inputs:shadow:enable", true),
        color: float3("inputs:shadow:color", [0., 0., 0.]),
        distance: float("inputs:shadow:distance", -1.),
        falloff: float("inputs:shadow:falloff", -1.),
        falloff_gamma: float("inputs:shadow:falloffGamma", 1.),
    });
    let link = |name: &str| LightLink {
        include_root: prim
            .read_value_at(
                &alloc::format!("collection:{name}:includeRoot"),
                time,
                read_bool,
            )
            .unwrap_or(true),
        includes: prim.read_targets(&alloc::format!("collection:{name}:includes")),
        excludes: prim.read_targets(&alloc::format!("collection:{name}:excludes")),
        category: None,
    };
    let item = LightItem {
        path,
        instance: id.instance,
        kind,
        matrix,
        hidden,
        position: [matrix[3][0], matrix[3][1], matrix[3][2]],
        direction: normalized([-matrix[2][0], -matrix[2][1], -matrix[2][2]]),
        emission,
        geometry,
        shaping,
        shadow,
        light_link: link("lightLink"),
        shadow_link: link("shadowLink"),
    };
    (item, sources.into_inner())
}

/// Reads the light's attribute `name` at `time` by `read`. An input with
/// connections reads what they lead to, through node graphs and interface
/// inputs (`UsdShadeInput::GetValueProducingAttributes`, as
/// `layerstack_schemas::light::LightInput` reads it): one attribute with an
/// authored value is read (the input's own value when every connection
/// fails, as OpenUSD falls back to it); a shader output or several sources
/// read nothing, so the input takes its fallback. The prims the connections inspected are added to
/// `sources`. AOUSD Core §12.4 (connections).
fn input_at<'a, T>(
    scene: &Scene<'a>,
    path: PathId,
    name: &str,
    time: Time,
    read: impl Fn(&Value, &'a TokenInterner) -> Option<T>,
    sources: &mut Vec<PathId>,
) -> Option<T> {
    match connected_source(scene, path, name, sources) {
        Connected::Not => PrimView::new(*scene, path).read_value_at(name, time, read),
        Connected::To(property) => {
            let name = scene.store().tokens().resolve(property.property());
            PrimView::new(*scene, property.prim_path()).read_value_at(name, time, read)
        }
        Connected::Nothing => None,
    }
}

/// Where a light input's value comes from.
enum Connected {
    /// Not connected: the input's own value.
    Not,
    /// Connected, to one authored value: that attribute's.
    To(PropertyPath),
    /// Connected to a shader output or several sources: none, so the input
    /// takes its fallback.
    Nothing,
}

/// Where `path`'s input `name` reads its value
/// (`GetValueProducingAttributes`), the prims the connections inspected
/// added to `sources`.
fn connected_source(
    scene: &Scene<'_>,
    path: PathId,
    name: &str,
    sources: &mut Vec<PathId>,
) -> Connected {
    let prim = PrimView::new(*scene, path);
    if name.starts_with("inputs:")
        && let Some(property) = prim.property_path(name)
    {
        let connected = scene.connected_sources(property);
        if !connected.sources.is_empty() || !connected.invalid.is_empty() {
            let found = scene.value_sources(property);
            for dependency in &found.dependencies {
                if dependency.prim != path && !sources.contains(&dependency.prim) {
                    sources.push(dependency.prim);
                }
            }
            return match found.sources.as_slice() {
                [one] if one.kind == ValueSourceKind::AuthoredValue => Connected::To(one.attribute),
                _ => Connected::Nothing,
            };
        }
    }
    Connected::Not
}

/// `color * temperature_color * intensity * 2^exposure / size_factor`.
fn radiance(emission: &LightEmission) -> [f64; 3] {
    let scalar = f64::from(emission.intensity) * libm::exp2(f64::from(emission.exposure))
        / emission.size_factor;
    core::array::from_fn(|i| {
        f64::from(emission.color[i]) * f64::from(emission.temperature_color[i]) * scalar
    })
}

/// The `sizeFactor` of a normalized light: see
/// [`LightEmission::size_factor`].
pub(crate) fn size_factor(geometry: &LightGeometry, matrix: &[[f64; 4]; 4]) -> f64 {
    let axis = |row: usize| [matrix[row][0], matrix[row][1], matrix[row][2]];
    let (x, y, z) = (axis(0), axis(1), axis(2));
    let factor = match *geometry {
        LightGeometry::Rect { width, height, .. } => {
            f64::from(width) * f64::from(height) * length(cross(x, y))
        }
        LightGeometry::Disk { radius } => {
            core::f64::consts::PI * f64::from(radius) * f64::from(radius) * length(cross(x, y))
        }
        LightGeometry::Sphere { radius, .. } => {
            let [a, b, c] = singular_values([x, y, z]).map(|s| s * f64::from(radius));
            ellipsoid_area(a, b, c)
        }
        LightGeometry::Cylinder {
            radius, length: l, ..
        } => {
            let along = length(x);
            if along == 0. {
                0.
            } else {
                // The cross-section perpendicular to the axis: the images
                // of Y and Z with their components along X removed.
                let unit = x.map(|v| v / along);
                let y = sub(y, scale(unit, dot(y, unit)));
                let z = sub(z, scale(unit, dot(z, unit)));
                let [a, b] = singular_values_2(y, z).map(|s| s * f64::from(radius));
                f64::from(l) * along * ellipse_perimeter(a, b)
            }
        }
        LightGeometry::Distant { angle } => {
            let theta = (f64::from(angle).to_radians() / 2.).clamp(0., core::f64::consts::PI);
            let sin2 = libm::sin(theta) * libm::sin(theta);
            if theta == 0. {
                1.
            } else if theta <= core::f64::consts::FRAC_PI_2 {
                sin2 * core::f64::consts::PI
            } else {
                (2. - sin2) * core::f64::consts::PI
            }
        }
        LightGeometry::Mesh { area } => area,
        LightGeometry::Dome { .. }
        | LightGeometry::Portal { .. }
        | LightGeometry::Geometry { .. } => 1.,
    };
    // A light the transform flattens has no area to spread over: emit as
    // if not normalized rather than divide by zero.
    if factor > 0. && factor.is_finite() {
        factor
    } else {
        1.
    }
}

/// The world-space area of the mesh at `path`: its faces (holes left out)
/// fanned from their first vertex, through `matrix`; 0 for a mesh without
/// a valid topology.
fn mesh_area(scene: &Scene<'_>, path: PathId, time: Time, matrix: &[[f64; 4]; 4]) -> f64 {
    let Some(mesh) = crate::stage::StageMesh::read(scene, path, time) else {
        return 0.;
    };
    let input = mesh.input();
    let topology = input.topology;
    let world = |index: i32| -> Option<[f64; 3]> {
        let p = input.points.get(usize::try_from(index).ok()?)?;
        let p = p.map(f64::from);
        Some(core::array::from_fn(|j| {
            p[0] * matrix[0][j] + p[1] * matrix[1][j] + p[2] * matrix[2][j] + matrix[3][j]
        }))
    };
    let mut area = 0.;
    let mut first = 0_usize;
    for (face, &count) in topology.face_vertex_counts.iter().enumerate() {
        let Ok(count) = usize::try_from(count) else {
            return 0.;
        };
        let Some(corners) = topology.face_vertex_indices.get(first..first + count) else {
            return 0.;
        };
        first += count;
        if topology
            .hole_indices
            .iter()
            .any(|&hole| usize::try_from(hole) == Ok(face))
        {
            continue;
        }
        let Some(origin) = corners.first().and_then(|&corner| world(corner)) else {
            continue;
        };
        for pair in corners[1..].windows(2) {
            if let (Some(b), Some(c)) = (world(pair[0]), world(pair[1])) {
                area += length(cross(sub(b, origin), sub(c, origin))) / 2.;
            }
        }
    }
    area
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn length(a: [f64; 3]) -> f64 {
    libm::sqrt(dot(a, a))
}

fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn scale(a: [f64; 3], s: f64) -> [f64; 3] {
    a.map(|v| v * s)
}

fn normalized(a: [f64; 3]) -> [f64; 3] {
    let l = length(a);
    if l > 0. { a.map(|v| v / l) } else { [0.; 3] }
}

/// The singular values of the 3x3 matrix whose rows are `rows`: the square
/// roots of the eigenvalues of its Gram matrix, by the trigonometric
/// solution of the symmetric eigenproblem, largest first.
fn singular_values(rows: [[f64; 3]; 3]) -> [f64; 3] {
    let g = |i: usize, j: usize| dot(rows[i], rows[j]);
    let (a, b, c) = (g(0, 0), g(1, 1), g(2, 2));
    let (d, e, f) = (g(0, 1), g(1, 2), g(0, 2));
    let off = d * d + e * e + f * f;
    let eigen = if off == 0. {
        let mut diagonal = [a, b, c];
        diagonal.sort_by(|x, y| y.total_cmp(x));
        diagonal
    } else {
        let q = (a + b + c) / 3.;
        let p =
            libm::sqrt(((a - q) * (a - q) + (b - q) * (b - q) + (c - q) * (c - q) + 2. * off) / 6.);
        // det((G - qI) / p) / 2, clamped to acos's domain.
        let (a, b, c) = ((a - q) / p, (b - q) / p, (c - q) / p);
        let (d, e, f) = (d / p, e / p, f / p);
        let r =
            ((a * (b * c - e * e) - d * (d * c - e * f) + f * (d * e - b * f)) / 2.).clamp(-1., 1.);
        let phi = libm::acos(r) / 3.;
        let first = q + 2. * p * libm::cos(phi);
        let third = q + 2. * p * libm::cos(phi + 2. * core::f64::consts::PI / 3.);
        [first, 3. * q - first - third, third]
    };
    eigen.map(|v| libm::sqrt(v.max(0.)))
}

/// The singular values of the 3x2 map taking the unit circle's axes to `u`
/// and `v`: the ellipse's semi-axes.
fn singular_values_2(u: [f64; 3], v: [f64; 3]) -> [f64; 2] {
    let (a, b, c) = (dot(u, u), dot(v, v), dot(u, v));
    let mean = (a + b) / 2.;
    let spread = libm::sqrt((a - b) * (a - b) / 4. + c * c);
    [mean + spread, mean - spread].map(|v| libm::sqrt(v.max(0.)))
}

/// The surface area of an ellipsoid of semi-axes `a`, `b`, `c` by Knud
/// Thomsen's formula (`p = 1.6075`): exact for a sphere, within 1.061%.
fn ellipsoid_area(a: f64, b: f64, c: f64) -> f64 {
    const P: f64 = 1.6075;
    let (a, b, c) = (libm::pow(a, P), libm::pow(b, P), libm::pow(c, P));
    4. * core::f64::consts::PI * libm::pow((a * b + a * c + b * c) / 3., 1. / P)
}

/// The perimeter of an ellipse of semi-axes `a`, `b` by Ramanujan's second
/// formula: exact for a circle.
fn ellipse_perimeter(a: f64, b: f64) -> f64 {
    if a + b == 0. {
        return 0.;
    }
    let h = (a - b) * (a - b) / ((a + b) * (a + b));
    core::f64::consts::PI * (a + b) * (1. + 3. * h / (10. + libm::sqrt(4. - 3. * h)))
}

#[cfg(test)]
mod tests {
    use alloc::sync::Arc;
    use alloc::vec::Vec;
    use core::f64::consts::PI;

    use layerstack::{
        EditTarget, InMemoryStore, LayerId, LiveStage, NoAssets, PropertyPath, StageOptions, Time,
        Transaction, Value,
    };
    use layerstack_schemas::usd_lux::LightApiEdit;
    use layerstack_schemas::{Scene, SchemaEdit};

    use super::{LightGeometry, LightItem, LightKind, TargetPath, singular_values, size_factor};
    use crate::{DrawDiff, DrawList, DrawOptions};

    const SCENE: &str = r#"#usda 1.0
def Xform "World" {
    def Camera "Eye" {
        float focalLength = 35
        float2 clippingRange = (0.1, 100)
        double3 xformOp:translate.timeSamples = {0: (0, 1, 8), 10: (0, 1, 4)}
        uniform token[] xformOpOrder = ["xformOp:translate"]
    }
    def Xform "Rig" {
        double3 xformOp:scale = (2, 2, 2)
        uniform token[] xformOpOrder = ["xformOp:scale"]
        def SphereLight "Bulb" {
            float inputs:radius = 0.5
            float inputs:intensity = 8
            float inputs:exposure = 1
            bool inputs:normalize = true
            double3 xformOp:translate = (0, 1, 0)
            uniform token[] xformOpOrder = ["xformOp:translate"]
        }
    }
    def RectLight "Panel" {
        float inputs:width = 2
        float inputs:height = 0.5
        bool inputs:normalize = true
        asset inputs:texture:file = @panel.png@
        double3 xformOp:scale = (3, 2, 1)
        uniform token[] xformOpOrder = ["xformOp:scale"]
    }
    def DistantLight "Sun" (
        prepend apiSchemas = ["ShadowAPI"]
    ) {
        bool inputs:enableColorTemperature = true
        float inputs:colorTemperature = 4000
        float inputs:intensity.timeSamples = {0: 1000, 10: 3000}
        float3 xformOp:rotateXYZ = (-90, 0, 0)
        uniform token[] xformOpOrder = ["xformOp:rotateXYZ"]
    }
    def DiskLight "Spot" (
        prepend apiSchemas = ["ShapingAPI"]
    ) {
        float inputs:shaping:cone:angle = 30
        float inputs:shaping:cone:softness = 0.25
        rel collection:lightLink:includes = </World/Rig>
        uniform bool collection:lightLink:includeRoot = false
    }
    def DomeLight_1 "Sky" {
        asset inputs:texture:file = @./sky.exr@
        token inputs:texture:format = "latlong"
    }
    def CylinderLight "Tube" {
        float inputs:length = 2
        float inputs:radius = 0.25
        bool inputs:normalize = true
        bool treatAsLine = true
        double3 xformOp:scale = (2, 3, 3)
        uniform token[] xformOpOrder = ["xformOp:scale"]
    }
}
"#;

    struct Fixture {
        store: InMemoryStore,
        live: LiveStage,
        list: DrawList,
    }

    impl Fixture {
        fn new() -> (Self, DrawDiff) {
            let mut store = InMemoryStore::default();
            let read = layerstack_io::usda::read_usda(
                SCENE,
                LayerId(1),
                store.tokens(),
                store.paths(),
                &mut NoAssets,
            );
            assert!(
                !read.has_errors(),
                "{:?}",
                read.diagnostics().collect::<Vec<_>>()
            );
            store.insert_layer(read.emitted.layer);
            store.set_layer_identifier(LayerId(1), "set/scene.usda");
            let schemas = Arc::new(layerstack_schemas::openusd(store.tokens()));
            let live = LiveStage::compose(
                &mut store,
                LayerId(1),
                StageOptions {
                    schemas: Some(schemas),
                    ..StageOptions::default()
                },
            );
            let mut list = DrawList::new(DrawOptions {
                time: Time::at(0.0),
                ..DrawOptions::default()
            });
            let diff = list.refresh(&Scene::new(live.stage(), &store));
            (Self { store, live, list }, diff)
        }

        fn edit(&mut self, author: impl FnOnce(&mut SchemaEdit<'_>)) -> DrawDiff {
            let mut edit = SchemaEdit::new(
                self.live.stage(),
                &mut self.store,
                EditTarget::for_layer(LayerId(1)),
            )
            .unwrap();
            author(&mut edit);
            let transaction = edit.finish();
            let applied = self.live.apply(&mut self.store, &transaction).unwrap();
            let scene = Scene::new(self.live.stage(), &self.store);
            self.list.apply_changes(&scene, &applied.changes)
        }

        fn path(&self, text: &str) -> layerstack::PathId {
            self.store.path(text)
        }
    }

    fn close(a: f64, b: f64) {
        assert!((a - b).abs() <= 1e-12 * b.abs().max(1.), "{a} != {b}");
    }

    #[test]
    fn a_refresh_lists_lights_with_renderer_ready_values() {
        let (fixture, diff) = Fixture::new();
        let list = &fixture.list;
        assert_eq!(diff.lights_added.len(), 6);
        assert_eq!(diff.cameras_added, [fixture.path("/World/Eye")]);
        assert_eq!(diff.work.lights_read, 6);
        assert_eq!(diff.work.cameras_read, 1);

        // A sphere of radius 0.5 scaled by 2: area 4π, normalized.
        let bulb = list.light(fixture.path("/World/Rig/Bulb")).unwrap();
        assert_eq!(bulb.kind, LightKind::Sphere);
        assert_eq!(bulb.position, [0., 2., 0.]);
        close(bulb.emission.size_factor, 4. * PI);
        close(bulb.emission.radiance[0], 8. * 2. / (4. * PI));

        // A 2 x 0.5 rectangle scaled by 3 x 2: area 6.
        let panel = list.light(fixture.path("/World/Panel")).unwrap();
        close(panel.emission.size_factor, 6.);
        assert_eq!(panel.direction, [0., 0., -1.]);
        let LightGeometry::Rect { texture, file, .. } = &panel.geometry else {
            panic!("{:?}", panel.geometry);
        };
        assert_eq!(texture.as_deref(), Some("panel.png"));
        // A search path is kept as authored.
        let file = file.as_ref().unwrap();
        assert_eq!(
            (file.identifier.as_deref(), file.layer),
            (Some("panel.png"), Some(LayerId(1)))
        );

        // The sun: rotated to shine down, blackbody tinted, its fallback
        // angle unused without `normalize`.
        let sun = list.light(fixture.path("/World/Sun")).unwrap();
        assert!(sun.direction[1] < -0.999_999, "{:?}", sun.direction);
        assert_eq!(sun.emission.color_temperature, Some(4000.));
        let rgb = layerstack_schemas::light::blackbody_temperature_rgb(4000.).unwrap();
        assert_eq!(sun.emission.temperature_color, rgb);
        close(sun.emission.radiance[2], f64::from(rgb[2]) * 1000.);
        assert_eq!(sun.emission.size_factor, 1.);
        assert!(
            sun.shadow
                .is_some_and(|shadow| shadow.enable && shadow.distance == -1.)
        );
        assert!(sun.shaping.is_none());

        let spot = list.light(fixture.path("/World/Spot")).unwrap();
        let shaping = spot.shaping.as_ref().unwrap();
        assert_eq!((shaping.cone_angle, shaping.cone_softness), (30., 0.25));
        assert!(!spot.light_link.include_root);
        assert_eq!(spot.light_link.includes.len(), 1);
        assert!(spot.shadow_link.include_root);

        let sky = list.light(fixture.path("/World/Sky")).unwrap();
        let LightGeometry::Dome {
            texture,
            file,
            format,
            pole_axis,
        } = &sky.geometry
        else {
            panic!("{:?}", sky.geometry);
        };
        assert_eq!(texture.as_deref(), Some("./sky.exr"));
        // Anchored to the layer authoring it, as a material's texture is.
        let file = file.as_ref().unwrap();
        assert_eq!(file.identifier.as_deref(), Some("./set/sky.exr"));
        assert!(!file.udim);
        assert_eq!(&**format, "latlong");
        assert_eq!(pole_axis.as_deref(), Some("scene"));

        // A tube of radius 0.25, length 2, scaled 2 along its axis and 3
        // across: side area 2π (0.75) (4).
        let tube = list.light(fixture.path("/World/Tube")).unwrap();
        close(tube.emission.size_factor, 2. * PI * 0.75 * 4.);
        assert!(matches!(
            tube.geometry,
            LightGeometry::Cylinder {
                treat_as_line: true,
                ..
            }
        ));

        let eye = list.camera(fixture.path("/World/Eye")).unwrap();
        let camera = eye.camera.as_ref().unwrap();
        assert_eq!(camera.view_matrix()[3][2], -8.);
    }

    #[test]
    fn a_light_edit_reads_only_that_light() {
        let (mut fixture, _) = Fixture::new();
        let bulb = fixture.path("/World/Rig/Bulb");
        let diff = fixture.edit(|edit| {
            LightApiEdit::new(edit, bulb)
                .unwrap()
                .unwrap()
                .set_intensity(edit, 16.);
        });
        assert_eq!(diff.lights_changed, [crate::LightId::from(bulb)]);
        assert_eq!(diff.work.lights_read, 1);
        assert_eq!(diff.work.cameras_read, 0);
        assert_eq!(diff.work.items_read, 0);
        close(
            fixture.list.light(bulb).unwrap().emission.radiance[0],
            16. * 2. / (4. * PI),
        );
        // Moving the rig moves the bulb, and nothing else.
        let rig = fixture.path("/World/Rig");
        let name = fixture.store.tokens().intern("xformOp:scale");
        let mut scale = Transaction::new();
        scale.set_default(
            EditTarget::for_layer(LayerId(1)).property(PropertyPath::new(rig, name)),
            Value::Vec3d([3., 3., 3.]),
        );
        let applied = fixture.live.apply(&mut fixture.store, &scale).unwrap();
        let scene = Scene::new(fixture.live.stage(), &fixture.store);
        let diff = fixture.list.apply_changes(&scene, &applied.changes);
        assert_eq!(diff.lights_changed, [crate::LightId::from(bulb)]);
        assert_eq!(diff.work.lights_read, 1);
        // A property the light does not read: nothing read.
        let aim = fixture.store.tokens().intern("aim");
        let mut relationship = Transaction::new();
        relationship.create_property(
            EditTarget::for_layer(LayerId(1)).property(PropertyPath::new(bulb, aim)),
            layerstack::PropertySpec::relationship(),
        );
        let applied = fixture
            .live
            .apply(&mut fixture.store, &relationship)
            .unwrap();
        let scene = Scene::new(fixture.live.stage(), &fixture.store);
        let diff = fixture.list.apply_changes(&scene, &applied.changes);
        assert_eq!(diff.work.lights_read, 0);
        assert!(diff.is_empty());
    }

    #[test]
    fn a_time_change_reads_only_what_might_vary() {
        let (mut fixture, _) = Fixture::new();
        let scene = Scene::new(fixture.live.stage(), &fixture.store);
        let diff = fixture.list.set_time(&scene, Time::at(10.0));
        let sun = fixture.path("/World/Sun");
        let eye = fixture.path("/World/Eye");
        assert_eq!(diff.lights_changed, [crate::LightId::from(sun)]);
        assert_eq!(diff.cameras_changed, [eye]);
        assert_eq!((diff.work.lights_read, diff.work.cameras_read), (1, 1));
        close(
            fixture.list.light(sun).unwrap().emission.intensity.into(),
            3000.,
        );
        let camera = fixture.list.camera(eye).unwrap().camera.as_ref().unwrap();
        assert_eq!(camera.view_matrix()[3][2], -4.);
    }

    #[test]
    fn a_new_light_is_added_by_its_resync() {
        let (mut fixture, _) = Fixture::new();
        let lamp = fixture.path("/World/Lamp");
        let diff = fixture.edit(|edit| {
            edit.define_prim(lamp, "SphereLight").unwrap();
        });
        assert_eq!(diff.lights_added, [crate::LightId::from(lamp)]);
        assert_eq!(diff.work.lights_read, 1);
    }

    #[test]
    fn sizes_follow_the_transform() {
        // A shear keeps a sphere's volume but not its area: the singular
        // values of [[1, 1, 0], [0, 1, 0], [0, 0, 1]] are φ, 1/φ and 1.
        let phi = f64::midpoint(1., libm::sqrt(5.));
        let values = singular_values([[1., 1., 0.], [0., 1., 0.], [0., 0., 1.]]);
        close(values[0], phi);
        close(values[1], 1.);
        close(values[2], 1. / phi);
        let identity = [
            [1., 0., 0., 0.],
            [0., 1., 0., 0.],
            [0., 0., 1., 0.],
            [0., 0., 0., 1.],
        ];
        let sphere = LightGeometry::Sphere {
            radius: 2.,
            treat_as_point: true,
        };
        close(size_factor(&sphere, &identity), 16. * PI);
        let distant = |angle| size_factor(&LightGeometry::Distant { angle }, &identity);
        assert_eq!(distant(0.), 1.);
        close(distant(90.), PI / 2.);
        close(distant(270.), (2. - 0.5) * PI);
        let mut flat = identity;
        flat[1] = [0.; 4];
        let disk = LightGeometry::Disk { radius: 1. };
        assert_eq!(size_factor(&disk, &flat), 1.);
        close(size_factor(&disk, &identity), PI);
    }

    /// `stagehand_instanced_lights/scene.usda`, its stage and a refreshed
    /// draw list.
    fn instanced() -> (InMemoryStore, LiveStage, DrawList) {
        let mut store = InMemoryStore::default();
        let read = layerstack_io::usda::read_usda(
            include_str!(
                "../../layerstack_conformance/fixtures/stagehand_instanced_lights/scene.usda"
            ),
            LayerId(1),
            store.tokens(),
            store.paths(),
            &mut NoAssets,
        );
        assert!(!read.has_errors());
        store.insert_layer(read.emitted.layer);
        let schemas = Arc::new(layerstack_schemas::openusd(store.tokens()));
        let live = LiveStage::compose(
            &mut store,
            LayerId(1),
            StageOptions {
                schemas: Some(schemas),
                ..StageOptions::default()
            },
        );
        let mut list = DrawList::new(DrawOptions::default());
        list.refresh(&Scene::new(live.stage(), &store));
        (store, live, list)
    }

    /// The lights and cameras of `stagehand_instanced_lights/scene.usda` at
    /// three times against what usd-core answers: those inside native
    /// instances once per instance, by their instance proxies' paths, with
    /// the proxies' `ComputeLocalToWorldTransform` and `ComputeVisibility`;
    /// those inside a point instancer's prototype once per unmasked
    /// instance, placed as `ComputeInstanceTransformsAtTime` places it; a
    /// `MeshLightAPI` mesh and a `GeometryLight`.
    #[test]
    fn instanced_lights_match_openusd() {
        use crate::{InstanceId, LightId, LightInstance};
        use serde_json::Value as Json;
        let oracle: Json = serde_json::from_str(include_str!(
            "../../layerstack_conformance/fixtures/stagehand_instanced_lights/oracle.json"
        ))
        .unwrap();
        assert_eq!(
            oracle["version"].as_str(),
            Some(layerstack_schemas::OPENUSD_VERSION)
        );
        let (store, live, mut list) = instanced();
        let scene = Scene::new(live.stage(), &store);
        let rows = oracle["rows"].as_array().unwrap();
        assert_eq!(rows.len(), 48);
        let draws = oracle["draws"].as_array().unwrap();
        assert_eq!(draws.len(), 20);
        for time in [Time::Default, Time::at(0.0), Time::at(10.0)] {
            if list.options().time != time {
                list.set_time(&scene, time);
            }
            let at_time: Vec<&Json> = rows
                .iter()
                .filter(|row| row["time"].as_f64().map_or(Time::Default, Time::at) == time)
                .collect();
            let mut lights = Vec::new();
            let mut cameras = Vec::new();
            for row in at_time {
                let path = store.path(row["path"].as_str().unwrap());
                let at = alloc::format!("{} {time:?}", row["path"]);
                let world = |i: usize, j: usize| row["world"][i][j].as_f64().unwrap();
                let (matrix, hidden) = if row["camera"] == true {
                    cameras.push(path);
                    let camera = list.camera(path).unwrap_or_else(|| panic!("{at}"));
                    let computed = camera.camera.as_ref().unwrap();
                    (*computed.camera_to_world(), None)
                } else {
                    let instance = row["instance"].as_object().map(|instance| LightInstance {
                        instancer: store.path(instance["instancer"].as_str().unwrap()),
                        id: instance["id"].as_i64().map_or_else(
                            || {
                                let index = instance["index"].as_u64().unwrap();
                                InstanceId::Index(u32::try_from(index).unwrap())
                            },
                            InstanceId::Authored,
                        ),
                    });
                    let id = LightId { path, instance };
                    lights.push(id);
                    let light = list
                        .light(id)
                        .unwrap_or_else(|| panic!("{at} is not listed"));
                    let kind = match row["type"].as_str().unwrap() {
                        "Mesh" => LightKind::Mesh,
                        "GeometryLight" => LightKind::Geometry,
                        "DiskLight" => LightKind::Disk,
                        _ => LightKind::Sphere,
                    };
                    assert_eq!(light.kind, kind, "{at}");
                    (light.matrix, Some(light.hidden))
                };
                for (i, matrix_row) in matrix.iter().enumerate() {
                    for (j, value) in matrix_row.iter().enumerate() {
                        assert!((value - world(i, j)).abs() <= 1e-12, "{at}: world {i} {j}");
                    }
                }
                if let Some(hidden) = hidden {
                    assert_eq!(hidden, row["visibility"] == "invisible", "{at}");
                }
            }
            lights.sort();
            cameras.sort();
            let listed: Vec<LightId> = list.lights().map(|light| light.id()).collect();
            assert_eq!(listed, lights, "{time:?}: every light listed, and no other");
            let listed: Vec<_> = list.cameras().map(|camera| camera.path).collect();
            assert_eq!(listed, cameras, "{time:?}");
            // Each point instancer's draws: its instances at this time, in
            // its order, as `ComputeInstanceTransformsAtTime` keeps them.
            let mut drawn = 0;
            for item in list.items() {
                let crate::ItemSource::PointInstancer { instancer, .. } = item.source else {
                    continue;
                };
                let expected: Vec<&Json> = draws
                    .iter()
                    .filter(|row| {
                        row["time"].as_f64().map_or(Time::Default, Time::at) == time
                            && store.path(row["instancer"].as_str().unwrap()) == instancer
                            && store.path(row["path"].as_str().unwrap()) == item.prim
                    })
                    .collect();
                let at = alloc::format!("{:?} {time:?}", item.prim);
                let ids: Vec<i64> = expected
                    .iter()
                    .map(|row| row["id"].as_i64().unwrap())
                    .collect();
                assert_eq!(item.ids, ids, "{at}");
                assert_eq!(item.matrices.len(), expected.len(), "{at}");
                for (matrix, row) in item.matrices.iter().zip(&expected) {
                    for (i, matrix_row) in matrix.iter().enumerate() {
                        for (j, value) in matrix_row.iter().enumerate() {
                            let world = row["world"][i][j].as_f64().unwrap();
                            assert!((value - world).abs() <= 1e-12, "{at}: world {i} {j}");
                        }
                    }
                }
                drawn += expected.len();
            }
            let rows = draws
                .iter()
                .filter(|row| row["time"].as_f64().map_or(Time::Default, Time::at) == time);
            assert_eq!(drawn, rows.count(), "{time:?}: every instance drawn");
        }
    }

    /// Moving one native instance reads its own light and camera again,
    /// not the other instances'; moving a point instancer's instances
    /// reads the lights it places; a mesh light normalizes by its
    /// world-space area.
    #[test]
    fn instanced_lights_follow_their_instances() {
        use crate::{InstanceId, LightId, LightInstance};
        let (mut store, mut live, mut list) = instanced();
        let north = store.path("/World/Lamps/North");
        let translate = store.tokens().intern("xformOp:translate");
        let mut moving = Transaction::new();
        moving.set_default(
            EditTarget::for_layer(LayerId(1)).property(PropertyPath::new(north, translate)),
            Value::Vec3d([6., 0., 0.]),
        );
        let applied = live.apply(&mut store, &moving).unwrap();
        let scene = Scene::new(live.stage(), &store);
        let diff = list.apply_changes(&scene, &applied.changes);
        let bulb = store.path("/World/Lamps/North/Bulb");
        assert_eq!(diff.lights_changed, [LightId::from(bulb)]);
        assert_eq!(diff.cameras_changed, [store.path("/World/Lamps/North/Eye")]);
        assert_eq!((diff.work.lights_read, diff.work.cameras_read), (1, 1));
        assert_eq!(list.light(bulb).unwrap().position, [6., 1., -2.]);

        let field = store.path("/World/Field");
        let positions = store.tokens().intern("positions");
        let intensity = store.tokens().intern("inputs:intensity");
        let mut placing = Transaction::new();
        placing.set_default(
            EditTarget::for_layer(LayerId(1)).property(PropertyPath::new(field, positions)),
            Value::array(alloc::vec![
                Value::Vec3f([0., 0., 1.]),
                Value::Vec3f([1., 0., 1.]),
                Value::Vec3f([2., 0., 1.]),
                Value::Vec3f([3., 0., 1.]),
            ]),
        );
        let applied = live.apply(&mut store, &placing).unwrap();
        let scene = Scene::new(live.stage(), &store);
        let diff = list.apply_changes(&scene, &applied.changes);
        let flame = store.path("/World/Field/Protos/Torch/Flame");
        let placed = |index| LightId {
            path: flame,
            instance: Some(LightInstance {
                instancer: field,
                id: InstanceId::Index(index),
            }),
        };
        assert_eq!(diff.lights_changed, [placed(0), placed(2)]);
        assert_eq!(diff.work.lights_read, 2);
        assert_eq!(list.light(placed(2)).unwrap().position, [2., 3., 1.]);
        // The prototype's light itself: each instance's read again.
        let mut brighter = Transaction::new();
        brighter.set_default(
            EditTarget::for_layer(LayerId(1)).property(PropertyPath::new(flame, intensity)),
            Value::Float(40.),
        );
        let applied = live.apply(&mut store, &brighter).unwrap();
        let scene = Scene::new(live.stage(), &store);
        let diff = list.apply_changes(&scene, &applied.changes);
        assert_eq!(diff.lights_changed, [placed(0), placed(2)]);
        assert_eq!(diff.work.lights_read, 2);
        assert_eq!(diff.work.items_read, 0);

        // The rig's bulb, edited where the instances reference it: every
        // instance's light read again, and nothing else.
        let rig_bulb = store.path("/LampRig/Bulb");
        let mut brighter = Transaction::new();
        brighter.set_default(
            EditTarget::for_layer(LayerId(1)).property(PropertyPath::new(rig_bulb, intensity)),
            Value::Float(3.),
        );
        let applied = live.apply(&mut store, &brighter).unwrap();
        let scene = Scene::new(live.stage(), &store);
        let diff = list.apply_changes(&scene, &applied.changes);
        let bulbs: Vec<LightId> = ["North", "South", "Dark"]
            .map(|lamp| LightId::from(store.path(&alloc::format!("/World/Lamps/{lamp}/Bulb"))))
            .into_iter()
            .collect::<alloc::collections::BTreeSet<_>>()
            .into_iter()
            .collect();
        assert_eq!(diff.lights_changed, bulbs, "{:?}", applied.changes);
        assert_eq!(diff.work.lights_read, 3);
        assert_eq!(diff.work.cameras_read, 0);

        // A 2 x 1 quad scaled by 3 along Y: 6 square units.
        let panel = list.light(store.path("/World/Panel")).unwrap();
        assert_eq!(panel.geometry, LightGeometry::Mesh { area: 6. });
        assert_eq!(panel.emission.radiance, [1., 1., 1.]);
        let glow = list.light(store.path("/World/Glow")).unwrap();
        assert_eq!(
            glow.geometry,
            LightGeometry::Geometry {
                geometry: Some(store.path("/World/Panel"))
            }
        );
    }

    /// A point instancer authoring `ids` keys the lights it places by id:
    /// reordering and compacting its arrays moves them, listed as changed,
    /// never removed and added again; dropping an id removes its light.
    #[test]
    fn placed_lights_follow_their_ids() {
        use crate::{InstanceId, LightId, LightInstance};
        let (mut store, mut live, mut list) = instanced();
        let swarm = store.path("/World/Swarm");
        let firefly = store.path("/World/Swarm/Protos/Firefly");
        let placed = |id| LightId {
            path: firefly,
            instance: Some(LightInstance {
                instancer: swarm,
                id: InstanceId::Authored(id),
            }),
        };
        let listed: Vec<LightId> = list
            .lights()
            .map(LightItem::id)
            .filter(|id| id.path == firefly)
            .collect();
        assert_eq!(listed, [placed(7), placed(11)], "id 3 is masked");
        let arrays = |store: &mut InMemoryStore, ids: &[i64], positions: &[[f32; 3]]| {
            let tokens = store.tokens();
            let property = |name: &str| {
                EditTarget::for_layer(LayerId(1))
                    .property(PropertyPath::new(swarm, tokens.intern(name)))
            };
            let mut edit = Transaction::new();
            edit.set_default(
                property("protoIndices"),
                Value::array(ids.iter().map(|_| Value::Int(0)).collect()),
            );
            edit.set_default(
                property("ids"),
                Value::array(ids.iter().map(|&id| Value::Int64(id)).collect()),
            );
            edit.set_default(
                property("positions"),
                Value::array(positions.iter().map(|&p| Value::Vec3f(p)).collect()),
            );
            edit
        };

        // Reversed, the masked instance last: the same instances, unmoved.
        let edit = arrays(
            &mut store,
            &[11, 3, 7],
            &[[2., 2., 0.], [1., 2., 0.], [0., 2., 0.]],
        );
        let applied = live.apply(&mut store, &edit).unwrap();
        let diff = list.apply_changes(&Scene::new(live.stage(), &store), &applied.changes);
        assert!(diff.lights_added.is_empty() && diff.lights_removed.is_empty());
        assert!(diff.lights_changed.is_empty(), "{:?}", diff.lights_changed);

        // Compacted (the masked instance dropped) and moved: two matrix
        // changes.
        let edit = arrays(&mut store, &[7, 11], &[[0., 2., 1.], [2., 2., 1.]]);
        let applied = live.apply(&mut store, &edit).unwrap();
        let diff = list.apply_changes(&Scene::new(live.stage(), &store), &applied.changes);
        assert!(diff.lights_added.is_empty() && diff.lights_removed.is_empty());
        assert_eq!(diff.lights_changed, [placed(7), placed(11)]);
        assert_eq!(list.light(placed(11)).unwrap().position, [2., 2., 6.]);

        // An id gone: its light removed.
        let edit = arrays(&mut store, &[11], &[[2., 2., 1.]]);
        let applied = live.apply(&mut store, &edit).unwrap();
        let diff = list.apply_changes(&Scene::new(live.stage(), &store), &applied.changes);
        assert_eq!(diff.lights_removed, [placed(7)]);
        assert!(diff.lights_added.is_empty() && diff.lights_changed.is_empty());
    }

    /// The flock samples `protoIndices`, `ids`, `positions` and
    /// `invisibleIds`; the beacons only `invisibleIds`. A time change
    /// derives both again: draws and lights of instances that exist (or are
    /// unmasked) only at the new time are added, those of instances gone
    /// or masked removed. The field and the swarm, whose arrays hold no
    /// time samples, derive nothing.
    #[test]
    fn instances_sampled_over_time_come_and_go() {
        use crate::{InstanceId, ItemInstance, LightId, LightInstance};
        let (store, live, mut list) = instanced();
        let scene = Scene::new(live.stage(), &store);
        let flock = store.path("/World/Flock");
        let beacons = store.path("/World/Beacons");
        let glow = store.path("/World/Flock/Protos/Moth/Glow");
        let wick = store.path("/World/Beacons/Protos/Lantern/Wick");
        let moth = |id| LightId {
            path: glow,
            instance: Some(LightInstance {
                instancer: flock,
                id: InstanceId::Authored(id),
            }),
        };
        let lantern = |index| LightId {
            path: wick,
            instance: Some(LightInstance {
                instancer: beacons,
                id: InstanceId::Index(index),
            }),
        };
        let item = |prim: &str| {
            let prim = store.path(prim);
            list.items().find(|item| item.prim == prim).unwrap().id
        };
        let body = item("/World/Flock/Protos/Moth/Body");
        let pebble = item("/World/Flock/Protos/Pebble");
        let case = item("/World/Beacons/Protos/Lantern/Case");
        let shaft = item("/World/Field/Protos/Torch/Shaft");
        let instances = |pairs: &[(crate::ItemId, i64)]| -> Vec<ItemInstance> {
            pairs
                .iter()
                .map(|&(item, id)| ItemInstance { item, id })
                .collect()
        };
        let of = |ids: &[LightId], path: layerstack::PathId| -> Vec<LightId> {
            ids.iter().copied().filter(|id| id.path == path).collect()
        };
        // The flock has no instances at the default time.
        assert!(list.item(body).unwrap().hidden() && list.item(pebble).unwrap().hidden());
        assert_eq!(list.lights().filter(|light| light.path == glow).count(), 0);

        let diff = list.set_time(&scene, Time::at(0.0));
        assert_eq!(
            diff.work.instancers_rederived, 2,
            "the flock and the beacons"
        );
        assert_eq!(of(&diff.lights_added, glow), [moth(1)]);
        assert_eq!(of(&diff.lights_removed, wick), [lantern(1)]);
        assert!(of(&diff.lights_added, wick).is_empty());
        assert_eq!(diff.instances_added, instances(&[(body, 1), (pebble, 2)]));
        assert_eq!(diff.instances_removed, instances(&[(case, 1)]));
        assert!(diff.visibility.contains(&body) && diff.visibility.contains(&pebble));
        assert!(!diff.matrices.contains(&shaft), "the field is not read");

        let diff = list.set_time(&scene, Time::at(10.0));
        assert_eq!(diff.work.instancers_rederived, 2);
        assert_eq!(of(&diff.lights_added, glow), [moth(2), moth(3)]);
        assert_eq!(of(&diff.lights_removed, glow), [moth(1)]);
        assert_eq!(of(&diff.lights_added, wick), [lantern(1)]);
        assert_eq!(of(&diff.lights_removed, wick), [lantern(0), lantern(2)]);
        assert_eq!(
            diff.instances_added,
            instances(&[(body, 2), (body, 3), (pebble, 1), (case, 1)])
        );
        assert_eq!(
            diff.instances_removed,
            instances(&[(body, 1), (pebble, 2), (case, 0), (case, 2)])
        );
        // Id 4 is masked: neither drawn nor lit.
        assert_eq!(list.item(body).unwrap().ids, [2, 3]);
        assert!(list.light(moth(4)).is_none());
        assert_eq!(list.light(moth(2)).unwrap().position, [1., 1.5, 8.]);

        // Back to the default time: every flock instance gone.
        let diff = list.set_time(&scene, Time::Default);
        assert_eq!(of(&diff.lights_removed, glow), [moth(2), moth(3)]);
        assert!(diff.visibility.contains(&body) && diff.visibility.contains(&pebble));
    }

    /// Every light of `stagehand_lights/scene.usda` at four times against
    /// what usd-core answers: inputs through the `UsdLux` schema API
    /// (authored or fallback), blackbody colors,
    /// `ComputeLocalToWorldTransform`, `ComputeVisibility`, `ShapingAPI`
    /// and `ShadowAPI` inputs and link collections.
    #[test]
    #[expect(
        clippy::cast_possible_truncation,
        reason = "the oracle writes `float` inputs widened to double"
    )]
    fn lights_match_openusd() {
        use serde_json::Value as Json;
        let oracle: Json = serde_json::from_str(include_str!(
            "../../layerstack_conformance/fixtures/stagehand_lights/oracle.json"
        ))
        .unwrap();
        assert_eq!(
            oracle["version"].as_str(),
            Some(layerstack_schemas::OPENUSD_VERSION)
        );
        let mut store = InMemoryStore::default();
        let read = layerstack_io::usda::read_usda(
            include_str!("../../layerstack_conformance/fixtures/stagehand_lights/scene.usda"),
            LayerId(1),
            store.tokens(),
            store.paths(),
            &mut NoAssets,
        );
        store.insert_layer(read.emitted.layer);
        let schemas = Arc::new(layerstack_schemas::openusd(store.tokens()));
        let live = LiveStage::compose(
            &mut store,
            LayerId(1),
            StageOptions {
                schemas: Some(schemas),
                ..StageOptions::default()
            },
        );
        let scene = Scene::new(live.stage(), &store);
        let mut list = DrawList::new(DrawOptions::default());
        list.refresh(&scene);
        let f32_of = |value: &Json| value.as_f64().unwrap() as f32;
        let color_of = |value: &Json| -> [f32; 3] {
            core::array::from_fn(|i| value[i].as_f64().unwrap() as f32)
        };
        let text_of = |value: &Json| value.as_str().map(Arc::<str>::from);
        let rows = oracle["rows"].as_array().unwrap();
        assert_eq!(rows.len(), 36);
        for row in rows {
            let time = row["time"].as_f64().map_or(Time::Default, Time::at);
            if list.options().time != time {
                list.set_time(&scene, time);
            }
            let at = alloc::format!("{} {time:?}", row["path"]);
            let light = list
                .light(store.path(row["path"].as_str().unwrap()))
                .unwrap_or_else(|| panic!("{at} is not listed"));
            let inputs = &row["inputs"];
            for (i, matrix_row) in light.matrix.iter().enumerate() {
                for (j, value) in matrix_row.iter().enumerate() {
                    let expected = row["world"][i][j].as_f64().unwrap();
                    assert!((value - expected).abs() <= 1e-12, "{at}: world {i} {j}");
                }
            }
            assert_eq!(light.hidden, row["visibility"] == "invisible", "{at}");
            let emission = &light.emission;
            assert_eq!(emission.color, color_of(&inputs["color"]), "{at}");
            assert_eq!(emission.intensity, f32_of(&inputs["intensity"]), "{at}");
            assert_eq!(emission.exposure, f32_of(&inputs["exposure"]), "{at}");
            assert_eq!(emission.normalize, inputs["normalize"] == true, "{at}");
            assert_eq!(emission.diffuse, f32_of(&inputs["diffuse"]), "{at}");
            assert_eq!(emission.specular, f32_of(&inputs["specular"]), "{at}");
            if inputs["enableColorTemperature"] == true {
                assert_eq!(
                    emission.color_temperature,
                    Some(f32_of(&inputs["colorTemperature"])),
                    "{at}"
                );
                assert_eq!(
                    emission.temperature_color,
                    color_of(&row["blackbody"]),
                    "{at}"
                );
            } else {
                assert_eq!(emission.color_temperature, None, "{at}");
            }
            let attribute = &row["attributes"];
            match &light.geometry {
                LightGeometry::Distant { angle } => {
                    assert_eq!(*angle, f32_of(&inputs["angle"]), "{at}");
                }
                LightGeometry::Sphere {
                    radius,
                    treat_as_point,
                } => {
                    assert_eq!(*radius, f32_of(&inputs["radius"]), "{at}");
                    assert_eq!(*treat_as_point, attribute["treatAsPoint"] == true, "{at}");
                }
                LightGeometry::Rect {
                    width,
                    height,
                    texture,
                    file,
                } => {
                    assert_eq!(*width, f32_of(&inputs["width"]), "{at}");
                    assert_eq!(*height, f32_of(&inputs["height"]), "{at}");
                    assert_eq!(*texture, text_of(&inputs["texture:file"]), "{at}");
                    assert_eq!(
                        file.as_ref().map(|file| Arc::from(&*file.asset_path)),
                        *texture,
                        "{at}"
                    );
                }
                LightGeometry::Disk { radius } => {
                    assert_eq!(*radius, f32_of(&inputs["radius"]), "{at}");
                }
                LightGeometry::Cylinder {
                    radius,
                    length,
                    treat_as_line,
                } => {
                    assert_eq!(*radius, f32_of(&inputs["radius"]), "{at}");
                    assert_eq!(*length, f32_of(&inputs["length"]), "{at}");
                    assert_eq!(*treat_as_line, attribute["treatAsLine"] == true, "{at}");
                }
                LightGeometry::Dome {
                    texture,
                    file,
                    format,
                    pole_axis,
                } => {
                    assert_eq!(*texture, text_of(&inputs["texture:file"]), "{at}");
                    assert_eq!(
                        file.as_ref().map(|file| Arc::from(&*file.asset_path)),
                        *texture,
                        "{at}"
                    );
                    assert_eq!(
                        Some(format.clone()),
                        text_of(&inputs["texture:format"]),
                        "{at}"
                    );
                    assert_eq!(*pole_axis, text_of(&attribute["poleAxis"]), "{at}");
                }
                LightGeometry::Portal { width, height } => {
                    assert_eq!(*width, f32_of(&inputs["width"]), "{at}");
                    assert_eq!(*height, f32_of(&inputs["height"]), "{at}");
                }
                LightGeometry::Mesh { .. } | LightGeometry::Geometry { .. } => {
                    panic!("{at}: the oracle lists built-in lights");
                }
            }
            assert_eq!(light.shaping.is_some(), row["shaping"] == true, "{at}");
            if let Some(shaping) = &light.shaping {
                assert_eq!(shaping.cone_angle, f32_of(&inputs["shaping:cone:angle"]));
                assert_eq!(
                    shaping.cone_softness,
                    f32_of(&inputs["shaping:cone:softness"])
                );
                assert_eq!(shaping.focus, f32_of(&inputs["shaping:focus"]));
                assert_eq!(shaping.focus_tint, color_of(&inputs["shaping:focusTint"]));
                assert_eq!(shaping.ies_file, text_of(&inputs["shaping:ies:file"]));
                assert_eq!(
                    shaping.ies_angle_scale,
                    f32_of(&inputs["shaping:ies:angleScale"])
                );
                assert_eq!(
                    shaping.ies_normalize,
                    inputs["shaping:ies:normalize"] == true
                );
            }
            assert_eq!(light.shadow.is_some(), row["shadow"] == true, "{at}");
            if let Some(shadow) = &light.shadow {
                assert_eq!(shadow.enable, inputs["shadow:enable"] == true);
                assert_eq!(shadow.color, color_of(&inputs["shadow:color"]));
                assert_eq!(shadow.distance, f32_of(&inputs["shadow:distance"]));
                assert_eq!(shadow.falloff, f32_of(&inputs["shadow:falloff"]));
                assert_eq!(shadow.falloff_gamma, f32_of(&inputs["shadow:falloffGamma"]));
            }
            for (link, name) in [
                (&light.light_link, "lightLink"),
                (&light.shadow_link, "shadowLink"),
            ] {
                let expected = &row["links"][name];
                assert_eq!(link.include_root, expected["includeRoot"] == true, "{at}");
                let targets = |list: &Json| -> Vec<TargetPath> {
                    list.as_array()
                        .unwrap()
                        .iter()
                        .map(|path| TargetPath::Prim(store.path(path.as_str().unwrap())))
                        .collect()
                };
                assert_eq!(link.includes, targets(&expected["includes"]), "{at}");
                assert_eq!(link.excludes, targets(&expected["excludes"]), "{at}");
            }
        }
    }
}
