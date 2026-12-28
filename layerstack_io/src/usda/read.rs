// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Scene import without materializing numeric property arrays as syntax trees.

use alloc::{sync::Arc, vec::Vec};
use layerstack::{AssetResolver, LayerId, PathInterner, SchemaRegistry, TokenInterner};

use crate::usda::{
    Span, ast,
    diagnostic::{Diagnostic, Severity},
    emit::EmitResult,
    lexer::{Component, Lexer},
    numeric::Number,
};

/// Work counters for one USDA import, excluding recursively resolved layers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct ReadStats {
    /// The most tokens held at once for grammar navigation (lookahead and
    /// the rollback of a speculative parse), including fallback values.
    pub tokens: usize,
    /// The most syntax nodes held at once for structural lowering, which
    /// consumes ordinary prim bodies one statement at a time.
    pub syntax_nodes: usize,
    /// Nonempty numeric property arrays recognized for direct conversion.
    pub numeric_arrays: usize,
    /// Elements recognized for direct conversion (a point counts as one).
    pub numeric_elements: usize,
}

/// A USDA import, preserving diagnostics from each phase.
#[derive(Debug)]
#[non_exhaustive]
pub struct ReadResult {
    /// Authored layer, resolved assets, emission diagnostics and rejection flag.
    pub emitted: EmitResult,
    /// Syntax and recovery diagnostics from the shared USDA grammar.
    pub parse_diagnostics: Vec<Diagnostic>,
    /// Semantic diagnostics from structural AST lowering.
    pub lower_diagnostics: Vec<Diagnostic>,
    /// Work counters for this layer.
    pub stats: ReadStats,
}

impl ReadResult {
    /// The diagnostics of every phase, in phase order: parsing, lowering,
    /// then emission.
    pub fn diagnostics(&self) -> impl Iterator<Item = &Diagnostic> {
        self.parse_diagnostics
            .iter()
            .chain(&self.lower_diagnostics)
            .chain(&self.emitted.diagnostics)
    }

    /// Whether any phase reported an error (not only warnings).
    #[must_use]
    pub fn has_errors(&self) -> bool {
        self.diagnostics()
            .any(|diagnostic| diagnostic.severity == Severity::Error)
    }

    /// Whether the reader refused the layer as OpenUSD's refuses it
    /// ([`EmitResult::rejected`]).
    #[must_use]
    pub fn is_rejected(&self) -> bool {
        self.emitted.rejected
    }
}

/// Imports USDA directly into an authored layer using the shared grammar.
///
/// A source longer than [`MAX_SOURCE_LEN`](crate::usda::MAX_SOURCE_LEN)
/// is rejected before it is lexed ([`ReadResult::is_rejected`]), with an
/// error diagnostic.
///
/// Numeric scalar, vector and quaternion property arrays (including time
/// samples and variant branches) are consumed as events into native buffers
/// during parsing, without retaining their element tokens or scanning them again. This avoids per-element CST nodes, generic AST values and tuple
/// allocations. Matrices, metadata, array edits and unsupported or malformed
/// shapes use the ordinary lowering path, preserving its diagnostics and
/// recovery. Numeric range checking and value conversion are shared with the
/// general emitter. Authored values and declared USD types are preserved.
///
/// The syntax layers (the lossless tree, the AST) are internal; the
/// `unstable-internals` feature exposes them for this repository's tests. Asset resolution and
/// file I/O remain caller owned; this API works with `no_std` and `alloc`.
///
/// Spec: AOUSD Core §6.2–6.5 (typed values), §12.3 (samples), §16.2 (USDA).
pub fn read_usda(
    source: &str,
    layer_id: LayerId,
    tokens: &TokenInterner,
    paths: &PathInterner,
    resolver: &mut dyn AssetResolver,
) -> ReadResult {
    read_with_registry(source, layer_id, tokens, paths, resolver, None)
}

/// Imports USDA using caller-registered metadata types and spec targets.
///
/// Use the registry built with `tokens` to interpret custom metadata literals:
/// a field registered for the
/// statement's kind of spec takes its declared type, and a literal it cannot
/// hold rejects the layer. Defaults remain un-authored. Numeric property arrays retain the compact
/// import path and [`ReadStats`] accounting of [`read_usda`].
///
/// For storage-backed stages, `layerstack_io::StageDocument::open` supplies
/// `StageOptions::schemas` to this path for every imported USDA layer.
/// Spec: AOUSD Core §7.4 (metadata), §6.2–6.6 (types), §16.2 (USDA).
pub fn read_usda_with_registry(
    source: &str,
    layer_id: LayerId,
    tokens: &TokenInterner,
    paths: &PathInterner,
    resolver: &mut dyn AssetResolver,
    registry: &SchemaRegistry,
) -> ReadResult {
    read_with_registry(source, layer_id, tokens, paths, resolver, Some(registry))
}

fn read_with_registry(
    source: &str,
    layer_id: LayerId,
    tokens: &TokenInterner,
    paths: &PathInterner,
    resolver: &mut dyn AssetResolver,
    registry: Option<&SchemaRegistry>,
) -> ReadResult {
    let import = crate::usda::emit::LayerImport::new(layer_id, tokens, paths, resolver, registry);
    if crate::usda::too_large(source.len()) {
        // Rejected before lexing: its byte offsets would wrap.
        return too_large_read(source.len(), import);
    }
    crate::usda::parser::parse_for_read(source, import)
}

/// The read of a source of `len` bytes, longer than
/// [`MAX_SOURCE_LEN`](crate::usda::MAX_SOURCE_LEN): an empty layer,
/// rejected, with the error diagnostic saying why.
fn too_large_read(len: usize, import: crate::usda::emit::LayerImport<'_>) -> ReadResult {
    let mut read = crate::usda::parser::parse_for_read("", import);
    read.parse_diagnostics.push(too_large_diagnostic(len));
    read.emitted.rejected = true;
    read
}

/// The error diagnostic of a source of `len` bytes, longer than
/// [`MAX_SOURCE_LEN`](crate::usda::MAX_SOURCE_LEN).
pub(crate) fn too_large_diagnostic(len: usize) -> Diagnostic {
    Diagnostic::error(
        Span::new(0, 0),
        alloc::format!("{}", crate::usda::too_large_error(len)),
    )
}

