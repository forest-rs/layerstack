// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Named shading attributes and source-opinion authoring.

use super::{ConnectedSources, ShaderSources, ValueSources, shading_kind};
use crate::diagnostic::{Describe, Names, with_store};
use crate::{CannotEdit, MetadataError, PrimEdit, PrimView, Scene, SchemaEdit};
use alloc::{format, string::String, vec::Vec};
use layerstack::Time;
use layerstack::{
    LayerStore, ListOp, ListPosition, PathId, PropertyPath, PropertyType, TargetPath, Value,
};

/// A shading attribute's namespace, independent of its value type.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PortKind {
    /// `inputs:`: a shader parameter or a container interface input.
    Input,
    /// `outputs:`: a shader result or a container passthrough.
    Output,
}
impl PortKind {
    pub(crate) fn prefix(self) -> &'static str {
        match self {
            Self::Input => "inputs:",
            Self::Output => "outputs:",
        }
    }
    fn of(name: &str) -> Option<Self> {
        shading_kind(name).map(|input| if input { Self::Input } else { Self::Output })
    }
}

/// Authored connection policy for a `UsdShadeInput`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum InputConnectability {
    /// Allows both input and output sources subject to the prim's connection policy.
    #[default]
    Full,
    /// Restricts sources to interface-only inputs subject to the prim's connection policy.
    InterfaceOnly,
}

/// An existing input or output attribute. Its prim need not be a Shader.
///
/// The view inspects composed state; [`PortEdit::get`] authors source opinions.
/// It does not validate renderer support or plugin-defined connectability.
#[derive(Clone, Copy, Debug)]
pub struct Port<'a> {
    scene: Scene<'a>,
    path: PropertyPath,
    kind: PortKind,
}
impl<'a> Port<'a> {
    /// Gets an existing attribute with an `inputs:` or `outputs:` prefix.
    #[must_use]
    pub fn get(scene: &Scene<'a>, path: PropertyPath) -> Option<Self> {
        let kind = PortKind::of(scene.store().tokens().resolve(path.property()))?;
        scene.shading_attribute(path).then_some(Self {
            scene: *scene,
            path,
            kind,
        })
    }
    /// Its composed property path.
    #[must_use]
    pub fn path(&self) -> PropertyPath {
        self.path
    }
    /// The scene it is read from.
    pub(super) fn scene(&self) -> Scene<'a> {
        self.scene
    }
    /// Whether it is an input or an output.
    #[must_use]
    pub fn kind(&self) -> PortKind {
        self.kind
    }
    /// The attribute name after its `inputs:` or `outputs:` prefix.
    #[must_use]
    pub fn name(&self) -> &'a str {
        &self.scene.store().tokens().resolve(self.path.property())[self.kind.prefix().len()..]
    }
    /// Whether any contributing spec authors this port. A schema
    /// declaration by itself does not make it authored.
    #[must_use]
    pub fn is_authored(&self) -> bool {
        self.scene
            .property(self.path)
            .is_some_and(|property| property.is_authored())
    }
    /// Its composed declared type, including array and role information.
    #[must_use]
    pub fn property_type(&self) -> Option<PropertyType> {
        let property = self.scene.property(self.path)?;
        property
            .declaration()
            .and_then(|d| d.type_name)
            .or_else(|| property.definition().and_then(|d| d.type_name.clone()))
    }
    /// Reads this attribute's own value at `time`, without following connections.
    /// To find upstream value providers first, use [`Self::value_sources`].
    #[must_use]
    pub fn value(&self, time: Time) -> Option<Value> {
        PrimView::new(self.scene, self.path.prim_path()).raw_value(
            self.scene.store().tokens().resolve(self.path.property()),
            time,
        )
    }
    /// Direct valid sources and invalid targets in composed order.
    #[must_use]
    pub fn connected_sources(&self) -> ConnectedSources {
        self.scene.connected_sources(self.path)
    }
    /// Shader-output providers, excluding authored constants.
    #[must_use]
    pub fn shader_sources(&self) -> ShaderSources {
        self.scene.shader_sources(self.path)
    }
    /// Shader outputs and authored-value providers, with branch evidence.
    #[must_use]
    pub fn value_sources(&self) -> ValueSources {
        self.scene.value_sources(self.path)
    }
    /// Validates a proposed source using built-in connectability policies.
    /// Does not author the connection or check renderer/type support.
    pub fn can_connect(&self, source: PropertyPath) -> Result<(), super::ConnectionError> {
        self.scene.validate_shading_connection(self.path, source)
    }
}

