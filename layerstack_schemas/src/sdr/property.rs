// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! A shader node's inputs and outputs.
//!
//! OpenUSD: `SdrShaderProperty` (`pxr/usd/sdr/shaderProperty.cpp`).

use super::metadata::{Normalize, SdrMetadata, normalize, split_list, stoi, truthy};
use alloc::{sync::Arc, vec::Vec};
use core::mem::discriminant;
use layerstack::{PropertyType, TokenInterner, Value};

/// The Sdr type of a shader property: the type a shading language or
/// node format declares, which [`ShaderProperty::sdf_type`] maps to a USD
/// value type.
///
/// OpenUSD: `SdrPropertyTypes` (`pxr/usd/sdr/shaderProperty.h`). A parser
/// may declare a type outside that set, such as a `MaterialX` closure
/// type (`BSDF`) or a USD type name (`bool`); that is
/// [`Self::Other`].
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum ShaderPropertyType {
    /// `int`.
    Int,
    /// `string`.
    String,
    /// `float`.
    Float,
    /// `color`: three floats.
    Color,
    /// `color4`: four floats.
    Color4,
    /// `point`: three floats.
    Point,
    /// `normal`: three floats.
    Normal,
    /// `vector`: three floats.
    Vector,
    /// `matrix`: a 4×4 matrix.
    Matrix,
    /// `struct`.
    Struct,
    /// `terminal`: a material terminal, such as a surface output.
    Terminal,
    /// `vstruct`: a virtual struct of member properties.
    Vstruct,
    /// `unknown`: a type the parser could not map.
    Unknown,
    /// Any other type name.
    Other(Arc<str>),
}

impl ShaderPropertyType {
    /// The type named `name`.
    #[must_use]
    pub fn parse(name: &str) -> Self {
        match name {
            "int" => Self::Int,
            "string" => Self::String,
            "float" => Self::Float,
            "color" => Self::Color,
            "color4" => Self::Color4,
            "point" => Self::Point,
            "normal" => Self::Normal,
            "vector" => Self::Vector,
            "matrix" => Self::Matrix,
            "struct" => Self::Struct,
            "terminal" => Self::Terminal,
            "vstruct" => Self::Vstruct,
            "unknown" => Self::Unknown,
            other => Self::Other(Arc::from(other)),
        }
    }

    /// The type's name.
    #[must_use]
    pub fn as_str(&self) -> &str {
        match self {
            Self::Int => "int",
            Self::String => "string",
            Self::Float => "float",
            Self::Color => "color",
            Self::Color4 => "color4",
            Self::Point => "point",
            Self::Normal => "normal",
            Self::Vector => "vector",
            Self::Matrix => "matrix",
            Self::Struct => "struct",
            Self::Terminal => "terminal",
            Self::Vstruct => "vstruct",
            Self::Unknown => "unknown",
            Self::Other(name) => name,
        }
    }

    /// Whether it is one of the three-float types.
    fn is_float3(&self) -> bool {
        matches!(
            self,
            Self::Color | Self::Point | Self::Normal | Self::Vector
        )
    }
}

impl core::fmt::Display for ShaderPropertyType {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The USD value type a shader property is authored with, and whether the
/// mapping from its Sdr type is exact.
///
/// Two indicators are equal when their USD and Sdr types are, whether or
/// not either maps exactly, as OpenUSD compares them: a terminal maps to
/// `token` in both USD encodings, without an exact mapping in encoding 0
/// and with one in encoding 1, and the two are equal.
///
/// OpenUSD: `SdrSdfTypeIndicator` (`pxr/usd/sdr/sdfTypeIndicator.h`,
/// `operator==` in `sdfTypeIndicator.cpp`).
#[derive(Clone, Debug)]
pub struct SdfTypeIndicator {
    sdf_type: PropertyType,
    sdr_type: ShaderPropertyType,
    has_sdf_type: bool,
}

impl PartialEq for SdfTypeIndicator {
    fn eq(&self, other: &Self) -> bool {
        self.sdf_type == other.sdf_type && self.sdr_type == other.sdr_type
    }
}

impl SdfTypeIndicator {
    /// The USD value type: `token` when no type maps exactly.
    #[must_use]
    pub fn sdf_type(&self) -> &PropertyType {
        &self.sdf_type
    }

    /// The Sdr type it maps from.
    #[must_use]
    pub fn sdr_type(&self) -> &ShaderPropertyType {
        &self.sdr_type
    }

    /// Whether [`Self::sdf_type`] is a mapping of the Sdr type rather than
    /// the `token` stand-in for a type with none.
    #[must_use]
    pub fn has_sdf_type(&self) -> bool {
        self.has_sdf_type
    }
}

/// The named property metadata keys.
///
/// OpenUSD: `SdrPropertyMetadata` (`pxr/usd/sdr/shaderPropertyMetadata.h`).
pub mod keys {
    /// `label`: the name to show users.
    pub const LABEL: &str = "label";
    /// `help`: a description.
    pub const HELP: &str = "help";
    /// `page`: the group to show the property in; `:` separates nested pages.
    pub const PAGE: &str = "page";
    /// `renderType`: a renderer-specific type, `terminal <kind>` for a terminal.
    pub const RENDER_TYPE: &str = "renderType";
    /// `role`: `none` turns a color, point, normal or vector into floats.
    pub const ROLE: &str = "role";
    /// `widget`: the control to edit the property with.
    pub const WIDGET: &str = "widget";
    /// `hints`.
    pub const HINTS: &str = "hints";
    /// `options`: `a|b|c` or `label:value|…`.
    pub const OPTIONS: &str = "options";
    /// `isDynamicArray`: an array of any size.
    pub const IS_DYNAMIC_ARRAY: &str = "isDynamicArray";
    /// `tupleSize`: the size of the tuples an array holds.
    pub const TUPLE_SIZE: &str = "tupleSize";
    /// `connectable`: whether an input accepts connections.
    pub const CONNECTABLE: &str = "connectable";
    /// `tag`: `vstruct` makes the property a virtual struct.
    pub const TAG: &str = "tag";
    /// `shownIf`: an expression of other properties under which to show it.
    pub const SHOWN_IF: &str = "shownIf";
    /// `validConnectionTypes`: `|`-separated types it may connect to.
    pub const VALID_CONNECTION_TYPES: &str = "validConnectionTypes";
    /// `vstructMemberOf`: the virtual struct it is a member of.
    pub const VSTRUCT_MEMBER_OF: &str = "vstructMemberOf";
    /// `vstructMemberName`: its name within the virtual struct.
    pub const VSTRUCT_MEMBER_NAME: &str = "vstructMemberName";
    /// `vstructConditionalExpr`: when the virtual struct member applies.
    pub const VSTRUCT_CONDITIONAL_EXPR: &str = "vstructConditionalExpr";
    /// `__SDR__isAssetIdentifier`: its value names an asset.
    pub const IS_ASSET_IDENTIFIER: &str = "__SDR__isAssetIdentifier";
    /// `__SDR__implementationName`: its name in the implementation.
    pub const IMPLEMENTATION_NAME: &str = "__SDR__implementationName";
    /// `sdrUsdDefinitionType`: the USD value type it was declared with.
    pub const SDR_USD_DEFINITION_TYPE: &str = "sdrUsdDefinitionType";
    /// `__SDR__defaultinput`: the input whose value stands in for a disabled node.
    pub const DEFAULT_INPUT: &str = "__SDR__defaultinput";
    /// `__SDR__target`: the target (renderer or language) it applies to.
    pub const TARGET: &str = "__SDR__target";
    /// `__SDR__colorspace`: the color space of its value.
    pub const COLORSPACE: &str = "__SDR__colorspace";

