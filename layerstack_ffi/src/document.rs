// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

use std::{collections::HashSet, path::Path, sync::Arc};

use layerstack::{
    EditError, LayerHandle, LayerOffset, LayerStore, ListOp, ListPosition, PrimPathArg,
    PropertyDeclaration, PropertyKind, PropertyPath, PropertyType, Reference, ReferenceTarget,
    Time, TokenInterner, Transaction, UpAxis, Value, Variability, encoded_bytes::EncodedBytes,
};
use layerstack_io::{
    ApplyError, ApplyReport, Filesystem, HostStorage, IoError, IoErrorKind, OpenOptions,
    StageDocument, Storage,
};
use layerstack_schemas::{PrimEdit, Scene, SchemaEdit, XformOpError, usd_geom::XformableEdit};
use layerstack_stagehand::{MeshBuffers, MeshInput, MeshOptions, MeshPlan, StageMesh};

use crate::numeric::Numeric;

pub(crate) const OK: u32 = 0;
pub(crate) const INVALID_ARGUMENT: u32 = 1;
pub(crate) const NOT_FOUND: u32 = 2;
pub(crate) const UNSUPPORTED: u32 = 3;
pub(crate) const FAILED: u32 = 4;
pub(crate) const PANIC: u32 = 5;
pub(crate) const APPLIED_LOAD_FAILED: u32 = 6;

#[derive(Debug)]
pub(crate) struct Failure {
    pub(crate) status: u32,
    pub(crate) code: &'static str,
    pub(crate) message: String,
    pub(crate) edit_index: Option<usize>,
}

impl Failure {
    pub(crate) fn new(status: u32, code: &'static str, detail: impl Into<String>) -> Self {
        Self {
            status,
            code,
            message: detail.into(),
            edit_index: None,
        }
    }

    pub(crate) fn at_edit(mut self, index: usize, path: &str) -> Self {
        self.message = format!("edit {index} ({path}): {}", self.message);
        self.edit_index = Some(index);
        self
    }

    pub(crate) fn argument(detail: impl Into<String>) -> Self {
        Self::new(INVALID_ARGUMENT, "argument.invalid", detail)
    }

    pub(crate) fn missing(code: &'static str, detail: impl Into<String>) -> Self {
        Self::new(NOT_FOUND, code, detail)
    }

    pub(crate) fn unsupported(detail: impl Into<String>) -> Self {
        Self::new(UNSUPPORTED, "value.unsupported", detail)
    }
}

impl From<IoError> for Failure {
    fn from(error: IoError) -> Self {
        let status = match error.kind {
            IoErrorKind::NotFound => NOT_FOUND,
            IoErrorKind::Unsupported => UNSUPPORTED,
            _ => FAILED,
        };
        Self::new(status, error.code(), error.to_string())
    }
}

#[derive(Debug)]
pub(crate) enum Input {
    Disk(Filesystem),
    Host(HostStorage),
}

pub(crate) type Document = StageDocument<Input>;

impl Input {
    fn backend(&self) -> &dyn Storage {
        match self {
            Self::Disk(storage) => storage,
            Self::Host(storage) => storage,
        }
    }

    fn backend_mut(&mut self) -> &mut dyn Storage {
        match self {
            Self::Disk(storage) => storage,
            Self::Host(storage) => storage,
        }
    }
}

impl Storage for Input {
    fn stable_identifiers(&self) -> bool {
        self.backend().stable_identifiers()
    }

    fn is_released(&self, identifier: &str) -> bool {
        self.backend().is_released(identifier)
    }

    fn identify(&self, asset: &str, anchor: Option<&str>) -> Result<String, IoError> {
        self.backend().identify(asset, anchor)
    }

    fn read(&self, identifier: &str) -> Result<Vec<u8>, IoError> {
        self.read_encoded(identifier).map(|bytes| bytes.to_vec())
    }

    fn read_encoded(&self, identifier: &str) -> Result<EncodedBytes, IoError> {
        self.backend().read_encoded(identifier)
    }

    fn read_encoded_bounded(
        &self,
        identifier: &str,
        max_bytes: u64,
    ) -> Result<EncodedBytes, IoError> {
        self.backend().read_encoded_bounded(identifier, max_bytes)
    }

    fn read_bounded(&self, identifier: &str, max_bytes: u64) -> Result<Vec<u8>, IoError> {
        self.read_encoded_bounded(identifier, max_bytes)
            .map(|bytes| bytes.to_vec())
    }

