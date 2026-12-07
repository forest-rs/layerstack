// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

use super::*;

/// Opinions for a variant branch.
///
/// A variant spec holds the opinions the branch authors for the prim hosting
/// its variant set, and the variant sets nested in the branch: like
/// OpenUSD's `SdfVariantSpec`, whose prim spec owns the branch's variant
/// sets and namespace children (`pxr/usd/sdf/variantSpec.h`,
/// `pxr/usd/sdf/variantSetSpec.h`), each branch is a spec of its own,
/// addressed by its variant-qualified path (`/P{a=x}`, and `/P{a=x}{b=y}`
/// for a set nested in it). A variant set of one name nested under two
/// branches is two sets. Prims authored inside the branch are not held
/// here: each of them is a [`PrimSpec`] of its own, stored in the [`Layer`]
/// with the branch recorded in its [`PrimSpec::outer_variant_sites`].
///
/// Spec: AOUSD Core §7.3.6 (variant specs may contain any spec a prim spec
/// contains, variant set specs included), §7.6.7 (variant specs),
/// §10.3.2.5 (variants arc).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct VariantSpec {
    /// Authored metadata fields on the prim hosting the variant set, within
    /// this variant.
    pub fields: Vec<FieldEntry>,
    /// Authored property specs on the prim hosting the variant set, within
    /// this variant, in authored order.
    ///
    /// Spec: AOUSD Core §7.6.7 (variant specs contribute prim spec fields).
    pub properties: Vec<PropertyEntry>,
    /// Child prim names introduced by this variant branch
    /// (`primChildren`).
    ///
    /// Each child's prim spec is stored in the [`Layer`] at its namespace
    /// path, with this branch as the innermost of its
    /// [`PrimSpec::outer_variant_sites`] (see [`Layer::branch_prim_specs`]).
    /// These children are only populated when this variant is selected.
    ///
    /// Spec: AOUSD Core §7.3.6 (variant specs contain prim specs).
    pub authored_children: Vec<TokenId>,
    /// References arcs on this variant branch itself.
    ///
    /// When a variant branch header includes composition arcs
    /// (e.g. `"full" (add references = @...@) { ... }`), those arcs apply
    /// to the prim owning the variant set when this variant is selected.
    ///
    /// Spec: AOUSD Core §10.5 (variant arcs).
    pub references: SparseListOp<Reference>,
    /// Inherits arcs on this variant branch itself.
    pub inherits: SparseListOp<PathId>,
    /// Specializes arcs on this variant branch itself.
    pub specializes: SparseListOp<PathId>,
    /// Payloads on this variant branch itself.
    pub payloads: SparseListOp<Reference>,
    /// Variant selections authored within this variant branch.
    ///
    /// When a variant branch header includes `variants = { string v2 = "b" }`,
    /// those selections apply to the owning prim when this variant is selected.
    pub variant_selections: VariantSelections,
    /// The variant sets nested in this branch (`/P{a=x}{b=}`), keyed by
    /// set name, in the order they were added.
    ///
    /// They are sets of the prim hosting this branch, available only while
    /// this branch is selected.
    ///
    /// Spec: AOUSD Core §7.3.6 (variant specs may contain variant set
    /// specs).
    pub variant_sets: VariantSets,
    /// The `variantSetNames` list op of this branch (`variantSets` in
    /// USDA): the nested sets it lists, as
    /// [`PrimSpec::variant_set_names`] is for a prim spec.
    ///
    /// Spec: AOUSD Core §7.6.2.3.5 (`variantSetNames`), §7.6.7.
    pub variant_set_names: SparseListOp<TokenId>,
    /// Property ordering authored inside this branch (`reorder properties`).
    ///
    /// Spec: AOUSD Core §7.6.7 (variant specs contribute prim spec fields).
    pub property_order: Option<Vec<TokenId>>,
    /// Child ordering authored inside this branch (`reorder nameChildren`,
    /// the `primOrder` field), as [`PrimSpec::prim_order`] is for a prim
    /// spec.
    ///
    /// Composition applies it to the child names composed so far when it
    /// reaches this branch's site, weakest site first: OpenUSD reads
    /// `primOrder` at each site of a prim index, variant sites included
    /// (`PcpComposeSiteChildNames`, `pxr/usd/pcp/composeSite.cpp`, called
    /// by `_ComposePrimChildNamesAtNode`, `pxr/usd/pcp/primIndex.cpp`),
    /// because a variant's prim spec is an `SdfPrimSpec` like any other
    /// (`SdfVariantSpec::GetPrimSpec`).
    ///
    /// Spec: AOUSD Core §7.6.7 (variant specs contribute prim spec fields),
    /// §7.6.2.4.5 (`primOrder`), §11.3.1 (ordered prim children).
    pub prim_order: Option<Vec<TokenId>>,
}

