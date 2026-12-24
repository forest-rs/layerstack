// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! OpenUSD file formats and application-owned stage I/O, above the
//! composition kernel.
//!
//! The format modules turn bytes into layers and layers into bytes, without
//! file access: [`usda`] reads and writes text layers (AOUSD Core §16.2),
//! [`usdc`] binary crate files (§16.3), and [`usdz`] packages (§16.4). Each
//! keeps its syntax and encoding layers internal; the `unstable-internals`
//! feature makes them public modules for this repository's tests, benchmarks
//! and fuzzing, with no semver promise.
//!
//! [`StageDocument`] builds on them: storage determines identifiers and
//! transport, and the document coordinates imported layers, dirty generations
//! and explicit reloads. No global resolver or cache. AOUSD Core §9 (asset
//! resolution), §16 (formats); OpenUSD `UsdStage::Open`, `Save`,
//! `SaveSessionLayers`, `Reload`. Packages are read-only source layers.
//!
//! With the default `std` feature, open a filesystem-backed stage explicitly:
//!
//! ```no_run
//! # #[cfg(feature = "std")]
//! # fn example() -> Result<(), layerstack_io::IoError> {
//! use layerstack::StageOptions;
//! use layerstack_io::{Filesystem, StageDocument};
//!
//! let storage = Filesystem::new(".", [])?;
//! let document = StageDocument::open(storage, "scene.usda", StageOptions::default())?;
//! println!("Loaded {} layers", document.load_report().layers.len());
//! # Ok(())
//! # }
//! ```
//!
//! For schema fallbacks and typed views, open into a store of your own: build
//! the registry using that store's tokens, then pass the same store
//! ([`OpenOptions::store`]) and its registry (`StageOptions::schemas`) to
//! [`StageDocument::open`]. Its metadata declarations also type and validate
//! USDA metadata during initial loading, explicit loads and reloads. Without
//! a store, `open` creates a fresh one, so it rejects a registry
//! ([`IoErrorKind::ForeignSchemaRegistry`]): no prebuilt registry belongs to
//! that store's tokens. [`Storage`] supports transports without `std`.
//! [`StageDocument::apply`] authors the document: it applies a
//! [`layerstack::Transaction`] and loads the assets the edit asks for, such as
//! a deferred payload or a sublayer by asset path it adds. [`StageDocument::parts_mut`] gives the store and
//! live stage apart for lower-level control; saving, exporting and reloading
//! remain separate operations.
//!
//! [`OpenOptions::loading`] takes [`LoadOptions`] for eager or retained USDC
//! arrays and a per-file decoder budget. These options also govern dependencies, package members and reloads.
//! With `std`, [`StageDocument::retained_values`] exposes decoder statistics.
//! Retained import reads complete encoded files; package members share checked
//! ranges into one immutable archive owner. Numeric payload failures surface through
//! checked attribute reads and [`IoErrorKind::Decode`] during save/export.
//!
//! Opening reads only the layers the stage's variant selections reach, as
//! OpenUSD does: an arc inside a variant branch its own layer does not select
//! is deferred, and composition asks for those its selections reach
//! ([`layerstack::Stage::asset_requests`]), which opening loads. After an edit
//! selects another variant, [`StageDocument::apply`] loads what it needs; after
//! a reload or an edit through [`StageDocument::parts_mut`],
//! [`StageDocument::load_requested_assets`] does; [`VariantArcLoading::All`] resolves every branch's
//! arcs up front instead.
//!
//! For a sparse population, [`StageDocument::open_on_demand`] also leaves
//! literal external references and payloads outside variants to composition.
//! [`LoadReport::reads`] and [`LoadReport::compositions`] show the tradeoff
//! between fewer reads and more rounds.
//!
//! [`LoadOptions::formats`] registers host [`FileFormat`]s, such as procedural
//! generators, by extension. Format arguments in an asset path
//! (`terrain.grid:SDF_FORMAT_ARGS:rows=4`) are part of the layer's identity
//! and reach the format; see the [`format`] module. A format reads the
//! other files its source names through the document
//! ([`FormatSource::read_asset`]), which records them as the layer's
//! dependencies ([`StageDocument::external_asset_dependencies`]) and reads
//! the layer again on reload when one changed.
//!
//! [`StageDocument::reload`] reads only the sources whose version
//! ([`Storage::version`]) changed and publishes only what they changed, as
//! `UsdStage::Reload` does. [`StageDocument::prepare_reload`] separates
//! reading from publication. Dropping its candidate rejects it;
//! [`PreparedReload::commit`] publishes what was read without reading again
//! and preserves stage observers. Both document and
//! candidate provide `read_asset_bytes` for package-aware arbitrary resources;
//! pass the asset's winning authoring layer, not its composed prim's root layer.
//! [`StageDocument::resolve_udim_tiles`] lists the existing tiles of a UDIM
//! texture (`color.<UDIM>.png`) through the same storage and packages, with
//! the storage work it spent.
//!
//! A host that fetches sources asynchronously, such as a browser, opens
//! with only what it has: its [`Storage`] reports a source it has not
//! received as [`IoErrorKind::Unavailable`], which leaves that arc or
//! sublayer waiting rather than missing. The loop is want, fetch, supply,
//! load: [`StageDocument::unavailable_assets`] lists the identifiers the
//! stage wants, the host supplies their bytes to its storage, and
//! [`StageDocument::load_requested_assets`] reads them, until nothing is
//! wanted. Each round reaches one arc deeper, and composing after each
//! recomposes the prims it reaches as often as there are rounds, so a host
//! that only wants the finished stage reads each round without composing
//! ([`StageDocument::read_requested_assets`], after which the layers read
//! list what they need themselves) and loads once nothing is wanted.
//! [`StageDocument::asset_status`] reports what the stage lacks now.
//! Each load's report says where its work went: the layers it read, with
//! their bytes and prims, and the compositions after them
//! ([`LoadReport::reads`], [`LoadReport::compositions`]), timed with a clock
//! the host supplies ([`LoadOptions::clock`]).
//! A USDZ package is one supplied source; its members resolve inside it.
#![no_std]
extern crate alloc;
#[cfg(feature = "std")]
extern crate std;

/// Declares a format module that is public with the `unstable-internals`
/// feature, for this repository's tests, benchmarks and fuzzing, and
/// crate-private without it: its items are format internals that follow no
/// semver promise.
macro_rules! internal_mod {
    ($(#[$attr:meta])* $name:ident) => {
        $(#[$attr])*
        #[cfg(feature = "unstable-internals")]
        pub mod $name;
        $(#[$attr])*
        #[cfg(not(feature = "unstable-internals"))]
        #[allow(
            unreachable_pub,
            dead_code,
            reason = "public only with the `unstable-internals` feature"
        )]
        pub(crate) mod $name;
    };
}

pub mod usda;
pub mod usdc;
pub mod usdz;

pub use crate::usdc::{UsdcArrayLoading, UsdcReadOptions};
use crate::usdz::snapshot::{PackageLimits, PackageSnapshot, PackageStats};
use crate::usdz::{ImportDiagnostic, MemberDiagnostic};
use alloc::{
    collections::{BTreeMap, BTreeSet},
    string::{String, ToString},
    sync::Arc,
    vec::Vec,
};
use hashbrown::{HashMap, HashSet};
use layerstack::sort;
use layerstack::sorted::{SortedMap, SortedSet};
use layerstack::{
    AssetResolveError, AssetResolver, AssetUse, InMemoryStore, Layer, LayerHandle, LayerId,
    LayerStore, LiveStage, PathId, PathInterner, ReadOnlyReason, ResolvedAsset, StageOptions,
    TokenInterner,
};
use layerstack::{asset::PackagePath, encoded_bytes::EncodedBytes, parallel::Threads};
use timing::ReadLog;

#[cfg(feature = "schemas")]
mod schema_edit;
#[cfg(feature = "schemas")]
pub use schema_edit::SchemaEditError;

mod apply;
mod catalog_read;
pub use apply::{ApplyError, ApplyReport};
pub mod diff;
pub mod format;
mod layer_ids;
mod locations;
pub use locations::{FlattenFailure, LayerLocations};
mod muting;
mod read_error;
pub use format::{
    AssetAnchor, ExternalAssetDependency, FORMAT_ARGS_DELIMITER, FileFormat, FileFormats,
    FormatArgs, FormatAsset, FormatRegistrationError, FormatSource, FormatTarget,
};
pub use read_error::LayerReadError;
mod freshness;
use freshness::Freshness;
pub use freshness::SourceVersion;
mod reload;
pub use reload::PreparedReload;
mod release;
pub use release::{ReleasedLayer, ReleasedLayers};
mod asset_bytes;
mod clips;
mod package;
mod timing;
mod udim;
#[cfg(feature = "validation")]
pub mod validation;
pub use asset_bytes::{AssetByteSource, AssetBytes, AssetReadLimits};
pub use clips::{ClipLoadFailure, ClipQueryPreparation, UnavailableClipAsset};
pub use package::{PackageInclusion, PackagePreparationLimits, PackageRewrite, PreparedPackage};
pub use timing::{Clock, Composition, LayerRead, LoadClock, ReadTime, TimeSpan};
pub use udim::{UdimDiscovery, UdimDiscoveryWork, UdimTileAsset, UdimTiles};

mod host;
pub use host::{HostStorage, Released};

mod memory;
pub use memory::MemoryStorage;

#[cfg(feature = "std")]
mod filesystem;
#[cfg(feature = "std")]
mod parallel_open;
#[cfg(feature = "std")]
pub use filesystem::Filesystem;

/// Error category retained separately from its explanatory message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum IoErrorKind {
    /// No source exists at the selected identifier.
    NotFound,
    /// The storage cannot supply the source yet, but may later: a host
    /// fetching sources asynchronously, such as a browser, has not
    /// received it. Unlike [`Self::NotFound`], a dependency read with this
    /// outcome is not missing: it stays unbound, the stage keeps asking for
    /// it ([`layerstack::Stage::asset_requests`]),
    /// [`StageDocument::unavailable_assets`] lists it with the prims
    /// composed without it ([`UnavailableAsset::prims`]), and
    /// [`StageDocument::load_requested_assets`] reads it again. A root
    /// layer, or an asset [`StageDocument::load_asset`] is asked for,
    /// that is unavailable fails that call with this kind.
    Unavailable,
    /// Storage could not read or write the bytes.
    Storage,
    /// The source, or the layer to write, is not valid as it stands: the
    /// format reader rejected the bytes, strict import found errors, or a
    /// writer found content no format can hold (an attribute without a
    /// type, a name that is not an identifier).
    Rejected,
    /// A format, version or feature this crate does not read or write: a
    /// newer USDC version, content valid USD that the target format has no
    /// spelling for, a storage that does not implement an operation.
    Unsupported,
    /// The operation would exceed a limit the caller set: a byte, entry or
    /// depth budget of a read, a decode budget, a package preparation
    /// budget. The source may be valid; raise the limit to read it.
    LimitExceeded,
    /// A retained numeric source failed to decode during save/export.
    Decode,
    /// Package source layers cannot be saved individually.
    ReadOnly,
    /// Reload would overwrite dirty authored state under preserve policy.
    DirtyReload,
    /// A selected layer is absent from the document's store.
    MissingLayer,
    /// A selected layer handle belongs to another store.
    ForeignLayer,
    /// The document has exhausted its layer identity space.
    IdentityExhausted,
    /// The schema registry of `StageOptions::schemas` was built on another
    /// token interner than the document's store
    /// ([`layerstack::SchemaRegistry::belongs_to`]), so its ids would name
    /// other strings there and no prim would match its schemas.
    ForeignSchemaRegistry,
    /// A relative path would climb above the root of its containing package.
    PackageEscape,
}
impl IoErrorKind {
    /// The stable code naming this kind, for hosts and bindings that branch
    /// on it without matching the enum: `io.` and the variant's name in
    /// `snake_case`.
    ///
    /// | Variant | Code |
    /// |---|---|
    /// | [`Self::NotFound`] | `io.not_found` |
    /// | [`Self::Unavailable`] | `io.unavailable` |
    /// | [`Self::Storage`] | `io.storage` |
    /// | [`Self::Rejected`] | `io.rejected` |
    /// | [`Self::PackageEscape`] | `io.package_escape` |
    /// | [`Self::Unsupported`] | `io.unsupported` |
    /// | [`Self::LimitExceeded`] | `io.limit_exceeded` |
    /// | [`Self::Decode`] | `io.decode` |
    /// | [`Self::ReadOnly`] | `io.read_only` |
    /// | [`Self::DirtyReload`] | `io.dirty_reload` |
    /// | [`Self::MissingLayer`] | `io.missing_layer` |
    /// | [`Self::ForeignLayer`] | `io.foreign_layer` |
    /// | [`Self::IdentityExhausted`] | `io.identity_exhausted` |
    /// | [`Self::ForeignSchemaRegistry`] | `io.foreign_schema_registry` |
    ///
    /// Codes are part of the public contract: a released code keeps its
    /// spelling and meaning, and a new variant brings a new code. The
    /// `io.`, `edit.` and `composition.` codes are the whole contract: the
    /// format modules' errors have no codes, and reach an [`IoError`] as
    /// its typed [`IoError::cause`].
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::NotFound => "io.not_found",
            Self::Unavailable => "io.unavailable",
            Self::Storage => "io.storage",
            Self::Rejected => "io.rejected",
            Self::PackageEscape => "io.package_escape",
            Self::Unsupported => "io.unsupported",
            Self::LimitExceeded => "io.limit_exceeded",
            Self::Decode => "io.decode",
            Self::ReadOnly => "io.read_only",
            Self::DirtyReload => "io.dirty_reload",
            Self::MissingLayer => "io.missing_layer",
            Self::ForeignLayer => "io.foreign_layer",
            Self::IdentityExhausted => "io.identity_exhausted",
            Self::ForeignSchemaRegistry => "io.foreign_schema_registry",
        }
    }
}
/// A storage or format failure, naming the source it is about.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct IoError {
    /// Machine-readable category.
    pub kind: IoErrorKind,
    /// Human-readable evidence from storage or the format implementation.
    pub message: String,
    /// The source the failed operation addressed: the identifier it read,
    /// wrote or rejected, or the asset path as authored when resolving it
    /// failed. `None` only for a failure no source is involved in, or one a
    /// host [`Storage`] returned directly to its own caller.
    pub identifier: Option<String>,
    /// For [`IoErrorKind::Rejected`] by a strict import, or by a USDA
    /// reader refusing a layer as OpenUSD refuses it, the error diagnostics
    /// of the source it rejected, with their spans; empty otherwise.
    pub diagnostics: Vec<MemberDiagnostic>,
    /// The format module's typed error behind a failed read, save or
    /// export ([`Self::cause`]), shared so that the error stays small and cheap
    /// to clone.
    cause: Option<Arc<IoCause>>,
}
/// The typed error of a format module behind an [`IoError`]: what a read,
/// save, export or package localization refused, kept whole so that its
/// spec path and variant are not reduced to a message.
///
/// The error's kind follows from the cause: [`IoErrorKind::Rejected`] for
/// content that is not valid as it stands (malformed bytes; a layer no
/// format can write, such as an attribute without a type),
/// [`IoErrorKind::Unsupported`] for valid content this crate or the
/// target format cannot handle (a newer USDC version, a sparse array edit,
/// a spec form USDC does not store), [`IoErrorKind::LimitExceeded`] for a
/// caller's budget, [`IoErrorKind::Decode`] for a retained array that
/// could not decode, and [`IoErrorKind::NotFound`] for a package member
/// that is not there.
#[derive(Debug, PartialEq)]
#[non_exhaustive]
pub enum IoCause {
    /// Lowering or writing a layer as USDA, or lowering it for USDC,
    /// failed.
    Save(usda::save::LayerSaveError),
    /// Writing a layer as USDC failed.
    UsdcWrite(usdc::UsdcWriteError),
    /// Localizing a package's layers and assets failed.
    Localization(usdz::localize::LocalizationError),
    /// A loose layer's bytes could not be decoded: USDC that does not
    /// decode, USDA that is not UTF-8 or begins with a byte order mark.
    Read(LayerReadError),
    /// A USDZ package, or a member selected in it, could not be read.
    Package(usdz::UsdzError),
}
impl IoCause {
    /// The cause as an error.
    fn as_error(&self) -> &(dyn core::error::Error + 'static) {
        match self {
            Self::Save(error) => error,
            Self::UsdcWrite(error) => error,
            Self::Localization(error) => error,
            Self::Read(error) => error,
            Self::Package(error) => error,
        }
    }
    /// The cause's message: its error's [`Display`](core::fmt::Display).
    ///
    /// Each arm formats its error directly rather than through
    /// [`Self::as_error`]: a `dyn Error` drags every wrapped error's
    /// `Debug` (a supertrait) into the WebAssembly module, where only
    /// [`core::error::Error::source`] needs it.
    fn message(&self) -> String {
        match self {
            Self::Save(error) => error.to_string(),
            Self::UsdcWrite(error) => error.to_string(),
            Self::Localization(error) => error.to_string(),
            Self::Read(error) => error.to_string(),
            Self::Package(error) => error.to_string(),
        }
    }
    /// The kind of error the cause makes, as the type's docs set out.
    fn kind(&self) -> IoErrorKind {
        match self {
            Self::Save(error) => save_kind(error),
            Self::UsdcWrite(error) => usdc_write_kind(error),
            Self::Localization(error) => localization_kind(error),
            Self::Read(error) => read_kind(error),
            Self::Package(error) => package_kind(error),
        }
    }
    /// The save error inside the cause, however it is wrapped.
    fn save_error(&self) -> Option<&usda::save::LayerSaveError> {
        match self {
            Self::Save(error)
            | Self::UsdcWrite(usdc::UsdcWriteError::Save(error))
            | Self::Localization(
                usdz::localize::LocalizationError::Usda(error)
                | usdz::localize::LocalizationError::Usdc(usdc::UsdcWriteError::Save(error)),
            ) => Some(error),
            _ => None,
        }
    }
}
impl IoError {
    /// Constructs an error for a host storage implementation.
    pub fn new(kind: IoErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
            identifier: None,
            diagnostics: Vec::new(),
            cause: None,
        }
    }
    /// The format module's typed error that caused a failed read, save or
    /// export, naming the spec or member it is about; `None` for other
    /// failures.
    /// [`core::error::Error::source`] returns it too.
    #[must_use]
    pub fn cause(&self) -> Option<&IoCause> {
        self.cause.as_deref()
    }
    /// The retained array or deferred value that could not decode, when
    /// `kind` is [`IoErrorKind::Decode`]: the cause's
    /// [`usda::save::LayerSaveError::ArrayRead`].
    #[must_use]
    pub fn array_read_error(&self) -> Option<&layerstack::ArrayReadError> {
        match self.cause()?.save_error()? {
            usda::save::LayerSaveError::ArrayRead { error, .. } => Some(error),
            _ => None,
        }
    }
    /// The stable code of the error's kind ([`IoErrorKind::code`]).
    #[must_use]
    pub const fn code(&self) -> &'static str {
        self.kind.code()
    }
    /// This error, naming `identifier` as its source unless it names one
    /// already.
    #[must_use]
    pub fn at(mut self, identifier: &str) -> Self {
        if self.identifier.is_none() {
            self.identifier = Some(String::from(identifier));
        }
        self
    }
}
impl core::fmt::Display for IoError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        if let Some(identifier) = &self.identifier {
            write!(f, "{identifier}: ")?;
        }
        f.write_str(&self.message)?;
        // The first diagnostic says why; `diagnostics` holds them all. A
        // loose file's diagnostics name it as their member already.
        if let Some(first) = self.diagnostics.first() {
            if self.identifier.as_deref() == Some(&*first.member) {
                write!(f, ": {}", first.diagnostic)?;
            } else {
                write!(f, ": {first}")?;
            }
            if self.diagnostics.len() > 1 {
                write!(f, " (and {} more)", self.diagnostics.len() - 1)?;
            }
        }
        Ok(())
    }
}
impl core::error::Error for IoError {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        self.cause().map(IoCause::as_error)
    }
}

/// Host-owned identifier policy and byte transport, usable without `std`.
/// `identify` must return stable canonical identifiers within this document.
/// A read of a source the host cannot supply yet returns
/// [`IoErrorKind::Unavailable`], one it knows does not exist
/// [`IoErrorKind::NotFound`].
/// Reads take `&self`: with the `std` feature a storage is [`Sync`]
/// ([`layerstack::MaybeSync`]), and opening a stage may identify and read
/// several sources at once from different threads. Implement it for a
/// `Sync` type: this crate enables `std` by default, and Cargo enables it
/// for the whole build when any crate does, so a storage that is not
/// `Sync` compiles only while every crate in the build leaves it off.
/// Writes must either complete or return an error; atomic replacement is the
/// backend's responsibility. No retries or background work are scheduled.
/// A document saves USDA through [`Self::write_streamed`], other formats
/// through [`Self::write`].
pub trait Storage: layerstack::MaybeSync {
    /// Resolves an authored asset identifier relative to a source identifier.
    /// A reload asks again for the asset paths of the layers it may read,
    /// and reads a layer from the identifier returned now when every path
    /// bound to it agrees on one the document does not hold yet: a search
    /// path that finds another file first, as `SdfLayer::Reload`
    /// re-resolves a layer's identifier.
    fn identify(&self, asset: &str, anchor: Option<&str>) -> Result<String, IoError>;

    /// Whether an asset and anchor always identify the same source, even
    /// after sources appear or disappear. Reload can skip search-path
    /// resolution for such storage. Source contents may still change.
    fn stable_identifiers(&self) -> bool {
        false
    }

    /// Whether this storage intentionally released the previously read source.
    /// A reload can rebind deferred arcs in its resident layer without trying
    /// to decode the released bytes again.
    fn is_released(&self, _identifier: &str) -> bool {
        false
    }