    /// Every named key, as `SdrPropertyMetadata->allTokens` lists them.
    pub const ALL: &[&str] = &[
        LABEL,
        HELP,
        PAGE,
        RENDER_TYPE,
        ROLE,
        WIDGET,
        HINTS,
        OPTIONS,
        IS_DYNAMIC_ARRAY,
        TUPLE_SIZE,
        CONNECTABLE,
        TAG,
        SHOWN_IF,
        VALID_CONNECTION_TYPES,
        VSTRUCT_MEMBER_OF,
        VSTRUCT_MEMBER_NAME,
        VSTRUCT_CONDITIONAL_EXPR,
        IS_ASSET_IDENTIFIER,
        IMPLEMENTATION_NAME,
        SDR_USD_DEFINITION_TYPE,
        DEFAULT_INPUT,
        TARGET,
        COLORSPACE,
    ];
}

/// An option of a property: a value to choose, or a label and the value it
/// stands for. A plain option's value is empty.
///
/// OpenUSD: `SdrOption`, a `(TfToken, TfToken)` pair.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SdrOption {
    /// The option, or its label when [`Self::value`] is not empty.
    pub name: Arc<str>,
    /// The value it stands for; empty for a plain option.
    pub value: Arc<str>,
}

impl SdrOption {
    /// Options from `text`, `a|b` or `label:value|…`, as
    /// `ShaderMetadataHelpers::OptionVecVal` reads them: each item split at
    /// its first `:`.
    #[must_use]
    pub fn parse_list(text: &str) -> Vec<Self> {
        split_list(text)
            .into_iter()
            .map(|item| match item.split_once(':') {
                Some((name, value)) => Self {
                    name: Arc::from(name),
                    value: Arc::from(value),
                },
                None => Self {
                    name: item,
                    value: Arc::from(""),
                },
            })
            .collect()
    }
}

/// A shader property as a parser declares it, before its node
/// post-processes it into a [`ShaderProperty`]; pass it to
/// [`ShaderNode::new`](super::ShaderNode::new).
///
/// OpenUSD: the arguments of the `SdrShaderProperty` constructor.
#[derive(Clone, Debug, PartialEq)]
pub struct ShaderPropertyDef {
    name: Arc<str>,
    ty: ShaderPropertyType,
    default: Option<Value>,
    is_output: bool,
    array_size: usize,
    metadata: SdrMetadata,
    hints: SdrMetadata,
    options: Vec<SdrOption>,
    /// Whether a text default stands for tokens: given as
    /// [`DefaultValue::Token`] or [`DefaultValue::Tokens`].
    token_default: bool,
}

/// A property's default as a parser hands it over ([`ShaderPropertyDef::with_default`]):
/// a value, or text that stands for tokens.
///
/// OpenUSD's default is a `VtValue`, which tells a `TfToken` (or a
/// `VtTokenArray`) from a `std::string`: `_ConformSdfTypeDefaultValue`
/// keeps a token default for a `token` USD type as it is, and casts a
/// string one. A definition here is independent of any token interner, so
/// it holds a token as its text, and the variant says it is one.
#[derive(Clone, Debug, PartialEq)]
pub enum DefaultValue {
    /// A value; text is a string (`std::string`). A [`Value::Token`] is
    /// not resolved without its interner: give its text as
    /// [`Self::Token`].
    Value(Value),
    /// A token (`TfToken`), as its text.
    Token(Arc<str>),
    /// A token array (`VtTokenArray`), as its texts.
    Tokens(Vec<Arc<str>>),
}

impl From<Value> for DefaultValue {
    fn from(value: Value) -> Self {
        Self::Value(value)
    }
}

impl ShaderPropertyDef {
    /// An input named `name` of type `ty`, with no default, metadata,
    /// hints or options.
    #[must_use]
    pub fn input(name: impl Into<Arc<str>>, ty: ShaderPropertyType) -> Self {
        Self::new(name.into(), ty, false)
    }

    /// An output named `name` of type `ty`.
    #[must_use]
    pub fn output(name: impl Into<Arc<str>>, ty: ShaderPropertyType) -> Self {
        Self::new(name.into(), ty, true)
    }

    fn new(name: Arc<str>, ty: ShaderPropertyType, is_output: bool) -> Self {
        Self {
            name,
            ty,
            default: None,
            is_output,
            array_size: 0,
            metadata: SdrMetadata::new(),
            hints: SdrMetadata::new(),
            options: Vec::new(),
            token_default: false,
        }
    }

    /// With the default value `value`, in the property's Sdr type: a
    /// [`Value`], or tokens ([`DefaultValue`]), which the property holds
    /// as [`Value::String`] text.
    #[must_use]
    pub fn with_default(mut self, value: impl Into<DefaultValue>) -> Self {
        let text = |text: Arc<str>| Value::String(text);
        let (value, tokens) = match value.into() {
            DefaultValue::Value(value) => (value, false),
            DefaultValue::Token(token) => (text(token), true),
            DefaultValue::Tokens(tokens) => (
                Value::array_with_element(
                    tokens.into_iter().map(text).collect(),
                    Some(&text(Arc::from(""))),
                ),
                true,
            ),
        };
        self.default = Some(value);
        self.token_default = tokens;
        self
    }

    /// With the fixed array size `size` (0 for no fixed size).
    #[must_use]
    pub fn with_array_size(mut self, size: usize) -> Self {
        self.array_size = size;
        self
    }

    /// With the metadata `metadata`, in its legacy text form.
    #[must_use]
    pub fn with_metadata(mut self, metadata: SdrMetadata) -> Self {
        self.metadata = metadata;
        self
    }

    /// With the hints `hints`.
    #[must_use]
    pub fn with_hints(mut self, hints: SdrMetadata) -> Self {
        self.hints = hints;
        self
    }

    /// With the options `options`.
    #[must_use]
    pub fn with_options(mut self, options: Vec<SdrOption>) -> Self {
        self.options = options;
        self
    }

    /// The property's name.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Whether it is an output.
    #[must_use]
    pub fn is_output(&self) -> bool {
        self.is_output
    }
}

/// The USD encoding OpenUSD 26.11 maps Sdr types with unless a node's
/// `sdrUsdEncodingVersion` says otherwise.
const CURRENT_ENCODING: i32 = 1;