impl<'a> PrimView<'a> {
    /// An existing named shading input, including namespaced base names.
    #[must_use]
    pub fn input(&self, name: &str) -> Option<Port<'a>> {
        Port::get(
            &self.scene(),
            self.property_path(&format!("inputs:{name}"))?,
        )
    }
    /// An existing named shading output, including render-context namespaces.
    #[must_use]
    pub fn output(&self, name: &str) -> Option<Port<'a>> {
        Port::get(
            &self.scene(),
            self.property_path(&format!("outputs:{name}"))?,
        )
    }
    /// Composed ports of `kind`, in property order, including schema properties.
    #[must_use]
    pub fn ports(&self, kind: PortKind) -> Vec<Port<'a>> {
        let scene = self.scene();
        let tokens = scene.store().tokens();
        let Some(prim) = self.prim() else {
            return Vec::new();
        };
        prim.property_names()
            .into_iter()
            .filter_map(|name| {
                Port::get(&scene, PropertyPath::new(self.path(), tokens.lookup(name)?))
            })
            .filter(|port| port.kind == kind)
            .collect()
    }
}

/// A port edit rejected before adding operations to the transaction.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum PortError {
    /// The owning prim does not exist in this edit's scene.
    MissingPrim(PathId),
    /// The base name is not a nonempty colon-separated sequence of identifiers.
    InvalidName(String),
    /// An existing property is not a typed shading attribute.
    InvalidAttribute {
        /// Owning prim.
        prim: PathId,
        /// Full property name.
        name: String,
    },
    /// Connectability can only be authored on inputs.
    ExpectedInput {
        /// Full property name.
        name: String,
    },
    /// The port's metadata edit was refused.
    Metadata(MetadataError),
    /// Creating a port would change an existing attribute's declared type.
    TypeMismatch {
        /// Full property name.
        name: String,
    },
}
impl PortError {
    /// Stable diagnostic code for language bindings.
    #[must_use]
    pub const fn code(&self) -> &'static str {
        match self {
            Self::MissingPrim(_) => "prim.not_found",
            Self::InvalidName(_) => "shading.invalid_name",
            Self::TypeMismatch { .. } => "shading.type_mismatch",
            Self::InvalidAttribute { .. } | Self::ExpectedInput { .. } | Self::Metadata(_) => {
                "shading.invalid_attribute"
            }
        }
    }

    /// The error in words, its prim written as a path with `store`, the
    /// store the stage was composed from. `Display` writes the same with
    /// ids.
    #[must_use]
    pub fn display<'a>(&'a self, store: &'a dyn LayerStore) -> impl core::fmt::Display + 'a {
        with_store(self, store)
    }
}
impl Describe for PortError {
    fn describe(&self, f: &mut core::fmt::Formatter<'_>, names: Names<'_>) -> core::fmt::Result {
        f.write_str("cannot edit the shading port: ")?;
        match self {
            Self::MissingPrim(path) => write!(f, "no prim is at {}", names.path(*path)),
            Self::InvalidName(name) => write!(
                f,
                "`{name}` is not a nonempty, colon-separated sequence of identifiers"
            ),
            Self::InvalidAttribute { prim, name } => write!(
                f,
                "{}.{name} exists but is not a typed shading attribute",
                names.path(*prim)
            ),
            Self::ExpectedInput { name } => write!(
                f,
                "`{name}` is an output; connectability can only be authored on inputs"
            ),
            Self::Metadata(error) => core::fmt::Display::fmt(error, f),
            Self::TypeMismatch { name } => write!(
                f,
                "`{name}` is already declared with another type; the port would change it"
            ),
        }
    }
}
impl core::fmt::Display for PortError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        self.describe(f, Names(None))
    }
}
impl core::error::Error for PortError {}

/// Where [`PortEdit::connect_to_source`] puts the source among the
/// connections the edit target's spec authors.
///
/// OpenUSD: `UsdShadeConnectionModification`.
#[doc(alias = "UsdShadeConnectionModification")]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ConnectionModification {
    /// The source becomes the spec's only connection, an explicit list that
    /// hides weaker layers' connections.
    #[default]
    Replace,
    /// The source goes to the front of the spec's prepended connections, or
    /// of its explicit list when it authors one; weaker layers' connections
    /// stay behind it.
    Prepend,
    /// The source goes to the back of the spec's appended connections, or
    /// of its explicit list when it authors one.
    Append,
}