    fn exists(&self, identifier: &str) -> Result<bool, IoError> {
        self.backend().exists(identifier)
    }

    fn release_source(&mut self, identifier: &str) {
        self.backend_mut().release_source(identifier);
    }

    fn list_siblings(&self, identifier: &str) -> Result<Option<Vec<String>>, IoError> {
        self.backend().list_siblings(identifier)
    }

    fn version(&self, identifier: &str) -> Result<Option<layerstack_io::SourceVersion>, IoError> {
        self.backend().version(identifier)
    }

    fn write(&mut self, identifier: &str, bytes: &[u8]) -> Result<(), IoError> {
        self.backend_mut().write(identifier, bytes)
    }
}

pub(crate) fn create(identifier: &str, options: OpenOptions) -> Result<Document, Failure> {
    Ok(StageDocument::create(
        Input::Host(HostStorage::new()),
        identifier,
        options,
    )?)
}

pub(crate) fn open_file(path: &str, options: OpenOptions) -> Result<Document, Failure> {
    let path = Path::new(path);
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| Failure::argument("expected a UTF-8 file path"))?;
    let root = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    Ok(StageDocument::open(
        Input::Disk(Filesystem::new(root, [])?),
        name,
        options,
    )?)
}

pub(crate) fn open_bytes(
    identifier: &str,
    data: &[u8],
    options: OpenOptions,
) -> Result<Document, Failure> {
    let mut storage = HostStorage::new();
    let identifier = storage.identify(identifier, None)?;
    if identifier.is_empty() {
        return Err(Failure::argument("expected a root identifier"));
    }
    storage.supply(&identifier, data.to_vec());
    Ok(StageDocument::open(
        Input::Host(storage),
        &identifier,
        options,
    )?)
}

pub(crate) fn supply(
    document: &mut Document,
    identifier: &str,
    payload: Option<&[u8]>,
) -> Result<(), Failure> {
    let Input::Host(storage) = document.storage_mut() else {
        return Err(Failure::argument(
            "only a stage opened from bytes accepts host answers",
        ));
    };
    let canonical = storage.identify(identifier, None)?;
    if let Some(data) = payload {
        storage.supply(&canonical, data.to_vec());
    } else {
        storage.confirm_absent(&canonical);
    }
    Ok(())
}

pub(crate) fn prims(document: &Document) -> Vec<(String, String)> {
    crate::navigation::prim_entries(document, document.view().traverse())
}

pub(crate) fn pending(document: &Document) -> Vec<(String, String)> {
    document
        .unavailable_assets()
        .into_iter()
        .map(|asset| (asset.identifier, asset.asset_path))
        .collect()
}

#[derive(Clone, Debug)]
pub(crate) enum Scalar {
    Bool(bool),
    Signed(i64),
    Unsigned(u64),
    Real(f64),
    String(String),
    Token(String),
    Asset(String),
}

impl Scalar {
    pub(crate) fn from_value(
        value: &Value,
        store: &impl LayerStore,
    ) -> Result<(&'static str, Self), Failure> {
        Ok(match value {
            Value::Bool(value) => ("bool", Self::Bool(*value)),
            Value::Int(value) => ("int", Self::Signed(i64::from(*value))),
            Value::Int64(value) => ("int64", Self::Signed(*value)),
            Value::UChar(value) => ("uchar", Self::Unsigned(u64::from(*value))),
            Value::UInt(value) => ("uint", Self::Unsigned(u64::from(*value))),
            Value::UInt64(value) => ("uint64", Self::Unsigned(*value)),
            Value::Float(value) => ("float", Self::Real(f64::from(*value))),
            Value::Double(value) => ("double", Self::Real(*value)),
            Value::TimeCode(value) => ("timecode", Self::Real(*value)),
            Value::Duration(value) => ("duration", Self::Real(*value)),
            Value::String(value) => ("string", Self::String(value.to_string())),
            Value::Token(value) => (
                "token",
                Self::Token(store.tokens().resolve(*value).to_owned()),
            ),
            Value::Asset(value) => ("asset", Self::Asset(value.to_string())),
            _ => {
                return Err(Failure::unsupported(
                    "value is outside the supported scalar types",
                ));
            }
        })
    }

