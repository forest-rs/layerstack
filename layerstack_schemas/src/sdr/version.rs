// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Shader node versions and identifiers.

use alloc::{format, string::String, sync::Arc, vec::Vec};

/// A shader node's version: a major and minor number, or no valid version,
/// and whether it is its node's default version.
///
/// Registry lookups that take only default versions
/// ([`VersionFilter::DefaultOnly`]) skip a node whose version is not the
/// default. A node without a valid version is usually the default.
///
/// OpenUSD: `SdrVersion` (`pxr/usd/sdr/declare.h`, `declare.cpp`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Version {
    major: u32,
    minor: u32,
    is_default: bool,
}

impl Version {
    /// No valid version, not marked default.
    pub const INVALID: Self = Self {
        major: 0,
        minor: 0,
        is_default: false,
    };

    /// The version `major.minor`, or [`Self::INVALID`] when both are zero
    /// (OpenUSD reports that as a coding error).
    #[must_use]
    pub const fn new(major: u32, minor: u32) -> Self {
        Self {
            major,
            minor,
            is_default: false,
        }
    }

    /// The version `text` spells, `<major>` or `<major>.<minor>`, as
    /// `SdrVersion(const std::string&)` parses it: [`Self::INVALID`] for
    /// anything else, such as `1.0.0` (OpenUSD reports a coding error).
    #[must_use]
    pub fn parse(text: &str) -> Self {
        // `std::stoi` consuming all of `text`; negative numbers are invalid.
        let number = |text: &str| -> Option<u32> {
            let (value, rest) = leading_int(text)?;
            if !rest.is_empty() {
                return None;
            }
            u32::try_from(value).ok()
        };
        if let Some(major) = number(text) {
            return Self::new(major, 0);
        }
        let Some((major, minor)) = text.split_once('.') else {
            return Self::INVALID;
        };
        match (leading_int(major), number(minor)) {
            (Some((major, "")), Some(minor)) => match u32::try_from(major) {
                Ok(major) => Self::new(major, minor),
                Err(_) => Self::INVALID,
            },
            _ => Self::INVALID,
        }
    }

    /// The same version marked as its node's default.
    ///
    /// OpenUSD: `SdrVersion::GetAsDefault`.
    #[must_use]
    pub const fn as_default(self) -> Self {
        Self {
            is_default: true,
            ..self
        }
    }

    /// The major number; zero for an invalid version.
    #[must_use]
    pub const fn major(&self) -> u32 {
        self.major
    }

    /// The minor number.
    #[must_use]
    pub const fn minor(&self) -> u32 {
        self.minor
    }

    /// Whether it is a valid version: not both numbers zero.
    #[must_use]
    pub const fn is_valid(&self) -> bool {
        self.major != 0 || self.minor != 0
    }

    /// Whether it is marked as its node's default version.
    ///
    /// OpenUSD: `SdrVersion::IsDefault`.
    #[must_use]
    pub const fn is_default(&self) -> bool {
        self.is_default
    }

    /// The version as text: `<invalid version>`, `<major>` or
    /// `<major>.<minor>`.
    ///
    /// OpenUSD: `SdrVersion::GetString`.
    #[must_use]
    pub fn text(&self) -> String {
        if !self.is_valid() {
            String::from("<invalid version>")
        } else if self.minor != 0 {
            format!("{}.{}", self.major, self.minor)
        } else {
            format!("{}", self.major)
        }
    }

    /// Whether the numbers are equal, regardless of the default mark, as
    /// `SdrVersion::operator==` compares.
    #[must_use]
    pub const fn same_number(&self, other: &Self) -> bool {
        self.major == other.major && self.minor == other.minor
    }
}

/// `std::stoi` at the start of `text`, and the text after it.
fn leading_int(text: &str) -> Option<(i64, &str)> {
    let trimmed = text.trim_start_matches([' ', '\t', '\n', '\r', '\x0b', '\x0c']);
    let unsigned = trimmed.strip_prefix(['+', '-']).unwrap_or(trimmed);
    let end = unsigned
        .bytes()
        .position(|byte| !byte.is_ascii_digit())
        .unwrap_or(unsigned.len());
    if end == 0 {
        return None;
    }
    let sign_len = trimmed.len() - unsigned.len();
    let value: i64 = trimmed[..sign_len + end].parse().ok()?;
    i32::try_from(value).ok()?;
    Some((value, &unsigned[end..]))
}

/// Which versions of a node a registry lookup considers.
///
/// OpenUSD: `SdrVersionFilter`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum VersionFilter {
    /// Only nodes whose version is their default ([`Version::is_default`]).
    #[default]
    DefaultOnly,
    /// Every version.
    AllVersions,
}

impl VersionFilter {
    /// Whether a node of `version` passes the filter.
    #[must_use]
    pub const fn admits(self, version: Version) -> bool {
        match self {
            Self::DefaultOnly => version.is_default(),
            Self::AllVersions => true,
        }
    }
}

/// A shader node's function, name and version, as its identifier spells
/// them.
///
/// OpenUSD: `SdrFsHelpersSplitShaderIdentifier`
/// (`pxr/usd/sdr/filesystemDiscoveryHelpers.cpp`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IdentifierParts {
    /// The part before the first `_`, or the whole identifier when it has
    /// no `_`.
    pub function: Arc<str>,
    /// The identifier without its version suffix.
    pub name: Arc<str>,
    /// The version its trailing numbers spell, not marked default; invalid
    /// when it has none.
    pub version: Version,
}

