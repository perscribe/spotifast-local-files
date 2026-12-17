//! Self-update from GitHub releases, through fastframe-update.
//!
//! The previous release's helper installs the first release built on the
//! crate, so what it relies on stays the same: `--version` prints
//! `<command> <version>`, the new app accepts `--update-receipt` and
//! `--update-error` (stripped by [`fastframe_update::intercept`] before the
//! argument parser), and the handoff and receipt files keep their format.
//!
//! A copy that can't replace itself (a package manager's, a Flatpak, an
//! AppImage someone else owns) still hears about each release, once its
//! signed `checksums.txt` verifies ([`Updater::verify`]). The update window
//! then says how it was installed and shows the command that updates it,
//! with a Copy button ([`Notice`]); Spotifast never runs it.
//!
//! The local-files mod follows its own releases, from the repository in
//! `Cargo.toml`, never upstream's, and installs only what its own key
//! signed ([`SIGNING_KEY`]). It updates two kinds of copy: the one its
//! Windows package installed and the one from its portable ZIP. Any other
//! copy, and any release that does not verify, only gets a link to the
//! release page.
//!
//! A copy that can replace itself updates on its own, by fastframe-update's
//! shared rules ([`policy`]): a newer release on the same major version
//! downloads in the background (not on a metered connection or without
//! internet) and installs at the next start, before the window opens,
//! unless the person turned **Update automatically** off or went back to an
//! older version on purpose, or that very version was tried before and did
//! not stay. Restart to update still installs it at once.

pub use fastframe_update::policy::{self, Offer};
pub use fastframe_update::{
    CHECK_INTERVAL, DownloadState, Installation, Kind, Manager, Prepared, Release, Source,
    Unsupported, Updater,
};
use fastframe_update::{MacConfig, ManagedUpdate, ReqwestTransport, UpdateConfig};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::settings::Settings;

/// The version this build is.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// What this build is called where it has to be told apart from upstream's
/// Spotifast. `packaging/windows/spotifast.wxs` has the same name.
pub const NAME: &str = "Spotifast Local Files";

/// The public half of the mod's release signing key, 64 hexadecimal digits.
/// Only a release whose `checksums.txt.sig` verifies with it is downloaded or
/// installed. Never upstream's key.
const SIGNING_KEY: &str = include_str!("../assets/update-public-key.hex");

/// Whether `text` is a key as fastframe-update reads one: 64 hexadecimal
/// digits, with nothing but ASCII white space around them.
const fn is_key(text: &str) -> bool {
    let digits = text.trim_ascii().as_bytes();
    let mut index = 0;
    while index < digits.len() {
        if !digits[index].is_ascii_hexdigit() {
            return false;
        }
        index += 1;
    }
    digits.len() == 64
}

// A mistake in the file would otherwise build and refuse every release.
const _: () = assert!(
    is_key(SIGNING_KEY),
    "assets/update-public-key.hex must be exactly 64 hexadecimal digits"
);

/// Whether package managers carry this build. Theirs (the AUR, COPR,
/// Homebrew, Nix) is upstream's Spotifast, and the mod's releases have no
/// Linux packages, so no command is ever suggested.
const IN_PACKAGE_MANAGERS: bool = false;

/// What the update window says for a release it can only announce.
const ANNOUNCED: &str =
    "This copy can't install updates itself. Download the new version from its release page.";

/// `text` with the mod's name for "Spotifast", for the translated sentences
/// that announce the mod's releases.
pub fn named(text: &str) -> String {
    text.replace("Spotifast", NAME)
}

/// The repository's address, which `Cargo.toml` names.
const REPOSITORY: &str = env!("CARGO_PKG_REPOSITORY");

/// Where a person downloads a release.
pub const RELEASES: &str = concat!(env!("CARGO_PKG_REPOSITORY"), "/releases");

/// Where the release files are.
const DOWNLOADS: &str = concat!(env!("CARGO_PKG_REPOSITORY"), "/releases/download");

type UpdaterCache = Mutex<Option<(crate::settings::ProxyConfig, Updater)>>;
static UPDATER: UpdaterCache = Mutex::new(None);

pub const CONFIG: UpdateConfig = UpdateConfig {
    // Only the downloads have the mod's name. The program is still
    // spotifast.exe, also in the ZIP, it answers `spotifast X.Y.Z`, and its
    // marker files are spotifast-installer.txt and spotifast-portable.txt.
    portable_executable: Some("spotifast"),
    legacy_names: &["spotifast"],
    macos: MacConfig {
        bundle_ids: &["rocks.spotifast.Spotifast"],
        executable_names: &["Spotifast"],
        legacy_bundle_names: &["Spotifast.app"],
    },
    // Releases publish an Ed25519 signature for checksums.txt. Require it
    // before downloading an update, using the release workflow's public key.
    publisher_key: Some(SIGNING_KEY),
    // The mod releases no AppImage, so a home-made one is only told about a
    // release.
    appimage: false,
    ..UpdateConfig::new(
        REPOSITORY.split_at("https://github.com/".len()).1,
        // The folder the Windows package installs to.
        "Spotifast-local-files",
        // What release files are named after:
        // spotifast-local-files-vX.Y.Z-x86_64-pc-windows-msvc.msi and .zip.
        "spotifast-local-files",
        env!("CARGO_PKG_VERSION"),
    )
};

/// An updater on Spotifast's HTTP client, through the configured proxy.
pub fn updater(proxy: &crate::settings::ProxyConfig) -> anyhow::Result<Updater> {
    cached_updater(&UPDATER, proxy, || {
        let builder = crate::http::blocking_builder(proxy).map_err(anyhow::Error::msg)?;
        Ok(Updater::new(CONFIG, ReqwestTransport::new(builder)?))
    })
}