/// One input or output of a [`ShaderNode`](super::ShaderNode): its type,
/// default, and the metadata editors and validators read.
///
/// Built by [`ShaderNode::new`](super::ShaderNode::new) from a
/// [`ShaderPropertyDef`], which applies the derivations OpenUSD's
/// `SdrShaderProperty` constructor and `SdrShaderNode::_PostProcessProperties`
/// make:
///
/// - a `role` of `none` turns `color`, `point`, `normal` and `vector` into
///   three floats and `color4` into four;
/// - an output is always connectable; an input is unless its `connectable`
///   metadata is false;
/// - the widget is `default` when none is given (the metadata map is not
///   changed);
/// - a property its node names as a virtual struct becomes a `vstruct` with
///   its USD type's zero as default;
/// - the default is conformed to the Sdr type (a float array of the fixed
///   size becomes a vector) and, separately, to the USD type
///   ([`Self::sdf_default_value`]).
///
/// Not derived: a `shownIf` expression from Katana-style `conditionalVis*`
/// metadata, which OpenUSD synthesizes for the Args format
/// (`ShaderMetadataHelpers::ComputeShownIfFromMetadata`); an authored
/// `shownIf` is kept.
///
/// Two properties are equal when every part is, their defaults compared by
/// representation ([`Value::same_representation`]): an unchanged `NaN` is
/// equal and `-0.0` differs from `0.0`, so a registry reloading a
/// definition sees exactly which defaults changed.
#[derive(Clone, Debug)]
pub struct ShaderProperty {
    name: Arc<str>,
    ty: ShaderPropertyType,
    default: Option<Value>,
    sdf_default: Option<Value>,
    is_output: bool,
    array_size: usize,
    tuple_size: i32,
    is_dynamic_array: bool,
    is_connectable: bool,
    metadata: SdrMetadata,
    hints: SdrMetadata,
    options: Vec<SdrOption>,
    usd_encoding_version: i32,
    token_default: bool,
}

impl PartialEq for ShaderProperty {
    fn eq(&self, other: &Self) -> bool {
        let same = |a: &Option<Value>, b: &Option<Value>| match (a, b) {
            (Some(a), Some(b)) => a.same_representation(b),
            (a, b) => a.is_none() && b.is_none(),
        };
        let Self {
            name,
            ty,
            default,
            sdf_default,
            is_output,
            array_size,
            tuple_size,
            is_dynamic_array,
            is_connectable,
            metadata,
            hints,
            options,
            usd_encoding_version,
            token_default,
        } = self;
        *name == other.name
            && *ty == other.ty
            && same(default, &other.default)
            && same(sdf_default, &other.sdf_default)
            && *is_output == other.is_output
            && *array_size == other.array_size
            && *tuple_size == other.tuple_size
            && *is_dynamic_array == other.is_dynamic_array
            && *is_connectable == other.is_connectable
            && *metadata == other.metadata
            && *hints == other.hints
            && *options == other.options
            && *usd_encoding_version == other.usd_encoding_version
            && *token_default == other.token_default
    }
}

impl ShaderProperty {
    /// The property as its constructor derives it, before its node
    /// post-processes it.
    pub(super) fn from_def(def: ShaderPropertyDef) -> Self {
        let ShaderPropertyDef {
            name,
            ty,
            default,
            is_output,
            array_size,
            mut metadata,
            hints,
            options,
            token_default,
        } = def;
        normalize(&mut metadata, |key| match key {
            keys::IS_DYNAMIC_ARRAY
            | keys::CONNECTABLE
            | keys::IS_ASSET_IDENTIFIER
            | keys::DEFAULT_INPUT => Some(Normalize::Flag),
            keys::TUPLE_SIZE => Some(Normalize::Int { fallback: 0 }),
            _ => None,
        });
        // `_ConvertSdrPropertyTypeAndArraySize`: the only role
        // `SdrPropertyRole` lists is `none`.
        let (ty, array_size) = match (metadata.get(keys::ROLE), &ty) {
            (Some("none"), ty) if ty.is_float3() => (ShaderPropertyType::Float, 3),
            (Some("none"), ShaderPropertyType::Color4) => (ShaderPropertyType::Float, 4),
            _ => (ty, array_size),
        };
        let flag = |key| metadata.get(key).is_some_and(truthy);
        let is_connectable = is_output || metadata.get(keys::CONNECTABLE).is_none_or(truthy);
        Self {
            tuple_size: metadata.get(keys::TUPLE_SIZE).and_then(stoi).unwrap_or(0),
            is_dynamic_array: flag(keys::IS_DYNAMIC_ARRAY),
            is_connectable,
            name,
            ty,
            default,
            sdf_default: None,
            is_output,
            array_size,
            metadata,
            hints,
            options,
            usd_encoding_version: CURRENT_ENCODING,
            token_default,
        }
    }

    /// Sets the USD encoding the node's `sdrUsdEncodingVersion` names.
    pub(super) fn set_usd_encoding_version(&mut self, version: i32) {
        self.usd_encoding_version = version;
    }

    /// Makes the property a virtual struct, with its USD type's zero as its
    /// default (`SdrShaderProperty::_ConvertToVStruct`).
    pub(super) fn convert_to_vstruct(&mut self) {
        self.ty = ShaderPropertyType::Vstruct;
        self.default = Some(zero_of(self.sdf_type().sdf_type()));
    }

    /// Conforms the defaults once the node settles the type
    /// (`SdrShaderProperty::_FinalizeProperty`).
    pub(super) fn finalize(&mut self) {
        self.sdf_default = self
            .default
            .as_ref()
            .map(|default| self.conform_sdf_default(default));
        if let Some(default) = self.default.take() {
            self.default = Some(self.conform_sdr_default(default));
        }
    }

    /// The property's name.
    ///
    /// OpenUSD: `SdrShaderProperty::GetName`.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The Sdr type, after a `role` of `none` turned a color, point, normal
    /// or vector into floats.
    ///
    /// OpenUSD: `SdrShaderProperty::GetType`.
    #[must_use]
    pub fn ty(&self) -> &ShaderPropertyType {
        &self.ty
    }

    /// The default value in the Sdr type, as the parser gave it (a fixed
    /// size float array becomes a vector); `None` for an output or an input
    /// without one. A token is held as [`Value::String`].
    ///
    /// OpenUSD: `SdrShaderProperty::GetDefaultValue`.
    #[must_use]
    pub fn default_value(&self) -> Option<&Value> {
        self.default.as_ref()
    }

    /// Whether `other` has the same defaults, as OpenUSD's
    /// `SdrShaderNode::CheckPropertyCompliance` compares two nodes' inputs
    /// of one name: the default as given (a token and a string of the same
    /// text differ, as `VtValue`s of different types do) and the default
    /// in the USD type, each of the same type and value.
    pub(crate) fn same_defaults(&self, other: &Self) -> bool {
        let same = |a: &Option<Value>, b: &Option<Value>| match (a, b) {
            (Some(a), Some(b)) => a.same_representation(b),
            (a, b) => a.is_none() && b.is_none(),
        };
        same(&self.default, &other.default)
            && (self.default.is_none() || self.token_default == other.token_default)
            && same(&self.sdf_default, &other.sdf_default)
    }