    #[allow(
        clippy::cast_possible_truncation,
        reason = "a USD float intentionally rounds to binary32 after a range check"
    )]
    pub(crate) fn as_value(&self, kind: &str, tokens: &TokenInterner) -> Result<Value, Failure> {
        let incompatible = || {
            Failure::new(
                INVALID_ARGUMENT,
                "value.type",
                format!("scalar cannot be written as {kind}"),
            )
        };
        Ok(match (kind, self) {
            ("bool", Self::Bool(value)) => Value::Bool(*value),
            ("int", Self::Signed(value)) => {
                Value::Int(i32::try_from(*value).map_err(|_| incompatible())?)
            }
            ("int64", Self::Signed(value)) => Value::Int64(*value),
            ("uchar", Self::Unsigned(value)) => {
                Value::UChar(u8::try_from(*value).map_err(|_| incompatible())?)
            }
            ("uint", Self::Unsigned(value)) => {
                Value::UInt(u32::try_from(*value).map_err(|_| incompatible())?)
            }
            ("uint64", Self::Unsigned(value)) => Value::UInt64(*value),
            ("float", Self::Real(value))
                if !value.is_finite() || value.abs() <= f64::from(f32::MAX) =>
            {
                Value::Float(*value as f32)
            }
            ("double", Self::Real(value)) => Value::Double(*value),
            ("timecode", Self::Real(value)) => Value::TimeCode(*value),
            ("duration", Self::Real(value)) => Value::Duration(*value),
            ("string", Self::String(value)) => Value::String(Arc::from(value.as_str())),
            ("token", Self::Token(value)) => Value::Token(tokens.intern(value)),
            ("asset", Self::Asset(value)) => Value::Asset(Arc::from(value.as_str())),
            _ => return Err(incompatible()),
        })
    }
}

pub(crate) fn read_scalar(
    document: &Document,
    path: &str,
    time: Time,
) -> Result<(String, Scalar), Failure> {
    let attr = document
        .view()
        .attribute(path)
        .ok_or_else(|| Failure::missing("attribute.not_found", path))?;
    let value = attr
        .get(time)
        .ok_or_else(|| Failure::missing("value.not_found", path))?;
    let kind = attr.type_name().unwrap_or("").to_owned();
    let (_, scalar) = Scalar::from_value(&value.value, document.store())?;
    Ok((kind, scalar))
}

#[derive(Debug)]
pub(crate) enum AttributeReset {
    ClearValue(Time),
    ClearAttribute,
    BlockValue,
    BlockAnimation,
}

#[derive(Debug)]
pub(crate) enum PathListEdit {
    Set(Vec<String>),
    Add(String, ListPosition),
    Remove(String),
    Clear,
}

#[derive(Debug)]
pub(crate) enum Operation {
    Sublayers(Vec<(String, LayerOffset)>),
    Define(String),
    Arc(ArcEdit),
    ClearArcs(bool),
    Active(Option<bool>),
    Instanceable(Option<bool>),
    AddVariant(String, String),
    RemoveApi(String),
    CreateRelationship(bool),
    VariantSelection(String, String),
    Translate(Time, [f64; 3]),
    DefaultPrim,
    UpAxis(UpAxis),
    MetersPerUnit(f64),
    Timing {
        start: f64,
        end: f64,
        tcps: f64,
        fps: f64,
    },
    ApplyApi(String, Option<String>),
    CreateAttribute(PropertyType, bool, bool),
    Paths(PropertyKind, PathListEdit),
    Shading(Box<crate::shading_edit::Write>),
    SetPrimvar(Box<crate::primvar::Write>),
    Metadata(Box<crate::metadata::Write>),
    Reset(AttributeReset),
    SetTokens(Time, Vec<String>),
    SetScalar(Time, Scalar),
    SetNumeric(Time, Numeric),
}

#[derive(Debug)]
pub(crate) struct Edit {
    pub(crate) path: String,
    pub(crate) operation: Operation,
}

pub(crate) fn apply_edits(
    document: &mut Document,
    layer: &LayerHandle,
    edits: &[Edit],
) -> Result<ApplyReport, Failure> {
    // AOUSD Core §12.2–12.3: author into the chosen local layer, using
    // its composition mapping for each destination property.
    let view = document.view();
    let target = view.edit_target_for_layer(layer).ok_or_else(|| {
        Failure::new(
            INVALID_ARGUMENT,
            "layer.outside_stack",
            "layer is not in this stage's local stack",
        )
    })?;
    apply_target(document, &target, edits)
}