/// Rebuilds the updater on its next use after proxy settings are reapplied.
pub fn forget_updater() {
    forget_cached_updater(&UPDATER);
}

fn forget_cached_updater(cache: &UpdaterCache) {
    *cache.lock().unwrap_or_else(|lock| lock.into_inner()) = None;
}

// Check, download, and handoff share the HTTP runtime, certificate store,
// and connection pool. A changed proxy policy discards the previous client;
// a failed replacement must never fall back to that client's route.
fn cached_updater(
    cache: &UpdaterCache,
    proxy: &crate::settings::ProxyConfig,
    create: impl FnOnce() -> anyhow::Result<Updater>,
) -> anyhow::Result<Updater> {
    let mut cached = cache.lock().unwrap_or_else(|lock| lock.into_inner());
    if let Some((policy, updater)) = cached.as_ref()
        && policy == proxy
    {
        return Ok(updater.clone());
    }
    *cached = None;
    let updater = create()?;
    *cached = Some((proxy.clone(), updater.clone()));
    Ok(updater)
}

/// Downloads `release` for this copy, once its signature verifies. Every
/// download goes through here, so only the mod's own copies have one.
pub fn download(
    updater: &Updater,
    release: &Release,
    progress: impl FnMut(u64, u64),
) -> anyhow::Result<Prepared> {
    let installation = updater.installation()?;
    anyhow::ensure!(is_ours(updater, &installation), ANNOUNCED);
    updater.download(release, progress)
}

/// Whether an update may replace `installation`: the mod releases a Windows
/// package and a portable ZIP, and nothing else. Upstream's package leaves
/// the same marker file as the mod's, so a copy of the mod put in upstream's
/// folder looks installed there. Only the folder the mod's own package
/// recorded counts as its installation.
fn is_ours(updater: &Updater, installation: &Installation) -> bool {
    match installation.kind {
        Kind::Portable => true,
        Kind::WindowsInstaller => recorded_folder(updater.config().app_name)
            .is_some_and(|folder| is_in(&installation.executable, &folder)),
        _ => false,
    }
}

/// Whether `executable` is directly in `folder`, however either is spelled.
fn is_in(executable: &Path, folder: &Path) -> bool {
    let parent = executable
        .parent()
        .and_then(|path| path.canonicalize().ok());
    parent.is_some() && parent == folder.canonicalize().ok()
}

/// Where the Windows package called `name`, the mod's own outside tests, says
/// it installed (`packaging/windows/spotifast.wxs`).
#[cfg(windows)]
fn recorded_folder(name: &str) -> Option<PathBuf> {
    let key = format!(r"Software\{name}\Installer");
    current_user_text(&key, "InstallFolder").map(PathBuf::from)
}

#[cfg(not(windows))]
fn recorded_folder(_: &str) -> Option<PathBuf> {
    None
}

/// A text value under `HKEY_CURRENT_USER`.
#[cfg(windows)]
fn current_user_text(key: &str, name: &str) -> Option<String> {
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_SZ, RegGetValueW};
    let wide = |text: &str| text.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let (key, name) = (wide(key), wide(name));
    // The longest path Windows has.
    let mut text = vec![0_u16; 32 * 1024];
    let mut bytes = (text.len() * size_of::<u16>()) as u32;
    // SAFETY: the names end in NUL, and `bytes` is the buffer's size.
    let read = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            text.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    let end = text.iter().position(|unit| *unit == 0)?;
    (read == 0 && end > 0).then(|| String::from_utf16_lossy(&text[..end]))
}

/// How `release` reaches a copy of version `current` that can install it: on
/// its own ([`Offer::Automatic`]) or when the person asks. Reads
/// [`Settings::update_automatically`], [`Settings::local_files_newest_run`]
/// and [`Settings::local_files_update_tried`]. A release that was tried and
/// did not stay always asks, or it would be downloaded and tried again at
/// every start.
pub fn offer(current: &str, release: &str, settings: &Settings) -> Offer {
    let tried = settings.local_files_update_tried.as_deref() == Some(release);
    policy::offer(
        current,
        release,
        settings.update_automatically && !tried,
        Ok(()),
        settings.local_files_newest_run.as_deref(),
    )
}

/// At a start, before anything opens: hands the update an earlier run
/// downloaded to the helper when it installs on its own. `true` when the
/// helper took it and this process must quit now; it relaunches Spotifast
/// with `arguments` once the new version is in place. `file` is where
/// `settings` came from, and where the try is recorded first.
pub fn install_kept(settings: &mut Settings, file: &Path, arguments: Vec<String>) -> bool {
    install_kept_with(&Updater::new(CONFIG, NoNetwork), settings, file, arguments)
}

/// [`install_kept`] with a given updater, which `tests/update_drill.rs`
/// needs to install releases it signed itself.
pub fn install_kept_with(
    updater: &Updater,
    settings: &mut Settings,
    file: &Path,
    arguments: Vec<String>,
) -> bool {
    if !updater
        .installation()
        .is_ok_and(|copy| is_ours(updater, &copy))
    {
        return false;
    }
    let prepared = match updater.kept() {
        Ok(Some(prepared)) => prepared,
        Ok(None) => return false,
        Err(error) => {
            log::warn!("the update downloaded earlier failed its checks: {error:#}");
            return false;
        }
    };
    let version = prepared.version().to_owned();
    if offer(updater.config().current_version, &version, settings) != Offer::Automatic {
        log::info!("keeping the downloaded update {version} for when it is asked for");
        return false;
    }
    // Before the helper starts: nothing after it is sure to run.
    if let Err(error) = settings.remember_update_tried(file, &version) {
        log::warn!("not installing the update {version}, which can't be recorded: {error:#}");
        return false;
    }
    log::info!("installing the update {version} downloaded earlier");
    match updater.handoff(prepared, arguments) {
        Ok(()) => true,
        Err(error) => {
            log::warn!("could not install the update {version} at start: {error:#}");
            false
        }
    }
}