/// Numeric values read as the parser met them, by attribute statement
/// and time sample, for emission to take in place of the placeholders it
/// lowers; the rare conversion errors are kept apart.
#[derive(Default)]
pub(crate) struct PreparedValues {
    /// The values by key, sorted by key: the parser meets them in key
    /// order, so each is pushed at the end, and emission takes each out of
    /// its slot by binary search. A sorted vector rather than a map, whose
    /// insertions and removals compile the tree's code for this one map.
    values: Vec<(PreparedKey, Option<layerstack::Value>)>,
    /// Why elements of the arrays at these keys did not convert, sorted by
    /// key. Rare, so a sorted vector rather than a second map, whose
    /// removals would compile the tree's rebalancing again.
    errors: Vec<(PreparedKey, Vec<alloc::string::String>)>,
    /// The arrays read (tuples are not), and their elements.
    arrays: usize,
    elements: usize,
}

/// Where a prepared value is: the offset of its attribute statement, and
/// its time sample's ordinal (`None` for the default).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct PreparedKey {
    statement: u32,
    /// 0 for the default, else the sample's ordinal plus one (a layer of
    /// fewer than 4 GiB has fewer samples).
    sample: u32,
}

impl PreparedKey {
    pub(crate) fn new(statement: u32, sample: Option<usize>) -> Self {
        Self {
            statement,
            sample: sample.map_or(0, |sample| {
                u32::try_from(sample + 1).expect("a sample ordinal of a USDA layer")
            }),
        }
    }
}

impl PreparedValues {
    pub(crate) fn insert(&mut self, key: PreparedKey, prepared: PreparedValue) {
        if let Some(elements) = prepared.elements {
            self.arrays += 1;
            self.elements += elements;
        }
        if !prepared.errors.is_empty() {
            match self.errors.binary_search_by_key(&key, |(at, _)| *at) {
                Ok(index) => self.errors[index].1 = prepared.errors,
                Err(index) => self.errors.insert(index, (key, prepared.errors)),
            }
        }
        let value = Some(prepared.value);
        match self.values.last() {
            Some((last, _)) if *last >= key => match self.position(key) {
                Ok(index) => self.values[index].1 = value,
                Err(index) => self.values.insert(index, (key, value)),
            },
            _ => self.values.push((key, value)),
        }
    }

    /// Where the value at `key` is, or where it would go.
    fn position(&self, key: PreparedKey) -> Result<usize, usize> {
        self.values.binary_search_by_key(&key, |(at, _)| *at)
    }

    /// Takes the value read at `key` and why its elements did not convert.
    pub(crate) fn take(
        &mut self,
        key: PreparedKey,
    ) -> Option<(layerstack::Value, Vec<alloc::string::String>)> {
        let index = self.position(key).ok()?;
        let value = self.values[index].1.take()?;
        let errors = match self.errors.binary_search_by_key(&key, |(at, _)| *at) {
            Ok(index) => self.errors.remove(index).1,
            Err(_) => Vec::new(),
        };
        Some((value, errors))
    }

    /// Values and conversion errors belong to their enclosing statement.
    /// Keep the buffers and the cumulative work counters across statements.
    pub(crate) fn finish_statement(&mut self) {
        self.values.clear();
        self.errors.clear();
    }
    /// Numeric arrays read.
    pub(crate) fn arrays(&self) -> usize {
        self.arrays
    }

    /// Elements of the numeric arrays read.
    pub(crate) fn elements(&self) -> usize {
        self.elements
    }
}

/// A numeric array or tuple read straight into its value.
pub(crate) struct PreparedValue {
    /// The array's or tuple's source range.
    pub span: Span,
    /// An array's elements; `None` for a tuple.
    pub elements: Option<usize>,
    pub value: layerstack::Value,
    /// Why elements did not convert, which emission reports.
    pub errors: Vec<alloc::string::String>,
}

pub(crate) fn numeric_width(name: &str) -> Option<usize> {
    match crate::usda::numeric::storage_name(name) {
        "bool" | "uchar" | "int" | "uint" | "int64" | "uint64" | "half" | "float" | "double"
        | "timecode" | "duration" => Some(0),
        "int2" | "half2" | "float2" | "double2" => Some(2),
        "int3" | "half3" | "float3" | "double3" => Some(3),
        "int4" | "half4" | "float4" | "double4" | "quath" | "quatf" | "quatd" => Some(4),
        _ => None,
    }
}

/// A literal an element component holds: a number, `true` or `false`.
#[derive(Clone, Copy)]
enum Literal {
    Number(Number),
    Bool(bool),
}

impl Literal {
    /// The literal as structural lowering holds it.
    fn value(self) -> ast::Value<'static> {
        match self {
            Self::Number(Number::Int(n)) => ast::Value::Int(n),
            Self::Number(Number::UInt(n)) => ast::Value::UInt(n),
            Self::Number(Number::Float(f)) => ast::Value::Number(f),
            Self::Bool(b) => ast::Value::Bool(b),
        }
    }

    fn number(self) -> Option<Number> {
        match self {
            Self::Number(number) => Some(number),
            Self::Bool(_) => None,
        }
    }
}

/// The elements of a numeric array after its `[`, read one at a time: a
/// scalar, or a parenthesized tuple of `width` components.
#[derive(Clone)]
struct Elements<'a, const STRICT: bool> {
    lexer: Lexer<'a>,
    width: usize,
}

/// What [`Elements::next_element`] read.
enum Element {
    /// An element's components (the first `width.max(1)` of them).
    Components([Literal; 4]),
    /// The closing `]`, which ends at this offset.
    End(u32),
    /// Something no element or `]` starts with.
    Malformed,
}

