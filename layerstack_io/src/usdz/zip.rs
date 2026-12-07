// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Minimal ZIP reader for USDZ packages.
//!
//! USDZ files are constrained ZIP archives (§16.4.1):
//! - All entries use compression method 0 (Stored / uncompressed)
//! - No encryption (general purpose bit flag bits 0 and 6 clear)
//! - 32-bit ZIP only (no Zip64 extensions)
//! - No End of Central Directory comment
//! - Entry *data* (not the local file header) starts at a 64-byte offset
//! - No data descriptors (bit 3 of general purpose flag clear)
//!
//! These constraints make the format simple enough that a full ZIP library
//! is unnecessary.

use alloc::sync::Arc;
use alloc::vec::Vec;

use crate::usdz::error::{PackageLimit, UsdzError};

// ── ZIP signatures ──────────────────────────────────────────────────────

/// End of Central Directory signature.
const EOCD_SIGNATURE: u32 = 0x0605_4b50;
/// Central Directory File Header signature.
const CDFH_SIGNATURE: u32 = 0x0201_4b50;
/// Local File Header signature.
const LFH_SIGNATURE: u32 = 0x0403_4b50;

/// Minimum EOCD size (22 bytes, no comment).
const EOCD_MIN_SIZE: usize = 22;
/// Central Directory File Header fixed size (46 bytes).
const CDFH_FIXED_SIZE: usize = 46;
/// Local File Header fixed size (30 bytes).
const LFH_FIXED_SIZE: usize = 30;

// ── Public types ────────────────────────────────────────────────────────

/// A parsed ZIP archive backed by a byte slice.
///
/// Only supports the constrained subset required by USDZ (§16.4.1).
#[derive(Debug)]
pub struct ZipArchive<'a> {
    data: &'a [u8],
    entries: Vec<ZipEntry>,
}

/// A single entry in the ZIP archive.
#[derive(Clone, Debug)]
pub struct ZipEntry {
    /// File name (path within the archive).
    pub name: Arc<str>,
    /// Byte offset of the uncompressed data within the archive.
    pub data_offset: usize,
    /// Uncompressed (and compressed, since Stored) size in bytes.
    pub size: usize,
    /// Expected CRC-32 checksum from the central directory.
    pub crc32: u32,
}

// ── Little-endian helpers ───────────────────────────────────────────────

pub(crate) fn read_u16(data: &[u8], off: usize) -> Result<u16, UsdzError> {
    let end = off.checked_add(2).ok_or(UsdzError::UnexpectedEof)?;
    data.get(off..end)
        .map(|b| u16::from_le_bytes([b[0], b[1]]))
        .ok_or(UsdzError::UnexpectedEof)
}

pub(crate) fn read_u32(data: &[u8], off: usize) -> Result<u32, UsdzError> {
    let end = off.checked_add(4).ok_or(UsdzError::UnexpectedEof)?;
    data.get(off..end)
        .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        .ok_or(UsdzError::UnexpectedEof)
}

// ── Implementation ──────────────────────────────────────────────────────

