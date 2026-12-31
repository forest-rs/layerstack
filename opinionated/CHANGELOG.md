<!-- Instructions

This changelog follows the patterns described here: <https://keepachangelog.com/en/>.

Subheadings to categorize changes are `added, changed, deprecated, removed, fixed, security`.

-->

# Changelog

See the [0.2.2 release notes](#022-2026-12-17) for changes since 0.2.1.

## [Unreleased]

### Changed

- Raise the minimum supported Rust version to 1.91.

## [0.2.2][] (2026-12-17)

This release has an [MSRV][] of 1.89.

### Added

- Trace one key through borrowed list edits with `ListOp::edits` and
  `ListEdit::effect_on`. The query allocates nothing and can detect removal
  by omission from an explicit replacement.
  ([#653][] by [@waywardmonkeys][])
- Keep the last authored source of each surviving key with `SourcedList`.
  The source can borrow from the input and does not affect key equality
  or hashing.
  ([#653][] by [@waywardmonkeys][])

### Changed

- The README now points to tested rustdoc examples for choosing an API
  and inspecting list edits.
  ([#653][] by [@waywardmonkeys][])

## [0.2.1][] (2026-12-15)

This release has an [MSRV][] of 1.89.

### Changed

- `resolve_list_chain` now applies the weakest visible operation directly
  to the fallback. A single prepend, append or delete saves one temporary
  allocation. An explicit list still hides the fallback and weaker operations.
  ([#645][] by [@waywardmonkeys][])

## [0.2.0][] (2026-11-27)

This release has an [MSRV][] of 1.89.

### Added

- `ordered_chain_events` gives the events `resolve_ordered_chain_report`
  reports for an ordered chain without resolving its value, for a caller that
  needs only the opinions' roles.
  ([#368][] by [@waywardmonkeys][])
- `append_missing` extends a list with the first occurrence of each missing
  item in order, while preserving the existing entries.
  ([#500][] by [@waywardmonkeys][])
- `DictionaryAdapter::compose` lets adapters combine colliding dictionary
  entries when at least one value is opaque. It defaults to keeping the
  stronger value. Reports mark successful compositions with
  `DictionaryEvent::Composed`.
  ([#322][] by [@waywardmonkeys][])
- `ListOp::compose_over` combines a stronger list op with a weaker one into
  the single op that edits any list as applying the two in turn does. It
  returns `None` when an add or a reorder makes the result depend on the list
  being edited, as OpenUSD's `SdfListOp::ApplyOperations(const SdfListOp&)`
  does. ([#223][] by [@waywardmonkeys][])
- A `hash-tables` feature, on by default, which depends on `hashbrown` to hash
  long lists so list-op edits take linear time. Disabling it removes the
  dependency, and the crate again has none: every lookup then scans, with the
  same results, but an edit naming `k` items over a list of `n` items takes
  `O(n * k)` time. The API is the same with or without the feature.
  ([#223][] by [@waywardmonkeys][])
- `ListOp::with_explicit` sets an operation's explicit list, so every list
  of a `ListOp` has a constructor and a `with_` builder.
  ([#309][] by [@waywardmonkeys][])
- `ResolutionEvent::provenance`, `FamilyEvent::provenance` and
  `DictionaryEvent::provenance` return the provenance every event carries,
  so callers can sort or group events without matching every variant.
  ([#309][] by [@waywardmonkeys][])

### Changed

- Breaking: `ListOp` is `#[non_exhaustive]`, so a kind of list edit can be
  added in a minor release. Its fields stay public to read, assign and
  destructure with `..`; build one with `ListOp::new`, the constructors
  (`explicit`, `prepended`, `appended`, `deleted`, `added`, `reordered`) and
  the `with_` builders instead of a struct literal.
  ([#309][] by [@waywardmonkeys][])
- Breaking: the enums that report or select are `#[non_exhaustive]`, so a
  `match` on them needs a fallback arm: `ResolutionEvent`, `FamilyEvent`,
  `DictionaryEvent`, `OpinionKind`, `FamilyBase` and `TemporalMode`,
  joining `IgnoreReason`. `SamplePick` stays exhaustive: the planner takes
  a lower and an upper sample, so another pick would need a new planner
  API.
  ([#309][] by [@waywardmonkeys][])
- Breaking: the structs the crate returns are `#[non_exhaustive]`, so they
  can gain fields: `UnknownLayer`, `DuplicateLayer`, `OpinionRef` and
  `TemporalSelection`, joining `ResolutionReport`, `ListReport`,
  `FamilyReport` and `DictionaryReport`. Read their fields directly and use `..`
  when destructuring them.
  ([#309][] by [@waywardmonkeys][])
- Breaking: list items must implement `Hash`, with or without the
  `hash-tables` feature. The bound is added to `ListOp::apply_to`,
  `ListOp::apply_in_place`, `resolve_list_chain`, `resolve_list_chain_report`,
  `apply_list_order`, `resolve_ordered_chain`,
  `resolve_ordered_chain_with_fallback`, `resolve_ordered_chain_report`,
  `resolve_ordered_chain_with_fallback_report`, the `SparseComposer` methods
  `resolve`, `resolve_with_fallback`, `explain` and `explain_with_fallback`,
  and `ListFamily`'s `OpinionFamily` implementation.
  ([#223][] by [@waywardmonkeys][])
- `ListOp::apply_to`, `ListOp::apply_in_place`, `apply_list_order` and the
  list resolvers built on them take time linear in the lengths of the list
  and of its authored items, instead of quadratic. Short lists are still
  scanned without allocating; with `hash-tables`, an edit hashes once
  scanning would take more than 1,024 comparisons. Results are unchanged.
  ([#223][] by [@waywardmonkeys][])
- Array edit composition is checked against OpenUSD 26.11's
  `testComposeFillLiterals` vectors, which correct how OpenUSD rebases a
  stronger `minsize` or `resize` fill over a weaker edit with literals.
  `ArrayEditOp::MinSizeFill` and `ArrayEditOp::ResizeFill` hold their fill
  element, so the results already agreed and are unchanged.
  ([#237][] by [@waywardmonkeys][])

## [0.1.0][] (2026-10-14)

This release has an [MSRV][] of 1.89.

This is the initial release.

### Added

- Layered sparse opinion storage over typed addresses, with scalar, unique-list,
  and shallow dictionary resolution.
- Storage-independent resolution for host-defined value and edit families,
  recursive dictionary combination, and sparse array edit programs.
- Temporal composition planning over host-defined time keys and values.
- Provenance, opinion-stack inspection, and explanation reports.

The crate uses `no_std` with `alloc` and has no dependencies or feature flags.

[Unreleased]: https://github.com/forest-rs/layerstack/compare/opinionated-0.2.2...HEAD
[0.2.2]: https://github.com/forest-rs/layerstack/compare/opinionated-0.2.1...opinionated-0.2.2
[0.2.1]: https://github.com/forest-rs/layerstack/compare/opinionated-0.2.0...opinionated-0.2.1
[0.2.0]: https://github.com/forest-rs/layerstack/compare/opinionated-0.1.0...opinionated-0.2.0
[0.1.0]: https://github.com/forest-rs/layerstack/releases/tag/opinionated-0.1.0
[MSRV]: README.md#installation

[#223]: https://github.com/forest-rs/layerstack/pull/223
[#237]: https://github.com/forest-rs/layerstack/pull/237
[#309]: https://github.com/forest-rs/layerstack/pull/309
[#322]: https://github.com/forest-rs/layerstack/pull/322
[#368]: https://github.com/forest-rs/layerstack/pull/368
[#500]: https://github.com/forest-rs/layerstack/pull/500
[#645]: https://github.com/forest-rs/layerstack/pull/645
[#653]: https://github.com/forest-rs/layerstack/pull/653

[@waywardmonkeys]: https://github.com/waywardmonkeys