impl<const STRICT: bool> Elements<'_, STRICT> {
    #[inline(always)]
    fn literal(&mut self) -> Option<Literal> {
        let negative = self.lexer.eat(b'-').is_some();
        if negative && !STRICT {
            self.lexer.skip_trivia();
        }
        let literal = match self.lexer.component()? {
            Component::Unsigned { value, width } => {
                // Match structural lowering. The signed minimum is an exact
                // integer despite its unsigned magnitude. AOUSD Core §6.2.
                Literal::Number(match (i64::try_from(value), negative) {
                    (Ok(0), true) if width == 1 => Number::Float(-0.0),
                    (Ok(n), true) => Number::Int(-n),
                    (Ok(n), false) => Number::Int(n),
                    (Err(_), false) => Number::UInt(value),
                    (Err(_), true) if value == i64::MAX as u64 + 1 => Number::Int(i64::MIN),
                    (Err(_), true) => Number::Float(-(value as f64)),
                })
            }
            Component::Real(text) => {
                // The recovery lexer also tokenizes incomplete exponents.
                if STRICT && matches!(text.as_bytes().last(), Some(b'e' | b'E' | b'+' | b'-')) {
                    return None;
                }
                let value = crate::usda::lower::parse_f64(text);
                Literal::Number(Number::Float(if negative { -value } else { value }))
            }
            Component::Word(text) => match (text, negative) {
                ("inf", false) => Literal::Number(Number::Float(f64::INFINITY)),
                ("inf", true) => Literal::Number(Number::Float(f64::NEG_INFINITY)),
                ("nan", false) => Literal::Number(Number::Float(f64::NAN)),
                ("true" | "True", false) => Literal::Bool(true),
                ("false" | "False", false) => Literal::Bool(false),
                _ => return None,
            },
        };
        Some(literal)
    }

    fn next_element(&mut self) -> Element {
        self.lexer.skip_trivia();
        if let Some(end) = self.lexer.eat(b']') {
            return Element::End(end);
        }
        let Some((components, _)) = self.components() else {
            return Element::Malformed;
        };
        if !self.separator(b']') {
            return Element::Malformed;
        }
        Element::Components(components)
    }

    // In the compact grammar a candidate still owes the full separator
    // checks. The recovering parser tolerates missing commas and accepts
    // newlines before a comma inside a tuple.
    #[inline(always)]
    fn separator(&mut self, end: u8) -> bool {
        let broken = self.lexer.skip_trivia();
        if self.lexer.eat(b',').is_some() {
            return !broken || (!STRICT && end == b')');
        }
        !STRICT || self.lexer.peek() == Some(end)
    }

    /// One element's components, and where its tuple's `)` ends (0 for a
    /// scalar). The caller has skipped any leading trivia.
    #[inline(always)]
    fn components(&mut self) -> Option<([Literal; 4], u32)> {
        let mut components = [Literal::Bool(false); 4];
        if self.width == 0 {
            components[0] = self.literal()?;
            return Some((components, 0));
        }
        self.lexer.eat(b'(')?;
        for component in &mut components[..self.width] {
            self.lexer.skip_trivia();
            *component = self.literal()?;
            if !self.separator(b')') {
                return None;
            }
        }
        self.lexer.skip_trivia();
        Some((components, self.lexer.eat(b')')?))
    }
}

/// Consume typed numeric events once, keeping a checkpoint for generic
/// grammar recovery. Conversion errors stay deferred until attribute emission
/// so phase boundaries, diagnostic ordering and ignored declarations match.
///
/// An array whose every element converts to the declared type is read into
/// its native buffer directly ([`native_array`]); one that does not is read
/// again element by element, as values, to keep its errors and recovery.
pub(crate) fn numeric_array<'a>(
    source: &'a str,
    start: u32,
    type_hint: &str,
    width: usize,
) -> Option<(PreparedValue, Lexer<'a>)> {
    scan_array::<false>(source, start, type_hint, width)
}

/// Check signs, exponents and separators during conversion when the caller
/// has only located the extent of a possible numeric array.
pub(crate) fn scan_array<'a, const STRICT: bool>(
    source: &'a str,
    start: u32,
    type_hint: &str,
    width: usize,
) -> Option<(PreparedValue, Lexer<'a>)> {
    let mut lexer = Lexer::at_offset(source, start);
    lexer.skip_trivia();
    lexer.eat(b'[')?;
    let elements = Elements::<STRICT> { lexer, width };
    if let Some(layout) = Layout::of(type_hint, width) {
        let mut native = elements.clone();
        if let Some(read) = native_array(&mut native, layout) {
            return Some((
                PreparedValue {
                    span: Span::new(start, read.end),
                    elements: Some(read.count),
                    value: layerstack::Value::TypedArray(read.array),
                    errors: Vec::new(),
                },
                native.lexer,
            ));
        }
    }
    let mut events = NumericEvents {
        elements,
        type_hint,
        count: 0,
        end: None,
        malformed: false,
        errors: Vec::new(),
    };
    let mut value = layerstack::Value::array_from_iter(&mut events, None);
    let end = events.end?;
    if events.malformed || events.count == 0 {
        return None;
    }
    // Growing vectors are compacted before ownership reaches the layer.
    // Only this sink owns the fresh buffer, so no copy-on-write clone occurs.
    compact_buffer(&mut value);
    Some((
        PreparedValue {
            span: Span::new(start, end),
            elements: Some(events.count),
            value,
            errors: events.errors,
        },
        events.elements.lexer,
    ))
}

struct NumericEvents<'a, 't, const STRICT: bool> {
    elements: Elements<'a, STRICT>,
    type_hint: &'t str,
    count: usize,
    end: Option<u32>,
    malformed: bool,
    errors: Vec<alloc::string::String>,
}

impl<const STRICT: bool> Iterator for NumericEvents<'_, '_, STRICT> {
    type Item = layerstack::Value;
    fn next(&mut self) -> Option<Self::Item> {
        if self.malformed || self.end.is_some() {
            return None;
        }
        let components = match self.elements.next_element() {
            Element::Components(components) => components,
            Element::End(end) => {
                self.end = Some(end);
                return None;
            }
            Element::Malformed => {
                self.malformed = true;
                return None;
            }
        };
        self.count += 1;
        let width = self.elements.width;
        let components = components.map(Literal::value);
        match crate::usda::numeric::element(&components[..width.max(1)], self.type_hint, width) {
            Ok(value) => Some(value),
            Err(message) => {
                self.errors.push(message);
                Some(layerstack::Value::Blocked)
            }
        }
    }
}

/// The native element of a numeric array type, resolved once per array:
/// what [`crate::usda::numeric::element`] converts each element to.
#[derive(Clone, Copy)]
enum Layout {
    Bool,
    UChar,
    Int,
    UInt,
    Int64,
    UInt64,
    Half,
    Float,
    Double,
    TimeCode,
    Duration,
    Vec2i,
    Vec3i,
    Vec4i,
    Vec2h,
    Vec3h,
    Vec4h,
    Vec2f,
    Vec3f,
    Vec4f,
    Vec2d,
    Vec3d,
    Vec4d,
    Quath,
    Quatf,
    Quatd,
}

