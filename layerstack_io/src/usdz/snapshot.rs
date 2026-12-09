// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Validated immutable package directories and shared encoded member views.
use crate::usdz::{
    PackageLimit, UsdzError,
    directory::inspect_directory,
    zip::{ZipArchive, ZipEntry},
};
use alloc::{
    string::{String, ToString},
    sync::Arc,
    vec::Vec,
};
use core::fmt;
use hashbrown::HashMap;
use layerstack::{asset::PackagePath, encoded_bytes::EncodedBytes, sort};

/// Explicit limits for a complete package snapshot, including nested packages.
///
/// Build it as a struct literal that names the fields it sets and takes
/// the rest from `..PackageLimits::default()`: a field a later release adds then
/// keeps its default.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PackageLimits {
    /// Maximum nested archive levels beneath the outer archive, at most 31,
    /// the default. A final layer/resource member adds the 32nd package
    /// identifier level.
    pub depth: usize,
    /// Maximum total directory entries across all archive levels; 1 000 000
    /// by default.
    pub entries: usize,
    /// Maximum bytes inspected for checksums, including nested archive checks.
    /// Nested bytes count at each level where a checksum inspects them.
    /// 4 GiB by default.
    pub verification_bytes: u64,
}
impl Default for PackageLimits {
    fn default() -> Self {
        Self {
            depth: 31,
            entries: 1_000_000,
            verification_bytes: 4 * 1024 * 1024 * 1024,
        }
    }
}
/// Work performed to construct one immutable, completely verified snapshot.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct PackageStats {
    /// Directories parsed once, including nested packages.
    pub index_parses: usize,
    /// Total indexed entries.
    pub entries: usize,
    /// Bytes inspected for CRC verification.
    pub verification_bytes: u64,
    /// Unique encoded backing allocation bytes retained by this tree.
    pub backing_bytes: usize,
}
/// A USDZ constraint (AOUSD Core §16.4.1) a member of a package breaks,
/// which [`PackageSnapshot::recover`] reads past.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct PackageViolation {
    /// The member, as a package-relative path from the outer archive:
    /// `texture.png`, or `inner.usdz[texture.png]` inside a nested package.
    pub member: Arc<str>,
    /// The constraint it breaks.
    pub reason: &'static str,
}

/// One immutable archive tree. Each directory is parsed and verified once.
/// Members retain checked ranges into one encoded owner, including nested
/// archives. Clones share indexes; a replacement snapshot cannot alter old views.
/// Strict verification includes unused members and unused nested packages.
#[derive(Clone)]
pub struct PackageSnapshot {
    bytes: EncodedBytes,
    entries: HashMap<Arc<str>, ZipEntry>,
    /// Members [`PackageSnapshot::recover`] lists but cannot read, with
    /// why: compressed or encrypted ones. Empty for a strict snapshot.
    refused: HashMap<Arc<str>, &'static str>,
    root: Option<Arc<str>>,
    nested: HashMap<Arc<str>, Arc<Self>>,
    stats: PackageStats,
}

impl fmt::Debug for PackageSnapshot {
    /// Lists the members, refused members and nested packages by path, so
    /// equal snapshots print alike.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PackageSnapshot")
            .field("bytes", &self.bytes)
            .field("entries", &ByPath(&self.entries))
            .field("refused", &ByPath(&self.refused))
            .field("root", &self.root)
            .field("nested", &ByPath(&self.nested))
            .field("stats", &self.stats)
            .finish()
    }
}

/// A hashed map that prints its entries in path order.
struct ByPath<'a, V>(&'a HashMap<Arc<str>, V>);