    /// The default value in the USD type [`Self::sdf_type`] names, ready to
    /// author: a `token` value (or `token[]`) is interned in `tokens`, the
    /// interner of the store it will be written to.
    ///
    /// A default that does not hold the USD type is cast to it when the
    /// property was declared with a USD type (`sdrUsdDefinitionType`:
    /// numbers to numbers, text to tokens), a text asset identifier becomes
    /// an asset, a fixed-size number array a vector; anything else gives
    /// the USD type's zero.
    ///
    /// OpenUSD: `SdrShaderProperty::GetDefaultValueAsSdfType`
    /// (`_ConformSdfTypeDefaultValue`).
    #[must_use]
    pub fn sdf_default_value(&self, tokens: &TokenInterner) -> Option<Value> {
        let value = self.sdf_default.as_ref()?;
        let sdf_type = self.sdf_type();
        Some(if sdf_type.sdf_type().type_name() == "token" {
            match value {
                Value::String(text) => Value::Token(tokens.intern(&**text)),
                other => other.clone(),
            }
        } else if sdf_type.sdf_type().type_name() == "token[]" {
            match value.array_ref() {
                Some(array) => Value::array_with_element(
                    array
                        .iter()
                        .map(|item| match &*item {
                            Value::String(text) => Value::Token(tokens.intern(&**text)),
                            other => other.clone(),
                        })
                        .collect(),
                    Some(&Value::Token(tokens.intern(""))),
                ),
                None => value.clone(),
            }
        } else {
            value.clone()
        })
    }

    /// [`Self::sdf_default_value`] without interning: a token is held as
    /// [`Value::String`].
    #[must_use]
    pub fn sdf_default_text(&self) -> Option<&Value> {
        self.sdf_default.as_ref()
    }

    /// Whether it is an output.
    ///
    /// OpenUSD: `SdrShaderProperty::IsOutput`.
    #[must_use]
    pub fn is_output(&self) -> bool {
        self.is_output
    }

    /// Whether it is an array: of a fixed size, or dynamic.
    ///
    /// OpenUSD: `SdrShaderProperty::IsArray`.
    #[must_use]
    pub fn is_array(&self) -> bool {
        self.array_size > 0 || self.is_dynamic_array
    }

    /// Whether it is an array of any size (`isDynamicArray`).
    ///
    /// OpenUSD: `SdrShaderProperty::IsDynamicArray`.
    #[must_use]
    pub fn is_dynamic_array(&self) -> bool {
        self.is_dynamic_array
    }

    /// The fixed array size; 0 for none.
    ///
    /// OpenUSD: `SdrShaderProperty::GetArraySize`.
    #[must_use]
    pub fn array_size(&self) -> usize {
        self.array_size
    }

    /// The size of the tuples an array holds (`tupleSize`); 0 when not given.
    ///
    /// OpenUSD: `SdrShaderProperty::GetTupleSize`.
    #[must_use]
    pub fn tuple_size(&self) -> i32 {
        self.tuple_size
    }

    /// The metadata, in its legacy text form, as the parser gave it.
    ///
    /// OpenUSD: `SdrShaderProperty::GetMetadata`.
    #[must_use]
    pub fn metadata(&self) -> &SdrMetadata {
        &self.metadata
    }

    fn text(&self, key: &str) -> &str {
        self.metadata.get(key).unwrap_or_default()
    }

    /// The name to show users (`label`); empty when not given.
    ///
    /// OpenUSD: `SdrShaderProperty::GetLabel`.
    #[must_use]
    pub fn label(&self) -> &str {
        self.text(keys::LABEL)
    }

    /// The description (`help`); empty when not given.
    ///
    /// OpenUSD: `SdrShaderProperty::GetHelp`.
    #[must_use]
    pub fn help(&self) -> &str {
        self.text(keys::HELP)
    }

    /// The page to show it on (`page`, `:` separating nested pages); empty
    /// when not given.
    ///
    /// OpenUSD: `SdrShaderProperty::GetPage`.
    #[must_use]
    pub fn page(&self) -> &str {
        self.text(keys::PAGE)
    }

    /// The control to edit it with (`widget`): `default` when not given.
    ///
    /// OpenUSD: `SdrShaderProperty::GetWidget`.
    #[must_use]
    pub fn widget(&self) -> &str {
        self.metadata.get(keys::WIDGET).unwrap_or("default")
    }

    /// The hints, such as `uimin` and `uisoftmax`, that are not named
    /// metadata.
    ///
    /// OpenUSD: `SdrShaderProperty::GetHints`.
    #[must_use]
    pub fn hints(&self) -> &SdrMetadata {
        &self.hints
    }

    /// The values to choose from, in order.
    ///
    /// OpenUSD: `SdrShaderProperty::GetOptions`.
    #[must_use]
    pub fn options(&self) -> &[SdrOption] {
        &self.options
    }

    /// Its name in the implementation (`__SDR__implementationName`), else
    /// its name.
    ///
    /// OpenUSD: `SdrShaderProperty::GetImplementationName`.
    #[must_use]
    pub fn implementation_name(&self) -> &str {
        self.metadata
            .get(keys::IMPLEMENTATION_NAME)
            .unwrap_or(&self.name)
    }

    /// The expression under which to show it (`shownIf`); empty when not
    /// given.
    ///
    /// OpenUSD: `SdrShaderProperty::GetShownIf`.
    #[must_use]
    pub fn shown_if(&self) -> &str {
        self.text(keys::SHOWN_IF)
    }

    /// The virtual struct it is a member of; empty when none.
    ///
    /// OpenUSD: `SdrShaderProperty::GetVStructMemberOf`.
    #[must_use]
    pub fn vstruct_member_of(&self) -> &str {
        self.text(keys::VSTRUCT_MEMBER_OF)
    }

    /// Its name within its virtual struct; empty when none.
    ///
    /// OpenUSD: `SdrShaderProperty::GetVStructMemberName`.
    #[must_use]
    pub fn vstruct_member_name(&self) -> &str {
        self.text(keys::VSTRUCT_MEMBER_NAME)
    }

    /// When it applies as a member of its virtual struct; empty when not given.
    ///
    /// OpenUSD: `SdrShaderProperty::GetVStructConditionalExpr`.
    #[must_use]
    pub fn vstruct_conditional_expr(&self) -> &str {
        self.text(keys::VSTRUCT_CONDITIONAL_EXPR)
    }

    /// Whether it is a member of a virtual struct (`vstructMemberName` given).
    ///
    /// OpenUSD: `SdrShaderProperty::IsVStructMember`.
    #[must_use]
    pub fn is_vstruct_member(&self) -> bool {
        self.metadata.contains(keys::VSTRUCT_MEMBER_NAME)
    }

    /// Whether it is a virtual struct.
    ///
    /// OpenUSD: `SdrShaderProperty::IsVStruct`.
    #[must_use]
    pub fn is_vstruct(&self) -> bool {
        self.ty == ShaderPropertyType::Vstruct
    }

    /// Whether it accepts connections: always for an output.
    ///
    /// OpenUSD: `SdrShaderProperty::IsConnectable`.
    #[must_use]
    pub fn is_connectable(&self) -> bool {
        self.is_connectable
    }

