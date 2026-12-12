// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

use std::{collections::BTreeSet, path::Path, sync::Arc};

use layerstack::{LayerHandle, LayerStore, Time, Transaction, Value, encoded_bytes::EncodedBytes};
use layerstack_io::{
    ApplyError, Filesystem, IoError, IoErrorKind, MemoryStorage, OpenOptions, StageDocument,
    Storage,
};
use layerstack_schemas::Scene;
use layerstack_stagehand::{MeshBuffers, MeshOptions, MeshPlan, StageMesh};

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
}

impl Failure {
    pub(crate) fn new(status: u32, code: &'static str, detail: impl Into<String>) -> Self {
        Self {
            status,
            code,
            message: detail.into(),
        }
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
    Host {
        bytes: MemoryStorage,
        absent: BTreeSet<String>,
    },
}

pub(crate) type Document = StageDocument<Input>;

impl Input {
    fn backend(&self) -> &dyn Storage {
        match self {
            Self::Disk(storage) => storage,
            Self::Host { bytes, .. } => bytes,
        }
    }

    fn host_error(&self, identifier: &str, error: IoError) -> IoError {
        match self {
            Self::Host { absent, .. }
                if error.kind == IoErrorKind::NotFound && !absent.contains(identifier) =>
            {
                IoError::new(IoErrorKind::Unavailable, "the host has not answered").at(identifier)
            }
            _ => error,
        }
    }

    fn check_absent(&self, identifier: &str) -> Result<(), IoError> {
        if let Self::Host { absent, .. } = self
            && absent.contains(identifier)
        {
            return Err(IoError::new(
                IoErrorKind::NotFound,
                "the host confirmed this source is absent",
            )
            .at(identifier));
        }
        Ok(())
    }
}

impl Storage for Input {
    fn identify(&self, asset: &str, anchor: Option<&str>) -> Result<String, IoError> {
        self.backend().identify(asset, anchor)
    }

    fn read(&self, identifier: &str) -> Result<Vec<u8>, IoError> {
        self.read_encoded(identifier).map(|bytes| bytes.to_vec())
    }

    fn read_encoded(&self, identifier: &str) -> Result<EncodedBytes, IoError> {
        self.check_absent(identifier)?;
        self.backend()
            .read_encoded(identifier)
            .map_err(|err| self.host_error(identifier, err))
    }

    fn read_encoded_bounded(
        &self,
        identifier: &str,
        max_bytes: u64,
    ) -> Result<EncodedBytes, IoError> {
        self.check_absent(identifier)?;
        self.backend()
            .read_encoded_bounded(identifier, max_bytes)
            .map_err(|err| self.host_error(identifier, err))
    }

    fn read_bounded(&self, identifier: &str, max_bytes: u64) -> Result<Vec<u8>, IoError> {
        self.read_encoded_bounded(identifier, max_bytes)
            .map(|bytes| bytes.to_vec())
    }

    fn exists(&self, identifier: &str) -> Result<bool, IoError> {
        match self {
            Self::Disk(storage) => storage.exists(identifier),
            Self::Host { bytes, absent } => {
                if absent.contains(identifier) {
                    Ok(false)
                } else if bytes.exists(identifier)? {
                    Ok(true)
                } else {
                    Err(
                        IoError::new(IoErrorKind::Unavailable, "the host has not answered")
                            .at(identifier),
                    )
                }
            }
        }
    }

    fn list_siblings(&self, identifier: &str) -> Result<Option<Vec<String>>, IoError> {
        self.backend().list_siblings(identifier)
    }

    fn version(&self, identifier: &str) -> Result<Option<layerstack_io::SourceVersion>, IoError> {
        self.backend().version(identifier)
    }

    fn write(&mut self, identifier: &str, bytes: &[u8]) -> Result<(), IoError> {
        match self {
            Self::Disk(storage) => storage.write(identifier, bytes),
            Self::Host {
                bytes: storage,
                absent,
            } => {
                let identifier = storage.identify(identifier, None)?;
                storage.write(&identifier, bytes)?;
                absent.remove(&identifier);
                Ok(())
            }
        }
    }
}

pub(crate) fn open_file(path: &str) -> Result<Document, Failure> {
    let path = Path::new(path);
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| Failure::argument("expected a UTF-8 file path"))?;
    let root = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    open(Input::Disk(Filesystem::new(root, [])?), name)
}

pub(crate) fn open_bytes(identifier: &str, data: &[u8]) -> Result<Document, Failure> {
    let mut bytes = MemoryStorage::new();
    bytes.insert(identifier, data)?;
    open(
        Input::Host {
            bytes,
            absent: BTreeSet::new(),
        },
        identifier,
    )
}

fn open(input: Input, identifier: &str) -> Result<Document, Failure> {
    let options = OpenOptions::default().with_schemas(layerstack_schemas::openusd);
    Ok(StageDocument::open(input, identifier, options)?)
}