pub(crate) fn target_error(error: EditError) -> Failure {
    Failure::new(INVALID_ARGUMENT, error.code(), error.to_string())
}

pub(crate) fn apply_target(
    document: &mut Document,
    target: &layerstack::EditTarget,
    edits: &[Edit],
) -> Result<ApplyReport, Failure> {
    let (store, live) = document.parts_mut();
    let mut author = SchemaEdit::new(live.stage(), store, target.clone()).map_err(target_error)?;
    let mut origins = Vec::new();
    let mut variants = HashSet::new();
    for (index, edit) in edits.iter().enumerate() {
        collect(&mut author, edit, &mut variants).map_err(|e| e.at_edit(index, &edit.path))?;
        origins.resize(author.transaction().len(), index);
    }
    let transaction = author.finish();
    commit(document, &transaction, &origins, edits)
}

pub(crate) fn commit(
    document: &mut Document,
    transaction: &Transaction,
    origins: &[usize],
    edits: &[Edit],
) -> Result<ApplyReport, Failure> {
    document.apply_with_failures(transaction).map_err(|error| {
        let status = if matches!(error, ApplyError::Load { .. }) {
            APPLIED_LOAD_FAILED
        } else {
            FAILED
        };
        let failure = Failure::new(
            status,
            error.code(),
            error.display(document.store()).to_string(),
        );
        if let ApplyError::Edit(EditError::Rejected { op, .. }) = error
            && let Some(&index) = origins.get(op)
        {
            return failure.at_edit(index, &edits[index].path);
        }
        failure
    })
}

// AOUSD Core §10.3.2.1, §12.4. An external target is in the asset's
// namespace. Resolve it after commit, relative to the actual authoring layer.
#[derive(Debug)]
pub(crate) struct ArcEdit {
    pub payload: bool,
    pub asset: String,
    pub source: String,
    pub offset: LayerOffset,
    pub add: Option<ListPosition>,
}
fn edit_arc(author: &mut SchemaEdit<'_>, path: &str, edit: &ArcEdit) -> Result<(), Failure> {
    let source = edit.source.as_str();
    let asset = edit.asset.as_str();
    let payload = edit.payload;
    let prim = PrimEdit::new(author, path)
        .map_err(|e| Failure::argument(e.to_string()))?
        .ok_or_else(|| Failure::missing("prim.not_found", path))?;
    let store = author.scene().store();
    let source = match source {
        "" => ReferenceTarget::DefaultPrim,
        "/" => {
            return Err(Failure::argument("an arc cannot target the pseudo-root"));
        }
        _ => ReferenceTarget::Prim(
            source
                .intern_prim_path(store.paths(), store.tokens())
                .map_err(|error| Failure::argument(format!("{source}: {error}")))?,
        ),
    };
    let target = author.target();
    let wanted = if asset.is_empty() {
        let mut internal = Reference::from_source(
            layerstack::ReferenceSource::Layer {
                layer: target.layer(),
                asset_path: None,
            },
            source,
        );
        internal.layer_offset = edit.offset;
        internal
    } else {
        Reference::deferred(target.layer(), asset, source, edit.offset)
    };
    let arc = layerstack_bindings::held_arc(store, target, prim.path(), payload, &wanted)
        .unwrap_or(wanted);
    let mut txn = Transaction::new();
    let at = target.prim(prim.path());
    match (payload, edit.add) {
        (true, Some(position)) => txn.add_payload(at, arc, position),
        (false, Some(position)) => txn.add_reference(at, arc, position),
        (true, None) => txn.remove_payload(at, arc),
        (false, None) => txn.remove_reference(at, arc),
    };
    author.append(txn);
    Ok(())
}

// AOUSD Core §12.3.2.1: parent time = local time * scale + offset.
pub(crate) fn layer_offset(offset: f64, scale: f64) -> Result<LayerOffset, Failure> {
    if !offset.is_finite() || !scale.is_finite() || scale <= 0.0 {
        return Err(Failure::argument(
            "expected a finite offset and finite positive scale",
        ));
    }
    Ok(LayerOffset { offset, scale })
}

