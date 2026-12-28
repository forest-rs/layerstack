// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Emits layerstack [`Layer`] / [`PrimSpec`] from a USDA AST.
//!
//! This module converts the typed AST (produced by [`crate::usda::lower`]) into
//! the layerstack document model for composition. It is the final stage of
//! the USDA pipeline: `source → lexer → CST → AST → emit`.
//!
//! Asset path resolution (sublayer includes, references, payloads) is
//! delegated to the caller via the [`AssetResolver`] trait, keeping this
//! module `no_std` compatible.
//!
//! Layers OpenUSD refuses to open are reported as described under
//! [Rejected layers](crate::usda#rejected-layers).
//!
//! [`Layer`]: layerstack::Layer
//! [`PrimSpec`]: layerstack::PrimSpec

use alloc::borrow::Cow;
use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::hash::Hash;
use layerstack::entries;

use hashbrown::HashSet;
use layerstack::doc::{
    FieldEntry, FieldValue, Layer, LayerId, LayerOffset, PrimSpec, Reference, ReferenceSource,
    Specifier, SublayerEntry, Value, VariantSets, VariantSpec,
};
use layerstack::interner::{TokenId, TokenInterner};
use layerstack::listop::ListOp;
use layerstack::path::{Path, PathId, PathInterner, PropertyPath, TargetPath};
use layerstack::property::{PropertyEntry, PropertyKind, PropertySpec, Variability};
use layerstack::spec_path::VariantSelectionSite;
use layerstack::variable_expression::is_expression;
use layerstack::{
    ArrayEdit, ArrayEditOp, ArrayEditOperand, ArrayIndex, AssetResolveError, AssetResolver,
    MetadataField, MetadataTarget, MetadataType, PropertyType, ReferenceTarget, ResolvedAsset,
    SchemaRegistry, SharedVec, StringArray, TypedArray,
};
use smallvec::SmallVec;

use crate::usda::Span;
use crate::usda::ast;
use crate::usda::diagnostic::Diagnostic;
use crate::usda::lower::{
    PropertyTail, anchor_bracketed, has_prim_variant_selection, split_property_tail,
};
use crate::usda::metadata::{MetadataRejection, MetadataValueError};
use crate::usda::numeric::{convert_scalar, dimensioned_value, element_type_hint};
use crate::usda::read::PreparedValues;
use crate::usda::writer::is_identifier;
use layerstack::value_type::ValueType;

/// Preserve the first occurrence of a child without a quadratic scan
/// under wide prims. A short child list needs no separate index.
#[derive(Default)]
struct ChildNames(Option<HashSet<TokenId>>);

impl ChildNames {
    fn append(&mut self, children: &mut Vec<TokenId>, name: TokenId) {
        let fresh = if children.len() < 16 {
            !children.contains(&name)
        } else {
            self.0
                .get_or_insert_with(|| children.iter().copied().collect())
                .insert(name)
        };
        if fresh {
            children.push(name);
        }
    }
}

/// Validated absolute targets of the current relationship. Source slices
/// identify their occurrences even when grammar recovery skips an entry.
/// Only the last parent is cached across statements.
#[derive(Default)]
struct ParsedTargets<'a> {
    paths: Vec<crate::usda::lower::OrdinaryPath<'a>>,
    parent: Option<(&'a str, PathId)>,
    parent_segments: Vec<TokenId>,
}

impl ParsedTargets<'_> {
    fn intern(
        &mut self,
        authored: &[&str],
        tokens: &TokenInterner,
        paths: &PathInterner,
    ) -> Option<Vec<TargetPath>> {
        if self.paths.is_empty()
            || self.paths.len() != authored.len()
            || !self
                .paths
                .iter()
                .zip(authored)
                .all(|(parsed, text)| core::ptr::eq(parsed.text, *text))
        {
            return None;
        }

        let mut targets = Vec::with_capacity(authored.len());
        for path in &self.paths {
            // The root is its own spelling; other parents end just before
            // the slash introducing the leaf.
            let prefix = if path.leaf_start == 1 {
                "/"
            } else {
                &path.text[..path.leaf_start - 1]
            };
            let parent = match self.parent {
                Some((previous, id)) if previous == prefix => id,
                _ => {
                    self.parent_segments.clear();
                    if prefix != "/" {
                        self.parent_segments
                            .extend(prefix[1..].split('/').map(|name| tokens.intern(name)));
                    }
                    let id = paths.intern_segments(&self.parent_segments);
                    self.parent = Some((prefix, id));
                    id
                }
            };
            let leaf = tokens.intern(&path.text[path.leaf_start..path.prim_end]);
            let prim = paths.intern_child(parent, leaf);
            targets.push(if path.prim_end == path.text.len() {
                TargetPath::Prim(prim)
            } else {
                let name = tokens.intern(&path.text[path.prim_end + 1..]);
                TargetPath::Property(PropertyPath::new(prim, name))
            });
        }
        Some(targets)
    }
}

struct PrimFrame {
    id: PathId,
    parent_len: usize,
    spec: PrimSpec,
    names: ChildNames,
}

/// Emits closed statements as the grammar reads them. The open namespace
/// owns the unfinished prim specs; variant sets arrive as complete statements
/// because an empty branch name invalidates the whole set.
pub(crate) struct LayerImport<'a> {
    ctx: EmitCtx<'a>,
    layer: Layer,
    root_children: Vec<TokenId>,
    path: String,
    frames: Vec<PrimFrame>,
    /// Depth below an invalid name and its diagnostic, whose span ends
    /// when that prim closes. Its subtree still gets parsed and lowered.
    ignored: Option<(usize, usize)>,
}

impl<'a> LayerImport<'a> {
    pub(crate) fn new(
        layer_id: LayerId,
        tokens: &'a TokenInterner,
        paths: &'a PathInterner,
        resolver: &'a mut dyn AssetResolver,
        registry: Option<&'a SchemaRegistry>,
    ) -> Self {
        Self {
            ctx: EmitCtx::new(layer_id, tokens, paths, resolver, registry),
            layer: Layer::new(layer_id),
            root_children: Vec::new(),
            path: String::new(),
            frames: Vec::new(),
            ignored: None,
        }
    }

    pub(crate) fn metadata(&mut self, metadata: &[ast::LayerMeta<'_>]) {
        self.ctx.layer_metadata(metadata, &mut self.layer);
    }

    pub(crate) fn begin(&mut self, prim: &ast::Prim<'_>) {
        if let Some((depth, _)) = &mut self.ignored {
            *depth += 1;
            return;
        }
        if !self.ctx.admits_prim_name(prim) {
            self.ignored = Some((1, self.ctx.diagnostics.len() - 1));
            return;
        }
        let name = self.ctx.tokens.intern(&prim.name);
        let parent = if let Some(frame) = self.frames.last_mut() {
            frame.names.append(&mut frame.spec.authored_children, name);
            frame.id
        } else {
            self.root_children.push(name);
            self.ctx.paths.intern(Path::root())
        };
        self.frames.push(self.ctx.begin_prim(
            prim,
            PrimPlace { parent, name },
            &mut self.path,
            &[],
        ));
    }

    pub(crate) fn arrays(&mut self) -> &mut PreparedValues {
        &mut self.ctx.arrays
    }

    pub(crate) fn target(&mut self, path: crate::usda::lower::OrdinaryPath<'a>) {
        self.ctx.targets.paths.push(path);
    }

    pub(crate) fn statement(&mut self, child: &ast::PrimChild<'_>) {
        if self.ignored.is_none() {
            self.ctx.emit_child(
                child,
                self.frames.last_mut().expect("open prim"),
                &mut self.path,
                &[],
                &mut self.layer,
            );
        }
        self.ctx.arrays.finish_statement();
        self.ctx.targets.paths.clear();
    }

    pub(crate) fn end(&mut self, end: u32) {
        if let Some((depth, diagnostic)) = &mut self.ignored {
            *depth -= 1;
            if *depth == 0 {
                self.ctx.diagnostics[*diagnostic].span.end = end;
                self.ignored = None;
            }
            return;
        }
        let frame = self.frames.pop().expect("open prim");
        self.path.truncate(frame.parent_len);
        self.layer.insert_prim(frame.id, frame.spec);
    }

    pub(crate) fn finish(mut self, order: Option<&[Cow<'_, str>]>) -> EmitResult {
        let root = self.ctx.paths.intern(Path::root());
        let layer = self
            .ctx
            .finish_layer(self.layer, root, self.root_children, order);
        self.ctx.finish(layer)
    }
}

/// Result of emitting a single USDA layer.
#[derive(Debug)]
#[non_exhaustive]
pub struct EmitResult {
    /// The emitted layer.
    pub layer: Layer,
    /// Any layers produced by resolving asset paths (sublayers, references,
    /// payloads). The caller should insert these into their store.
    pub resolved_layers: Vec<Layer>,
    /// Diagnostics from the emit pass.
    pub diagnostics: Vec<Diagnostic>,
    /// Whether OpenUSD's text parser rejects the layer as a whole (see
    /// [Rejected layers](crate::usda#rejected-layers)); `diagnostics` say why.
    pub rejected: bool,
}

/// Converts a parsed AST layer into a layerstack [`Layer`].
///
/// The caller provides:
/// - `ast`: the parsed AST layer
/// - `layer_id`: the [`LayerId`] to assign to the emitted layer
/// - `tokens`: shared token interner (mutated to intern new tokens)
/// - `paths`: shared path interner (mutated to intern new paths)
/// - `resolver`: an [`AssetResolver`] for resolving sublayer/reference/payload
///   asset paths into [`LayerId`]s
///
/// Returns an [`EmitResult`] with the emitted layer, any newly resolved layers,
/// and diagnostics.
pub fn emit(
    ast: &ast::Layer<'_>,
    layer_id: LayerId,
    tokens: &TokenInterner,
    paths: &PathInterner,
    resolver: &mut dyn AssetResolver,
) -> EmitResult {
    emit_ast(
        ast,
        layer_id,
        tokens,
        paths,
        resolver,
        None,
        PreparedValues::default(),
        None,
    )
}

/// Emits USDA with caller-registered metadata types and spec targets.
///
/// The registry must use `tokens`' interner. It types the fields its plugins
/// declare as the built-in fields are typed ([`crate::usda::metadata`]): a statement
/// of a field registered for its kind of spec converts to the field's type,
/// and a literal the type cannot hold rejects the layer with a diagnostic
/// ([`crate::usda::metadata::MetadataRejection`]); a field registered only for other
/// kinds of spec keeps its literal's own type. Registered defaults remain
/// registry data; importing never authors them. Asset resolution remains
/// caller-owned, including recursively emitted layers.
///
/// Spec: AOUSD Core §7.4 (metadata), §6.2–6.6 (typed values), §16.2 (USDA).
pub fn emit_with_registry(
    ast: &ast::Layer<'_>,
    layer_id: LayerId,
    tokens: &TokenInterner,
    paths: &PathInterner,
    resolver: &mut dyn AssetResolver,
    registry: &SchemaRegistry,
) -> EmitResult {
    emit_ast(
        ast,
        layer_id,
        tokens,
        paths,
        resolver,
        Some(registry),
        PreparedValues::default(),
        None,
    )
}

/// The field `key` that reading `statements`, USDA metadata statements of
/// that field (`key = 1.5`, `prepend key = ["a", "b"]`), gives a layer;
/// `None` when they do not read cleanly.
///
/// OpenUSD keeps metadata no schema registers as an `SdfUnregisteredValue`
/// holding the text of its value as its text parser read it
/// (`textParserHelpers.cpp`), a list op as a list of such texts; a crate
/// file stores that text (`crateFile.cpp`), and the text writer writes it
/// back as it is. A crate reader reads the text with this, so that the
/// layer holds what reading OpenUSD's USDA of the crate file would give,
/// with the same conversions as [`read_usda`](crate::usda::read_usda).
///
/// Spec: AOUSD Core §7.4 (metadata fields), §16.2 (USDA).
#[must_use]
pub fn metadata_from_text(
    key: &str,
    statements: &str,
    tokens: &TokenInterner,
    paths: &PathInterner,
) -> Option<FieldValue> {
    /// Metadata statements name no assets.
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
    let source = format!("#usda 1.0\n(\n{statements}\n)\n");
    let parsed = crate::usda::parser::parse(&source);
    if !parsed.diagnostics.is_empty() {
        return None;
    }
    let emitted = emit(&parsed.layer, LayerId(0), tokens, paths, &mut NoAssets);
    if !emitted.diagnostics.is_empty() || emitted.rejected {
        return None;
    }
    emitted.layer.metadata(tokens.intern(key)).cloned()
}

pub(super) fn emit_ast(
    ast: &ast::Layer<'_>,
    layer_id: LayerId,
    tokens: &TokenInterner,
    paths: &PathInterner,
    resolver: &mut dyn AssetResolver,
    registry: Option<&SchemaRegistry>,
    arrays: PreparedValues,
    parent: Option<PathId>,
) -> EmitResult {
    let mut ctx = EmitCtx::new(layer_id, tokens, paths, resolver, registry);
    ctx.arrays = arrays;
    let layer = ctx.emit_layer(ast, parent);
    ctx.finish(layer)
}

// ── Internal context ────────────────────────────────────────────────────

struct EmitCtx<'a> {
    registry: Option<&'a SchemaRegistry>,
    targets: ParsedTargets<'a>,
    arrays: PreparedValues,
    tokens: &'a TokenInterner,
    paths: &'a PathInterner,
    resolver: &'a mut dyn AssetResolver,
    /// Whether arcs inside variant branches are left for composition to
    /// resolve ([`AssetResolver::defers_variant_arcs`]).
    defer_variant_arcs: bool,
    layer_id: LayerId,
    resolved_layers: Vec<Layer>,
    diagnostics: Vec<Diagnostic>,
    /// Why values being converted could not take their declared type; the
    /// caller that owns the value reports them (see [`EmitCtx::checked`]).
    rejections: Vec<String>,
    /// Whether the layer is rejected (see [`EmitResult::rejected`]).
    rejected: bool,
    /// Whether a prim or variant spec authors a reference or payload.
    emitted_arcs: bool,
    /// The attribute types the layer has declared so far, each built once
    /// and shared by the attributes declaring it (a text or matrix type
    /// keeps its zero in an allocation; see [`PropertyType`]); at most
    /// [`PROPERTY_TYPES_SHARED`].
    property_types: Vec<PropertyType>,
}

/// How many attribute types one layer's attributes share
/// ([`EmitCtx::property_types`]): layers declare a few dozen at most, and a
/// layer declaring more builds the rest per attribute.
const PROPERTY_TYPES_SHARED: usize = 64;

impl<'a> EmitCtx<'a> {
    fn new(
        layer_id: LayerId,
        tokens: &'a TokenInterner,
        paths: &'a PathInterner,
        resolver: &'a mut dyn AssetResolver,
        registry: Option<&'a SchemaRegistry>,
    ) -> Self {
        Self {
            tokens,
            paths,
            defer_variant_arcs: resolver.defers_variant_arcs(),
            resolver,
            layer_id,
            resolved_layers: Vec::new(),
            diagnostics: Vec::new(),
            rejections: Vec::new(),
            rejected: false,
            arrays: PreparedValues::default(),
            targets: ParsedTargets::default(),
            registry,
            emitted_arcs: false,
            property_types: Vec::new(),
        }
    }

