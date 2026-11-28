// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! An export [`Mesh`] from a [`GeneratedMesh`], the snapshot a generator
//! publishes into a stage.

use alloc::borrow::Cow;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::fmt;

use layerstack::Value as LayerValue;
use layerstack_schemas::{GeneratedMesh, MeshPrimvar};

use crate::{CustomPrimvar, Faces, Interpolation, Mesh, Primvar, PrimvarData};

/// Why a [`GeneratedMesh`] has no export [`Mesh`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum GeneratedMeshError {
    /// A face corner count or point index is negative.
    NegativeIndex,
    /// A primvar the export cannot write as it is.
    UnsupportedPrimvar {
        /// The primvar's full name (`primvars:st`).
        name: String,
        /// What is not supported.
        reason: UnsupportedPrimvar,
    },
}

/// What makes a [`MeshPrimvar`] unwritable by the export.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum UnsupportedPrimvar {
    /// Its name is not in the `primvars:` namespace.
    Name,
    /// Its type has no [`PrimvarData`] kind, or its value is not an array
    /// of that type (or a deferred array that does not decode).
    Type,
    /// Its interpolation is not one OpenUSD defines.
    Interpolation,
    /// It groups more than one value per element (`elementSize`), which an
    /// export [`Primvar`] does not author.
    ElementSize,
    /// One of its indices is negative.
    NegativeIndex,
}

impl fmt::Display for GeneratedMeshError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NegativeIndex => {
                f.write_str("generated mesh: a face corner count or point index is negative")
            }
            Self::UnsupportedPrimvar { name, reason } => {
                let reason = match reason {
                    UnsupportedPrimvar::Name => "is not in the `primvars:` namespace",
                    UnsupportedPrimvar::Type => "has a type the export does not write",
                    UnsupportedPrimvar::Interpolation => "has an unknown interpolation",
                    UnsupportedPrimvar::ElementSize => "groups several values per element",
                    UnsupportedPrimvar::NegativeIndex => "has a negative index",
                };
                write!(f, "generated mesh: the primvar `{name}` {reason}")
            }
        }
    }
}

impl core::error::Error for GeneratedMeshError {}

impl<'a> Mesh<'a> {
    /// The export mesh named `name` for `mesh`, a snapshot a generator
    /// publishes into a stage
    /// ([`MeshPublication`](layerstack_schemas::MeshPublication)), so one
    /// generator can both publish and export its geometry.
    ///
    /// Points and primvar values are borrowed from `mesh`; the face
    /// topology and primvar indices, which the snapshot holds as `int`
    /// arrays, are converted to the export's unsigned ones. `primvars:normals`
    /// (`normal3f[]`) becomes [`Mesh::normals`] and `primvars:st`
    /// (`texCoord2f[]`) [`Mesh::uvs`]; every other primvar becomes a
    /// [`CustomPrimvar`] of its [`PrimvarData`] kind. The rest of the export
    /// mesh (transform, materials, attributes) keeps [`Mesh::new`]'s
    /// defaults.
    ///
    /// # Errors
    ///
    /// [`GeneratedMeshError::NegativeIndex`] for a negative corner count or
    /// point index, and [`GeneratedMeshError::UnsupportedPrimvar`] for a
    /// primvar the export cannot write as it is. The geometry itself is
    /// checked when the scene is exported, as for any mesh.
    pub fn from_generated(
        name: impl Into<Cow<'a, str>>,
        mesh: &'a GeneratedMesh,
    ) -> Result<Self, GeneratedMeshError> {
        let unsigned = |items: &[i32]| -> Result<Vec<u32>, GeneratedMeshError> {
            items
                .iter()
                .map(|&i| u32::try_from(i).map_err(|_| GeneratedMeshError::NegativeIndex))
                .collect()
        };
        let faces = Faces::polygons(
            unsigned(&mesh.face_vertex_counts)?,
            unsigned(&mesh.face_vertex_indices)?,
        );
        let mut out = Mesh::new(name, &mesh.points[..], faces);
        for primvar in &mesh.primvars {
            convert(primvar, &mut out)?;
        }
        Ok(out)
    }
}