    /// Reads a complete source.
    fn read(&self, identifier: &str) -> Result<Vec<u8>, IoError>;
    /// Reads immutable encoded storage, permitting an ownership-preserving
    /// transport or cache hit. The default transfers [`Self::read`]'s vector
    /// without copying payload bytes. Source owners and their views stay valid
    /// independently of later reads or filesystem replacement.
    fn read_encoded(&self, identifier: &str) -> Result<EncodedBytes, IoError> {
        self.read(identifier).map(EncodedBytes::from)
    }
    /// Reads at most `max_bytes` of a resource, rejecting excessive size before
    /// allocating its complete payload. Implementations may read one extra byte
    /// to detect growth. The default fails without reading; it never falls back
    /// to the unbounded `read` method. AOUSD Core §9 (host asset transport).
    fn read_bounded(&self, _identifier: &str, _max_bytes: u64) -> Result<Vec<u8>, IoError> {
        Err(IoError::new(
            IoErrorKind::Unsupported,
            "storage does not implement bounded resource reads",
        ))
    }
    /// Reads bounded immutable encoded storage without copying a returned vector.
    /// The default uses [`Self::read_bounded`], including its unsupported result;
    /// it never falls back to an unbounded read. Overrides must enforce the bound
    /// before allocating or returning the payload. AOUSD Core §9 (host transport).
    fn read_encoded_bounded(
        &self,
        identifier: &str,
        max_bytes: u64,
    ) -> Result<EncodedBytes, IoError> {
        self.read_bounded(identifier, max_bytes)
            .map(EncodedBytes::from)
    }
    /// Opens a fixed logical source for explicit package range imports through
    /// [`usdz::range::RangePackage`] and [`usdz::read_usdz_ranges`].
    /// The source must satisfy [`usdz::range::RangeSource`]'s stability
    /// contract. The default fails without reading; there is no full-read fallback.
    /// [`StageDocument`] continues to use complete package verification.
    ///
    /// ```no_run
    /// # #[cfg(feature = "std")]
    /// # fn example() -> Result<(), Box<dyn core::error::Error>> {
    /// use layerstack_io::{Filesystem, Storage};
    /// use layerstack_io::usdz::range::{RangeLimits, RangePackage};
    /// let mut storage = Filesystem::new(".", [])?;
    /// let identifier = storage.identify("scene.usdz", None)?;
    /// let mut package = RangePackage::open(storage.open_ranges(&identifier)?, RangeLimits::default())?;
    /// let root = package.root_member().ok_or(layerstack_io::usdz::UsdzError::NoRootLayer)?.to_owned();
    /// let selected = package.layer(&root)?;
    /// println!("{} bytes, {:?}", selected.bytes.len(), package.stats());
    /// # Ok(())
    /// # }
    /// ```
    fn open_ranges(
        &self,
        _identifier: &str,
    ) -> Result<Arc<dyn usdz::range::RangeSource<Error = IoError> + Send + Sync>, IoError> {
        Err(IoError::new(
            IoErrorKind::Unsupported,
            "storage does not implement range sources",
        ))
    }
    /// Whether `identifier`, as [`Self::identify`] returns it, names an
    /// existing source, reading none of it. UDIM tile discovery
    /// ([`StageDocument::resolve_udim_tiles`]) asks this of tile spellings,
    /// as OpenUSD asks `ArResolver::Resolve`. The default fails with
    /// [`IoErrorKind::Unsupported`]; it never reads the source to find out.
    fn exists(&self, _identifier: &str) -> Result<bool, IoError> {
        Err(IoError::new(
            IoErrorKind::Unsupported,
            "storage does not implement existence queries",
        ))
    }
    /// The identifiers of every existing source in the same directory as
    /// `identifier`, which need not exist itself, spelled as
    /// [`Self::identify`] spells them; an absent directory lists as empty.
    /// `Ok(None)` when the backend cannot enumerate, the default: callers
    /// then probe with [`Self::exists`]. One listing replaces up to 99
    /// probes for the tiles of a UDIM set; a [`UdimDiscovery`] keeps it for
    /// the directory's other sets, keyed by the identifier's text before its
    /// last `/` or `\`, which the identifiers of one directory must share.
    fn list_siblings(&self, _identifier: &str) -> Result<Option<Vec<String>>, IoError> {
        Ok(None)
    }
    /// The current version of the source `identifier`, read before the
    /// source is: a value that changes whenever its content does
    /// ([`SourceVersion`]), such as a file's modification time and length.
    /// A document records it as it reads a layer, and a reload skips a
    /// clean layer whose source still reports it, reading nothing.
    /// `Ok(None)`, the default, reports no version: the document then
    /// keeps a digest of the bytes it read, and a reload reads the source
    /// to compare, publishing nothing when the bytes are unchanged. An
    /// error makes the reload read the source, which reports its failure.
    ///
    /// OpenUSD: `ArResolver::GetModificationTimestamp`, which
    /// `SdfLayer::Reload` compares to skip an unchanged layer
    /// (`pxr/usd/sdf/layer.cpp`). Spec: AOUSD Core §9 (host asset
    /// transport).
    #[doc(alias = "GetModificationTimestamp")]
    fn version(&self, _identifier: &str) -> Result<Option<SourceVersion>, IoError> {
        Ok(None)
    }
    /// Tells storage that a document read the source `identifier` into a
    /// layer, which kept what it needs of the bytes: views of them it
    /// holds (a lazily read USDC layer's, a USDZ package's) keep their
    /// allocation alive themselves. Storage that holds sources in memory
    /// may drop its own handle here; a later read of `identifier` (a
    /// reload, or another layer of the same source) is then its to answer,
    /// and [`IoErrorKind::Unavailable`] makes the document ask for the
    /// source again ([`StageDocument::unavailable_assets`]). Called after
    /// each successful read of a layer from storage, never after a failed
    /// one, nor for [`StageDocument::read_asset_bytes`] or the other
    /// assets a registered format reads ([`FormatSource::read_asset`]),
    /// which several layers may share, and again once
    /// [`StageDocument::release_unused_layers`] releases the layer, whose
    /// views of the bytes are then gone. The default keeps everything.
    /// AOUSD Core §9 (host asset transport).
    fn release_source(&mut self, _identifier: &str) {}
    /// Writes a complete source.
    fn write(&mut self, identifier: &str, bytes: &[u8]) -> Result<(), IoError>;
    /// Writes a complete source whose bytes `produce` hands, in order, to the
    /// sink it is given, so that neither side holds them all.
    ///
    /// The source is written only when `produce` returns `Ok` and every
    /// write to the sink succeeds; otherwise this returns the first error
    /// (`produce` returns a sink error it was given) and leaves an existing
    /// source as it was, as a failed [`Self::write`] does. [`Filesystem`]
    /// streams into the temporary file it renames over the destination. The
    /// default gathers the bytes and calls [`Self::write`] once, after
    /// `produce` succeeds.
    fn write_streamed(
        &mut self,
        identifier: &str,
        produce: &mut dyn FnMut(&mut dyn ByteSink) -> Result<(), IoError>,
    ) -> Result<(), IoError> {
        let mut bytes = Vec::new();
        produce(&mut bytes)?;
        self.write(identifier, &bytes)
    }
}

/// Where [`Storage::write_streamed`] sends a source's bytes, in order.
pub trait ByteSink {
    /// Appends `bytes` to the source being written.
    ///
    /// # Errors
    ///
    /// The backend's error; the write then fails as a whole and leaves an
    /// existing source as it was.
    fn write_bytes(&mut self, bytes: &[u8]) -> Result<(), IoError>;
}

impl ByteSink for Vec<u8> {
    fn write_bytes(&mut self, bytes: &[u8]) -> Result<(), IoError> {
        self.extend_from_slice(bytes);
        Ok(())
    }
}

/// USDA text into a [`ByteSink`], keeping the sink's first error for the
/// caller ([`core::fmt::Write`] reports none).
struct TextSink<'s> {
    sink: &'s mut dyn ByteSink,
    error: Option<IoError>,
}

impl core::fmt::Write for TextSink<'_> {
    fn write_str(&mut self, text: &str) -> core::fmt::Result {
        self.sink.write_bytes(text.as_bytes()).map_err(|error| {
            self.error = Some(error);
            core::fmt::Error
        })
    }
}
/// Whether recoverable malformed or unrepresented content may be imported.
///
/// The policy governs the content of the layers read, not whether the
/// layers a scene depends on exist. Under either policy, a reference,
/// payload or sublayer whose asset is not found
/// ([`IoErrorKind::NotFound`]) does not fail the open, load or reload: the
/// arc contributes nothing, the miss is kept in
/// [`LoadReport::asset_failures`] ([`AssetFailure::is_missing`]), and
/// composition reports it as [`layerstack::CompositionError::UnresolvedAsset`]
/// or [`layerstack::CompositionError::UnresolvedSublayer`]. A missing package
/// member is kept as an [`ImportDiagnostic::AssetResolve`] instead. A root
/// layer that is not found still fails the open, as does an asset
/// [`StageDocument::load_asset`] is asked for.
///
/// Spec: AOUSD Core §9 (asset resolution), §10.3.1 (sublayers), §10.3.2.1
/// ("If a layer stack cannot be computed for a reference's layer asset path,
/// it is a composition error and that reference is ignored"), §10.3.2.2,
/// §10.6. OpenUSD opens the stage and reports `PcpErrorInvalidAssetPath` and
/// `PcpErrorInvalidSublayerPath`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ImportPolicy {
    /// Reject a layer whose content is malformed or not represented: an
    /// error diagnostic from its format reader, or a dependency that was
    /// found but could not be read or was itself rejected (any
    /// [`AssetFailure`] that [`AssetFailure::is_missing`] does not report).
    /// The rejection reaches the open, load or reload that read the layer.
    ///
    /// This is stricter than OpenUSD, which opens a stage whose dependency
    /// fails to parse, ignores that dependency and reports it as
    /// `PcpErrorInvalidAssetPath`, as it does a missing one.
    /// [`Self::AllowRecovery`] opens it too, keeping what parses and the
    /// reader's diagnostics.
    #[default]
    Strict,
    /// Preserve available content and retain all recovery diagnostics.
    AllowRecovery,
}
/// Which references and payloads authored inside variant branches import
/// resolves as it reads a layer.
///
/// Spec: AOUSD Core §10.3.2.5 (only the selected variant contributes).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum VariantArcLoading {
    /// Those in the branches the authoring layer selects itself. The rest
    /// are deferred ([`layerstack::Reference::deferred`]): composition asks
    /// for those its selections reach ([`layerstack::Stage::asset_requests`]),
    /// which opening loads before it returns and
    /// [`StageDocument::load_requested_assets`] loads after an edit. Opening
    /// reads only the layers the stage can use, as OpenUSD does.
    #[default]
    Selected,
    /// Every branch's, so that selecting another variant reads no source.
    All,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ArcLoading {
    variants: VariantArcLoading,
    on_demand: bool,
}

/// How a document reads its sources: the root layer, its dependencies and
/// package members alike.
///
/// The default imports strictly, decodes USDC values eagerly and resolves
/// only the selected variants' arcs. Set [`Self::usdc`] to defer USDC
/// numeric decoding, after which checked reads report payload errors.
///
/// Build it as a struct literal that names the fields it sets and takes
/// the rest from `..LoadOptions::default()`: a field a later release adds then
/// keeps its default.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LoadOptions {
    /// Whether recovery diagnostics reject an import;
    /// [`ImportPolicy::Strict`] by default.
    pub import_policy: ImportPolicy,
    /// Per-file USDC array loading and decoder work budget; eager loading
    /// with the input-derived budget by default.
    pub usdc: UsdcReadOptions,
    /// Cumulative directory, nesting and checksum work limits for each
    /// package; [`PackageLimits::default`] by default.
    pub package: PackageLimits,
    /// Which arcs authored inside variant branches import resolves; only
    /// the selected variants' by default.
    pub variant_arcs: VariantArcLoading,
    /// File formats read beyond USDA, USDC and USDZ, by extension; none by
    /// default.
    pub formats: FileFormats,
    /// The clock that times each layer read and composition
    /// ([`LoadReport::reads`], [`LoadReport::compositions`]); `None`, the
    /// default, times nothing and still counts the work.
    pub clock: Option<LoadClock>,
}
/// How [`StageDocument::open`] and [`StageDocument::create`] build a
/// document: the stage's options, how layers are read, and the store to
/// read them into.
///
/// A [`StageOptions`] converts into one with the other fields at their
/// defaults, so `StageDocument::open(storage, "scene.usda",
/// StageOptions::default())` opens with strict import into a new store.
/// Build it as a struct literal that names the fields it sets and takes
/// the rest from `..OpenOptions::default()`.
#[derive(Debug, Default)]
pub struct OpenOptions {
    /// How the stage composes and populates; [`StageOptions::default`] by
    /// default.
    pub stage: StageOptions,
    /// How the root, its dependencies, package members and later loads
    /// and reloads are read; [`LoadOptions::default`] by default.
    pub loading: LoadOptions,
    /// The store to read into, holding host-owned layers such as a session
    /// layer, or the store the stage options' schema registry was built
    /// on; a new store when `None`.
    pub store: Option<InMemoryStore>,
    /// The asset path of a session layer to read from storage, as the
    /// root is read (identified with no anchor, [`Storage::identify`]),
    /// with the layers it reaches, its sublayers among them, which form
    /// the session layer stack; it becomes the stage's session layer
    /// (`stage.session_layer`). Its layers have identifiers, so the asset
    /// paths they author anchor to them ([`StageDocument::layer_locations`])
    /// and [`StageDocument::save_session_layers`] writes them back.
    ///
    /// `None`, the default, reads none: the stage's session layer is then
    /// the host-owned layer `stage.session_layer` names, if any. Setting
    /// both is rejected ([`IoErrorKind::Rejected`]), as is a session layer
    /// that is the root layer.
    ///
    /// OpenUSD: `UsdStage::Open(rootLayer, sessionLayer)` and
    /// `UsdStage::CreateNew(identifier, sessionLayer)` with a session layer
    /// opened from a file. Spec: AOUSD Core §10.3.1 (the session layer is
    /// the strongest layer of the root layer stack).
    #[doc(alias = "sessionLayer")]
    pub session_layer: Option<String>,
}
impl OpenOptions {
    /// Builds a schema registry against this option set's store (creating one
    /// if `store` is `None`) and installs it as `self.stage.schemas`.
    ///
    /// This avoids the `ForeignSchemaRegistry` mismatch that happens when a
    /// registry is built against a different [`InMemoryStore`] than the one
    /// passed to [`StageDocument::open`] or [`StageDocument::create`].
    ///
    /// ```
    /// use layerstack::SchemaRegistryBuilder;
    /// use layerstack_io::OpenOptions;
    ///
    /// let options = OpenOptions::default().with_schemas(|tokens| {
    ///     SchemaRegistryBuilder::default().build(tokens)
    /// });
    /// assert!(options.store.is_some());
    /// assert!(options.stage.schemas.is_some());
    /// ```
    #[must_use]
    pub fn with_schemas(
        mut self,
        build: impl FnOnce(&TokenInterner) -> layerstack::SchemaRegistry,
    ) -> Self {
        let store = self.store.get_or_insert_with(InMemoryStore::default);
        self.stage.schemas = Some(Arc::new(build(store.tokens())));
        self
    }
}
impl From<StageOptions> for OpenOptions {
    fn from(stage: StageOptions) -> Self {
        Self {
            stage,
            ..Self::default()
        }
    }
}
/// Adds the dynamic sides of `loading`'s formats to `options`'.
fn join_dynamic_formats(options: &mut StageOptions, loading: &LoadOptions) -> Result<(), IoError> {
    for format in loading.formats.dynamic_formats() {
        options
            .dynamic_formats
            .add(Arc::clone(format))
            .map_err(|error| IoError::new(IoErrorKind::Rejected, error.to_string()))?;
    }
    Ok(())
}
/// Explicit protection against overwriting unsaved authored state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReloadPolicy {
    /// Reject the entire reload if any selected layer is dirty.
    PreserveDirty,
    /// Replace selected dirty layers with their stored sources.
    DiscardDirty,
}
/// What [`StageDocument::load_asset`] loaded.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct LoadedAsset {
    /// The layer the asset resolved to, read now or resident already.
    pub layer: LayerId,
    /// What the load read and composed; it lists no layers when the
    /// layer was resident already.
    pub loaded: LoadReport,
}

/// A successfully loaded batch, with format evidence available to the caller.
#[derive(Clone, Debug, Default)]
#[non_exhaustive]
pub struct LoadReport {
    /// Layers materialized during this operation, including package members.
    pub layers: Vec<LayerId>,
    /// Format diagnostics with source/member identity and original spans/paths.
    pub diagnostics: Vec<MemberDiagnostic>,
    /// Asset transport or decoding failures, including failures hidden by a
    /// recoverable authored arc. Strict imports reject these, except a
    /// dependency that is not found ([`AssetFailure::is_missing`]), which
    /// both policies keep here.
    pub asset_failures: Vec<AssetFailure>,
    /// Each layer read, in the order the reads began: the bytes decoded,
    /// the prim specs made and, with a clock ([`LoadOptions::clock`]), when.
    pub reads: Vec<LayerRead>,
    /// Each composition after a batch of reads, in order: the layers it
    /// added and, with a clock, when. Reloads list none.
    pub compositions: Vec<Composition>,
}
impl LoadReport {
    /// Appends the evidence of a later load of the same document.
    fn merge(&mut self, other: Self) {
        self.layers.extend(other.layers);
        self.diagnostics.extend(other.diagnostics);
        self.asset_failures.extend(other.asset_failures);
        self.reads.extend(other.reads);
        self.compositions.extend(other.compositions);
    }
    /// Whether imported content was malformed, omitted during recovery, or
    /// named a dependency that was not found.
    pub fn has_errors(&self) -> bool {
        !self.asset_failures.is_empty() || self.diagnostics.iter().any(|d| d.diagnostic.is_error())
    }
}
/// Evidence for a failed dependency read.
///
/// `Display` names the asset as authored and the transport or format
/// failure; [`StageDocument::identifier`] names the `anchor` layer.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct AssetFailure {
    /// Authored asset path.
    pub asset_path: String,
    /// Layer that authored the request, when present.
    pub anchor: Option<LayerId>,
    /// Original transport or format failure.
    pub error: IoError,
}
impl AssetFailure {
    /// Whether the asset was not found ([`IoErrorKind::NotFound`]): a
    /// missing dependency, which neither [`ImportPolicy`] rejects.
    ///
    /// Spec: AOUSD Core §10.3.2.1, §10.6 (a composition error, not a read
    /// failure). OpenUSD: `PcpErrorInvalidAssetPath`.
    #[must_use]
    pub fn is_missing(&self) -> bool {
        self.error.kind == IoErrorKind::NotFound
    }

    // A path outside its package contributes no layer, just like an
    // absent member, including when a payload is loaded later (§9.7, §10.6).
    fn rejects_layer(&self) -> bool {
        !matches!(
            self.error.kind,
            IoErrorKind::NotFound | IoErrorKind::PackageEscape
        )
    }
}
impl core::fmt::Display for AssetFailure {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(
            f,
            "could not open asset @{}@: {}",
            self.asset_path, self.error
        )
    }
}
/// The failure among `failures` that a strict import rejects its layer
/// with: the first other than a missing dependency or package escape.
fn strict_failure(failures: &[AssetFailure]) -> Option<&AssetFailure> {
    failures.iter().find(|failure| failure.rejects_layer())
}
/// Whether a strict import rejects its layer for `diagnostic`: an error
/// other than a package member that is not found, which is a missing
/// dependency (AOUSD Core §9.7, §10.6).
fn strict_rejects(diagnostic: &MemberDiagnostic) -> bool {
    diagnostic.diagnostic.is_error()
        && !matches!(
            diagnostic.diagnostic,
            ImportDiagnostic::AssetResolve {
                error: AssetResolveError::NotFound,
                ..
            }
        )
}
/// An asset the stage asks for that storage cannot supply yet
/// ([`IoErrorKind::Unavailable`]): it is unavailable, and may still
/// arrive. See [`StageDocument::unavailable_assets`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct UnavailableAsset {
    /// The source to supply, as [`Storage::identify`] named it for
    /// `asset_path` anchored to `anchor`: the key a host fetches and
    /// supplies bytes under. Several entries may share it. When the
    /// registered format reading that source asked for other assets
    /// storage cannot supply yet ([`FormatSource::read_asset`]), such as
    /// files it includes, one entry for each of them, with the arc's
    /// `anchor` and `asset_path`: once they are supplied, the next load
    /// reads the source again, which may ask for more.
    pub identifier: String,
    /// The layer authoring the arc or sublayer, which a relative
    /// `asset_path` is anchored to ([`StageDocument::identifier`] names it);
    /// for a [`AssetUse::Dependency`], the resident layer whose format asked
    /// for it.
    pub anchor: LayerId,
    /// The asset path as authored; for a [`AssetUse::Dependency`], the
    /// path the format asked for, anchored as its
    /// [`ExternalAssetDependency`] would record it.
    pub asset_path: String,
    /// What uses it: a sublayer, a reference or a payload; or
    /// [`AssetUse::Dependency`] for an asset the format of a resident layer
    /// asked for to read it again: the empty stand-in of a root or session
    /// layer opened before it ([`StageDocument::open`]), or a layer a
    /// reload could not read again, which keeps its content. Once every
    /// such asset of the layer is supplied,
    /// [`StageDocument::load_requested_assets`] reads it again.
    pub used_by: AssetUse,
    /// The composed prims composed without it, each once, in the order the
    /// stage lists its requests ([`layerstack::AssetRequest::prim`]): the
    /// prims whose reference or payload names it, or for a sublayer the
    /// first prim to read its layer stack, the pseudo-root for the stage's
    /// own. They are on the stage, without the asset's opinions, until it
    /// loads. Empty for an asset only a layer read since the stage last
    /// composed names ([`StageDocument::read_requested_assets`]).
    pub prims: Vec<PathId>,
}
/// An asset the stage uses that is unresolved: composition reports it
/// ([`layerstack::CompositionError::UnresolvedAsset`] or
/// [`layerstack::CompositionError::UnresolvedSublayer`]) and its arc or
/// sublayer contributes nothing, because the asset is missing or its read
/// failed. See [`StageDocument::asset_status`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct UnresolvedAsset {
    /// The layer authoring the arc or sublayer, which a relative
    /// `asset_path` is anchored to.
    pub anchor: LayerId,
    /// The asset path as authored (as evaluated, for a variable
    /// expression or a dynamic payload's arguments).
    pub asset_path: String,
    /// What uses it: a sublayer, a reference or a payload.
    pub used_by: AssetUse,
    /// Distinct composed prims affected by this arc. Empty for a sublayer
    /// error reported at layer-stack scope.
    pub prims: Vec<PathId>,
    /// The source a read of it addressed ([`IoError::identifier`]), when
    /// the document read it and storage named one. For a rejected package
    /// escape, this is the attempted package-qualified path for diagnostics.
    pub identifier: Option<String>,
    /// Why a read of it failed: [`IoErrorKind::NotFound`] for an asset
    /// confirmed missing ([`Self::is_missing`]), another kind for one that
    /// was found but could not be read, or [`IoErrorKind::PackageEscape`]
    /// for a path outside its package. `None` when no read of it
    /// failed in this document: the layer authoring the arc recorded it
    /// unresolved itself.
    pub reason: Option<IoErrorKind>,
    /// The read or package resolution failure in human-readable form, if available.
    pub message: Option<String>,
}
impl UnresolvedAsset {
    /// Whether the asset is confirmed missing: its read found no source
    /// ([`IoErrorKind::NotFound`]).
    #[must_use]
    pub fn is_missing(&self) -> bool {
        self.reason == Some(IoErrorKind::NotFound)
    }
}
/// The assets a document's stage lacks now ([`StageDocument::asset_status`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct AssetStatus {
    /// Assets storage cannot supply yet, which a later load can read
    /// ([`StageDocument::unavailable_assets`]).
    pub unavailable: Vec<UnavailableAsset>,
    /// Assets that contribute nothing, missing or failed to read, each
    /// once, in the order composition reports them.
    pub unresolved: Vec<UnresolvedAsset>,
}
impl AssetStatus {
    /// Whether the stage lacks no asset.
    #[must_use]
    pub fn is_complete(&self) -> bool {
        self.unavailable.is_empty() && self.unresolved.is_empty()
    }
}
/// Failure to save one layer. Other selected layers may have saved successfully.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct LayerFailure {
    /// Selected layer.
    pub layer: LayerId,
    /// Why this layer was not saved.
    pub error: IoError,
}
fn foreign_layer(layer: &LayerHandle) -> IoError {
    let mut error = IoError::new(
        IoErrorKind::ForeignLayer,
        "selected layer belongs to another store",
    );
    error.identifier = layer.identifier().map(String::from);
    error
}