    /// The types it may connect to (`validConnectionTypes`), as metadata:
    /// [`Self::can_connect_to`] does not read them.
    ///
    /// OpenUSD: `SdrShaderProperty::GetValidConnectionTypes`.
    #[must_use]
    pub fn valid_connection_types(&self) -> Vec<Arc<str>> {
        self.metadata.list(keys::VALID_CONNECTION_TYPES)
    }

    /// Whether its value names an asset, such as a texture file.
    ///
    /// OpenUSD: `SdrShaderProperty::IsAssetIdentifier`.
    #[must_use]
    pub fn is_asset_identifier(&self) -> bool {
        self.flag(keys::IS_ASSET_IDENTIFIER)
    }

    /// Whether it is its node's default input: the input whose value stands
    /// in for the node's output when the node is disabled.
    ///
    /// OpenUSD: `SdrShaderProperty::IsDefaultInput`.
    #[must_use]
    pub fn is_default_input(&self) -> bool {
        self.flag(keys::DEFAULT_INPUT)
    }

    fn flag(&self, key: &str) -> bool {
        self.metadata.get(key).is_some_and(truthy)
    }

    /// The USD value type it is authored with, as OpenUSD 26.11 maps Sdr
    /// types (USD encoding 1):
    ///
    /// - the declared USD type (`sdrUsdDefinitionType`) when given and known,
    ///   by its name or an alias (`Matrix4d`, `ColorFloat`);
    /// - `asset` (or `asset[]`) for an asset identifier;
    /// - `token` (or `token[]`) for a terminal, struct or virtual struct;
    /// - `int2`…`int4` and `float2`…`float4` for an int or float of fixed
    ///   size 2 to 4;
    /// - `int`, `string`, `float`, `color3f`, `color4f`, `point3f`,
    ///   `normal3f`, `vector3f`, `matrix4d` or their arrays for the
    ///   matching type;
    /// - otherwise `token`, with [`SdfTypeIndicator::has_sdf_type`] false.
    ///
    /// A node whose `sdrUsdEncodingVersion` is 0 uses the original Pixar
    /// mapping (strings for assets, floats for virtual structs), and any
    /// other version `token` without a mapping.
    ///
    /// OpenUSD: `SdrShaderProperty::GetTypeAsSdfType`.
    #[must_use]
    pub fn sdf_type(&self) -> SdfTypeIndicator {
        sdf_type_of(
            &self.ty,
            self.array_size,
            &self.metadata,
            self.is_dynamic_array,
            self.usd_encoding_version,
        )
    }

    /// Whether this property's type can connect to `other`'s: an input to
    /// an output of the same type and array size (or a dynamic array input
    /// to a scalar output), or between three-float (or four-float) types,
    /// or a float input to a virtual struct output.
    ///
    /// Only the types are compared, as OpenUSD compares them: whether the
    /// input accepts connections at all ([`Self::is_connectable`]) and its
    /// [`Self::valid_connection_types`] are for the caller to check.
    ///
    /// OpenUSD: `SdrShaderProperty::CanConnectTo`.
    #[must_use]
    pub fn can_connect_to(&self, other: &Self) -> bool {
        if self.is_output == other.is_output {
            return false;
        }
        let (input, output) = if self.is_output {
            (other, self)
        } else {
            (self, other)
        };
        if input.ty == output.ty && input.array_size == output.array_size {
            return true;
        }
        if input.ty == output.ty && !output.is_array() && input.is_dynamic_array {
            return true;
        }
        let encoding = self.usd_encoding_version;
        let sdf = |property: &Self| {
            sdf_type_of(
                &property.ty,
                property.array_size,
                &property.metadata,
                property.is_dynamic_array,
                encoding,
            )
            .sdf_type
        };
        let (input_sdf, output_sdf) = (sdf(input), sdf(output));
        let (input_sdf, output_sdf) = (input_sdf.type_name(), output_sdf.type_name());
        let float3 = |ty: &ShaderPropertyType, sdf: &str| ty.is_float3() || sdf == "float3";
        if float3(&input.ty, input_sdf) && float3(&output.ty, output_sdf) {
            return true;
        }
        let float4 = |ty: &ShaderPropertyType, sdf: &str| {
            *ty == ShaderPropertyType::Color4 || sdf == "float4"
        };
        if float4(&input.ty, input_sdf) && float4(&output.ty, output_sdf) {
            return true;
        }
        output.ty == ShaderPropertyType::Vstruct && input.ty == ShaderPropertyType::Float
    }

    /// `_ConformSdrDefaultValue`: a float array of the fixed size 2 to 4
    /// becomes a vector; any other mismatch is left as it is (OpenUSD only
    /// reports it to its debug output).
    fn conform_sdr_default(&self, value: Value) -> Value {
        if self.ty == ShaderPropertyType::Float
            && self.is_array()
            && let Some(vector) = float_vector(&value, self.array_size)
        {
            return vector;
        }
        value
    }

    /// `_ConformSdfTypeDefaultValue`.
    fn conform_sdf_default(&self, value: &Value) -> Value {
        let indicator = self.sdf_type();
        let sdf_type = indicator.sdf_type();
        if holds(value, sdf_type) || (self.token_default && holds_tokens(value, sdf_type)) {
            return value.clone();
        }
        if self.metadata.contains(keys::SDR_USD_DEFINITION_TYPE)
            && let Some(cast) = cast(value, sdf_type)
        {
            return cast;
        }
        let is_array = self.is_array();
        if self.ty == ShaderPropertyType::String && self.is_asset_identifier() {
            if is_array {
                let items = value.array_ref().map_or_else(Vec::new, |array| {
                    array
                        .iter()
                        .map(|item| match &*item {
                            Value::String(text) => Value::Asset(text.clone()),
                            _ => Value::Asset(Arc::from("")),
                        })
                        .collect()
                });
                return Value::Array(items);
            }
            return Value::Asset(match value {
                Value::String(text) => text.clone(),
                _ => Arc::from(""),
            });
        }
        let numeric_array = |ty| {
            let length = value
                .array_ref()
                .filter(|array| {
                    array
                        .iter()
                        .all(|item| discriminant(&*item) == discriminant(&ty))
                })
                .map_or(0, |array| array.len());
            (length != self.array_size).then(|| value.clone())
        };
        if is_array && self.ty == ShaderPropertyType::Float {
            if let Some(unchanged) = numeric_array(Value::Float(0.0)) {
                return unchanged;
            }
            if let Some(vector) = float_vector(value, self.array_size) {
                return vector;
            }
        } else if is_array && self.ty == ShaderPropertyType::Int {
            if let Some(unchanged) = numeric_array(Value::Int(0)) {
                return unchanged;
            }
            if let Some(vector) = int_vector(value, self.array_size) {
                return vector;
            }
        }
        zero_of(sdf_type)
    }
}