/// A transport for work that never reaches the network: a kept download
/// and its handoff are checked against what was stored beside the app.
struct NoNetwork;

impl fastframe_update::Transport for NoNetwork {
    fn get(&self, _: &fastframe_update::Request<'_>) -> anyhow::Result<fastframe_update::Response> {
        anyhow::bail!("installing at start reads nothing from the network")
    }
}

/// Whether this copy can install the release it was checked against, or
/// what it says instead.
pub type Support = Result<Installation, Notice>;

/// What the update window says for a copy that can't install a release.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notice {
    /// Why, in fastframe-update's English sentence, or the error that kept
    /// the app from finding out. Shown when there is no [`Route`].
    pub reason: String,
    /// How this copy gets the release instead, when the computer tells.
    pub route: Option<Route>,
}

impl Notice {
    /// A failure to find out whether this copy can update itself.
    pub fn failed(error: impl Into<String>) -> Self {
        Self {
            reason: error.into(),
            route: None,
        }
    }
}

/// How a copy that can't replace itself gets a release.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Route {
    /// A package manager with a repository: pacman and the AUR, COPR,
    /// Homebrew, Nix, Snap, cargo. `command` is `None` where there is no
    /// one command (NixOS, Home Manager).
    Managed {
        manager: Manager,
        command: Option<String>,
    },
    /// The release's DEB package: there is no APT repository to upgrade
    /// from, so the new one is downloaded and installed with apt.
    Deb { download: String, command: String },
    /// Fedora COPR (paolino/spotifast), which dnf upgrades from. `command`
    /// is `None` when dnf can't tell the package (no `/etc/os-release`).
    Copr { command: Option<String> },
    /// The release's own RPM package, installed from its address.
    Rpm { command: String },
    /// The release's Flatpak bundle: no Flatpak remote publishes Spotifast
    /// yet, so `flatpak update` would find nothing.
    FlatpakBundle { download: String, command: String },
}

impl Route {
    /// The command that updates this copy, for the Copy button.
    pub fn command(&self) -> Option<&str> {
        match self {
            Self::Managed { command, .. } | Self::Copr { command } => command.as_deref(),
            Self::Deb { command, .. }
            | Self::Rpm { command }
            | Self::FlatpakBundle { command, .. } => Some(command),
        }
    }

    /// The file to download before running the command.
    pub fn download(&self) -> Option<&str> {
        match self {
            Self::Deb { download, .. } | Self::FlatpakBundle { download, .. } => Some(download),
            Self::Managed { .. } | Self::Copr { .. } | Self::Rpm { .. } => None,
        }
    }
}

/// Whether this copy can install `release`: only when its `checksums.txt`
/// verifies with the key compiled in and lists a download of that version
/// for this copy. Any other release is announced as one to download from its
/// page: a mistake in signing one must not keep it from people.
pub fn support(updater: &Updater, release: &Release) -> Support {
    let version = &release.version;
    let verified = updater.verify(release).map_err(|error| {
        log::warn!("update {version} did not verify, so it is only announced: {error:#}");
        Notice::failed(ANNOUNCED)
    })?;
    let installation = updater
        .installable(&verified)
        .map_err(|reason| notice(updater, &reason, version))?;
    if !is_ours(updater, &installation) {
        log::warn!("update {version} is only announced: the mod did not install this copy");
        return Err(Notice::failed(ANNOUNCED));
    }
    Ok(installation)
}

/// The notice for a copy that can't install `version`, for `reason`.
pub fn notice(updater: &Updater, reason: &Unsupported, version: &str) -> Notice {
    log::info!("update {version} available; this copy can't install it: {reason:?}");
    if !IN_PACKAGE_MANAGERS {
        return Notice::failed(ANNOUNCED);
    }
    let managed = updater.managed_update().map(Managed::from);
    let user = directories::UserDirs::new();
    let saved = |name: &str| {
        let home = user.as_ref().map(directories::UserDirs::home_dir);
        match user.as_ref().and_then(directories::UserDirs::download_dir) {
            Some(folder) => shell_path(&folder.join(name), home),
            None => format!("~/Downloads/{name}"),
        }
    };
    Notice {
        reason: reason.to_string(),
        route: route(managed, version, std::env::consts::ARCH, rpm_vendor, saved),
    }
}

/// fastframe-update's answer, kept as the parts the notice reads.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Managed {
    manager: Manager,
    command: Option<String>,
}

impl From<ManagedUpdate> for Managed {
    fn from(update: ManagedUpdate) -> Self {
        Self {
            manager: update.manager,
            command: update.command,
        }
    }
}