impl<'a> ZipArchive<'a> {
    /// Parses a USDZ-constrained ZIP archive from `data`.
    ///
    /// Validates all USDZ constraints (§16.4.1) and populates the entry
    /// list from the Central Directory.
    pub fn parse(data: &'a [u8]) -> Result<Self, UsdzError> {
        Self::parse_with_entry_limit(data, usize::MAX)
    }
    /// Parses with a directory-entry limit checked before allocating its index.
    /// Checks constraints but does not verify member CRCs; use `PackageSnapshot`
    /// for complete integrity verification. AOUSD Core §16.4.
    pub fn parse_with_entry_limit(data: &'a [u8], max_entries: usize) -> Result<Self, UsdzError> {
        // 1. Locate EOCD (End of Central Directory).
        let eocd_offset = find_eocd(data)?;

        // 2. Read EOCD fields.
        let comment_len = read_u16(data, eocd_offset + 20)?;
        if comment_len != 0 {
            return Err(UsdzError::ConstraintViolation {
                reason: "EOCD comment must be empty in USDZ",
            });
        }
        if eocd_offset + EOCD_MIN_SIZE != data.len() {
            return Err(UsdzError::ConstraintViolation {
                reason: "EOCD must end the USDZ archive",
            });
        }
        let disk_number = read_u16(data, eocd_offset + 4)?;
        let cd_disk = read_u16(data, eocd_offset + 6)?;
        let disk_entries = read_u16(data, eocd_offset + 8)?;
        let total_entries_u16 = read_u16(data, eocd_offset + 10)?;
        let cd_size_u32 = read_u32(data, eocd_offset + 12)?;
        let cd_offset_u32 = read_u32(data, eocd_offset + 16)?;
        if disk_number != 0
            || cd_disk != 0
            || disk_entries != total_entries_u16
            || total_entries_u16 == u16::MAX
            || cd_size_u32 == u32::MAX
            || cd_offset_u32 == u32::MAX
        {
            return Err(UsdzError::ConstraintViolation {
                reason: "Zip64 or multi-disk archives are unsupported in USDZ",
            });
        }

        let total_entries = usize::from(total_entries_u16);
        if total_entries > max_entries {
            return Err(UsdzError::LimitExceeded {
                limit: PackageLimit::Entries,
            });
        }
        let cd_offset = cd_offset_u32 as usize;

        // 3. Parse Central Directory entries.
        let mut entries = Vec::with_capacity(total_entries);
        let mut pos = cd_offset;

        for _ in 0..total_entries {
            let entry = parse_cd_entry(data, pos)?;
            pos = entry.next_offset;
            entries.push(entry.zip_entry);
        }

        Ok(Self { data, entries })
    }

    /// Returns a slice of all entries in the archive.
    pub fn entries(&self) -> &[ZipEntry] {
        &self.entries
    }

    /// Returns the raw data for an entry.
    pub fn entry_data(&self, entry: &ZipEntry) -> &'a [u8] {
        &self.data[entry.data_offset..entry.data_offset + entry.size]
    }

    /// Finds an entry by name.
    pub fn find(&self, name: &str) -> Option<&ZipEntry> {
        self.entries.iter().find(|e| &*e.name == name)
    }
}

// ── EOCD search ─────────────────────────────────────────────────────────

/// Locates the End of Central Directory record by scanning backwards.
///
/// USDZ requires no comment, so EOCD is always the last 22 bytes — but
/// we still scan backwards for robustness.
fn find_eocd(data: &[u8]) -> Result<usize, UsdzError> {
    if data.len() < EOCD_MIN_SIZE {
        return Err(UsdzError::InvalidZip {
            reason: "file too small for EOCD",
        });
    }

    // USDZ forbids comments, so check the fixed position first.
    let fast_offset = data.len() - EOCD_MIN_SIZE;
    if read_u32(data, fast_offset)? == EOCD_SIGNATURE {
        return Ok(fast_offset);
    }

    // Fallback: scan backwards (max 65557 bytes for comment + EOCD).
    let search_start = data.len().saturating_sub(EOCD_MIN_SIZE + 0xFFFF);
    for off in (search_start..=fast_offset).rev() {
        if read_u32(data, off).ok() == Some(EOCD_SIGNATURE) {
            return Ok(off);
        }
    }

    Err(UsdzError::InvalidZip {
        reason: "EOCD signature not found",
    })
}

// ── Central Directory entry parsing ─────────────────────────────────────

/// Temporary struct for CD parsing that includes next offset.
struct CdParsed {
    zip_entry: ZipEntry,
    next_offset: usize,
}