/// The source of a connection: a prim and the full name of one of its
/// shading attributes (`outputs:rgb`, `inputs:roughness`).
///
/// Build it from the base name with [`Self::output`] or [`Self::input`],
/// as [`PrimEdit::create_output`] and [`PrimEdit::create_input`] take it,
/// from the full name with [`Self::new`], or from a [`PortEdit`] handle
/// (`From`). [`PortEdit::connect_to_source`],
/// [`PortEdit::disconnect_source`] and [`PortEdit::set_sources`] all take
/// it.
///
/// OpenUSD: `UsdShadeConnectionSourceInfo` (source prim, name and type).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ConnectionSource {
    prim: PathId,
    name: String,
}
impl ConnectionSource {
    /// The attribute `name` of `prim`, by its full name with its namespace
    /// (`outputs:rgb`). A connection refuses a name outside the `outputs:`
    /// and `inputs:` namespaces ([`PortError::InvalidName`]).
    #[must_use]
    pub fn new(prim: PathId, name: &str) -> Self {
        Self {
            prim,
            name: name.into(),
        }
    }
    /// The output `name` (its base name, `rgb` for `outputs:rgb`) of `prim`.
    #[must_use]
    pub fn output(prim: PathId, name: &str) -> Self {
        Self {
            prim,
            name: format!("{}{name}", PortKind::Output.prefix()),
        }
    }
    /// The input `name` (its base name, `file` for `inputs:file`) of
    /// `prim`, such as a node graph's interface input.
    #[must_use]
    pub fn input(prim: PathId, name: &str) -> Self {
        Self {
            prim,
            name: format!("{}{name}", PortKind::Input.prefix()),
        }
    }
    /// The prim the source attribute is on.
    #[must_use]
    pub fn prim(&self) -> PathId {
        self.prim
    }
    /// The source attribute's full name, with its `outputs:` or `inputs:`
    /// namespace.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }
}
impl From<&PortEdit> for ConnectionSource {
    fn from(port: &PortEdit) -> Self {
        Self {
            prim: port.prim,
            name: port.name.clone(),
        }
    }
}
impl From<PortEdit> for ConnectionSource {
    fn from(port: PortEdit) -> Self {
        Self {
            prim: port.prim,
            name: port.name,
        }
    }
}