/// Variant selections: for each variant set name, the name of the variant
/// selected (`variants = { string shape = "round" }` in USDA), as a prim
/// spec ([`PrimSpec::variant_selections`]) or a variant branch
/// ([`VariantSpec::variant_selections`]) authors them.
///
/// A set has at most one selection. Iteration visits each set once, in no
/// particular order; sort by name for a stable one.
///
/// Spec: AOUSD Core §7.6.2.3.4 (`variantSelection`), §10.3.2.5 (only the
/// selected variant contributes).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VariantSelections(HashMap<TokenId, TokenId>);

impl VariantSelections {
    /// No selections.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The variant selected in `set`, if any.
    #[inline]
    #[must_use]
    pub fn get(&self, set: TokenId) -> Option<TokenId> {
        self.0.get(&set).copied()
    }

    /// Whether `set` has a selection.
    #[inline]
    #[must_use]
    pub fn contains(&self, set: TokenId) -> bool {
        self.0.contains_key(&set)
    }

    /// Selects `variant` in `set`, returning the selection it replaces.
    pub fn insert(&mut self, set: TokenId, variant: TokenId) -> Option<TokenId> {
        self.0.insert(set, variant)
    }

    /// Removes the selection of `set`, returning it.
    pub fn remove(&mut self, set: TokenId) -> Option<TokenId> {
        self.0.remove(&set)
    }

    /// Removes every selection.
    pub fn clear(&mut self) {
        self.0.clear();
    }

    /// The number of sets with a selection.
    #[inline]
    #[must_use]
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Whether no set has a selection.
    #[inline]
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Each selection as `(set, variant)`, in no particular order.
    pub fn iter(&self) -> VariantSelectionsIter<'_> {
        VariantSelectionsIter(self.0.iter())
    }

    /// The map itself, for composition's own lookups.
    pub(crate) fn as_map(&self) -> &HashMap<TokenId, TokenId> {
        &self.0
    }

    /// The map itself, mutably, for composition's own updates.
    pub(crate) fn as_map_mut(&mut self) -> &mut HashMap<TokenId, TokenId> {
        &mut self.0
    }
}

impl FromIterator<(TokenId, TokenId)> for VariantSelections {
    fn from_iter<I: IntoIterator<Item = (TokenId, TokenId)>>(iter: I) -> Self {
        Self(iter.into_iter().collect())
    }
}

impl Extend<(TokenId, TokenId)> for VariantSelections {
    fn extend<I: IntoIterator<Item = (TokenId, TokenId)>>(&mut self, iter: I) {
        self.0.extend(iter);
    }
}

impl<'a> IntoIterator for &'a VariantSelections {
    type Item = (TokenId, TokenId);
    type IntoIter = VariantSelectionsIter<'a>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

/// The selections of a [`VariantSelections`] as `(set, variant)`
/// ([`VariantSelections::iter`]), in no particular order.
#[derive(Clone, Debug)]
pub struct VariantSelectionsIter<'a>(hashbrown::hash_map::Iter<'a, TokenId, TokenId>);

impl Iterator for VariantSelectionsIter<'_> {
    type Item = (TokenId, TokenId);

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        self.0.next().map(|(set, variant)| (*set, *variant))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.0.size_hint()
    }
}

impl ExactSizeIterator for VariantSelectionsIter<'_> {}

/// One variant spec of a prim spec, with the branches of the same prim spec
/// that enclose it (see [`PrimSpec::variant_branches`]).
///
/// The branch's variant-qualified path is the prim spec's path followed by
/// [`VariantBranch::chain`]: `/P{a=x}{b=y}` for the branch `b=y` of a set
/// nested in the branch `a=x` of `/P`.
#[derive(Clone, Debug, PartialEq)]
pub struct VariantBranch<'a> {
    /// The enclosing branches of the same prim spec, outermost first, as
    /// `(set, variant)`: empty for a set declared on the prim spec itself.
    pub enclosing: Vec<(TokenId, TokenId)>,
    /// The variant set name.
    pub set: TokenId,
    /// The variant name.
    pub variant: TokenId,
    /// The variant spec.
    pub spec: &'a VariantSpec,
}

