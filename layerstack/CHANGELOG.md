# Changelog

## Unreleased

Initial release.

Stage views expose store-bound layer handles for inspection and choosing local
edit targets. Choose an exact authored source with
`Prim::edit_target_for_source` to keep the reference or variant's namespace
and time mapping. For local targets, use `StageView::edit_target_for_layer`
or `StageView::edit_target_for_variant` with a handle from that view.
`EditTarget::for_node` also takes the source store. Apply transactions with
composed targets through `LiveStage::apply` so the mapping can be checked
against current composition. Their undo and redo stay with the same store.
Direct layer-space transactions can still use `Transaction::apply`.

- Named API properties share their schema fields until an override changes
  them. To migrate a `PropertyDefinition` literal, pass its name and the
  remaining fields to `PropertyDefinition::new(name, PropertyDefinitionFields { … })`.
  Borrow the fallback or metadata when reading it, or clone it for an owned value.

- `LayerStore::identity` retains token/path domain affinity. `Stage` captures it;
  `PrimSnapshot`, `AttributeQuery::is_current` and `RelationshipQuery` expose
  current composition evidence without resolving unchanged inputs.
- Authored and composed change histories expose configurable batch/byte budgets
  and memory/work counters. Defaults are now 64 batches **and 1 MiB** per history.
  Migration: consumers may encounter expiry earlier than the former batch-only
  limit; rebuild notice-dependent caches on `ChangeHistoryError::Expired` (the
  cursor advances) or explicitly raise the budget. Source synchronization uses
  conservative recomposition when authored evidence is lost.

- `Layer::prim_at` reads an exact authored prim site, including variant-branch
  prims, without substituting selected or composed prims. This additive API
  supports validation of caller-owned publication targets.
- Transactions that create prim specs reject malformed namespace segments.
  Exhaustive matches on `Rejection` should handle `InvalidPrimName(name)`.
  `ident::sanitize_ascii_identifier` converts external labels to portable prim names.

- Prototype record sharing buckets source identities and mapped paths before
  exact, bit-preserving comparison. Material connections no longer compare every
  earlier occurrence when their remapped targets differ. Value refreshes revisit
  only changed member groups; empty refreshes skip resharing entirely.