// AOUSD Core §7.6.1. These stage fields are authored on the root layer.
fn metadata(author: &mut SchemaEdit<'_>, name: &str, value: Value) -> Result<(), Failure> {
    // An internal reference can point into the root layer too. Stage-wide
    // edits require a direct root target so they cannot escape a mapped site.
    let view = author.scene().view();
    let root = view
        .root_layer()
        .and_then(|layer| view.edit_target_for_layer(&layer));
    if root.as_ref() != Some(author.target()) {
        return Err(Failure::argument(
            "stage metadata requires a direct root layer target",
        ));
    }
    let mut txn = Transaction::new();
    txn.set_layer_metadata(
        author.target().layer(),
        author.tokens().intern(name),
        value.into(),
    );
    author.append(txn);
    Ok(())
}

// UsdGeomXformable::GetXformOp / AddTranslateOp. Preserve precision,
// reset markers and every other operation in the ordered stack.
fn translate(
    author: &mut SchemaEdit<'_>,
    path: &str,
    time: Time,
    xyz: [f64; 3],
) -> Result<(), Failure> {
    let prim = XformableEdit::new(author, path)
        .map_err(|e| Failure::argument(e.to_string()))?
        .ok_or_else(|| {
            Failure::new(
                INVALID_ARGUMENT,
                "xform.not_xformable",
                "expected an Xformable prim",
            )
        })?;
    let invalid = |error: XformOpError| {
        let code = if matches!(error, XformOpError::ValueKind { .. }) {
            "xform.type"
        } else {
            "xform.op"
        };
        Failure::new(INVALID_ARGUMENT, code, error.to_string())
    };
    let op = prim.get_or_add_translate_op(author).map_err(invalid)?;
    match time {
        Time::Default => op.set(author, xyz),
        Time::At { code, .. } => op.set_at(author, code, xyz),
    }
    .map_err(invalid)?;
    Ok(())
}

impl PathListEdit {
    // AOUSD Core §7.6.4.2.3, §7.6.5.1.1, §12.4. Relationships may be
    // created by a target edit. A connection needs a declared attribute.
    fn author(
        &self,
        edit: &mut SchemaEdit<'_>,
        prim: &PrimEdit,
        name: &str,
        kind: PropertyKind,
        path: &str,
    ) -> Result<(), Failure> {
        match edit.property_kind(prim.path(), name) {
            Some(actual) if actual != kind => {
                return Err(Failure::argument(match actual {
                    PropertyKind::Attribute => "property is an attribute",
                    PropertyKind::Relationship => "property is a relationship",
                }));
            }
            None if matches!(self, Self::Clear) => return Ok(()),
            None if kind == PropertyKind::Attribute => {
                return Err(Failure::missing("attribute.not_found", path));
            }
            _ => {}
        }
        let property = PropertyPath::new(prim.path(), edit.tokens().intern(name));
        let parse = |path: &str| {
            edit.parse_target(path)
                .map_err(|error| Failure::argument(format!("{path}: {error}")))
        };
        let at = edit.target().property(property);
        let mut txn = Transaction::new();
        match self {
            Self::Set(paths) => {
                let targets = paths
                    .iter()
                    .map(|p| parse(p))
                    .collect::<Result<Vec<_>, _>>()?;
                if kind == PropertyKind::Relationship {
                    prim.write_targets(edit, name, &targets);
                    return Ok(());
                }
                txn.set_targets(at, ListOp::explicit(targets));
            }
            Self::Add(path, position) => {
                let target = parse(path)?;
                if kind == PropertyKind::Relationship {
                    prim.add_target(edit, name, target, *position);
                    return Ok(());
                }
                txn.add_target(at, target, *position);
            }
            Self::Remove(path) => {
                let target = parse(path)?;
                if kind == PropertyKind::Relationship {
                    prim.remove_target(edit, name, target);
                    return Ok(());
                }
                txn.remove_target(at, target);
            }
            Self::Clear => {
                txn.clear_targets(at);
            }
        }
        edit.append(txn);
        Ok(())
    }
}