    fn finish(self, layer: Layer) -> EmitResult {
        EmitResult {
            layer,
            resolved_layers: self.resolved_layers,
            diagnostics: self.diagnostics,
            rejected: self.rejected,
        }
    }

    /// Reports scene description OpenUSD's text parser rejects, which
    /// rejects the layer.
    fn reject(&mut self, span: Span, message: String) {
        self.diagnostics.push(Diagnostic::error(span, message));
        self.rejected = true;
    }

    // ── Layer ────────────────────────────────────────────────────────

    fn emit_layer(&mut self, ast: &ast::Layer<'_>, parent: Option<PathId>) -> Layer {
        let mut layer = Layer::new(self.layer_id);

        self.layer_metadata(&ast.metadata, &mut layer);

        // Process root prims.
        // An edited child must anchor relative targets at its authored
        // parent (AOUSD Core §8), even when emitted in isolation.
        let root_path_id = parent.unwrap_or_else(|| self.paths.intern(Path::root()));

        // Collect root children for a pseudo root prim if needed.
        let mut root_children = Vec::with_capacity(ast.prims.len());
        // The text of the path of the prim being emitted, which anchors the
        // relative paths it authors: each prim's name is pushed while it is.
        let mut prim_path = parent
            .filter(|&p| self.paths.parent(p).is_some())
            .map(|p| self.paths.display(p, self.tokens))
            .unwrap_or_default();
        for prim in &ast.prims {
            if !self.admits_prim_name(prim) {
                continue;
            }
            let name_tok = self.tokens.intern(&prim.name);
            root_children.push(name_tok);
            self.emit_prim(
                prim,
                PrimPlace {
                    parent: root_path_id,
                    name: name_tok,
                },
                &mut prim_path,
                &[],
                &mut layer,
            );
        }

        self.finish_layer(
            layer,
            root_path_id,
            root_children,
            ast.root_prim_order.as_deref(),
        )
    }

