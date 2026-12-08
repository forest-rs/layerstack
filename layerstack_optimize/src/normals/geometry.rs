// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

use super::*;
use alloc::format;
use exedra_mesh::{FaceBuildAttrs, MeshBuilder, NormalParams, NormalWeightMode};
use layerstack_schemas::usd_geom::{GprimOrientation, MeshSubdivisionScheme};

const MESH_INPUTS: &[&str] = &[
    "points",
    "faceVertexCounts",
    "faceVertexIndices",
    "holeIndices",
    "orientation",
    "subdivisionScheme",
    "normals",
    "primvars:normals",
    "primvars:normals:indices",
    "creaseIndices",
    "creaseLengths",
    "creaseSharpnesses",
    "cornerIndices",
    "cornerSharpnesses",
];

pub(super) fn generate(
    scene: &Scene<'_>,
    path: PathId,
    options: NormalOptions,
    clock: Option<&dyn Fn() -> u64>,
) -> Result<MeshNormals, NormalError> {
    let now = || clock.map_or(0, |read| read());
    let start = now();
    let unsupported = |detail| NormalError::new(NormalIssue::UnsupportedMesh, path, detail);
    let invalid = |detail| NormalError::new(NormalIssue::InvalidGeometry, path, detail);
    let kernel = |detail| NormalError::new(NormalIssue::Kernel, path, detail);
    let selection = || {
        NormalError::new(
            NormalIssue::InvalidSelection,
            path,
            "select an active, loaded UsdGeomMesh",
        )
    };
    let prim = scene
        .stage()
        .prim(path, scene.store())
        .filter(|prim| prim.is_active() && prim.is_loaded())
        .ok_or_else(selection)?;
    if prim.is_instance_proxy() {
        return Err(unsupported(
            "select the source mesh instead of an instance proxy",
        ));
    }
    let mesh = Mesh::get(scene, path).ok_or_else(selection)?;
    for &name in MESH_INPUTS {
        if prim
            .attribute(name)
            .is_some_and(|attr| attr.value_source_might_be_time_varying())
        {
            return Err(NormalError::new(
                NormalIssue::Animated,
                path,
                format!("{name} has a time-varying value source"),
            ));
        }
    }
    // UsdGeomMesh specifies authored normals for polygonal meshes only.
    let topology = mesh.topology(Time::Default);
    if topology.subdivision_scheme != MeshSubdivisionScheme::None {
        return Err(unsupported("expected subdivisionScheme = \"none\""));
    }
    if let GprimOrientation::Other(orientation) = &topology.orientation {
        return Err(invalid(format!("unknown mesh orientation {orientation}")));
    }
    topology
        .validation
        .map_err(|e| invalid(format!("{}", e.display(scene.store()))))?;
    let points = mesh
        .try_points(Time::Default)
        .map_err(|e| invalid(format!("points: {e}")))?
        .unwrap_or_default();
    if points.is_empty() || topology.face_vertex_counts.is_empty() {
        return Err(invalid("mesh has no polygon geometry".into()));
    }
    if points
        .iter()
        .flatten()
        .any(|coordinate| !coordinate.is_finite())
    {
        return Err(invalid("points must contain finite coordinates".into()));
    }
    let mut holes = BTreeSet::new();
    for &face in topology.hole_indices.iter() {
        let face = usize::try_from(face)
            .ok()
            .filter(|&i| i < topology.face_vertex_counts.len())
            .ok_or_else(|| invalid("holeIndices contains an out-of-range face".into()))?;
        holes.insert(face);
    }
    let mut sharp = Sharpness::read(&mesh, points.len()).map_err(invalid)?;
    // In USD, holes are omitted when rendering (UsdGeomMesh::GetHoleIndices).
    // Their perimeters isolate them from the neighboring smoothing groups.
    if !holes.is_empty() {
        let mut indices = topology.face_vertex_indices.as_slice();
        for (i, &count) in topology.face_vertex_counts.iter().enumerate() {
            let (face, rest) = indices.split_at(count as usize);
            indices = rest;
            if holes.contains(&i) {
                for (&a, &b) in face.iter().zip(face.iter().cycle().skip(1)) {
                    sharp.edges.insert(edge_key(a as u32, b as u32));
                }
            }
        }
    }
    let read = now();

    let mut builder = MeshBuilder::new();
    for &position in points.iter() {
        builder.push_vertex(position);
    }
    let mut vertices = Vec::new();
    let mut sharp_edges = Vec::new();
    let mut indices = topology.face_vertex_indices.as_slice();
    for (i, &count) in topology.face_vertex_counts.iter().enumerate() {
        let (face, rest) = indices.split_at(count as usize);
        indices = rest;
        vertices.clear();
        vertices.extend(face.iter().map(|&index| index as u32));
        sharp_edges.clear();
        if !sharp.edges.is_empty() || !sharp.corners.is_empty() {
            sharp_edges.extend(
                vertices
                    .iter()
                    .zip(vertices.iter().cycle().skip(1))
                    .map(|(&a, &b)| if sharp.edge_is_hard(a, b) { 1.0 } else { 0.0 }),
            );
        }
        builder
            .add_face_with_attrs(
                &vertices,
                &FaceBuildAttrs {
                    edge_sharpness: (!sharp_edges.is_empty()).then_some(sharp_edges.as_slice()),
                    ..FaceBuildAttrs::default()
                },
            )
            .map_err(|e| kernel(format!("face {i}: {e}")))?;
    }
    let built = builder.build().map_err(|e| kernel(format!("{e}")))?;
    let build = now();

    let derived = built.mesh.derive_corner_normals(&NormalParams {
        auto_sharp_angle_degrees: Some(options.sharp_angle_degrees),
        weight_mode: match options.weighting {
            NormalWeighting::Angle => NormalWeightMode::Angle,
            NormalWeighting::Area => NormalWeightMode::Area,
            NormalWeighting::AngleArea => NormalWeightMode::AngleArea,
        },
    });
    let mut normals = Vec::with_capacity(topology.face_vertex_indices.len());
    for (face, edges) in built.face_edge_ids.iter().enumerate() {
        // Exedra stores a corner at the *end* of its half edge. The USD
        // corner at loop index 0 is the end of the face's closing edge.
        for (corner, &edge) in edges
            .iter()
            .cycle()
            .skip(edges.len() - 1)
            .take(edges.len())
            .enumerate()
        {
            let normal = derived
                .get(edge)
                .filter(|n| n.iter().all(|c| c.is_finite()))
                .ok_or_else(|| {
                    kernel(format!("face {face}, corner {corner} has no finite normal"))
                })?;
            normals.push(if topology.orientation == GprimOrientation::LeftHanded {
                normal.map(|coordinate| -coordinate)
            } else {
                normal
            });
        }
    }
    let end = now();
    Ok(MeshNormals {
        prim: path,
        points: points.len(),
        faces: topology.face_vertex_counts.len(),
        normals: Arc::new(normals),
        timings: clock.map(|_| NormalTimings {
            read_ns: read.saturating_sub(start),
            build_ns: build.saturating_sub(read),
            generate_ns: end.saturating_sub(build),
        }),
    })
}

