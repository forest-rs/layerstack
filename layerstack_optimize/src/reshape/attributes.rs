// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

use super::*;
use layerstack::{Time, TokenId};
use layerstack_schemas::{
    PrimView,
    primvar::{
        INDICES_SUFFIX, INTERPOLATION, PRIMVARS_NAMESPACE, Primvar, PrimvarInterpolation as Domain,
    },
};

// AOUSD Core §7.6.4, §12.3. OpenUSD UsdGeomPrimvar and UsdGeomPointBased.
// An indexed primvar's domain addresses its indices. Keep the value table,
// element size and unauthoredValuesIndex intact on every destination.
pub(super) struct Attribute {
    name: TokenId,
    data: TokenId,
    domain: Domain,
    values: Value,
    width: usize,
}

pub(super) fn read(
    scene: &Scene<'_>,
    spec: &PrimSpec,
    source: MeshOutput,
    corners: usize,
) -> Result<Vec<Attribute>, MeshEditError> {
    let tokens = scene.store().tokens();
    let path = source.prim;
    let prim = scene
        .stage()
        .prim(path, scene.store())
        .expect("validated mesh");
    let mut attrs = Vec::new();
    for entry in &spec.properties {
        let name = tokens.resolve(entry.name);
        let property = &entry.spec;
        let unsupported = || {
            MeshEditError::new(
                path,
                MeshEditIssue::UnsupportedMesh,
                format!("cannot preserve {name} when editing topology"),
            )
        };
        let invalid = |detail| {
            MeshEditError::new(
                path,
                MeshEditIssue::InvalidGeometry,
                format!("{name}: {detail}"),
            )
        };
        if property.is_relationship() {
            if name == "material:binding" || name.starts_with("material:binding:") {
                continue;
            }
            return Err(unsupported());
        }
        // UsdSkelBindingAPI joint influences have a paired domain. Promoting
        // either independently to faceVarying would invalidate the binding.
        if property.targets.is_some() || name.starts_with("primvars:skel:") {
            return Err(unsupported());
        }
        if property.time_samples.is_authored()
            || property.spline.is_some()
            || prim
                .attribute(name)
                .is_some_and(|a| a.value_source_might_be_time_varying())
        {
            return Err(MeshEditError::new(
                path,
                MeshEditIssue::Animated,
                format!("{name} has a time-varying source"),
            ));
        }
        if matches!(property.default, None | Some(Value::Blocked)) {
            continue;
        }
        match name {
            "points" | "faceVertexCounts" | "faceVertexIndices" | "holeIndices" | "extent"
            | "subdivisionScheme" | "orientation" | "doubleSided" | "purpose" | "visibility"
            | "xformOpOrder" => continue,
            _ if name.starts_with("xformOp:") => continue,
            // Preserve mesh labels and lists of names as opaque per-prim data.
            _ if property.custom
                && !name.starts_with(PRIMVARS_NAMESPACE)
                && property
                    .type_name
                    .as_ref()
                    .is_some_and(|ty| matches!(ty.type_name(), "string" | "string[]"))
                && tokens
                    .lookup(INTERPOLATION)
                    .and_then(|key| property.metadata(key))
                    .is_none() =>
            {
                continue;
            }
            _ => {}
        }
        let (domain, data, values, width) = if name == "normals" {
            let view = PrimView::new(*scene, path);
            let interpolation = view
                .property_metadata(name)
                .and_then(|m| m.interpolation())
                .unwrap_or("vertex");
            let normals = layerstack_schemas::usd_geom::Mesh::get(scene, path)
                .expect("validated mesh")
                .try_normals(Time::Default)
                .map_err(|e| invalid(format!("{e}")))?
                .ok_or_else(unsupported)?;
            (
                interpolation,
                entry.name,
                Value::TypedArray(layerstack::TypedArray::Vec3f(normals)),
                1,
            )
        } else if name.starts_with(PRIMVARS_NAMESPACE) {
            if let Some(base) = name.strip_suffix(INDICES_SUFFIX) {
                if !Primvar::new(scene, path, base)
                    .is_some_and(|pv| pv.has_authored_value() && pv.is_indexed())
                {
                    return Err(unsupported());
                }
                continue;
            }
            let pv = Primvar::new(scene, path, name).ok_or_else(unsupported)?;
            let domain = pv.interpolation();
            if domain == "constant" {
                continue;
            }
            let values = pv
                .validated_values(Time::Default)
                .map_err(|e| invalid(format!("{}", e.display(scene.store()))))?
                .ok_or_else(unsupported)?;
            if let Some(indices) = values.indices() {
                let sidecar = tokens.intern(format!("{name}{INDICES_SUFFIX}"));
                (
                    domain,
                    sidecar,
                    Value::TypedArray(layerstack::TypedArray::Int(indices.clone())),
                    1,
                )
            } else {
                let width = usize::try_from(pv.element_size())
                    .ok()
                    .filter(|&n| n > 0)
                    .ok_or_else(|| invalid("invalid elementSize".into()))?;
                (domain, entry.name, values.values().clone(), width)
            }
        } else {
            return Err(unsupported());
        };
        let domain = Domain::from_token(domain)
            .ok_or_else(|| invalid(format!("invalid interpolation {domain}")))?;
        let expected = match domain {
            Domain::Vertex | Domain::Varying => source.points,
            Domain::Uniform => source.faces,
            Domain::FaceVarying => corners,
            Domain::Constant => 1,
        };
        let len = values.array_ref().ok_or_else(unsupported)?.len();
        if expected.checked_mul(width) != Some(len) {
            return Err(invalid(format!(
                "expected {expected} elements of width {width}, found {len} values"
            )));
        }
        attrs.push(Attribute {
            name: entry.name,
            data,
            domain,
            values,
            width,
        });
    }
    Ok(attrs)
}