/// `_GetTypeAsSdfType`.
fn sdf_type_of(
    ty: &ShaderPropertyType,
    array_size: usize,
    metadata: &SdrMetadata,
    is_dynamic_array: bool,
    encoding: i32,
) -> SdfTypeIndicator {
    let is_array = array_size > 0 || is_dynamic_array;
    let exact = |name: &str| SdfTypeIndicator {
        sdf_type: property_type(name),
        sdr_type: ty.clone(),
        has_sdf_type: true,
    };
    let array = |name: &str| {
        if is_array {
            exact(&alloc::format!("{name}[]"))
        } else {
            exact(name)
        }
    };
    let unmapped = || SdfTypeIndicator {
        sdf_type: property_type("token"),
        sdr_type: ty.clone(),
        has_sdf_type: false,
    };
    let asset_identifier = metadata.get(keys::IS_ASSET_IDENTIFIER).is_some_and(truthy);
    let default_mapping = || {
        let name = match ty {
            ShaderPropertyType::Int => "int",
            ShaderPropertyType::String => "string",
            ShaderPropertyType::Float => "float",
            ShaderPropertyType::Color => "color3f",
            ShaderPropertyType::Color4 => "color4f",
            ShaderPropertyType::Point => "point3f",
            ShaderPropertyType::Normal => "normal3f",
            ShaderPropertyType::Vector => "vector3f",
            ShaderPropertyType::Matrix => "matrix4d",
            _ => return unmapped(),
        };
        array(name)
    };
    match encoding {
        0 => {
            if asset_identifier {
                return array("string");
            }
            match ty {
                ShaderPropertyType::Terminal => unmapped(),
                ShaderPropertyType::Struct => exact("string"),
                ShaderPropertyType::Vstruct => array("float"),
                _ => default_mapping(),
            }
        }
        1 => {
            if let Some(declared) = metadata
                .get(keys::SDR_USD_DEFINITION_TYPE)
                .and_then(declared_type)
            {
                return SdfTypeIndicator {
                    sdf_type: declared,
                    sdr_type: ty.clone(),
                    has_sdf_type: true,
                };
            }
            if asset_identifier {
                return array("asset");
            }
            match ty {
                ShaderPropertyType::Terminal
                | ShaderPropertyType::Struct
                | ShaderPropertyType::Vstruct => array("token"),
                ShaderPropertyType::Int if (2..=4).contains(&array_size) => {
                    exact(["int2", "int3", "int4"][array_size - 2])
                }
                ShaderPropertyType::Float if (2..=4).contains(&array_size) => {
                    exact(["float2", "float3", "float4"][array_size - 2])
                }
                _ => default_mapping(),
            }
        }
        _ => unmapped(),
    }
}

/// The type an `sdrUsdDefinitionType` names: a registered type name or one
/// of its aliases (`SdfValueTypeName::GetAliasesAsTokens`, such as
/// `Matrix4d` or `ColorFloat[]`), as `_GetSdrUsdDefinitionType` looks it
/// up; `None` for an empty or unknown name (OpenUSD warns).
fn declared_type(name: &str) -> Option<PropertyType> {
    const ALIASES: &[(&str, &str)] = &[
        ("Color", "color3d"),
        ("ColorFloat", "color3f"),
        ("Frame", "frame4d"),
        ("Matrix2d", "matrix2d"),
        ("Matrix3d", "matrix3d"),
        ("Matrix4d", "matrix4d"),
        ("Normal", "normal3d"),
        ("NormalFloat", "normal3f"),
        ("Point", "point3d"),
        ("PointFloat", "point3f"),
        ("Quatd", "quatd"),
        ("Quatf", "quatf"),
        ("Quath", "quath"),
        ("Vec2d", "double2"),
        ("Vec2f", "float2"),
        ("Vec2h", "half2"),
        ("Vec2i", "int2"),
        ("Vec3d", "double3"),
        ("Vec3f", "float3"),
        ("Vec3h", "half3"),
        ("Vec3i", "int3"),
        ("Vec4d", "double4"),
        ("Vec4f", "float4"),
        ("Vec4h", "half4"),
        ("Vec4i", "int4"),
        ("Vector", "vector3d"),
        ("VectorFloat", "vector3f"),
    ];
    if name.is_empty() {
        return None;
    }
    if let Ok(ty) = PropertyType::parse(name) {
        return Some(ty);
    }
    let (scalar, array) = match name.strip_suffix("[]") {
        Some(scalar) => (scalar, "[]"),
        None => (name, ""),
    };
    let (_, canonical) = ALIASES.iter().find(|(alias, _)| *alias == scalar)?;
    PropertyType::parse(&alloc::format!("{canonical}{array}")).ok()
}

/// The registered type `name`.
fn property_type(name: &str) -> PropertyType {
    PropertyType::parse(name).expect("Sdr maps to registered value types")
}

/// The default of `ty` as `SdfValueTypeName::GetDefaultValue` gives it,
/// with a token held as text: the zero of most types, but the identity
/// of a matrix or quaternion (`PropertyType::default_property_value`
/// gives their zero).
fn zero_of(ty: &PropertyType) -> Value {
    const IDENTITY_2: [f64; 4] = [1.0, 0.0, 0.0, 1.0];
    const IDENTITY_3: [f64; 9] = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0];
    const IDENTITY_4: [f64; 16] = [
        1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
    ];
    if ty.is_array() {
        return match ty.type_name() {
            "token[]" => Value::array_with_element(Vec::new(), Some(&Value::String(Arc::from("")))),
            _ => ty.default_property_value(),
        };
    }
    // Quaternions are stored `[i, j, k, r]`.
    match ty.default_scalar() {
        Value::Token(_) => Value::String(Arc::from("")),
        Value::Matrix2d(_) => Value::Matrix2d(alloc::boxed::Box::new(IDENTITY_2)),
        Value::Matrix3d(_) => Value::Matrix3d(alloc::boxed::Box::new(IDENTITY_3)),
        Value::Matrix4d(_) => Value::Matrix4d(alloc::boxed::Box::new(IDENTITY_4)),
        Value::Quatd(_) => Value::Quatd([0.0, 0.0, 0.0, 1.0]),
        Value::Quatf(_) => Value::Quatf([0.0, 0.0, 0.0, 1.0]),
        Value::Quath(_) => Value::Quath([0, 0, 0, layerstack::half::from_f32(1.0)]),
        _ => ty.default_property_value(),
    }
}

/// Whether `value` holds the C++ type of `ty`. A definition's default never
/// holds a token: it is text, which only a cast makes a token.
fn holds(value: &Value, ty: &PropertyType) -> bool {
    let scalar = ty.default_scalar();
    let same = |item: &Value| {
        !matches!(scalar, Value::Token(_)) && discriminant(item) == discriminant(scalar)
    };
    match value.array_ref() {
        Some(array) => {
            ty.is_array()
                && match array {
                    layerstack::ArrayRef::Typed(typed) if typed.is_empty() => {
                        same(&typed.element_kind())
                    }
                    array => array.iter().all(|item| same(&item)),
                }
        }
        None => !ty.is_array() && same(value),
    }
}

/// Whether `value`, text standing for tokens, holds `ty`: `token` or
/// `token[]`.
fn holds_tokens(value: &Value, ty: &PropertyType) -> bool {
    let text = |item: &Value| matches!(item, Value::String(_));
    match (ty.type_name(), value.array_ref()) {
        ("token", None) => text(value),
        ("token[]", Some(array)) => array.iter().all(|item| text(&item)),
        _ => false,
    }
}