fn collect(
    author: &mut SchemaEdit<'_>,
    edit: &Edit,
    variants: &mut HashSet<layerstack::SpecPath>,
) -> Result<(), Failure> {
    let path = edit.path.as_str();
    let cannot_edit = |error: layerstack_schemas::CannotEdit| {
        Failure::new(INVALID_ARGUMENT, "schema.cannot_edit", error.to_string())
    };
    match &edit.operation {
        Operation::Sublayers(entries) => {
            let target = author.target();
            let scene = author.scene();
            let view = scene.view();
            if view
                .layer(target.layer())
                .and_then(|layer| view.edit_target_for_layer(&layer))
                .as_ref()
                != Some(target)
            {
                return Err(Failure::argument(
                    "sublayers require a direct local layer target",
                ));
            }
            let current = scene
                .store()
                .layer(target.layer())
                .ok_or_else(|| Failure::argument("missing local layer"))?
                .sublayers();
            let mut txn = Transaction::new();
            // Keep the resolved ID across reordering, including muted layers.
            txn.set_sublayers(
                target.layer(),
                entries
                    .iter()
                    .map(|(asset, offset)| {
                        use layerstack::SublayerEntry;
                        match current
                            .iter()
                            .find(|entry| entry.asset_path.as_deref() == Some(asset))
                        {
                            Some(entry) => {
                                SublayerEntry::with_asset(entry.layer, asset.as_str(), *offset)
                            }
                            None => SublayerEntry::unresolved(asset.as_str(), *offset),
                        }
                    })
                    .collect(),
            );
            author.append(txn);
            return Ok(());
        }
        Operation::Define(schema) => {
            author.define_prim(path, schema).map_err(cannot_edit)?;
            return Ok(());
        }
        Operation::Arc(arc) => return edit_arc(author, path, arc),
        // AOUSD Core §10 (composition arcs and variants), §13 (applied schemas).
        op @ (Operation::ClearArcs(_)
        | Operation::Active(_)
        | Operation::Instanceable(_)
        | Operation::RemoveApi(_)
        | Operation::AddVariant(_, _)) => {
            let prim = PrimEdit::new(author, path)
                .map_err(cannot_edit)?
                .ok_or_else(|| Failure::missing("prim.not_found", path))?;
            let target = author.target();
            let at = target.prim(prim.path());
            let mut txn = Transaction::new();
            match op {
                Operation::ClearArcs(true) => txn.clear_payloads(at),
                Operation::ClearArcs(false) => txn.clear_references(at),
                Operation::Active(Some(value)) => txn.set_active(at, *value),
                Operation::Active(None) => txn.clear_active(at),
                Operation::Instanceable(Some(value)) => txn.set_instanceable(at, *value),
                Operation::Instanceable(None) => txn.clear_instanceable(at),
                Operation::RemoveApi(name) => {
                    txn.remove_applied_schema(at, author.tokens().intern(name))
                }
                Operation::AddVariant(set, variant) => {
                    let store = author.scene().store();
                    let paths = store.paths();
                    if !layerstack::ident::is_identifier(set)
                        || variant.is_empty()
                        || !layerstack_io::usda::writer::is_variant_selection(variant)
                    {
                        return Err(Failure::argument("invalid variant set or name"));
                    }
                    let mapped = target
                        .map_to_spec_path(prim.path(), paths)
                        .ok_or_else(|| Failure::argument("variant outside target"))?;
                    let site = format!(
                        "{}{{{set}={variant}}}",
                        mapped.display(paths, store.tokens())
                    );
                    let spec = layerstack::SpecPath::parse(&site, store.tokens(), paths)
                        .map_err(|e| Failure::argument(e.to_string()))?;
                    txn.add_variant_set(
                        at,
                        store.tokens().intern(set),
                        ListPosition::BackOfPrepend,
                    );
                    // The store still reflects the start of this transaction. Multiple
                    // tools may request the same variant before the batch commits.
                    if !store
                        .layer(target.layer())
                        .is_some_and(|layer| layer.variant_spec_at(&spec, paths).is_some())
                        && variants.insert(spec.clone())
                    {
                        txn.create_prim(
                            layerstack::Address::spec(target.layer(), spec),
                            layerstack::Specifier::Over,
                            None,
                        );
                    }
                    &mut txn
                }
                _ => unreachable!(),
            };
            author.append(txn);
            return Ok(());
        }
        // AOUSD Core §10 (variants). As in UsdVariantSet::SetVariantSelection,
        // an empty name clears the selection and reveals weaker opinions.
        Operation::VariantSelection(set, variant) => {
            if !layerstack_io::usda::writer::is_variant_selection(variant) {
                return Err(Failure::argument("invalid variant selection"));
            }
            let prim = PrimEdit::new(author, path)
                .map_err(cannot_edit)?
                .ok_or_else(|| Failure::missing("prim.not_found", path))?;
            let set = author.tokens().intern(set);
            let selection = (!variant.is_empty()).then(|| author.tokens().intern(variant));
            let mut txn = Transaction::new();
            txn.set_variant_selection(author.target().prim(prim.path()), set, selection);
            author.append(txn);
            return Ok(());
        }
        Operation::Translate(time, xyz) => return translate(author, path, *time, *xyz),
        Operation::DefaultPrim => {
            let name = path
                .strip_prefix('/')
                .filter(|name| !name.is_empty() && !name.contains('/'))
                .ok_or_else(|| Failure::argument("expected an absolute top-level prim path"))?;
            PrimEdit::new(author, path)
                .map_err(cannot_edit)?
                .ok_or_else(|| Failure::missing("prim.not_found", path))?;
            let token = author.tokens().intern(name);
            return metadata(author, "defaultPrim", Value::Token(token));
        }
        Operation::UpAxis(axis) => {
            let token = author.tokens().intern(axis.token());
            return metadata(author, "upAxis", Value::Token(token));
        }
        Operation::Timing {
            start,
            end,
            tcps,
            fps,
        } => {
            // AOUSD Core §7.6.1, §12.3.2.1. The time-code scale and
            // presentation frame rate are independent stage opinions.
            for (key, value) in [
                ("startTimeCode", start),
                ("endTimeCode", end),
                ("timeCodesPerSecond", tcps),
                ("framesPerSecond", fps),
            ] {
                metadata(author, key, Value::Double(*value))?;
            }
            return Ok(());
        }
        Operation::MetersPerUnit(meters) => {
            return metadata(author, "metersPerUnit", Value::Double(*meters));
        }
        Operation::Metadata(write) => return write.author(author, path),
        Operation::Shading(write) => return write.author(author, path),
        Operation::SetPrimvar(write) => {
            let prim = PrimEdit::new(author, path)
                .map_err(cannot_edit)?
                .ok_or_else(|| Failure::missing("prim.not_found", path))?;
            return write.author(author, &prim);
        }
        Operation::ApplyApi(schema, instance) => {
            author
                .apply_api(path, schema, instance.as_deref())
                .map_err(|error| match error {
                    layerstack_schemas::ApplySchemaError::CannotEdit(error) => cannot_edit(error),
                    _ => Failure::new(INVALID_ARGUMENT, "schema.cannot_apply", error.to_string()),
                })?;
            return Ok(());
        }
        _ => {}
    }
    let (prim, name) =
        PropertyPath::split(path).map_err(|error| Failure::argument(error.to_string()))?;
    let prim = PrimEdit::new(author, prim)
        .map_err(cannot_edit)?
        .ok_or_else(|| Failure::missing("prim.not_found", prim))?;
    // AOUSD Core §7.6.4 and §12.4. A declaration in this batch is visible
    // to the following operations, including on newly defined prims.
    if let Operation::Paths(kind, op) = &edit.operation {
        return op.author(author, &prim, name, *kind, path);
    }
    let declared = author.attribute_type(prim.path(), name);
    let (time, value) = match &edit.operation {
        Operation::CreateRelationship(custom) => {
            if declared.is_some()
                || author.property_kind(prim.path(), name) == Some(PropertyKind::Attribute)
            {
                return Err(Failure::argument("property is an attribute"));
            }
            let property = PropertyPath::new(prim.path(), author.tokens().intern(name));
            author.declare_property(
                property,
                &PropertyDeclaration {
                    kind: PropertyKind::Relationship,
                    type_name: None,
                    custom: *custom,
                    variability: Variability::Uniform,
                },
            );
            return Ok(());
        }
        Operation::CreateAttribute(ty, uniform, custom) => {
            if let Some(existing) = declared {
                if &existing != ty {
                    return Err(Failure::new(
                        INVALID_ARGUMENT,
                        "value.type",
                        "incompatible attribute declaration",
                    ));
                }
            } else if author.property_kind(prim.path(), name) == Some(PropertyKind::Relationship) {
                return Err(Failure::argument("property is a relationship"));
            }
            let property = PropertyPath::new(prim.path(), author.tokens().intern(name));
            author.declare_property(
                property,
                &PropertyDeclaration {
                    kind: PropertyKind::Attribute,
                    type_name: Some(ty.clone()),
                    custom: *custom,
                    variability: if *uniform {
                        Variability::Uniform
                    } else {
                        Variability::Varying
                    },
                },
            );
            return Ok(());
        }
        Operation::Reset(reset) => {
            declared.ok_or_else(|| Failure::missing("attribute.not_found", path))?;
            // AOUSD Core §12.3.2.1, §12.3.6. Use stage addresses so the target
            // maps time once. Clearing one sample leaves the default and
            // other animation intact. Whole-attribute edits reset both.
            let property = PropertyPath::new(prim.path(), author.tokens().intern(name));
            let at = author.target().property(property);
            let mut txn = Transaction::new();
            match reset {
                AttributeReset::ClearValue(Time::Default) => txn.clear_default(at),
                AttributeReset::ClearValue(Time::At { code, .. }) => {
                    txn.remove_time_sample(at, *code)
                }
                AttributeReset::ClearAttribute => txn.clear_attribute(at),
                AttributeReset::BlockValue => txn.block_attribute(at),
                AttributeReset::BlockAnimation => txn.block_animation(at),
            };
            author.append(txn);
            return Ok(());
        }
        Operation::SetTokens(time, values) => {
            let ty = declared.ok_or_else(|| Failure::missing("attribute.not_found", path))?;
            if ty.type_name() != "token[]" {
                return Err(Failure::argument("expected a token[] attribute"));
            }
            let tokens = author.tokens();
            (
                *time,
                Value::TypedArray(layerstack::TypedArray::Token(
                    values.iter().map(|name| tokens.intern(name)).collect(),
                )),
            )
        }
        Operation::SetScalar(time, scalar) => {
            let ty = declared.ok_or_else(|| Failure::missing("attribute.not_found", path))?;
            (*time, scalar.as_value(ty.type_name(), author.tokens())?)
        }
        Operation::SetNumeric(time, numeric) => {
            let ty = declared.ok_or_else(|| Failure::missing("attribute.not_found", path))?;
            if ty.type_name() != numeric.property_type.type_name() {
                return Err(Failure::new(
                    INVALID_ARGUMENT,
                    "value.type",
                    format!(
                        "declared {}, received {}",
                        ty.type_name(),
                        numeric.property_type.type_name()
                    ),
                ));
            }
            (*time, numeric.value.clone())
        }
        _ => unreachable!("non-property operation"),
    };
    match time {
        Time::Default => prim.write_value(author, name, value),
        Time::At { code, .. } => prim.write_value_at(author, name, code, value),
    }
    .map_err(|error| {
        Failure::new(
            INVALID_ARGUMENT,
            "attribute.cannot_write",
            error.to_string(),
        )
    })
}

