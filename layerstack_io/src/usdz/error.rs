// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Error types for USDZ reading.
//!
//! Spec: AOUSD Core §16.4 (USDZ package format).

use alloc::sync::Arc;
use core::fmt;

use layerstack::doc::LayerId;

use crate::LayerReadError;

/// Errors that can occur while reading a USDZ package.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum UsdzError {
    /// Not a valid ZIP file (bad magic or structure).
    InvalidZip {
        /// Description of what went wrong.
        reason: &'static str,
    },
    /// The archive breaks a USDZ constraint (§16.4.1): a compressed,
    /// encrypted, Zip64 or misaligned member, an archive comment, a
    /// noncanonical or repeated member name.
    ConstraintViolation {
        /// Description of which constraint was violated.
        reason: &'static str,
    },
    /// Reading the package would exceed a limit the caller set
    /// ([`PackageLimits`](crate::usdz::snapshot::PackageLimits),
    /// [`RangeLimits`](crate::usdz::range::RangeLimits)). The package may
    /// be valid; raise the limit to read it.
    LimitExceeded {
        /// The limit exceeded.
        limit: PackageLimit,
    },
    /// A limit the caller set is out of range: a depth beyond 31, the
    /// most nested package levels a package identifier can name.
    InvalidLimit {
        /// The limit out of range.
        limit: PackageLimit,
    },
    /// A member path the caller selected is malformed, or selects into a
    /// member that is not a package.
    InvalidSelection {
        /// The path as selected.
        path: Arc<str>,
        /// What is wrong with it.
        reason: &'static str,
    },
    /// No root layer found (empty archive or first file is not a USD layer).
    NoRootLayer,
    /// A host explicitly selected a resident member absent from the archive.
    MissingMember {
        /// Normalized path of the selected member.
        member: Arc<str>,
    },
    /// CRC-32 checksum mismatch on an archive entry.
    CrcMismatch {
        /// Name of the entry with the bad checksum.
        entry: Arc<str>,
        /// Expected CRC-32 value from the central directory.
        expected: u32,
        /// Actual CRC-32 computed from the entry data.
        actual: u32,
    },
    /// A found package member could not be decoded. Recovery diagnostics
    /// from readable members instead appear in [`crate::usdz::UsdzResult`].
    LayerRead {
        /// Path of the offending member inside the package.
        member: Arc<str>,
        /// The layer ID assigned to the member for this read.
        layer: LayerId,
        /// The original typed failure.
        cause: LayerReadError,
    },
    /// Data too short for the expected structure.
    UnexpectedEof,
    /// A member the package loads needs a layer ID, and the outer
    /// resolver allocates none ([`AssetResolver::allocate_layer_id`]
    /// returned `None`).
    ///
    /// [`AssetResolver::allocate_layer_id`]: layerstack::AssetResolver::allocate_layer_id
    LayerIdUnavailable {
        /// The member's path in the package.
        member: Arc<str>,
    },
    /// Two of the layers read share a layer ID, so installing both would
    /// lose one: the outer resolver returned or allocated an ID twice, or
    /// one equal to the root layer's.
    DuplicateLayerId {
        /// The shared ID.
        id: LayerId,
    },
}

impl fmt::Display for UsdzError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidZip { reason } => write!(f, "invalid ZIP: {reason}"),
            Self::ConstraintViolation { reason } => {
                write!(f, "USDZ constraint violated: {reason}")
            }
            Self::LimitExceeded { limit } => write!(f, "the package {limit} budget is exceeded"),
            Self::InvalidLimit { limit } => {
                write!(f, "the package {limit} limit is out of range")
            }
            Self::InvalidSelection { path, reason } => {
                write!(
                    f,
                    "`{}` is not a valid member selection: {reason}",
                    path.escape_debug()
                )
            }
            Self::MissingMember { member } => {
                write!(f, "the package has no member `{member}`, the one selected")
            }
            Self::NoRootLayer => write!(f, "no root USD layer found in package"),
            Self::CrcMismatch {
                entry,
                expected,
                actual,
            } => write!(
                f,
                "the CRC-32 of the package member `{entry}` is {actual:#010x}, not {expected:#010x}"
            ),
            Self::LayerRead { member, cause, .. } => {
                write!(f, "the package member `{member}`: {cause}")
            }
            Self::UnexpectedEof => write!(f, "unexpected end of data"),
            Self::LayerIdUnavailable { member } => write!(
                f,
                "the outer resolver allocates no layer ID for the package member `{member}`"
            ),
            Self::DuplicateLayerId { id } => {
                write!(
                    f,
                    "two layers read from the package share the id of layer {}",
                    id.0
                )
            }
        }
    }
}

impl core::error::Error for UsdzError {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        match self {
            Self::LayerRead { cause, .. } => Some(cause),
            _ => None,
        }
    }
}

/// A limit on reading a package ([`UsdzError::LimitExceeded`],
/// [`UsdzError::InvalidLimit`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum PackageLimit {
    /// Nested package levels.
    Depth,
    /// Directory entries across every level.
    Entries,
    /// Central-directory bytes inspected.
    DirectoryBytes,
    /// Bytes in one selected member.
    MemberBytes,
    /// Bytes inspected for checksums.
    VerificationBytes,
}

impl fmt::Display for PackageLimit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Depth => "depth",
            Self::Entries => "entry",
            Self::DirectoryBytes => "directory byte",
            Self::MemberBytes => "member byte",
            Self::VerificationBytes => "verification byte",
        })
    }
}