impl VariantBranch<'_> {
    /// Every selection of the branch's path on its prim spec, outermost
    /// first, ending with its own.
    pub fn chain(&self) -> impl Iterator<Item = (TokenId, TokenId)> + '_ {
        self.enclosing
            .iter()
            .copied()
            .chain(core::iter::once((self.set, self.variant)))
    }

    /// The number of enclosing branches of the same prim spec.
    #[must_use]
    pub fn depth(&self) -> usize {
        self.enclosing.len()
    }

    /// Whether `selections` (set → variant) selects this branch and every
    /// branch enclosing it.
    #[must_use]
    pub fn is_selected(&self, selections: &VariantSelections) -> bool {
        self.chain()
            .all(|(set, variant)| selections.get(set) == Some(variant))
    }

    /// The variant selection sites naming this branch, for the prim spec at
    /// `host` whose own branch context is `outer` (its
    /// [`PrimSpec::outer_variant_sites`]): `outer`, then this branch's
    /// [`VariantBranch::chain`] hosted on `host`.
    #[must_use]
    pub fn sites(&self, outer: &[VariantSelectionSite], host: PathId) -> Vec<VariantSelectionSite> {
        let mut sites = Vec::with_capacity(outer.len() + self.enclosing.len() + 1);
        sites.extend_from_slice(outer);
        sites.extend(self.chain().map(|(set, variant)| VariantSelectionSite {
            host_path: host,
            set,
            variant,
        }));
        sites
    }
}

/// The variant spec reached from `sets` through `chain`, outermost first.
pub(super) fn variant_spec_in<'a>(
    sets: &'a VariantSets,
    chain: &[(TokenId, TokenId)],
) -> Option<&'a VariantSpec> {
    let ((set, variant), rest) = chain.split_first()?;
    let spec = sets.get(set)?.variants.get(variant)?;
    if rest.is_empty() {
        Some(spec)
    } else {
        variant_spec_in(&spec.variant_sets, rest)
    }
}

/// The variant spec reached from `sets` through `chain`, mutably.
pub(super) fn variant_spec_in_mut<'a>(
    sets: &'a mut VariantSets,
    chain: &[(TokenId, TokenId)],
) -> Option<&'a mut VariantSpec> {
    let ((set, variant), rest) = chain.split_first()?;
    let spec = sets.get_mut(set)?.variants.get_mut(variant)?;
    if rest.is_empty() {
        Some(spec)
    } else {
        variant_spec_in_mut(&mut spec.variant_sets, rest)
    }
}

/// Iterates the variant specs of a prim spec, each before those nested in
/// it (see [`PrimSpec::variant_branches`] and
/// [`PrimSpec::selected_variant_branches`]).
#[derive(Clone, Debug)]
pub struct VariantBranches<'a> {
    /// Branches still to visit.
    pending: Vec<VariantBranch<'a>>,
    /// When set, only the branches it selects are visited.
    selections: Option<&'a VariantSelections>,
}

impl<'a> VariantBranches<'a> {
    pub(super) fn new(sets: &'a VariantSets, selections: Option<&'a VariantSelections>) -> Self {
        let mut branches = Self {
            pending: Vec::new(),
            selections,
        };
        branches.push_sets(&[], sets);
        branches
    }

    fn push_sets(&mut self, enclosing: &[(TokenId, TokenId)], sets: &'a VariantSets) {
        for (set, set_spec) in sets {
            match self.selections {
                Some(selections) => {
                    let Some(variant) = selections.get(*set) else {
                        continue;
                    };
                    if let Some(spec) = set_spec.variants.get(&variant) {
                        self.pending.push(VariantBranch {
                            enclosing: enclosing.to_vec(),
                            set: *set,
                            variant,
                            spec,
                        });
                    }
                }
                None => {
                    for (variant, spec) in &set_spec.variants {
                        self.pending.push(VariantBranch {
                            enclosing: enclosing.to_vec(),
                            set: *set,
                            variant: *variant,
                            spec,
                        });
                    }
                }
            }
        }
    }
}