    fn layer_metadata(&mut self, metadata: &[ast::LayerMeta<'_>], layer: &mut Layer) {
        for meta in metadata {
            match meta {
                ast::LayerMeta::SubLayers(items) => {
                    for item in items {
                        let offset = LayerOffset {
                            offset: item.offset.unwrap_or(0.0),
                            scale: item.scale.unwrap_or(1.0),
                        };
                        // A sublayer that does not resolve keeps its place;
                        // composition reports it (AOUSD Core §10.3.1, §10.6;
                        // OpenUSD `PcpErrorInvalidSublayerPath`).
                        let Some(resolved) = self.resolve_asset(&item.asset) else {
                            layer
                                .sublayers_mut()
                                .push(SublayerEntry::unresolved(&*item.asset, offset));
                            continue;
                        };
                        layer.sublayers_mut().push(SublayerEntry::with_asset(
                            resolved.layer_id,
                            &*item.asset,
                            offset,
                        ));
                        if let Some(sub_layer) = resolved.layer {
                            self.resolved_layers.push(sub_layer);
                        }
                    }
                }
                ast::LayerMeta::Relocates(entries) => {
                    // The statement authors the field, an empty one for
                    // `relocates = {}` (`SdfLayer::HasRelocates`).
                    let _ = layer.relocates_mut();
                    for entry in entries {
                        // OpenUSD names the source path in both messages.
                        // Spec: `SdfSchema::IsValidRelocatesSourcePath`.
                        if has_variant_selection(entry.source) {
                            self.reject(
                                entry.span,
                                format!("'{}' is not a valid relocates source path", entry.source),
                            );
                            continue;
                        }
                        if has_variant_selection(entry.target) {
                            self.reject(
                                entry.span,
                                format!("'{}' is not a valid relocates target path", entry.source),
                            );
                            continue;
                        }
                        if let Some(relocate) = self.emit_relocate(entry) {
                            layer.relocates_mut().push(relocate);
                        }
                    }
                }
                ast::LayerMeta::Doc(doc) => {
                    // Spec: AOUSD Core §7.6.1.5.1 (`documentation`).
                    let key = self.tokens.intern("documentation");
                    entries::set_field(
                        layer.metadata_fields_mut(),
                        key,
                        FieldValue::Value(Value::String(Arc::from(&**doc))),
                    );
                }
                ast::LayerMeta::Custom(entry) if entry.key == "defaultPrim" => {
                    // Spec: AOUSD Core §7.6.1.2.3 (`defaultPrim: token`),
                    // authored as a quoted string in USDA layer metadata.
                    let name = match &entry.value {
                        ast::MetadataValue::Value(ast::Value::String(name)) => Some(&**name),
                        ast::MetadataValue::String(name) => Some(name.as_str()),
                        _ => None,
                    };
                    if let Some(name) = name {
                        layer.set_default_prim(Some(self.tokens.intern(name)));
                    }
                }
                ast::LayerMeta::Custom(entry) => {
                    // Spec: AOUSD Core §7.6.1 (layer spec fields), §12.2.7.
                    self.emit_metadata_entry(
                        entry,
                        layer.metadata_fields_mut(),
                        MetadataTarget::Layer,
                    );
                }
            }
        }
    }

    fn finish_layer(
        &mut self,
        mut layer: Layer,
        root_path_id: PathId,
        root_children: Vec<TokenId>,
        order: Option<&[Cow<'_, str>]>,
    ) -> Layer {
        // If there are root prims, create a root prim spec to hold children
        // and any root ordering.
        if !root_children.is_empty() || order.is_some() {
            let mut root_spec = PrimSpec::default().with_children(root_children);
            if let Some(order) = order {
                root_spec = root_spec
                    .with_prim_order(order.iter().map(|n| self.tokens.intern(n)).collect());
            }
            layer.insert_prim(root_path_id, root_spec);
        }

        if self.defer_variant_arcs {
            let resolved = layerstack::resolve_selected_deferred_arcs(
                &mut layer,
                self.resolver,
                self.tokens,
                self.paths,
            );
            self.resolved_layers.extend(resolved);
        }
        if !self.emitted_arcs {
            layer.note_no_reference_arcs();
        }
        layer
    }

    // ── Prims ────────────────────────────────────────────────────────

    /// Whether `prim`'s name is an identifier, which its spec can be placed
    /// at; any other name (empty, holding `/`, a space or a control
    /// character) rejects the layer, as OpenUSD's text parser rejects it
    /// (`'' is not a valid prim name`, `_CreatePrimSpec`,
    /// `pxr/usd/sdf/textParserHelpers.cpp`: `SdfPath::IsValidIdentifier`).
    ///
    /// Spec: AOUSD Core §7.3.3 (prim names are identifiers), §8 (paths).
    fn admits_prim_name(&mut self, prim: &ast::Prim<'_>) -> bool {
        // The name's escapes are evaluated (`def "\\x41"` is `A`) before it
        // is checked, as OpenUSD's parser checks the evaluated string.
        if !is_identifier(&prim.name) {
            let message = format!("'{}' is not a valid prim name", prim.name);
            self.reject(prim.span, message);
            return false;
        }
        true
    }

    /// Emits `prim`, the child `place` of its parent, whose path's text
    /// `prim_path` holds; `prim_path` holds the prim's while it is emitted.
    fn emit_prim(
        &mut self,
        prim: &ast::Prim<'_>,
        place: PrimPlace,
        prim_path: &mut String,
        outer_variant_sites: &[VariantSelectionSite],
        layer: &mut Layer,
    ) {
        let mut frame = self.begin_prim(prim, place, prim_path, outer_variant_sites);
        for child in &prim.children {
            self.emit_child(child, &mut frame, prim_path, outer_variant_sites, layer);
        }
        prim_path.truncate(frame.parent_len);
        layer.insert_prim(frame.id, frame.spec);
    }

    fn begin_prim(
        &mut self,
        prim: &ast::Prim<'_>,
        place: PrimPlace,
        prim_path: &mut String,
        outer_variant_sites: &[VariantSelectionSite],
    ) -> PrimFrame {
        let parent_len = prim_path.len();
        prim_path.push('/');
        prim_path.push_str(&prim.name);
        let path_id = self.paths.intern_child(place.parent, place.name);

        let mut spec = PrimSpec::default().with_outer_variant_sites(outer_variant_sites.to_vec());
        spec.specifier = Some(convert_specifier(prim.specifier));
        spec.type_name = prim.type_name.as_deref().map(|t| self.tokens.intern(t));

        // Process prim metadata.
        self.emit_prim_metadata(&prim.metadata, prim_path, outer_variant_sites, &mut spec);

        PrimFrame {
            id: path_id,
            parent_len,
            spec,
            names: ChildNames::default(),
        }
    }

    fn emit_child(
        &mut self,
        child: &ast::PrimChild<'_>,
        frame: &mut PrimFrame,
        prim_path: &mut String,
        outer_variant_sites: &[VariantSelectionSite],
        layer: &mut Layer,
    ) {
        match child {
            ast::PrimChild::Attribute(attr) => {
                self.emit_attribute(attr, &mut frame.spec.properties, prim_path);
            }
            ast::PrimChild::Relationship(rel) => {
                self.emit_relationship(
                    rel,
                    &mut frame.spec.properties,
                    prim_path,
                    outer_variant_sites,
                );
            }
            ast::PrimChild::Prim(child_prim) => {
                if !self.admits_prim_name(child_prim) {
                    return;
                }
                let child_name = self.tokens.intern(&child_prim.name);
                frame
                    .names
                    .append(&mut frame.spec.authored_children, child_name);
                let place = PrimPlace {
                    parent: frame.id,
                    name: child_name,
                };
                self.emit_prim(child_prim, place, prim_path, outer_variant_sites, layer);
            }
            ast::PrimChild::VariantSet(vs) => {
                self.emit_variant_set(
                    vs,
                    frame.id,
                    prim_path,
                    outer_variant_sites,
                    &mut frame.spec.rare_mut().variant_sets,
                    layer,
                );
            }
            ast::PrimChild::ReorderNameChildren(names) => {
                frame.spec.rare_mut().prim_order =
                    Some(names.iter().map(|n| self.tokens.intern(n)).collect());
            }
            ast::PrimChild::ReorderProperties(names) => {
                // Spec: AOUSD Core §7.6.2.2.2 (`propertyChildren`); the
                // `reorder properties` statement authors `propertyOrder`.
                frame.spec.rare_mut().property_order =
                    Some(names.iter().map(|n| self.tokens.intern(n)).collect());
            }
        }
    }

    /// Interns the absolute prim path `text`, as interning its parsed
    /// [`Path`] does (its names' tokens, then the path and its ancestors),
    /// without building the `Path`: each name's path from its parent's
    /// ([`PathInterner::intern_child`]). `None` when `text` does not parse.
    fn intern_prim_path(&self, text: &str) -> Option<PathId> {
        let names = text.strip_prefix('/')?;
        let mut path = self.paths.intern(Path::root());
        if names.is_empty() {
            return Some(path);
        }
        let mut tokens = SmallVec::<[TokenId; 16]>::new();
        for name in names.split('/') {
            if name.is_empty() {
                return None;
            }
            tokens.push(self.tokens.intern(name));
        }
        for name in tokens {
            path = self.paths.intern_child(path, name);
        }
        Some(path)
    }

    fn variant_site(
        &self,
        host_path: PathId,
        set: TokenId,
        variant: TokenId,
    ) -> VariantSelectionSite {
        VariantSelectionSite {
            host_path,
            set,
            variant,
        }
    }

    // ── Prim metadata ───────────────────────────────────────────────

    /// Emits `metadata` of the prim at `prim_path` into `spec`, the prim
    /// spec inside the variant branches `sites`.
    fn emit_prim_metadata(
        &mut self,
        metadata: &[ast::PrimMeta<'_>],
        prim_path: &str,
        sites: &[VariantSelectionSite],
        spec: &mut PrimSpec,
    ) {
        for meta in metadata {
            match meta {
                ast::PrimMeta::References(arc) => {
                    self.emitted_arcs = true;
                    let statement = self.emit_arc_listop(arc, "Reference", !sites.is_empty());
                    set_statement(spec.references.make_mut(), arc.kind, statement);
                }
                ast::PrimMeta::Payload(arc) => {
                    self.emitted_arcs = true;
                    let statement = self.emit_arc_listop(arc, "Payload", !sites.is_empty());
                    set_statement(spec.payloads.make_mut(), arc.kind, statement);
                }
                ast::PrimMeta::Inherits(paths) => {
                    let statement = self.emit_path_listop(paths, prim_path, sites, "Inherit");
                    set_statement(spec.rare_mut().inherits.make_mut(), paths.kind, statement);
                }
                ast::PrimMeta::Specializes(paths) => {
                    let statement = self.emit_path_listop(paths, prim_path, sites, "Specializes");
                    set_statement(
                        spec.rare_mut().specializes.make_mut(),
                        paths.kind,
                        statement,
                    );
                }
                ast::PrimMeta::Variants(selections) => {
                    for sel in selections {
                        let set_tok = self.tokens.intern(&sel.set_name);
                        let branch_tok = self.tokens.intern(&sel.branch_name);
                        spec.rare_mut()
                            .variant_selections
                            .insert(set_tok, branch_tok);
                    }
                }
                ast::PrimMeta::VariantSets(listop) => {
                    let names = self.emit_name_listop(listop);
                    declare_listed_sets(&names, &mut spec.rare_mut().variant_sets);
                    set_statement(
                        spec.rare_mut().variant_set_names.make_mut(),
                        listop.kind,
                        names,
                    );
                }
                // `instanceable` and `active` have members of their own,
                // and `typeName` is the spec's type; each reads as its
                // field's type (`instanceable = 0` is `false`).
                ast::PrimMeta::Custom(entry) if matches!(entry.key, "instanceable" | "active") => {
                    match self.metadata_entry(entry, MetadataTarget::Prim) {
                        Some((_, FieldValue::Value(Value::Bool(b)))) if entry.key == "active" => {
                            spec.active = Some(b);
                        }
                        Some((_, FieldValue::Value(Value::Bool(b)))) => spec.instanceable = Some(b),
                        Some((key, value)) => entries::set_field(&mut spec.fields, key, value),
                        None => {}
                    }
                }
                ast::PrimMeta::Custom(entry) if entry.key == "typeName" => {
                    let token = MetadataType::Value(ValueType::Token);
                    match crate::usda::metadata::typed(
                        &entry.value,
                        entry.op,
                        token,
                        self.tokens,
                        &mut |_| Value::Null,
                    ) {
                        Ok(FieldValue::Value(Value::Token(name))) => spec.type_name = Some(name),
                        Ok(_) => {}
                        Err(error) => {
                            let rejection = MetadataRejection {
                                field: "typeName".into(),
                                target: MetadataTarget::Prim,
                                value_type: Some(token),
                                error,
                            };
                            self.diagnostics.push(
                                Diagnostic::error(entry.span, format!("{rejection}"))
                                    .with_metadata(rejection),
                            );
                            self.rejected = true;
                        }
                    }
                }
                ast::PrimMeta::Kind(_) | ast::PrimMeta::Doc(_) | ast::PrimMeta::Custom(_) => {
                    self.emit_plain_prim_meta(meta, &mut spec.fields);
                }
            }
        }
    }

    /// Emits a prim metadata entry that has no dedicated [`PrimSpec`]
    /// member (`kind`, `doc`, `comment`, `apiSchemas`, `customData`,
    /// `hidden`, …) into `fields`.
    ///
    /// Spec: AOUSD Core §7.6.2 (prim spec fields).
    fn emit_plain_prim_meta(&mut self, meta: &ast::PrimMeta<'_>, fields: &mut Vec<FieldEntry>) {
        match meta {
            ast::PrimMeta::Kind(kind) => {
                // Spec: AOUSD Core §7.6.2.4.4 (`kind: token`).
                let key = self.tokens.intern("kind");
                let val = self.tokens.intern(kind);
                entries::set_field(fields, key, FieldValue::Value(Value::Token(val)));
            }
            ast::PrimMeta::Doc(doc) => {
                // Spec: AOUSD Core §7.6.2.5.4 (`documentation`).
                let key = self.tokens.intern("documentation");
                entries::set_field(
                    fields,
                    key,
                    FieldValue::Value(Value::String(Arc::from(&**doc))),
                );
            }
            ast::PrimMeta::Custom(entry) => {
                self.emit_metadata_entry(entry, fields, MetadataTarget::Prim);
            }
            ast::PrimMeta::References(_)
            | ast::PrimMeta::Inherits(_)
            | ast::PrimMeta::Specializes(_)
            | ast::PrimMeta::Payload(_)
            | ast::PrimMeta::Variants(_)
            | ast::PrimMeta::VariantSets(_) => {}
        }
    }

    /// Emits one generic metadata statement into `fields`, those of a
    /// spec of `target` (a variant's as a prim's, see
    /// [`crate::usda::metadata`]).
    ///
    /// A field registered for `target` — built in or in the registry,
    /// alike ([`MetadataField::lookup`]) — reads its value as its type, so
    /// `interpolation = "vertex"` is a token and `metersPerUnit = 1` a
    /// double, and a literal it cannot hold rejects the layer
    /// ([`MetadataRejection`]); so does a key that is a field of the spec
    /// but not metadata. Any other key keeps its literal's own type, as
    /// OpenUSD keeps such a field's text. Each list-op statement of a
    /// field sets its own list of the field's list op ([`set_statement`]).
    ///
    /// Spec: AOUSD Core §7.4 (metadata fields), §12.2.6 (list ops).
    /// OpenUSD: `_KeyValueMetadataStart` and `_KeyValueMetadataEnd`
    /// (`pxr/usd/sdf/textParserHelpers.cpp`).
    fn emit_metadata_entry(
        &mut self,
        entry: &ast::MetadataEntry<'_>,
        fields: &mut Vec<FieldEntry>,
        target: MetadataTarget,
    ) {
        let Some((key, value)) = self.metadata_entry(entry, target) else {
            return;
        };
        if value.is_list_op() {
            self.check_empty_edit(
                entry.span,
                entry.key,
                entry.op,
                field_list_op_is_empty(&value),
            );
        }
        match entries::field_mut(fields, key) {
            Some(existing) if value.is_list_op() => {
                if !set_field_list_op(existing, entry.op, value) {
                    self.diagnostics.push(Diagnostic::error(
                        entry.span,
                        format!(
                            "`{}` list op statements disagree on type; ignored",
                            entry.key
                        ),
                    ));
                }
            }
            Some(existing) => *existing = value,
            None => entries::set_field(fields, key, value),
        }
    }

    /// The field and value of one generic metadata statement on a spec of
    /// `target` (see [`Self::emit_metadata_entry`]); `None` when it gives
    /// none, with the reason reported.
    fn metadata_entry(
        &mut self,
        entry: &ast::MetadataEntry<'_>,
        target: MetadataTarget,
    ) -> Option<(TokenId, FieldValue)> {
        let key_name = match entry.key {
            // `doc` is the USDA spelling of the `documentation` field.
            "doc" => "documentation",
            key => key,
        };
        let key = self.tokens.intern(key_name);
        let reject = |ctx: &mut Self, value_type, error| {
            let rejection = MetadataRejection {
                field: key_name.into(),
                target,
                value_type,
                error,
            };
            ctx.diagnostics.push(
                Diagnostic::error(entry.span, format!("{rejection}")).with_metadata(rejection),
            );
            ctx.rejected = true;
        };
        // Two fields USDA spells with an identifier of their own, not a
        // value: `symmetryFunction`, any identifier or none at all, and an
        // attribute's `displayUnit`, the name of one of OpenUSD's units.
        // Both are kept as tokens. OpenUSD: `SymmetryFunctionMetadata` and
        // `DisplayUnitMetadata` (`pxr/usd/sdf/textFileFormatParser.h`),
        // `SdfGetUnitFromName` (`pxr/usd/sdf/types.cpp`).
        if key_name == "symmetryFunction"
            || (key_name == "displayUnit" && target == MetadataTarget::Attribute)
        {
            let name = match &entry.value {
                ast::MetadataValue::Value(ast::Value::Identifier(name))
                    if key_name == "symmetryFunction" || DISPLAY_UNITS.contains(name) =>
                {
                    *name
                }
                ast::MetadataValue::None if key_name == "symmetryFunction" => "",
                _ => {
                    let error = MetadataValueError::Unconvertible { element: None };
                    reject(self, Some(MetadataType::Value(ValueType::Token)), error);
                    return None;
                }
            };
            return Some((
                key,
                FieldValue::Value(Value::Token(self.tokens.intern(name))),
            ));
        }
        // A bare string is the `comment` field (`lower`).
        if key_name != "comment" && layerstack::is_spec_field(key_name, target) {
            reject(self, None, MetadataValueError::NotMetadata);
            return None;
        }
        let field = MetadataField::lookup(key_name, self.registry, self.tokens)
            .filter(|field| field.applies_to(target));
        if let Some(field) = field {
            let value_type = field.value_type();
            let tokens = self.tokens;
            let converted = crate::usda::metadata::typed(
                &entry.value,
                entry.op,
                value_type,
                tokens,
                &mut |value| self.convert_metadata_value(value, "dictionary"),
            );
            return match converted {
                // OpenUSD's parser sets no list of a registered field that
                // names an item twice, and reports nothing: the statement is
                // ignored (`_SetItemsIfListOpWithError`,
                // `pxr/usd/sdf/textParserHelpers.cpp`). It is ignored here
                // too, with a warning.
                Ok(value) if field_list_op_repeats(&value) => {
                    self.diagnostics.push(Diagnostic::warning(
                        entry.span,
                        format!("`{key_name}` list op statement names an item twice; ignored"),
                    ));
                    None
                }
                Ok(value) => Some((key, value)),
                Err(error) => {
                    reject(self, Some(value_type), error);
                    None
                }
            };
        }
        if entry.op != ast::ListOpKind::Explicit {
            // A list-op statement of a field no registration types: OpenUSD
            // keeps the text its parser records for the statement's list,
            // brackets dropped, as the one item of that list of an
            // `SdfUnregisteredValueListOp`; `None` sets no items
            // (`_KeyValueMetadataEnd`, `pxr/usd/sdf/textParserHelpers.cpp`).
            let items: Vec<Arc<str>> = match &entry.value {
                ast::MetadataValue::None => Vec::new(),
                ast::MetadataValue::Value(ast::Value::Array(items)) if items.is_empty() => {
                    // OpenUSD's grammar takes no `[]` here.
                    self.check_empty_edit(entry.span, entry.key, entry.op, true);
                    return None;
                }
                ast::MetadataValue::Value(ast::Value::Array(items)) => {
                    let Some(text) = recorded_items_text(items) else {
                        reject(
                            self,
                            None,
                            MetadataValueError::Unconvertible { element: None },
                        );
                        return None;
                    };
                    alloc::vec![Arc::from(text)]
                }
                ast::MetadataValue::Value(value) => {
                    let Some(text) = recorded_text(value) else {
                        reject(
                            self,
                            None,
                            MetadataValueError::Unconvertible { element: None },
                        );
                        return None;
                    };
                    alloc::vec![Arc::from(text)]
                }
                ast::MetadataValue::String(text) => {
                    let text = recorded_text(&ast::Value::String(text.as_str().into()))?;
                    alloc::vec![Arc::from(text)]
                }
                ast::MetadataValue::Dictionary(_) => {
                    reject(
                        self,
                        None,
                        MetadataValueError::Unconvertible { element: None },
                    );
                    return None;
                }
            };
            let mut list = ListOp::default();
            match entry.op {
                ast::ListOpKind::Explicit => list.explicit = Some(items),
                ast::ListOpKind::Prepend => list.prepend = items,
                ast::ListOpKind::Append => list.append = items,
                ast::ListOpKind::Add => list.add = items,
                ast::ListOpKind::Delete => list.delete = items,
                ast::ListOpKind::Reorder => list.reorder = items,
            }
            return Some((key, FieldValue::UnregisteredListOp(Box::new(list))));
        }
        // OpenUSD keeps such a field's text; a number array mixing
        // integers and reals is kept as reals, so it writes back as read.
        let numbers = |items: &[ast::Value<'_>]| {
            items.iter().all(|item| {
                matches!(
                    item,
                    ast::Value::Int(_) | ast::Value::UInt(_) | ast::Value::Number(_)
                )
            }) && items
                .iter()
                .any(|item| matches!(item, ast::Value::Number(_)))
        };
        let hint = match &entry.value {
            ast::MetadataValue::Value(ast::Value::Array(items)) if numbers(items) => "double[]",
            _ => "",
        };
        // `None` records the text `None` (`TextParserAction<KeywordNone>`,
        // `pxr/usd/sdf/textFileFormatParser.cpp`), written back as it is;
        // it blocks nothing.
        if matches!(entry.value, ast::MetadataValue::None) {
            return Some((
                key,
                FieldValue::Value(Value::Unregistered(Arc::from("None"))),
            ));
        }
        // Integers of which some only `uint64` holds and some only `int64`
        // (or `uint64` beside `int64`-only ones) have no one type here; the
        // text OpenUSD records is kept as it is (`[0, 18446744073709551615]`).
        if let ast::MetadataValue::Value(array @ ast::Value::Array(items)) = &entry.value
            && items.iter().any(|item| matches!(item, ast::Value::UInt(_)))
            && items.iter().any(|item| matches!(item, ast::Value::Int(_)))
            && let Some(text) = recorded_text(array)
        {
            return Some((key, FieldValue::Value(Value::Unregistered(Arc::from(text)))));
        }
        let value = self.checked(entry.span, |ctx| {
            ctx.convert_metadata_value(&entry.value, hint)
        })?;
        // Here only an identifier reads as a token (`foo`; a quoted string
        // is a string), and OpenUSD keeps its text, which it writes back
        // unquoted (`SdfUnregisteredValue`, `_KeyValueMetadataEnd`,
        // `pxr/usd/sdf/textParserHelpers.cpp`). `permission` is the field
        // OpenUSD registers with an identifier value of its own
        // (`PermissionMetadata`, `pxr/usd/sdf/textFileFormatParser.h`).
        let value = if key_name == "permission" {
            value
        } else {
            self.unregistered_identifiers(value)
        };
        Some((key, FieldValue::Value(value)))
    }

    /// `value` with each token, an identifier read in metadata no schema
    /// registers, kept as its text ([`Value::Unregistered`]).
    fn unregistered_identifiers(&self, value: Value) -> Value {
        match value {
            Value::Token(token) => Value::Unregistered(Arc::from(self.tokens.resolve(token))),
            Value::Array(items) => Value::Array(
                items
                    .into_iter()
                    .map(|item| self.unregistered_identifiers(item))
                    .collect(),
            ),
            Value::TypedArray(TypedArray::Token(tokens)) if !tokens.is_empty() => Value::Array(
                tokens
                    .iter()
                    .map(|token| Value::Unregistered(Arc::from(self.tokens.resolve(*token))))
                    .collect(),
            ),
            value => value,
        }
    }

    // ── Properties ──────────────────────────────────────────────────

    /// Merges one attribute statement into the property list.
    ///
    /// USDA may split one attribute spec over several statements
    /// (`float a = 1`, `float a.timeSamples = {...}`, `float a.connect = ...`).
    /// Each statement fills its own slot of the same [`PropertySpec`]; no slot
    /// replaces another.
    ///
    /// Spec: AOUSD Core §7.6.4 (attribute spec fields), §16.2 (USDA grammar).
    fn emit_attribute(
        &mut self,
        attr: &ast::Attribute<'_>,
        properties: &mut Vec<PropertyEntry>,
        anchor: &str,
    ) {
        let name_tok = self.tokens.intern(attr.name);
        let property_type = self.declared_property_type(attr.type_name, attr.is_array);
        let connection = attr
            .connection
            .as_ref()
            .map(|conn| (conn.op, self.emit_connection_listop(conn, anchor)));
        let time_samples = attr
            .time_samples
            .as_ref()
            .map(|samples| self.convert_time_samples(samples, attr.type_name, attr.span));
        let default = attr.default.as_ref().and_then(|value| {
            self.checked(attr.span, |ctx| {
                ctx.convert_attribute_value(value, attr.type_name, (attr.span.start, None))
            })
        });
        let mut spline = attr.spline.clone();
        if let Some(data) = &mut spline {
            for (time, entries) in &attr.spline_custom_data {
                if let Some(knot) = data.knots.iter_mut().find(|k| k.time == *time) {
                    knot.custom_data = entries
                        .iter()
                        .map(|e| {
                            (
                                Arc::from(&*e.key),
                                self.convert_value(&e.value, e.type_name.unwrap_or(""))
                                    .into(),
                            )
                        })
                        .collect();
                }
            }
        }
        let mut metadata = Vec::with_capacity(attr.metadata.len());
        for entry in &attr.metadata {
            self.emit_metadata_entry(entry, &mut metadata, MetadataTarget::Attribute);
        }

        let Some(spec) = self.property_of_kind(
            properties,
            name_tok,
            attr.name,
            attr.span,
            PropertyKind::Attribute,
        ) else {
            return;
        };
        // Every statement of an attribute declares its type and
        // variability; OpenUSD refuses a statement that changes either
        // ("attribute 'a' already has type ..., cannot change to ...",
        // `_PrimInitAttribute`, `pxr/usd/sdf/textParserHelpers.cpp`).
        let variability = if attr.uniform {
            Variability::Uniform
        } else {
            Variability::Varying
        };
        if let Some(existing) = &spec.type_name {
            if existing.type_name() != property_type.type_name() {
                self.reject(
                    attr.span,
                    format!(
                        "attribute '{}' already has type '{}', cannot change to '{}'",
                        attr.name,
                        existing.type_name(),
                        property_type.type_name()
                    ),
                );
                return;
            }
            if spec.variability != variability {
                self.reject(
                    attr.span,
                    format!(
                        "the attribute `{}` is already {}, so it cannot become {}",
                        attr.name,
                        variability_name(spec.variability),
                        variability_name(variability)
                    ),
                );
                return;
            }
        }
        spec.type_name = Some(property_type);
        // `custom` restated by any statement holds for the whole spec
        // (Core §7.6.3.1.1); the variability is the one every statement
        // declares (§7.6.4.1.2).
        spec.custom |= attr.custom;
        spec.variability = variability;
        set_fields(&mut spec.metadata, metadata);
        if let Some((kind, listop)) = connection {
            match spec.targets.as_mut() {
                Some(existing) => set_statement(existing, kind, listop),
                None => spec.targets = Some(Box::new(listop)),
            }
        }
        if let Some(samples) = time_samples {
            *spec = core::mem::take(spec).with_time_samples(samples);
        }
        if let Some(spline) = spline {
            spec.spline = Some(Box::new(*spline));
        }
        if let Some(value) = default {
            spec.default = Some(absolute_expressions(value, anchor));
        }
    }

    /// Merges one relationship statement into the property list.
    ///
    /// Spec: AOUSD Core §7.6.5 (relationship spec fields).
    /// Emits a relationship of the prim at `anchor`, whose spec sits in the
    /// variant branches `sites`.
    fn emit_relationship(
        &mut self,
        rel: &ast::Relationship<'_>,
        properties: &mut Vec<PropertyEntry>,
        anchor: &str,
        sites: &[VariantSelectionSite],
    ) {
        let name_tok = self.tokens.intern(rel.name);
        let listop = rel.targets.as_ref().map(|targets| {
            let target_paths = self.relationship_targets(targets, anchor, sites, rel.span);
            self.check_empty_edit(rel.span, "targetPaths", rel.op, target_paths.is_empty());
            self.check_duplicates(rel.span, "targetPaths", &target_paths);
            let mut listop = ListOp::default();
            match rel.op {
                ast::ListOpKind::Explicit => listop.explicit = Some(target_paths),
                ast::ListOpKind::Prepend => listop.prepend = target_paths,
                ast::ListOpKind::Append => listop.append = target_paths,
                ast::ListOpKind::Add => listop.add = target_paths,
                ast::ListOpKind::Delete => listop.delete = target_paths,
                ast::ListOpKind::Reorder => listop.reorder = target_paths,
            }
            listop
        });

        let mut metadata = Vec::with_capacity(rel.metadata.len());
        for entry in &rel.metadata {
            self.emit_metadata_entry(entry, &mut metadata, MetadataTarget::Relationship);
        }

        let Some(spec) = self.property_of_kind(
            properties,
            name_tok,
            rel.name,
            rel.span,
            PropertyKind::Relationship,
        ) else {
            return;
        };
        spec.custom |= rel.custom;
        // A relationship is uniform unless its statement says `varying`;
        // each statement sets it, so the last one's holds (AOUSD Core
        // §7.6.5; OpenUSD `TextParserAction<KeywordRel>`).
        spec.variability = if rel.varying {
            Variability::Varying
        } else {
            Variability::Uniform
        };
        set_fields(&mut spec.metadata, metadata);
        if let Some(listop) = listop {
            match spec.targets.as_mut() {
                Some(existing) => set_statement(existing, rel.op, listop),
                None => spec.targets = Some(Box::new(listop)),
            }
        }
        // `.default = <path>` sets the relationship's `default` to the path
        // as written, a relative one unanchored
        // (`TextParserAction<PathRef>`, `pxr/usd/sdf/textFileFormatParser.cpp`).
        if let Some(path) = rel.default {
            spec.default = Some(Value::PathText(Arc::from(path)));
        }
    }

    /// Returns the property `name` of `kind`, creating it when absent.
    ///
    /// Attributes and relationships of one prim share a name space (Core
    /// §7.3.3), so a statement of the other kind is reported and ignored
    /// instead of silently merging two properties.
    fn property_of_kind<'p>(
        &mut self,
        properties: &'p mut Vec<PropertyEntry>,
        name_tok: TokenId,
        name: &str,
        span: Span,
        kind: PropertyKind,
    ) -> Option<&'p mut PropertySpec> {
        let spec = entries::property_or_insert(properties, name_tok, kind);
        if spec.kind == kind {
            return Some(spec);
        }
        let (authored, ignored) = match kind {
            PropertyKind::Attribute => ("relationship", "attribute"),
            PropertyKind::Relationship => ("attribute", "relationship"),
        };
        self.diagnostics.push(Diagnostic::error(
            span,
            format!(
                "`{name}` is already authored as a {authored} on this prim; \
                 the {ignored} statement is ignored"
            ),
        ));
        None
    }

    // ── Variant sets ────────────────────────────────────────────────

    /// Emits the variant set `vs` of the prim at `prim_path` (interned as
    /// `prim_path_id`) into `sets` and `order`: those of the prim spec, or
    /// for a set nested in a branch, those of that branch's variant spec.
    /// `enclosing` names the branches enclosing the set: the prim spec's
    /// own [`PrimSpec::outer_variant_sites`], then the branches of this
    /// prim it is nested in.
    ///
    /// Each branch is a variant spec of its own (`/P{a=x}`, `/P{a=x}{b=y}`),
    /// so a set nested in two branches, or reusing an enclosing set's name,
    /// is a set of its own under each; only a set authored twice in one
    /// place merges. The prim specs of the children a branch introduces
    /// record every enclosing branch.
    ///
    /// Spec: AOUSD Core §7.3.6 (prim and variant specs may contain variant
    /// set specs), §7.6.7 (variant specs). OpenUSD:
    /// `SdfVariantSetSpec` and `SdfVariantSpec` (`pxr/usd/sdf/variantSetSpec.h`,
    /// `pxr/usd/sdf/variantSpec.h`).
    #[allow(
        clippy::too_many_arguments,
        reason = "the destination sets, their order and the branch context are separate borrows"
    )]
    fn emit_variant_set(
        &mut self,
        vs: &ast::VariantSet<'_>,
        prim_path_id: PathId,
        prim_path: &mut String,
        enclosing: &[VariantSelectionSite],
        sets: &mut VariantSets,
        layer: &mut Layer,
    ) {
        // A variant named "" has the set's own path (`/P{v=}`): OpenUSD's
        // text parser creates that variant's spec there, then finds the
        // set's path taken and so neither creates nor lists the set
        // (`TextParserAction<VariantSetStatement>`,
        // `pxr/usd/sdf/textFileFormatParser.cpp`). The layer it reads holds
        // nothing of the statement, so it is left out here, with a warning.
        if vs.branches.iter().any(|branch| branch.name.is_empty()) {
            self.diagnostics.push(Diagnostic::warning(
                vs.span,
                format!(
                    "variantSet \"{}\" names a variant \"\", whose path is the set's; \
                     the statement is ignored",
                    vs.name
                ),
            ));
            return;
        }
        // The set spec alone: `variantSetNames` lists the sets that compose
        // (AOUSD Core §7.6.2.3.5), and a `variantSet` block does not list
        // its set, as OpenUSD's text parser does not.
        let set_tok = self.tokens.intern(&vs.name);
        // A set's variants keep the order their blocks first introduce them
        // (OpenUSD's `variantChildren`); a block naming a variant again
        // adds to it in place.
        let set_spec = sets.get_or_insert_default(set_tok);
        set_spec.variants.reserve(vs.branches.len());
        // The branch sites of each branch in turn: the enclosing ones, then
        // the branch's own.
        let mut branch_context = Vec::with_capacity(enclosing.len() + 1);

        for branch in &vs.branches {
            let branch_tok = self.tokens.intern(&branch.name);
            let variant_spec = set_spec.variants.get_or_insert_default(branch_tok);
            branch_context.clear();
            branch_context.extend_from_slice(enclosing);
            branch_context.push(self.variant_site(prim_path_id, set_tok, branch_tok));

            // Process branch metadata (arcs on the branch itself).
            self.emit_variant_branch_metadata(
                &branch.metadata,
                prim_path,
                &branch_context,
                variant_spec,
            );

            // Process branch children.
            let mut child_names = ChildNames::default();
            for child in &branch.children {
                match child {
                    ast::PrimChild::Attribute(attr) => {
                        self.emit_attribute(attr, &mut variant_spec.properties, prim_path);
                    }
                    ast::PrimChild::Relationship(rel) => {
                        self.emit_relationship(
                            rel,
                            &mut variant_spec.properties,
                            prim_path,
                            &branch_context,
                        );
                    }
                    ast::PrimChild::Prim(child_prim) => {
                        if !self.admits_prim_name(child_prim) {
                            continue;
                        }
                        let child_tok = self.tokens.intern(&child_prim.name);
                        child_names.append(&mut variant_spec.authored_children, child_tok);
                        // The branch owns the child's prim spec (`/P{v=x}C`),
                        // which `Layer::insert_prim` keeps apart from the
                        // specs at the same path outside this branch.
                        //
                        // Spec: AOUSD Core §7.3.6 (variant specs contain prim
                        // specs).
                        let place = PrimPlace {
                            parent: prim_path_id,
                            name: child_tok,
                        };
                        self.emit_prim(child_prim, place, prim_path, &branch_context, layer);
                    }
                    ast::PrimChild::VariantSet(nested_vs) => {
                        self.emit_variant_set(
                            nested_vs,
                            prim_path_id,
                            prim_path,
                            &branch_context,
                            &mut variant_spec.variant_sets,
                            layer,
                        );
                    }
                    ast::PrimChild::ReorderProperties(names) => {
                        variant_spec.property_order =
                            Some(names.iter().map(|n| self.tokens.intern(n)).collect());
                    }
                    // OpenUSD keeps the order on the branch's prim spec,
                    // as on any prim spec (`primOrder`,
                    // `TextParserAction<ChildOrPropertyOrderStatement>`,
                    // `pxr/usd/sdf/textFileFormatParser.cpp`).
                    ast::PrimChild::ReorderNameChildren(names) => {
                        variant_spec.prim_order =
                            Some(names.iter().map(|n| self.tokens.intern(n)).collect());
                    }
                }
            }
        }
        // Blocks naming a variant twice leave room the set does not use.
        set_spec.variants.shrink_to_fit();
    }