/// Layers written or skipped because they have no persistent identifier.
#[derive(Clone, Debug, Default)]
#[non_exhaustive]
pub struct SaveReport {
    /// Layers written successfully.
    pub saved: Vec<LayerId>,
    /// Anonymous layers with no persistent identifier, left dirty.
    pub anonymous: Vec<LayerId>,
}

/// One or more selected layers could not be saved. A foreign handle rejects
/// the selection before writing. For write failures, the rest of the layers
/// are attempted, and only successfully written layers become clean.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct SaveError {
    /// Successful writes and skipped anonymous layers from the same operation.
    pub report: SaveReport,
    /// Each layer that failed, with its storage or serialization error.
    pub failures: Vec<LayerFailure>,
}

impl core::fmt::Display for SaveError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "layers that failed to save: {}", self.failures.len())?;
        if let Some(first) = self.failures.first() {
            write!(f, " (layer {}: {})", first.layer.0, first.error)?;
        }
        Ok(())
    }
}

impl core::error::Error for SaveError {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        self.failures.first().map(|f| &f.error as _)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Format {
    Usda,
    Usdc,
    Usdz,
    /// The registered format at this index of the document's [`FileFormats`].
    Custom(usize),
}
#[derive(Clone, Debug)]
struct Source {
    /// Shared with [`Catalog::ids`]' key, so recording a source copies its
    /// identifier once, as it is read.
    identifier: Arc<str>,
    format: Format,
    package: Option<LayerId>,
}
impl Source {
    /// Why the layer read from this source cannot be saved back to it:
    /// the one place the document decides it, recorded in its store as it
    /// names the layer ([`InMemoryStore::set_layer_read_only`]), where
    /// saves, namespace edits and bindings read it
    /// ([`LayerStore::layer_read_only`]).
    fn read_only(&self) -> Option<ReadOnlyReason> {
        if self.package.is_some() {
            Some(ReadOnlyReason::PackageMember)
        } else if self.identifier.contains(FORMAT_ARGS_DELIMITER) {
            Some(ReadOnlyReason::FormatArguments)
        } else {
            None
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Loading,
    Loaded,
}
/// The sources a document reads, by layer id, and the ids it has handed
/// out: a layer named by identifier gets one derived from it
/// ([`layer_ids`]), an anonymous layer the next free one below
/// [`LayerId::FIRST_DERIVED`] ([`Catalog::allocate`]).
#[derive(Clone, Debug, Default)]
struct Catalog {
    /// Prior entries retained only while a live document reads a batch.
    undo: Option<alloc::boxed::Box<catalog_read::Undo>>,
    cache_work: PackageCacheStats,
    /// What the document knows of each layer, in one record per layer
    /// rather than one map per fact.
    layers: BTreeMap<LayerId, LayerRecord>,
    /// The layer each identifier names. Looked up for every arc a load
    /// resolves and never listed in order, so hashed: identifiers of one
    /// scene share long directory prefixes that ordered keys compare again
    /// on every lookup.
    ids: HashMap<Arc<str>, LayerId>,
    /// Every id handed out or held by the store, which no new layer takes.
    reserved: BTreeSet<LayerId>,
    /// Store additions already accounted for in `reserved`.
    reserved_at: Option<(layerstack::StoreIdentity, u64)>,
    /// Where [`Catalog::allocate`] looks for a free id next.
    next: u64,
    #[cfg(feature = "std")]
    retained_values: BTreeMap<LayerId, usdc::RetainedValues>,
    /// The latest failed read of each dependency, by anchor layer and
    /// authored asset path, which [`StageDocument::asset_status`] gives
    /// the unresolved assets composition reports.
    failures: HashMap<(LayerId, String), ReadFailure>,
}
/// Why a dependency read failed, kept for [`UnresolvedAsset`].
#[derive(Clone, Debug)]
struct ReadFailure {
    /// The source the read addressed ([`IoError::identifier`]).
    identifier: Option<String>,
    message: String,
    /// The failure's kind.
    kind: IoErrorKind,
}
/// Package transport/index work since creation. Candidate work is published only
/// on commit. Counts exclude numeric decoding and structural layer assembly.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct PackageCacheStats {
    /// Fresh package trees opened and completely verified.
    pub opens: usize,
    /// Directories parsed, including nested archives.
    pub index_parses: usize,
    /// Selections served from a resident immutable package index.
    pub index_hits: usize,
    /// Source/resource bytes copied into immutable owners after host transport.
    /// Includes loose files; storage's own copies are outside this count.
    pub encoded_bytes_copied: u64,
    /// Unique encoded bytes in the current resident package catalog. Old external
    /// holders and retained loose USDC pools are outside this count.
    pub resident_backing_bytes: u64,
}
/// What a [`Catalog`] knows of one layer.
#[derive(Clone, Debug, Default)]
struct LayerRecord {
    /// Where the layer is read from.
    source: Option<Source>,
    /// Authored paths identified as this layer before its bytes arrived.
    /// A list edit such as a delete never requests a layer on its own.
    deferred_paths: BTreeSet<(LayerId, Arc<str>)>,
    /// Whether the layer is being read or has been.
    state: Option<State>,
    /// The layer's generation when it was last read or saved.
    saved: Option<u64>,
    /// For a package read as a layer: the package's bytes.
    package: Option<Arc<PackageSnapshot>>,
    /// For a package read as a layer: its root member's path.
    package_root: Option<String>,
    /// The encoded bytes the layer was last read from, which
    /// [`ReleasedLayer::source_bytes`] reports.
    source_bytes: Option<u64>,
    /// Whether [`StageDocument::release_unused_layers`] released the layer
    /// and nothing has read it since.
    released: bool,
    /// How a reload tells whether the layer's source changed since it was
    /// read: the version storage reported, or the bytes' digest.
    freshness: Option<Freshness>,
    /// The other assets the layer's registered format read to build it
    /// ([`FormatSource::read_asset`]), with their freshness, as of its
    /// last successful read.
    dependencies: Vec<ExternalAssetDependency>,
}
impl Catalog {
    /// The record of `layer`, if the catalog knows it.
    fn record(&self, layer: LayerId) -> Option<&LayerRecord> {
        self.layers.get(&layer)
    }
    fn remember_record(&mut self, layer: LayerId) {
        if let Some(undo) = &mut self.undo {
            undo.records
                .entry(layer)
                .or_insert_with(|| self.layers.get(&layer).cloned());
        }
    }
    /// The record of `layer`, made empty when the catalog does not know it.
    fn record_mut(&mut self, layer: LayerId) -> &mut LayerRecord {
        self.remember_record(layer);
        self.layers.entry(layer).or_default()
    }
    /// The other assets `layer`'s registered format read to build it.
    fn dependencies(&self, layer: LayerId) -> &[ExternalAssetDependency] {
        self.record(layer)
            .map_or(&[][..], |record| &record.dependencies)
    }
    /// Where `layer` is read from.
    fn source(&self, layer: LayerId) -> Option<&Source> {
        self.record(layer)?.source.as_ref()
    }
    /// Where `layer` is read from, mutably.
    fn source_mut(&mut self, layer: LayerId) -> Option<&mut Source> {
        self.remember_record(layer);
        self.layers.get_mut(&layer)?.source.as_mut()
    }
    /// Records where `layer` is read from.
    fn insert_source(&mut self, layer: LayerId, source: Source) {
        self.record_mut(layer).source = Some(source);
    }
    /// Every layer with a source, in id order.
    fn sources(&self) -> impl Iterator<Item = (LayerId, &Source)> {
        self.layers
            .iter()
            .filter_map(|(&id, record)| Some((id, record.source.as_ref()?)))
    }
    /// Whether `layer` is being read or has been.
    fn state(&self, layer: LayerId) -> Option<State> {
        self.record(layer)?.state
    }
    /// Records whether `layer` is being read or has been.
    fn set_state(&mut self, layer: LayerId, state: State) {
        self.record_mut(layer).state = Some(state);
    }
    /// Forgets that `layer` was read, so a load reads it again.
    fn clear_state(&mut self, layer: LayerId) {
        self.remember_record(layer);
        if let Some(record) = self.layers.get_mut(&layer) {
            record.state = None;
        }
    }
    /// Forgets that any layer was read.
    fn clear_states(&mut self) {
        for record in self.layers.values_mut() {
            record.state = None;
        }
    }
    /// The generation of `layer` when it was last read or saved.
    fn saved(&self, layer: LayerId) -> Option<u64> {
        self.record(layer)?.saved
    }
    /// Whether `layer`, now at `generation`, is as it was last read or
    /// saved, or, an anonymous layer (no source) never saved, as it was
    /// created: every edit moves a layer's generation forward from 0
    /// ([`StageDocument::is_dirty`]). A layer with a source it was never
    /// read from or saved to, such as a created root, is not clean.
    fn is_clean(&self, layer: LayerId, generation: u64) -> bool {
        match self.saved(layer) {
            Some(saved) => saved == generation,
            None => self.source(layer).is_none() && generation == 0,
        }
    }
    /// Records the generation of `layer` as read or saved.
    fn set_saved(&mut self, layer: LayerId, generation: u64) {
        self.record_mut(layer).saved = Some(generation);
    }
    /// The bytes of the package read as `layer`.
    fn package_bytes(&self, layer: LayerId) -> Option<&Arc<PackageSnapshot>> {
        self.record(layer)?.package.as_ref()
    }
    /// The root member's path of the package read as `layer`.
    fn package_root(&self, layer: LayerId) -> Option<&str> {
        self.record(layer)?.package_root.as_deref()
    }
    fn cache_stats(&self) -> PackageCacheStats {
        let mut stats = self.cache_work;
        let mut seen: Vec<&Arc<PackageSnapshot>> = Vec::new();
        for archive in self.layers.values().filter_map(|r| r.package.as_ref()) {
            if !seen.iter().any(|old| Arc::ptr_eq(old, archive)) {
                stats.resident_backing_bytes += archive.stats().backing_bytes as u64;
                seen.push(archive);
            }
        }
        stats
    }
    fn package_stats(&self, layer: LayerId) -> Option<PackageStats> {
        let package = self.source(layer)?.package.unwrap_or(layer);
        self.package_bytes(package).map(|archive| archive.stats())
    }
    fn package_identifier(&self, package: LayerId) -> &str {
        let identifier = &self.source(package).expect("package source").identifier;
        identifier
            .split_once('[')
            .map_or(identifier, |(outer, _)| outer)
    }
    /// A new id for a layer no identifier names, such as an anonymous
    /// one: the next free one below [`LayerId::FIRST_DERIVED`], the range
    /// hosts and stores hand out.
    fn allocate(&mut self) -> Result<LayerId, IoError> {
        loop {
            let id = LayerId(self.next);
            if id >= LayerId::FIRST_DERIVED {
                return Err(IoError::new(
                    IoErrorKind::IdentityExhausted,
                    "layer identities exhausted",
                ));
            }
            self.next += 1;
            if self.reserve_id(id) {
                return Ok(id);
            }
        }
    }
    /// The id of the layer `identifier` names, new to the catalog: derived
    /// from the identifier ([`layer_ids`]), stepping past the ids taken.
    fn allocate_for(&mut self, identifier: &str) -> Result<LayerId, IoError> {
        let id = layer_ids::derive(identifier, |id| self.reserved.contains(&id))?;
        self.reserve_id(id);
        Ok(id)
    }
}

/// Rejects a session layer to read from storage when the stage options
/// already name a host-owned one.
fn check_session(options: &StageOptions, session: Option<&str>) -> Result<(), IoError> {
    if session.is_some() && options.session_layer.is_some() {
        return Err(IoError::new(
            IoErrorKind::Rejected,
            "a session layer to read (`OpenOptions::session_layer`) and a host-owned one \
             (`StageOptions::session_layer`) were both given",
        ));
    }
    Ok(())
}
/// Rejects a schema registry built on another token interner than
/// `store`'s, before anything is read or composed with it.
fn check_schemas(store: &InMemoryStore, options: &StageOptions) -> Result<(), IoError> {
    match &options.schemas {
        Some(schemas) if !schemas.belongs_to(store.tokens()) => Err(IoError::new(
            IoErrorKind::ForeignSchemaRegistry,
            "the schema registry was built on another token interner than the store's; \
             build it on the store's `tokens` and open into that store (`OpenOptions::store`)",
        )),
        _ => Ok(()),
    }
}

/// One document's store, retained stage and source catalog. Owns no transport
/// policy beyond the supplied `Storage`. Multiple retained clients may compose
/// against `store`; each client synchronizes independently after source changes.
#[doc(alias = "UsdStage")]
pub struct StageDocument<B> {
    store: InMemoryStore,
    stage: LiveStage,
    storage: B,
    catalog: Catalog,
    /// The asset path the root layer was opened or created by, which a
    /// reload resolves again, as `SdfLayer::Reload` resolves a layer's
    /// identifier again (`pxr/usd/sdf/layer.cpp`).
    root_asset: Arc<str>,
    import_policy: ImportPolicy,
    usdc_options: UsdcReadOptions,
    package_limits: PackageLimits,
    arcs: ArcLoading,
    formats: FileFormats,
    /// [`LoadOptions::clock`].
    clock: Option<LoadClock>,
    load_report: LoadReport,
    unavailable: Unavailable,
    /// The assets the layers read since the stage last composed name that
    /// storage could not supply yet ([`StageDocument::read_requested_assets`]),
    /// by anchor layer and authored asset path, with how the anchor uses
    /// each; their identifiers are in `unavailable`.
    waiting: SortedMap<(LayerId, String), AssetUse>,
    /// The stage's revision ([`LiveStage::revision`]) when `waiting` was
    /// last added to: a composition since, through any path, asks for
    /// what the layers read need itself, and `waiting` no longer counts.
    waiting_revision: u64,
    /// The layers [`StageDocument::read_requested_assets`] read since the
    /// document last synchronized its stage, if it read or failed any.
    uncomposed_reads: Option<usize>,
    /// The resident layers to read again once storage supplies the assets
    /// their formats asked for, as `(identifier, asset path)`, those still
    /// unavailable: a root or session layer opened empty
    /// ([`Reader::stand_in`]), and a layer a reload could not read again,
    /// which keeps its content ([`StageDocument::load_requested_assets`]).
    rereads: SortedMap<LayerId, Vec<(String, String)>>,
}
/// The assets the stage asked for that storage could not supply yet
/// ([`IoErrorKind::Unavailable`]), by anchor layer and authored asset path,
/// with the identifiers each waits on: the one storage gave its source,
/// or those of the assets the format reading the source asked for that
/// storage cannot supply yet ([`FormatSource::read_asset`]). Hashed: looked
/// up by request, not listed.
type Unavailable = HashMap<(LayerId, String), Vec<String>>;
impl<B: core::fmt::Debug> core::fmt::Debug for StageDocument<B> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("StageDocument")
            .field("storage", &self.storage)
            .field("catalog", &self.catalog)
            .field("import_policy", &self.import_policy)
            .field("usdc_options", &self.usdc_options)
            .field("arcs", &self.arcs)
            .field("formats", &self.formats)
            .field("load_report", &self.load_report)
            .field("unavailable", &self.unavailable)
            .finish_non_exhaustive()
    }
}
impl<B: Storage> StageDocument<B> {
    /// Creates a new USDA or USDC root bound to `target`; nothing is written
    /// until `save`. The new root remains dirty, including an empty document.
    ///
    /// `options` are those [`Self::open`] takes: a [`StageOptions`] alone,
    /// or an [`OpenOptions`] with a host-owned store (schemas, a session
    /// layer), a session layer to read from storage
    /// ([`OpenOptions::session_layer`]) and the load options later loads
    /// use. The assets the new
    /// stage asks for, such as the session layer's sublayers by asset
    /// path, are loaded before it returns ([`Self::load_requested_assets`]),
    /// and the [`Self::load_report`] holds that evidence.
    ///
    /// # Errors
    ///
    /// As [`Self::open`], and [`IoErrorKind::ReadOnly`] for a package
    /// target.
    #[doc(alias = "UsdStage::CreateNew")]
    #[doc(alias = "CreateNew")]
    pub fn create(
        mut storage: B,
        target: &str,
        options: impl Into<OpenOptions>,
    ) -> Result<Self, IoError> {
        let OpenOptions {
            stage: mut options,
            loading,
            store,
            session_layer,
        } = options.into();
        let mut store = store.unwrap_or_default();
        join_dynamic_formats(&mut options, &loading)?;
        check_schemas(&store, &options)?;
        check_session(&options, session_layer.as_deref())?;
        let identifier = storage.identify(target, None).map_err(|e| e.at(target))?;
        let format = identifier_format(&identifier, &FileFormats::default())?;
        if format == Format::Usdz {
            return Err(IoError::new(
                IoErrorKind::ReadOnly,
                "new packages require an explicit localization plan",
            ));
        }
        let mut catalog = Catalog {
            reserved: store.layer_ids().into_iter().collect(),
            ..Default::default()
        };
        let root = catalog.allocate_for(&identifier)?;
        let identifier: Arc<str> = Arc::from(identifier);
        catalog.ids.insert(Arc::clone(&identifier), root);
        catalog.insert_source(
            root,
            Source {
                identifier,
                format,
                package: None,
            },
        );
        catalog.set_state(root, State::Loaded);
        store.set_layer_identifier(
            root,
            Arc::clone(&catalog.source(root).expect("source").identifier),
        );
        store.set_layer_read_only(root, catalog.source(root).expect("source").read_only());
        store.insert_layer(Layer::new(root));
        let arcs = ArcLoading {
            variants: loading.variant_arcs,
            on_demand: false,
        };
        let mut report = LoadReport::default();
        let mut stand_ins = Vec::new();
        if let Some(session) = &session_layer {
            let mut reader = Reader::new(
                &mut storage,
                &mut catalog,
                loading.import_policy,
                loading.usdc,
                loading.package,
                options.schemas.clone(),
            );
            reader.arcs = arcs;
            reader.defers_payloads = excludes_payloads(&options.load_rules);
            reader.formats = loading.formats.clone();
            reader.log = ReadLog::new(loading.clock.clone());
            let session = reader.load_session(session, root, &store)?;
            reader.resolve_expressions(
                &mut store,
                layerstack::LayerStackIdentifier {
                    root,
                    session: Some(session),
                },
            )?;
            stand_ins = core::mem::take(&mut reader.stand_ins);
            report = reader.commit(&mut store);
            options.session_layer = Some(session);
        }
        let start = timing::composition_start(loading.clock.as_ref());
        let stage = LiveStage::compose(&mut store, root, options);
        let composition = timing::composition(loading.clock.as_ref(), start, report.layers.len());
        report.compositions.push(composition);
        let mut document = Self {
            store,
            stage,
            storage,
            catalog,
            root_asset: Arc::from(target),
            import_policy: loading.import_policy,
            usdc_options: loading.usdc,
            package_limits: loading.package,
            arcs,
            formats: loading.formats,
            clock: loading.clock,
            load_report: report,
            unavailable: Unavailable::new(),
            waiting: SortedMap::new(),
            waiting_revision: 0,
            uncomposed_reads: None,
            rereads: SortedMap::new(),
        };
        document.stand_in(stand_ins);
        // The session layer's sublayers by asset path a host-owned one
        // authors load with the new stage, as `UsdStage::CreateNew` opens
        // them.
        let requested = document.load_requested_assets()?;
        document.load_report.merge(requested);
        Ok(document)
    }
    /// Opens `asset` from `storage`, building a [`layerstack::SchemaRegistry`]
    /// against the document's own store so callers do not have to construct
    /// and wire an [`InMemoryStore`] by hand.
    ///
    /// Equivalent to calling [`Self::open`] with
    /// `options.into().with_schemas(build_schemas)`, except it rejects an
    /// `options` value that already carries `stage.schemas`
    /// ([`IoErrorKind::Rejected`]) rather than silently replacing it.
    ///
    /// Works in `no_std` builds with [`MemoryStorage`] or any custom
    /// [`Storage`].
    ///
    /// # Errors
    ///
    /// [`IoErrorKind::Rejected`] if `options` already sets `stage.schemas`;
    /// otherwise the errors of [`Self::open`].
    pub fn open_with_schemas(
        storage: B,
        asset: &str,
        build_schemas: impl FnOnce(&TokenInterner) -> layerstack::SchemaRegistry,
        options: impl Into<OpenOptions>,
    ) -> Result<Self, IoError> {
        let options = options.into();
        if options.stage.schemas.is_some() {
            return Err(IoError::new(
                IoErrorKind::Rejected,
                "open_with_schemas cannot be combined with pre-set stage.schemas",
            ));
        }
        Self::open(storage, asset, options.with_schemas(build_schemas))
    }

