// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Triangle corners before the renderer chooses which vertices to share.

use alloc::vec::Vec;
use core::hash::Hash;
use hashbrown::HashMap;

use crate::plan::{check, small, value_index};
use crate::{DrawRange, DropReason, Interpolation, Primvar};

/// One use of a source point, before welding. All three indices refer to
/// the authored mesh, including faces and corners skipped as holes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct MeshCorner {
    /// Index into points.
    pub point: u32,
    /// Source face.
    pub face: u32,
    /// Offset into the face-vertex indices.
    pub corner: u32,
}

impl MeshCorner {
    /// The element before applying a primvar's optional index array.
    /// OpenUSD `UsdGeomPrimvar` interpolation for polygonal meshes.
    #[must_use]
    pub fn element(self, interpolation: Interpolation) -> usize {
        match interpolation {
            Interpolation::Constant => 0,
            Interpolation::Uniform => self.face as usize,
            Interpolation::Vertex | Interpolation::Varying => self.point as usize,
            Interpolation::FaceVarying => self.corner as usize,
        }
    }
}

/// An independent vertex layout over the same triangles and draw ranges.
/// Gather attributes using the representative corners. Indices are local
/// to this layout, never indices into another consumer's buffers.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VertexLayout {
    /// One representative per vertex, in first-use order.
    pub vertices: Vec<MeshCorner>,
    /// Three indices per triangle, in surface order.
    pub indices: Vec<u32>,
}

/// A borrowed triangulation. Consumers can use the corner stream directly
/// or choose independent vertex splits without triangulating again.
#[derive(Clone, Copy, Debug)]
pub struct MeshSurface<'a> {
    pub(crate) points: u32,
    pub(crate) faces: u32,
    pub(crate) face_indices: &'a [i32],
    pub(crate) corners: &'a [u32],
    pub(crate) triangle_faces: &'a [u32],
    pub(crate) ranges: &'a [DrawRange],
}

impl<'a> MeshSurface<'a> {
    /// Source corners in triangle order, grouped by material subset.
    pub fn corners(self) -> impl ExactSizeIterator<Item = MeshCorner> + 'a {
        self.corners
            .iter()
            .enumerate()
            .map(move |(i, &corner)| MeshCorner {
                corner,
                face: self.triangle_faces[i / 3],
                point: self.face_indices[corner as usize] as u32,
            })
    }

    /// Ranges apply unchanged to every layout packed from this surface.
    #[must_use]
    pub fn ranges(self) -> &'a [DrawRange] {
        self.ranges
    }

    /// Share a vertex exactly when the source point and the supplied key
    /// agree. Use a tuple for multiple fields, or the source corner number
    /// to keep each authored corner separate. Reuse the output allocation.
    pub fn pack_by<K: Eq + Hash>(
        self,
        layout: &mut VertexLayout,
        mut key: impl FnMut(MeshCorner) -> K,
    ) {
        layout.vertices.clear();
        layout.indices.clear();
        layout.indices.reserve(self.corners.len());
        let mut shared = HashMap::new();
        for corner in self.corners() {
            let index = *shared
                .entry((corner.point, key(corner)))
                .or_insert_with(|| {
                    let index = small(layout.vertices.len());
                    layout.vertices.push(corner);
                    index
                });
            layout.indices.push(index);
        }
    }

    /// Resolve indexing and interpolation once before packing or gathering
    /// a typed channel. For example, key a scalar overlay by the bits of
    /// the sampled float. Use the returned sampler with this surface's corners.
    ///
    /// # Panics
    ///
    /// The returned sampler requires a corner from this surface. Passing a
    /// fabricated or unrelated corner can index beyond the channel.
    ///
    /// # Errors
    ///
    /// Rejects short arrays, invalid indices and grouped elements. The
    /// caller can use [`MeshCorner::element`] for other representations.
    pub fn sampler<'v, T>(
        self,
        field: Primvar<'v, T>,
    ) -> Result<impl Fn(MeshCorner) -> &'v T, DropReason> {
        check(&field, self.faces, self.points, self.face_indices.len())?;
        Ok(move |corner: MeshCorner| {
            let e = corner.element(field.interpolation);
            &field.values[value_index(&field, e)]
        })
    }
}