    /// Emit metadata arcs on a variant branch header into a [`VariantSpec`].
    fn emit_variant_branch_metadata(
        &mut self,
        metadata: &[ast::PrimMeta<'_>],
        prim_path: &str,
        branch_sites: &[VariantSelectionSite],
        variant_spec: &mut VariantSpec,
    ) {
        for meta in metadata {
            match meta {
                ast::PrimMeta::References(arc) => {
                    self.emitted_arcs = true;
                    let statement = self.emit_arc_listop(arc, "Reference", true);
                    set_statement(variant_spec.references.make_mut(), arc.kind, statement);
                }
                ast::PrimMeta::Payload(arc) => {
                    self.emitted_arcs = true;
                    let statement = self.emit_arc_listop(arc, "Payload", true);
                    set_statement(variant_spec.payloads.make_mut(), arc.kind, statement);
                }
                ast::PrimMeta::Inherits(paths) => {
                    let statement =
                        self.emit_path_listop(paths, prim_path, branch_sites, "Inherit");
                    set_statement(variant_spec.inherits.make_mut(), paths.kind, statement);
                }
                ast::PrimMeta::Specializes(paths) => {
                    let statement =
                        self.emit_path_listop(paths, prim_path, branch_sites, "Specializes");
                    set_statement(variant_spec.specializes.make_mut(), paths.kind, statement);
                }
                ast::PrimMeta::Variants(selections) => {
                    for sel in selections {
                        let set_tok = self.tokens.intern(&sel.set_name);
                        let branch_tok = self.tokens.intern(&sel.branch_name);
                        variant_spec.variant_selections.insert(set_tok, branch_tok);
                    }
                }
                ast::PrimMeta::Kind(_) | ast::PrimMeta::Doc(_) | ast::PrimMeta::Custom(_) => {
                    // Spec: AOUSD Core §7.6.7 (variant specs contribute prim
                    // spec fields).
                    self.emit_plain_prim_meta(meta, &mut variant_spec.fields);
                }
                ast::PrimMeta::VariantSets(listop) => {
                    // The sets nested in this branch, as for a prim spec.
                    let names = self.emit_name_listop(listop);
                    declare_listed_sets(&names, &mut variant_spec.variant_sets);
                    set_statement(
                        variant_spec.variant_set_names.make_mut(),
                        listop.kind,
                        names,
                    );
                }
            }
        }
    }

    // ── Composition arcs ────────────────────────────────────────────

    /// Converts a reference or payload list; `arc` names the arc in
    /// OpenUSD's messages (`Reference` or `Payload`), and `in_branch` tells
    /// whether the list is authored inside a variant branch.
    fn emit_arc_listop(
        &mut self,
        arc_list: &ast::ListOpArc<'_>,
        arc: &str,
        in_branch: bool,
    ) -> ListOp<Reference> {
        let field = if arc == "Payload" {
            "payload"
        } else {
            "references"
        };
        let empty = arc_list.items.as_ref().is_none_or(Vec::is_empty);
        self.check_empty_edit(arc_list.span, field, arc_list.kind, empty);
        let Some(items) = &arc_list.items else {
            // `= None` clears the arc list.
            return ListOp::explicit(Vec::new());
        };

        let mut refs = Vec::with_capacity(items.len());
        refs.extend(
            items
                .iter()
                .filter_map(|r| self.emit_arc_ref(r, arc, in_branch)),
        );
        self.check_duplicates(arc_list.span, field, &refs);

        let mut listop = ListOp::default();
        match arc_list.kind {
            ast::ListOpKind::Explicit => listop.explicit = Some(refs),
            ast::ListOpKind::Prepend => listop.prepend = refs,
            ast::ListOpKind::Append => listop.append = refs,
            ast::ListOpKind::Add => listop.add = refs,
            ast::ListOpKind::Delete => listop.delete = refs,
            ast::ListOpKind::Reorder => listop.reorder = refs,
        }
        listop
    }

    fn emit_arc_ref(
        &mut self,
        arc_ref: &ast::ArcRef<'_>,
        arc: &str,
        in_branch: bool,
    ) -> Option<Reference> {
        let custom_data = arc_ref
            .custom_data
            .iter()
            .map(|e| {
                (
                    Arc::from(&*e.key),
                    FieldValue::Value(self.convert_value(&e.value, e.type_name.unwrap_or(""))),
                )
            })
            .collect::<Vec<_>>();
        // Spec: `SdfSchema::IsValidReference` and `IsValidPayload`.
        if let Some(path) = arc_ref.prim_path
            && has_variant_selection(path)
        {
            self.reject(
                arc_ref.span,
                format!("{arc} paths cannot contain variant selections: <{path}>"),
            );
            return None;
        }
        // An omitted prim path, and the empty path `<>`, target the layer's
        // `defaultPrim`. OpenUSD warns that `<>` is ill-formed, reads it as
        // the empty path and composes it as an omitted target.
        //
        // Spec: AOUSD Core §10.3.2.1 (references with no prim path).
        //
        // Any other path must be an absolute prim path: OpenUSD refuses a
        // relative one (`Reference prim path <../B> must be either empty or
        // an absolute prim path`) and the root or a property path
        // (`SdfSchema::IsValidReference`).
        let target = match arc_ref.prim_path {
            Some(path_str) if !path_str.is_empty() => {
                if !path_str.starts_with('/') {
                    self.reject(
                        arc_ref.span,
                        format!(
                            "{arc} prim path <{path_str}> must be either empty or an absolute \
                             prim path"
                        ),
                    );
                    return None;
                }
                if !is_absolute_prim_path(path_str) {
                    self.reject(
                        arc_ref.span,
                        format!("'{path_str}' is not a valid prim path"),
                    );
                    return None;
                }
                ReferenceTarget::Prim(self.intern_prim_path(path_str)?)
            }
            _ => ReferenceTarget::DefaultPrim,
        };

        let layer_offset = LayerOffset {
            offset: arc_ref.offset.unwrap_or(0.0),
            scale: arc_ref.scale.unwrap_or(1.0),
        };

        // Without an asset path the arc is internal. An asset path that
        // cannot be resolved keeps the arc unresolved, so composition
        // reports it; it never becomes an internal arc.
        //
        // Spec: AOUSD Core §10.3.2.1 (a reference whose layer stack cannot
        // be computed is a composition error and is ignored).
        let Some(asset) = arc_ref.asset.as_deref() else {
            let internal = ReferenceSource::Layer {
                layer: self.layer_id,
                asset_path: None,
            };
            return Some(
                Reference::from_source(internal, target)
                    .with_layer_offset(layer_offset)
                    .with_custom_data(custom_data),
            );
        };
        // An asset path that is a variable expression is evaluated during
        // composition, relative to this layer.
        if is_expression(asset) {
            return Some(
                Reference::expression(self.layer_id, asset, target, layer_offset)
                    .with_custom_data(custom_data),
            );
        }
        // A payload to a dynamic file format targets the layer its composed
        // arguments name, which composition asks for
        // (`AssetResolver::defers_payload`). An arc inside a variant branch
        // may never be composed; resolving the branches the layer selects
        // is left until the whole layer is read
        // (`resolve_selected_deferred_arcs`), the rest to composition.
        if self.resolver.defers_references_and_payloads()
            || (in_branch && self.defer_variant_arcs)
            || (arc == "Payload" && self.resolver.defers_payload(asset))
        {
            return Some(
                Reference::deferred(self.layer_id, asset, target, layer_offset)
                    .with_custom_data(custom_data),
            );
        }
        let resolved = match self.resolve_arc_asset(asset) {
            Ok(resolved) => resolved,
            // Not supplied yet: composition asks for it again.
            Err(AssetResolveError::Unavailable) => {
                return Some(
                    Reference::deferred(self.layer_id, asset, target, layer_offset)
                        .with_custom_data(custom_data),
                );
            }
            Err(_) => {
                return Some(
                    Reference::unresolved(asset, target, layer_offset)
                        .with_custom_data(custom_data),
                );
            }
        };
        if let Some(layer) = resolved.layer {
            self.resolved_layers.push(layer);
        }
        let source = ReferenceSource::Layer {
            layer: resolved.layer_id,
            asset_path: Some(asset),
        };
        Some(
            Reference::from_source(source, target)
                .with_layer_offset(layer_offset)
                .with_custom_data(custom_data),
        )
    }

    /// Converts a `variantSets` list op, as authored. The parser reports
    /// `None` and `[]`, which OpenUSD rejects; read past that report, they
    /// give an empty list.
    ///
    /// Spec: AOUSD Core §7.6.2.3.5 (`variantSetNames`), §12.4 (list ops).
    fn emit_name_listop(&mut self, names: &ast::ListOp<Cow<'_, str>>) -> ListOp<TokenId> {
        let Some(items) = &names.items else {
            return ListOp::explicit(Vec::new());
        };
        let items: Vec<TokenId> = items.iter().map(|name| self.tokens.intern(name)).collect();
        self.check_duplicates(names.span, "variantSetNames", &items);
        let mut listop = ListOp::default();
        match names.kind {
            ast::ListOpKind::Explicit => listop.explicit = Some(items),
            ast::ListOpKind::Prepend => listop.prepend = items,
            ast::ListOpKind::Append => listop.append = items,
            ast::ListOpKind::Add => listop.add = items,
            ast::ListOpKind::Delete => listop.delete = items,
            ast::ListOpKind::Reorder => listop.reorder = items,
        }
        listop
    }

    /// Converts an inherits or specializes list; relative paths resolve
    /// against the prim path `anchor`, whose spec sits in the variant
    /// branches `sites`. `arc` names the arc in OpenUSD's messages
    /// (`Inherit` or `Specializes`).
    ///
    /// Spec: AOUSD Core §8 (paths; relative paths are anchored to the prim
    /// that authors them).
    fn emit_path_listop(
        &mut self,
        paths: &ast::ListOpPaths<'_>,
        anchor: &str,
        sites: &[VariantSelectionSite],
        arc: &str,
    ) -> ListOp<PathId> {
        let field = if arc == "Inherit" {
            "inheritPaths"
        } else {
            "specializes"
        };
        let empty = paths.items.as_ref().is_none_or(Vec::is_empty);
        self.check_empty_edit(paths.span, field, paths.kind, empty);
        let Some(items) = &paths.items else {
            return ListOp::explicit(Vec::new());
        };

        let mut path_ids = Vec::with_capacity(items.len());
        path_ids.extend(items.iter().filter_map(|s| {
            // A relative path may not climb above the root: OpenUSD's
            // `MakeAbsolutePath` gives no path for it.
            if self.climbs_above_root(s, anchor, sites) {
                self.reject(
                    paths.span,
                    format!("{arc} paths must be absolute prim paths: <{s}>"),
                );
                return None;
            }
            // Spec: `SdfSchema::IsValidInheritPath` and
            // `IsValidSpecializesPath`.
            let Some(absolute) = (!has_variant_selection(s))
                .then(|| self.variant_anchored(s, anchor, sites))
                .flatten()
            else {
                self.reject(
                    paths.span,
                    format!("{arc} paths cannot contain variant selections: <{s}>"),
                );
                return None;
            };
            // The path must name a prim: OpenUSD refuses the empty path, the
            // root and a property path as authored (`'/A.b' is not a valid
            // prim path`), and a relative path that anchors at the root.
            if s.is_empty() || !is_absolute_prim_path(&absolute) {
                let message = if s.starts_with('/') || s.is_empty() {
                    format!("'{s}' is not a valid prim path")
                } else {
                    format!("{arc} paths must be absolute prim paths: <{s}>")
                };
                self.reject(paths.span, message);
                return None;
            }
            self.intern_prim_path(&absolute)
        }));
        self.check_duplicates(paths.span, field, &path_ids);

        let mut listop = ListOp::default();
        match paths.kind {
            ast::ListOpKind::Explicit => listop.explicit = Some(path_ids),
            ast::ListOpKind::Prepend => listop.prepend = path_ids,
            ast::ListOpKind::Append => listop.append = path_ids,
            ast::ListOpKind::Add => listop.add = path_ids,
            ast::ListOpKind::Delete => listop.delete = path_ids,
            ast::ListOpKind::Reorder => listop.reorder = path_ids,
        }
        listop
    }

    /// Converts one `relocates` entry of the layer metadata. Paths are
    /// anchored at the pseudo-root; an empty target (`<>`) removes the
    /// source. An entry whose paths are not prim paths (a variant selection,
    /// a property) is reported and dropped, as OpenUSD rejects it when
    /// reading the layer.
    ///
    /// The entries are not validated against each other here: composition
    /// does that per layer stack.
    ///
    /// Spec: AOUSD Core §16.2.18.5 (layer relocates metadata), §7.6.1.2.4.
    fn emit_relocate(&mut self, entry: &ast::RelocateEntry<'_>) -> Option<layerstack::Relocate> {
        let prim_path = |text: &str| {
            let absolute = absolute_path(text, "/");
            let segments_are_names = absolute.split('/').skip(1).all(is_prim_name);
            match Path::parse_absolute(&absolute, self.tokens) {
                Ok(path) if segments_are_names && path.depth() > 0 => Some(self.paths.intern(path)),
                _ => None,
            }
        };
        let source = prim_path(entry.source);
        let target = if entry.target.is_empty() {
            Some(None)
        } else {
            prim_path(entry.target).map(Some)
        };
        let (Some(source), Some(target)) = (source, target) else {
            self.diagnostics.push(Diagnostic::error(
                entry.span,
                format!(
                    "relocates `<{}>: <{}>` is not a relocate between prim paths; ignored",
                    entry.source, entry.target
                ),
            ));
            return None;
        };
        Some(layerstack::Relocate { source, target })
    }

    fn emit_connection_listop(
        &mut self,
        conn: &ast::Connection<'_>,
        anchor: &str,
    ) -> ListOp<TargetPath> {
        // A relative connection is anchored without the variant selections
        // of the prim that authors it, as OpenUSD strips them; one written
        // with a variant selection is rejected (`Sdf_TextFileFormatParser`,
        // `PathRef`).
        let targets: Vec<&str> = conn
            .targets
            .iter()
            .copied()
            .filter(|target| {
                let invalid = has_prim_variant_selection(target);
                if invalid {
                    self.reject(
                        conn.span,
                        format!("'{target}' is not a valid prim or property scene path"),
                    );
                }
                !invalid
            })
            .collect();
        let target_paths = self.target_paths(
            targets,
            anchor,
            conn.span,
            "Connection paths must be absolute prim or property paths",
            false,
        );
        self.check_empty_edit(
            conn.span,
            "connectionPaths",
            conn.op,
            conn.targets.is_empty(),
        );
        self.check_duplicates(conn.span, "connectionPaths", &target_paths);

        let mut listop = ListOp::default();
        match conn.op {
            ast::ListOpKind::Explicit => listop.explicit = Some(target_paths),
            ast::ListOpKind::Prepend => listop.prepend = target_paths,
            ast::ListOpKind::Append => listop.append = target_paths,
            ast::ListOpKind::Add => listop.add = target_paths,
            ast::ListOpKind::Delete => listop.delete = target_paths,
            ast::ListOpKind::Reorder => listop.reorder = target_paths,
        }
        listop
    }

    /// Reports a list-edit statement that sets no items, `None` or `[]`,
    /// which OpenUSD allows only for an explicit list ("Setting ... to None
    /// (or an empty list) is only allowed when setting explicit ...",
    /// `pxr/usd/sdf/textFileFormatParser.cpp`).
    ///
    /// Spec: AOUSD Core §12.4 (list ops).
    fn check_empty_edit(&mut self, span: Span, field: &str, kind: ast::ListOpKind, empty: bool) {
        if empty && kind != ast::ListOpKind::Explicit {
            self.reject(
                span,
                format!(
                    "Setting {field} to None (or an empty list) is only allowed when \
                     setting explicit {field}, not for list editing"
                ),
            );
        }
    }

    /// Reports a list-op statement that names an item twice, as OpenUSD's
    /// parser refuses it for targets, connections, arcs and `variantSets`
    /// (`_HasDuplicates` in `_SetListOpItemsWithError`,
    /// `pxr/usd/sdf/textParserHelpers.h`). List-op metadata statements are
    /// not checked: OpenUSD reads `prepend apiSchemas = ["X", "X"]`.
    fn check_duplicates<T: Eq + Hash>(&mut self, span: Span, field: &str, items: &[T]) {
        let duplicated = if items.len() <= 16 {
            items
                .iter()
                .enumerate()
                .any(|(i, item)| items[..i].contains(item))
        } else {
            let mut seen = HashSet::with_capacity(items.len());
            !items.iter().all(|item| seen.insert(item))
        };
        if duplicated {
            self.reject(span, format!("Duplicate items exist for field '{field}'"));
        }
    }

    /// Whether the relative `path`, authored on the prim at `anchor` in the
    /// variant branches `sites`, climbs above the root
    /// (`<../../B>` on `/A`).
    fn climbs_above_root(&self, path: &str, anchor: &str, sites: &[VariantSelectionSite]) -> bool {
        if path.starts_with('/') {
            return false;
        }
        let mut climbs = 0;
        let mut rest = path;
        while let Some(tail) = rest.strip_prefix("../") {
            climbs += 1;
            rest = tail;
        }
        if rest == ".." {
            climbs += 1;
        }
        climbs > self.anchor_elements(anchor, sites).len()
    }

    /// The elements of the prim path relative paths authored on the prim at
    /// `anchor`, in the variant branches `sites`, anchor at: each prim name,
    /// followed by the selections of the variant sets it hosts (`None`),
    /// without the selections the path ends with (`SdfPath::GetPrimPath`).
    fn anchor_elements<'p>(
        &self,
        anchor: &'p str,
        sites: &[VariantSelectionSite],
    ) -> Vec<Option<&'p str>> {
        let mut elements: Vec<Option<&str>> = Vec::new();
        for (level, name) in anchor.split('/').filter(|s| !s.is_empty()).enumerate() {
            elements.push(Some(name));
            let hosted = sites
                .iter()
                .filter(|site| self.paths.resolve(site.host_path).depth() == level + 1)
                .count();
            elements.extend(core::iter::repeat_n(None, hosted));
        }
        while elements.last() == Some(&None) {
            elements.pop();
        }
        elements
    }

    /// Makes `path`, authored on the prim at `anchor` whose spec sits in the
    /// variant branches `sites`, absolute, or returns `None` when the result
    /// names one of those variant selections.
    ///
    /// OpenUSD anchors a relative path at the prim path of the spec
    /// (`SdfPath::GetPrimPath`), which keeps the selections the path passes
    /// through (`/A{v=x}B`) but drops those it ends with, so a property of
    /// the variant `/A{v=x}` itself anchors at `/A`: `<C>` is `/A/C`. Each
    /// leading `..` then removes one element, a prim name or a variant
    /// selection (`SdfPath::MakeAbsolutePath`): `<../../D>` authored on
    /// `/A{v=x}C` is `/A/D`, while `<../D>` is `/A{v=x}D`.
    ///
    /// OpenUSD: `TextParserAction<PathRef>`
    /// (`pxr/usd/sdf/textFileFormatParser.cpp`).
    fn variant_anchored<'p>(
        &self,
        path: &'p str,
        anchor: &str,
        sites: &[VariantSelectionSite],
    ) -> Option<Cow<'p, str>> {
        if path.starts_with('/') || sites.is_empty() {
            return Some(absolute_path(path, anchor));
        }
        let mut elements = self.anchor_elements(anchor, sites);
        let mut rest = path;
        let mut climbs = 0;
        loop {
            if let Some(tail) = rest.strip_prefix("../") {
                climbs += 1;
                rest = tail;
            } else if rest == ".." {
                climbs += 1;
                rest = "";
            } else if let Some(tail) = rest.strip_prefix("./") {
                rest = tail;
            } else {
                break;
            }
        }
        elements.truncate(elements.len().saturating_sub(climbs));
        let names: Option<Vec<&str>> = elements.into_iter().collect();
        let mut base = String::new();
        for name in names? {
            base.push('/');
            base.push_str(name);
        }
        if base.is_empty() {
            base.push('/');
        }
        Some(Cow::Owned(absolute_path(rest, &base).into_owned()))
    }

    /// Resolve variant-relative targets before reporting target-shape errors,
    /// preserving diagnostic order for mixed lists. Absolute paths with no
    /// selections are ready for the target grammar as written.
    fn relationship_targets(
        &mut self,
        targets: &[&str],
        anchor: &str,
        sites: &[VariantSelectionSite],
        span: Span,
    ) -> Vec<TargetPath> {
        const REFUSAL: &str =
            "Relationship target paths must be absolute prim, property or mapper paths";
        if let Some(paths) = self.targets.intern(targets, self.tokens, self.paths) {
            return paths;
        }
        if targets
            .iter()
            .all(|t| t.starts_with('/') && !t.contains('{'))
        {
            return self.target_paths(targets.iter().copied(), anchor, span, REFUSAL, true);
        }
        let targets: Vec<Cow<'_, str>> = targets
            .iter()
            .copied()
            .filter_map(|target| {
                // `<>` names no target; OpenUSD refuses it before it
                // anchors a relative path.
                if target.is_empty() {
                    self.reject(span, format!("{REFUSAL}: <>"));
                    return None;
                }
                let absolute = (!has_prim_variant_selection(target))
                    .then(|| self.variant_anchored(target, anchor, sites))
                    .flatten()
                    .map(|absolute| anchor_relative_brackets(target, absolute));
                if absolute.is_none() {
                    self.reject(
                        span,
                        format!(
                            "Relationship target paths cannot contain variant \
                             selections: <{target}>"
                        ),
                    );
                }
                absolute
            })
            .collect();
        self.target_paths(
            targets.iter().map(AsRef::as_ref),
            anchor,
            span,
            REFUSAL,
            true,
        )
    }

    /// Parses relationship or connection targets; relative paths resolve
    /// against the prim path `anchor`, and unparsable ones are reported.
    ///
    /// Spec: AOUSD Core §8 (paths), §12.4 (targets).
    ///
    /// The empty path `<>` and a path that is or anchors at the root are
    /// refused with `refusal`, OpenUSD's message for the field
    /// (`SdfSchema::IsValidRelationshipTargetPath`,
    /// `IsValidAttributeConnectionPath`).
    fn target_paths<'t>(
        &mut self,
        targets: impl IntoIterator<Item = &'t str>,
        anchor: &str,
        span: Span,
        refusal: &str,
        mappers: bool,
    ) -> Vec<TargetPath> {
        targets
            .into_iter()
            .filter_map(|target| {
                let absolute = absolute_path(target, anchor);
                if target.is_empty() || absolute == "/" {
                    self.reject(span, format!("{refusal}: <{target}>"));
                    return None;
                }
                let absolute = anchor_relative_brackets(target, absolute);
                // A relational attribute (`/A.b[/C].d`), and for a
                // relationship a mapper (`/A.b.mapper[/C]`), is a property
                // target whose property token is the whole property part
                // (`b[/C].d`): layerstack keeps and writes it, and
                // composes it as a property of its prim (`/A`), mapping
                // that prim's path and not the bracketed paths. The other
                // kinds are refused, as `IsValidRelationshipTargetPath` and
                // `IsValidAttributeConnectionPath` refuse them
                // (`pxr/usd/sdf/schema.cpp`).
                if let Some((prim, tail, ends)) = split_property_tail(&absolute) {
                    let allowed = match ends {
                        PropertyTail::RelationalAttribute => true,
                        PropertyTail::Mapper => mappers,
                        PropertyTail::Other => false,
                    };
                    let prim = Path::parse_absolute(prim, self.tokens)
                        .ok()
                        .filter(|_| allowed)
                        .map(|prim| self.paths.intern(prim));
                    let Some(prim) = prim else {
                        self.reject(span, format!("{refusal}: <{target}>"));
                        return None;
                    };
                    let property = self.tokens.intern(tail);
                    return Some(TargetPath::Property(PropertyPath::new(prim, property)));
                }
                match TargetPath::parse(&absolute, self.tokens, self.paths) {
                    Ok(path) => Some(path),
                    Err(_) => {
                        self.diagnostics.push(Diagnostic::error(
                            span,
                            format!("unsupported: target path `<{target}>` is not read"),
                        ));
                        None
                    }
                }
            })
            .collect()
    }

    /// The type an attribute declares, `type_hint` its element type name;
    /// a name the value type table lacks is kept, as OpenUSD's text reader
    /// keeps it. Attributes declaring one type share it
    /// ([`EmitCtx::property_types`]).
    fn declared_property_type(&mut self, type_hint: &str, is_array: bool) -> PropertyType {
        let base = type_hint.strip_suffix("[]").unwrap_or(type_hint);
        let declared = |name: &str| {
            if is_array {
                name.strip_suffix("[]") == Some(base)
            } else {
                name == base
            }
        };
        if let Some(shared) = self
            .property_types
            .iter()
            .find(|shared| declared(shared.type_name()))
        {
            return shared.clone();
        }
        let parsed = if is_array {
            // The array type's name, spelled where a type name fits.
            let mut name = SmallVec::<[u8; 64]>::new();
            name.extend_from_slice(base.as_bytes());
            name.extend_from_slice(b"[]");
            PropertyType::parse(core::str::from_utf8(&name).expect("a name and `[]` are UTF-8"))
        } else {
            PropertyType::parse(base)
        };
        let property_type = parsed.unwrap_or_else(PropertyType::unregistered);
        if self.property_types.len() < PROPERTY_TYPES_SHARED {
            self.property_types.push(property_type.clone());
        }
        property_type
    }

    // ── Value conversion ────────────────────────────────────────────

    /// Converts authored time samples, keeping blocked samples.
    ///
    /// A `None` sample is a value block in effect from its time until the
    /// next sample (AOUSD Core §12.3.6: individual time samples can be
    /// blocked), so it stays in the series as [`Value::Blocked`]. A sample
    /// whose value does not convert to the declared type is reported and
    /// left out.
    fn convert_time_samples(
        &mut self,
        samples: &[ast::TimeSample<'_>],
        type_hint: &str,
        span: Span,
    ) -> Vec<(f64, Value)> {
        // OpenUSD's parser reads one valued sample of a type no type
        // registers: its value context forgets the unrecognized type after
        // the first value (`Sdf_ParserValueContext`,
        // `pxr/usd/sdf/textFileFormatParser.cpp`), and a second valued
        // sample fails ("Unrecognized type name"), so the layer does not
        // open. `None` samples are not values and are read on.
        if ValueType::from_name(type_hint).is_none()
            && type_hint != "dictionary"
            && samples
                .iter()
                .filter(|s| s.value.is_some())
                .nth(1)
                .is_some()
        {
            self.diagnostics.push(Diagnostic::error(
                span,
                format!("Unrecognized type name '{type_hint}'"),
            ));
        }
        let mut converted = Vec::with_capacity(samples.len());
        converted.extend(samples.iter().enumerate().filter_map(|(index, s)| {
            let value = match &s.value {
                Some(v) => self.checked(span, |ctx| {
                    ctx.convert_attribute_value(v, type_hint, (span.start, Some(index)))
                })?,
                None => Value::Blocked,
            };
            Some((s.time, value))
        }));
        converted
    }

    /// Runs `convert`, returning its value only when every value it
    /// converted took its declared type; otherwise reports each rejection at
    /// `span` and returns `None`, so that no value of another type is
    /// imported.
    fn checked(&mut self, span: Span, convert: impl FnOnce(&mut Self) -> Value) -> Option<Value> {
        let before = self.rejections.len();
        let value = convert(self);
        if self.rejections.len() == before {
            return Some(value);
        }
        for message in self.rejections.drain(before..) {
            self.diagnostics.push(Diagnostic::error(span, message));
        }
        None
    }

    fn convert_attribute_value(
        &mut self,
        value: &ast::Value<'_>,
        type_hint: &str,
        key: (u32, Option<usize>),
    ) -> Value {
        // A value of a type no type registers is kept as the text OpenUSD's
        // parser records for it (`SdfUnregisteredValue`; the attribute's
        // `Sdf_ParserValueContext` records a string when its type name is not
        // valid, `pxr/usd/sdf/textFileFormatParser.cpp`). `dictionary` is no
        // attribute type, a keyword OpenUSD refuses there.
        if ValueType::from_name(type_hint).is_none()
            && type_hint != "dictionary"
            && let Some(text) = recorded_text(value)
        {
            return Value::Unregistered(Arc::from(text));
        }
        let Some((prepared, errors)) = self
            .arrays
            .take(crate::usda::read::PreparedKey::new(key.0, key.1))
        else {
            return self.convert_value(value, type_hint);
        };
        self.rejections.extend(errors);
        prepared
    }

    fn convert_value(&mut self, val: &ast::Value<'_>, type_hint: &str) -> Value {
        if let Some(converted) = convert_scalar(val, type_hint) {
            return converted.unwrap_or_else(|message| {
                self.rejections.push(message);
                Value::Blocked
            });
        }
        match val {
            ast::Value::Bool(b) => Value::Bool(*b),
            // A number for a declared numeric or boolean type converted in
            // `convert_scalar`; for any other, it keeps its written type.
            ast::Value::Int(n) => Value::Int64(*n),
            ast::Value::UInt(n) => Value::UInt64(*n),
            ast::Value::Number(n) => Value::Double(*n),
            ast::Value::String(s) => match type_hint {
                "token" => Value::Token(self.tokens.intern(s)),
                "asset" => Value::Asset(Arc::from(&**s)),
                "pathExpression" => Value::PathExpression(Arc::from(&**s)),
                _ => Value::String(Arc::from(&**s)),
            },
            ast::Value::Identifier(s) => Value::Token(self.tokens.intern(s)),
            ast::Value::Asset(s) => Value::Asset(Arc::from(&**s)),
            ast::Value::Path(s) => Value::String(Arc::from(*s)),
            ast::Value::Blocked => Value::Blocked,
            ast::Value::AnimationBlock => Value::AnimationBlock,
            ast::Value::Dictionary(entries) => {
                let dict_entries: Vec<(Arc<str>, FieldValue)> = entries
                    .iter()
                    .map(|e| {
                        let key = Arc::from(&*e.key);
                        let val = self.convert_value(&e.value, e.type_name.unwrap_or(""));
                        (key, val.into())
                    })
                    .collect();
                Value::Dictionary(dict_entries)
            }
            ast::Value::Tuple(items) => {
                let elem_hint = element_type_hint(type_hint);
                if let Some(v) = self.try_convert_dimensioned(items, type_hint, elem_hint) {
                    v
                } else {
                    let elements: Vec<Value> = items
                        .iter()
                        .map(|v| self.convert_value(v, elem_hint))
                        .collect();
                    Value::Array(elements)
                }
            }
            ast::Value::Array(items) => {
                // For array types like "float3[]", pass "float3" (not "float")
                // so inner tuples are recognized as dimensioned types.
                let arr_elem_hint = type_hint.strip_suffix("[]").unwrap_or(type_hint);
                if let Some(text) = self.text_array(items, arr_elem_hint) {
                    return text;
                }
                let prototype = default_scalar_for_type(arr_elem_hint);
                let elements = items.iter().map(|v| self.convert_value(v, arr_elem_hint));
                Value::array_from_iter(elements, Some(&prototype))
            }
            ast::Value::ArrayEdit(edit) => {
                let element_hint = type_hint.strip_suffix("[]").unwrap_or(type_hint);
                let value_type = self.declared_property_type(element_hint, true);
                Value::typed_array_edit(self.convert_array_edit(edit, element_hint), value_type)
            }
        }
    }

    /// A `token[]` or `string[]` of quoted elements, built straight into
    /// its native buffer, without a value per element; `None` for another
    /// type or any other element, which converts element by element.
    ///
    /// Spec: AOUSD Core §6.2 (`token[]` and `string[]`), §16.2 (USDA).
    fn text_array(&mut self, items: &[ast::Value<'_>], element_hint: &str) -> Option<Value> {
        fn text<'v>(item: &'v ast::Value<'_>) -> Option<&'v str> {
            match item {
                ast::Value::String(text) => Some(text),
                _ => None,
            }
        }
        match element_hint {
            "token" => {
                if !items.iter().all(|item| text(item).is_some()) {
                    return None;
                }
                // Interned straight into the array's buffer, sized once.
                let ids = items
                    .iter()
                    .map(|item| self.tokens.intern(text(item).unwrap_or_default()))
                    .collect();
                Some(Value::TypedArray(TypedArray::Token(ids)))
            }
            "string" => {
                let bytes = items
                    .iter()
                    .map(|item| text(item).map_or(0, str::len))
                    .sum();
                let mut out = StringArray::with_capacity(items.len(), bytes);
                for item in items {
                    out.push(text(item)?);
                }
                Some(Value::from(out))
            }
            _ => None,
        }
    }

    fn convert_array_edit(&mut self, edit: &ast::ArrayEdit<'_>, element_hint: &str) -> ArrayEdit {
        let ops = edit
            .instructions
            .iter()
            .map(|instruction| self.convert_array_edit_instruction(instruction, element_hint))
            .collect();
        ArrayEdit { ops }
    }

    fn convert_array_edit_instruction(
        &mut self,
        instruction: &ast::ArrayEditInstruction<'_>,
        element_hint: &str,
    ) -> ArrayEditOp {
        match instruction {
            ast::ArrayEditInstruction::Write { src, index } => ArrayEditOp::Write {
                src: self.convert_array_edit_operand(src, element_hint),
                index: convert_array_edit_index(*index),
            },
            ast::ArrayEditInstruction::Insert { src, index } => ArrayEditOp::Insert {
                src: self.convert_array_edit_operand(src, element_hint),
                index: convert_array_edit_index(*index),
            },
            ast::ArrayEditInstruction::Erase { index } => ArrayEditOp::Erase {
                index: convert_array_edit_index(*index),
            },
            ast::ArrayEditInstruction::MinSize(len) => ArrayEditOp::MinSize { len: *len },
            ast::ArrayEditInstruction::MinSizeFill { len, fill } => ArrayEditOp::MinSizeFill {
                len: *len,
                fill: self.convert_value(fill, element_hint),
            },
            ast::ArrayEditInstruction::MaxSize(len) => ArrayEditOp::MaxSize { len: *len },
            ast::ArrayEditInstruction::Resize(len) => ArrayEditOp::Resize { len: *len },
            ast::ArrayEditInstruction::ResizeFill { len, fill } => ArrayEditOp::ResizeFill {
                len: *len,
                fill: self.convert_value(fill, element_hint),
            },
        }
    }

    fn convert_array_edit_operand(
        &mut self,
        operand: &ast::ArrayEditOperand<'_>,
        element_hint: &str,
    ) -> ArrayEditOperand {
        match operand {
            ast::ArrayEditOperand::Literal(value) => {
                ArrayEditOperand::Literal(self.convert_value(value, element_hint))
            }
            ast::ArrayEditOperand::CopyFrom(index) => {
                ArrayEditOperand::CopyFrom(convert_array_edit_index(*index))
            }
        }
    }

    fn convert_metadata_value(&mut self, val: &ast::MetadataValue<'_>, type_hint: &str) -> Value {
        match val {
            ast::MetadataValue::Value(v) => self.convert_value(v, type_hint),
            ast::MetadataValue::None => Value::Blocked,
            ast::MetadataValue::Dictionary(entries) => {
                let dict_entries: Vec<(Arc<str>, FieldValue)> = entries
                    .iter()
                    .map(|e| {
                        let key = Arc::from(&*e.key);
                        let val = self.convert_value(&e.value, e.type_name.unwrap_or(""));
                        (key, val.into())
                    })
                    .collect();
                Value::Dictionary(dict_entries)
            }
            ast::MetadataValue::String(s) => {
                self.convert_value(&ast::Value::String(s.as_str().into()), type_hint)
            }
        }
    }

    // ── Asset resolution helper ─────────────────────────────────────

    /// Resolves `asset_path` relative to this layer. A variable expression
    /// is not resolved here: composition evaluates it with the variables of
    /// the layer stack that authors it (see
    /// [`layerstack::variable_expression`]).
    fn resolve_asset(&mut self, asset_path: &str) -> Option<ResolvedAsset> {
        if is_expression(asset_path) {
            return None;
        }
        self.resolve_arc_asset(asset_path).ok()
    }

    /// Resolves the asset path of a reference or payload relative to this
    /// layer, keeping why it did not resolve: an asset the resolver cannot
    /// supply yet ([`AssetResolveError::Unavailable`]) leaves its arc
    /// deferred, for composition to ask for again.
    fn resolve_arc_asset(&mut self, asset_path: &str) -> Result<ResolvedAsset, AssetResolveError> {
        self.resolver
            .resolve(asset_path, Some(self.layer_id), self.tokens, self.paths)
    }

    /// Tries to convert a tuple into a typed dimensioned [`Value`] (§6.3).
    ///
    /// Returns `None` if `type_hint` is not a recognized dimensioned type,
    /// letting the caller fall through to the generic `Value::Array` path.
    fn try_convert_dimensioned(
        &mut self,
        items: &[ast::Value<'_>],
        type_hint: &str,
        elem_hint: &str,
    ) -> Option<Value> {
        match dimensioned_value(items, type_hint, elem_hint) {
            Ok(value) => value,
            Err(message) => {
                self.rejections.push(message);
                Some(Value::Blocked)
            }
        }
    }
}

/// Sets `fields`, each named once, in `metadata`: the vector itself when it
/// has none yet.
fn set_fields(metadata: &mut SharedVec<FieldEntry>, fields: Vec<FieldEntry>) {
    if metadata.is_empty() {
        *metadata = SharedVec::from(fields);
        return;
    }
    for entry in fields {
        entries::set_field(metadata.make_mut(), entry.name, entry.value);
    }
}

/// Where a prim being emitted sits: the child `name` of the prim at
/// `parent`.
#[derive(Clone, Copy)]
struct PrimPlace {
    parent: PathId,
    name: TokenId,
}

// ── Specifier conversion ────────────────────────────────────────────────

/// The text OpenUSD's parser records for `value` when it has no type to
/// read it as: numbers as `TfStringify` writes them, strings quoted,
/// identifiers as they are, and lists and tuples item by item, `, `
/// between (`Sdf_ParserValueContext::AppendValue`, `BeginList`,
/// `BeginTuple`, `pxr/usd/sdf/parserValueContext.cpp`); `None` for a value
/// that records no text (a block, an array edit, a dictionary).
fn recorded_text(value: &ast::Value<'_>) -> Option<String> {
    let mut out = String::new();
    record_text(value, &mut out)?;
    Some(out)
}

/// [`recorded_text`] of the items of a list, without its brackets, as
/// OpenUSD keeps a list-op statement's items (`1, 2.5`).
fn recorded_items_text(items: &[ast::Value<'_>]) -> Option<String> {
    let mut out = String::new();
    for (i, item) in items.iter().enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        record_text(item, &mut out)?;
    }
    Some(out)
}

/// Appends [`recorded_text`] of `value` to `out`.
fn record_text(value: &ast::Value<'_>, out: &mut String) -> Option<()> {
    use crate::usda::writer::Value as Text;
    match value {
        ast::Value::Number(n) => out.push_str(&Text::Double(*n).to_usda_text()),
        ast::Value::Int(n) => out.push_str(&Text::Int64(*n).to_usda_text()),
        ast::Value::UInt(n) => out.push_str(&Text::UInt64(*n).to_usda_text()),
        ast::Value::String(s) => out.push_str(&Text::String(String::from(&**s)).to_usda_text()),
        ast::Value::Identifier(s) => out.push_str(s),
        ast::Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        ast::Value::Asset(s) => {
            out.push('@');
            out.push_str(s);
            out.push('@');
        }
        ast::Value::Path(s) => {
            out.push('<');
            out.push_str(s);
            out.push('>');
        }
        ast::Value::Array(items) | ast::Value::Tuple(items) => {
            let (open, close) = if matches!(value, ast::Value::Array(_)) {
                ('[', ']')
            } else {
                ('(', ')')
            };
            out.push(open);
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                record_text(item, out)?;
            }
            out.push(close);
        }
        ast::Value::ArrayEdit(_)
        | ast::Value::Dictionary(_)
        | ast::Value::AnimationBlock
        | ast::Value::Blocked => return None,
    }
    Some(())
}

/// Returns `true` when `name` is a prim name: an identifier, which may use
/// characters outside ASCII (AOUSD Core §7.3.3), and so not a variant
/// selection, property or relative path component.
fn is_prim_name(name: &str) -> bool {
    let mut chars = name.chars();
    let allowed =
        |c: char| c == '_' || c.is_ascii_alphanumeric() || (!c.is_ascii() && !c.is_whitespace());
    chars
        .next()
        .is_some_and(|first| !first.is_ascii_digit() && allowed(first))
        && chars.all(allowed)
}

/// Whether `text` is an absolute path to a prim, not the root: `/` and
/// identifiers joined by `/` (AOUSD Core §8, §16.2.9), as arcs name their
/// targets.
fn is_absolute_prim_path(text: &str) -> bool {
    text.strip_prefix('/')
        .is_some_and(|names| names.split('/').all(crate::usda::ident::is_identifier))
}

/// Makes a USDA path absolute against the prim path `anchor`: `../B`,
/// `Child`, `.attr` and `../B.attr` are relative, `/A/B` is not.
///
/// Spec: AOUSD Core §8 (paths).
/// Whether `path` names a variant selection (`</A{v=x}B>`), which paths in
/// scene description cannot (see [Rejected layers](crate::usda#rejected-layers)).
fn has_variant_selection(path: &str) -> bool {
    path.contains('{')
}

/// `absolute`, the path `target` made absolute, with its bracketed paths
/// anchored as `SdfPath::MakeAbsolutePath` anchors them
/// ([`anchor_bracketed`]) when `target` is relative. OpenUSD's parser makes
/// only a relative path absolute (`TextParserAction<PathRef>`,
/// `pxr/usd/sdf/textFileFormatParser.cpp`): an absolute one keeps its
/// bracketed paths as written (`</A.b[C].d>`).
fn anchor_relative_brackets<'p>(target: &str, absolute: Cow<'p, str>) -> Cow<'p, str> {
    if target.starts_with('/') || !absolute.contains('[') {
        return absolute;
    }
    let anchored = anchor_bracketed(&absolute, &mut |inner, at| {
        absolute_path(inner, at).into_owned()
    });
    match anchored {
        Cow::Borrowed(_) => absolute,
        Cow::Owned(anchored) => Cow::Owned(anchored),
    }
}

