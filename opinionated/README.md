# opinionated

`opinionated` resolves values from ordered layers. A project can override a
default theme, add a tool to a shared list, or disable a setting. Remove that
opinion and the weaker layers take effect again. You can ask which source
supplied a value or which edit removed an item.

Your application chooses the keys, values and provenance. The crate can store
opinions for you or resolve a chain borrowed from your own storage.

[Getting started](https://docs.rs/opinionated/latest/opinionated/#example) ·
[Choosing an API](https://docs.rs/opinionated/latest/opinionated/#choosing-an-api) ·
[Source](https://github.com/forest-rs/layerstack/tree/main/opinionated)

## Installation

```sh
cargo add opinionated
```

Requires Rust **1.89** or later. The crate uses `no_std` with `alloc`.
The default `hash-tables` feature uses `hashbrown` for long list edits.
Disabling it removes that dependency. Results stay the same, but scanning
long lists can take quadratic time.

## Examples

The integration tests are written as small applications:
[settings profiles](tests/settings_profiles.rs),
[document metadata](tests/document_metadata.rs),
[a custom value family](tests/custom_family.rs) and
[nested dictionaries](tests/dictionary_combine.rs).

See [CHANGELOG.md](CHANGELOG.md) for release status.

## License

Licensed under either [Apache License, Version 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT), at your option.