/// A connection source named by a path and checked against a scene, as
/// OpenUSD's `UsdShadeConnectionSourceInfo(stage, sourcePath)` builds it:
/// the source prim, the attribute's base name and namespace, and its type
/// name when the attribute exists.
///
/// [`Self::new`] reads `path` as text, as `SdfPath` parses it, and never
/// interns anything:
///
/// - Text that is not a property path (a prim path, a target path such as
///   `/Mat/Shader.outputs:out[/X]`, text that does not parse) gives an
///   empty info: no name, no kind, no prim.
/// - Otherwise the property name is split from its `inputs:` or
///   `outputs:` namespace into [`Self::name`] and [`Self::kind`]
///   (`UsdShadeUtils::GetBaseNameAndType`); a name in neither namespace is
///   kept whole, with no kind.
/// - The source prim is the prim at the path's prim path, trailing variant
///   selections stripped (`SdfPath::GetPrimPath`):
///   `/Mat/Shader{v=a}.outputs:out` names `/Mat/Shader`. It is any prim on
///   the stage, typed or not, an `over`, an inactive prim or an instance
///   proxy: none for a missing prim, a prim beneath an inactive one, a
///   relative path or a variant selection within the path.
/// - [`Self::type_name`] is the attribute's when one is at the property
///   path, authored or defined by the prim's schemas; none for a missing
///   attribute or a relationship.
///
/// The info is valid ([`Self::is_valid`]) when it has a kind, a name and
/// a source prim, as OpenUSD's `IsValid` is; [`Self::source`] is then the
/// [`ConnectionSource`] to connect to.
///
/// One difference from OpenUSD: a relational attribute path
/// (`/Mat/Shader.outputs:out[/X].inputs:y`) gives an empty info. OpenUSD
/// reads it as `inputs:y` of `/Mat/Shader`, a different attribute from
/// the one the path names.
///
/// OpenUSD: `UsdShadeConnectionSourceInfo::UsdShadeConnectionSourceInfo(
/// UsdStagePtr const&, SdfPath const&)` (`pxr/usd/usdShade/connectableAPI.cpp`).
///
/// Spec: AOUSD Core §7.6.4.2.3 (connections), §8.5 (path grammar).
#[doc(alias = "UsdShadeConnectionSourceInfo")]
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ConnectionSourceInfo {
    prim: Option<PathId>,
    name: String,
    kind: Option<PortKind>,
    type_name: Option<PropertyType>,
}
impl ConnectionSourceInfo {
    /// The source `path` names, checked against `scene` (see the type's
    /// documentation for each case).
    #[must_use]
    pub fn new(scene: &Scene<'_>, path: &str) -> Self {
        let Some((prim_text, property)) = split_source_path(path) else {
            return Self::default();
        };
        let (name, kind) = match PortKind::of(property) {
            Some(kind) => (&property[kind.prefix().len()..], Some(kind)),
            None => (property, None),
        };
        let store = scene.store();
        let prim =
            <&str as layerstack::PrimPathArg>::prim_path(&prim_text, store.paths(), store.tokens())
                .filter(|&prim| scene.prim(prim).is_some());
        let type_name = prim
            .zip(store.tokens().lookup(property))
            .and_then(|(prim, name)| {
                let property = scene.property(PropertyPath::new(prim, name))?;
                let declared = property.declaration();
                let kind = declared
                    .as_ref()
                    .map_or_else(|| property.kind(), |declared| declared.kind);
                if kind != layerstack::PropertyKind::Attribute {
                    return None;
                }
                declared
                    .and_then(|d| d.type_name)
                    .or_else(|| property.definition().and_then(|d| d.type_name.clone()))
            });
        Self {
            prim,
            name: name.into(),
            kind,
            type_name,
        }
    }
    /// Whether the info names a source to connect to: it has a kind, a
    /// nonempty name and a source prim.
    ///
    /// OpenUSD: `UsdShadeConnectionSourceInfo::IsValid`.
    #[must_use]
    pub fn is_valid(&self) -> bool {
        self.kind.is_some() && !self.name.is_empty() && self.prim.is_some()
    }
    /// The source prim, when it is on the stage.
    #[must_use]
    pub fn prim(&self) -> Option<PathId> {
        self.prim
    }
    /// The attribute's name without its `inputs:` or `outputs:` namespace
    /// (`rgb` for `outputs:rgb`); the whole property name when it is in
    /// neither; empty when the path is not a property path.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }
    /// Whether the attribute is an input or an output; `None` for a name
    /// in neither namespace.
    #[must_use]
    pub fn kind(&self) -> Option<PortKind> {
        self.kind
    }
    /// The attribute's declared type, when an attribute is at the path.
    #[must_use]
    pub fn type_name(&self) -> Option<&PropertyType> {
        self.type_name.as_ref()
    }
    /// The source to connect to, when the info is valid.
    #[must_use]
    pub fn source(&self) -> Option<ConnectionSource> {
        let prim = self.prim.filter(|_| !self.name.is_empty())?;
        Some(match self.kind? {
            PortKind::Output => ConnectionSource::output(prim, &self.name),
            PortKind::Input => ConnectionSource::input(prim, &self.name),
        })
    }
}

/// The prim path text and property name of the property path `text`, its
/// trailing variant selections stripped (`SdfPath::GetPrimPath`); `None`
/// for text that is not a property path. Selections within the prim path
/// are kept, so its prim is on no stage; a relative prim path is kept as
/// well.
fn split_source_path(text: &str) -> Option<(&str, &str)> {
    if text.contains(['[', ']']) {
        return None;
    }
    let (mut prim, property) = text.rsplit_once('.')?;
    if !property.split(':').all(layerstack::ident::is_identifier) {
        return None;
    }
    while let Some(rest) = prim.strip_suffix('}') {
        let (before, selection) = rest.rsplit_once('{')?;
        if !is_variant_selection(selection) {
            return None;
        }
        prim = before;
    }
    let mut names = match prim.strip_prefix('/') {
        // The pseudo-root has no properties.
        Some("") => return None,
        Some(names) => names,
        // A relative path: `..` segments first, or `.` (or nothing) alone.
        None => {
            let mut rest = prim;
            while let Some(tail) = rest.strip_prefix("../") {
                rest = tail;
            }
            if matches!(rest, "" | "." | "..") {
                return Some((prim, property));
            }
            rest
        }
    };
    // Prim names, each but the last followed by `/` or variant selections.
    loop {
        let end = names.find(['/', '{']).unwrap_or(names.len());
        if !layerstack::ident::is_identifier(&names[..end]) {
            return None;
        }
        names = &names[end..];
        while let Some(after) = names.strip_prefix('{') {
            let (selection, tail) = after.split_once('}')?;
            if !is_variant_selection(selection) {
                return None;
            }
            names = tail;
        }
        if names.is_empty() {
            return Some((prim, property));
        }
        names = names.strip_prefix('/').unwrap_or(names);
    }
}