fn absolute_path<'p>(path: &'p str, anchor: &str) -> Cow<'p, str> {
    if path.starts_with('/') {
        return Cow::Borrowed(path);
    }
    let mut segments: Vec<&str> = anchor.split('/').filter(|s| !s.is_empty()).collect();
    let mut rest = path;
    loop {
        if let Some(tail) = rest.strip_prefix("../") {
            segments.pop();
            rest = tail;
        } else if rest == ".." {
            segments.pop();
            rest = "";
        } else if let Some(tail) = rest.strip_prefix("./") {
            rest = tail;
        } else {
            break;
        }
    }
    let mut out = String::new();
    for segment in &segments {
        out.push('/');
        out.push_str(segment);
    }
    if rest.starts_with('.') {
        if out.is_empty() {
            out.push('/');
        }
        out.push_str(rest);
    } else if !rest.is_empty() {
        out.push('/');
        out.push_str(rest);
    } else if out.is_empty() {
        out.push('/');
    }
    Cow::Owned(out)
}

/// Whether a list-op field value names an item twice in one of its lists.
fn field_list_op_repeats(value: &FieldValue) -> bool {
    fn repeats<T: Eq + Hash>(op: &ListOp<T>) -> bool {
        let lists =
            op.explicit
                .iter()
                .chain([&op.prepend, &op.append, &op.delete, &op.add, &op.reorder]);
        lists.into_iter().any(|items| {
            let mut seen = HashSet::with_capacity(items.len());
            !items.iter().all(|item| seen.insert(item))
        })
    }
    match value {
        FieldValue::TokenListOp(op) => repeats(op),
        FieldValue::StringListOp(op) => repeats(op),
        FieldValue::IntListOp(op) => repeats(op),
        FieldValue::UIntListOp(op) => repeats(op),
        FieldValue::Int64ListOp(op) => repeats(op),
        FieldValue::UInt64ListOp(op) => repeats(op),
        FieldValue::PathListOp(op) => repeats(op),
        // Text OpenUSD keeps unchecked.
        FieldValue::UnregisteredListOp(_) | FieldValue::Value(_) => false,
        _ => false,
    }
}