    /// Opens the stage whose root layer is `asset`, reading it and the
    /// layers it depends on from `storage`.
    ///
    /// `options` is a [`StageOptions`] alone, for strict import into a new
    /// store, or an [`OpenOptions`] that also sets the [`LoadOptions`]
    /// (import policy, USDC arrays, package limits, variant arcs, file
    /// formats), which later loads and reloads use too, and the store to
    /// open into. A host-owned store holds a session layer or the store a
    /// schema registry was built on; its identifiers stay reserved. A
    /// session layer read from storage ([`OpenOptions::session_layer`]) is
    /// read after the root, with the layers it reaches. Import
    /// is staged: failed reads never publish partially imported layers to
    /// a live stage, and retained payloads are checked on demand.
    ///
    /// The dynamic sides of [`LoadOptions::formats`] ([`FileFormat::dynamic`])
    /// join the stage's `dynamic_formats`; one claiming an extension a
    /// format there claims is rejected ([`IoErrorKind::Rejected`]).
    ///
    /// With `threads` above one in the stage options, the layers are read
    /// on a pool of that many threads, on the options' `executor` when
    /// there is one ([`StageOptions::thread_budget`]), and a USDC layer on
    /// the threads the pool leaves idle while it is read: reading runs at
    /// most `threads` threads at once, as composing after it does.
    ///
    /// # Errors
    ///
    /// [`IoErrorKind::ForeignSchemaRegistry`] when the stage options'
    /// `schemas` was not built on the store's tokens (a registry can never
    /// belong to a new store, so pass the store it was built on), checked
    /// before anything is read; otherwise the errors of reading the root
    /// and its dependencies.
    #[doc(alias = "UsdStage::Open")]
    #[doc(alias = "Open")]
    pub fn open(storage: B, asset: &str, options: impl Into<OpenOptions>) -> Result<Self, IoError> {
        Self::open_impl(storage, asset, options.into(), false)
    }

    /// Open like [`Self::open`], deferring literal external references and
    /// payloads until composition requests them. Pair with [`StageOptions::mask`]
    /// to inspect a known subtree. This policy takes precedence over
    /// [`LoadOptions::variant_arcs`] for subsequent loads and reloads too.
    ///
    /// Root, session and sublayers still load up front. Asset path expressions
    /// retain their usual discovery pass. An unread layer has no handle or
    /// diagnostics yet. A dense scene can take extra composition rounds.
    /// After changing a mask through [`Self::parts_mut`], call
    /// [`Self::synchronize`] and then [`Self::load_requested_assets`].
    ///
    /// AOUSD Core §10.3.2.1–2 (references and payloads), §10.3.2.5 (variants).
    ///
    /// ```no_run
    /// # use layerstack_io::{OpenOptions, StageDocument, Storage};
    /// # use layerstack::{InMemoryStore, PopulationMask, StageOptions};
    /// # fn example(storage: impl Storage) -> Result<(), layerstack_io::IoError> {
    /// let store = InMemoryStore::default();
    /// let mask = PopulationMask { include: vec![store.path("/World/Camera")] };
    /// let options = OpenOptions {
    ///     stage: StageOptions { mask: Some(mask), ..Default::default() },
    ///     store: Some(store),
    ///     ..Default::default()
    /// };
    /// let mut doc = StageDocument::open_on_demand(storage, "shot.usda", options)?;
    /// let camera = doc.view().prim("/World/Camera");
    /// assert!(camera.is_some());
    /// doc.parts_mut().1.set_population_mask(None);
    /// doc.synchronize();
    /// let additional = doc.load_requested_assets()?;
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    ///
    /// As for [`Self::open`], for the assets actually reached.
    pub fn open_on_demand(
        storage: B,
        asset: &str,
        options: impl Into<OpenOptions>,
    ) -> Result<Self, IoError> {
        Self::open_impl(storage, asset, options.into(), true)
    }

    fn open_impl(
        mut storage: B,
        asset: &str,
        options: OpenOptions,
        on_demand: bool,
    ) -> Result<Self, IoError> {
        let arcs = ArcLoading {
            variants: options.loading.variant_arcs,
            on_demand,
        };
        let OpenOptions {
            stage: mut options,
            loading,
            store,
            session_layer,
        } = options;
        let mut store = store.unwrap_or_default();
        check_schemas(&store, &options)?;
        check_session(&options, session_layer.as_deref())?;
        join_dynamic_formats(&mut options, &loading)?;
        let import_policy = loading.import_policy;
        let mut catalog = Catalog {
            reserved: store.layer_ids().into_iter().collect(),
            ..Default::default()
        };
        let mut reader = Reader::new(
            &mut storage,
            &mut catalog,
            import_policy,
            loading.usdc,
            loading.package,
            options.schemas.clone(),
        );
        reader.arcs = arcs;
        reader.defers_payloads = excludes_payloads(&options.load_rules);
        reader.formats = loading.formats.clone();
        reader.log = ReadLog::new(loading.clock.clone());
        reader.threads = options.thread_budget();
        let root = reader.load_root(asset, &store)?;
        if let Some(session) = &session_layer {
            options.session_layer = Some(reader.load_session(session, root, &store)?);
        }
        reader.resolve_expressions(
            &mut store,
            layerstack::LayerStackIdentifier {
                root,
                session: options.session_layer,
            },
        )?;
        let start = timing::composition_start(loading.clock.as_ref());
        let stand_ins = core::mem::take(&mut reader.stand_ins);
        let mut report = reader.commit(&mut store);
        let stage = LiveStage::compose(&mut store, root, options);
        let composition = timing::composition(loading.clock.as_ref(), start, report.layers.len());
        report.compositions.push(composition);
        let mut document = Self {
            store,
            stage,
            storage,
            catalog,
            root_asset: Arc::from(asset),
            import_policy,
            usdc_options: loading.usdc,
            package_limits: loading.package,
            arcs,
            formats: loading.formats,
            clock: loading.clock,
            load_report: report,
            unavailable: Unavailable::new(),
            waiting: SortedMap::new(),
            waiting_revision: 0,
            uncomposed_reads: None,
            rereads: SortedMap::new(),
        };
        document.stand_in(stand_ins);
        let requested = document.load_requested_assets()?;
        document.load_report.merge(requested);
        Ok(document)
    }
    /// Loads the assets the stage asks for
    /// ([`layerstack::Stage::asset_requests`]), each anchored to the layer
    /// authoring the arc or sublayer, and composes again, until none is
    /// left: a newly loaded layer may author deferred arcs of its own.
    ///
    /// Opening a stage does this before it returns, so a host-owned session
    /// layer's sublayers by asset path
    /// ([`layerstack::SublayerEntry::unresolved`]) load with the stage. After
    /// an edit or a reload selects a variant whose arcs import deferred
    /// ([`VariantArcLoading::Selected`]), or adds a sublayer by asset path
    /// to any layer the stage reads, those arcs and sublayers contribute
    /// nothing until this loads their assets; nothing is read implicitly,
    /// and [`Self::apply`] calls this. A relative sublayer path of a layer
    /// with no identifier, such as an anonymous session layer, is
    /// identified with no anchor ([`Storage::identify`]). Each round
    /// composes only the prims whose arcs name the loaded assets. An asset
    /// that fails to load is recorded as missing, so composition reports it
    /// ([`layerstack::CompositionError::UnresolvedAsset`] or
    /// [`layerstack::CompositionError::UnresolvedSublayer`]), and kept in the
    /// report's [`LoadReport::asset_failures`]. Strict import returns the
    /// error instead, keeping the layers earlier rounds loaded, unless the
    /// asset was not found ([`AssetFailure::is_missing`]).
    ///
    /// An asset storage cannot supply yet ([`IoErrorKind::Unavailable`]) is
    /// neither loaded nor recorded as missing: the stage keeps asking for
    /// it, [`Self::unavailable_assets`] lists it, and a later call reads it
    /// again, so a host that supplies sources as they arrive calls this
    /// after each batch. Only the assets the stage asks for are read, never
    /// a resident layer, so this works whatever layers are dirty, where
    /// [`Self::reload`] would refuse ([`IoErrorKind::DirtyReload`]).
    ///
    /// Returns the layers loaded, with their diagnostics and failures, each
    /// read, and each composition: first the one composing what
    /// [`Self::read_requested_assets`] read since the stage last composed,
    /// if it read anything, then one after each round this reads.
    ///
    /// Spec: AOUSD Core §10.3.1 (sublayers), §10.3.2.1 (references),
    /// §10.3.2.2 (payloads), §10.3.2.5 (only the selected variant
    /// contributes). OpenUSD opens a sublayer authored on any layer of the
    /// stage's layer stacks, the session layer's included, when the stage
    /// recomposes (`PcpLayerStack::_BuildLayerStack`).
    pub fn load_requested_assets(&mut self) -> Result<LoadReport, IoError> {
        self.load_requested_assets_impl(false)
    }
    /// Loads and composes available dependencies as in
    /// [`Self::load_requested_assets`], keeping rejected dependencies as
    /// individual [`LoadReport::asset_failures`]. The import policy still
    /// decides whether each layer is accepted.
    ///
    /// Spec: AOUSD Core §10.6 (composition errors for unresolved dependencies).
    pub fn load_requested_assets_with_failures(&mut self) -> Result<LoadReport, IoError> {
        self.load_requested_assets_impl(true)
    }
    fn load_requested_assets_impl(&mut self, report_failures: bool) -> Result<LoadReport, IoError> {
        let mut report = LoadReport::default();
        // Only asked whether a request was met before, never listed.
        let mut attempted = HashSet::new();
        // What `read_requested_assets` read composes now, if nothing else
        // is read.
        if let Some(layers) = self.uncomposed_reads {
            let start = timing::composition_start(self.clock.as_ref());
            self.synchronize();
            let composition = timing::composition(self.clock.as_ref(), start, layers);
            report.compositions.push(composition);
        }
        loop {
            while let Some(read) = self.read_round(&mut attempted, report_failures)? {
                let start = timing::composition_start(self.clock.as_ref());
                self.synchronize();
                let composition =
                    timing::composition(self.clock.as_ref(), start, read.layers.len());
                report.merge(read);
                report.compositions.push(composition);
            }
            // A layer read again may name assets of its own.
            match self.read_again()? {
                Some(read) => report.merge(read),
                None => return Ok(report),
            }
        }
    }
    /// Opens `stand_ins`, the root or session layers whose format waits on
    /// assets storage cannot supply yet, empty and read-only until they
    /// are read again ([`Self::load_requested_assets`]), so that saving one
    /// cannot replace its source with nothing. One edited meanwhile keeps
    /// its edits and is not read again.
    fn stand_in(&mut self, stand_ins: Vec<(LayerId, Vec<(String, String)>)>) {
        for (id, wanted) in stand_ins {
            self.store
                .set_layer_read_only(id, Some(ReadOnlyReason::AwaitingAssets));
            self.rereads.insert(id, wanted);
        }
    }
    /// Forgets the assets the layers in `rereads` wait on that storage now
    /// supplies, or knows missing.
    fn refresh_rereads(&mut self) {
        let storage = &self.storage;
        for wanted in self.rereads.values_mut() {
            wanted.retain(|(identifier, _)| {
                matches!(
                    storage.read_encoded(identifier),
                    Err(error) if error.kind == IoErrorKind::Unavailable
                )
            });
        }
    }
    /// Reads again, as [`Self::force_reload_layers`] does, the resident
    /// layers whose formats waited on assets storage now supplies
    /// (`rereads`); `None` when none is ready. A layer edited since keeps
    /// its edits and is no longer read again. One that still waits, on
    /// assets the new read asked for, waits again.
    fn read_again(&mut self) -> Result<Option<LoadReport>, IoError> {
        self.refresh_rereads();
        let ready: Vec<LayerId> = self
            .rereads
            .iter()
            .filter(|(_, wanted)| wanted.is_empty())
            .map(|(id, _)| *id)
            .collect();
        if ready.is_empty() {
            return Ok(None);
        }
        for id in &ready {
            self.rereads.remove(id);
        }
        let ready: Vec<LayerId> = ready
            .into_iter()
            .filter(|&id| self.store.contains_layer(id) && !self.is_dirty(id))
            .collect();
        if ready.is_empty() {
            return Ok(None);
        }
        let report = self
            .prepare_force_reload_layers(&ready, ReloadPolicy::PreserveDirty)?
            .commit();
        Ok(Some(report))
    }
    /// Reads what storage now supplies of the assets
    /// [`Self::unavailable_assets`] lists, and the layers they reach that
    /// storage holds, without composing: the stage stays as it last
    /// composed until [`Self::load_requested_assets`] (or
    /// [`Self::synchronize`]) composes the layers read, once.
    ///
    /// A host that fetches sources asynchronously finds a stage's assets
    /// round by round, each round's layers naming the next round's. Where
    /// [`Self::load_requested_assets`] composes after every round, so that
    /// the stage asks for the next one, this lists what the layers read
    /// ask for themselves: [`Self::unavailable_assets`] lists, after the
    /// stage's own requests, every asset a layer read since the stage last
    /// composed names that storage cannot supply yet, the assets an open
    /// with storage holding every source reads before it composes. A host
    /// calls this after each batch it supplies, and
    /// [`Self::load_requested_assets`] once nothing is unavailable: that
    /// composes the stage once, whose own requests (an arc in a variant
    /// another layer selects) may start more rounds. The stage's
    /// composition is the one composing after every round builds, without
    /// recomposing a prim each time a round reaches further into its arcs.
    ///
    /// Reads and records failures as [`Self::load_requested_assets`] does,
    /// and returns the layers read, with their diagnostics, failures and
    /// reads ([`LoadReport::reads`]), and no composition
    /// ([`LoadReport::compositions`] is empty): the next
    /// [`Self::load_requested_assets`] reports the one composing them.
    ///
    /// # Errors
    ///
    /// A strict import's rejection of a layer read
    /// ([`ImportPolicy::Strict`]), keeping the layers read before it.
    ///
    /// Spec: AOUSD Core §10.3.1 (sublayers), §10.3.2.1 (references),
    /// §10.3.2.2 (payloads). OpenUSD has no equivalent: its resolver
    /// reads synchronously as the stage composes.
    pub fn read_requested_assets(&mut self) -> Result<LoadReport, IoError> {
        self.read_requested_assets_impl(false)
    }
    /// Reads dependencies without composing as in [`Self::read_requested_assets`],
    /// keeping rejected dependencies as individual
    /// [`LoadReport::asset_failures`]. The import policy still decides whether
    /// each layer is accepted.
    pub fn read_requested_assets_with_failures(&mut self) -> Result<LoadReport, IoError> {
        self.read_requested_assets_impl(true)
    }
    fn read_requested_assets_impl(&mut self, report_failures: bool) -> Result<LoadReport, IoError> {
        self.refresh_rereads();
        let Some(read) = self.read_round(&mut HashSet::new(), report_failures)? else {
            return Ok(LoadReport::default());
        };
        *self.uncomposed_reads.get_or_insert(0) += read.layers.len();
        Ok(read)
    }
    /// Reads, without composing, the assets the stage asks for and those
    /// the layers read since it last composed name
    /// ([`Self::unavailable_assets`]) that are not in `attempted`, adding
    /// them to it; `None` when there was none to read. An asset a layer
    /// read names that storage cannot supply yet is recorded and added to
    /// `attempted`, as the stage will ask for it once it composes.
    fn read_round(
        &mut self,
        attempted: &mut HashSet<(LayerId, String)>,
        report_failures: bool,
    ) -> Result<Option<LoadReport>, IoError> {
        // A request the store answers was read (or failed) since the stage
        // composed: it composes once the stage does, not read again.
        let store = &self.store;
        let mut requests: Vec<(LayerId, String)> = self
            .stage
            .stage()
            .asset_requests()
            .iter()
            .filter(|request| {
                matches!(
                    store.asset_availability(request.anchor, &request.asset_path),
                    layerstack::AssetAvailability::Unavailable
                )
            })
            .map(|request| (request.anchor, request.asset_path.clone()))
            .filter(|key| attempted.insert(key.clone()))
            .collect();
        self.drop_stale_waiting();
        requests.extend(
            self.waiting
                .keys()
                .filter(|key| attempted.insert((*key).clone()))
                .cloned(),
        );
        if requests.is_empty() {
            return Ok(None);
        }
        let transaction = self.catalog.begin_read(&self.store);
        let mut reader = Reader::new(
            &mut self.storage,
            transaction.catalog,
            self.import_policy,
            self.usdc_options,
            self.package_limits,
            self.stage.options().schemas.clone(),
        );
        reader.arcs = self.arcs;
        reader.defers_payloads = excludes_payloads(&self.stage.options().load_rules);
        reader.formats = self.formats.clone();
        reader.log = ReadLog::new(self.clock.clone());
        reader.muted.clone_from(&self.stage.options().muted_layers);
        // Read or failed, and no longer unavailable once the round commits:
        // a strict rejection later in the round drops what it read, which
        // must then stay unavailable.
        let mut settled = Vec::new();
        for (anchor, asset) in requests {
            let result = reader.load(
                &asset,
                Some(anchor),
                self.store.tokens(),
                self.store.paths(),
            );
            let key = (anchor, asset);
            match result {
                Ok(resolved) => {
                    reader.bind(anchor, key.1.as_str(), resolved.layer_id);
                    if let Some(layer) = resolved.layer {
                        reader.pending.push(layer);
                    }
                    settled.push(key);
                }
                // Not supplied yet: left unbound, so the stage keeps
                // asking for it and a later call reads it again.
                Err(error) if error.kind == IoErrorKind::Unavailable => {
                    let wanted = reader.take_wanted(&error, &key.1);
                    self.unavailable.insert(key, wanted);
                }
                Err(error) => {
                    settled.push(key.clone());
                    let (anchor, asset) = key;
                    let failure = AssetFailure {
                        asset_path: asset,
                        anchor: Some(anchor),
                        error,
                    };
                    // A missing dependency is a composition error, not
                    // a rejected read (AOUSD Core §10.3.2.1, §10.6).
                    if !report_failures
                        && self.import_policy == ImportPolicy::Strict
                        && failure.rejects_layer()
                    {
                        return Err(failure.error);
                    }
                    reader.bind(anchor, failure.asset_path.as_str(), LayerId::UNRESOLVED);
                    reader.failures.push(failure);
                }
            }
        }
        reader.resolve_expressions(
            &mut self.store,
            layerstack::LayerStackIdentifier {
                root: self.stage.stage().root_layer().expect("document root"),
                session: self.stage.stage().session_layer(),
            },
        )?;
        let waiting = core::mem::take(&mut reader.waiting);
        let batch = reader.finish().0;
        let report = transaction.publish(batch, &mut self.store);
        for key in &settled {
            self.unavailable.remove(key);
        }
        // Removed and added in one pass each: a stage can wait on as many
        // assets as it references.
        if !settled.is_empty() {
            let settled: HashSet<&(LayerId, String)> = settled.iter().collect();
            self.waiting.retain(|key, _| !settled.contains(key));
        }
        self.waiting_revision = self.stage.revision();
        let mut still_waiting = Vec::with_capacity(waiting.len());
        // What each asset waits on now replaces what it waited on.
        let mut wanted: HashMap<(LayerId, String), Vec<String>> = HashMap::new();
        for (anchor, asset, identifier) in waiting {
            let key = (anchor, asset);
            let identifiers = wanted.entry(key.clone()).or_default();
            if identifiers.is_empty() {
                let used_by = self
                    .store
                    .layer(anchor)
                    .map_or(AssetUse::Reference, |layer| asset_use(layer, &key.1));
                attempted.insert(key.clone());
                still_waiting.push((key, used_by));
            }
            if !identifiers.contains(&identifier) {
                identifiers.push(identifier);
            }
        }
        self.unavailable.extend(wanted);
        self.waiting.extend(still_waiting);
        Ok(Some(report))
    }
    /// Forgets the assets the layers read named once the stage composed
    /// since (`waiting_revision`): it asks for those it
    /// reaches itself, and an edit may have dropped the arcs that read
    /// them.
    fn drop_stale_waiting(&mut self) {
        if self.stage.revision() != self.waiting_revision {
            self.waiting.clear();
        }
    }
    /// Loads an explicitly requested source, anchored to a resident layer.
    /// Useful for host-selected value-clip or expression-asset requests. New
    /// bindings become visible to each client at its next synchronization.
    pub fn load_asset(
        &mut self,
        asset: &str,
        anchor: Option<LayerId>,
    ) -> Result<LoadedAsset, IoError> {
        let transaction = self.catalog.begin_read(&self.store);
        let mut reader = Reader::new(
            &mut self.storage,
            transaction.catalog,
            self.import_policy,
            self.usdc_options,
            self.package_limits,
            self.stage.options().schemas.clone(),
        );
        reader.arcs = self.arcs;
        reader.defers_payloads = excludes_payloads(&self.stage.options().load_rules);
        reader.formats = self.formats.clone();
        reader.log = ReadLog::new(self.clock.clone());
        reader.muted.clone_from(&self.stage.options().muted_layers);
        let resolved = reader.load(asset, anchor, self.store.tokens(), self.store.paths())?;
        let id = resolved.layer_id;
        if let Some(anchor) = anchor {
            reader.bind(anchor, asset, id);
        }
        if let Some(layer) = resolved.layer {
            reader.pending.push(layer);
        }
        reader.resolve_expressions(
            &mut self.store,
            layerstack::LayerStackIdentifier {
                root: self.stage.stage().root_layer().expect("document root"),
                session: self.stage.stage().session_layer(),
            },
        )?;
        let start = timing::composition_start(self.clock.as_ref());
        let batch = reader.finish().0;
        let mut report = transaction.publish(batch, &mut self.store);
        self.synchronize();
        let composition = timing::composition(self.clock.as_ref(), start, report.layers.len());
        report.compositions.push(composition);
        Ok(LoadedAsset {
            layer: id,
            loaded: report,
        })
    }
    /// Whether [`Self::open_on_demand`] controls reference and payload loads.
    pub fn is_on_demand(&self) -> bool {
        self.arcs.on_demand
    }