impl Layout {
    /// The layout of `type_hint`'s elements, `width` components each.
    fn of(type_hint: &str, width: usize) -> Option<Self> {
        Some(if width == 0 {
            // A scalar converts by its declared name (`convert_scalar`).
            match type_hint {
                "bool" => Self::Bool,
                "uchar" => Self::UChar,
                "int" => Self::Int,
                "uint" => Self::UInt,
                "int64" => Self::Int64,
                "uint64" => Self::UInt64,
                "half" => Self::Half,
                "float" => Self::Float,
                "double" => Self::Double,
                "timecode" => Self::TimeCode,
                "duration" => Self::Duration,
                _ => return None,
            }
        } else {
            // A tuple converts by its storage type (`dimensioned_value`).
            match crate::usda::numeric::storage_name(
                type_hint.strip_suffix("[]").unwrap_or(type_hint),
            ) {
                "int2" => Self::Vec2i,
                "int3" => Self::Vec3i,
                "int4" => Self::Vec4i,
                "half2" => Self::Vec2h,
                "half3" => Self::Vec3h,
                "half4" => Self::Vec4h,
                "float2" => Self::Vec2f,
                "float3" => Self::Vec3f,
                "float4" => Self::Vec4f,
                "double2" => Self::Vec2d,
                "double3" => Self::Vec3d,
                "double4" => Self::Vec4d,
                "quath" => Self::Quath,
                "quatf" => Self::Quatf,
                "quatd" => Self::Quatd,
                _ => return None,
            }
        })
    }
}

/// Reads the tuple value of a `type_hint` attribute (a vector or
/// quaternion of `width` components) at `start` into its value, converting
/// it as [`crate::usda::numeric::element`] does; `None` when it is not one whose
/// components all convert, which the value path then reads and reports.
pub(crate) fn numeric_tuple<'a>(
    source: &'a str,
    start: u32,
    type_hint: &str,
    width: usize,
) -> Option<(PreparedValue, Lexer<'a>)> {
    let layout = Layout::of(type_hint, width).filter(|_| width != 0)?;
    let mut lexer = Lexer::at_offset(source, start);
    lexer.skip_trivia();
    let mut elements = Elements::<false> { lexer, width };
    let (components, end) = elements.components()?;
    let value = native_value(&components, layout)?;
    Some((
        PreparedValue {
            span: Span::new(start, end),
            elements: None,
            value,
            errors: Vec::new(),
        },
        elements.lexer,
    ))
}

/// The value of one vector or quaternion element of `layout`, as
/// [`native_array`] converts each element of an array.
fn native_value(components: &[Literal; 4], layout: Layout) -> Option<layerstack::Value> {
    use crate::usda::numeric::component;
    use layerstack::Value;
    Some(match layout {
        Layout::Vec2i => Value::Vec2i(tuple(components, component::int)?),
        Layout::Vec3i => Value::Vec3i(tuple(components, component::int)?),
        Layout::Vec4i => Value::Vec4i(tuple(components, component::int)?),
        Layout::Vec2h => Value::Vec2h(tuple(components, component::half)?),
        Layout::Vec3h => Value::Vec3h(tuple(components, component::half)?),
        Layout::Vec4h => Value::Vec4h(tuple(components, component::half)?),
        Layout::Vec2f => Value::Vec2f(tuple(components, component::float)?),
        Layout::Vec3f => Value::Vec3f(tuple(components, component::float)?),
        Layout::Vec4f => Value::Vec4f(tuple(components, component::float)?),
        Layout::Vec2d => Value::Vec2d(tuple(components, component::double)?),
        Layout::Vec3d => Value::Vec3d(tuple(components, component::double)?),
        Layout::Vec4d => Value::Vec4d(tuple(components, component::double)?),
        Layout::Quath => Value::Quath(quaternion(tuple(components, component::half)?)),
        Layout::Quatf => Value::Quatf(quaternion(tuple(components, component::float)?)),
        Layout::Quatd => Value::Quatd(quaternion(tuple(components, component::double)?)),
        _ => return None,
    })
}

/// The first `N` components, each converted by `convert`.
fn tuple<C: Copy + Default, const N: usize>(
    components: &[Literal; 4],
    convert: impl Fn(Option<Number>) -> Option<C>,
) -> Option<[C; N]> {
    let mut out = [C::default(); N];
    for (out, literal) in out.iter_mut().zip(components) {
        *out = convert(literal.number())?;
    }
    Some(out)
}

/// Quaternions are stored as (i, j, k, r) but authored as (r, i, j, k) in
/// USDA text per AOUSD Core §16.3.10.22.
fn quaternion<C: Copy>([r, i, j, k]: [C; 4]) -> [C; 4] {
    [i, j, k, r]
}

/// A numeric array read into its native buffer.
struct NativeArray {
    array: layerstack::TypedArray,
    count: usize,
    end: u32,
}

/// Reads the elements into the native buffer of `layout`, converting each
/// as [`crate::usda::numeric::element`] does; `None` when the array is empty or
/// malformed, or an element does not convert, which the value path reports.
fn native_array<const STRICT: bool>(
    elements: &mut Elements<'_, STRICT>,
    layout: Layout,
) -> Option<NativeArray> {
    use crate::usda::numeric::component;
    use layerstack::TypedArray;

    fn read<E, const STRICT: bool>(
        elements: &mut Elements<'_, STRICT>,
        convert: impl Fn(&[Literal; 4]) -> Option<E>,
    ) -> Option<(Arc<Vec<E>>, u32)> {
        let mut items = Vec::new();
        loop {
            match elements.next_element() {
                Element::Components(components) => items.push(convert(&components)?),
                Element::End(end) if !items.is_empty() => {
                    items.shrink_to_fit();
                    return Some((Arc::new(items), end));
                }
                Element::End(_) | Element::Malformed => return None,
            }
        }
    }
    /// An integer element of type `ty`, `min..=max`.
    fn integer<T: Into<i128> + TryFrom<i128>>(
        literal: Literal,
        min: T,
        max: T,
        ty: &str,
    ) -> Option<T> {
        let n = literal
            .number()?
            .to_integer(min.into(), max.into(), ty)
            .ok()?;
        T::try_from(n).ok()
    }

    macro_rules! native {
        ($kind:ident, $convert:expr) => {{
            let (items, end) = read(elements, $convert)?;
            let count = items.len();
            (TypedArray::$kind(items), count, end)
        }};
    }
    let (array, count, end) = match layout {
        Layout::Bool => native!(Bool, |c| match c[0] {
            Literal::Bool(b) => Some(b),
            Literal::Number(number) => Some(number.to_bool()),
        }),
        Layout::UChar => native!(UChar, |c| integer(c[0], u8::MIN, u8::MAX, "uchar")),
        Layout::Int => native!(Int, |c| integer(c[0], i32::MIN, i32::MAX, "int")),
        Layout::UInt => native!(UInt, |c| integer(c[0], u32::MIN, u32::MAX, "uint")),
        Layout::Int64 => native!(Int64, |c| integer(c[0], i64::MIN, i64::MAX, "int64")),
        Layout::UInt64 => native!(UInt64, |c| integer(c[0], u64::MIN, u64::MAX, "uint64")),
        Layout::Half => native!(Half, |c| Some(c[0].number()?.to_half())),
        Layout::Float => native!(Float, |c| Some(c[0].number()?.to_float())),
        Layout::Double => native!(Double, |c| Some(c[0].number()?.to_double())),
        Layout::TimeCode => native!(TimeCode, |c| Some(c[0].number()?.to_double())),
        Layout::Duration => native!(Duration, |c| Some(c[0].number()?.to_double())),
        Layout::Vec2i => native!(Vec2i, |c| tuple::<_, 2>(c, component::int)),
        Layout::Vec3i => native!(Vec3i, |c| tuple::<_, 3>(c, component::int)),
        Layout::Vec4i => native!(Vec4i, |c| tuple::<_, 4>(c, component::int)),
        Layout::Vec2h => native!(Vec2h, |c| tuple::<_, 2>(c, component::half)),
        Layout::Vec3h => native!(Vec3h, |c| tuple::<_, 3>(c, component::half)),
        Layout::Vec4h => native!(Vec4h, |c| tuple::<_, 4>(c, component::half)),
        Layout::Vec2f => native!(Vec2f, |c| tuple::<_, 2>(c, component::float)),
        Layout::Vec3f => native!(Vec3f, |c| tuple::<_, 3>(c, component::float)),
        Layout::Vec4f => native!(Vec4f, |c| tuple::<_, 4>(c, component::float)),
        Layout::Vec2d => native!(Vec2d, |c| tuple::<_, 2>(c, component::double)),
        Layout::Vec3d => native!(Vec3d, |c| tuple::<_, 3>(c, component::double)),
        Layout::Vec4d => native!(Vec4d, |c| tuple::<_, 4>(c, component::double)),
        Layout::Quath => native!(Quath, |c| Some(quaternion(tuple(c, component::half)?))),
        Layout::Quatf => native!(Quatf, |c| Some(quaternion(tuple(c, component::float)?))),
        Layout::Quatd => native!(Quatd, |c| Some(quaternion(tuple(c, component::double)?))),
    };
    Some(NativeArray { array, count, end })
}