/// Whether a list-op field value authors no items at all.
fn field_list_op_is_empty(value: &FieldValue) -> bool {
    match value {
        FieldValue::TokenListOp(op) => op.items().next().is_none(),
        FieldValue::StringListOp(op) => op.items().next().is_none(),
        FieldValue::IntListOp(op) => op.items().next().is_none(),
        FieldValue::UIntListOp(op) => op.items().next().is_none(),
        FieldValue::Int64ListOp(op) => op.items().next().is_none(),
        FieldValue::UInt64ListOp(op) => op.items().next().is_none(),
        FieldValue::PathListOp(op) => op.items().next().is_none(),
        // A `None` statement, which OpenUSD takes here (an empty list is
        // refused as it is read).
        FieldValue::UnregisteredListOp(_) | FieldValue::Value(_) => false,
        _ => false,
    }
}

/// The unit names an attribute's `displayUnit` may hold: those of
/// OpenUSD's length, angular and dimensionless units (`_SDF_UNITS`,
/// `pxr/usd/sdf/types.h`) that are identifiers.
const DISPLAY_UNITS: &[&str] = &[
    "mm", "cm", "dm", "m", "km", "in", "ft", "yd", "mi", "deg", "rad", "default",
];

/// Sets the list one list-op statement of a field authors, over the
/// field's earlier statements. Returns `false` when the two have different
/// element types.
fn set_field_list_op(existing: &mut FieldValue, kind: ast::ListOpKind, value: FieldValue) -> bool {
    match (existing, value) {
        (FieldValue::TokenListOp(a), FieldValue::TokenListOp(b)) => {
            set_statement(Arc::make_mut(a), kind, Arc::unwrap_or_clone(b));
        }
        (FieldValue::StringListOp(a), FieldValue::StringListOp(b)) => set_statement(a, kind, *b),
        (FieldValue::IntListOp(a), FieldValue::IntListOp(b)) => set_statement(a, kind, *b),
        (FieldValue::UIntListOp(a), FieldValue::UIntListOp(b)) => set_statement(a, kind, *b),
        (FieldValue::Int64ListOp(a), FieldValue::Int64ListOp(b)) => set_statement(a, kind, *b),
        (FieldValue::UInt64ListOp(a), FieldValue::UInt64ListOp(b)) => set_statement(a, kind, *b),
        (FieldValue::UnregisteredListOp(a), FieldValue::UnregisteredListOp(b)) => {
            set_statement(a, kind, *b);
        }
        // OpenUSD keeps an unregistered field's earlier value over a later
        // list-op statement (`_KeyValueMetadataEnd`).
        (FieldValue::Value(_), FieldValue::UnregisteredListOp(_)) => {}
        (existing @ FieldValue::Value(_), value) => *existing = value,
        _ => return false,
    }
    true
}