    /// The options supplied for loading. When [`Self::is_on_demand`] is
    /// true, composition determines arc loads regardless of `variant_arcs`.
    pub fn load_options(&self) -> LoadOptions {
        LoadOptions {
            import_policy: self.import_policy,
            usdc: self.usdc_options,
            package: self.package_limits,
            variant_arcs: self.arcs.variants,
            formats: self.formats.clone(),
            clock: self.clock.clone(),
        }
    }
    /// Cache inspection for a retained USDC layer without decoding arrays.
    /// `None` means an eager/non-USDC or unknown source. Cloned handles can inspect
    /// old snapshots after reload. Footprints exclude structural and composed data;
    /// demand-all queries retain encoded bytes plus decoded buffers.
    #[cfg(feature = "std")]
    pub fn retained_values(&self, layer: LayerId) -> Option<&usdc::RetainedValues> {
        self.catalog.retained_values.get(&layer)
    }
    /// Directory/verification work and retained backing bytes for the package
    /// containing `layer`. All its members share this snapshot and its indexes.
    /// This excludes decoded arrays, structural tables and allocator overhead.
    pub fn package_stats(&self, layer: LayerId) -> Option<PackageStats> {
        self.catalog.package_stats(layer)
    }
    /// Cumulative transport/index work and current package owner footprint.
    pub fn package_cache_stats(&self) -> PackageCacheStats {
        self.catalog.cache_stats()
    }
    /// The format that decoded or created this layer. Package roots report
    /// the encoding of the selected layer inside the package. Anonymous
    /// layers have no format. Spec: AOUSD Core §16 (file formats).
    #[must_use]
    pub fn layer_format(&self, layer: LayerId) -> Option<&str> {
        Some(match self.catalog.source(layer)?.format {
            Format::Usda => "usda",
            Format::Usdc => "usdc",
            Format::Usdz => "usdz",
            Format::Custom(index) => self.formats.get(index).name(),
        })
    }

    /// Lists the top-level archive directory for the USDZ package that
    /// contains `layer`, including textures and layers the stage has never
    /// opened. Returns `None` for a layer outside a resident package.
    /// Paths are sorted and relative to the archive. Nested archives appear
    /// as members. Spec: AOUSD Core §16.4.
    #[must_use]
    pub fn package_members(&self, layer: LayerId) -> Option<Vec<&str>> {
        let package = self.catalog.source(layer)?.package?;
        let mut members: Vec<_> = self.catalog.package_bytes(package)?.members().collect();
        members.sort_unstable();
        Some(members)
    }

    /// The member path of a package's root layer (`root.usdc`) when
    /// `layer` is a package read as a layer, whose identifier is the
    /// package's (`scene.usdz`): what a new package of it names its root.
    /// `None` for any other layer, a package member included.
    ///
    /// Spec: AOUSD Core §16 (the first layer of a package is its root).
    #[must_use]
    pub fn package_root_member(&self, layer: LayerId) -> Option<&str> {
        self.catalog.package_root(layer)
    }
    /// Authored layers and the document's shared interners.
    pub fn store(&self) -> &InMemoryStore {
        &self.store
    }
    /// Mutable authored store. After direct edits call `synchronize` on each
    /// client, and [`Self::load_requested_assets`] for the assets they ask
    /// for, such as a sublayer added by asset path.
    pub fn store_mut(&mut self) -> &mut InMemoryStore {
        &mut self.store
    }
    /// Retained primary stage.
    pub fn stage(&self) -> &LiveStage {
        &self.stage
    }
    /// The composed stage bound to the document's store: the canonical way
    /// to read it ([`layerstack::StageView`]).
    ///
    /// OpenUSD: the `UsdStage` this document opened.
    pub fn view(&self) -> layerstack::StageView<'_> {
        self.stage.view(&self.store)
    }
    /// Disjoint mutable access for atomic stage edits and explicit controls.
    ///
    /// To author a transaction, prefer [`Self::apply`]: an edit applied
    /// here with [`LiveStage::apply`] may ask for assets
    /// ([`layerstack::Applied::asset_requests`]) that contribute nothing
    /// until [`Self::load_requested_assets`] loads them.
    pub fn parts_mut(&mut self) -> (&mut InMemoryStore, &mut LiveStage) {
        (&mut self.store, &mut self.stage)
    }
    /// Host-owned transport, for inspecting writes or receiving incoming bytes.
    pub fn storage(&self) -> &B {
        &self.storage
    }
    /// Mutable transport. Changed source bytes require an explicit reload.
    pub fn storage_mut(&mut self) -> &mut B {
        &mut self.storage
    }
    /// Evidence from the initial import: what opening or creating the
    /// document read, with the failures it met then. It is not updated
    /// by later loads; [`Self::asset_status`] reports the assets the stage
    /// lacks now.
    pub fn load_report(&self) -> &LoadReport {
        &self.load_report
    }
    /// The assets the stage asks for that storage cannot supply yet
    /// ([`IoErrorKind::Unavailable`]): the list a host fetches, each once
    /// per anchor layer and authored path, in the order the stage lists
    /// its requests ([`layerstack::Stage::asset_requests`]: by anchor
    /// layer, then asset path), then, by anchor layer and asset path, those
    /// the layers read since the stage last composed name
    /// ([`Self::read_requested_assets`]), which no composed prim waits for
    /// yet ([`UnavailableAsset::prims`] is empty).
    ///
    /// A host supplies their bytes to its [`Storage`]
    /// ([`Self::storage_mut`]) under [`UnavailableAsset::identifier`], or
    /// makes it report [`IoErrorKind::NotFound`] for one it confirmed
    /// absent, then calls [`Self::load_requested_assets`], which reads them
    /// without reading resident layers again, dirty ones included. A
    /// supplied layer may ask for more, so the host repeats until this is
    /// empty. It lists what the latest [`Self::load_requested_assets`]
    /// (which opening and [`Self::apply`] call) found unavailable and the
    /// stage still asks for, so an edit that drops the arc drops it here.
    ///
    /// Meanwhile the stage composes without them: a prim whose reference
    /// or payload names one is on the stage without that arc's opinions,
    /// and a layer stack without that sublayer. Each entry lists those
    /// prims ([`UnavailableAsset::prims`]), so a host can tell which are
    /// incomplete; composition reports no error for them, and does not
    /// withhold them as it withholds a prim reading a pending layer
    /// ([`layerstack::Stage::pending_prims`]).
    ///
    /// OpenUSD has no equivalent: its resolver reads synchronously.
    #[must_use]
    pub fn unavailable_assets(&self) -> Vec<UnavailableAsset> {
        let mut assets: Vec<UnavailableAsset> = Vec::new();
        for request in self.stage.stage().asset_requests() {
            let key = (request.anchor, request.asset_path.clone());
            let Some(identifiers) = self.unavailable.get(&key) else {
                continue;
            };
            // One entry per identifier the request waits on, the prims of
            // its requests, which the stage lists together, on each.
            let first = assets.len().saturating_sub(identifiers.len());
            let mut listed = false;
            for entry in &mut assets[first..] {
                if entry.anchor == request.anchor && entry.asset_path == request.asset_path {
                    listed = true;
                    if !entry.prims.contains(&request.prim) {
                        entry.prims.push(request.prim);
                    }
                }
            }
            if listed {
                continue;
            }
            for identifier in identifiers {
                assets.push(UnavailableAsset {
                    identifier: identifier.clone(),
                    anchor: request.anchor,
                    asset_path: request.asset_path.clone(),
                    used_by: request.used_by,
                    prims: alloc::vec![request.prim],
                });
            }
        }
        let waiting = if self.stage.revision() == self.waiting_revision {
            &self.waiting
        } else {
            &SortedMap::new()
        };
        for ((anchor, asset_path), &used_by) in waiting {
            let key = (*anchor, asset_path.clone());
            let Some(identifiers) = self.unavailable.get(&key) else {
                continue;
            };
            if assets
                .iter()
                .any(|asset| asset.anchor == *anchor && asset.asset_path == *asset_path)
            {
                continue;
            }
            for identifier in identifiers {
                assets.push(UnavailableAsset {
                    identifier: identifier.clone(),
                    anchor: *anchor,
                    asset_path: asset_path.clone(),
                    used_by,
                    prims: Vec::new(),
                });
            }
        }
        for (&layer, wanted) in &self.rereads {
            for (identifier, asset_path) in wanted {
                assets.push(UnavailableAsset {
                    identifier: identifier.clone(),
                    anchor: layer,
                    asset_path: asset_path.clone(),
                    used_by: AssetUse::Dependency,
                    prims: Vec::new(),
                });
            }
        }
        assets
    }
    /// The assets the composed stage lacks now: those storage cannot
    /// supply yet ([`Self::unavailable_assets`]) and those unresolved,
    /// missing or failed to read, which composition reports
    /// ([`layerstack::CompositionError::UnresolvedAsset`] and
    /// [`layerstack::CompositionError::UnresolvedSublayer`]). Unlike
    /// [`Self::load_report`], it follows every load and edit: an asset
    /// that loads, or whose arc an edit removes, leaves it.
    ///
    /// Spec: AOUSD Core §10.6 (composition errors). OpenUSD:
    /// `UsdStage::GetCompositionErrors`, `PcpErrorInvalidAssetPath`,
    /// `PcpErrorInvalidSublayerPath`.
    #[must_use]
    pub fn asset_status(&self) -> AssetStatus {
        let mut unresolved: Vec<UnresolvedAsset> = Vec::new();
        for error in self.stage.stage().composition_errors() {
            let (anchor, asset_path, used_by) = match error {
                layerstack::CompositionError::UnresolvedAsset(error) => (
                    error.introducing_layer,
                    &error.asset_path,
                    AssetUse::of_arc(error.arc).unwrap_or(AssetUse::Reference),
                ),
                layerstack::CompositionError::UnresolvedSublayer(error) => {
                    (error.layer, &error.asset_path, AssetUse::Sublayer)
                }
                _ => continue,
            };
            if let Some(existing) = unresolved.iter_mut().find(|asset| {
                asset.anchor == anchor
                    && asset.asset_path == *asset_path
                    && asset.used_by == used_by
            }) {
                if let Some(prim) = error.prim()
                    && !existing.prims.contains(&prim)
                {
                    existing.prims.push(prim);
                }
                continue;
            }
            let failure = self.catalog.failures.get(&(anchor, asset_path.clone()));
            let rejected_path = if failure
                .and_then(|failure| failure.identifier.as_ref())
                .is_none()
            {
                self.catalog.rejected_package_path(anchor, asset_path)
            } else {
                None
            };
            let (reason, message) = if rejected_path.is_some() {
                (
                    Some(IoErrorKind::PackageEscape),
                    Some(asset_bytes::PACKAGE_ESCAPE.into()),
                )
            } else {
                (
                    failure.map(|failure| failure.kind),
                    failure.map(|failure| failure.message.clone()),
                )
            };
            unresolved.push(UnresolvedAsset {
                anchor,
                asset_path: asset_path.clone(),
                used_by,
                prims: error.prim().into_iter().collect(),
                identifier: failure
                    .and_then(|failure| failure.identifier.clone())
                    .or(rejected_path),
                reason,
                message,
            });
        }
        AssetStatus {
            unavailable: self.unavailable_assets(),
            unresolved,
        }
    }
    /// The ID of the stage's root layer, which the document opened or created.
    /// Use [`layerstack::StageView::root_layer`] on [`Self::view`] for a
    /// store-bound handle.
    #[must_use]
    pub fn root_layer_id(&self) -> LayerId {
        self.stage.stage().root_layer().expect("document root")
    }
    /// Source identifier for a layer, retained even after the document releases
    /// it. Package members use `package[member]`. See [`Self::loaded_layer_id`]
    /// for the reverse lookup among loaded layers.
    pub fn identifier(&self, layer: LayerId) -> Option<&str> {
        self.catalog.source(layer).map(|s| &*s.identifier)
    }
    /// Looks up a loaded layer by its exact [identifier](Self::identifier).
    ///
    /// This borrows the identifier and does no I/O, path resolution or ID
    /// reservation. A reserved or released layer has no loaded contents and
    /// returns `None`. Use [`Self::find_layer_named`] for a path relative to
    /// the document root or to include reserved IDs.
    #[must_use]
    pub fn loaded_layer_id(&self, identifier: &str) -> Option<LayerId> {
        let id = *self.catalog.ids.get(identifier)?;
        self.store.layer(id).map(|_| id)
    }
    /// The other assets the registered format reading `layer` asked for
    /// to build it ([`FormatSource::read_asset`]), such as the files its
    /// source includes, each path and anchor once, in the order it asked,
    /// whether storage read it or not, as of the layer's last read; empty
    /// for a layer read from its source alone, such as every USDA, USDC
    /// and USDZ layer, and for one the document did not read or released.
    ///
    /// They are part of the layer, not layers of their own: no edit
    /// reaches them and saving does not write them. A reload that selects
    /// the layer resolves each path again and reads the layer again when
    /// one resolves elsewhere, changed, went away or, not read before
    /// ([`ExternalAssetDependency::error`]), reads now ([`Self::reload`]).
    ///
    /// OpenUSD: `SdfLayer::GetExternalAssetDependencies`
    /// (`pxr/usd/sdf/layer.h`).
    #[doc(alias = "GetExternalAssetDependencies")]
    #[must_use]
    pub fn external_asset_dependencies(&self, layer: LayerId) -> &[ExternalAssetDependency] {
        self.catalog.dependencies(layer)
    }
    /// Whether a layer has changed since import, its last successful save
    /// or, for an anonymous layer never saved (one with no identifier,
    /// such as a new session layer), since it was created: a new anonymous
    /// layer is clean until its first edit. Every edit moves the layer's
    /// generation forward ([`Layer::generation`]), which starts at 0, so
    /// an edit undone leaves the layer dirty, as OpenUSD's dirtiness means
    /// changed since saved, not different from it. A layer
    /// [`Self::create`] makes the root is dirty until saved: unlike
    /// OpenUSD's `SdfLayer::CreateNew`, creating it writes nothing.
    ///
    /// OpenUSD: `SdfLayer::IsDirty` (`SdfSimpleLayerStateDelegate`); a
    /// new `SdfLayer` marks its state clean (`_MarkCurrentStateAsClean`),
    /// so `SdfLayer::CreateAnonymous` returns a clean layer.
    ///
    /// [`Layer::generation`]: layerstack::Layer::generation
    pub fn is_dirty(&self, layer: LayerId) -> bool {
        self.store
            .layer(layer)
            .is_some_and(|l| !self.catalog.is_clean(layer, l.generation()))
    }
    /// Creates an anonymous layer without colliding with imported identities.
    pub fn create_anonymous_layer(&mut self) -> Result<LayerId, IoError> {
        self.catalog.reserved.extend(self.store.layer_ids());
        let id = self.catalog.allocate()?;
        self.store.insert_layer(Layer::new(id));
        Ok(id)
    }
    /// Synchronizes direct authored changes into the primary retained stage.
    ///
    /// Once the stage composes, it asks for what the layers read since it
    /// last composed need ([`layerstack::Stage::asset_requests`]), so
    /// [`Self::unavailable_assets`] lists only its requests again.
    pub fn synchronize(&mut self) {
        self.stage.synchronize(&mut self.store);
        self.waiting.clear();
        self.uncomposed_reads = None;
    }
    /// Saves dirty used layers, excluding the primary session and its sublayers.
    /// Only resident sources participate; anonymous layers are reported separately.
    ///
    /// # Errors
    ///
    /// Returns a [`SaveError`] with per-layer failures and the partial save report
    /// if any selected layer could not be written.
    #[doc(alias = "UsdStage::Save")]
    #[doc(alias = "Save")]
    pub fn save(&mut self) -> Result<SaveReport, SaveError> {
        self.synchronize();
        let session = self.session_layers();
        let layers = self
            .stage
            .stage()
            .used_layers(true)
            .difference(&session)
            .copied()
            .collect::<Vec<_>>();
        self.save_layer_ids(&layers)
    }
    /// Saves dirty resident layers in the primary session's sublayer stack only.
    ///
    /// # Errors
    ///
    /// Returns a [`SaveError`] with per-layer failures and the partial save report
    /// if any selected layer could not be written.
    #[doc(alias = "UsdStage::SaveSessionLayers")]
    #[doc(alias = "SaveSessionLayers")]
    pub fn save_session_layers(&mut self) -> Result<SaveReport, SaveError> {
        self.synchronize();
        let layers: Vec<_> = self.session_layers().into_iter().collect();
        self.save_layer_ids(&layers)
    }
    /// Saves the explicitly selected layer handles. A handle from another
    /// store rejects the selection before any writes. Unsupported content
    /// fails before calling the backend. Each successful write advances only
    /// that layer's saved generation.
    /// Serialization may decode retained numeric values. Saving keeps their source
    /// ownership and caches; it does not rebind them to the written bytes, change
    /// authored generations or emit a scene edit. Existing snapshots remain valid.
    ///
    /// # Errors
    ///
    /// Returns a [`SaveError`] with per-layer failures and the partial save report
    /// if any selected layer could not be written.
    pub fn save_layers(&mut self, layers: &[LayerHandle]) -> Result<SaveReport, SaveError> {
        let failures: Vec<_> = layers
            .iter()
            .filter(|layer| !layer.belongs_to(&self.store))
            .map(|layer| LayerFailure {
                layer: layer.id(),
                error: foreign_layer(layer),
            })
            .collect();
        if !failures.is_empty() {
            return Err(SaveError {
                report: SaveReport::default(),
                failures,
            });
        }
        let ids: Vec<_> = layers.iter().map(LayerHandle::id).collect();
        self.save_layer_ids(&ids)
    }

    fn save_layer_ids(&mut self, layers: &[LayerId]) -> Result<SaveReport, SaveError> {
        let mut report = SaveReport::default();
        let mut failures = Vec::new();
        for id in layers.iter().copied().collect::<SortedSet<_>>() {
            if !self.store.contains_layer(id) {
                failures.push(LayerFailure {
                    layer: id,
                    error: IoError::new(IoErrorKind::MissingLayer, "selected layer is absent"),
                });
                continue;
            }
            if !self.is_dirty(id) {
                continue;
            }
            let Some(source) = self.catalog.source(id).cloned() else {
                report.anonymous.push(id);
                continue;
            };
            let result = match self.store.layer_read_only(id) {
                None => self.write_layer(id, source.format, &source.identifier),
                Some(ReadOnlyReason::PackageMember) => Err(IoError::new(
                    IoErrorKind::ReadOnly,
                    "package layers are read-only; export a localization plan instead",
                )),
                Some(ReadOnlyReason::FormatArguments) => Err(IoError::new(
                    IoErrorKind::ReadOnly,
                    "a layer read with format arguments is built from them; export a copy instead",
                )),
                Some(reason) => Err(IoError::new(
                    IoErrorKind::ReadOnly,
                    alloc::format!("the layer cannot be saved ({reason}); export a copy instead"),
                )),
            };
            match result {
                Ok(()) => {
                    self.catalog
                        .set_saved(id, self.store.layer(id).unwrap().generation());
                    // The source now holds the layer: a reload compares
                    // against the version written, as OpenUSD records the
                    // modification time `SdfLayer::Save` leaves. Without a
                    // version, nothing is recorded, and a reload reads the
                    // source to find the layer unchanged.
                    self.catalog.record_mut(id).freshness =
                        freshness::version_of(&self.storage, &source.identifier)
                            .map(Freshness::Version);
                    report.saved.push(id);
                }
                Err(error) => failures.push(LayerFailure { layer: id, error }),
            }
        }
        if failures.is_empty() {
            Ok(report)
        } else {
            Err(SaveError { report, failures })
        }
    }
    /// Exports an authored layer as USDA (`.usda`), USDC (`.usd`/`.usdc`)
    /// or a format the document registers ([`LoadOptions::formats`]), by
    /// the extension of the identifier storage gives `target`
    /// ([`Storage::identify`]). A registered format writes only if it
    /// implements [`FileFormat::write`]; otherwise the export fails with
    /// [`IoErrorKind::Unsupported`]. Writes a copy: does not rebind arcs, rename the source or mark it saved.
    ///
    /// # Errors
    ///
    /// [`IoErrorKind::ForeignLayer`] or [`IoErrorKind::MissingLayer`] for a
    /// handle outside this document's store or whose layer was released.
    /// Also returns errors from encoding or writing the layer.
    pub fn export_layer(&mut self, layer: &LayerHandle, target: &str) -> Result<(), IoError> {
        if !layer.belongs_to(&self.store) {
            return Err(foreign_layer(layer));
        }
        if layer.resolve(&self.store).is_none() {
            return Err(IoError::new(
                IoErrorKind::MissingLayer,
                "selected layer is absent",
            ));
        }
        let identifier = self
            .storage
            .identify(target, None)
            .map_err(|e| e.at(target))?;
        let format = identifier_format(&identifier, &self.formats)?;
        self.write_layer(layer.id(), format, &identifier)
    }
    /// The bytes [`Self::export_layer`] would write for `layer` to
    /// `target`, returned instead of written: USDA (`.usda`), USDC
    /// (`.usd`/`.usdc`) or a registered format, by `target`'s own
    /// extension. `target` is not identified and names nothing in storage,
    /// so the format can differ from the export's when storage identifies
    /// `target` with another extension. `layer` need not be in the store: a
    /// flattened layer ([`layerstack::Stage::flatten`]) encodes with the
    /// store's interners, as any layer whose paths and tokens they hold.
    /// Content a format cannot hold is refused, as a save refuses it.
    ///
    /// # Errors
    ///
    /// [`IoErrorKind::Unsupported`] for content the format cannot hold, a
    /// `.usdz` target (a package needs [`Self::prepare_package`]), an
    /// unknown extension or a registered format that does not write;
    /// [`IoErrorKind::Rejected`] for a layer that cannot be written as it
    /// stands (an attribute with no type, a list op mixing an explicit list
    /// with edits, ...) or a malformed `target`;
    /// [`IoErrorKind::Decode`] for a retained array that fails to decode.
    pub fn encode_layer(&self, layer: &Layer, target: &str) -> Result<Vec<u8>, IoError> {
        let format = identifier_format(target, &self.formats).map_err(|e| e.at(target))?;
        let mut bytes = Vec::new();
        self.encode(layer, format, &mut bytes)?;
        Ok(bytes)
    }
    /// Writes an explicit, already localized package plan. Asset selection and
    /// package member naming belong to the caller and existing localization API.
    pub fn export_usdz(
        &mut self,
        target: &str,
        plan: &usdz::localize::LocalizationPlan,
    ) -> Result<(), IoError> {
        let identifier = self
            .storage
            .identify(target, None)
            .map_err(|e| e.at(target))?;
        let bytes = plan
            .write_usdz(self.store.tokens(), self.store.paths())
            .map_err(localization_error)?;
        self.storage
            .write(&identifier, &bytes)
            .map_err(|e| e.at(&identifier))
    }
    /// Reloads resident used sources, excluding anonymous/session layers:
    /// reads those whose source, or an asset their format read to build
    /// them ([`Self::external_asset_dependencies`]), changed since they
    /// were read (and, under
    /// [`ReloadPolicy::DiscardDirty`], the dirty ones), and publishes only
    /// what they changed. With nothing changed it reads nothing and sends
    /// no notice. A layer that cannot be read or parsed again keeps its
    /// content, and the failure is in the report's
    /// [`LoadReport::asset_failures`], while the others reload, as
    /// `UsdStage::Reload` reloads them (and then raises the error).
    /// Equivalent to preparing and immediately committing
    /// [`Self::prepare_reload`].
    #[doc(alias = "UsdStage::Reload")]
    #[doc(alias = "Reload")]
    pub fn reload(&mut self, policy: ReloadPolicy) -> Result<LoadReport, IoError> {
        self.synchronize();
        Ok(self.prepare_reload(policy)?.commit())
    }
    /// Reloads an explicit source selection with no validation pause.
    /// Equivalent to preparing and immediately committing [`Self::prepare_reload_layers`].
    #[doc(alias = "SdfLayer::ReloadLayers")]
    pub fn reload_layers(
        &mut self,
        layers: &[LayerId],
        policy: ReloadPolicy,
    ) -> Result<LoadReport, IoError> {
        Ok(self.prepare_reload_layers(layers, policy)?.commit())
    }
    /// Reloads an explicit source selection, reading each source even when
    /// it is unchanged. Equivalent to preparing and immediately committing
    /// [`Self::prepare_force_reload_layers`].
    ///
    /// OpenUSD: `SdfLayer::Reload(force = true)`.
    pub fn force_reload_layers(
        &mut self,
        layers: &[LayerId],
        policy: ReloadPolicy,
    ) -> Result<LoadReport, IoError> {
        Ok(self.prepare_force_reload_layers(layers, policy)?.commit())
    }
    /// Writes layer `id` to `identifier` in `format`, refusing a layer the
    /// format cannot hold before the storage is asked to write. USDA text
    /// streams to the storage ([`Storage::write_streamed`]); the other
    /// formats are encoded whole and written at once.
    fn write_layer(
        &mut self,
        id: LayerId,
        format: Format,
        identifier: &str,
    ) -> Result<(), IoError> {
        let layer = self
            .store
            .layer(id)
            .ok_or_else(|| IoError::new(IoErrorKind::MissingLayer, "selected layer is absent"))?;
        let (tokens, paths) = (&self.store.tokens(), &self.store.paths());
        if format == Format::Usda {
            let document = usda::save::prepare_usda(layer, tokens, paths).map_err(save_error)?;
            return self
                .storage
                .write_streamed(identifier, &mut |sink| write_usda(&document, sink))
                .map_err(|e| e.at(identifier));
        }
        let mut bytes = Vec::new();
        self.encode(layer, format, &mut bytes)?;
        self.storage
            .write(identifier, &bytes)
            .map_err(|e| e.at(identifier))
    }
    /// Writes `layer` with the registered format `index`, handing it the
    /// source it read the layer from when that read asked for other
    /// assets ([`FormatTarget::source`]), read again from storage.
    fn write_custom(&self, index: usize, layer: &Layer) -> Result<Vec<u8>, IoError> {
        let format = self.formats.get(index);
        let (tokens, paths) = (self.store.tokens(), self.store.paths());
        let id = layer.id();
        let source = self
            .catalog
            .source(id)
            .filter(|source| source.format == Format::Custom(index))
            .filter(|_| !self.catalog.dependencies(id).is_empty());
        let Some(source) = source else {
            return format.write(&FormatTarget::new(layer, tokens, paths));
        };
        let identifier = &*source.identifier;
        let (outer, args) = format::split_args(identifier)?;
        let bytes = if format.reads_source() {
            Some(
                self.storage
                    .read_encoded(outer)
                    .map_err(|error| error.at(outer))?,
            )
        } else {
            None
        };
        let assets = format::FormatAssets::new(&self.storage, identifier);
        let source = FormatSource {
            identifier,
            layer: id,
            bytes: bytes.as_deref(),
            args: &args,
            tokens,
            paths,
            assets: &assets,
        };
        format.write(&FormatTarget {
            layer,
            tokens,
            paths,
            source: Some(&source),
        })
    }
    /// Encodes `layer` in `format` into `sink`, with the store's interners.
    fn encode(
        &self,
        layer: &Layer,
        format: Format,
        sink: &mut dyn ByteSink,
    ) -> Result<(), IoError> {
        let (tokens, paths) = (&self.store.tokens(), &self.store.paths());
        let bytes = match format {
            Format::Usda => {
                let document =
                    usda::save::prepare_usda(layer, tokens, paths).map_err(save_error)?;
                return write_usda(&document, sink);
            }
            Format::Usdc => usdc::save_usdc(layer, tokens, paths)
                .map_err(|error| caused(IoCause::UsdcWrite(error)))?,
            Format::Usdz => {
                return Err(IoError::new(
                    IoErrorKind::Unsupported,
                    "package export requires an explicit localization plan",
                ));
            }
            Format::Custom(index) => self.write_custom(index, layer)?,
        };
        sink.write_bytes(&bytes)
    }
    /// The session layer and its sublayers, to any depth: the session
    /// layer stack, which [`Self::save`] leaves and
    /// [`Self::save_session_layers`] saves. A sublayer authored by asset
    /// path ([`SublayerEntry::unresolved`], as an edit authors one) is the
    /// layer the store binds the path to, as gathering the layer stack
    /// takes it; one whose path is a variable expression is not followed.
    ///
    /// Spec: AOUSD Core §10.3.1 (sublayers). OpenUSD:
    /// `PcpLayerStack::GetSessionLayers`, which `UsdStage::Save` removes
    /// from the layers it saves (`pxr/usd/usd/stage.cpp`).
    ///
    /// [`SublayerEntry::unresolved`]: layerstack::SublayerEntry::unresolved
    #[must_use]
    pub fn session_layers(&self) -> SortedSet<LayerId> {
        // Visited through a hash set and sorted once at the end: a session
        // layer can have many sublayers.
        let mut layers = HashSet::new();
        let mut queue: Vec<_> = self.stage.stage().session_layer().into_iter().collect();
        while let Some(id) = queue.pop() {
            if !layers.insert(id) {
                continue;
            }
            if let Some(layer) = self.store.layer(id) {
                for sublayer in layer.sublayers() {
                    let bound = if sublayer.is_unresolved() {
                        sublayer
                            .asset_path
                            .as_deref()
                            .filter(|_| !sublayer.is_expression())
                            .and_then(|asset| self.store.asset_layer(id, asset))
                    } else {
                        Some(sublayer.layer)
                    };
                    queue.extend(bound.filter(|&bound| bound != LayerId::UNRESOLVED));
                }
            }
        }
        layers.into_iter().collect()
    }
}