pub(crate) fn supply(
    document: &mut Document,
    identifier: &str,
    payload: Option<&[u8]>,
) -> Result<(), Failure> {
    let Input::Host { bytes, absent } = document.storage_mut() else {
        return Err(Failure::argument(
            "only a stage opened from bytes accepts host answers",
        ));
    };
    let canonical = bytes.identify(identifier, None)?;
    if let Some(data) = payload {
        bytes.insert(&canonical, data)?;
        absent.remove(&canonical);
    } else {
        absent.insert(canonical);
    }
    Ok(())
}

pub(crate) fn prims(document: &Document) -> Vec<(String, String)> {
    let store = document.store();
    document
        .view()
        .traverse()
        .map(|prim| {
            (
                store.paths().display(prim.path(), store.tokens()),
                prim.type_name().unwrap_or("").to_owned(),
            )
        })
        .collect()
}

pub(crate) fn pending(document: &Document) -> Vec<(String, String)> {
    document
        .unavailable_assets()
        .into_iter()
        .map(|asset| (asset.identifier, asset.asset_path))
        .collect()
}

#[derive(Debug)]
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
    pub(crate) fn from_value(value: &Value, store: &impl LayerStore) -> Result<Self, Failure> {
        Ok(match value {
            Value::Bool(value) => Self::Bool(*value),
            Value::Int(value) => Self::Signed(i64::from(*value)),
            Value::Int64(value) => Self::Signed(*value),
            Value::UChar(value) => Self::Unsigned(u64::from(*value)),
            Value::UInt(value) => Self::Unsigned(u64::from(*value)),
            Value::UInt64(value) => Self::Unsigned(*value),
            Value::Float(value) => Self::Real(f64::from(*value)),
            Value::Double(value) | Value::TimeCode(value) | Value::Duration(value) => {
                Self::Real(*value)
            }
            Value::String(value) => Self::String(value.to_string()),
            Value::Token(value) => Self::Token(store.tokens().resolve(*value).to_owned()),
            Value::Asset(value) => Self::Asset(value.to_string()),
            _ => {
                return Err(Failure::unsupported(
                    "attribute value is outside the supported scalar types",
                ));
            }
        })
    }

    #[allow(
        clippy::cast_possible_truncation,
        reason = "a USD float intentionally rounds to binary32 after a range check"
    )]
    fn as_value(&self, kind: &str, store: &impl LayerStore) -> Result<Value, Failure> {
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
            ("token", Self::Token(value)) => Value::Token(store.tokens().intern(value)),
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
    Ok((kind, Scalar::from_value(&value.value, document.store())?))
}

pub(crate) enum EditValue<'a> {
    Scalar(&'a Scalar),
    Numeric(&'a Numeric),
}

pub(crate) fn apply_values<'a>(
    document: &mut Document,
    layer: &LayerHandle,
    edits: impl IntoIterator<Item = (&'a str, Time, EditValue<'a>)>,
) -> Result<(), Failure> {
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
    let mut transaction = Transaction::new();
    for (path, time, input) in edits {
        let attr = view
            .attribute(path)
            .ok_or_else(|| Failure::missing("attribute.not_found", path))?;
        let kind = attr
            .type_name()
            .ok_or_else(|| Failure::unsupported("attribute has no declared type"))?;
        let value = match input {
            EditValue::Scalar(input) => input.as_value(kind, document.store())?,
            EditValue::Numeric(input) if input.property_type.type_name() == kind => {
                input.value.clone()
            }
            EditValue::Numeric(input) => {
                return Err(Failure::new(
                    INVALID_ARGUMENT,
                    "value.type",
                    format!(
                        "{path} declares {kind}, received {}",
                        input.property_type.type_name()
                    ),
                ));
            }
        };
        let address = target.property(attr.path());
        match time {
            Time::Default => transaction.set_default(address, value),
            Time::At { code, .. } => transaction.set_time_sample(address, code, value),
        };
    }
    document.apply(&transaction).map_err(|error| {
        let status = if matches!(error, ApplyError::Load { .. }) {
            APPLIED_LOAD_FAILED
        } else {
            FAILED
        };
        Failure::new(
            status,
            error.code(),
            error.display(document.store()).to_string(),
        )
    })?;
    Ok(())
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

pub(crate) fn mesh(document: &Document, path: &str, time: Time) -> Result<MeshBuffers, Failure> {
    let scene = Scene::new(document.stage().stage(), document.store());
    let mesh = StageMesh::read(&scene, path, time)
        .ok_or_else(|| Failure::missing("mesh.not_found", path))?;
    let input = mesh.input();
    MeshPlan::new(&input, &MeshOptions::default())
        .buffers(&input)
        .map_err(|error| Failure::new(FAILED, "mesh.plan", error.to_string()))
}