impl Attribute {
    fn gather(&self, rows: impl Iterator<Item = usize>) -> Value {
        let array = self.values.array_ref().expect("validated array");
        if self.width == 1 {
            return Value::array_from_iter(
                rows.map(|i| array.get(i).expect("validated domain").into_owned()),
                None,
            );
        }
        Value::array_from_iter(
            rows.flat_map(|row| {
                let start = row * self.width;
                (start..start + self.width)
                    .map(move |i| array.get(i).expect("validated domain").into_owned())
            }),
            None,
        )
    }

    pub(super) fn split(
        &self,
        input: &Input<'_>,
        tx: &mut Transaction,
        path: PathId,
        points: &[usize],
        faces: &[usize],
        offsets: &[usize],
    ) {
        let values = match self.domain {
            Domain::Constant => return,
            Domain::Uniform => self.gather(faces.iter().copied()),
            Domain::Vertex | Domain::Varying => self.gather(points.iter().copied()),
            Domain::FaceVarying => self.gather(
                faces
                    .iter()
                    .flat_map(|&face| offsets[face]..offsets[face + 1]),
            ),
        };
        tx.set_default(
            input.target.property(PropertyPath::new(path, self.data)),
            values,
        );
    }

    pub(super) fn weld(
        &self,
        edit: &mut layerstack_schemas::SchemaEdit<'_>,
        tx: &mut Transaction,
        path: PathId,
        corners: &[i32],
        weld: &exedra_mesh::WeldedPositions<'_>,
    ) -> Result<(), MeshEditError> {
        if !matches!(self.domain, Domain::Vertex | Domain::Varying) {
            return Ok(());
        }
        // Only compare rows that would be merged. Indexed data compares
        // index identities, even when two table entries have equal values.
        let array = self.values.array_ref().expect("validated array");
        let seam = weld.remap().iter().enumerate().any(|(row, &index)| {
            let first = weld.representatives()[index as usize] as usize;
            row != first
                && (0..self.width).any(|offset| {
                    array.get(row * self.width + offset) != array.get(first * self.width + offset)
                })
        });
        let data = edit.target().property(PropertyPath::new(path, self.data));
        if !seam {
            tx.set_default(
                data,
                self.gather(weld.representatives().iter().map(|&i| i as usize)),
            );
            return Ok(());
        }

        let tokens = edit.scene().store().tokens();
        let name = tokens.resolve(self.name);
        let values = self.gather(corners.iter().map(|&i| i as usize));
        if self.name == self.data && name.starts_with(PRIMVARS_NAMESPACE) {
            // Use the same explicit width and indices block as other generated
            // face-varying primvars, even when the input relied on defaults.
            let name = String::from(name);
            let ty = edit.attribute_type(path, &name).ok_or_else(|| {
                MeshEditError::new(
                    path,
                    MeshEditIssue::Authoring,
                    format!("missing declaration for {name}"),
                )
            })?;
            layerstack_schemas::PrimEdit::from_path_unchecked(path)
                .create_nonindexed_primvar(
                    edit,
                    &name,
                    ty,
                    values,
                    "faceVarying",
                    i32::try_from(self.width).expect("USD elementSize"),
                )
                .map_err(|e| {
                    MeshEditError::new(
                        path,
                        MeshEditIssue::Authoring,
                        format!("{}", e.display(edit.scene().store())),
                    )
                })?;
        } else {
            tx.set_default(data, values);
            tx.set_metadata(
                edit.target().property(PropertyPath::new(path, self.name)),
                tokens.intern(INTERPOLATION),
                Value::Token(tokens.intern("faceVarying")).into(),
            );
        }
        Ok(())
    }
}