#[derive(Default)]
struct Sharpness {
    edges: BTreeSet<(u32, u32)>,
    corners: BTreeSet<u32>,
}

impl Sharpness {
    fn read(mesh: &Mesh<'_>, point_count: usize) -> Result<Self, String> {
        let time = Time::Default;
        macro_rules! read {
            ($method:ident, $name:literal) => {
                mesh.$method(time)
                    .map_err(|e| format!("{}: {e}", $name))?
                    .unwrap_or_default()
            };
        }
        let corners = read!(try_corner_indices, "cornerIndices");
        let corner_sharpness = read!(try_corner_sharpnesses, "cornerSharpnesses");
        let crease_indices = read!(try_crease_indices, "creaseIndices");
        let lengths = read!(try_crease_lengths, "creaseLengths");
        let crease_sharpness = read!(try_crease_sharpnesses, "creaseSharpnesses");
        let point = |index: i32| {
            u32::try_from(index)
                .ok()
                .filter(|&i| (i as usize) < point_count)
        };
        let mut sharp = Self::default();
        if corners.len() != corner_sharpness.len() {
            return Err("cornerIndices and cornerSharpnesses must have the same length".into());
        }
        for (&index, &weight) in corners.iter().zip(corner_sharpness.iter()) {
            let index = point(index).ok_or("cornerIndices contains an out-of-range point")?;
            if is_sharp(weight)? {
                sharp.corners.insert(index);
            }
        }
        // OpenUSD UsdGeomMesh describes one sharpness per crease or per
        // segment along the listed chains.
        let per_crease = lengths.len() == crease_sharpness.len();
        let mut indices = crease_indices.as_slice();
        let mut weights = crease_sharpness.as_slice();
        for &length in lengths.iter() {
            let length = usize::try_from(length)
                .ok()
                .filter(|&len| len >= 2)
                .ok_or("creaseLengths entries must be at least two")?;
            let (chain, rest) = indices
                .split_at_checked(length)
                .ok_or("creaseLengths does not match creaseIndices")?;
            indices = rest;
            let count = if per_crease { 1 } else { length - 1 };
            let (crease_weights, rest) = weights
                .split_at_checked(count)
                .ok_or("creaseSharpnesses does not match the creases")?;
            weights = rest;
            for (i, pair) in chain.windows(2).enumerate() {
                let a = point(pair[0]).ok_or("creaseIndices contains an out-of-range point")?;
                let b = point(pair[1]).ok_or("creaseIndices contains an out-of-range point")?;
                if is_sharp(crease_weights[if per_crease { 0 } else { i }])? {
                    sharp.edges.insert(edge_key(a, b));
                }
            }
        }
        if !indices.is_empty() || !weights.is_empty() {
            return Err("crease arrays contain unused indices or sharpness values".into());
        }
        Ok(sharp)
    }

    fn edge_is_hard(&self, a: u32, b: u32) -> bool {
        self.corners.contains(&a)
            || self.corners.contains(&b)
            || self.edges.contains(&edge_key(a, b))
    }
}

fn is_sharp(weight: f32) -> Result<bool, String> {
    if !weight.is_finite() || weight < 0.0 {
        return Err("sharpness values must be finite and nonnegative".into());
    }
    Ok(weight > 0.0)
}

fn edge_key(a: u32, b: u32) -> (u32, u32) {
    (a.min(b), a.max(b))
}