/// Parses one bounded Central Directory File Header.
pub(crate) fn central_entry(data: &[u8]) -> Result<CentralEntry<'_>, UsdzError> {
    if CDFH_FIXED_SIZE > data.len() {
        return Err(UsdzError::UnexpectedEof);
    }

    let sig = read_u32(data, 0)?;
    if sig != CDFH_SIGNATURE {
        return Err(UsdzError::InvalidZip {
            reason: "bad Central Directory entry signature",
        });
    }

    let flags = read_u16(data, 8)?;
    let compression = read_u16(data, 10)?;
    let crc32_val = read_u32(data, 16)?;
    let compressed_size = read_u32(data, 20)? as usize;
    let uncompressed_size = read_u32(data, 24)? as usize;
    let name_len = read_u16(data, 28)? as usize;
    let extra_len = read_u16(data, 30)? as usize;
    let comment_len = read_u16(data, 32)? as usize;
    let local_header_offset = read_u32(data, 42)? as usize;

    // USDZ constraints.
    if compression != 0 {
        return Err(UsdzError::ConstraintViolation {
            reason: "compression method must be 0 (Stored)",
        });
    }
    if flags & 0x01 != 0 {
        return Err(UsdzError::ConstraintViolation {
            reason: "encryption is not allowed",
        });
    }
    if flags & 0x40 != 0 {
        return Err(UsdzError::ConstraintViolation {
            reason: "strong encryption is not allowed",
        });
    }
    if flags & 0x08 != 0 {
        return Err(UsdzError::ConstraintViolation {
            reason: "data descriptors are not allowed",
        });
    }
    if compressed_size != uncompressed_size {
        return Err(UsdzError::ConstraintViolation {
            reason: "compressed size must equal uncompressed size (Stored)",
        });
    }
    if compressed_size == u32::MAX as usize
        || local_header_offset == u32::MAX as usize
        || read_u16(data, 34)? != 0
    {
        return Err(UsdzError::ConstraintViolation {
            reason: "Zip64 or split members are unsupported",
        });
    }
    // Read file name.
    let name_start = CDFH_FIXED_SIZE;
    let name_end = name_start + name_len;
    if name_end > data.len() {
        return Err(UsdzError::UnexpectedEof);
    }
    let name =
        core::str::from_utf8(&data[name_start..name_end]).map_err(|_| UsdzError::InvalidZip {
            reason: "file name is not valid UTF-8",
        })?;

    let next_offset = name_end
        .checked_add(extra_len)
        .and_then(|n| n.checked_add(comment_len))
        .ok_or(UsdzError::UnexpectedEof)?;
    if next_offset > data.len() {
        return Err(UsdzError::UnexpectedEof);
    }
    Ok(CentralEntry {
        name,
        flags,
        crc: crc32_val,
        size: uncompressed_size,
        header: local_header_offset,
        next_offset,
    })
}

/// Borrowed, bounded stored-member metadata, shared by eager and range readers.
pub(crate) struct CentralEntry<'a> {
    pub(crate) name: &'a str,
    pub(crate) flags: u16,
    pub(crate) crc: u32,
    pub(crate) size: usize,
    pub(crate) header: usize,
    pub(crate) next_offset: usize,
}

fn parse_cd_entry(data: &[u8], offset: usize) -> Result<CdParsed, UsdzError> {
    let metadata = central_entry(data.get(offset..).ok_or(UsdzError::UnexpectedEof)?)?;
    let local = data
        .get(metadata.header..)
        .ok_or(UsdzError::UnexpectedEof)?;
    let relative = stored_local_offset(
        local,
        metadata.name,
        metadata.flags,
        metadata.crc,
        metadata.size as u64,
    )?;
    let data_offset = metadata
        .header
        .checked_add(relative)
        .ok_or(UsdzError::UnexpectedEof)?;
    let name_end = LFH_FIXED_SIZE + metadata.name.len();
    if local.get(LFH_FIXED_SIZE..name_end) != Some(metadata.name.as_bytes()) {
        return Err(UsdzError::InvalidZip {
            reason: "local and central member names disagree",
        });
    }
    if data_offset
        .checked_add(metadata.size)
        .is_none_or(|end| end > data.len())
    {
        return Err(UsdzError::UnexpectedEof);
    }
    if !data_offset.is_multiple_of(64) {
        return Err(UsdzError::ConstraintViolation {
            reason: "entry data must be 64-byte aligned",
        });
    }
    // Alignment applies to data, per OpenUSD's USDZ Layout specification.
    // AOUSD Core §16.4.1.3 uses “header”; interoperable writers pad its extra field.
    Ok(CdParsed {
        zip_entry: ZipEntry {
            name: Arc::from(metadata.name),
            data_offset,
            size: metadata.size,
            crc32: metadata.crc,
        },
        next_offset: offset
            .checked_add(metadata.next_offset)
            .ok_or(UsdzError::UnexpectedEof)?,
    })
}