/// Whether `text` is a variant selection's `set=variant` (the variant
/// possibly empty), as `SdfPath` parses one.
fn is_variant_selection(text: &str) -> bool {
    let Some((set, variant)) = text.split_once('=') else {
        return false;
    };
    let variant_char = |c: char| c.is_alphanumeric() || matches!(c, '_' | '|' | '-');
    layerstack::ident::is_identifier(set)
        && variant
            .strip_prefix('.')
            .unwrap_or(variant)
            .chars()
            .all(variant_char)
}

/// A named input or output authored through a [`SchemaEdit`].
///
/// Connections are source opinions: every target is mapped through the edit
/// target when committed, and undo restores authored absence as well as values.
/// Semantic `CanConnect` validation is not performed. Every connection
/// method takes its source as a [`ConnectionSource`] (a prim and a full
/// attribute name) or a `PortEdit`. Sources passed to [`Self::set_sources`]
/// must already exist in the scene or have been created in this edit;
/// [`Self::connect_to_source`] creates a missing one, as C++
/// `ConnectToSource` does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PortEdit {
    prim: PathId,
    name: String,
}
impl PortEdit {
    /// Gets an existing typed shading attribute, including one created earlier
    /// in this edit. Returns `Ok(None)` for absent prims, relationships or bad
    /// names.
    ///
    /// # Errors
    ///
    /// [`CannotEdit`] when the edit may not author the prim, beneath an
    /// instance or in a prototype ([`SchemaEdit::can_edit`]).
    pub fn get(edit: &mut SchemaEdit<'_>, path: PropertyPath) -> Result<Option<Self>, CannotEdit> {
        edit.can_edit(path.prim_path())?;
        let name = String::from(edit.tokens().resolve(path.property()));
        let result = Self {
            prim: path.prim_path(),
            name,
        };
        Ok(result.validate(edit).is_ok().then_some(result))
    }
    /// The owning prim.
    #[must_use]
    pub fn prim(&self) -> PathId {
        self.prim
    }
    /// Full property name, including the shading namespace.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }
    fn validate(&self, edit: &mut SchemaEdit<'_>) -> Result<(), PortError> {
        if !edit.exists(self.prim) {
            return Err(PortError::MissingPrim(self.prim));
        }
        if PortKind::of(&self.name).is_none()
            || edit.attribute_type(self.prim, &self.name).is_none()
        {
            return Err(PortError::InvalidAttribute {
                prim: self.prim,
                name: self.name.clone(),
            });
        }
        Ok(())
    }
    /// Authors the port attribute's `colorSpace` token, for example on an image's file input.
    ///
    /// # Errors
    ///
    /// See [`PrimEdit::set_attribute_color_space`].
    pub fn set_color_space(
        &self,
        edit: &mut SchemaEdit<'_>,
        name: &str,
    ) -> Result<&Self, MetadataError> {
        PrimEdit::from_path_unchecked(self.prim)
            .set_attribute_color_space(edit, &self.name, name)?;
        Ok(self)
    }

    /// Clears the port attribute's `colorSpace` opinion from the edit target.
    ///
    /// # Errors
    ///
    /// See [`PrimEdit::clear_attribute_color_space`].
    pub fn clear_color_space(&self, edit: &mut SchemaEdit<'_>) -> Result<&Self, MetadataError> {
        PrimEdit::from_path_unchecked(self.prim).clear_attribute_color_space(edit, &self.name)?;
        Ok(self)
    }

    /// Authors the input's `connectability` metadata in the edit target.
    ///
    /// OpenUSD: `UsdShadeInput::SetConnectability`.
    /// Spec: AOUSD Core §7.4 (metadata), §12.2 (metadata resolution).
    ///
    /// # Errors
    ///
    /// Returns a port error if this is an output, the input no longer exists,
    /// or the edit cannot author its metadata.
    #[doc(alias = "SetConnectability")]
    pub fn set_connectability(
        &self,
        edit: &mut SchemaEdit<'_>,
        connectability: InputConnectability,
    ) -> Result<&Self, PortError> {
        self.validate_connectability_edit(edit)?;
        let name = match connectability {
            InputConnectability::Full => "full",
            InputConnectability::InterfaceOnly => "interfaceOnly",
        };
        let token = edit.tokens().intern(name);
        edit.author_property_metadata(
            self.prim,
            &self.name,
            "connectability",
            Some(Value::Token(token).into()),
        )
        .map_err(PortError::Metadata)?;
        Ok(self)
    }

