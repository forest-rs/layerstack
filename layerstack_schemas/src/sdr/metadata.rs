// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Shader node and property metadata, as the text OpenUSD's legacy
//! `SdrTokenMap` holds.

use alloc::{sync::Arc, vec::Vec};

/// Metadata of a [`ShaderNode`](super::ShaderNode) or
/// [`ShaderProperty`](super::ShaderProperty): text values by key, in key
/// order.
///
/// Every value is text, as OpenUSD's parsers produce it and its deprecated
/// `GetMetadata` returns it (`SdrTokenMap`). The named items OpenUSD types
/// (`SdrShaderNodeMetadata`, `SdrShaderPropertyMetadata`) are kept in the
/// spelling their legacy conversion writes back: a flag reads `1` or `0`,
/// a number in decimal. The typed accessors of the node and property read
/// them as OpenUSD's do.
///
/// OpenUSD: `SdrTokenMap`, `SdrShaderNodeMetadata::_EncodeLegacyMetadata`
/// (`pxr/usd/sdr/shaderNodeMetadata.cpp`, `shaderPropertyMetadata.cpp`).
// A sorted list rather than a `BTreeMap`: entries are few, and the
// WebAssembly module carries no map code for them.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct SdrMetadata(Vec<(Arc<str>, Arc<str>)>);

impl SdrMetadata {
    /// No metadata.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Where `key` is, or would be inserted.
    fn find(&self, key: &str) -> Result<usize, usize> {
        self.0.binary_search_by(|(other, _)| (**other).cmp(key))
    }

    /// The value at `key`, if any.
    #[must_use]
    pub fn get(&self, key: &str) -> Option<&str> {
        self.find(key).ok().map(|at| &*self.0[at].1)
    }

    /// Whether there is a value at `key`, empty or not.
    #[must_use]
    pub fn contains(&self, key: &str) -> bool {
        self.find(key).is_ok()
    }

    /// Sets the value at `key`, replacing any.
    pub fn insert(&mut self, key: impl Into<Arc<str>>, value: impl Into<Arc<str>>) {
        let key = key.into();
        let value = value.into();
        match self.find(&key) {
            Ok(at) => self.0[at].1 = value,
            Err(at) => self.0.insert(at, (key, value)),
        }
    }

    /// Removes the value at `key`, returning it.
    pub fn remove(&mut self, key: &str) -> Option<Arc<str>> {
        self.find(key).ok().map(|at| self.0.remove(at).1)
    }

    /// Every entry, in key order.
    pub fn iter(&self) -> impl ExactSizeIterator<Item = (&str, &str)> + '_ {
        self.0.iter().map(|(key, value)| (&**key, &**value))
    }

    /// The number of entries.
    #[must_use]
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Whether there are no entries.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The value at `key` split on `|`, as `ShaderMetadataHelpers::StringVecVal`
    /// splits it: no items for a missing or empty value.
    pub(crate) fn list(&self, key: &str) -> Vec<Arc<str>> {
        split_list(self.get(key).unwrap_or_default())
    }
}

impl<K: Into<Arc<str>>, V: Into<Arc<str>>> FromIterator<(K, V)> for SdrMetadata {
    fn from_iter<T: IntoIterator<Item = (K, V)>>(iter: T) -> Self {
        let mut metadata = Self::new();
        for (key, value) in iter {
            metadata.insert(key, value);
        }
        metadata
    }
}

/// `text` split on `|`, as `TfStringSplit` splits it: an empty text has no
/// items, and empty items between separators are kept.
pub(crate) fn split_list(text: &str) -> Vec<Arc<str>> {
    if text.is_empty() {
        return Vec::new();
    }
    text.split('|').map(Arc::from).collect()
}

/// Whether `text` reads as true, as OpenUSD's legacy flag conversion
/// (`_LegacyStringToBool`, `ShaderMetadataHelpers::IsTruthy`) reads it:
/// anything but `0`, `false` or `f` in any case, the empty text included.
pub(crate) fn truthy(text: &str) -> bool {
    !(text == "0" || text.eq_ignore_ascii_case("false") || text.eq_ignore_ascii_case("f"))
}

/// The flag's legacy spelling.
pub(crate) fn flag(value: bool) -> &'static str {
    if value { "1" } else { "0" }
}

/// The integer `std::stoi` reads at the start of `text`: leading white
/// space, an optional sign and at least one digit, in range of `i32`.
pub(crate) fn stoi(text: &str) -> Option<i32> {
    let text = text.trim_start_matches([' ', '\t', '\n', '\r', '\x0b', '\x0c']);
    let (sign, digits) = match text.as_bytes().first() {
        Some(b'-') => (-1_i64, &text[1..]),
        Some(b'+') => (1, &text[1..]),
        _ => (1, text),
    };
    let end = digits
        .bytes()
        .position(|byte| !byte.is_ascii_digit())
        .unwrap_or(digits.len());
    if end == 0 {
        return None;
    }
    let mut value: i64 = 0;
    for byte in digits[..end].bytes() {
        value = value * 10 + i64::from(byte - b'0');
        if value > i64::from(i32::MAX) + 1 {
            return None;
        }
    }
    i32::try_from(sign * value).ok()
}

/// How a named metadata item's text is normalized when it is stored: the
/// round trip through its typed form that OpenUSD's metadata classes make.
#[derive(Clone, Copy)]
pub(crate) enum Normalize {
    /// A flag, stored as `1` or `0`.
    Flag,
    /// An integer, stored in decimal; text that does not start with one
    /// stores `fallback`.
    Int { fallback: i32 },
    /// An item whose typed form cannot hold text: OpenUSD's `SetItem`
    /// fails, a coding error, and stores nothing.
    Dropped,
}

/// Normalizes the named items of `metadata` as `normalize` says.
pub(crate) fn normalize(metadata: &mut SdrMetadata, normalize: impl Fn(&str) -> Option<Normalize>) {
    let mut dropped = Vec::new();
    for (key, value) in &mut metadata.0 {
        let key = &*key;
        match normalize(key) {
            None => {}
            Some(Normalize::Flag) => *value = Arc::from(flag(truthy(value))),
            Some(Normalize::Int { fallback }) => {
                let number = stoi(value).unwrap_or(fallback);
                *value = Arc::from(alloc::format!("{number}").as_str());
            }
            Some(Normalize::Dropped) => dropped.push(key.clone()),
        }
    }
    for key in dropped {
        metadata.remove(&key);
    }
}

#[cfg(test)]
mod tests {
    use super::{split_list, stoi, truthy};
    use alloc::sync::Arc;

    #[test]
    fn legacy_text_reads_as_openusd_reads_it() {
        assert!(truthy(""));
        assert!(truthy("yes"));
        assert!(truthy("1"));
        assert!(!truthy("0"));
        assert!(!truthy("FALSE"));
        assert!(!truthy("F"));
        assert_eq!(stoi(" 12abc"), Some(12));
        assert_eq!(stoi("-3"), Some(-3));
        assert_eq!(stoi("x"), None);
        assert_eq!(stoi("99999999999"), None);
        assert_eq!(stoi("-2147483648"), Some(i32::MIN));
        assert!(split_list("").is_empty());
        assert_eq!(
            split_list("a||b"),
            [Arc::from("a"), Arc::from(""), Arc::from("b")]
        );
    }
}
