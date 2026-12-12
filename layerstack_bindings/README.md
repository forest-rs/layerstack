# layerstack_bindings

Shared Rust representations for the Layerstack native and WebAssembly adapters.
This `no_std` crate depends only on `layerstack` and uses `alloc`.

- `parts` and `array_parts` borrow materialized numeric storage. They retain
  tuple shape and distinguish an empty array from a scalar.
- `make` checks scalar storage and element counts before constructing a USD
  value. Keep the declared property type alongside the value to preserve roles
  such as `point3f` and `normal3f`.
- `property_field` gives both adapters the same spelling for change records.

The native adapter owns C handles and pointer validation. The Wasm adapter
owns its JavaScript wire format. Neither adapter depends on the other.