    /// Clears the input's `connectability` opinion in the edit target.
    ///
    /// A weaker opinion can then resolve. The fallback is `full`.
    ///
    /// OpenUSD: `UsdShadeInput::ClearConnectability`.
    ///
    /// # Errors
    ///
    /// Returns the same errors as [`Self::set_connectability`].
    #[doc(alias = "ClearConnectability")]
    pub fn clear_connectability(&self, edit: &mut SchemaEdit<'_>) -> Result<&Self, PortError> {
        self.validate_connectability_edit(edit)?;
        edit.author_property_metadata(self.prim, &self.name, "connectability", None)
            .map_err(PortError::Metadata)?;
        Ok(self)
    }

    fn validate_connectability_edit(&self, edit: &mut SchemaEdit<'_>) -> Result<(), PortError> {
        if PortKind::of(&self.name) == Some(PortKind::Output) {
            return Err(PortError::ExpectedInput {
                name: self.name.clone(),
            });
        }
        edit.can_edit(self.prim)
            .map_err(|error| PortError::Metadata(MetadataError::CannotEdit(error)))?;
        self.validate(edit)
    }

    /// Authors this attribute's default value. Type validation is performed by
    /// the core transaction at commit, as with generated attribute setters.
    pub fn set(&self, edit: &mut SchemaEdit<'_>, value: Value) -> Result<&Self, PortError> {
        self.validate(edit)?;
        edit.set_value(self.prim, &self.name, None, value);
        Ok(self)
    }
    /// Authors a sample in stage time, mapped through the edit target.
    pub fn set_at(
        &self,
        edit: &mut SchemaEdit<'_>,
        time: f64,
        value: Value,
    ) -> Result<&Self, PortError> {
        self.validate(edit)?;
        edit.set_value(self.prim, &self.name, Some(time), value);
        Ok(self)
    }
    /// Replaces this spec's connections with an explicit ordered source list
    /// (each a [`ConnectionSource`], or a [`PortEdit`] handle). Every
    /// source must exist already, on the stage or created in this edit; all
    /// are checked before any operations are appended. An empty list blocks
    /// weaker connections; it does not erase the authored opinion.
    ///
    /// OpenUSD: `UsdShadeConnectableAPI::SetConnectedSources`, for existing
    /// attributes. AOUSD Core §7.6.4.2.3 and §12.4 (connection list composition).
    ///
    /// # Errors
    ///
    /// Before authoring anything: this port or a source does not exist.
    pub fn set_sources(
        &self,
        edit: &mut SchemaEdit<'_>,
        sources: impl IntoIterator<Item = impl Into<ConnectionSource>>,
    ) -> Result<&Self, PortError> {
        self.validate(edit)?;
        let sources: Vec<ConnectionSource> = sources.into_iter().map(Into::into).collect();
        for source in &sources {
            Self {
                prim: source.prim,
                name: source.name.clone(),
            }
            .validate(edit)?;
        }
        let targets = sources
            .iter()
            .map(|source| {
                TargetPath::Property(PropertyPath::new(
                    source.prim,
                    edit.tokens().intern(&source.name),
                ))
            })
            .collect();
        edit.set_connection_op(self.prim, &self.name, Some(ListOp::explicit(targets)));
        Ok(self)
    }
    /// Connects `source` (a [`ConnectionSource`], or a [`PortEdit`]
    /// handle), placing it as `modification` says, and returns the source.
    /// A source attribute that does not exist yet is created with this
    /// port's type, not `custom` and with no value, as C++ creates it;
    /// an existing one keeps its own type, which is not checked against
    /// this port's.
    ///
    /// OpenUSD: `UsdShadeConnectableAPI::ConnectToSource` with a
    /// `UsdShadeConnectionSourceInfo`. AOUSD Core §7.6.4.2.3 and §12.4
    /// (connection list composition).
    ///
    /// # Errors
    ///
    /// Before authoring anything: this port or the source prim does not
    /// exist, the source's name is not a shading attribute name, or a
    /// relationship already has it.
    #[doc(alias = "ConnectToSource")]
    pub fn connect_to_source(
        &self,
        edit: &mut SchemaEdit<'_>,
        source: impl Into<ConnectionSource>,
        modification: ConnectionModification,
    ) -> Result<Self, PortError> {
        self.validate(edit)?;
        let ConnectionSource { prim, name } = source.into();
        let source = self.source_port(edit, prim, &name)?;
        let target = TargetPath::Property(PropertyPath::new(prim, edit.tokens().intern(&name)));
        match modification {
            ConnectionModification::Replace => edit.set_connection_op(
                self.prim,
                &self.name,
                Some(ListOp::explicit(alloc::vec![target])),
            ),
            ConnectionModification::Prepend => {
                edit.add_connection(self.prim, &self.name, target, ListPosition::FrontOfPrepend);
            }
            ConnectionModification::Append => {
                edit.add_connection(self.prim, &self.name, target, ListPosition::BackOfAppend);
            }
        }
        Ok(source)
    }
    /// The existing source `name` of `prim`, or one created with this port's type.
    fn source_port(
        &self,
        edit: &mut SchemaEdit<'_>,
        prim: PathId,
        name: &str,
    ) -> Result<Self, PortError> {
        if !edit.exists(prim) {
            return Err(PortError::MissingPrim(prim));
        }
        let Some(kind) = PortKind::of(name) else {
            return Err(PortError::InvalidName(name.into()));
        };
        let base = &name[kind.prefix().len()..];
        if !base.split(':').all(layerstack::ident::is_identifier) {
            return Err(PortError::InvalidName(name.into()));
        }
        if edit.attribute_type(prim, name).is_none() {
            if edit.property_kind(prim, name).is_some() {
                return Err(PortError::InvalidAttribute {
                    prim,
                    name: name.into(),
                });
            }
            let ty = edit
                .attribute_type(self.prim, &self.name)
                .expect("a validated port has a type");
            edit.create_attribute(prim, name, ty);
        }
        Ok(Self {
            prim,
            name: name.into(),
        })
    }
    /// Removes the one source `source` (a [`ConnectionSource`], or a
    /// [`PortEdit`] handle) from this port's connections: from
    /// the edit target's explicit list when it authors one, else as a
    /// deletion that also removes it from weaker layers' connections. Other
    /// sources stay connected.
    ///
    /// OpenUSD: `UsdShadeConnectableAPI::DisconnectSource` with a source
    /// attribute (`UsdAttribute::RemoveConnection`). AOUSD Core §12.4.
    ///
    /// # Errors
    ///
    /// When this port no longer exists.
    #[doc(alias = "DisconnectSource")]
    pub fn disconnect_source(
        &self,
        edit: &mut SchemaEdit<'_>,
        source: impl Into<ConnectionSource>,
    ) -> Result<&Self, PortError> {
        self.validate(edit)?;
        let source = source.into();
        let target = TargetPath::Property(PropertyPath::new(
            source.prim,
            edit.tokens().intern(&source.name),
        ));
        edit.remove_connection(self.prim, &self.name, target);
        Ok(self)
    }
    /// Disconnects all sources by authoring an explicit empty list.
    /// OpenUSD: `DisconnectSource()` with no source argument.
    pub fn disconnect_sources(&self, edit: &mut SchemaEdit<'_>) -> Result<&Self, PortError> {
        self.set_sources(edit, core::iter::empty::<ConnectionSource>())
    }
    /// Erases this spec's connection opinion, revealing weaker connections.
    /// OpenUSD: `ClearSources`; this differs from [`Self::disconnect_sources`].
    pub fn clear_sources(&self, edit: &mut SchemaEdit<'_>) -> Result<&Self, PortError> {
        self.validate(edit)?;
        edit.set_connection_op(self.prim, &self.name, None);
        Ok(self)
    }
}
impl PrimEdit {
    /// Creates a typed shading input with no authored value, or returns an
    /// existing input of the same type. Invalid names, prims, relationships and
    /// conflicting types are rejected before authoring any operation.
    pub fn create_input(
        &self,
        edit: &mut SchemaEdit<'_>,
        name: &str,
        ty: PropertyType,
    ) -> Result<PortEdit, PortError> {
        self.create_port(edit, PortKind::Input, name, ty)
    }
    /// As [`Self::create_input`], for a shading output.
    pub fn create_output(
        &self,
        edit: &mut SchemaEdit<'_>,
        name: &str,
        ty: PropertyType,
    ) -> Result<PortEdit, PortError> {
        self.create_port(edit, PortKind::Output, name, ty)
    }
    fn create_port(
        &self,
        edit: &mut SchemaEdit<'_>,
        kind: PortKind,
        name: &str,
        ty: PropertyType,
    ) -> Result<PortEdit, PortError> {
        if !edit.exists(self.path()) {
            return Err(PortError::MissingPrim(self.path()));
        }
        if !name.split(':').all(layerstack::ident::is_identifier) {
            return Err(PortError::InvalidName(name.into()));
        }
        let name = format!("{}{name}", kind.prefix());
        if let Some(existing) = edit.attribute_type(self.path(), &name) {
            if existing.type_name() != ty.type_name() || existing.is_array() != ty.is_array() {
                return Err(PortError::TypeMismatch { name });
            }
        } else if edit.property_kind(self.path(), &name).is_some() {
            return Err(PortError::InvalidAttribute {
                prim: self.path(),
                name,
            });
        } else {
            edit.create_attribute(self.path(), &name, ty);
        }
        Ok(PortEdit {
            prim: self.path(),
            name,
        })
    }
}

