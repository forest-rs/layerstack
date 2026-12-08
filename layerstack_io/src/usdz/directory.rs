// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! A package's members as its local file headers write them, for checking
//! a package rather than reading one.
//!
//! The reader ([`read_usdz`](super::read_usdz)) refuses a package that
//! breaks a USDZ constraint (AOUSD Core §16.4.1): a compressed or encrypted
//! member, or member data not aligned to 64 bytes. [`inspect_directory`]
//! lists every member with what those constraints are about, whatever it
//! finds, so a checker can say which member breaks which constraint, as
//! OpenUSD's package validators (`usdUtilsValidators:RootPackageValidator`,
//! `UsdzPackageValidator`) read `SdfZipFile::FileInfo`.
//!
//! It walks the archive as `SdfZipFile`'s iterator does: local file headers
//! one after another from the first byte, each member's name, method and
//! sizes read from its own header, until a header is missing or runs past
//! the end. The central directory and the end record are not read, so a
//! member they describe differently, or a comment that holds an end record
//! signature, changes nothing; member data and checksums are not read
//! either.

use alloc::{string::String, sync::Arc, vec::Vec};

use super::zip::{read_u16, read_u32};

const LFH_SIGNATURE: u32 = 0x0403_4b50;
const LFH_SIZE: usize = 30;

/// One member of a package, as its local file header writes it: OpenUSD's
/// `SdfZipFile::FileInfo` with its name.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct DirectoryEntry {
    /// The member's path in the package, as its header names it (a name
    /// that is not UTF-8 is read lossily).
    pub name: Arc<str>,
    /// The ZIP compression method: 0 stores the member uncompressed, as
    /// USDZ requires; 8 is deflate.
    pub compression_method: u16,
    /// Whether the member is encrypted (general purpose flag bit 0).
    pub encrypted: bool,
    /// The offset of the member's data in the package: after its local
    /// header, its name and its extra field.
    pub data_offset: u64,
    /// The member's size in the package.
    pub size: u64,
    /// The member's size uncompressed.
    pub uncompressed_size: u64,
    /// The CRC-32 of the member's uncompressed data, as its header records
    /// it.
    pub crc32: u32,
}

impl DirectoryEntry {
    /// Whether the member is compressed: its method is not 0, which is all
    /// OpenUSD's `CompressionDetected` checks; encryption is
    /// [`Self::encrypted`].
    #[must_use]
    pub fn is_compressed(&self) -> bool {
        self.compression_method != 0
    }

    /// Whether the member's data starts at a multiple of 64 bytes.
    #[must_use]
    pub fn is_aligned(&self) -> bool {
        self.data_offset.is_multiple_of(64)
    }
}

/// The members of the ZIP archive `data`, in the order their local headers
/// follow one another, compressed, encrypted and misaligned ones included;
/// empty when `data` does not start with a local header, as OpenUSD lists
/// no member of a file that is not an archive.
#[must_use]
pub fn inspect_directory(data: &[u8]) -> Vec<DirectoryEntry> {
    let mut entries = Vec::new();
    let mut at = 0;
    while let Some((entry, next)) = local_entry(data, at) {
        entries.push(entry);
        at = next;
    }
    entries
}