// ── Local File Header validation ────────────────────────────────────────

/// Validate fixed stored-member header metadata identically for eager and
/// range readers. The caller checks the name bytes and its own archive extent.
/// AOUSD Core §16.4; ZIP APPNOTE stored local/central headers must agree.
pub(crate) fn stored_local_offset(
    data: &[u8],
    name: &str,
    flags: u16,
    crc: u32,
    size: u64,
) -> Result<usize, UsdzError> {
    if data.len() < LFH_FIXED_SIZE {
        return Err(UsdzError::UnexpectedEof);
    }
    if read_u32(data, 0)? != LFH_SIGNATURE {
        return Err(UsdzError::InvalidZip {
            reason: "bad Local File Header signature",
        });
    }
    if read_u16(data, 6)? != flags
        || read_u16(data, 8)? != 0
        || read_u32(data, 14)? != crc
        || u64::from(read_u32(data, 18)?) != size
        || u64::from(read_u32(data, 22)?) != size
    {
        return Err(UsdzError::InvalidZip {
            reason: "local and central member metadata disagree",
        });
    }
    let name_len = usize::from(read_u16(data, 26)?);
    if name_len != name.len() {
        return Err(UsdzError::InvalidZip {
            reason: "local and central member names disagree",
        });
    }
    Ok(LFH_FIXED_SIZE + name_len + usize::from(read_u16(data, 28)?))
}

#[cfg(test)]
mod tests {
    use alloc::vec::Vec;

    use super::ZipArchive;
    use crate::usdz::crc32::crc32;
    use crate::usdz::error::UsdzError;

