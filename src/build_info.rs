//! What this build is: release channel, build date and the version label the main menu shows.
//!
//! The version in `Cargo.toml` is the single source: its pre-release part (`-alpha.1`,
//! `-beta.1`) selects the [`ReleaseChannel`]. The build id (UTC date and time of the build) is
//! written by `build.rs` at compile time and only tells binaries of one version apart.

/// How finished a build is declared to be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ReleaseChannel {
    /// Playable, but features are missing and any update can break mods.
    Alpha,
    /// Feature complete for its version and being tested (also release candidates).
    Beta,
    /// Declared stable: no notice.
    Stable,
}

impl ReleaseChannel {
    /// Channel of a Cargo version. An unknown pre-release counts as alpha, the most cautious.
    pub(crate) fn from_version(version: &str) -> Self {
        // Build metadata (`+...`) is not part of the pre-release and may contain a hyphen.
        let version = version.split('+').next().unwrap_or(version);
        match version.split_once('-') {
            None => Self::Stable,
            Some((_, pre)) if pre.starts_with("beta") || pre.starts_with("rc") => Self::Beta,
            Some(_) => Self::Alpha,
        }
    }

    /// The notice line under the watermark, if this channel has one.
    pub(crate) fn notice(self) -> Option<&'static str> {
        match self {
            Self::Alpha => Some(ALPHA_NOTICE),
            Self::Beta => Some(BETA_NOTICE),
            Self::Stable => None,
        }
    }
}

/// Build id, `YYYYMMDD.SSSSS`: UTC date and the seconds since midnight in hexadecimal, set by
/// `build.rs`.
pub(crate) const BUILD_ID: &str = env!("HEAVEN_BUILD_ID");

/// Cargo package version.
pub(crate) const ENGINE_VERSION: &str = env!("CARGO_PKG_VERSION");

const ALPHA_NOTICE: &str = "This is an alpha version: some features are still missing, \
    everything is subject to change, and updates can break mods.";

const BETA_NOTICE: &str = "This is a beta version: it may still have bugs. Please report any \
    you find.";

/// Version label after the engine name in the watermark: `v0.1.0-alpha.1 (20261216.0A8C0)`.
pub(crate) fn version_label(version: &str, build_id: &str) -> String {
    format!("v{version} ({build_id})")
}