/// `VtValue::CastToTypeid` for the casts OpenUSD registers between
/// numbers (`bool`, the integers, `half`, `float`, `double`, range
/// checked) and between `string` and `token`; `None` when there is none.
fn cast(value: &Value, ty: &PropertyType) -> Option<Value> {
    if ty.is_array() {
        return None;
    }
    if let Value::String(text) = value {
        return matches!(ty.type_name(), "token" | "string").then(|| Value::String(text.clone()));
    }
    let number = match *value {
        Value::Bool(value) => f64::from(u8::from(value)),
        Value::UChar(value) => f64::from(value),
        Value::Int(value) => f64::from(value),
        Value::UInt(value) => f64::from(value),
        Value::Int64(value) => value as f64,
        Value::UInt64(value) => value as f64,
        Value::Half(bits) => f64::from(layerstack::half::to_f32(bits)),
        Value::Float(value) => f64::from(value),
        Value::Double(value) => value,
        _ => return None,
    };
    let integer =
        |min: f64, max: f64| (number >= min && number <= max).then(|| libm::trunc(number));
    #[expect(
        clippy::cast_possible_truncation,
        reason = "range checked first, as boost::numeric_cast checks"
    )]
    Some(match ty.default_scalar() {
        Value::Bool(_) => Value::Bool(number != 0.0),
        Value::UChar(_) => Value::UChar(integer(0.0, 255.0)? as u8),
        Value::Int(_) => Value::Int(integer(f64::from(i32::MIN), f64::from(i32::MAX))? as i32),
        Value::UInt(_) => Value::UInt(integer(0.0, f64::from(u32::MAX))? as u32),
        Value::Int64(_) => Value::Int64(integer(i64::MIN as f64, i64::MAX as f64)? as i64),
        Value::UInt64(_) => Value::UInt64(integer(0.0, u64::MAX as f64)? as u64),
        Value::Half(_) => Value::Half(layerstack::half::from_f32(number as f32)),
        Value::Float(_) => Value::Float(number as f32),
        Value::Double(_) => Value::Double(number),
        _ => return None,
    })
}

/// The vector a float array of `size` 2 to 4 elements makes.
fn float_vector(value: &Value, size: usize) -> Option<Value> {
    let array = value.array_ref()?;
    if array.len() != size {
        return None;
    }
    let items: Vec<f32> = array
        .iter()
        .map(|item| match *item {
            Value::Float(value) => Some(value),
            _ => None,
        })
        .collect::<Option<_>>()?;
    Some(match *items.as_slice() {
        [x, y] => Value::Vec2f([x, y]),
        [x, y, z] => Value::Vec3f([x, y, z]),
        [x, y, z, w] => Value::Vec4f([x, y, z, w]),
        _ => return None,
    })
}