    /// One hand-laid-out entry: a local header followed by `extra_len` bytes
    /// of extra field and then `data`.
    struct RawEntry<'a> {
        name: &'a str,
        extra_len: u16,
        data: &'a [u8],
    }

    fn put_u16(out: &mut Vec<u8>, v: u16) {
        out.extend_from_slice(&v.to_le_bytes());
    }

    fn put_u32(out: &mut Vec<u8>, v: u32) {
        out.extend_from_slice(&v.to_le_bytes());
    }

    fn len_u16(len: usize) -> u16 {
        u16::try_from(len).expect("test field fits in u16")
    }

    fn len_u32(len: usize) -> u32 {
        u32::try_from(len).expect("test offset fits in u32")
    }

    /// Builds a stored ZIP with entries packed back to back (no gaps), so the
    /// resulting header/data offsets are fully determined by the names, extra
    /// lengths and data sizes. Deliberately independent of any crate writer.
    ///
    /// Returns the bytes and each entry's `(header_offset, data_offset)`.
    fn build_zip(entries: &[RawEntry<'_>]) -> (Vec<u8>, Vec<(usize, usize)>) {
        let mut out = Vec::new();
        let mut offsets = Vec::new();
        for e in entries {
            let header = out.len();
            put_u32(&mut out, 0x0403_4b50);
            put_u16(&mut out, 20); // version needed
            put_u16(&mut out, 0); // flags
            put_u16(&mut out, 0); // method: stored
            put_u16(&mut out, 0); // time
            put_u16(&mut out, 0x21); // date
            put_u32(&mut out, crc32(e.data));
            put_u32(&mut out, len_u32(e.data.len()));
            put_u32(&mut out, len_u32(e.data.len()));
            put_u16(&mut out, len_u16(e.name.len()));
            put_u16(&mut out, e.extra_len);
            out.extend_from_slice(e.name.as_bytes());
            if e.extra_len > 0 {
                // A well-formed padding record: id, size, zero payload.
                put_u16(&mut out, 0x1986);
                put_u16(&mut out, e.extra_len - 4);
                out.resize(out.len() + usize::from(e.extra_len - 4), 0);
            }
            offsets.push((header, out.len()));
            out.extend_from_slice(e.data);
        }
        let cd_start = out.len();
        for (e, &(header, _)) in entries.iter().zip(&offsets) {
            put_u32(&mut out, 0x0201_4b50);
            put_u16(&mut out, 20); // version made by
            put_u16(&mut out, 20); // version needed
            put_u16(&mut out, 0); // flags
            put_u16(&mut out, 0); // method
            put_u16(&mut out, 0); // time
            put_u16(&mut out, 0x21); // date
            put_u32(&mut out, crc32(e.data));
            put_u32(&mut out, len_u32(e.data.len()));
            put_u32(&mut out, len_u32(e.data.len()));
            put_u16(&mut out, len_u16(e.name.len()));
            put_u16(&mut out, 0); // extra
            put_u16(&mut out, 0); // comment
            put_u16(&mut out, 0); // disk
            put_u16(&mut out, 0); // internal attrs
            put_u32(&mut out, 0); // external attrs
            put_u32(&mut out, len_u32(header));
            out.extend_from_slice(e.name.as_bytes());
        }
        let cd_size = out.len() - cd_start;
        put_u32(&mut out, 0x0605_4b50);
        put_u16(&mut out, 0);
        put_u16(&mut out, 0);
        put_u16(&mut out, len_u16(entries.len()));
        put_u16(&mut out, len_u16(entries.len()));
        put_u32(&mut out, len_u32(cd_size));
        put_u32(&mut out, len_u32(cd_start));
        put_u16(&mut out, 0);
        (out, offsets)
    }

    #[test]
    fn accepts_aligned_data_behind_unaligned_header() {
        // Entry 0: header at 0; 30 + 6 (name) + 28 (extra) puts data at 64.
        // "#usda 1.0\n" is 10 bytes, so entry 1's header lands at 74; with a
        // 5-byte name and 19 bytes of extra its data starts at 128.
        let (bytes, offsets) = build_zip(&[
            RawEntry {
                name: "a.usda",
                extra_len: 28,
                data: b"#usda 1.0\n",
            },
            RawEntry {
                name: "b.png",
                extra_len: 19,
                data: b"not really a png",
            },
        ]);
        assert_eq!(offsets, [(0, 64), (74, 128)], "fixture layout");

        let archive = ZipArchive::parse(&bytes).expect("data-aligned archive is valid USDZ");
        let entries = archive.entries();
        assert_eq!(entries.len(), 2, "both entries parsed");
        assert_eq!(entries[0].data_offset, 64, "entry 0 data offset");
        assert_eq!(entries[1].data_offset, 128, "entry 1 data offset");
        assert_eq!(
            archive.entry_data(&entries[1]),
            b"not really a png",
            "entry 1 data"
        );
    }

    #[test]
    fn rejects_unaligned_data_behind_aligned_header() {
        // Header at 0 (aligned) but data at 30 + 9 = 39.
        let (bytes, offsets) = build_zip(&[RawEntry {
            name: "root.usda",
            extra_len: 0,
            data: b"#usda 1.0\n",
        }]);
        assert_eq!(offsets, [(0, 39)], "fixture layout");

        let err = ZipArchive::parse(&bytes).expect_err("unaligned data must be rejected");
        assert_eq!(
            err,
            UsdzError::ConstraintViolation {
                reason: "entry data must be 64-byte aligned",
            },
            "alignment error"
        );
    }

    #[test]
    fn rejects_trailing_bytes_after_eocd() {
        let (mut bytes, _) = build_zip(&[RawEntry {
            name: "a.usda",
            extra_len: 28,
            data: b"#usda 1.0\n",
        }]);
        bytes.extend_from_slice(b"junk");
        let err = ZipArchive::parse(&bytes).expect_err("trailing bytes after EOCD must fail");
        assert_eq!(
            err,
            UsdzError::ConstraintViolation {
                reason: "EOCD must end the USDZ archive",
            },
            "trailing bytes error"
        );
    }

    #[test]
    fn rejects_zip64_or_multidisk_eocd() {
        let (mut bytes, _) = build_zip(&[RawEntry {
            name: "a.usda",
            extra_len: 28,
            data: b"#usda 1.0\n",
        }]);
        let eocd = bytes.len() - 22;
        bytes[eocd + 4..eocd + 6].copy_from_slice(&1_u16.to_le_bytes());
        let err = ZipArchive::parse(&bytes).expect_err("multi-disk EOCD must fail");
        assert_eq!(
            err,
            UsdzError::ConstraintViolation {
                reason: "Zip64 or multi-disk archives are unsupported in USDZ",
            },
            "multi-disk error"
        );
    }
}