/// The member whose local header starts at `at`, and where the next header
/// would start: `SdfZipFile`'s `_ReadLocalFileHeader`, which finds none when
/// the signature differs or the header, name, extra field or data runs past
/// the end.
fn local_entry(data: &[u8], at: usize) -> Option<(DirectoryEntry, usize)> {
    let header = data.get(at..)?;
    if header.len() < LFH_SIZE || read_u32(header, 0).ok()? != LFH_SIGNATURE {
        return None;
    }
    let flags = read_u16(header, 6).ok()?;
    let compression_method = read_u16(header, 8).ok()?;
    let crc32 = read_u32(header, 14).ok()?;
    let size = read_u32(header, 18).ok()?;
    let uncompressed_size = read_u32(header, 22).ok()?;
    let name_len = usize::from(read_u16(header, 26).ok()?);
    let extra_len = usize::from(read_u16(header, 28).ok()?);
    let name = header.get(LFH_SIZE..LFH_SIZE + name_len)?;
    let data_start = LFH_SIZE + name_len + extra_len;
    let data_end = data_start.checked_add(usize::try_from(size).ok()?)?;
    if data_end > header.len() {
        return None;
    }
    let entry = DirectoryEntry {
        name: Arc::from(String::from_utf8_lossy(name).as_ref()),
        compression_method,
        encrypted: flags & 0x01 != 0,
        data_offset: (at + data_start) as u64,
        size: u64::from(size),
        uncompressed_size: u64::from(uncompressed_size),
        crc32,
    };
    Some((entry, at + data_end))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::usdz::{PackageFile, write_usdz};

    const EOCD_SIGNATURE: u32 = 0x0605_4b50;

    fn written() -> Vec<u8> {
        write_usdz(&[
            PackageFile::new("root.usda", b"#usda 1.0\n"),
            PackageFile::new("textures/a.png", b"png"),
        ])
        .unwrap()
        .to_vec()
    }

    #[test]
    fn a_written_package_lists_stored_aligned_members() {
        let entries = inspect_directory(&written());
        let names: Vec<&str> = entries.iter().map(|e| &*e.name).collect();
        assert_eq!(names, ["root.usda", "textures/a.png"]);
        assert!(
            entries
                .iter()
                .all(|e| !e.is_compressed() && !e.encrypted && e.is_aligned())
        );
        assert_eq!(entries[1].size, 3);
    }

    #[test]
    #[allow(
        clippy::cast_possible_truncation,
        reason = "the hand-written archive is a few dozen bytes"
    )]
    fn compressed_and_misaligned_members_are_listed_not_refused() {
        // One deflated member, its data right after a local header with a
        // one-byte name: offset 31, compression method 8. No central
        // directory follows: none is read.
        let mut bytes = Vec::new();
        let data = [0x03, 0x00];
        bytes.extend_from_slice(&LFH_SIGNATURE.to_le_bytes());
        bytes.extend_from_slice(&[20, 0, 0, 0, 8, 0, 0, 0, 0, 0]);
        bytes.extend_from_slice(&0_u32.to_le_bytes());
        bytes.extend_from_slice(&(data.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&0_u32.to_le_bytes());
        bytes.extend_from_slice(&[1, 0, 0, 0]);
        bytes.push(b'a');
        bytes.extend_from_slice(&data);
        let entries = inspect_directory(&bytes);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].compression_method, 8);
        assert_eq!(entries[0].data_offset, 31);
        assert!(entries[0].is_compressed() && !entries[0].is_aligned());
        assert!(super::super::zip::ZipArchive::parse(&bytes).is_err());
    }

    /// The local header decides, as in `SdfZipFile`: a method only it
    /// writes, a comment holding an end record signature, and encryption
    /// alone, which is not compression.
    #[test]
    fn local_headers_describe_the_members() {
        let mut bytes = written();
        bytes[8] = 8;
        assert_eq!(inspect_directory(&bytes)[0].compression_method, 8);

        let mut commented = written();
        let len = commented.len();
        commented[len - 2] = 22;
        commented.extend_from_slice(&EOCD_SIGNATURE.to_le_bytes());
        commented.extend_from_slice(&[0; 18]);
        assert_eq!(inspect_directory(&commented).len(), 2);

        let mut encrypted = written();
        encrypted[6] |= 1;
        let entry = &inspect_directory(&encrypted)[0];
        assert!(entry.encrypted && !entry.is_compressed());
    }

    #[test]
    fn bytes_that_are_not_an_archive_list_nothing() {
        assert!(inspect_directory(b"#usda 1.0\n").is_empty());
        let mut truncated = written();
        truncated.truncate(40);
        assert!(inspect_directory(&truncated).is_empty());
    }
}