pub(crate) fn export(
    document: &Document,
    layer: &LayerHandle,
    format: u32,
) -> Result<Vec<u8>, Failure> {
    let layer = layer.resolve(document.store()).ok_or_else(|| {
        Failure::new(
            INVALID_ARGUMENT,
            "layer.foreign",
            "layer does not belong to this stage",
        )
    })?;
    let identifier = match format {
        1 => "layer.usda",
        2 => "layer.usdc",
        _ => return Err(Failure::argument("unknown export format")),
    };
    Ok(document.encode_layer(layer, identifier)?)
}

#[derive(Debug)]
pub(crate) struct MeshSnapshot {
    pub buffers: MeshBuffers,
    pub vertex_points: Vec<u32>,
    pub subset_paths: Vec<String>,
}

pub(crate) fn mesh(
    document: &Document,
    path: &str,
    time: Time,
    uv_sets: &[String],
) -> Result<MeshSnapshot, Failure> {
    let store = document.store();
    let scene = Scene::new(document.stage().stage(), store);
    let mesh = StageMesh::read_with_uv_sets(&scene, path, time, uv_sets)
        .ok_or_else(|| Failure::missing("mesh.not_found", path))?;
    let input = MeshInput {
        uv_sets: &mesh.uv_sets(),
        ..mesh.input()
    };
    let (buffers, vertex_points) = MeshPlan::new(&input, &MeshOptions::default())
        .into_buffers(&input)
        .map_err(|error| Failure::new(FAILED, "mesh.plan", error.to_string()))?;
    let subset_paths = mesh
        .subset_paths()
        .iter()
        .map(|&id| store.paths().display(id, store.tokens()))
        .collect();
    Ok(MeshSnapshot {
        buffers,
        vertex_points,
        subset_paths,
    })
}