impl<'a> Iterator for VariantBranches<'a> {
    type Item = VariantBranch<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        let branch = self.pending.pop()?;
        if !branch.spec.variant_sets.is_empty() {
            let chain: Vec<(TokenId, TokenId)> = branch.chain().collect();
            self.push_sets(&chain, &branch.spec.variant_sets);
        }
        Some(branch)
    }
}

/// One authored entry of a spec that composition turns into an opinion: a
/// metadata field or a property.
#[derive(Clone, Copy, Debug)]
pub(crate) enum ComposedEntry<'a> {
    Field(&'a FieldEntry),
    Property(&'a PropertyEntry),
}

impl<'a> ComposedEntry<'a> {
    /// The field or property name.
    pub(crate) fn name(self) -> TokenId {
        match self {
            Self::Field(entry) => entry.name,
            Self::Property(entry) => entry.name,
        }
    }

    /// The opinion payload for this entry.
    pub(crate) fn value(self) -> OpinionValue {
        match self {
            Self::Field(entry) => OpinionValue::Field(entry.value.clone()),
            Self::Property(entry) => OpinionValue::Property(Arc::clone(&entry.spec)),
        }
    }
}

/// Iterates the metadata fields, then the properties, of one spec.
pub(crate) fn composed_entries<'a>(
    fields: &'a [FieldEntry],
    properties: &'a [PropertyEntry],
) -> impl Iterator<Item = ComposedEntry<'a>> {
    fields
        .iter()
        .map(ComposedEntry::Field)
        .chain(properties.iter().map(ComposedEntry::Property))
}

/// A variant set: a named collection of variants.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct VariantSetSpec {
    /// Variants keyed by variant name, in the order they were added.
    pub variants: Variants,
}

/// The variant specs of a variant set, keyed by variant name, in the order
/// they were added: a new variant goes last, a replaced one keeps its
/// place, and a removed one leaves the others in order.
///
/// This is OpenUSD's `variantChildren`, the order
/// `SdfVariantSetSpec::GetVariants` lists (`pxr/usd/sdf/variantSetSpec.cpp`):
/// a text layer's variants as its `variantSet` block lists them, a crate
/// file's as its `variantChildren` holds them. Writers sort variants by
/// name, as `Sdf_WriteVariantSet` does (`pxr/usd/sdf/fileIO_Common.h`), and
/// two sets holding the same variants compare equal whatever their order.
///
/// The variants are held in one vector, sized exactly by the readers:
/// lookups are linear, as a set has few variants.
///
/// Spec: AOUSD Core §7.6.6 (variant set specs), §7.6.7 (variant specs).
#[derive(Clone, Debug, Default)]
pub struct Variants {
    variants: Vec<(TokenId, VariantSpec)>,
}

