# Using Layerstack from another language

The [native guide](../layerstack_ffi/) covers building the C library and running
C#, Python and C programs. The [TypeScript package](../packages/layerstack/)
runs on Wasm. Start with the [market walkthrough](examples/) to create and
inspect a scene.

## Scene navigation

These operations read a composed stage. OpenUSD names apply to its C++ and
Python APIs. The Layerstack examples use `stage`, `prim`, `attr` and `rel` for a
stage, prim, attribute and relationship.

| OpenUSD | Layerstack Rust | C# | Python | TypeScript |
| --- | --- | --- | --- | --- |
| `GetPseudoRoot` | `view.pseudo_root()` | `stage.GetPseudoRoot()` | `stage.pseudo_root()` | `stage.pseudoRoot()` |
| `GetDefaultPrim` | `view.default_prim()` | `stage.GetDefaultPrim()` | `stage.default_prim()` | `stage.defaultPrim()` |
| `Traverse` then `IsA` | `view.traverse()` and `scene.is_a` | `stage.Traverse("Mesh")` | `stage.traverse(is_a="Mesh")` | `stage.primPaths({isA: "Mesh"})` |
| `GetParent` | `prim.parent()` | `prim.GetParent()` | `prim.parent()` | `prim.parent()` |
| `GetChildren` | `prim.filtered_children(PrimPredicate::DEFAULT)` | `prim.GetChildren()` | `prim.children()` | `prim.childPrims()` |
| `GetAllChildren` | `prim.filtered_children(PrimPredicate::ALL)` | `prim.GetChildren(true)` | `prim.children(include_all=True)` | `prim.childPrims({includeAll: true})` |
| `GetAttribute` | `prim.attribute(name)` | `prim.GetAttribute(name)` | `prim.attribute(name)` | `prim.attribute(name)` |
| `GetTimeSamples` | `attr.sample_times()` | `attr.GetTimeSamples()` | `attr.time_samples()` | `attr.timeSamples()` |
| `GetConnections` | `attr.connections()` | `attr.GetConnections()` | `attr.connections()` | `attr.connections()` |
| `GetRelationship` | `prim.relationship(name)` | `prim.GetRelationship(name)` | `prim.relationship(name)` | `prim.relationship(name)` |
| `GetForwardedTargets` | `rel.forwarded_targets()` | `rel.GetTargets(true)` | `rel.targets(forwarded=True)` | `rel.forwardedTargets()` |

The [C header](../layerstack_ffi/include/layerstack.h) uses absolute paths and
owned lists for navigation. Release sample times with `ls_numeric_free` and
lists with `ls_list_free`. Their contents survive subsequent stage edits.

Default children are active, loaded, defined and non-abstract. Both typed
child queries stop at native instances. Rust's `all_children()` and
TypeScript's `children()` expose the populated namespace, including proxies.
The latter returns strings. Use `childPrims()` for TypeScript prim objects.

The [navigation scene](tests/navigation.usda) exercises the two child filters,
a connection, a forwarded target and an animated size. On OpenUSD 26.11 the
default children are `Animated` and `Plate`. The full list also contains
`Base`, `Undeclared` and `Off`. The two sample times are −0.5 and 1.5.