/// The vector an int array of `size` 2 to 4 elements makes.
fn int_vector(value: &Value, size: usize) -> Option<Value> {
    let array = value.array_ref()?;
    if array.len() != size {
        return None;
    }
    let items: Vec<i32> = array
        .iter()
        .map(|item| match *item {
            Value::Int(value) => Some(value),
            _ => None,
        })
        .collect::<Option<_>>()?;
    Some(match *items.as_slice() {
        [x, y] => Value::Vec2i([x, y]),
        [x, y, z] => Value::Vec3i([x, y, z]),
        [x, y, z, w] => Value::Vec4i([x, y, z, w]),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::{SdrOption, ShaderPropertyDef, ShaderPropertyType as T, keys};
    use crate::sdr::{SdrMetadata, ShaderNode, ShaderNodeHeader};
    use alloc::{borrow::ToOwned, string::ToString, sync::Arc, vec, vec::Vec};
    use layerstack::{TokenInterner, Value};

    /// Defaults compare by representation: a reload sees a sign change,
    /// and an unchanged `NaN` as unchanged.
    #[test]
    fn defaults_compare_by_representation() {
        let float = |value: f32| {
            finalized(ShaderPropertyDef::input("v", T::Float).with_default(Value::Float(value)))
        };
        assert_eq!(float(f32::NAN), float(f32::NAN));
        assert_ne!(float(0.0), float(-0.0));
        assert_eq!(float(0.5), float(0.5));
        assert_ne!(float(0.5), float(0.25));
    }

    fn finalized(def: ShaderPropertyDef) -> super::ShaderProperty {
        let node = ShaderNode::new(
            ShaderNodeHeader::new("n", "test"),
            vec![def],
            SdrMetadata::new(),
        );
        node.properties()[0].clone()
    }

    fn metadata(entries: &[(&str, &str)]) -> SdrMetadata {
        entries.iter().copied().collect()
    }

    #[test]
    fn types_map_to_usd_types_as_encoding_one_does() {
        let sdf = |def: ShaderPropertyDef| {
            let indicator = finalized(def).sdf_type();
            (
                indicator.sdf_type().type_name().to_owned(),
                indicator.has_sdf_type(),
            )
        };
        let t = |name: &str, exact| (name.to_owned(), exact);
        assert_eq!(
            sdf(ShaderPropertyDef::input("a", T::Color)),
            t("color3f", true)
        );
        assert_eq!(
            sdf(ShaderPropertyDef::input("a", T::Float).with_array_size(3)),
            t("float3", true)
        );
        assert_eq!(
            sdf(ShaderPropertyDef::input("a", T::Int).with_array_size(5)),
            t("int[]", true)
        );
        assert_eq!(
            sdf(ShaderPropertyDef::input("a", T::String)
                .with_metadata(metadata(&[(keys::IS_ASSET_IDENTIFIER, "")]))),
            t("asset", true)
        );
        assert_eq!(
            sdf(ShaderPropertyDef::output("a", T::Terminal)),
            t("token", true)
        );
        assert_eq!(
            sdf(ShaderPropertyDef::output("a", T::parse("BSDF"))),
            t("token", false)
        );
        assert_eq!(
            sdf(ShaderPropertyDef::input("a", T::Int)
                .with_metadata(metadata(&[(keys::SDR_USD_DEFINITION_TYPE, "bool")]))),
            t("bool", true)
        );
        // An unknown declared type falls back to the mapping (OpenUSD warns).
        assert_eq!(
            sdf(ShaderPropertyDef::input("a", T::Float)
                .with_metadata(metadata(&[(keys::SDR_USD_DEFINITION_TYPE, "nope")]))),
            t("float", true)
        );
        // A terminal is `token` in both encodings, exactly only in encoding
        // 1; OpenUSD's `SdrSdfTypeIndicator::operator==` compares the types
        // alone, so the two are equal.
        let current = finalized(ShaderPropertyDef::output("a", T::Terminal));
        let mut original = current.clone();
        original.set_usd_encoding_version(0);
        assert!(current.sdf_type().has_sdf_type());
        assert!(!original.sdf_type().has_sdf_type());
        assert_eq!(current.sdf_type(), original.sdf_type());
        assert_ne!(
            current.sdf_type(),
            finalized(ShaderPropertyDef::output("a", T::parse("BSDF"))).sdf_type()
        );
        // A `none` role makes a color three floats.
        let none = finalized(
            ShaderPropertyDef::input("a", T::Color)
                .with_metadata(metadata(&[(keys::ROLE, "none")])),
        );
        assert_eq!((none.ty(), none.array_size()), (&T::Float, 3));
    }

    #[test]
    fn defaults_conform_to_the_sdr_and_usd_types() {
        let tokens = TokenInterner::default();
        // A float array of the fixed size becomes a vector in both forms.
        let floats = finalized(
            ShaderPropertyDef::input("a", T::Float)
                .with_array_size(2)
                .with_default(Value::array(vec![Value::Float(1.0), Value::Float(2.0)])),
        );
        assert_eq!(floats.default_value(), Some(&Value::Vec2f([1.0, 2.0])));
        assert_eq!(
            floats.sdf_default_value(&tokens),
            Some(Value::Vec2f([1.0, 2.0]))
        );
        // An int declared as `bool` casts to it.
        let flag = finalized(
            ShaderPropertyDef::input("a", T::Int)
                .with_default(Value::Int(1))
                .with_metadata(metadata(&[(keys::SDR_USD_DEFINITION_TYPE, "bool")])),
        );
        assert_eq!(flag.default_value(), Some(&Value::Int(1)));
        assert_eq!(flag.sdf_default_value(&tokens), Some(Value::Bool(true)));
        // Text declared as a token interns as one.
        let token = finalized(
            ShaderPropertyDef::input("a", T::String)
                .with_default(Value::String(Arc::from("repeat")))
                .with_metadata(metadata(&[(keys::SDR_USD_DEFINITION_TYPE, "token")])),
        );
        assert_eq!(
            token.sdf_default_value(&tokens),
            Some(Value::Token(tokens.intern("repeat")))
        );
        // A text asset identifier becomes an asset.
        let asset = finalized(
            ShaderPropertyDef::input("a", T::String)
                .with_default(Value::String(Arc::from("a.png")))
                .with_metadata(metadata(&[(keys::IS_ASSET_IDENTIFIER, "1")])),
        );
        assert_eq!(
            asset.sdf_default_text(),
            Some(&Value::Asset(Arc::from("a.png")))
        );
        // A mismatch with no conversion gives the USD type's zero.
        let mismatch =
            finalized(ShaderPropertyDef::input("a", T::Color).with_default(Value::Float(1.0)));
        assert_eq!(mismatch.default_value(), Some(&Value::Float(1.0)));
        assert_eq!(mismatch.sdf_default_text(), Some(&Value::Vec3f([0.0; 3])));
    }

    /// OpenUSD 26.11: a `matrix4d` input tagged `vstruct` defaults to the
    /// identity in both forms, `SdfValueTypeNames->Matrix4d`'s default.
    #[test]
    fn fallback_defaults_are_the_usd_type_defaults() {
        let tokens = TokenInterner::default();
        let identity = Value::Matrix4d(alloc::boxed::Box::new([
            1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
        ]));
        let node = ShaderNode::new(
            ShaderNodeHeader::new("n", "test"),
            vec![
                ShaderPropertyDef::input("head", T::Matrix)
                    .with_default(Value::Float(2.0))
                    .with_metadata(metadata(&[
                        (keys::TAG, "vstruct"),
                        (keys::SDR_USD_DEFINITION_TYPE, "matrix4d"),
                    ])),
                ShaderPropertyDef::input("turn", T::Float)
                    .with_default(Value::Float(2.0))
                    .with_metadata(metadata(&[(keys::SDR_USD_DEFINITION_TYPE, "quatf")])),
            ],
            SdrMetadata::new(),
        );
        let head = node.input("head").unwrap();
        assert_eq!(head.default_value(), Some(&identity));
        assert_eq!(head.sdf_default_value(&tokens), Some(identity));
        // A mismatch with no conversion gives `GfQuatf`'s identity (stored
        // `[i, j, k, r]`).
        let turn = node.input("turn").unwrap();
        assert_eq!(
            turn.sdf_default_text(),
            Some(&Value::Quatf([0.0, 0.0, 0.0, 1.0]))
        );
    }

    #[test]
    fn declared_types_may_be_aliases() {
        let sdf = |name: &str| {
            finalized(
                ShaderPropertyDef::input("a", T::Struct)
                    .with_metadata(metadata(&[(keys::SDR_USD_DEFINITION_TYPE, name)])),
            )
            .sdf_type()
            .sdf_type()
            .type_name()
            .to_owned()
        };
        assert_eq!(sdf("matrix4d"), "matrix4d");
        assert_eq!(sdf("Matrix4d"), "matrix4d");
        assert_eq!(sdf("ColorFloat[]"), "color3f[]");
        assert_eq!(sdf("Vec2f"), "float2");
        // Not a type: the mapping, `token` for a struct.
        assert_eq!(sdf("Nope"), "token");
    }

    #[test]
    fn metadata_derives_flags_widget_and_options() {
        let input = finalized(
            ShaderPropertyDef::input("a", T::Float).with_metadata(metadata(&[
                (keys::CONNECTABLE, "false"),
                (keys::IS_DYNAMIC_ARRAY, ""),
                (keys::TUPLE_SIZE, "3x"),
            ])),
        );
        assert!(!input.is_connectable());
        assert!(input.is_dynamic_array() && input.is_array());
        assert_eq!(input.tuple_size(), 3);
        assert_eq!(input.widget(), "default");
        assert_eq!(input.metadata().get(keys::WIDGET), None);
        assert_eq!(input.metadata().get(keys::CONNECTABLE), Some("0"));
        assert_eq!(input.metadata().get(keys::IS_DYNAMIC_ARRAY), Some("1"));
        assert_eq!(input.metadata().get(keys::TUPLE_SIZE), Some("3"));
        assert_eq!(input.implementation_name(), "a");
        let output = finalized(
            ShaderPropertyDef::output("o", T::Float)
                .with_metadata(metadata(&[(keys::CONNECTABLE, "0")])),
        );
        assert!(output.is_connectable());
        let options: Vec<_> = SdrOption::parse_list("a|b:1|c:")
            .into_iter()
            .map(|option| (option.name.to_string(), option.value.to_string()))
            .collect();
        assert_eq!(
            options,
            [
                ("a".into(), "".into()),
                ("b".into(), "1".into()),
                ("c".into(), "".into())
            ]
        );
    }

    #[test]
    fn connections_follow_sdr_type_compatibility() {
        let color = finalized(ShaderPropertyDef::input("a", T::Color));
        let vector = finalized(ShaderPropertyDef::output("o", T::Vector));
        let float = finalized(ShaderPropertyDef::output("f", T::Float));
        let float3 = finalized(ShaderPropertyDef::output("v", T::Float).with_array_size(3));
        assert!(color.can_connect_to(&vector));
        assert!(color.can_connect_to(&float3));
        assert!(!color.can_connect_to(&float));
        assert!(!color.can_connect_to(&color));
        let dynamic = finalized(
            ShaderPropertyDef::input("d", T::Float)
                .with_metadata(metadata(&[(keys::IS_DYNAMIC_ARRAY, "1")])),
        );
        assert!(dynamic.can_connect_to(&float));
    }
}
