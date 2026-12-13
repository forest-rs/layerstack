// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Grouped material and shading edits. AOUSD Core §12.4 governs connection
//! lists. Use the schema handles for pending definitions and `UsdShade` rules.

use crate::{
    document::{Failure, INVALID_ARGUMENT, Scalar},
    numeric::Numeric,
};
use layerstack::{PropertyPath, PropertyType, TargetPath, Time, Value};
use layerstack_schemas::{
    BindingStrength, MaterialPurpose, PrimEdit, SchemaEdit,
    shading::{ConnectionModification, ConnectionSource, PortEdit, PortError},
    usd_shade::{MaterialBindingApi, MaterialBindingApiEdit},
};

#[derive(Debug)]
pub(crate) enum Write {
    Bind {
        material: String,
        purpose: String,
        strength: Option<BindingStrength>,
    },
    Unbind(String),
    Scalar(PropertyType, Time, Scalar),
    Numeric(Time, Numeric),
    Declare(PropertyType),
    Connect {
        source: String,
        ty: Option<PropertyType>,
        mode: ConnectionModification,
    },
    Disconnect(Option<String>),
}

fn property(edit: &SchemaEdit<'_>, path: &str) -> Result<PropertyPath, Failure> {
    match edit
        .parse_target(path)
        .map_err(|e| Failure::argument(e.to_string()))?
    {
        TargetPath::Property(p) => Ok(p),
        _ => Err(Failure::argument("expected an absolute property path")),
    }
}

fn source(edit: &mut SchemaEdit<'_>, path: &str) -> Result<ConnectionSource, Failure> {
    // Disconnection also accepts a source that no longer exists.
    let p = property(edit, path)?;
    let name = edit.tokens().resolve(p.property());
    if !name.starts_with("inputs:") && !name.starts_with("outputs:") {
        return Err(Failure::argument(
            "expected an inputs: or outputs: property",
        ));
    }
    Ok(ConnectionSource::new(p.prim_path(), name))
}

fn cannot_edit(error: layerstack_schemas::CannotEdit) -> Failure {
    Failure::new(INVALID_ARGUMENT, "schema.cannot_edit", error.to_string())
}

fn port_error(edit: &SchemaEdit<'_>, e: &PortError) -> Failure {
    Failure::new(
        INVALID_ARGUMENT,
        e.code(),
        e.display(edit.scene().store()).to_string(),
    )
}

fn port(
    edit: &mut SchemaEdit<'_>,
    path: &str,
    ty: Option<&PropertyType>,
) -> Result<PortEdit, Failure> {
    let id = property(edit, path)?;
    let Some(ty) = ty else {
        return PortEdit::get(edit, id)
            .map_err(cannot_edit)?
            .ok_or_else(|| Failure::missing("shading.no_port", path));
    };
    let prim = PrimEdit::new(edit, id.prim_path())
        .map_err(cannot_edit)?
        .ok_or_else(|| Failure::missing("prim.not_found", path))?;
    let name = edit.tokens().resolve(id.property()).to_owned();
    if let Some(input) = name.strip_prefix("inputs:") {
        prim.create_input(edit, input, ty.clone())
    } else if let Some(output) = name.strip_prefix("outputs:") {
        prim.create_output(edit, output, ty.clone())
    } else {
        return Err(Failure::argument(
            "expected an inputs: or outputs: property",
        ));
    }
    .map_err(|e| port_error(edit, &e))
}

fn set_input(
    edit: &mut SchemaEdit<'_>,
    path: &str,
    ty: &PropertyType,
    time: Time,
    value: Value,
) -> Result<(), Failure> {
    let (owner, property) =
        PropertyPath::split(path).map_err(|e| Failure::argument(e.to_string()))?;
    let name = property
        .strip_prefix("inputs:")
        .ok_or_else(|| Failure::argument("expected an inputs: property"))?;
    let prim = PrimEdit::new(edit, owner)
        .map_err(cannot_edit)?
        .ok_or_else(|| Failure::missing("prim.not_found", owner))?;
    let input = prim
        .create_input(edit, name, ty.clone())
        .map_err(|e| port_error(edit, &e))?;
    match time {
        Time::Default => input.set(edit, value),
        Time::At { code, .. } => input.set_at(edit, code, value),
    }
    .map(|_| ())
    .map_err(|e| port_error(edit, &e))
}

impl Write {
    pub(crate) fn author(&self, edit: &mut SchemaEdit<'_>, path: &str) -> Result<(), Failure> {
        let prim = |edit: &mut SchemaEdit<'_>| {
            PrimEdit::new(edit, path)
                .map_err(cannot_edit)?
                .map(|prim| prim.path())
                .ok_or_else(|| Failure::missing("prim.not_found", path))
        };
        let binding = match self {
            Self::Bind {
                material,
                purpose,
                strength,
            } => {
                let id = prim(edit)?;
                let TargetPath::Prim(target) = edit
                    .parse_target(material)
                    .map_err(|e| Failure::argument(e.to_string()))?
                else {
                    return Err(Failure::argument("expected a material prim path"));
                };
                MaterialBindingApi::apply(edit, id)
                    .map_err(|e| {
                        Failure::new(INVALID_ARGUMENT, "schema.cannot_apply", e.to_string())
                    })?
                    .bind(
                        edit,
                        target,
                        *strength,
                        &MaterialPurpose::from_token(purpose),
                    )
            }
            Self::Unbind(purpose) => {
                let id = prim(edit)?;
                MaterialBindingApiEdit::new(edit, id)
                    .map_err(cannot_edit)?
                    .ok_or_else(|| Failure::missing("prim.not_found", path))?
                    .unbind(edit, &MaterialPurpose::from_token(purpose))
            }
            Self::Scalar(ty, time, scalar) => {
                let value = scalar.as_value(ty.type_name(), edit.tokens())?;
                return set_input(edit, path, ty, *time, value);
            }
            Self::Numeric(time, numeric) => {
                return set_input(
                    edit,
                    path,
                    &numeric.property_type,
                    *time,
                    numeric.value.clone(),
                );
            }
            Self::Declare(ty) => return port(edit, path, Some(ty)).map(|_| ()),
            Self::Connect {
                source: target,
                ty,
                mode,
            } => {
                let handle = port(edit, path, ty.as_ref())?;
                let upstream = source(edit, target)?;
                return handle
                    .connect_to_source(edit, upstream, *mode)
                    .map(|_| ())
                    .map_err(|e| port_error(edit, &e));
            }
            Self::Disconnect(target) => {
                let handle = port(edit, path, None)?;
                return if let Some(target) = target {
                    let upstream = source(edit, target)?;
                    handle.disconnect_source(edit, upstream)
                } else {
                    handle.disconnect_sources(edit)
                }
                .map(|_| ())
                .map_err(|e| port_error(edit, &e));
            }
        };
        binding.map_err(|e| {
            Failure::new(
                INVALID_ARGUMENT,
                e.code(),
                e.display(edit.scene().store()).to_string(),
            )
        })
    }
}