fn compact_buffer(value: &mut layerstack::Value) {
    use alloc::sync::Arc;
    use layerstack::{TypedArray, Value};
    let Value::TypedArray(array) = value else {
        return;
    };
    macro_rules! compact {
        ($($kind:ident),*) => { match array {
            $(TypedArray::$kind(items) => Arc::get_mut(items).expect("fresh numeric buffer").shrink_to_fit(),)*
            _ => unreachable!("supported numeric event types only"),
        }};
    }
    compact!(
        Bool, UChar, Int, UInt, Int64, UInt64, Half, Float, Double, TimeCode, Duration, Vec2d,
        Vec3d, Vec4d, Vec2f, Vec3f, Vec4f, Vec2h, Vec3h, Vec4h, Vec2i, Vec3i, Vec4i, Quatd, Quatf,
        Quath
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::{format, string::String};
    use layerstack::{AssetResolveError, InMemoryStore, ResolvedAsset};

    struct NoAssets;
    impl AssetResolver for NoAssets {
        fn resolve(
            &mut self,
            _: &str,
            _: Option<LayerId>,
            _: &TokenInterner,
            _: &PathInterner,
        ) -> Result<ResolvedAsset, AssetResolveError> {
            Err(AssetResolveError::NotFound)
        }
        fn resolved_path(&self, _: LayerId) -> Option<&str> {
            None
        }
    }

    /// Minimized fuzz inputs: a prim statement whose name recovery lowers
    /// as a lone quote (`def"`) or as an empty name (`def def`) reads with
    /// error diagnostics; both once panicked.
    #[test]
    fn malformed_prim_names_read_with_errors() {
        for source in [
            "def\"",
            "def def",
            "#usda 1.0\ndef \"A\"\n{\n    def \"\"\n}\n",
        ] {
            let store = InMemoryStore::default();
            let read = read_usda(
                source,
                LayerId(1),
                store.tokens(),
                store.paths(),
                &mut NoAssets,
            );
            let errors = read
                .parse_diagnostics
                .iter()
                .chain(&read.lower_diagnostics)
                .chain(&read.emitted.diagnostics)
                .filter(|d| d.severity == Severity::Error)
                .count();
            assert!(errors > 0, "{source:?}");
        }
    }

    #[test]
    fn digit_runs_parse_as_number_values_do() {
        for text in [
            "0",
            "007",
            "42",
            "9223372036854775807",
            "9223372036854775808",
            "18446744073709551615",
            "18446744073709551616",
            "1.5",
            "42.",
            ".5",
            "1e3",
            "2E-2",
        ] {
            let expected = Number::of(&crate::usda::lower::parse_number_value(text)).unwrap();
            let mut elements = Elements::<true> {
                lexer: Lexer::new(text),
                width: 0,
            };
            assert_eq!(
                elements.literal().unwrap().number(),
                Some(expected),
                "{text}"
            );
            assert!(elements.lexer.next().is_none());
        }
    }

    #[test]
    fn numeric_components_leave_the_lexer_at_the_next_token() {
        let source = "[/*a*/-.5, #b\r\n0 /*c\n*/, //d\n-0, -00,]tail";
        let (array, mut lexer) = scan_array::<true>(source, 0, "double", 0).unwrap();
        assert_eq!(lexer.next().unwrap().text(source), "tail");
        assert_eq!(
            array.span.text(source),
            source.strip_suffix("tail").unwrap()
        );
        let layerstack::Value::TypedArray(layerstack::TypedArray::Double(values)) = array.value
        else {
            panic!("expected doubles");
        };
        assert_eq!(&**values, &[-0.5, 0., -0., 0.]);
        assert!(values[2].is_sign_negative());
        assert!(values[3].is_sign_positive());
        for source in ["[1 //x\n, 2]", "[1/2]", "[1 /*", "[-/*x*/1]"] {
            assert!(
                scan_array::<true>(source, 0, "double", 0).is_none(),
                "{source}"
            );
        }
    }

    #[test]
    fn strict_numeric_scan_checks_syntax_before_accepting_a_buffer() {
        for source in ["[1 2]", "[1\n, 2]", "[- 2]", "[1e]", "[.1E+]", "[2e-]"] {
            assert!(
                scan_array::<true>(source, 0, "float", 0).is_none(),
                "{source}"
            );
        }
        for source in ["[(1 2)]", "[(1\n,2)]", "[(1,2)(3,4)]"] {
            assert!(
                scan_array::<true>(source, 0, "float2", 2).is_none(),
                "{source}"
            );
            assert!(numeric_array(source, 0, "float2", 2).is_some(), "{source}");
        }
        let source = "[(-.5,\n2.e-1,), (1., 3),\n]";
        let (array, _) = scan_array::<true>(source, 0, "float2", 2).unwrap();
        assert_eq!(array.elements, Some(2));
        assert_eq!(array.span.text(source), source);
    }

    fn compare(source: &str) -> ReadStats {
        let old = InMemoryStore::default();
        let parsed = crate::usda::parser::parse(source);
        let emitted = crate::usda::emit::emit(
            &parsed.layer,
            LayerId(1),
            old.tokens(),
            old.paths(),
            &mut NoAssets,
        );
        let new = InMemoryStore::default();
        let imported = read_usda(source, LayerId(1), new.tokens(), new.paths(), &mut NoAssets);
        let diagnostics: Vec<_> = imported
            .parse_diagnostics
            .into_iter()
            .chain(imported.lower_diagnostics)
            .collect();
        assert_eq!(
            format!("{:?}", parsed.diagnostics),
            format!("{diagnostics:?}"),
            "parse/lower: {source}"
        );
        assert_eq!(
            format!("{:?}", emitted.diagnostics),
            format!("{:?}", imported.emitted.diagnostics),
            "emit: {source}"
        );
        assert_eq!(emitted.rejected, imported.emitted.rejected);
        // Writer comparison retains declared types, empty array kinds, float
        // precision, signed zero, quaternion order, samples and variant sites.
        let old_saved = crate::usda::save::save_usda(&emitted.layer, old.tokens(), old.paths());
        let new_saved =
            crate::usda::save::save_usda(&imported.emitted.layer, new.tokens(), new.paths());
        assert_eq!(old_saved, new_saved, "saved layer: {source}");
        if old_saved.is_err() {
            assert_eq!(
                emitted.layer, imported.emitted.layer,
                "unsupported authored values: {source}"
            );
        }
        imported.stats
    }

    #[test]
    fn ordinary_bodies_release_closed_siblings() {
        let body = |count| {
            let mut s = String::from("#usda 1.0\ndef \"Root\" {\n");
            for i in 0..count {
                s.push_str(&format!("def \"C{i}\" {{ rel r = </Root>; }}\n"));
            }
            s.push_str("}\n");
            s
        };
        assert_eq!(
            compare(&body(2)).syntax_nodes,
            compare(&body(1024)).syntax_nodes
        );
    }

    #[test]
    fn streamed_statements_preserve_diagnostics_and_variant_admission() {
        compare(
            r#"#usda 1.0
reorder rootPrims = ["B", "A"]
def "Bad/Name" {
    def "Ignored" { rel bad = </Bad/9name> }
}
def "A" {
    float[] samples = [1, 2, 3]
    variantSet "look" = {
        "x" {
            def "Inside" {
                float3 p = (1, 2, 3)
                rel r = <../Target>
            }
        }
        "" { rel ignored = <> }
    }
    def "B" { int[] values = [4, 5] }
    rel invalid = </>
    reorder properties = ["samples", "invalid"]
}
reorder rootPrims = ["A"]
"#,
        );
    }

    #[test]
    fn checked_relationship_targets_keep_prim_and_token_identity() {
        let source = r#"#usda 1.0
def "World" {
    rel first = [</Root>, </Root.attr>, </A/π>, </A/β.property:port>]
    rel mixed = [</A/Root>, <../Other>, </A.r[/B].attr>]
    rel following = [</Other/Leaf>, </A/β>, </A/β.property:port>]
    variantSet "shape" = {
        "round" { rel inside = [</A/π>, <Child>]; }
    }
}
"#;
        compare(source);
        let reference = InMemoryStore::default();
        let parsed = crate::usda::parser::parse(source);
        let expected = crate::usda::emit::emit(
            &parsed.layer,
            LayerId(1),
            reference.tokens(),
            reference.paths(),
            &mut NoAssets,
        );
        let actual = InMemoryStore::default();
        let read = read_usda(
            source,
            LayerId(1),
            actual.tokens(),
            actual.paths(),
            &mut NoAssets,
        );
        assert!(
            !read.has_errors(),
            "{:?}",
            read.diagnostics().collect::<Vec<_>>()
        );
        assert_eq!(read.emitted.layer, expected.layer);
    }

    #[test]
    fn path_span_import_matches_lossless_tokenization() {
        for targets in [
            "[</World/Étage>, </World/α.x:y>, <../Sibling>]",
            "[</World// ignored >\n/Child>, </Other>]",
            "[</World/* hidden > */Child>, </Other>]",
            "[</World/\"name>part\">, </Other>]",
            "[</World.a[/Target].attr>, </A{v=x}B>]",
            "[</World/9é>, </World..broken>, <>]",
            "[</Unterminated",
        ] {
            compare(&format!("#usda 1.0\ndef \"A\" {{ rel links = {targets} }}"));
        }
    }

    #[test]
    fn direct_numeric_arrays_match_the_ast_emitter() {
        for ty in [
            "bool", "uchar", "int", "uint", "int64", "uint64", "half", "float", "double",
            "timecode", "duration",
        ] {
            assert_eq!(
                compare(&format!(
                    "#usda 1.0\ndef \"A\" {{ {ty}[] values = [0, 1, 2,]; }}"
                ))
                .numeric_arrays,
                1
            );
            assert_eq!(
                compare(&format!("#usda 1.0\ndef \"A\" {{ {ty}[] values = []; }}")).numeric_arrays,
                0
            );
        }
        for ty in [
            "float2",
            "double2",
            "int2",
            "half2",
            "texCoord2f",
            "texCoord2d",
            "texCoord2h",
            "float3",
            "int3",
            "double3",
            "half3",
            "color3f",
            "point3d",
            "normal3h",
            "vector3f",
            "texCoord3f",
            "float4",
            "int4",
            "double4",
            "half4",
            "color4d",
            "quath",
            "quatf",
            "quatd",
        ] {
            let width = numeric_width(ty).unwrap();
            let tuple = (0..width)
                .map(|i| format!("{}", i + 1))
                .collect::<Vec<_>>()
                .join(", ");
            let stats = compare(&format!(
                "#usda 1.0\ndef \"A\" {{ {ty}[] values = [({tuple}), ({tuple}),]; }}"
            ));
            assert_eq!(stats.numeric_elements, 2);
        }
        compare(
            "#usda 1.0\ndef \"A\" { double[] values = [-0, -0.0, inf, -inf, nan, 18446744073709551615, -9223372036854775808]; }",
        );
        compare("#usda 1.0\ndef \"A\" { float3[] values = [(1/*a*/2, 3,), (4, - 0, nan)]; }");
    }

    #[test]
    fn native_buffers_hold_what_value_conversion_holds() {
        // Every element converts, so the array is read straight into its
        // native buffer; the values (bits included) are those of the value
        // path, for scalars by their declared type and tuples by storage.
        let arrays = [
            ("bool", "[0, 1, -0.0, nan, true, False, 2.5]"),
            ("uchar", "[0, 255, 1.9, -0.5]"),
            ("int", "[-2147483648, 2147483647, 2.7, -2.7, -0]"),
            ("uint", "[0, 4294967295, 7.5]"),
            ("int64", "[-9223372036854775808, 9223372036854775807, 1e3]"),
            ("uint64", "[18446744073709551615, 0, 3]"),
            ("half", "[1, 65504, 0.1, -0, inf, -inf, 16777217, 1e-8]"),
            (
                "float",
                "[16777217, 9007199254740993, 0.1, -0, nan, 1e39, -1e-46]",
            ),
            (
                "double",
                "[0.1, -0, 9223372036854775808, -9223372036854775809, 1e308]",
            ),
            ("timecode", "[1, 2.5, -inf]"),
            ("duration", "[1, -0, 2.5, -inf, nan]"),
            ("int2", "[(1, -2), (2.9, -2.9)]"),
            ("int4", "[(1, 2, 3, 4)]"),
            ("half3", "[(0.1, 1, 65519), (-0, 2, 3)]"),
            ("float3", "[(16777217, 0.1, -0), (9007199254740993, 1, 2)]"),
            ("double2", "[(0.1, 1e-300)]"),
            ("color3f", "[(1, 0.5, 0)]"),
            ("point3d", "[(1, 2, 3)]"),
            ("normal3h", "[(0, 0, 1)]"),
            ("texCoord2f", "[(0.25, 0.75)]"),
            ("vector3f", "[(1, 0, 0),]"),
            ("quath", "[(1, 0.5, 0.25, 0)]"),
            ("quatf", "[(1, 2, 3, 4)]"),
            ("quatd", "[(0.1, 0.2, 0.3, 0.4)]"),
        ];
        for (ty, value) in arrays {
            let source = format!("#usda 1.0\ndef \"A\" {{ {ty}[] values = {value}; }}");
            let stats = compare(&source);
            assert_eq!(stats.numeric_arrays, 1, "{source}");
            let parsed = crate::usda::parser::parse(&source);
            let old = InMemoryStore::default();
            let emitted = crate::usda::emit::emit(
                &parsed.layer,
                LayerId(1),
                old.tokens(),
                old.paths(),
                &mut NoAssets,
            );
            let new = InMemoryStore::default();
            let imported = read_usda(
                &source,
                LayerId(1),
                new.tokens(),
                new.paths(),
                &mut NoAssets,
            );
            let value = |layer: &layerstack::Layer| {
                let prim = layer
                    .prims()
                    .values()
                    .find(|prim| !prim.properties.is_empty())
                    .expect("the prim");
                prim.properties[0].spec.default.clone()
            };
            let (expected, read) = (value(&emitted.layer), value(&imported.emitted.layer));
            assert!(
                matches!(read, Some(layerstack::Value::TypedArray(_))),
                "{source}: {read:?}"
            );
            // `Debug` tells `-0.0` from `0.0` and compares NaN, which `==`
            // never finds equal.
            assert_eq!(format!("{expected:?}"), format!("{read:?}"), "{source}");
        }
    }

    #[test]
    fn tuples_read_as_values_hold_what_value_conversion_holds() {
        // Vector and quaternion attribute values (defaults and samples) are
        // read straight into their values; ones that do not convert, or are
        // not one tuple of the declared width, take the value path, which
        // reports them as before.
        let source = r#"#usda 1.0
def "A" {
    double3 xformOp:translate = (1, -2.5, 1e300)
    double3 xformOp:translate.timeSamples = { 0: (1, 2, 3), 1: None, 2: (4, 5, 6) }
    float3 xformOp:scale = (16777217, 0.1, -0)
    color3f primvars:displayColor = (1, 0.5, 0) ( interpolation = "constant" )
    point3d p = (1, 2, 3)
    half3 h = (0.1, 65519, -0)
    int2 i = (2.9, -2.9)
    int4 j = (1, 2, 3, 4)
    texCoord2f t = (0.25, 0.75)
    quatf q = (1, 2, 3, 4)
    quath qh = (1, 0.5, 0.25, 0)
    quatd qd = (0.1, 0.2, 0.3, 0.4)
    float3 short = (1, 2)
    float3 long = (1, 2, 3, 4)
    float3 flag = (1, true, 3)
    int3 range = (2147483648, 0, 0)
    int2 fraction = (1e10, 0)
    double3 spaced = ( 1 , 2 /* two */ , 3 , )
    float3 after = (1, 2, 3) junk
}
"#;
        let stats = compare(source);
        assert_eq!(stats.numeric_arrays, 0, "tuples are no arrays");
    }

    #[test]
    fn samples_variants_repeated_declarations_and_fallback_keep_authored_content() {
        let stats = compare(
            r#"#usda 1.0
( customLayerData = { int[] numbers = [1, 2] } )
def "A" {
    int[] ids = [1, 2]
    int[] ids.timeSamples = { 3: [3], -1: [1, 2], 4: None, 5: [] }
    int[] ids = [4, 5]
    variantSet "look" = {
        "x" { point3f[] points = [(1, 2, 3)]; }
        "y" { point3f[] points = [(4, 5, 6)]; }
    }
    string[] names = ["a", "b"]
    matrix2d[] matrices = [((1, 0), (0, 1))]
    int[] edits = edit [append [1, 2]]
}
"#,
        );
        assert_eq!(stats.numeric_arrays, 6);
        compare(
            r#"#usda 1.0
def "A" {
    float[] primvars:weights = [1, 2]
    string user:label = "preserve the exact name"
    token subsetFamily:materialBind:familyType = "partition"
    rel collection:lights:includes = </A>
}
"#,
        );
        compare("#usda 1.0\r\ndef \"é\" { float[] x = [1, 2] # comment\r\n}");
    }

    #[test]
    fn malformed_shapes_and_numeric_range_failures_match_recovery_and_diagnostics() {
        for value in [
            "[1, 2147483648]",
            "[-1, 18446744073709551615]",
            "[1, \"bad\"]",
            "[1,,2]",
            "[1, -nan]",
            "[1, - ]",
            "[1,",
            "[None, 2]",
            "[edit [clear]]",
        ] {
            compare(&format!(
                "#usda 1.0\ndef \"A\" {{ int[] x = {value}\n int y = 7\n }}"
            ));
        }
        for value in [
            "[(1, 2)]",
            "[(1, 2, 3, 4)]",
            "[(1, 2, \"x\")]",
            "[(1,2,3), (4,5)]",
            "[(1,2,3),",
            "[[1, 2, 3]]",
        ] {
            compare(&format!(
                "#usda 1.0\ndef \"A\" {{ float3[] x = {value}\n int y = 7\n }}"
            ));
        }
    }

    #[test]
    fn events_preserve_continuations_fallback_and_deferred_error_order() {
        compare(
            r#"#usda 1.0
( customLayerData = { string marker = "[123]" } )
def "A" {
    float3[] points = [(1, 2, 3)] ( customData = { int[] ids = [4, 5] } )
    int[] overflow = [2147483648, -2147483649]
    uint[] samples.timeSamples = { 1: [0, -1], 2: [2, 3], 3: [4294967296] }
    # A continuation must keep exact source offsets and names.
    bool[] user:flags = [True, false, 1]
    double[] infinities = [-inf, inf, nan, -0] /* after the closing bracket */
    int[] ignored.connect = </A.overflow>
    def "Child" { float[] weights = [0.5, 1.0]; }
}
"#,
        );
        // Speculative conversion must return to the shared grammar even when
        // the unsupported element occurs after a large valid prefix.
        let prefix = "(1, 2, 3),".repeat(1_000);
        compare(&format!(
            "#usda 1.0\ndef \"A\" {{ float3[] points = [{prefix}(4, 5)]\n int after = 7\n }}"
        ));
        compare(&format!(
            "#usda 1.0\ndef \"A\" {{ float3[] points = [{prefix}(4, 5, 6)]\n string after = \"[not an array]\"\n }}"
        ));
    }

    #[test]
    fn reads_hold_a_window_of_tokens_across_rollback() {
        // Tokens are released as the parser consumes them, except where a
        // variant selection entry may roll back; recovery and diagnostics
        // match the eager parse, here with an entry that rolls back (`bad`)
        // after many released tokens.
        let mut source = String::from("#usda 1.0\n");
        for i in 0..200 {
            source.push_str(&format!(
                "def \"P{i}\" (\n    variants = {{ string look = \"a\"\n shape = \"b\"\n \"q\" = \"c\" }}\n) {{\n    int a = {i}\n    token t = \"x\"\n}}\n"
            ));
            if i == 150 {
                source.push_str("over \"Bad\" ( variants = { bad } ) {}\n");
            }
        }
        let stats = compare(&source);
        let window = 2 * crate::usda::token_source::RELEASE_AFTER;
        assert!(stats.tokens <= window, "{stats:?}");
    }

    #[test]
    fn prims_lowered_as_they_close_keep_diagnostics_in_source_order() {
        // Lowering reports escapes that are not UTF-8, in names and
        // strings, and malformed
        // splines; reading lowers each prim as it closes, yet reports what
        // lowering the whole tree reports, in the same order.
        let source = r#"#usda 1.0
(
    doc = "layer \xff"
)
def "A\xf1" (
    doc = "prim \xfe"
    references = @@@a\@@@b@@@
) {
    int i.spline = { 1: 2 }
    def "B\xf2" {
        string s = "\xfd"
        double d.spline = { bad }
    }
    variantSet "v" = {
        "x" ( doc = "branch \xfc" ) {
            def "C\xf3" { custom string t = "\xfb"; }
        }
    }
    rel r = </A>
    string after = "\xfa"
}
def "D\xf4" {}
"#;
        compare(source);
        let store = InMemoryStore::default();
        let imported = read_usda(
            source,
            LayerId(1),
            store.tokens(),
            store.paths(),
            &mut NoAssets,
        );
        assert_eq!(
            imported.lower_diagnostics.len(),
            12,
            "{:#?}",
            imported.lower_diagnostics
        );
    }

    #[test]
    fn large_point_arrays_do_not_expand_the_structural_tree() {
        let mut source = String::from("#usda 1.0\ndef Mesh \"A\" { point3f[] points = [");
        for _ in 0..100_000 {
            source.push_str("(1, 2, 3),");
        }
        source.push_str("]\n}\n");
        let store = InMemoryStore::default();
        let imported = read_usda(
            &source,
            LayerId(1),
            store.tokens(),
            store.paths(),
            &mut NoAssets,
        );
        assert!(imported.parse_diagnostics.is_empty());
        assert!(imported.lower_diagnostics.is_empty());
        assert!(imported.emitted.diagnostics.is_empty());
        assert_eq!(imported.stats.numeric_elements, 100_000);
        assert!(imported.stats.syntax_nodes < 30, "no element CST nodes");
        assert!(imported.stats.tokens < 30, "no retained element tokens");
        let points = &imported
            .emitted
            .layer
            .prims()
            .values()
            .find(|prim| !prim.properties.is_empty())
            .unwrap()
            .properties[0]
            .spec
            .default;
        let Some(layerstack::Value::TypedArray(array)) = points else {
            panic!("native buffer")
        };
        assert_eq!(array.len(), 100_000);
        assert_eq!(array.capacity(), 100_000, "compact the final buffer");
    }

    /// A source past the reader's `u32` offsets is refused before it is
    /// lexed; the guard is tested by length, as no test allocates 4 GiB.
    #[test]
    fn sources_past_the_offset_range_are_refused_before_lexing() {
        assert!(!crate::usda::too_large(crate::usda::MAX_SOURCE_LEN));
        // A document read of one fails as a source the reader cannot take.
        assert_eq!(
            crate::read_kind(&crate::LayerReadError::UsdaTooLarge { len: 0 }),
            crate::IoErrorKind::Unsupported
        );
        let Some(len) = crate::usda::MAX_SOURCE_LEN.checked_add(1) else {
            // A 32-bit `usize` holds no longer source.
            return;
        };
        assert!(crate::usda::too_large(len));
        let (tokens, paths) = (TokenInterner::default(), PathInterner::default());
        let mut resolver = NoAssets;
        let import =
            crate::usda::emit::LayerImport::new(LayerId(1), &tokens, &paths, &mut resolver, None);
        let read = too_large_read(len, import);
        assert!(read.is_rejected());
        assert!(read.has_errors());
        assert_eq!(
            crate::usda::too_large_error(len),
            crate::LayerReadError::UsdaTooLarge { len }
        );
    }
}