/// Storage identities, keyed by anchor identifier and authored asset.
type Identities = HashMap<(Option<String>, String), Result<String, IoError>>;

/// The layers the asset paths an operation resolved bind to, by the layer
/// anchoring each path, then by path: the shape the store keeps them in
/// ([`InMemoryStore::insert_asset_layers`]), so committing them moves the
/// paths instead of copying them.
type Bindings = HashMap<LayerId, HashMap<Arc<str>, LayerId>>;

struct Reader<'a, B> {
    schemas: Option<Arc<layerstack::SchemaRegistry>>,
    storage: &'a mut B,
    catalog: &'a mut Catalog,
    policy: ImportPolicy,
    usdc_options: UsdcReadOptions,
    package_limits: PackageLimits,
    pending: Vec<Layer>,
    diagnostics: Vec<MemberDiagnostic>,
    bindings: Bindings,
    /// Storage identities already computed by this operation, keyed by anchor
    /// identifier and authored asset. `Storage::identify` must be stable within
    /// a document, so a scene that references one asset from many sites asks
    /// its transport once. Dropped with the operation, so later loads observe
    /// newly created or removed files.
    identities: Identities,
    failures: Vec<AssetFailure>,
    reachable_only: bool,
    /// Which references and payloads the importer leaves to composition.
    arcs: ArcLoading,
    /// Whether the layers read leave every payload for composition to ask
    /// for ([`AssetResolver::defers_payload`]): while the stage's load
    /// rules exclude any ([`excludes_payloads`]).
    defers_payloads: bool,
    /// The registered formats ([`LoadOptions::formats`]).
    formats: FileFormats,
    /// The threads the operation reads on, and walks the layers it read
    /// on afterwards ([`StageOptions::threads`]); one unless an open sets
    /// them.
    threads: Threads,
    /// The layers the document's stage mutes, which the operation does not
    /// read: an asset resolving to one it has not read binds to its id,
    /// so the arc composes muted ([`Reader::unread_muted`]).
    muted: SortedSet<LayerId>,
    /// The layers read so far, with their work and, with a clock, time.
    log: ReadLog,
    /// The assets the layers read name that storage could not supply yet
    /// ([`IoErrorKind::Unavailable`]), as `(anchor, asset path,
    /// identifier)`, in the order they were asked for.
    waiting: Vec<(LayerId, String, String)>,
    /// The layers a reload reads only if their bytes changed, with the
    /// length and digest they were read with: bytes the same are not
    /// decoded, and the layer is left as it is.
    unchanged: HashMap<LayerId, Freshness>,
    /// What the last registered-format read that storage could not
    /// supply an asset for waits on ([`Reader::take_wanted`]).
    wanted: Waits,
    /// The sources read, to release once the operation is done
    /// ([`Storage::release_source`], [`Reader::finish`]).
    releases: Vec<String>,
    /// The root or session layers opened empty, as their format waits on
    /// these assets ([`Reader::stand_in`]).
    stand_ins: Vec<(LayerId, Vec<(String, String)>)>,
}
impl<'a, B: Storage> Reader<'a, B> {
    fn new(
        storage: &'a mut B,
        catalog: &'a mut Catalog,
        policy: ImportPolicy,
        usdc_options: UsdcReadOptions,
        package_limits: PackageLimits,
        schemas: Option<Arc<layerstack::SchemaRegistry>>,
    ) -> Self {
        Self {
            schemas,
            storage,
            catalog,
            policy,
            usdc_options,
            package_limits,
            pending: Vec::new(),
            diagnostics: Vec::new(),
            bindings: Bindings::new(),
            identities: HashMap::new(),
            failures: Vec::new(),
            reachable_only: false,
            arcs: ArcLoading {
                variants: VariantArcLoading::All,
                on_demand: false,
            },
            defers_payloads: false,
            formats: FileFormats::default(),
            threads: Threads::new(1),
            muted: SortedSet::new(),
            log: ReadLog::default(),
            waiting: Vec::new(),
            unchanged: HashMap::new(),
            wanted: Waits::default(),
            releases: Vec::new(),
            stand_ins: Vec::new(),
        }
    }
    /// Reads the root layer `asset` and every layer it reaches, on the
    /// reader's threads when it has more than one, and returns its id.
    fn load_root(&mut self, asset: &str, store: &InMemoryStore) -> Result<LayerId, IoError> {
        #[cfg(feature = "std")]
        let threaded = self.load_on_threads(asset, store.tokens(), store.paths());
        #[cfg(not(feature = "std"))]
        let threaded: Option<Result<ResolvedAsset, IoError>> = None;
        let resolved = match threaded {
            Some(resolved) => resolved?,
            None => match self.load(asset, None, store.tokens(), store.paths()) {
                Err(error) if error.kind == IoErrorKind::Unavailable => self.stand_in(&error)?,
                resolved => resolved?,
            },
        };
        if let Some(layer) = resolved.layer {
            self.pending.push(layer);
        }
        Ok(resolved.layer_id)
    }
    /// The root or session layer whose read failed with `error` because
    /// its format asked for assets storage cannot supply yet, opened empty
    /// in its place, to be read again once they are supplied
    /// ([`StageDocument::unavailable_assets`]): a stage composes what it
    /// has and asks for the rest. The `error` of any other read.
    fn stand_in(&mut self, error: &IoError) -> Result<ResolvedAsset, IoError> {
        let waits = core::mem::take(&mut self.wanted);
        let Some(id) = waits.layer.filter(|_| {
            waits
                .assets
                .first()
                .map(|(identifier, _)| identifier.as_str())
                == error.identifier.as_deref()
        }) else {
            return Err(error.clone());
        };
        self.catalog.set_state(id, State::Loaded);
        self.catalog.record_mut(id).dependencies = waits.dependencies;
        self.stand_ins.push((id, waits.assets));
        let identifier = Arc::clone(&self.catalog.source(id).expect("read source").identifier);
        Ok(ResolvedAsset {
            layer_id: id,
            resolved_path: identifier,
            layer: Some(Layer::new(id)),
        })
    }
    /// The identifiers an [`IoErrorKind::Unavailable`] `error` loading
    /// `asset_path` waits on: the assets the format reading its source
    /// asked for that storage cannot supply yet, or the source itself.
    fn take_wanted(&mut self, error: &IoError, asset_path: &str) -> Vec<String> {
        let waits = core::mem::take(&mut self.wanted);
        match waits.assets.first() {
            Some((first, _)) if error.identifier.as_deref() == Some(first.as_str()) => waits
                .assets
                .into_iter()
                .map(|(identifier, _)| identifier)
                .collect(),
            _ => alloc::vec![
                error
                    .identifier
                    .clone()
                    .unwrap_or_else(|| asset_path.into())
            ],
        }
    }
    /// Reads the session layer `asset` ([`OpenOptions::session_layer`])
    /// and every layer it reaches, as the root is read, and returns its
    /// id; rejected when it is the root layer `root`.
    fn load_session(
        &mut self,
        asset: &str,
        root: LayerId,
        store: &InMemoryStore,
    ) -> Result<LayerId, IoError> {
        let session = self.load_root(asset, store)?;
        if session == root {
            return Err(
                IoError::new(IoErrorKind::Rejected, "the session layer is the root layer")
                    .at(asset),
            );
        }
        Ok(session)
    }
    /// Whether `id` is a layer the stage mutes that this document has not
    /// read: OpenUSD checks `Pcp_MutedLayers::IsLayerMuted` before it
    /// opens a sublayer (`PcpLayerStack::_BuildLayerStack`) or the target
    /// of a reference or payload (`_EvalRefOrPayloadArcs`), so a layer
    /// muted before anything read it is never read while it stays muted.
    fn unread_muted(&self, id: LayerId) -> bool {
        self.muted.contains(&id) && !self.catalog.state(id).is_some()
    }
    fn resolve_expressions(
        &mut self,
        store: &mut InMemoryStore,
        stack: layerstack::LayerStackIdentifier,
    ) -> Result<(), IoError> {
        // Only an asset path authored as an expression needs evaluating;
        // without one the walk over every layer stack finds nothing.
        // The layers just read are walked on the operation's threads.
        if !any_layer(&self.threads, &self.pending, &authors_expressions)
            && !store.layers().any(authors_expressions)
        {
            return Ok(());
        }
        // Only asked whether a request was met before, never listed.
        let mut attempted = HashSet::new();
        loop {
            let overlay = Overlay {
                store,
                layers: &self.pending,
                index: self
                    .pending
                    .iter()
                    .enumerate()
                    .map(|(at, layer)| (layer.id(), at))
                    .collect(),
                bindings: &self.bindings,
            };
            let requests = layerstack::expression_asset_paths_for_stack(&overlay, stack);
            let mut progress = false;
            for request in requests {
                let key = (request.anchor, request.asset_path.clone());
                if !attempted.insert(key) {
                    continue;
                }
                progress = true;
                match self.load(
                    &request.asset_path,
                    Some(request.anchor),
                    store.tokens(),
                    store.paths(),
                ) {
                    Ok(resolved) => {
                        self.bind(
                            request.anchor,
                            request.asset_path.as_str(),
                            resolved.layer_id,
                        );
                        if let Some(layer) = resolved.layer {
                            self.pending.push(layer);
                        }
                    }
                    // Not supplied yet: left unbound, for composition to ask
                    // for again.
                    Err(error) if error.kind == IoErrorKind::Unavailable => {}
                    Err(error) => {
                        self.bind(
                            request.anchor,
                            request.asset_path.as_str(),
                            LayerId::UNRESOLVED,
                        );
                        // An evaluated path naming no asset is a missing
                        // dependency under either policy (AOUSD Core
                        // §10.3.2.1, §10.6); composition reports it.
                        if error.kind == IoErrorKind::NotFound {
                            self.failures.push(AssetFailure {
                                asset_path: request.asset_path,
                                anchor: Some(request.anchor),
                                error,
                            });
                            continue;
                        }
                        if self.policy == ImportPolicy::Strict {
                            return Err(error);
                        }
                        self.diagnostics.push(MemberDiagnostic::new(
                            Arc::from(request.asset_path),
                            request.anchor,
                            ImportDiagnostic::UsdaEmit(usda::diagnostic::Diagnostic::error(
                                usda::Span::new(0, 0),
                                error.message,
                            )),
                        ));
                    }
                }
            }
            if !progress {
                return Ok(());
            }
        }
    }
    /// Records that `asset`, anchored to the layer `anchor`, resolved to
    /// `layer` ([`LayerId::UNRESOLVED`] when it did not).
    fn bind(&mut self, anchor: LayerId, asset: impl Into<Arc<str>>, layer: LayerId) {
        self.bindings
            .entry(anchor)
            .or_default()
            .insert(asset.into(), layer);
    }
    fn commit(self, store: &mut InMemoryStore) -> LoadReport {
        let (batch, catalog) = self.finish();
        batch.commit(store, catalog)
    }
    /// What the operation read, apart from the storage and catalog it read
    /// them with, to publish later ([`ReadBatch::commit`]).
    fn finish(self) -> (ReadBatch, &'a mut Catalog) {
        let Self {
            storage,
            catalog,
            pending,
            bindings,
            failures,
            diagnostics,
            log,
            releases,
            ..
        } = self;
        release_sources(&mut *storage, catalog, releases);
        let batch = ReadBatch {
            pending,
            bindings,
            failures,
            diagnostics,
            reads: log.into_reads(),
        };
        (batch, catalog)
    }
}
/// The layers one operation read, with their bindings and evidence, not
/// yet published to a store ([`Reader::finish`]).
#[derive(Clone, Debug, Default)]
struct ReadBatch {
    pending: Vec<Layer>,
    bindings: Bindings,
    failures: Vec<AssetFailure>,
    diagnostics: Vec<MemberDiagnostic>,
    reads: Vec<LayerRead>,
}
impl ReadBatch {
    /// The report [`Self::commit`] returns, without publishing anything.
    fn report(&self) -> LoadReport {
        let mut layers: Vec<LayerId> = self.pending.iter().map(Layer::id).collect();
        sort::sort_unstable(&mut layers);
        layers.dedup();
        LoadReport {
            layers,
            diagnostics: self.diagnostics.clone(),
            asset_failures: self.failures.clone(),
            reads: self.reads.clone(),
            compositions: Vec::new(),
        }
    }
    /// Publishes the layers read to `store`, with their bindings, and
    /// records them in `catalog` as read.
    fn commit(mut self, store: &mut InMemoryStore, catalog: &mut Catalog) -> LoadReport {
        let reservations_current = catalog.reservations_current(store);
        let clean_anchors: SortedSet<_> = self
            .bindings
            .keys()
            .copied()
            .filter(|id| {
                store
                    .layer(*id)
                    .is_some_and(|l| catalog.is_clean(*id, l.generation()))
            })
            .collect();
        // The first layer read for each id is committed; the report lists
        // them in id order.
        let mut added = HashSet::with_capacity(self.pending.len());
        let mut layers = Vec::with_capacity(self.pending.len());
        store.reserve_layers(self.pending.len());
        for mut layer in self.pending.drain(..) {
            let id = layer.id();
            if added.insert(id) {
                layers.push(id);
                // A layer new to the store arrives with the bindings of its
                // arcs: bound before the store holds it, they record no
                // change, which would look through its specs for the
                // deferred arcs naming each asset, as no stage has seen it.
                if !store.contains_layer(id)
                    && let Some(assets) = self.bindings.remove(&id)
                {
                    store.insert_asset_layers(id, assets);
                }
                // A reader records a change for each spec it inserts; no
                // stage has seen the layer before them.
                layer.forget_change_history();
                if let Some(source) = catalog.source(id) {
                    store.set_layer_identifier(id, Arc::clone(&source.identifier));
                    store.set_layer_read_only(id, source.read_only());
                }
                store.insert_layer(layer);
                if reservations_current {
                    catalog.reserve_id(id);
                }
            }
        }
        if reservations_current {
            catalog.reserved_at = Some((store.identity(), store.layer_insertions()));
        }
        // One change of each anchor for all its bindings: recording one
        // looks through the anchor's specs for the deferred arcs naming
        // the asset, so binding each alone revisits them per asset.
        for (anchor, assets) in core::mem::take(&mut self.bindings) {
            store.insert_asset_layers(anchor, assets);
        }
        sort::sort_unstable(&mut layers);
        for id in clean_anchors {
            catalog.set_saved(id, store.layer(id).unwrap().generation());
        }
        for &id in &layers {
            catalog.set_saved(id, store.layer(id).unwrap().generation());
        }
        for failure in &self.failures {
            if let Some(anchor) = failure.anchor {
                catalog.failures.insert(
                    (anchor, failure.asset_path.clone()),
                    ReadFailure {
                        identifier: failure.error.identifier.clone(),
                        kind: failure.error.kind,
                        message: failure.error.message.clone(),
                    },
                );
            }
        }
        LoadReport {
            layers,
            diagnostics: self.diagnostics,
            asset_failures: self.failures,
            reads: self.reads,
            compositions: Vec::new(),
        }
    }
}
impl<B: Storage> Reader<'_, B> {
    /// Reads the layer `id` from `data` ([`Self::read_layer`]), logging
    /// the read ([`LoadReport::reads`]).
    fn logged_read(
        &mut self,
        data: EncodedBytes,
        identifier: &str,
        id: LayerId,
        tokens: &TokenInterner,
        paths: &PathInterner,
    ) -> Result<Layer, IoError> {
        let started = self.log.begin(id, data.len());
        let record = self.catalog.record_mut(id);
        record.source_bytes = Some(data.len() as u64);
        record.released = false;
        let read = self.read_layer(data, identifier, id, tokens, paths);
        let prims = read
            .as_ref()
            .map_or(0, |layer| timing::prim_count(layer, paths));
        self.log.end(started, prims);
        read
    }
    fn read_layer(
        &mut self,
        data: EncodedBytes,
        identifier: &str,
        id: LayerId,
        tokens: &TokenInterner,
        paths: &PathInterner,
    ) -> Result<Layer, IoError> {
        let format = source_format(&self.formats, identifier, &data);
        self.catalog.source_mut(id).expect("reserved source").format = format;
        let first_diagnostic = self.diagnostics.len();
        let first_failure = self.failures.len();
        let layer = match format {
            Format::Custom(index) => {
                let formats = self.formats.clone();
                let read = read_custom(
                    formats.get(index),
                    &data,
                    identifier,
                    id,
                    tokens,
                    paths,
                    &*self.storage,
                );
                if !read.wanted.is_empty() {
                    self.wanted = Waits {
                        layer: Some(id),
                        assets: read.wanted,
                        dependencies: read.dependencies,
                    };
                    return read.layer;
                }
                let mut layer = read.layer?;
                let mut resolved = Vec::new();
                resolve_custom_sublayers(&mut layer, tokens, paths, self, &mut resolved);
                self.pending.extend(resolved);
                self.catalog.record_mut(id).dependencies = read.dependencies;
                layer
            }
            Format::Usda | Format::Usdc => {
                let schemas = self.schemas.clone();
                let usdc_options = self.usdc_options;
                let read = read_loose(
                    format,
                    &data,
                    identifier,
                    id,
                    tokens,
                    paths,
                    self,
                    schemas.as_deref(),
                    usdc_options,
                    &Threads::new(1),
                );
                self.pending.extend(read.resolved_layers);
                self.diagnostics.extend(read.diagnostics);
                #[cfg(feature = "std")]
                if let Some(values) = read.retained {
                    self.catalog.retain_values(id, values);
                }
                let layer = read.layer?;
                // Read from its source alone, whatever an earlier read of
                // the id was built from.
                self.catalog.record_mut(id).dependencies = Vec::new();
                layer
            }
            Format::Usdz => {
                if self.reachable_only {
                    debug_assert!(
                        self.catalog.undo.is_none(),
                        "reload owns a candidate catalog"
                    );
                    // A dependent archive may choose a different first member.
                    // Its old root alias must not claim the outer package ID
                    // when that former root becomes an ordinary member.
                    self.catalog
                        .ids
                        .retain(|alias, member_id| *member_id != id || &**alias == identifier);
                }
                let members: Vec<String> = self
                    .catalog
                    .sources()
                    .filter(|(member_id, s)| {
                        !self.reachable_only && *member_id != id && s.package == Some(id)
                    })
                    .filter_map(|(_, s)| package_member_path(&s.identifier))
                    .collect();
                let selected: Vec<&str> = members.iter().map(String::as_str).collect();
                let usdc_options = self.usdc_options;
                // Strict import refuses a package that breaks a USDZ
                // constraint (AOUSD Core §16.4.1); recovery reads what
                // OpenUSD reads of it and keeps each violation.
                let archive = Arc::new(if self.policy == ImportPolicy::AllowRecovery {
                    let (archive, violations) = PackageSnapshot::recover(data, self.package_limits)
                        .map_err(package_error)?;
                    self.diagnostics
                        .extend(violations.into_iter().map(|violation| {
                            MemberDiagnostic::new(
                                violation.member,
                                id,
                                ImportDiagnostic::PackageConstraint {
                                    reason: violation.reason,
                                },
                            )
                        }));
                    archive
                } else {
                    PackageSnapshot::new(data, self.package_limits).map_err(package_error)?
                });
                let selection = package_member_path(identifier);
                self.catalog.cache_work.opens += 1;
                self.catalog.cache_work.index_parses += archive.stats().index_parses;
                let result = usdz::read_usdz_snapshot(
                    &archive,
                    selection.as_deref(),
                    id,
                    tokens,
                    paths,
                    self,
                    &selected,
                    usdc_options,
                )
                .map_err(package_error)?;
                #[cfg(feature = "std")]
                for (id, values) in result.retained_values {
                    self.catalog.retain_values(id, values);
                }
                let record = self.catalog.record_mut(id);
                record.package = Some(archive);
                record.package_root = Some(result.member_paths[&id].to_string());
                for (&member_id, member) in &result.member_paths {
                    let outer = identifier
                        .split_once('[')
                        .map_or(identifier, |(outer, _)| outer);
                    let member_identifier: Arc<str> =
                        Arc::from(alloc::format!("{outer}[{member}]"));
                    self.catalog.insert_source(
                        member_id,
                        Source {
                            identifier: Arc::clone(&member_identifier),
                            format: result.member_formats[&member_id],
                            package: Some(id),
                        },
                    );
                    if member_id != id || !self.catalog.ids.contains_key(&*member_identifier) {
                        self.catalog.identify_layer(member_identifier, member_id);
                    }
                    self.catalog.set_state(member_id, State::Loaded);
                }
                // The package root is resolved by its outer identifier too.
                self.catalog
                    .source_mut(id)
                    .expect("package root")
                    .identifier = identifier.into();
                let root_member =
                    String::from(self.catalog.package_root(id).expect("package root"));
                let outer = identifier
                    .split_once('[')
                    .map_or(identifier, |(outer, _)| outer);
                let alias = alloc::format!("{outer}[{root_member}]");
                if self
                    .catalog
                    .ids
                    .get(alias.as_str())
                    .is_some_and(|alias_id| *alias_id != id)
                {
                    // The outer package and an explicitly resident member are
                    // distinct Sdf layers even when that member becomes first.
                    let resolved = self.load_package_asset(
                        &alloc::format!(
                            "./{}",
                            root_member.rsplit('/').next().expect("package root member")
                        ),
                        id,
                        id,
                        tokens,
                        paths,
                    )?;
                    if let Some(layer) = resolved.layer {
                        self.pending.push(layer);
                    }
                }
                self.pending.extend(result.resolved_layers);
                for diagnostic in &result.diagnostics {
                    let ImportDiagnostic::AssetResolve {
                        asset_path,
                        error: AssetResolveError::NotFound,
                    } = &diagnostic.diagnostic
                    else {
                        continue;
                    };
                    let Some(member) = PackagePath::anchor_member(asset_path, &diagnostic.member)
                    else {
                        continue;
                    };
                    let missing = alloc::format!("{outer}[{member}]");
                    self.failures.push(AssetFailure {
                        asset_path: asset_path.to_string(),
                        anchor: Some(diagnostic.layer),
                        error: IoError::new(IoErrorKind::NotFound, "no such package member")
                            .at(&missing),
                    });
                }
                self.diagnostics.extend(result.diagnostics);
                result.layer
            }
        };
        // A dependency that is not found leaves its arc to composition to
        // report (AOUSD Core §10.3.1, §10.3.2.1, §10.6); strict import
        // rejects only content that is malformed or unrepresented.
        if self.policy == ImportPolicy::Strict
            && let Some(failure) = strict_failure(&self.failures[first_failure..])
        {
            return Err(failure.error.clone());
        }
        if self.policy == ImportPolicy::Strict
            && self.diagnostics[first_diagnostic..]
                .iter()
                .any(strict_rejects)
        {
            return Err(strict_rejection(
                identifier,
                &self.diagnostics[first_diagnostic..],
            ));
        }
        Ok(layer)
    }
}
/// What reading one USDA, USDC or registered-format layer found: the
/// layer, or the error rejecting it, with its diagnostics and the layers
/// its arcs resolved to (a rejected text layer keeps both, a rejected
/// binary layer neither).
struct LooseRead {
    layer: Result<Layer, IoError>,
    resolved_layers: Vec<Layer>,
    diagnostics: Vec<MemberDiagnostic>,
    #[cfg(feature = "std")]
    retained: Option<usdc::RetainedValues>,
    /// The other assets a registered format read to build the layer, for
    /// a read on threads to record ([`Reader::load_on_threads`]).
    #[cfg(feature = "std")]
    dependencies: Vec<ExternalAssetDependency>,
}