/// Sets, in `op`, the one list a list-op statement of `kind` authors:
/// `statement` is that statement alone. Each statement replaces its own
/// list, an explicit statement drops every edit, and an edit statement
/// drops an explicit list, so a later `prepend` replaces an earlier one and
/// `rel r = </A>` then `prepend rel r = </B>` leaves only the prepend.
///
/// Spec: AOUSD Core §12.4 (list ops hold an explicit list or edits).
/// OpenUSD: `_SetListOpItemsWithError` (`pxr/usd/sdf/textParserHelpers.h`)
/// calls `SdfListOp::SetItems` (`pxr/usd/sdf/listOp.cpp`) per statement.
fn set_statement<T>(op: &mut ListOp<T>, kind: ast::ListOpKind, statement: ListOp<T>) {
    let ListOp {
        explicit,
        prepend,
        append,
        delete,
        add,
        reorder,
        ..
    } = statement;
    if kind == ast::ListOpKind::Explicit || explicit.is_some() {
        *op = ListOp::explicit(explicit.unwrap_or_default());
        return;
    }
    if op.explicit.is_some() {
        *op = ListOp::new();
    }
    match kind {
        ast::ListOpKind::Prepend => op.prepend = prepend,
        ast::ListOpKind::Append => op.append = append,
        ast::ListOpKind::Add => op.add = add,
        ast::ListOpKind::Delete => op.delete = delete,
        ast::ListOpKind::Reorder => op.reorder = reorder,
        ast::ListOpKind::Explicit => {}
    }
}