impl IdentifierParts {
    /// Splits `identifier` on `_` (empty parts dropped): the first part is
    /// the function; one or two trailing numeric parts are the major and
    /// minor version, and the parts before them the name. `None` for an
    /// identifier with no parts, whose second-to-last part is a number and
    /// last is not (OpenUSD warns that it is invalid), or whose version
    /// number does not fit an `int` (OpenUSD throws).
    ///
    /// `UsdPrimvarReader_float` is function `UsdPrimvarReader`, name
    /// `UsdPrimvarReader_float`; `HwUvTexture_1` is name `HwUvTexture`,
    /// version 1; `mix_2_1` is name `mix`, version 2.1. The version is not
    /// marked default; OpenUSD's discovery marks it
    /// ([`Version::as_default`]).
    #[must_use]
    pub fn split(identifier: &str) -> Option<Self> {
        let parts: Vec<&str> = identifier
            .split('_')
            .filter(|part| !part.is_empty())
            .collect();
        // `_IsNumber`: digits only, whatever their value.
        let is_number =
            |part: &str| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit());
        // `std::stoi` of a number part; it throws past `int`, which OpenUSD
        // does not catch, so such an identifier defines no node here.
        let number = |part: &str| -> Option<u32> {
            part.parse()
                .ok()
                .filter(|value| i32::try_from(*value).is_ok())
        };
        let function: Arc<str> = Arc::from(*parts.first()?);
        let whole = |function: Arc<str>| Self {
            function,
            name: Arc::from(identifier),
            version: Version::INVALID,
        };
        let joined = |count: usize| -> Arc<str> { Arc::from(parts[..count].join("_").as_str()) };
        let len = parts.len();
        Some(match len {
            1 => whole(Arc::from(identifier)),
            2 if is_number(parts[1]) => Self {
                name: function.clone(),
                function,
                version: Version::new(number(parts[1])?, 0),
            },
            2 => whole(function),
            _ => match (is_number(parts[len - 2]), is_number(parts[len - 1])) {
                (true, false) => return None,
                (true, true) => Self {
                    function,
                    name: joined(len - 2),
                    version: Version::new(number(parts[len - 2])?, number(parts[len - 1])?),
                },
                (false, true) => Self {
                    function,
                    name: joined(len - 1),
                    version: Version::new(number(parts[len - 1])?, 0),
                },
                (false, false) => whole(function),
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{IdentifierParts, Version, VersionFilter};
    use alloc::string::ToString;

    #[test]
    fn versions_parse_as_openusd_parses_them() {
        assert_eq!(Version::parse("2"), Version::new(2, 0));
        assert_eq!(Version::parse("2.6"), Version::new(2, 6));
        assert_eq!(Version::parse("1.0.0"), Version::INVALID);
        assert_eq!(Version::parse("x"), Version::INVALID);
        assert_eq!(Version::parse(""), Version::INVALID);
        assert_eq!(Version::new(2, 6).text(), "2.6");
        assert_eq!(Version::new(1, 0).text(), "1");
        assert_eq!(Version::INVALID.text(), "<invalid version>");
        assert!(Version::INVALID.as_default().is_default());
        assert!(VersionFilter::AllVersions.admits(Version::INVALID));
        assert!(!VersionFilter::DefaultOnly.admits(Version::new(1, 0)));
    }

    #[test]
    fn identifiers_split_into_function_name_and_version() {
        let split = |id| {
            IdentifierParts::split(id).map(|parts| {
                (
                    parts.function.to_string(),
                    parts.name.to_string(),
                    parts.version.text(),
                )
            })
        };
        let parts = |f: &str, n: &str, v: &str| Some((f.into(), n.into(), v.into()));
        assert_eq!(
            split("UsdPreviewSurface"),
            parts(
                "UsdPreviewSurface",
                "UsdPreviewSurface",
                "<invalid version>"
            )
        );
        assert_eq!(
            split("UsdPrimvarReader_float"),
            parts(
                "UsdPrimvarReader",
                "UsdPrimvarReader_float",
                "<invalid version>"
            )
        );
        assert_eq!(
            split("HwUvTexture_1"),
            parts("HwUvTexture", "HwUvTexture", "1")
        );
        assert_eq!(split("a_b_2_1"), parts("a", "a_b", "2.1"));
        assert_eq!(split("a_b_c_3"), parts("a", "a_b_c", "3"));
        assert_eq!(split("a_1_b"), None);
        // A number is digits, however large: OpenUSD 26.11 rejects
        // `Fx_9999999999_debug` as it rejects `a_1_b`, and throws on
        // `Fx_debug_9999999999` (`stoi: out of range`).
        assert_eq!(split("Fx_9999999999_debug"), None);
        assert_eq!(split("Fx_debug_9999999999"), None);
        assert_eq!(split("Fx_9999999999"), None);
        assert_eq!(split("___"), None);
        assert!(!IdentifierParts::split("x_1").unwrap().version.is_default());
    }
}