impl Variants {
    /// No variants.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            variants: Vec::new(),
        }
    }

    /// No variants, with room for `capacity` of them.
    #[must_use]
    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            variants: Vec::with_capacity(capacity),
        }
    }

    /// The number of variants.
    #[must_use]
    pub fn len(&self) -> usize {
        self.variants.len()
    }

    /// Whether there are no variants.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.variants.is_empty()
    }

    /// Makes room for `additional` more variants.
    pub fn reserve(&mut self, additional: usize) {
        self.variants.reserve_exact(additional);
    }

    /// Drops spare room, as a reader does once a set is complete.
    pub fn shrink_to_fit(&mut self) {
        self.variants.shrink_to_fit();
    }

    /// The place of the variant named `name` among the variants.
    #[must_use]
    pub fn index_of(&self, name: &TokenId) -> Option<usize> {
        self.variants
            .iter()
            .position(|(variant, _)| variant == name)
    }

    /// The variant named `name`.
    #[must_use]
    pub fn get(&self, name: &TokenId) -> Option<&VariantSpec> {
        self.index_of(name).map(|i| &self.variants[i].1)
    }

    /// The variant named `name`, mutably.
    #[must_use]
    pub fn get_mut(&mut self, name: &TokenId) -> Option<&mut VariantSpec> {
        self.index_of(name).map(|i| &mut self.variants[i].1)
    }

    /// Whether a variant is named `name`.
    #[must_use]
    pub fn contains_key(&self, name: &TokenId) -> bool {
        self.index_of(name).is_some()
    }

    /// Sets the variant named `name` to `variant`, in its place when there
    /// is one (returning it) and last otherwise.
    pub fn insert(&mut self, name: TokenId, variant: VariantSpec) -> Option<VariantSpec> {
        match self.index_of(&name) {
            Some(i) => Some(core::mem::replace(&mut self.variants[i].1, variant)),
            None => {
                self.variants.push((name, variant));
                None
            }
        }
    }

    /// Adds the variant `variant` named `name` at `index` among the
    /// variants, which must not have one of that name.
    ///
    /// # Panics
    ///
    /// When `index` is past the last variant, or a variant is named `name`.
    pub fn insert_at(&mut self, index: usize, name: TokenId, variant: VariantSpec) {
        assert!(!self.contains_key(&name), "a variant of that name");
        self.variants.insert(index, (name, variant));
    }

    /// The variant named `name`, added last, empty, when there is none.
    pub fn get_or_insert_default(&mut self, name: TokenId) -> &mut VariantSpec {
        let i = self.index_of(&name).unwrap_or_else(|| {
            self.variants.push((name, VariantSpec::default()));
            self.variants.len() - 1
        });
        &mut self.variants[i].1
    }

    /// Removes the variant named `name`, keeping the others in order.
    pub fn remove(&mut self, name: &TokenId) -> Option<VariantSpec> {
        self.index_of(name).map(|i| self.variants.remove(i).1)
    }

    /// Keeps the variants `keep` accepts, in order.
    pub fn retain(&mut self, mut keep: impl FnMut(&TokenId, &mut VariantSpec) -> bool) {
        self.variants
            .retain_mut(|(name, variant)| keep(name, variant));
    }

    /// Removes every variant.
    pub fn clear(&mut self) {
        self.variants.clear();
    }

    /// The variants with their names, in order.
    pub fn iter(&self) -> VariantsIter<'_> {
        self.into_iter()
    }

    /// The variants with their names, mutably, in order.
    pub fn iter_mut(&mut self) -> VariantsIterMut<'_> {
        self.into_iter()
    }

    /// The variant names, in order.
    pub fn keys(&self) -> impl ExactSizeIterator<Item = &TokenId> + DoubleEndedIterator {
        self.variants.iter().map(|(name, _)| name)
    }

    /// The variants, in order.
    pub fn values(&self) -> impl ExactSizeIterator<Item = &VariantSpec> + DoubleEndedIterator {
        self.variants.iter().map(|(_, variant)| variant)
    }

    /// The variants, mutably, in order.
    pub fn values_mut(
        &mut self,
    ) -> impl ExactSizeIterator<Item = &mut VariantSpec> + DoubleEndedIterator {
        self.variants.iter_mut().map(|(_, variant)| variant)
    }

    /// The bytes the variants' vector holds, spare room included.
    #[must_use]
    pub fn allocation_size(&self) -> usize {
        self.variants.capacity() * size_of::<(TokenId, VariantSpec)>()
    }
}

/// Two sets of variants are equal when they hold the same variants by
/// name, whatever their order: writers sort variants by name.
impl PartialEq for Variants {
    fn eq(&self, other: &Self) -> bool {
        self.len() == other.len()
            && self
                .iter()
                .all(|(name, variant)| other.get(name) == Some(variant))
    }
}