fn convert_specifier(spec: ast::Specifier) -> Specifier {
    match spec {
        ast::Specifier::Def => Specifier::Def,
        ast::Specifier::Over => Specifier::Over,
        ast::Specifier::Class => Specifier::Class,
    }
}

fn default_scalar_for_type(type_hint: &str) -> Value {
    if type_hint == "dictionary" {
        return Value::Dictionary(Vec::new());
    }
    ValueType::from_name(type_hint).map_or(Value::Null, ValueType::zero)
}

// ── ListOp merge helpers ────────────────────────────────────────────────

fn convert_array_edit_index(index: ast::ArrayEditIndex) -> ArrayIndex {
    match index {
        ast::ArrayEditIndex::Position(value) => ArrayIndex::Position(value),
        ast::ArrayEditIndex::End => ArrayIndex::End,
    }
}

/// Creates an empty variant set spec for each name an explicit or `add`
/// `variantSets` list names that `sets` lacks, as OpenUSD's text parser
/// does for those two forms (and no other); it holds no variants, so it
/// changes no composition.
///
/// Spec: AOUSD Core §7.6.2.3.5 (`variantSetNames`). OpenUSD: the
/// `TextParserAction<NameList>` in
/// `pxr/usd/sdf/textFileFormatParser.cpp`.
fn declare_listed_sets(names: &ListOp<TokenId>, sets: &mut VariantSets) {
    for name in names.explicit.iter().flatten().chain(&names.add) {
        sets.get_or_insert_default(*name);
    }
}

// ── Tests ───────────────────────────────────────────────────────────────

/// `value`, a default, with each relative path expression it holds, alone
/// or in an array, made absolute at the prim `anchor` (a prim path's
/// text). Time samples and metadata keep their expressions as written.
///
/// OpenUSD: `_SetDefault` in `pxr/usd/sdf/textParserHelpers.cpp`
/// (`SdfPathExpression::MakeAbsolute` with the property's prim path),
/// as `SdfPropertySpec::SetDefaultValue` does.
fn absolute_expressions(value: Value, anchor: &str) -> Value {
    let absolute = |text: Arc<str>| match layerstack::PathExpression::parse(&text) {
        Ok(expression) if !expression.is_absolute() => {
            let names: Vec<String> = anchor
                .split('/')
                .filter(|name| !name.is_empty())
                .map(String::from)
                .collect();
            let absolute = expression.make_absolute(&names).lossless_text();
            // An anchored form that would not read back (a reference to
            // the root, `%/:name`) stays as written, for composition to
            // anchor.
            match layerstack::PathExpression::parse(&absolute) {
                Ok(_) => Arc::from(absolute),
                Err(_) => text,
            }
        }
        _ => text,
    };
    match value {
        Value::PathExpression(text) => Value::PathExpression(absolute(text)),
        Value::Array(items) if items.iter().any(|v| matches!(v, Value::PathExpression(_))) => {
            Value::Array(
                items
                    .into_iter()
                    .map(|item| match item {
                        Value::PathExpression(text) => Value::PathExpression(absolute(text)),
                        other => other,
                    })
                    .collect(),
            )
        }
        other => other,
    }
}

/// A variability as USDA spells it: `uniform`, or `varying`, the default,
/// which it leaves unwritten.
fn variability_name(variability: Variability) -> &'static str {
    match variability {
        Variability::Uniform => "uniform",
        Variability::Varying => "varying",
    }
}

#[cfg(test)]
mod tests;