/// How a copy `managed` reports gets `version` on processor `arch`.
/// `vendor` reads the installed RPM's vendor, `saved` names where the
/// browser saves a download.
fn route(
    managed: Option<Managed>,
    version: &str,
    arch: &str,
    vendor: impl FnOnce() -> Option<String>,
    saved: impl Fn(&str) -> String,
) -> Option<Route> {
    let managed = managed?;
    let file = |name: &str| format!("{DOWNLOADS}/v{version}/{name}");
    // The release's own files carry the version into a path and a command.
    let release_file = plain_version(version) && matches!(arch, "x86_64" | "aarch64");
    match managed.manager {
        Manager::Apt if release_file => {
            let arch = if arch == "aarch64" { "arm64" } else { "amd64" };
            let name = format!("spotifast_{version}_{arch}.deb");
            Some(Route::Deb {
                command: format!("sudo apt install {}", saved(&name)),
                download: file(&name),
            })
        }
        Manager::Flatpak if release_file && arch == "x86_64" => {
            let name = format!("spotifast-v{version}-x86_64.flatpak");
            Some(Route::FlatpakBundle {
                command: format!("flatpak install --user {}", saved(&name)),
                download: file(&name),
            })
        }
        // COPR stamps its own vendor ("Fedora Copr - user paolino"); the
        // release's RPM, made by nFPM, has none.
        Manager::Dnf => {
            let vendor = vendor().unwrap_or_default();
            Some(if vendor.to_ascii_lowercase().contains("copr") {
                Route::Copr {
                    command: managed.command,
                }
            } else if release_file && (vendor.is_empty() || vendor == "(none)") {
                Route::Rpm {
                    command: format!(
                        "sudo dnf install {}",
                        file(&format!("spotifast-{version}-1.{arch}.rpm"))
                    ),
                }
            } else {
                Route::Managed {
                    manager: Manager::Dnf,
                    command: managed.command,
                }
            })
        }
        // apt and Flatpak would only find the installed version again.
        Manager::Apt | Manager::Flatpak => None,
        manager => Some(Route::Managed {
            manager,
            command: managed.command,
        }),
    }
}