impl<V: fmt::Debug> fmt::Debug for ByPath<'_, V> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut entries: Vec<(&Arc<str>, &V)> = self.0.iter().collect();
        sort::sort_by(&mut entries, |a, b| a.0.cmp(b.0));
        f.debug_map().entries(entries).finish()
    }
}
/// The members of one archive, as [`PackageSnapshot::build`] lists them.
struct Listing {
    /// The readable members.
    entries: Vec<ZipEntry>,
    /// The members listed but refused, with why.
    refused: HashMap<Arc<str>, &'static str>,
    /// The root layer: the first member, when it is a layer.
    root: Option<Arc<str>>,
}
/// A selected member and its normalized physical path within the outer archive.
#[derive(Clone, Debug)]
pub struct PackageMember {
    /// Nested package/member path, without an outer host identifier.
    pub path: String,
    /// Immutable shared encoded view.
    pub bytes: EncodedBytes,
}
impl PackageSnapshot {
    /// Parses all directories, checks constraints and verifies every CRC under
    /// explicit cumulative limits. AOUSD Core §9.7, §16.4; USDZ “USD Constraints”.
    pub fn new(bytes: EncodedBytes, limits: PackageLimits) -> Result<Self, UsdzError> {
        Self::construct(bytes, limits, None)
    }
    /// Lists a package as OpenUSD's `SdfZipFile` does, for a read with
    /// recovery ([`ImportPolicy::AllowRecovery`](crate::ImportPolicy)):
    /// members in the order their local headers follow one another, the
    /// first the root, with what USDZ constraints (AOUSD Core §16.4.1) they
    /// break kept as [`PackageViolation`]s instead of refusing the package.
    /// A misaligned member is read as it is; a compressed or encrypted one
    /// is listed but cannot be selected, as OpenUSD's package resolver
    /// refuses to open it. Checksums, names and limits are verified as by
    /// [`Self::new`], nested packages included.
    pub fn recover(
        bytes: EncodedBytes,
        limits: PackageLimits,
    ) -> Result<(Self, Vec<PackageViolation>), UsdzError> {
        let mut violations = Vec::new();
        let snapshot = Self::construct(bytes, limits, Some(&mut violations))?;
        Ok((snapshot, violations))
    }
    fn construct(
        bytes: EncodedBytes,
        limits: PackageLimits,
        violations: Option<&mut Vec<PackageViolation>>,
    ) -> Result<Self, UsdzError> {
        if limits.depth > 31 {
            return Err(UsdzError::InvalidLimit {
                limit: PackageLimit::Depth,
            });
        }
        let mut stats = PackageStats {
            backing_bytes: bytes.backing_bytes(),
            ..PackageStats::default()
        };
        let mut snapshot = Self::build(bytes, limits, 0, &mut stats, violations, &[])?;
        snapshot.stats = stats;
        Ok(snapshot)
    }
    /// The members of `bytes` a recovering read lists (OpenUSD's local
    /// header walk), the readable ones as entries, the others refused,
    /// with the root first, recording each constraint broken.
    fn recovered_entries(
        bytes: &[u8],
        violations: &mut Vec<PackageViolation>,
        containers: &[String],
    ) -> Result<Listing, UsdzError> {
        let mut readable = Vec::new();
        let mut refused = HashMap::new();
        let mut first = None;
        for entry in inspect_directory(bytes) {
            first.get_or_insert_with(|| entry.name.clone());
            let mut violated = |reason: &'static str| {
                let mut names = containers.to_vec();
                names.push(String::from(&*entry.name));
                violations.push(PackageViolation {
                    member: Arc::from(PackagePath::join(&names[0], &names[1..])),
                    reason,
                });
            };
            if entry.encrypted || entry.is_compressed() {
                let reason = if entry.encrypted {
                    "encryption is not allowed"
                } else {
                    "compression method must be 0 (Stored)"
                };
                violated(reason);
                refused.insert(entry.name, reason);
                continue;
            }
            if !entry.is_aligned() {
                violated("entry data must be 64-byte aligned");
            }
            readable.push(ZipEntry {
                name: entry.name,
                data_offset: usize::try_from(entry.data_offset)
                    .map_err(|_| UsdzError::UnexpectedEof)?,
                size: usize::try_from(entry.size).map_err(|_| UsdzError::UnexpectedEof)?,
                crc32: entry.crc32,
            });
        }
        let root = first.filter(|name| crate::usdz::is_root_member(name));
        Ok(Listing {
            entries: readable,
            refused,
            root,
        })
    }
    fn build(
        bytes: EncodedBytes,
        limits: PackageLimits,
        depth: usize,
        stats: &mut PackageStats,
        mut violations: Option<&mut Vec<PackageViolation>>,
        containers: &[String],
    ) -> Result<Self, UsdzError> {
        if depth > limits.depth {
            return Err(UsdzError::LimitExceeded {
                limit: PackageLimit::Depth,
            });
        }
        let Listing {
            entries: listed,
            refused,
            root,
        } = match violations.as_deref_mut() {
            Some(violations) => Self::recovered_entries(&bytes, violations, containers)?,
            None => {
                let archive = ZipArchive::parse_with_entry_limit(
                    &bytes,
                    limits.entries.saturating_sub(stats.entries),
                )?;
                let root = archive
                    .entries()
                    .iter()
                    // OpenUSD SdfUsdzFileFormat selects SdfZipFile::begin(), which
                    // walks physical local headers. Central-directory ordering is
                    // independent. AOUSD Core §16.4: first file is the root layer.
                    .min_by_key(|entry| entry.data_offset)
                    .filter(|e| crate::usdz::is_root_member(&e.name))
                    .map(|e| e.name.clone());
                Listing {
                    entries: archive.entries().to_vec(),
                    refused: HashMap::new(),
                    root,
                }
            }
        };
        stats.index_parses += 1;
        stats.entries = stats
            .entries
            .checked_add(listed.len() + refused.len())
            .ok_or(UsdzError::LimitExceeded {
                limit: PackageLimit::Entries,
            })?;
        if stats.entries > limits.entries {
            return Err(UsdzError::LimitExceeded {
                limit: PackageLimit::Entries,
            });
        }
        let mut entries = HashMap::new();
        let mut nested = HashMap::new();
        for entry in &listed {
            let validated = PackagePath::parse(&alloc::format!("package[{}]", entry.name), 1)
                .map_err(|reason| UsdzError::ConstraintViolation { reason })?;
            if validated.members()[0] != *entry.name {
                return Err(UsdzError::ConstraintViolation {
                    reason: "noncanonical package entry name",
                });
            }
            stats.verification_bytes = stats
                .verification_bytes
                .checked_add(entry.size as u64)
                .ok_or(UsdzError::LimitExceeded {
                    limit: PackageLimit::VerificationBytes,
                })?;
            if stats.verification_bytes > limits.verification_bytes {
                return Err(UsdzError::LimitExceeded {
                    limit: PackageLimit::VerificationBytes,
                });
            }
            let data = bytes
                .slice(entry.data_offset..entry.data_offset + entry.size)
                .ok_or(UsdzError::UnexpectedEof)?;
            let actual = crate::usdz::crc32::crc32(&data);
            if actual != entry.crc32 {
                return Err(UsdzError::CrcMismatch {
                    entry: entry.name.clone(),
                    expected: entry.crc32,
                    actual,
                });
            }
            if entry.name.ends_with(".usdz") {
                let mut inner = containers.to_vec();
                inner.push(String::from(&*entry.name));
                nested.insert(
                    entry.name.clone(),
                    Arc::new(Self::build(
                        data,
                        limits,
                        depth + 1,
                        stats,
                        violations.as_deref_mut(),
                        &inner,
                    )?),
                );
            }
            if entries.insert(entry.name.clone(), entry.clone()).is_some() {
                return Err(UsdzError::ConstraintViolation {
                    reason: "duplicate package member name",
                });
            }
        }
        Ok(Self {
            bytes,
            entries,
            refused,
            root,
            nested,
            stats: PackageStats::default(),
        })
    }
    /// Complete construction work and encoded owner size; selection copies zero bytes.
    pub fn stats(&self) -> PackageStats {
        self.stats
    }
    /// The package's bytes, as read.
    #[cfg(feature = "validation")]
    pub(crate) fn bytes(&self) -> &EncodedBytes {
        &self.bytes
    }
    /// First physical entry when it is a USD layer or nested package.
    pub fn root_member(&self) -> Option<&str> {
        self.root.as_deref()
    }
    /// Outer member paths from the archive directory, including entries a
    /// recovery read refused. Performs no payload reads. Order is unspecified.
    ///
    /// Spec: AOUSD Core §16.4 (USDZ package format).
    pub fn members(&self) -> impl Iterator<Item = &str> {
        self.entries
            .keys()
            .chain(self.refused.keys())
            .map(AsRef::as_ref)
    }
    /// Selects arbitrary bytes, validating every level. Never performs I/O.
    pub fn member(&self, path: &str) -> Result<PackageMember, UsdzError> {
        self.select(path, false)
    }
    /// Selects a layer; a selected package names its first-entry default layer.
    pub fn layer(&self, path: &str) -> Result<PackageMember, UsdzError> {
        self.select(path, true)
    }
    fn select(&self, path: &str, layer: bool) -> Result<PackageMember, UsdzError> {
        let parsed =
            PackagePath::parse(path, 32).map_err(|reason| UsdzError::InvalidSelection {
                path: Arc::from(path),
                reason,
            })?;
        let mut names = alloc::vec![parsed.outer().to_string()];
        names.extend_from_slice(parsed.members());
        let mut archive = self;
        for name in &names[..names.len() - 1] {
            if let Some(&reason) = archive.refused.get(name.as_str()) {
                return Err(UsdzError::ConstraintViolation { reason });
            }
            // An entry that is there but is not a package is a selection
            // that cannot be made, as the range reader reports it; one that
            // is not there is missing.
            archive = match archive.nested.get(name.as_str()) {
                Some(nested) => nested,
                None if archive.entries.contains_key(name.as_str()) => {
                    return Err(UsdzError::InvalidSelection {
                        path: Arc::from(path),
                        reason: "nested package selection requires a .usdz member",
                    });
                }
                None => {
                    return Err(UsdzError::MissingMember {
                        member: Arc::from(path),
                    });
                }
            };
        }
        let mut name = names.last().expect("nonempty path").clone();
        while layer && let Some(inner) = archive.nested.get(name.as_str()) {
            name = inner
                .root_member()
                .ok_or(UsdzError::NoRootLayer)?
                .to_string();
            names.push(name.clone());
            archive = inner;
        }
        if let Some(&reason) = archive.refused.get(name.as_str()) {
            return Err(UsdzError::ConstraintViolation { reason });
        }
        let entry = archive
            .entries
            .get(name.as_str())
            .ok_or_else(|| UsdzError::MissingMember {
                member: Arc::from(path),
            })?;
        Ok(PackageMember {
            path: PackagePath::join(&names[0], &names[1..]),
            bytes: archive
                .bytes
                .slice(entry.data_offset..entry.data_offset + entry.size)
                .ok_or(UsdzError::UnexpectedEof)?,
        })
    }
    /// Default layer in the same containing package as this physical member.
    pub fn containing_root(&self, member: &str) -> Option<String> {
        let mut names = crate::usdz::access::containers(member)?;
        let mut archive = self;
        for name in &names {
            archive = archive.nested.get(name.as_str())?;
        }
        loop {
            let root = archive.root_member()?;
            names.push(root.to_string());
            match archive.nested.get(root) {
                Some(inner) => archive = inner,
                None => return Some(PackagePath::join(&names[0], &names[1..])),
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::usdz::{PackageFile, write_usdz};
    #[test]
    fn nested_indexes_share_storage_and_obey_cumulative_limits() {
        let inner = write_usdz(&[
            PackageFile::new("dir/root.usda", b"#usda 1.0"),
            PackageFile::new("data.png", b"pixels"),
        ])
        .unwrap();
        let middle = write_usdz(&[
            PackageFile::new("root.usda", b"#usda 1.0"),
            PackageFile::new("inner.usdz", &inner),
            PackageFile::new("data.png", b"other pixels"),
        ])
        .unwrap();
        let outer = write_usdz(&[
            PackageFile::new("root.usda", b"#usda 1.0"),
            PackageFile::new("middle.usdz", &middle),
        ])
        .unwrap();
        let owner: EncodedBytes = Arc::<[u8]>::from(outer).into();
        let snapshot = PackageSnapshot::new(owner.clone(), PackageLimits::default()).unwrap();
        let leaf = snapshot
            .member("middle.usdz[inner.usdz[data.png]]")
            .unwrap();
        assert_eq!(leaf.bytes.as_ref(), b"pixels");
        assert!(leaf.bytes.shares_backing(&owner));
        assert_eq!(
            snapshot
                .member("middle.usdz[data.png]")
                .unwrap()
                .bytes
                .as_ref(),
            b"other pixels"
        );
        assert_eq!(
            snapshot.layer("middle.usdz[inner.usdz]").unwrap().path,
            "middle.usdz[inner.usdz[dir/root.usda]]"
        );
        assert_eq!(
            snapshot.containing_root(&leaf.path).unwrap(),
            "middle.usdz[inner.usdz[dir/root.usda]]"
        );
        assert_eq!(snapshot.stats().index_parses, 3);
        assert_eq!(snapshot.stats().entries, 7);
        assert_eq!(snapshot.stats().backing_bytes, owner.len());
        for limits in [
            PackageLimits {
                depth: 1,
                ..Default::default()
            },
            PackageLimits {
                entries: 6,
                ..Default::default()
            },
            PackageLimits {
                verification_bytes: 1,
                ..Default::default()
            },
        ] {
            assert!(PackageSnapshot::new(owner.clone(), limits).is_err());
        }
        assert!(
            snapshot
                .member("middle.usdz[missing.usdz[data.png]]")
                .is_err()
        );
        assert!(
            snapshot
                .member("middle.usdz[inner.usdz[../data.png]]")
                .is_err()
        );
        assert!(snapshot.member("middle.usdz[data.png[x]]").is_err());
    }

    /// Local headers alone, as a recovering read lists them: `(name,
    /// method, data)`, each right after the last, so unaligned.
    #[allow(
        clippy::cast_possible_truncation,
        reason = "the hand-written archives are a few dozen bytes"
    )]
    pub(crate) fn local_headers(members: &[(&str, u16, &[u8])]) -> Vec<u8> {
        let mut bytes = Vec::new();
        for &(name, method, data) in members {
            bytes.extend_from_slice(&0x0403_4b50_u32.to_le_bytes());
            bytes.extend_from_slice(&[20, 0, 0, 0]);
            bytes.extend_from_slice(&method.to_le_bytes());
            bytes.extend_from_slice(&[0, 0, 0, 0]);
            bytes.extend_from_slice(&crate::usdz::crc32::crc32(data).to_le_bytes());
            bytes.extend_from_slice(&(data.len() as u32).to_le_bytes());
            bytes.extend_from_slice(&(data.len() as u32).to_le_bytes());
            bytes.extend_from_slice(&(name.len() as u16).to_le_bytes());
            bytes.extend_from_slice(&[0, 0]);
            bytes.extend_from_slice(name.as_bytes());
            bytes.extend_from_slice(data);
        }
        bytes
    }

    #[test]
    fn recovery_reads_misaligned_members_and_refuses_compressed_ones() {
        let bytes = EncodedBytes::from(local_headers(&[
            ("root.usda", 0, b"#usda 1.0\n"),
            ("texture.png", 8, b"deflated"),
        ]));
        assert!(PackageSnapshot::new(bytes.clone(), PackageLimits::default()).is_err());
        let (snapshot, violations) =
            PackageSnapshot::recover(bytes, PackageLimits::default()).unwrap();
        assert_eq!(snapshot.root_member(), Some("root.usda"));
        assert_eq!(&*snapshot.layer("root.usda").unwrap().bytes, b"#usda 1.0\n");
        assert_eq!(
            snapshot.member("texture.png").unwrap_err(),
            UsdzError::ConstraintViolation {
                reason: "compression method must be 0 (Stored)"
            }
        );
        let found: Vec<(&str, &str)> = violations.iter().map(|v| (&*v.member, v.reason)).collect();
        assert_eq!(
            found,
            [
                ("root.usda", "entry data must be 64-byte aligned"),
                ("texture.png", "compression method must be 0 (Stored)"),
            ]
        );
    }
}