/// Reads the USDA or USDC layer `data`, `identifier` read as `id`,
/// resolving its arcs through `resolver`, a USDC layer on the calling
/// thread and the threads `threads` spares.
#[expect(
    clippy::too_many_arguments,
    reason = "one reader's inputs, passed through"
)]
fn read_loose(
    format: Format,
    data: &EncodedBytes,
    identifier: &str,
    id: LayerId,
    tokens: &TokenInterner,
    paths: &PathInterner,
    resolver: &mut dyn AssetResolver,
    schemas: Option<&layerstack::SchemaRegistry>,
    usdc_options: UsdcReadOptions,
    threads: &Threads,
) -> LooseRead {
    let mut read = LooseRead {
        layer: Err(IoError::new(IoErrorKind::Rejected, "unread layer")),
        resolved_layers: Vec::new(),
        diagnostics: Vec::new(),
        #[cfg(feature = "std")]
        retained: None,
        #[cfg(feature = "std")]
        dependencies: Vec::new(),
    };
    let member = |diagnostic| MemberDiagnostic::new(Arc::from(identifier), id, diagnostic);
    if format == Format::Usda {
        // OpenUSD 26.11 refuses a `.usda` asset that begins with a byte
        // order mark before parsing it, naming the mark
        // (`SdfUsdaFileFormat::_ReadFromAsset`, `pxr/usd/sdf/usdaFileFormat.cpp`).
        // Spec: AOUSD Core §16.2 (USDA is UTF-8).
        if usda::too_large(data.len()) {
            read.layer = Err(read_error(identifier, usda::too_large_error(data.len())));
            return read;
        }
        if let Some(mark) = usda::ByteOrderMark::find(data) {
            read.layer = Err(read_error(identifier, LayerReadError::ByteOrderMark(mark)));
            return read;
        }
        let source = match core::str::from_utf8(data) {
            Ok(source) => source,
            Err(e) => {
                read.layer = Err(read_error(identifier, LayerReadError::InvalidUtf8(e)));
                return read;
            }
        };
        let result = if let Some(registry) = schemas {
            usda::read_usda_with_registry(source, id, tokens, paths, resolver, registry)
        } else {
            usda::read_usda(source, id, tokens, paths, resolver)
        };
        read.resolved_layers = result.emitted.resolved_layers;
        read.diagnostics = result
            .parse_diagnostics
            .into_iter()
            .map(ImportDiagnostic::UsdaParse)
            .chain(
                result
                    .lower_diagnostics
                    .into_iter()
                    .map(ImportDiagnostic::UsdaLower),
            )
            .chain(
                result
                    .emitted
                    .diagnostics
                    .into_iter()
                    .map(ImportDiagnostic::UsdaEmit),
            )
            .map(member)
            .collect();
        read.layer = if result.emitted.rejected {
            // Named and explained as a strict import's rejection is: OpenUSD
            // refuses the layer whatever the policy, and why is in its
            // error diagnostics.
            let mut error = IoError::new(IoErrorKind::Rejected, "USDA reader rejected the layer")
                .at(identifier);
            error.diagnostics = read
                .diagnostics
                .iter()
                .filter(|d| d.diagnostic.is_error())
                .cloned()
                .collect();
            Err(error)
        } else {
            Ok(result.emitted.layer)
        };
        return read;
    }
    let mut budget = usdc_options.budget(data.len());
    let rejected = |e| read_error(identifier, LayerReadError::Usdc(e));
    #[cfg(feature = "std")]
    let result = match usdc_options.arrays {
        UsdcArrayLoading::Retained => {
            usdc::read_usdc_lazy_within(data.clone(), id, tokens, paths, resolver, budget, threads)
                .map(|result| {
                    read.retained = Some(result.values);
                    result.assembled
                })
        }
        UsdcArrayLoading::Eager => {
            usdc::read_usdc_within(data, id, tokens, paths, resolver, &mut budget, threads)
        }
    };
    #[cfg(not(feature = "std"))]
    let result = usdc::read_usdc_within(data, id, tokens, paths, resolver, &mut budget, threads);
    match result {
        Ok(result) => {
            read.resolved_layers = result.resolved_layers;
            read.diagnostics = result
                .diagnostics
                .into_iter()
                .map(|d| member(ImportDiagnostic::UsdcAssemble(d)))
                .collect();
            read.layer = Ok(result.layer);
        }
        Err(e) => read.layer = Err(rejected(e)),
    }
    read
}

