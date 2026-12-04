//! bond-app: every name and address where this fork differs from upstream
//! Herdr, in one place, so merges from `herdrdev/herdr-app` stay small.
//! Internal names (crates, `herdr.d.ts`, `HERDR_*` variables) stay upstream's;
//! herdr-core (`hc`) is upstream's too, and so are its addresses.

/// The app's name in sentences, titles and menus.
pub const NAME: &str = "Bond";
/// The command, the Linux/Windows app id and the config folder's name.
pub const BIN: &str = "bond-app";
/// macOS: the bundle. Its executable (`Bond`) and identifier
/// (`io.github.bond-labs-hq.app`) are set by `scripts/package`.
pub const BUNDLE: &str = "Bond.app";
/// The layout the app ships and starts on (defaults/layouts/bond.json).
pub const LAYOUT: &str = "bond";
/// The document this app keeps in the core. Upstream's is `herdr-app`; a
/// different name keeps a Herdr window on the same core out of our spaces.
pub const CORE_DOC: &str = "bond-app";
/// The control socket, inside the app's home.
pub const SOCKET: &str = "bond-app.sock";
/// The latest GitHub release of the app (`latest.json` and the archives).
pub const APP_RELEASES: &str = "https://github.com/bond-labs-hq/bond-app/releases/latest/download";
/// The herdr-core version Bond is tested with, installs and updates to.
/// Bond no longer follows upstream, so a newer core never arrives on its
/// own: raising this is a deliberate change, made together with
/// bond-orchestrator's (`HC_VERSION`) and the runner image's
/// (`runner/versions.env`). A newer core the person installed stays.
pub const CORE_VERSION: &str = "0.1.22";
/// herdr-core's releases: upstream's.
pub const CORE_RELEASES: &str = "https://releases.herdr.dev";
/// Feedback opens a new issue here instead of sending anything.
pub const ISSUES: &str = "https://github.com/bond-labs-hq/bond-app/issues/new";