#[cfg(test)]
mod tests {
    use alloc::sync::Arc;

    use layerstack::{
        EditTarget, InMemoryStore, Layer, LayerId, LiveStage, StageOptions, SublayerEntry,
    };

    use super::*;
    use crate::shading::ConnectionIssue;

    #[test]
    fn input_connectability_authors_and_clears_local_opinions() {
        let root = LayerId(1);
        let weak = LayerId(2);
        let mut store = InMemoryStore::default();
        let mut root_layer = Layer::new(root);
        root_layer.sublayers_mut().push(SublayerEntry::new(weak));
        store.insert_layer(root_layer);
        store.insert_layer(Layer::new(weak));
        let options = StageOptions {
            schemas: Some(Arc::new(crate::openusd(store.tokens()))),
            ..StageOptions::default()
        };
        let mut live = LiveStage::compose(&mut store, root, options);
        let material_path = store.path("/Material");
        let prim_path = store.path("/Material/Shader");
        let texture_path = store.path("/Material/Texture");
        let ty = PropertyType::parse("float").unwrap();
        let mut edit =
            SchemaEdit::new(live.stage(), &mut store, EditTarget::for_layer(weak)).unwrap();
        edit.define_prim(material_path, "Material").unwrap();
        let prim = edit.define_prim(prim_path, "Shader").unwrap();
        let texture = edit.define_prim(texture_path, "Shader").unwrap();
        let input = prim.create_input(&mut edit, "weight", ty.clone()).unwrap();
        let output = texture.create_output(&mut edit, "result", ty).unwrap();
        input
            .set_connectability(&mut edit, InputConnectability::InterfaceOnly)
            .unwrap();
        let transaction = edit.finish();
        live.apply(&mut store, &transaction).unwrap();

        let destination = store.property_path("/Material/Shader.inputs:weight");
        let source = store.property_path("/Material/Texture.outputs:result");
        let read = |live: &LiveStage, store: &InMemoryStore| {
            Scene::new(live.stage(), store)
                .validate_shading_connection(destination, source)
                .map_err(|error| error.issue)
        };
        assert_eq!(read(&live, &store), Err(ConnectionIssue::InterfaceOnly));

        let mut edit =
            SchemaEdit::new(live.stage(), &mut store, EditTarget::for_layer(root)).unwrap();
        assert!(matches!(
            output.set_connectability(&mut edit, InputConnectability::Full),
            Err(PortError::ExpectedInput { .. })
        ));
        assert!(matches!(
            output.clear_connectability(&mut edit),
            Err(PortError::ExpectedInput { .. })
        ));
        assert!(edit.finish().is_empty());

        let mut edit =
            SchemaEdit::new(live.stage(), &mut store, EditTarget::for_layer(root)).unwrap();
        input
            .set_connectability(&mut edit, InputConnectability::Full)
            .unwrap();
        let transaction = edit.finish();
        live.apply(&mut store, &transaction).unwrap();
        assert_eq!(read(&live, &store), Ok(()));

        let mut edit =
            SchemaEdit::new(live.stage(), &mut store, EditTarget::for_layer(root)).unwrap();
        input.clear_connectability(&mut edit).unwrap();
        let transaction = edit.finish();
        live.apply(&mut store, &transaction).unwrap();
        assert_eq!(read(&live, &store), Err(ConnectionIssue::InterfaceOnly));

        let mut edit =
            SchemaEdit::new(live.stage(), &mut store, EditTarget::for_layer(weak)).unwrap();
        let token = edit.tokens().intern("unknown");
        prim.write_property_metadata(
            &mut edit,
            input.name(),
            "connectability",
            Value::Token(token),
        )
        .unwrap();
        let transaction = edit.finish();
        live.apply(&mut store, &transaction).unwrap();
        assert_eq!(
            read(&live, &store),
            Err(ConnectionIssue::UnknownConnectability)
        );

        let mut edit =
            SchemaEdit::new(live.stage(), &mut store, EditTarget::for_layer(weak)).unwrap();
        input.clear_connectability(&mut edit).unwrap();
        let transaction = edit.finish();
        live.apply(&mut store, &transaction).unwrap();
        assert_eq!(read(&live, &store), Ok(()));
    }
}