impl<B: Storage> Reader<'_, B> {
    fn identify(&mut self, asset: &str, anchor: Option<String>) -> Result<String, IoError> {
        let storage = &*self.storage;
        self.identities
            .entry((anchor, String::from(asset)))
            .or_insert_with_key(|(anchor, asset)| {
                storage
                    .identify(asset, anchor.as_deref())
                    .map_err(|e| e.at(asset))
            })
            .clone()
    }
    fn load(
        &mut self,
        asset: &str,
        anchor: Option<LayerId>,
        tokens: &TokenInterner,
        paths: &PathInterner,
    ) -> Result<ResolvedAsset, IoError> {
        if let Some(anchor) = anchor
            && let Some(package) = self.catalog.source(anchor).and_then(|s| s.package)
            && self.catalog.state(package) == Some(State::Loaded)
        {
            return self.load_package_asset(asset, anchor, package, tokens, paths);
        }
        self.load_external(asset, anchor, tokens, paths)
    }
    fn load_package_asset(
        &mut self,
        asset: &str,
        anchor: LayerId,
        package: LayerId,
        tokens: &TokenInterner,
        paths: &PathInterner,
    ) -> Result<ResolvedAsset, IoError> {
        if asset.starts_with('/') || asset.contains(':') {
            return self.load_external(asset, Some(package), tokens, paths);
        }
        let archive = self
            .catalog
            .package_bytes(package)
            .expect("package bytes")
            .clone();
        let Some(member) = self
            .catalog
            .package_member(&archive, asset, anchor, package)?
        else {
            return if asset_bytes::package_relative(asset) {
                Err(IoError::new(
                    IoErrorKind::NotFound,
                    alloc::format!("missing package-relative asset {asset}"),
                ))
            } else {
                self.load_external(asset, Some(package), tokens, paths)
            };
        };
        self.load_package_member(&member, package, tokens, paths)
    }
    fn load_package_member(
        &mut self,
        member: &str,
        package: LayerId,
        tokens: &TokenInterner,
        paths: &PathInterner,
    ) -> Result<ResolvedAsset, IoError> {
        self.catalog.cache_work.index_hits += 1;
        let archive = self
            .catalog
            .package_bytes(package)
            .expect("package bytes")
            .clone();
        let selected = archive.layer(member).map_err(package_error)?;
        let member = selected.path;
        let data = selected.bytes;
        let id = self
            .allocate_package_layer_id(package, &member)
            .ok_or_else(|| {
                IoError::new(
                    IoErrorKind::IdentityExhausted,
                    "package member identity unavailable",
                )
            })?;
        let identifier: Arc<str> = Arc::from(alloc::format!(
            "{}[{member}]",
            self.catalog.package_identifier(package)
        ));
        if self.catalog.state(id).is_some() || self.unread_muted(id) {
            return Ok(ResolvedAsset {
                layer_id: id,
                resolved_path: identifier,
                layer: None,
            });
        }
        self.catalog.insert_source(
            id,
            Source {
                identifier: Arc::clone(&identifier),
                format: identifier_format(&member, &FileFormats::default())?,
                package: Some(package),
            },
        );
        self.catalog.set_state(id, State::Loading);
        match self.logged_read(data, &identifier, id, tokens, paths) {
            Ok(layer) => {
                self.catalog.set_state(id, State::Loaded);
                Ok(ResolvedAsset {
                    layer_id: id,
                    resolved_path: identifier,
                    layer: Some(layer),
                })
            }
            Err(error) => {
                self.catalog.clear_state(id);
                Err(error.at(&identifier))
            }
        }
    }
    fn load_external(
        &mut self,
        asset: &str,
        anchor: Option<LayerId>,
        tokens: &TokenInterner,
        paths: &PathInterner,
    ) -> Result<ResolvedAsset, IoError> {
        let anchor_identifier = anchor.and_then(|id| self.catalog.source(id)).map(|s| {
            let identifier = FormatArgs::strip(&s.identifier);
            String::from(
                identifier
                    .split_once('[')
                    .map_or(identifier, |(outer, _)| outer),
            )
        });
        let authored = asset;
        let (asset, args) = format::split_args(asset)?;
        let path = PackagePath::parse(asset, 32)
            .map_err(|reason| IoError::new(IoErrorKind::Rejected, reason))?;
        let outer = self.identify(path.outer(), anchor_identifier)?;
        let identifier: Arc<str> = Arc::from(source_identifier(&self.formats, &path, &outer, args));
        if let Some((first, rest)) = path.members().split_first()
            && let Some(&package) = self.catalog.ids.get(outer.as_str())
            && self.catalog.state(package) == Some(State::Loaded)
            && self.catalog.package_bytes(package).is_some()
        {
            return self.load_package_member(
                &PackagePath::join(first, rest),
                package,
                tokens,
                paths,
            );
        }
        let id = if let Some(&id) = self.catalog.ids.get(&*identifier) {
            id
        } else {
            let id = self.catalog.allocate_for(&identifier)?;
            self.catalog.identify_layer(Arc::clone(&identifier), id);
            self.catalog.insert_source(
                id,
                Source {
                    identifier: Arc::clone(&identifier),
                    format: Format::Usda,
                    package: None,
                },
            );
            id
        };
        if self.catalog.state(id).is_some() || self.unread_muted(id) {
            return Ok(ResolvedAsset {
                layer_id: id,
                resolved_path: identifier,
                layer: None,
            });
        }
        let reads_source = self
            .formats
            .for_identifier(&identifier)
            .is_none_or(FileFormat::reads_source);
        // The version before the bytes: a change between the two reads
        // again at the next reload rather than going unseen.
        let version = reads_source
            .then(|| freshness::version_of(&*self.storage, &outer))
            .flatten();
        let bytes = if reads_source {
            self.storage.read_encoded(&outer).map_err(|error| {
                // A delete has no surviving arc for composition to request.
                // Remember its anchored identity, so a later read from a
                // different layer binds both opinions (AOUSD Core §9.4,
                // §10.3.2 and §12.4). Never match by spelling alone.
                if error.kind == IoErrorKind::Unavailable
                    && let Some(anchor) = anchor
                    && self.catalog.state(anchor) == Some(State::Loading)
                {
                    self.catalog
                        .record_mut(id)
                        .deferred_paths
                        .insert((anchor, Arc::from(authored)));
                }
                error.at(&outer)
            })?
        } else {
            EncodedBytes::from(Vec::new())
        };
        let fresh = reads_source.then(|| Freshness::of(version, &bytes));
        if fresh.is_some() && fresh.as_ref() == self.unchanged.get(&id) {
            self.catalog.set_state(id, State::Loaded);
            self.releases.push(outer);
            return Ok(ResolvedAsset {
                layer_id: id,
                resolved_path: identifier,
                layer: None,
            });
        }
        self.catalog.record_mut(id).freshness = fresh;
        self.catalog.set_state(id, State::Loading);
        match self.logged_read(bytes, &identifier, id, tokens, paths) {
            Ok(layer) => {
                self.catalog.set_state(id, State::Loaded);
                for (anchor, asset) in
                    core::mem::take(&mut self.catalog.record_mut(id).deferred_paths)
                {
                    self.bind(anchor, asset, id);
                }
                // The read dropped its view of the bytes; the layer (or
                // its package) holds any it keeps.
                if reads_source {
                    self.releases.push(outer);
                }
                Ok(ResolvedAsset {
                    layer_id: id,
                    resolved_path: identifier,
                    layer: Some(layer),
                })
            }
            Err(error) => {
                self.catalog.clear_state(id);
                Err(error.at(&identifier))
            }
        }
    }
}
impl<B: Storage> AssetResolver for Reader<'_, B> {
    fn resolve(
        &mut self,
        asset: &str,
        anchor: Option<LayerId>,
        tokens: &TokenInterner,
        paths: &PathInterner,
    ) -> Result<ResolvedAsset, AssetResolveError> {
        let result = self.load(asset, anchor, tokens, paths);
        // An asset naming a muted layer not read is bound to its id with
        // its arc left deferred, so the binding, which unmuting forgets
        // ([`StageDocument::mute_and_unmute_layers`]), decides where it
        // composes.
        if let (Ok(resolved), Some(anchor)) = (&result, anchor)
            && resolved.layer.is_none()
            && self.unread_muted(resolved.layer_id)
        {
            let id = resolved.layer_id;
            self.bind(anchor, asset, id);
            return Err(AssetResolveError::Unavailable);
        }
        // An asset storage cannot supply yet is neither loaded nor missing:
        // it stays unbound, and its arc deferred, so composition asks for
        // it again.
        if let Err(error) = &result
            && error.kind == IoErrorKind::Unavailable
        {
            let wanted = self.take_wanted(error, asset);
            if let Some(anchor) = anchor {
                for identifier in wanted {
                    self.waiting.push((anchor, asset.into(), identifier));
                }
            }
            return Err(AssetResolveError::Unavailable);
        }
        if let Err(error) = &result {
            self.failures.push(AssetFailure {
                asset_path: asset.into(),
                anchor,
                error: error.clone(),
            });
        }
        if let Some(anchor) = anchor {
            let bound = result
                .as_ref()
                .map(|r| r.layer_id)
                .unwrap_or(LayerId::UNRESOLVED);
            self.bind(anchor, asset, bound);
        }
        result.map_err(asset_error)
    }
    fn resolved_path(&self, id: LayerId) -> Option<&str> {
        self.catalog.source(id).map(|s| &*s.identifier)
    }
    fn defers_references_and_payloads(&self) -> bool {
        self.arcs.on_demand
    }
    fn defers_variant_arcs(&self) -> bool {
        !self.arcs.on_demand && self.arcs.variants == VariantArcLoading::Selected
    }
    fn defers_payload(&self, asset_path: &str) -> bool {
        self.defers_payloads || self.formats.is_dynamic(asset_path)
    }
    fn allocate_layer_id(&mut self) -> Option<LayerId> {
        self.catalog.allocate().ok()
    }
    fn existing_package_layer_id(&self, package: LayerId, member: &str) -> Option<LayerId> {
        let identifier = alloc::format!("{}[{member}]", self.catalog.package_identifier(package));
        self.catalog.ids.get(identifier.as_str()).copied()
    }
    fn allocate_package_layer_id(&mut self, package: LayerId, member: &str) -> Option<LayerId> {
        let identifier = alloc::format!("{}[{member}]", self.catalog.package_identifier(package));
        if let Some(&id) = self.catalog.ids.get(identifier.as_str()) {
            return Some(id);
        }
        let id = self.catalog.allocate_for(&identifier).ok()?;
        self.catalog.identify_layer(Arc::from(identifier), id);
        Some(id)
    }
}
/// The error a strict import returns for `identifier`, whose reading
/// reported `diagnostics`: it keeps those that rejected it
/// ([`strict_rejects`]).
fn strict_rejection(identifier: &str, diagnostics: &[MemberDiagnostic]) -> IoError {
    let mut error = IoError::new(
        IoErrorKind::Rejected,
        "strict import rejected malformed or unrepresented content",
    )
    .at(identifier);
    error.diagnostics = diagnostics
        .iter()
        .filter(|d| strict_rejects(d))
        .cloned()
        .collect();
    error
}
fn localization_error(error: usdz::localize::LocalizationError) -> IoError {
    caused(IoCause::Localization(error))
}
/// Streams the prepared USDA text into `sink`; a failed write fails with
/// the sink's error.
fn write_usda(
    document: &usda::save::PreparedUsda<'_>,
    sink: &mut dyn ByteSink,
) -> Result<(), IoError> {
    let mut text = TextSink { sink, error: None };
    document.write_to(&mut text).map_err(|error| {
        text.error
            .take()
            .unwrap_or_else(|| save_error(usda::save::LayerSaveError::Document(error)))
    })
}
fn save_error(error: usda::save::LayerSaveError) -> IoError {
    caused(IoCause::Save(error))
}
/// A failed read, save or export, keeping `cause` and taking its kind
/// from it ([`IoCause`]).
fn caused(cause: IoCause) -> IoError {
    let message = cause.message();
    caused_with(cause, message)
}
/// [`caused`], with `message` in place of the cause's own.
fn caused_with(cause: IoCause, message: String) -> IoError {
    let kind = cause.kind();
    IoError {
        cause: Some(Arc::new(cause)),
        ..IoError::new(kind, message)
    }
}
/// The kind of a save error ([`IoCause`]).
fn save_kind(error: &usda::save::LayerSaveError) -> IoErrorKind {
    use usda::save::LayerSaveError;
    match error {
        LayerSaveError::ArrayRead { .. } => IoErrorKind::Decode,
        LayerSaveError::Unsupported { .. } => IoErrorKind::Unsupported,
        LayerSaveError::Document(error) => write_kind(error),
        LayerSaveError::Sink => IoErrorKind::Storage,
        _ => IoErrorKind::Rejected,
    }
}
/// The kind of a USDA writer error ([`IoCause`]): `Unsupported` for valid
/// content USDA has no spelling for, `Rejected` for the rest.
fn write_kind(error: &usda::writer::WriteError) -> IoErrorKind {
    use usda::writer::WriteError;
    match error {
        WriteError::DictionaryListOp { .. }
        | WriteError::KnotCurveType { .. }
        | WriteError::EmptyVariantSet { .. }
        | WriteError::EmptyExplicitVariantSets { .. }
        | WriteError::StaleAutoEaseTangent { .. } => IoErrorKind::Unsupported,
        WriteError::Sink => IoErrorKind::Storage,
        _ => IoErrorKind::Rejected,
    }
}
/// The kind of a USDC writer error ([`IoCause`]): `Unsupported` for valid
/// content the crate format or this writer does not store, `Rejected` for
/// the rest.
fn usdc_write_kind(error: &usdc::UsdcWriteError) -> IoErrorKind {
    use usdc::UsdcWriteError;
    match error {
        UsdcWriteError::Save(error) => save_kind(error),
        UsdcWriteError::Document(error) => write_kind(error),
        UsdcWriteError::UnsupportedSpecForm { .. }
        | UsdcWriteError::UnencodedField { .. }
        | UsdcWriteError::TooLarge => IoErrorKind::Unsupported,
        _ => IoErrorKind::Rejected,
    }
}
/// The kind of a localization error ([`IoCause`]).
fn localization_kind(error: &usdz::localize::LocalizationError) -> IoErrorKind {
    use usdz::{UsdzWriteError, localize::LocalizationError};
    match error {
        LocalizationError::MissingLayer { .. } => IoErrorKind::MissingLayer,
        LocalizationError::UnsupportedLayerFormat { .. }
        | LocalizationError::Package(
            UsdzWriteError::UnsupportedMemberType { .. }
            | UsdzWriteError::PathTooLong { .. }
            | UsdzWriteError::TooLarge,
        ) => IoErrorKind::Unsupported,
        LocalizationError::Usda(error) => save_kind(error),
        LocalizationError::Usdc(error) => usdc_write_kind(error),
        _ => IoErrorKind::Rejected,
    }
}
/// The kind of a layer read error ([`IoCause`]).
fn read_kind(error: &LayerReadError) -> IoErrorKind {
    use usdc::UsdcError;
    match error {
        LayerReadError::Usdc(UsdcError::DecodeBudgetExceeded { .. }) => IoErrorKind::LimitExceeded,
        LayerReadError::Usdc(
            UsdcError::UnsupportedVersion { .. } | UsdcError::UnsupportedFeature { .. },
        )
        | LayerReadError::UnsupportedFormat
        | LayerReadError::UsdaTooLarge { .. } => IoErrorKind::Unsupported,
        _ => IoErrorKind::Rejected,
    }
}
/// The kind of a package read error ([`IoCause`]).
fn package_kind(error: &usdz::UsdzError) -> IoErrorKind {
    use usdz::UsdzError;
    match error {
        UsdzError::LimitExceeded { .. } => IoErrorKind::LimitExceeded,
        UsdzError::MissingMember { .. } => IoErrorKind::NotFound,
        UsdzError::LayerRead { cause, .. } => read_kind(cause),
        UsdzError::LayerIdUnavailable { .. } => IoErrorKind::IdentityExhausted,
        _ => IoErrorKind::Rejected,
    }
}
/// A loose layer's read failure for `identifier`.
fn read_error(identifier: &str, error: LayerReadError) -> IoError {
    // OpenUSD names the layer before a byte order mark's reason
    // (`SdfUsdaFileFormat::_ReadFromAsset`, `pxr/usd/sdf/usdaFileFormat.cpp`).
    let message = match &error {
        LayerReadError::ByteOrderMark(mark) => {
            alloc::format!("<{identifier}> is not a valid usda layer: {mark}")
        }
        error => error.to_string(),
    };
    caused_with(IoCause::Read(error), message)
}
/// A package read failure.
fn package_error(error: usdz::UsdzError) -> IoError {
    caused(IoCause::Package(error))
}
/// How `layer` uses `asset`, an asset path it authors: as a sublayer, a
/// payload (on any prim spec or variant branch), or else a reference.
fn asset_use(layer: &Layer, asset: &str) -> AssetUse {
    if layer
        .sublayers()
        .iter()
        .any(|entry| entry.asset_path.as_deref() == Some(asset))
    {
        return AssetUse::Sublayer;
    }
    let names = |op: &layerstack::ListOp<layerstack::Reference>| {
        op.explicit
            .iter()
            .chain([&op.prepend, &op.append, &op.add, &op.delete, &op.reorder])
            .flatten()
            .any(|arc| arc.asset_path() == Some(asset))
    };
    let spec_names = |spec: &layerstack::PrimSpec| {
        names(&spec.payloads)
            || spec
                .variant_branches()
                .any(|branch| names(&branch.spec.payloads))
    };
    let payload = layer.prims().iter().any(|(_, spec)| spec_names(spec))
        || layer.variant_prims().values().flatten().any(spec_names);
    if payload {
        AssetUse::Payload
    } else {
        AssetUse::Reference
    }
}
fn asset_error(error: IoError) -> AssetResolveError {
    resolve_error(error.kind, &error.message)
}
/// The resolve error of a failure of `kind`, described by `message`.
fn resolve_error(kind: IoErrorKind, message: &str) -> AssetResolveError {
    match kind {
        IoErrorKind::NotFound => AssetResolveError::NotFound,
        IoErrorKind::Unavailable => AssetResolveError::Unavailable,
        IoErrorKind::Rejected | IoErrorKind::PackageEscape | IoErrorKind::Decode => {
            AssetResolveError::Rejected(Arc::from(message))
        }
        IoErrorKind::Unsupported => AssetResolveError::Unsupported(Arc::from(message)),
        IoErrorKind::LimitExceeded => AssetResolveError::LimitExceeded(Arc::from(message)),
        _ => AssetResolveError::Failed(Arc::from(message)),
    }
}
/// The resolve error of a package read failure.
fn package_resolve_error(error: &usdz::UsdzError) -> AssetResolveError {
    resolve_error(package_kind(error), &error.to_string())
}
fn identifier_format(identifier: &str, formats: &FileFormats) -> Result<Format, IoError> {
    if let Some(index) = formats.index_for(identifier) {
        return Ok(Format::Custom(index));
    }
    let path = PackagePath::parse(identifier, 32)
        .map_err(|reason| IoError::new(IoErrorKind::Rejected, reason))?;
    match path.leaf().rsplit('.').next() {
        Some("usda") => Ok(Format::Usda),
        Some("usd" | "usdc") => Ok(Format::Usdc),
        Some("usdz") => Ok(Format::Usdz),
        _ => Err(IoError::new(
            IoErrorKind::Unsupported,
            "target requires .usda, .usd, .usdc or .usdz extension, or a registered format's",
        )),
    }
}

/// The format of the source `identifier` with the bytes `data`: a
/// registered format by extension, else a built-in one by its bytes.
fn source_format(formats: &FileFormats, identifier: &str, data: &[u8]) -> Format {
    if let Some(index) = formats.index_for(identifier) {
        Format::Custom(index)
    } else if data.starts_with(b"PXR-USDC") {
        Format::Usdc
    } else if data.starts_with(b"PK\x03\x04") {
        Format::Usdz
    } else {
        Format::Usda
    }
}

/// The canonical identifier of the source named by `asset` once its path
/// without arguments identifies as `outer`: that identity, followed by the
/// arguments naming a distinct layer ([`format::canonical_args`]).
fn source_identifier(
    formats: &FileFormats,
    path: &PackagePath,
    outer: &str,
    args: FormatArgs,
) -> String {
    let base = path.with_outer(outer);
    let format = formats.for_identifier(&base);
    format::canonical_args(args, format).identifier(&base)
}

/// Releases the sources an operation read ([`Storage::release_source`]),
/// once it is done, so that a source one read takes as a layer stays for
/// another that takes it as an asset its format reads. Keeps the assets a
/// resident layer's format read, and that layer's source, which a change
/// to one of them reads again; in a host releasing sources after reading
/// them, a dependency or such a source the host supplied stays until the
/// layer is released.
fn release_sources<B: Storage>(storage: &mut B, catalog: &Catalog, releases: Vec<String>) {
    if releases.is_empty() {
        return;
    }
    let mut kept: HashSet<&str> = HashSet::new();
    for (id, record) in &catalog.layers {
        if record.dependencies.is_empty() {
            continue;
        }
        if let Some(source) = catalog.source(*id) {
            kept.insert(FormatArgs::strip(&source.identifier));
        }
        kept.extend(
            record
                .dependencies
                .iter()
                .filter_map(|dependency| dependency.identifier.as_deref()),
        );
    }
    for identifier in &releases {
        if !kept.contains(identifier.as_str()) {
            storage.release_source(identifier);
        }
    }
}
/// What a registered-format read of a layer waits on: the assets storage
/// could not supply yet, as `(identifier, asset path)`, and what it asked
/// for besides.
#[derive(Debug, Default)]
struct Waits {
    layer: Option<LayerId>,
    assets: Vec<(String, String)>,
    dependencies: Vec<ExternalAssetDependency>,
}
/// What a registered format built: the layer, or the error rejecting it,
/// and the other assets it read.
struct CustomRead {
    layer: Result<Layer, IoError>,
    dependencies: Vec<ExternalAssetDependency>,
    /// The assets storage could not supply yet, as `(identifier, asset
    /// path)`; when any, `layer` is the [`IoErrorKind::Unavailable`] error
    /// of the first.
    wanted: Vec<(String, String)>,
}

/// Builds the layer `identifier` names with the registered `format`,
/// reading the other assets it asks for from `storage`
/// ([`FormatSource::read_asset`]). The sublayers it authors by asset path
/// are left for [`resolve_custom_sublayers`].
fn read_custom(
    format: &dyn FileFormat,
    data: &EncodedBytes,
    identifier: &str,
    id: LayerId,
    tokens: &TokenInterner,
    paths: &PathInterner,
    storage: &dyn Storage,
) -> CustomRead {
    let args = match format::split_args(identifier) {
        Ok((_, args)) => args,
        Err(error) => {
            return CustomRead {
                layer: Err(error),
                dependencies: Vec::new(),
                wanted: Vec::new(),
            };
        }
    };
    let assets = format::FormatAssets::new(storage, identifier);
    let source = FormatSource {
        identifier,
        layer: id,
        bytes: format.reads_source().then_some(&**data),
        args: &args,
        tokens,
        paths,
        assets: &assets,
    };
    let layer = format.read(&source).and_then(|layer| {
        if layer.id() == id {
            Ok(layer)
        } else {
            Err(source.rejected(alloc::format!(
                "the {} format built layer {}, not layer {}",
                format.name(),
                layer.id().0,
                id.0
            )))
        }
    });
    // An asset storage cannot supply yet makes the read wait for it,
    // whatever the format made of its absence.
    let reads = assets.finish();
    let wanted: Vec<(String, String)> = reads
        .wanted
        .into_iter()
        .map(|identifier| {
            let asset_path = reads
                .dependencies
                .iter()
                .find(|dependency| dependency.identifier.as_deref() == Some(identifier.as_str()))
                .map_or_else(
                    || identifier.clone(),
                    |dependency| dependency.asset_path.clone(),
                );
            (identifier, asset_path)
        })
        .collect();
    let layer = match wanted.first() {
        Some((asset, _)) => Err(IoError::new(
            IoErrorKind::Unavailable,
            alloc::format!(
                "the {} format reading `{identifier}` needs `{asset}`, which storage cannot supply yet",
                format.name(),
            ),
        )
        .at(asset)),
        None => layer,
    };
    CustomRead {
        layer,
        dependencies: reads.dependencies,
        wanted,
    }
}

/// Resolves the sublayers a registered format's layer `layer` authors by
/// asset path through `resolver`, adding the layers read to
/// `resolved_layers`.
fn resolve_custom_sublayers(
    layer: &mut Layer,
    tokens: &TokenInterner,
    paths: &PathInterner,
    resolver: &mut dyn AssetResolver,
    resolved_layers: &mut Vec<Layer>,
) {
    let id = layer.id();
    for entry in layer.sublayers_mut() {
        if entry.layer != LayerId::UNRESOLVED || entry.is_expression() {
            continue;
        }
        let Some(asset) = entry.asset_path.clone() else {
            continue;
        };
        if let Ok(resolved) = resolver.resolve(&asset, Some(id), tokens, paths) {
            entry.layer = resolved.layer_id;
            resolved_layers.extend(resolved.layer);
        }
    }
}

fn package_member_path(identifier: &str) -> Option<String> {
    let path = PackagePath::parse(identifier, 32).ok()?;
    let (first, rest) = path.members().split_first()?;
    Some(PackagePath::join(first, rest))
}

// The document tests share storages across threads through `std`'s
// `Mutex`; the format modules' own tests run without `std` too.
#[cfg(test)]
#[cfg(feature = "std")]
mod tests;

/// Whether `rules` exclude any payload, so that the layers read leave
/// their payloads for composition to ask for once the rules include them
/// ([`layerstack::Stage::asset_requests`]), as OpenUSD opens a payload's
/// layer only when its prim index includes the payload: a stage opened
/// with payloads unloaded reads none of their layers. With every payload
/// included they are read with the layer authoring them, in the same
/// round.
///
/// Spec: AOUSD Core §10.3.2.2 (payloads); OpenUSD `_EvalRefOrPayloadArcs`
/// (`pxr/usd/pcp/primIndex.cpp`) and `UsdStage::Open(..., LoadNone)`.
fn excludes_payloads(rules: &layerstack::PayloadLoadRules) -> bool {
    rules
        .rules()
        .any(|(_, rule)| rule != layerstack::PayloadRule::All)
}

/// Whether `layer` authors a sublayer, reference or payload whose asset path
/// is a variable expression ([`layerstack::variable_expression`]).
/// The layers each task of a walk over many layers takes ([`any_layer`]).
const LAYERS_PER_TASK: usize = 64;

/// Whether `test` holds for any of `layers`, testing them on the threads
/// `threads` spares in tasks of [`LAYERS_PER_TASK`] layers.
fn any_layer(threads: &Threads, layers: &[Layer], test: &(dyn Fn(&Layer) -> bool + Sync)) -> bool {
    if layers.len() <= LAYERS_PER_TASK || threads.spare() == 0 {
        return layers.iter().any(test);
    }
    let work = |chunk: &[Layer], _: &mut Vec<&[Layer]>| chunk.iter().any(test);
    let tasks = layers.chunks(LAYERS_PER_TASK).collect();
    layerstack::parallel::with_pool_in(threads, &work, |pool| pool.run(tasks))
        .into_iter()
        .any(|found| found)
}

fn authors_expressions(layer: &Layer) -> bool {
    let arcs = |spec_arcs: [&layerstack::ListOp<layerstack::Reference>; 2]| {
        spec_arcs
            .into_iter()
            .any(|op| op.items().any(layerstack::Reference::is_expression))
    };
    layer
        .sublayers()
        .iter()
        .any(layerstack::SublayerEntry::is_expression)
        || !layer.known_without_reference_arcs()
            && layer
                .prims()
                .values()
                .chain(layer.variant_prims().values().flatten())
                .any(|spec| {
                    arcs([&spec.references, &spec.payloads])
                        || spec
                            .variant_branches()
                            .any(|branch| arcs([&branch.spec.references, &branch.spec.payloads]))
                })
}
struct Overlay<'a> {
    store: &'a InMemoryStore,
    layers: &'a [Layer],
    /// Where each of `layers` is, by ID: the last one read for an ID wins.
    index: HashMap<LayerId, usize>,
    bindings: &'a Bindings,
}
impl LayerStore for Overlay<'_> {
    fn layer(&self, id: LayerId) -> Option<&Layer> {
        match self.index.get(&id) {
            Some(&at) => Some(&self.layers[at]),
            None => self.store.layer(id),
        }
    }
    fn layer_mut(&mut self, _: LayerId) -> Option<&mut Layer> {
        None
    }
    fn tokens(&self) -> &TokenInterner {
        self.store.tokens()
    }
    fn paths(&self) -> &PathInterner {
        self.store.paths()
    }
    fn layer_identifier(&self, id: LayerId) -> Option<&str> {
        self.store.layer_identifier(id)
    }
    fn layer_read_only(&self, id: LayerId) -> Option<ReadOnlyReason> {
        self.store.layer_read_only(id)
    }
    fn asset_layer(&self, anchor: LayerId, asset: &str) -> Option<LayerId> {
        match self
            .bindings
            .get(&anchor)
            .and_then(|assets| assets.get(asset))
        {
            Some(&id) => (id != LayerId::UNRESOLVED).then_some(id),
            // Fresh authored layers must rediscover evaluated expression assets;
            // published bindings describe the old source snapshot. AOUSD Core §9.
            None if self.index.contains_key(&anchor) => None,
            None => self.store.asset_layer(anchor, asset),
        }
    }
}