/// The variants of a [`Variants`] with their names, in order.
pub type VariantsIter<'a> = core::iter::Map<
    core::slice::Iter<'a, (TokenId, VariantSpec)>,
    fn(&'a (TokenId, VariantSpec)) -> (&'a TokenId, &'a VariantSpec),
>;

/// The variants of a [`Variants`] with their names, mutably, in order.
pub type VariantsIterMut<'a> = core::iter::Map<
    core::slice::IterMut<'a, (TokenId, VariantSpec)>,
    fn(&'a mut (TokenId, VariantSpec)) -> (&'a TokenId, &'a mut VariantSpec),
>;

impl<'a> IntoIterator for &'a Variants {
    type Item = (&'a TokenId, &'a VariantSpec);
    type IntoIter = VariantsIter<'a>;

    fn into_iter(self) -> Self::IntoIter {
        self.variants.iter().map(|(name, variant)| (name, variant))
    }
}

impl<'a> IntoIterator for &'a mut Variants {
    type Item = (&'a TokenId, &'a mut VariantSpec);
    type IntoIter = VariantsIterMut<'a>;

    fn into_iter(self) -> Self::IntoIter {
        self.variants
            .iter_mut()
            .map(|(name, variant)| (&*name, variant))
    }
}

impl IntoIterator for Variants {
    type Item = (TokenId, VariantSpec);
    type IntoIter = alloc::vec::IntoIter<(TokenId, VariantSpec)>;

    fn into_iter(self) -> Self::IntoIter {
        self.variants.into_iter()
    }
}

impl FromIterator<(TokenId, VariantSpec)> for Variants {
    fn from_iter<I: IntoIterator<Item = (TokenId, VariantSpec)>>(variants: I) -> Self {
        let mut all = Self::new();
        all.extend(variants);
        all
    }
}

impl<const N: usize> From<[(TokenId, VariantSpec); N]> for Variants {
    fn from(variants: [(TokenId, VariantSpec); N]) -> Self {
        let mut all = Self::with_capacity(N);
        all.extend(variants);
        all
    }
}

impl Extend<(TokenId, VariantSpec)> for Variants {
    fn extend<I: IntoIterator<Item = (TokenId, VariantSpec)>>(&mut self, variants: I) {
        for (name, variant) in variants {
            self.insert(name, variant);
        }
    }
}

impl core::ops::Index<&TokenId> for Variants {
    type Output = VariantSpec;

    fn index(&self, name: &TokenId) -> &VariantSpec {
        self.get(name).expect("no variant of that name")
    }
}

/// The variant set specs of a prim spec or variant spec, keyed by set
/// name, in the order they were added: a new set goes last, a replaced one
/// keeps its place, and a removed one leaves the others in order.
///
/// This is OpenUSD's `variantSetChildren`, the order a text layer's
/// `variantSet` blocks are written in (`Sdf_WritePrimVariantSets`,
/// `pxr/usd/sdf/fileIO_Common.h`): set specs are created as a text layer
/// lists them in an explicit or added `variantSets` and then as its
/// blocks introduce them, as `UsdVariantSets::AddVariantSet` creates them,
/// and as a crate file's `variantSetChildren` holds them. Which sets a
/// prim composes, and in which order, is its `variantSetNames` list op
/// instead ([`PrimSpec::variant_set_names`]).
///
/// Lookups are linear: a spec has few variant sets.
///
/// Spec: AOUSD Core §7.3.6 (prim and variant specs contain variant set
/// specs).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct VariantSets {
    sets: Vec<(TokenId, VariantSetSpec)>,
}

impl VariantSets {
    /// No variant sets.
    #[must_use]
    pub const fn new() -> Self {
        Self { sets: Vec::new() }
    }

    /// The number of sets.
    #[must_use]
    pub fn len(&self) -> usize {
        self.sets.len()
    }

    /// Whether there are no sets.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.sets.is_empty()
    }

    /// The place of the set named `name` among the sets.
    #[must_use]
    pub fn index_of(&self, name: &TokenId) -> Option<usize> {
        self.sets.iter().position(|(set, _)| set == name)
    }

    /// The set named `name`.
    #[must_use]
    pub fn get(&self, name: &TokenId) -> Option<&VariantSetSpec> {
        self.index_of(name).map(|i| &self.sets[i].1)
    }

    /// The set named `name`, mutably.
    #[must_use]
    pub fn get_mut(&mut self, name: &TokenId) -> Option<&mut VariantSetSpec> {
        self.index_of(name).map(|i| &mut self.sets[i].1)
    }

    /// Whether a set is named `name`.
    #[must_use]
    pub fn contains_key(&self, name: &TokenId) -> bool {
        self.index_of(name).is_some()
    }

    /// Sets the set named `name` to `set`, in its place when there is one
    /// (returning it) and last otherwise.
    pub fn insert(&mut self, name: TokenId, set: VariantSetSpec) -> Option<VariantSetSpec> {
        match self.index_of(&name) {
            Some(i) => Some(core::mem::replace(&mut self.sets[i].1, set)),
            None => {
                self.sets.push((name, set));
                None
            }
        }
    }

    /// Adds the set `set` named `name` at `index` among the sets, which
    /// must not have one of that name.
    ///
    /// # Panics
    ///
    /// When `index` is past the last set, or a set is named `name`.
    pub fn insert_at(&mut self, index: usize, name: TokenId, set: VariantSetSpec) {
        assert!(!self.contains_key(&name), "a variant set of that name");
        self.sets.insert(index, (name, set));
    }

    /// The set named `name`, added last, empty, when there is none.
    pub fn get_or_insert_default(&mut self, name: TokenId) -> &mut VariantSetSpec {
        let i = self.index_of(&name).unwrap_or_else(|| {
            self.sets.push((name, VariantSetSpec::default()));
            self.sets.len() - 1
        });
        &mut self.sets[i].1
    }

    /// Removes the set named `name`, keeping the others in order.
    pub fn remove(&mut self, name: &TokenId) -> Option<VariantSetSpec> {
        self.index_of(name).map(|i| self.sets.remove(i).1)
    }

    /// Keeps the sets `keep` accepts, in order.
    pub fn retain(&mut self, mut keep: impl FnMut(&TokenId, &mut VariantSetSpec) -> bool) {
        self.sets.retain_mut(|(name, set)| keep(name, set));
    }

    /// The sets, in order.
    pub fn iter(&self) -> VariantSetsIter<'_> {
        self.into_iter()
    }

    /// The sets, mutably, in order.
    pub fn iter_mut(&mut self) -> VariantSetsIterMut<'_> {
        self.into_iter()
    }

    /// The set names, in order.
    pub fn keys(&self) -> impl ExactSizeIterator<Item = &TokenId> + DoubleEndedIterator {
        self.sets.iter().map(|(name, _)| name)
    }

    /// The sets, in order.
    pub fn values(&self) -> impl ExactSizeIterator<Item = &VariantSetSpec> + DoubleEndedIterator {
        self.sets.iter().map(|(_, set)| set)
    }

    /// The sets, mutably, in order.
    pub fn values_mut(
        &mut self,
    ) -> impl ExactSizeIterator<Item = &mut VariantSetSpec> + DoubleEndedIterator {
        self.sets.iter_mut().map(|(_, set)| set)
    }
}

