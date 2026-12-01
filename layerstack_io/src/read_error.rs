// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Why a layer's bytes could not be decoded.

use core::fmt;

/// Why a layer's bytes could not be decoded: a loose source or a
/// package member.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum LayerReadError {
    /// The binary decoder's original error, including its version or offset.
    Usdc(crate::usdc::UsdcError),
    /// USDA text was not UTF-8; the error locates the invalid bytes.
    InvalidUtf8(core::str::Utf8Error),
    /// USDA text began with a byte order mark, which USDA does not allow.
    ByteOrderMark(crate::usda::ByteOrderMark),
    /// The member's extension does not identify a supported USD layer format.
    UnsupportedFormat,
    /// USDA text longer than
    /// [`usda::MAX_SOURCE_LEN`](crate::usda::MAX_SOURCE_LEN), which the
    /// reader's `u32` byte offsets cannot address; it is not lexed.
    UsdaTooLarge {
        /// The source's length in bytes.
        len: usize,
    },
}

impl fmt::Display for LayerReadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Usdc(error) => write!(f, "USDC: {error}"),
            Self::InvalidUtf8(error) => write!(f, "USDA is not UTF-8: {error}"),
            Self::ByteOrderMark(mark) => write!(f, "USDA layer: {mark}"),
            Self::UnsupportedFormat => f.write_str("unsupported layer format"),
            Self::UsdaTooLarge { len } => write!(
                f,
                "USDA source of {len} bytes is longer than the {} bytes the reader addresses",
                crate::usda::MAX_SOURCE_LEN
            ),
        }
    }
}

impl core::error::Error for LayerReadError {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        match self {
            Self::Usdc(error) => Some(error),
            Self::InvalidUtf8(error) => Some(error),
            Self::ByteOrderMark(mark) => Some(mark),
            Self::UnsupportedFormat | Self::UsdaTooLarge { .. } => None,
        }
    }
}