/// The vendor of the RPM that owns the running executable.
fn rpm_vendor() -> Option<String> {
    let executable = std::env::current_exe().ok()?.canonicalize().ok()?;
    let output = std::process::Command::new("rpm")
        .args(["-qf", "--qf", "%{VENDOR}"])
        .arg(executable)
        .env("LC_ALL", "C")
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

/// Only `X.Y.Z` reaches a file name or a command.
fn plain_version(version: &str) -> bool {
    let parts: Vec<&str> = version.split('.').collect();
    parts.len() == 3
        && parts.iter().all(|part| {
            !part.is_empty() && part.len() <= 9 && part.bytes().all(|b| b.is_ascii_digit())
        })
}

/// `path` as a shell reads it: `~/...` under the home folder when nothing
/// in it needs quoting, else single-quoted.
fn shell_path(path: &Path, home: Option<&Path>) -> String {
    let plain = |text: &str| {
        text.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"/-_.+@,:".contains(&b))
    };
    if let Some(rest) = home.and_then(|home| path.strip_prefix(home).ok())
        && let Some(rest) = rest.to_str()
        && plain(rest)
    {
        return format!("~/{rest}");
    }
    let text = path.to_string_lossy();
    if plain(&text) {
        return text.into_owned();
    }
    format!("'{}'", text.replace('\'', r"'\''"))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct NoNetwork;

    impl fastframe_update::Transport for NoNetwork {
        fn get(
            &self,
            _: &fastframe_update::Request<'_>,
        ) -> anyhow::Result<fastframe_update::Response> {
            panic!("cache tests must never send a request")
        }
    }

    #[test]
    fn update_operations_reuse_the_client_for_the_same_proxy() {
        let cache = Mutex::new(None);
        let proxy = crate::settings::ProxyConfig::Off;
        let first = cached_updater(&cache, &proxy, || Ok(Updater::new(CONFIG, NoNetwork))).unwrap();
        let second = cached_updater(&cache, &proxy, || panic!("client was rebuilt")).unwrap();
        // Setting a test feed affects only the returned clone, not the cache.
        let local = Source::local("http://127.0.0.1:8123/").unwrap();
        assert_eq!(first.with_source(local.clone()).source(), &local);
        assert!(second.source().is_github());
    }

    #[test]
    fn proxy_changes_replace_the_client_and_failures_do_not_reuse_it() {
        let cache = Mutex::new(None);
        let off = crate::settings::ProxyConfig::Off;
        let system = crate::settings::ProxyConfig::System;
        cached_updater(&cache, &off, || Ok(Updater::new(CONFIG, NoNetwork))).unwrap();
        let error = cached_updater(&cache, &system, || anyhow::bail!("invalid proxy")).unwrap_err();
        assert_eq!(error.to_string(), "invalid proxy");
        assert!(cache.lock().unwrap().is_none());
        cached_updater(&cache, &system, || Ok(Updater::new(CONFIG, NoNetwork))).unwrap();
        cached_updater(&cache, &system, || panic!("replacement was not cached")).unwrap();
    }

    #[test]
    fn reapplying_system_proxy_rebuilds_the_cached_client() {
        let cache = Mutex::new(None);
        let proxy = crate::settings::ProxyConfig::System;
        cached_updater(&cache, &proxy, || Ok(Updater::new(CONFIG, NoNetwork))).unwrap();
        forget_cached_updater(&cache);
        assert!(cache.lock().unwrap().is_none());
        let mut rebuilt = false;
        cached_updater(&cache, &proxy, || {
            rebuilt = true;
            Ok(Updater::new(CONFIG, NoNetwork))
        })
        .unwrap();
        assert!(
            rebuilt,
            "the same policy must resolve the system proxy again"
        );
        cached_updater(&cache, &proxy, || panic!("replacement was not cached")).unwrap();
    }

    #[test]
    fn update_config_is_valid() {
        CONFIG.validate().unwrap();
        assert_eq!(CONFIG.current_version, env!("CARGO_PKG_VERSION"));
    }

    /// Upstream's key, which signs upstream's releases and never the mod's.
    const UPSTREAMS_KEY: &str = "e44c87b1550484c687947bd927ae333ff431cc7adc6cc33533c628f82016b554";

    #[test]
    fn updates_require_the_mods_own_signing_key() {
        assert_eq!(
            CONFIG.publisher_key,
            Some(SIGNING_KEY),
            "updates must require a publisher signature"
        );
        assert!(CONFIG.additional_publisher_keys.is_empty());
        assert!(!SIGNING_KEY.trim().eq_ignore_ascii_case(UPSTREAMS_KEY));
    }

    /// A key pair made up here, and its public half as the config has it.
    fn made_up_key(seed: u8) -> (ring::signature::Ed25519KeyPair, &'static str) {
        use ring::signature::KeyPair;
        let key = ring::signature::Ed25519KeyPair::from_seed_unchecked(&[seed; 32]).unwrap();
        let public: String = key
            .public_key()
            .as_ref()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        (key, public.leak())
    }

    /// A release as the release workflow publishes it, served as GitHub
    /// does, with a record of what was asked for.
    struct Published {
        version: &'static str,
        signature: Vec<u8>,
        asked: std::sync::Arc<Mutex<Vec<String>>>,
    }

    impl Published {
        fn new(version: &'static str) -> Self {
            Self {
                version,
                signature: vec![0; 64],
                asked: Default::default(),
            }
        }

        fn downloads(version: &str) -> [String; 2] {
            ["msi", "zip"].map(|extension| {
                format!("spotifast-local-files-v{version}-x86_64-pc-windows-msvc.{extension}")
            })
        }

        fn checksums(&self) -> String {
            Self::downloads(self.version)
                .map(|name| format!("{}  {name}\n", "ab".repeat(32)))
                .concat()
        }
    }

    impl fastframe_update::Transport for Published {
        fn get(
            &self,
            request: &fastframe_update::Request<'_>,
        ) -> anyhow::Result<fastframe_update::Response> {
            self.asked.lock().unwrap().push(request.url.to_owned());
            let version = self.version;
            let body = if request.url.ends_with("/checksums.txt") {
                self.checksums().into_bytes()
            } else if request.url.ends_with("/checksums.txt.sig") {
                self.signature.clone()
            } else {
                let [msi, zip] = Self::downloads(version);
                let assets: Vec<_> = [
                    (msi, 1000),
                    (zip, 1000),
                    ("checksums.txt".to_owned(), self.checksums().len()),
                    ("checksums.txt.sig".to_owned(), self.signature.len()),
                ]
                .into_iter()
                .map(|(name, size)| {
                    serde_json::json!({
                        "browser_download_url": format!("{DOWNLOADS}/v{version}/{name}"),
                        "name": name,
                        "size": size,
                    })
                })
                .collect();
                serde_json::json!({
                    "tag_name": format!("v{version}"),
                    "html_url": format!("{REPOSITORY}/releases/tag/v{version}"),
                    "assets": assets,
                })
                .to_string()
                .into_bytes()
            };
            Ok(fastframe_update::Response::ok(std::io::Cursor::new(body)))
        }
    }

    /// What can be wrong with the file stops the build.
    #[test]
    fn only_a_whole_key_builds() {
        let key = "0123456789abcdefABCDEF0123456789".repeat(2);
        for good in [&key, &format!("{key}\r\n")] {
            assert!(is_key(good), "{good:?}");
        }
        for bad in [
            "",
            "\n",
            &key[1..],
            &format!("{key}0"),
            &format!("\u{feff}{key}"),
            "\u{feff}",
            &format!("# ours\n{key}"),
            &format!("{key} ours"),
            &key.replace('0', "g"),
            &format!("{}\n{}", &key[..32], &key[32..]),
        ] {
            assert!(!is_key(bad), "{bad:?}");
        }
    }

    /// A release the mod's key did not sign is announced with its page and
    /// nothing to install: one nobody signed, one signed with any other key,
    /// and one whose checksums changed after signing. `tests/update_drill.rs`
    /// has the same for a copy that does update itself.
    #[test]
    fn a_release_the_mods_key_did_not_sign_is_only_announced() {
        let (ours, public) = made_up_key(7);
        let (other, _) = made_up_key(8);
        let sign = |key: &ring::signature::Ed25519KeyPair, text: &str| {
            key.sign(text.as_bytes()).as_ref().to_vec()
        };
        let mine = UpdateConfig {
            publisher_key: Some(public),
            ..CONFIG
        };
        let upstreams = UpdateConfig {
            publisher_key: Some(UPSTREAMS_KEY),
            ..CONFIG
        };
        let checksums = Published::new("999.0.0").checksums();
        for (why, config, signature) in [
            ("no signature", mine, Vec::new()),
            ("an empty signature", mine, vec![0; 64]),
            ("another key", mine, sign(&other, &checksums)),
            ("changed", mine, sign(&ours, &format!("{checksums}\n"))),
            // What the app as released makes of a signature of any of them.
            ("the real key", CONFIG, sign(&ours, &checksums)),
            ("upstream's key", upstreams, sign(&ours, &checksums)),
        ] {
            let mut published = Published::new("999.0.0");
            published.signature = signature;
            let updater = Updater::new(config, published);
            let release = updater.check().unwrap().unwrap();
            assert!(updater.verify(&release).is_err(), "{why}");
            assert_eq!(
                support(&updater, &release),
                Err(Notice::failed(ANNOUNCED)),
                "{why}"
            );
        }
    }

    /// Upstream's folder has the same marker file, so a copy of the mod in
    /// it must not take upstream's installation for its own.
    #[cfg(windows)]
    #[test]
    fn only_the_folder_the_package_recorded_is_the_mods_installation() {
        let root =
            std::env::temp_dir().join(format!("spotifast-folder-{:016x}", rand::random::<u64>()));
        let (ours, upstreams) = (root.join("Ours"), root.join("Upstream"));
        for folder in [&ours, &upstreams] {
            std::fs::create_dir_all(folder).unwrap();
        }
        // As the package writes it: a closing backslash, any case.
        let recorded = PathBuf::from(format!("{}\\", ours.display()).to_uppercase());
        let found = [&ours, &upstreams, &root]
            .map(|folder| is_in(&folder.join("spotifast.exe"), &recorded));
        let missing = is_in(&root.join("gone/spotifast.exe"), &root.join("gone"));
        let updater = Updater::new(CONFIG, NoNetwork);
        let copy = |kind| Installation {
            executable: upstreams.join("spotifast.exe"),
            kind,
        };
        let installed = is_ours(&updater, &copy(Kind::WindowsInstaller));
        let portable = is_ours(&updater, &copy(Kind::Portable));
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(found, [true, false, false]);
        assert!(!missing);
        assert!(!installed);
        assert!(portable);
        // The registry is read as the package writes it. Every Windows
        // account has this value.
        let shell = r"Software\Microsoft\Windows\CurrentVersion\Explorer\Shell Folders";
        let local = current_user_text(shell, "Local AppData").unwrap();
        assert!(Path::new(&local).is_dir(), "{local}");
        assert_eq!(current_user_text(shell, "No such value"), None);
    }

    /// The names the updater looks for are the ones the release workflow
    /// gives the downloads.
    #[cfg(all(windows, target_arch = "x86_64"))]
    #[test]
    fn the_release_files_are_the_ones_the_updater_takes() {
        let (key, public) = made_up_key(7);
        let config = UpdateConfig {
            publisher_key: Some(public),
            ..CONFIG
        };
        config.validate().unwrap();
        let mut published = Published::new("999.0.0");
        published.signature = key.sign(published.checksums().as_bytes()).as_ref().to_vec();
        let updater = Updater::new(config, published);
        let release = updater.check().unwrap().unwrap();
        let verified = updater.verify(&release).unwrap();
        for name in Published::downloads("999.0.0") {
            assert!(verified.lists(&name), "{name}");
        }
    }

    /// The package and the ZIP keep upstream's program and marker names, and
    /// the updater still knows both kinds of copy.
    #[cfg(windows)]
    #[test]
    fn installed_and_portable_copies_are_recognised() {
        let updater = Updater::new(CONFIG, NoNetwork);
        for (marker, text, kind) in [
            (
                "spotifast-installer.txt",
                include_str!("../packaging/windows/spotifast-installer.txt"),
                Kind::WindowsInstaller,
            ),
            (
                "spotifast-portable.txt",
                include_str!("../packaging/spotifast-portable.txt"),
                Kind::Portable,
            ),
        ] {
            let folder =
                std::env::temp_dir().join(format!("spotifast-copy-{:016x}", rand::random::<u64>()));
            std::fs::create_dir(&folder).unwrap();
            std::fs::write(folder.join(marker), text).unwrap();
            let found = updater.installation_at(&folder.join("spotifast.exe"));
            std::fs::remove_dir_all(&folder).unwrap();
            assert_eq!(found.unwrap().kind, kind, "{marker}");
        }
    }

    /// The whole point of the mod's own updater: it hears about the mod's
    /// releases and no others.
    #[test]
    fn only_the_mods_own_releases_are_checked() {
        assert!(!CONFIG.repository.starts_with("crmne/"));
        assert_eq!(
            format!("https://github.com/{}", CONFIG.repository),
            REPOSITORY
        );
        let published = Published::new("999.0.0");
        let asked = published.asked.clone();
        let updater = Updater::new(CONFIG, published);
        let release = updater.check().unwrap().unwrap();
        assert_eq!(release.version, "999.0.0");
        assert_eq!(
            release.url,
            format!("{REPOSITORY}/releases/tag/v999.0.0"),
            "the window links to the release page"
        );
        assert_eq!(
            *asked.lock().unwrap(),
            [format!(
                "https://api.github.com/repos/{}/releases/latest",
                CONFIG.repository
            )]
        );
    }

    /// A copy that is neither the mod's own installation nor its portable ZIP
    /// hears about a signed release and no more: the window gets a notice, not
    /// a Download update button, and the one way to a download refuses before
    /// it asks for anything. This test program is such a copy.
    #[cfg(all(windows, target_arch = "x86_64"))]
    #[test]
    fn a_copy_of_another_kind_is_only_told_about_a_signed_release() {
        let (key, public) = made_up_key(7);
        let mut published = Published::new("999.0.0");
        published.signature = key.sign(published.checksums().as_bytes()).as_ref().to_vec();
        let asked = published.asked.clone();
        let updater = Updater::new(
            UpdateConfig {
                publisher_key: Some(public),
                ..CONFIG
            },
            published,
        );
        let release = updater.check().unwrap().unwrap();
        assert!(updater.verify(&release).is_ok());
        assert_eq!(support(&updater, &release), Err(Notice::failed(ANNOUNCED)));
        asked.lock().unwrap().clear();
        assert!(download(&updater, &release, |_, _| {}).is_err());
        assert!(asked.lock().unwrap().is_empty());
    }

    /// Package managers carry upstream's Spotifast, so a copy of the mod
    /// that can't update itself is never told to use one.
    #[test]
    fn no_package_manager_command_is_ever_suggested() {
        let updater = Updater::new(CONFIG, NoNetwork);
        for reason in [
            Unsupported::Cargo,
            Unsupported::Homebrew,
            Unsupported::SystemPackage(fastframe_update::PackageManager::Pacman),
            Unsupported::NotPortable,
        ] {
            assert_eq!(
                notice(&updater, &reason, "999.0.0"),
                Notice::failed(ANNOUNCED),
                "{reason:?}"
            );
        }
    }

    /// The mod releases for Windows only, so whatever else a copy says it is,
    /// it isn't one to replace.
    #[test]
    fn only_the_windows_package_and_the_portable_copy_update_themselves() {
        const { assert!(!CONFIG.appimage) };
        let updater = Updater::new(CONFIG, NoNetwork);
        let copy = |kind| Installation {
            executable: std::env::current_exe().unwrap(),
            kind,
        };
        assert!(is_ours(&updater, &copy(Kind::Portable)));
        for kind in [Kind::WindowsInstaller, Kind::AppImage, Kind::MacBundle] {
            assert!(!is_ours(&updater, &copy(kind)), "{kind:?}");
        }
    }

    /// A start with nothing downloaded starts as usual.
    #[test]
    fn a_start_with_nothing_downloaded_installs_nothing() {
        let file = Path::new("no settings are written");
        let mut settings = Settings::default();
        assert!(!install_kept(&mut settings, file, Vec::new()));
        assert_eq!(settings.local_files_update_tried, None);
        assert!(!file.exists());
    }

    /// A release on the same major version installs on its own until the
    /// person turns it off or goes back, or it was tried and did not stay.
    #[test]
    fn a_newer_release_installs_on_its_own_unless_there_is_a_reason_to_ask() {
        let with = |automatic, newest_run: Option<&str>, tried: Option<&str>| Settings {
            update_automatically: automatic,
            local_files_newest_run: newest_run.map(str::to_owned),
            local_files_update_tried: tried.map(str::to_owned),
            ..Settings::default()
        };
        for (why, release, settings, automatic) in [
            ("newer", "1.0.2", with(true, Some("1.0.0"), None), true),
            ("first start", "1.0.2", with(true, None, None), true),
            ("new major", "2.0.0", with(true, Some("1.0.0"), None), false),
            ("off", "1.0.2", with(false, Some("1.0.0"), None), false),
            ("back", "1.0.2", with(true, Some("1.0.2"), None), false),
            // Exactly the version that failed asks, before and after another.
            ("tried", "1.0.2", with(true, None, Some("1.0.2")), false),
            ("past it", "1.0.3", with(true, None, Some("1.0.2")), true),
            (
                "off past it",
                "1.0.3",
                with(false, None, Some("1.0.2")),
                false,
            ),
            // It opened far enough to count as run, and was put back.
            (
                "ran",
                "1.0.2",
                with(true, Some("1.0.2"), Some("1.0.2")),
                false,
            ),
            (
                "past",
                "1.0.3",
                with(true, Some("1.0.2"), Some("1.0.2")),
                true,
            ),
        ] {
            assert_eq!(
                offer("1.0.0", release, &settings) == Offer::Automatic,
                automatic,
                "{why}"
            );
        }
    }

    /// The record changes nothing else in the shared settings, also where
    /// the app could not write the file yet, and older files have none.
    #[test]
    fn a_tried_update_is_recorded_beside_everything_else_in_the_file() {
        let file =
            std::env::temp_dir().join(format!("spotifast-tried-{:016x}", rand::random::<u64>()));
        let read = || -> serde_json::Value {
            serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap()
        };
        let before = r#"{"proxy_password": "old", "upstreams_own": [1], "bitrate": 160}"#;
        std::fs::write(&file, format!("\u{feff}{before}")).unwrap();
        let mut settings = Settings::load(&file);
        assert_eq!(settings.local_files_update_tried, None);
        let unset: serde_json::Value = serde_json::from_str(&settings.encode().unwrap()).unwrap();
        assert!(unset.get("local_files_update_tried").is_none());
        settings.remember_update_tried(&file, "1.0.1").unwrap();
        settings.remember_update_tried(&file, "1.0.2").unwrap();
        let mut expected: serde_json::Value = serde_json::from_str(before).unwrap();
        expected["local_files_update_tried"] = "1.0.2".into();
        assert_eq!(read(), expected);
        for settings in [settings, Settings::load(&file)] {
            assert_eq!(settings.local_files_update_tried.as_deref(), Some("1.0.2"));
        }
        // A file it can't read is left as it is, and nothing is recorded.
        std::fs::write(&file, "not json").unwrap();
        let mut settings = Settings::default();
        assert!(settings.remember_update_tried(&file, "1.0.1").is_err());
        assert_eq!(settings.local_files_update_tried, None);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "not json");
        std::fs::remove_file(&file).unwrap();
        // No file yet.
        settings.remember_update_tried(&file, "1.0.1").unwrap();
        assert_eq!(
            Settings::load(&file).local_files_update_tried.as_deref(),
            Some("1.0.1")
        );
        std::fs::remove_file(&file).unwrap();
    }

    fn managed(manager: Manager, command: &str) -> Option<Managed> {
        Some(Managed {
            manager,
            command: Some(command.into()),
        })
    }

    fn saved(name: &str) -> String {
        format!("~/Downloads/{name}")
    }

    fn no_vendor() -> Option<String> {
        panic!("only an RPM install asks for its vendor")
    }

    #[test]
    fn a_package_manager_with_a_repository_gets_its_own_command() {
        for (manager, command) in [
            (Manager::Aur, "yay -Syu spotifast-bin"),
            (Manager::Pacman, "sudo pacman -Syu spotifast"),
            (Manager::HomebrewCask, "brew upgrade --cask spotifast"),
            (Manager::Nix, "nix profile upgrade spotifast"),
            (Manager::Cargo, "cargo install spotifast"),
        ] {
            let route = route(
                managed(manager, command),
                "0.18.0",
                "x86_64",
                no_vendor,
                saved,
            )
            .unwrap();
            assert_eq!(route.command(), Some(command), "{manager:?}");
            assert_eq!(route.download(), None, "{manager:?}");
        }
        // NixOS and Home Manager have no one command.
        let nixos = route(
            Some(Managed {
                manager: Manager::Nix,
                command: None,
            }),
            "0.18.0",
            "x86_64",
            no_vendor,
            saved,
        );
        assert_eq!(
            nixos,
            Some(Route::Managed {
                manager: Manager::Nix,
                command: None
            })
        );
    }

    #[test]
    fn copr_upgrades_through_dnf_and_the_release_rpm_installs_the_new_file() {
        let copr = || Some("Fedora Copr - user paolino".to_owned());
        let dnf = "sudo dnf upgrade --refresh spotifast";
        assert_eq!(
            route(managed(Manager::Dnf, dnf), "0.18.0", "x86_64", copr, saved),
            Some(Route::Copr {
                command: Some(dnf.into())
            })
        );
        // Another vendor's package (Fedora's own, say) is plain dnf.
        let fedora = || Some("Fedora Project".to_owned());
        assert_eq!(
            route(
                managed(Manager::Dnf, dnf),
                "0.18.0",
                "x86_64",
                fedora,
                saved
            ),
            Some(Route::Managed {
                manager: Manager::Dnf,
                command: Some(dnf.into())
            })
        );
        for vendor in [None, Some(String::new()), Some("(none)".to_owned())] {
            assert_eq!(
                route(
                    managed(Manager::Dnf, dnf),
                    "0.18.0",
                    "aarch64",
                    || vendor.clone(),
                    saved
                ),
                Some(Route::Rpm {
                    command: format!(
                        "sudo dnf install {DOWNLOADS}/v0.18.0/spotifast-0.18.0-1.aarch64.rpm"
                    )
                }),
                "{vendor:?}"
            );
        }
    }

    #[test]
    fn the_release_deb_and_flatpak_are_downloaded_then_installed() {
        let deb = route(
            managed(
                Manager::Apt,
                "sudo apt update && sudo apt install --only-upgrade spotifast",
            ),
            "0.18.0",
            "aarch64",
            no_vendor,
            saved,
        )
        .unwrap();
        assert_eq!(
            deb,
            Route::Deb {
                download: format!("{DOWNLOADS}/v0.18.0/spotifast_0.18.0_arm64.deb"),
                command: "sudo apt install ~/Downloads/spotifast_0.18.0_arm64.deb".into(),
            }
        );
        let flatpak = route(
            managed(Manager::Flatpak, "flatpak update rocks.spotifast.Spotifast"),
            "0.18.0",
            "x86_64",
            no_vendor,
            saved,
        )
        .unwrap();
        assert_eq!(
            flatpak.download(),
            Some(format!("{DOWNLOADS}/v0.18.0/spotifast-v0.18.0-x86_64.flatpak").as_str())
        );
        assert_eq!(
            flatpak.command(),
            Some("flatpak install --user ~/Downloads/spotifast-v0.18.0-x86_64.flatpak")
        );
        // The release has no ARM Flatpak.
        assert_eq!(
            route(
                managed(Manager::Flatpak, "flatpak update rocks.spotifast.Spotifast"),
                "0.18.0",
                "aarch64",
                no_vendor,
                saved
            ),
            None
        );
    }

    #[test]
    fn a_copy_no_package_manager_owns_keeps_the_reason() {
        assert_eq!(route(None, "0.18.0", "x86_64", no_vendor, saved), None);
    }

    #[test]
    fn only_plain_versions_reach_a_release_file_command() {
        assert!(plain_version("0.18.0"));
        assert!(plain_version("10.0.123"));
        for bad in [
            "0.18",
            "0.18.0-rc.1",
            "0.18.0;rm",
            "v0.18.0",
            "",
            "0..1",
            "1.2.3.4",
        ] {
            assert!(!plain_version(bad), "{bad}");
            let deb = route(
                managed(Manager::Apt, "sudo apt install --only-upgrade spotifast"),
                bad,
                "x86_64",
                no_vendor,
                saved,
            );
            assert_eq!(deb, None, "{bad}");
        }
    }

    #[test]
    fn download_paths_are_pasted_as_one_word() {
        let home = Path::new("/home/ana");
        assert_eq!(
            shell_path(Path::new("/home/ana/Downloads/a.deb"), Some(home)),
            "~/Downloads/a.deb"
        );
        assert_eq!(
            shell_path(Path::new("/home/ana/Scaricati/a.deb"), None),
            "/home/ana/Scaricati/a.deb"
        );
        assert_eq!(
            shell_path(Path::new("/home/ana/My Downloads/a.deb"), Some(home)),
            "'/home/ana/My Downloads/a.deb'"
        );
        assert_eq!(
            shell_path(Path::new("/home/an'a/D/a.deb"), None),
            r"'/home/an'\''a/D/a.deb'"
        );
    }
}