/// The sets of a [`VariantSets`] with their names, in order.
pub type VariantSetsIter<'a> = core::iter::Map<
    core::slice::Iter<'a, (TokenId, VariantSetSpec)>,
    fn(&'a (TokenId, VariantSetSpec)) -> (&'a TokenId, &'a VariantSetSpec),
>;

/// The sets of a [`VariantSets`] with their names, mutably, in order.
pub type VariantSetsIterMut<'a> = core::iter::Map<
    core::slice::IterMut<'a, (TokenId, VariantSetSpec)>,
    fn(&'a mut (TokenId, VariantSetSpec)) -> (&'a TokenId, &'a mut VariantSetSpec),
>;

impl<'a> IntoIterator for &'a VariantSets {
    type Item = (&'a TokenId, &'a VariantSetSpec);
    type IntoIter = VariantSetsIter<'a>;

    fn into_iter(self) -> Self::IntoIter {
        self.sets.iter().map(|(name, set)| (name, set))
    }
}

impl<'a> IntoIterator for &'a mut VariantSets {
    type Item = (&'a TokenId, &'a mut VariantSetSpec);
    type IntoIter = VariantSetsIterMut<'a>;

    fn into_iter(self) -> Self::IntoIter {
        self.sets.iter_mut().map(|(name, set)| (&*name, set))
    }
}

impl IntoIterator for VariantSets {
    type Item = (TokenId, VariantSetSpec);
    type IntoIter = alloc::vec::IntoIter<(TokenId, VariantSetSpec)>;

    fn into_iter(self) -> Self::IntoIter {
        self.sets.into_iter()
    }
}

impl FromIterator<(TokenId, VariantSetSpec)> for VariantSets {
    fn from_iter<I: IntoIterator<Item = (TokenId, VariantSetSpec)>>(sets: I) -> Self {
        let mut all = Self::new();
        all.extend(sets);
        all
    }
}

impl Extend<(TokenId, VariantSetSpec)> for VariantSets {
    fn extend<I: IntoIterator<Item = (TokenId, VariantSetSpec)>>(&mut self, sets: I) {
        for (name, set) in sets {
            self.insert(name, set);
        }
    }
}

impl core::ops::Index<&TokenId> for VariantSets {
    type Output = VariantSetSpec;

    fn index(&self, name: &TokenId) -> &VariantSetSpec {
        self.get(name).expect("no variant set of that name")
    }
}