/// `values` placed by `interpolation` and `indices`.
fn placed<'a, V>(
    values: V,
    interpolation: Interpolation,
    indices: Option<Cow<'a, [u32]>>,
) -> Primvar<'a, V> {
    Primvar {
        values,
        interpolation,
        indices,
    }
}

/// Adds `primvar` to `out`, as [`Mesh::from_generated`] says.
fn convert<'a>(primvar: &'a MeshPrimvar, out: &mut Mesh<'a>) -> Result<(), GeneratedMeshError> {
    let unsupported = |reason| GeneratedMeshError::UnsupportedPrimvar {
        name: primvar.name.clone(),
        reason,
    };
    let Some(name) = primvar.name.strip_prefix("primvars:") else {
        return Err(unsupported(UnsupportedPrimvar::Name));
    };
    if primvar.element_size != 1 {
        return Err(unsupported(UnsupportedPrimvar::ElementSize));
    }
    let interpolation = Interpolation::from_token(&primvar.interpolation)
        .ok_or_else(|| unsupported(UnsupportedPrimvar::Interpolation))?;
    let indices = primvar
        .indices
        .as_ref()
        .map(|indices| {
            indices
                .iter()
                .map(|&i| u32::try_from(i))
                .collect::<Result<Vec<_>, _>>()
                .map_err(|_| unsupported(UnsupportedPrimvar::NegativeIndex))
        })
        .transpose()?
        .map(Cow::Owned);
    let LayerValue::TypedArray(array) = &primvar.value else {
        return Err(unsupported(UnsupportedPrimvar::Type));
    };
    let type_name = primvar.type_name.type_name();
    let typed = |values: Option<PrimvarData<'a>>| values.ok_or(UnsupportedPrimvar::Type);
    let data = match type_name {
        "normal3f[]" if name == "normals" => {
            let values = array
                .as_vec3f()
                .ok_or_else(|| unsupported(UnsupportedPrimvar::Type))?;
            out.normals = Some(placed(Cow::Borrowed(values), interpolation, indices));
            return Ok(());
        }
        "texCoord2f[]" if name == "st" => {
            let values = array
                .as_vec2f()
                .ok_or_else(|| unsupported(UnsupportedPrimvar::Type))?;
            out.uvs = Some(placed(Cow::Borrowed(values), interpolation, indices));
            return Ok(());
        }
        "float[]" => typed(array.as_float().map(|v| PrimvarData::Float(v.into()))),
        "float2[]" => typed(array.as_vec2f().map(|v| PrimvarData::Float2(v.into()))),
        "float3[]" => typed(array.as_vec3f().map(|v| PrimvarData::Float3(v.into()))),
        "float4[]" => typed(array.as_vec4f().map(|v| PrimvarData::Float4(v.into()))),
        "int[]" => typed(array.as_int().map(|v| PrimvarData::Int(v.into()))),
        "uint[]" => typed(array.as_uint().map(|v| PrimvarData::UInt(v.into()))),
        "color3f[]" => typed(array.as_vec3f().map(|v| PrimvarData::Color3(v.into()))),
        "color4f[]" => typed(array.as_vec4f().map(|v| PrimvarData::Color4(v.into()))),
        "vector3f[]" => typed(array.as_vec3f().map(|v| PrimvarData::Vector3(v.into()))),
        "texCoord2f[]" => typed(array.as_vec2f().map(|v| PrimvarData::TexCoord2(v.into()))),
        _ => Err(UnsupportedPrimvar::Type),
    }
    .map_err(unsupported)?;
    out.primvars.push(CustomPrimvar {
        name: Cow::Owned(name.to_string()),
        primvar: placed(data, interpolation, indices),
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use alloc::sync::Arc;
    use alloc::vec;

    use layerstack::{PropertyType, TypedArray, Value as LayerValue};
    use layerstack_schemas::{GeneratedMesh, MeshPrimvar};

    use super::{GeneratedMeshError, UnsupportedPrimvar};
    use crate::{
        Faces, Interpolation, Mesh, Primvar, PrimvarData, Scene, StageSettings, UpAxis, Xform,
    };

    const POINTS: [[f32; 3]; 4] = [[0., 0., 0.], [1., 0., 0.], [1., 1., 0.], [0., 1., 0.]];

    fn primvar(name: &str, type_name: &str, value: TypedArray) -> MeshPrimvar {
        MeshPrimvar {
            name: name.into(),
            type_name: PropertyType::parse(type_name).unwrap(),
            value: LayerValue::TypedArray(value),
            interpolation: "faceVarying".into(),
            element_size: 1,
            indices: None,
        }
    }

    fn quad() -> GeneratedMesh {
        GeneratedMesh {
            points: Arc::new(POINTS.to_vec()),
            face_vertex_counts: Arc::new(vec![4]),
            face_vertex_indices: Arc::new(vec![0, 1, 2, 3]),
            primvars: vec![
                MeshPrimvar {
                    indices: Some(Arc::new(vec![0, 0, 0, 0])),
                    ..primvar(
                        "primvars:normals",
                        "normal3f[]",
                        vec![[0_f32, 0., 1.]].into(),
                    )
                },
                primvar(
                    "primvars:st",
                    "texCoord2f[]",
                    vec![[0_f32, 0.], [1., 0.], [1., 1.], [0., 1.]].into(),
                ),
                MeshPrimvar {
                    interpolation: "constant".into(),
                    ..primvar(
                        "primvars:displayColor",
                        "color3f[]",
                        vec![[0.5_f32, 0.5, 0.5]].into(),
                    )
                },
            ],
        }
    }

    fn usda(mesh: Mesh<'_>) -> alloc::string::String {
        Scene::new(
            StageSettings::new(UpAxis::Y, 1.0),
            Xform::new("Root").with_mesh(mesh),
        )
        .to_usda()
        .unwrap()
    }

    /// A converted snapshot exports as the same mesh built with the export
    /// API does: normals and UVs in their own fields, other primvars as
    /// custom ones, indices kept.
    #[test]
    fn a_generated_mesh_exports_as_the_same_mesh_built_by_hand() {
        let generated = quad();
        let converted = Mesh::from_generated("Quad", &generated).unwrap();
        let by_hand = Mesh::new(
            "Quad",
            &POINTS[..],
            Faces::polygons(vec![4], vec![0, 1, 2, 3]),
        )
        .with_normals(Primvar::face_varying(&[[0., 0., 1.]][..]).with_indices(&[0, 0, 0, 0]))
        .with_uvs(Primvar::face_varying(
            &[[0., 0.], [1., 0.], [1., 1.], [0., 1.]][..],
        ))
        .with_primvar(
            "displayColor",
            Primvar::new(
                PrimvarData::Color3(vec![[0.5, 0.5, 0.5]].into()),
                Interpolation::Constant,
            ),
        );
        assert_eq!(usda(converted), usda(by_hand));
    }

    #[test]
    fn what_the_export_cannot_write_is_refused() {
        let mut negative = quad();
        negative.face_vertex_indices = Arc::new(vec![0, 1, 2, -3]);
        assert_eq!(
            Mesh::from_generated("Quad", &negative).unwrap_err(),
            GeneratedMeshError::NegativeIndex
        );
        let refused = |primvar: MeshPrimvar| {
            let mut mesh = quad();
            let name = primvar.name.clone();
            mesh.primvars.push(primvar);
            match Mesh::from_generated("Quad", &mesh).map(drop).unwrap_err() {
                GeneratedMeshError::UnsupportedPrimvar { name: n, reason } if n == name => reason,
                other => panic!("{other:?}"),
            }
        };
        let points = || primvar("primvars:rest", "point3f[]", vec![[0_f32, 0., 0.]].into());
        assert_eq!(refused(points()), UnsupportedPrimvar::Type);
        assert_eq!(
            refused(primvar("rest", "float[]", vec![1.0_f32].into())),
            UnsupportedPrimvar::Name
        );
        assert_eq!(
            refused(MeshPrimvar {
                element_size: 2,
                ..primvar("primvars:w", "float[]", vec![1.0_f32, 2.0].into())
            }),
            UnsupportedPrimvar::ElementSize
        );
        assert_eq!(
            refused(MeshPrimvar {
                interpolation: "sideways".into(),
                ..primvar("primvars:w", "float[]", vec![1.0_f32].into())
            }),
            UnsupportedPrimvar::Interpolation
        );
        assert_eq!(
            refused(primvar("primvars:w", "float[]", vec![1_i32].into())),
            UnsupportedPrimvar::Type
        );
    }
}
