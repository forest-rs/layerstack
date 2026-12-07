// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! [`layerstack_io::FileFormat`] integration for `.mtlx` documents.
//!
//! Register [`MtlxFileFormat`] in [`layerstack_io::FileFormats`] to open
//! `.mtlx` files directly as [`layerstack_io::StageDocument`]s or compose
//! `.mtlx` assets referenced/sublayered from `.usda`, `.usdc`, or `.usdz`
//! stages.

use alloc::{string::ToString, vec::Vec};

use layerstack::{Layer, LayerOffset, PathInterner, SublayerEntry, TokenInterner};
use layerstack_io::{FileFormat, FormatSource, IoError, IoErrorKind};

use crate::{MtlxOptions, read_mtlx, write_mtlx};

/// Host-registered [`FileFormat`] that reads `MaterialX` (`.mtlx`) files as
/// USD `UsdShade` layers.
///
/// Any `<xi:include href="..." />` directives in the `.mtlx` document are
/// emitted as unresolved sublayers on the resulting [`Layer`], so
/// [`layerstack_io::StageDocument`] automatically resolves and loads included
/// `.mtlx` files through the same [`layerstack_io::Storage`].
#[derive(Clone, Debug, Default)]
pub struct MtlxFileFormat {
    options: MtlxOptions,
}

impl MtlxFileFormat {
    /// Creates a `.mtlx` file format using default [`MtlxOptions`].
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Creates a `.mtlx` file format with custom [`MtlxOptions`].
    #[must_use]
    pub const fn with_options(options: MtlxOptions) -> Self {
        Self { options }
    }

    /// Returns the configured [`MtlxOptions`].
    #[must_use]
    pub const fn options(&self) -> &MtlxOptions {
        &self.options
    }
}

impl FileFormat for MtlxFileFormat {
    fn name(&self) -> &str {
        "mtlx"
    }

    fn extensions(&self) -> &[&str] {
        &["mtlx"]
    }

    fn read(&self, source: &FormatSource<'_>) -> Result<Layer, IoError> {
        let Some(bytes) = source.bytes else {
            return Err(source.rejected("mtlx format requires source bytes"));
        };
        let xml = core::str::from_utf8(bytes)
            .map_err(|err| source.rejected(alloc::format!("invalid UTF-8 in .mtlx file: {err}")))?;
        let mut result = read_mtlx(
            xml,
            source.layer,
            source.tokens,
            source.paths,
            &self.options,
        )
        .map_err(|err| source.rejected(err.to_string()))?;

        // Emit `<xi:include>` targets as unresolved sublayers so StageDocument
        // resolves and composes them through the host Storage.
        for href in &result.dependencies.includes {
            result.layer.sublayers_mut().push(SublayerEntry::unresolved(
                href.clone(),
                LayerOffset::IDENTITY,
            ));
        }

        Ok(result.layer)
    }

    fn write(
        &self,
        layer: &Layer,
        tokens: &TokenInterner,
        paths: &PathInterner,
    ) -> Result<Vec<u8>, IoError> {
        let xml = write_mtlx(layer, tokens, paths)
            .map_err(|err| IoError::new(IoErrorKind::Rejected, err.to_string()))?;
        Ok(xml.into_bytes())
    }
}
