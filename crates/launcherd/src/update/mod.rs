//! The signed updater (owner, 7 December 2026; docs/plan-amendments.md
//! "Windows updater, signed"). The daemon owns it (rule 1).
//!
//! Every GitHub release carries three files:
//! - `Tenfoot-Setup-<version>.exe`, the installer (`installer/`);
//! - `tenfoot-update.json`, the manifest: `{schema: 1, version, file, size, sha256, notes?}`
//!   (`notes`: what is new, from CHANGELOG.md; signed with the rest);
//! - `tenfoot-update.json.minisig`, the manifest's Ed25519 signature in
//!   minisign's format, made offline with the owner's key.
//!
//! [`check`] fetches the manifest and its signature from `releases/latest`,
//! checks the signature with the public key built into launcherd
//! (`release-key.pub`), and downloads a newer installer through a `.part`
//! file that is kept only when its size and SHA-256 are the manifest's. A bad
//! signature, size or hash means the download is refused and deleted. Nothing
//! here runs anything: the run loop (`supervisor/update.rs`) decides when the
//! installer runs, through [`RunInstaller`].
//!
//! Rollback: the installer keeps its own copy and the one of the version it
//! replaced in `<install folder>\versions\`; [`previous_version`] finds the
//! newest kept one older than this build. [`Record`] (`updates\state.json`)
//! remembers an install in progress, so the next start can tell a good update
//! (the UI comes up) from a bad one (3 failed starts in a row: go back).

pub mod fake;
pub mod http;
mod key;

use std::fmt;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::Arc;

use minisign_verify::{PublicKey, Signature};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub use key::{RELEASE_KEY, key_is_placeholder, release_key};

/// The project's repository (public, open source): where releases come from.
pub const REPO: &str = "derpasticous/tenfoot-launcher";
pub const MANIFEST_NAME: &str = "tenfoot-update.json";
pub const SIGNATURE_NAME: &str = "tenfoot-update.json.minisig";
/// Upper bounds for what is read from the network.
pub const MAX_MANIFEST_BYTES: u64 = 16 * 1024;
pub const MAX_SIGNATURE_BYTES: u64 = 4 * 1024;
/// No Tenfoot installer comes near this (the whole launcher is under 30 MB).
pub const MAX_INSTALLER_BYTES: u64 = 200 * 1024 * 1024;
/// The automatic check runs at most this often.
pub const CHECK_EVERY_SECS: u64 = 24 * 60 * 60;
/// After a failed check the automatic one tries again after an hour, then
/// doubles the wait (at most a day).
pub const RETRY_FIRST_SECS: u64 = 60 * 60;
/// Starts of a new version without a ready screen before going back.
pub const PROBATION_STARTS: u32 = 3;

/// How long the automatic check waits after `failed` failures in a row.
pub fn retry_after(failed: u32) -> u64 {
    match failed {
        0 => 0,
        n => RETRY_FIRST_SECS.saturating_mul(1u64 << (n - 1).min(16)).min(CHECK_EVERY_SECS),
    }
}
/// The installer's prefix and suffix; the version goes between them.
pub const INSTALLER_PREFIX: &str = "Tenfoot-Setup-";
pub const INSTALLER_SUFFIX: &str = ".exe";
/// The folder in the install folder where the installer keeps itself and the
/// version it replaced.
pub const VERSIONS_DIR: &str = "versions";
/// The folder name every Tenfoot install ends in (the uninstaller checks it too).
pub const INSTALL_FOLDER_NAME: &str = "Tenfoot";

// ----- versions -----------------------------------------------------------------

/// A release version, `major.minor.patch` (digits only, no leading zeros), so
/// `parse(v.to_string()) == v` and the order is the numbers' order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Version {
    pub major: u32,
    pub minor: u32,
    pub patch: u32,
}

impl Version {
    pub const fn new(major: u32, minor: u32, patch: u32) -> Version {
        Version { major, minor, patch }
    }

    /// The version of this launcherd (its Cargo version; `npm run dist` and
    /// `installer\build.ps1` refuse an installer whose version differs).
    pub fn this_build() -> Version {
        env!("CARGO_PKG_VERSION").parse().unwrap_or(Version::new(0, 0, 0))
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

impl FromStr for Version {
    type Err = String;
    fn from_str(s: &str) -> Result<Version, String> {
        let bad = || format!("\"{}\" is not a version like 1.2.3", s.chars().take(40).collect::<String>());
        let mut parts = s.split('.');
        let mut next = || -> Result<u32, String> {
            let p = parts.next().ok_or_else(bad)?;
            let digits_ok = !p.is_empty() && p.len() <= 9 && p.bytes().all(|b| b.is_ascii_digit());
            if !digits_ok || (p.len() > 1 && p.starts_with('0')) {
                return Err(bad());
            }
            p.parse().map_err(|_| bad())
        };
        let v = Version { major: next()?, minor: next()?, patch: next()? };
        if parts.next().is_some() {
            return Err(bad());
        }
        Ok(v)
    }
}

/// `Tenfoot-Setup-<version>.exe`.
pub fn installer_name(version: &Version) -> String {
    format!("{INSTALLER_PREFIX}{version}{INSTALLER_SUFFIX}")
}

/// The version in an installer's file name, if the name is exactly one.
pub fn installer_version(name: &str) -> Option<Version> {
    name.strip_prefix(INSTALLER_PREFIX)?.strip_suffix(INSTALLER_SUFFIX)?.parse().ok()
}

// ----- the manifest ---------------------------------------------------------------

/// A release's manifest, after its signature was checked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Manifest {
    pub version: Version,
    /// Always `installer_name(version)`: never a path.
    pub file: String,
    pub size: u64,
    /// Lower-case hex.
    pub sha256: String,
    /// What's new, as plain lines (`launcher_core::changelog::manifest_notes`).
    /// Signed with the rest; an older manifest has none.
    pub notes: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ManifestFile {
    schema: u32,
    version: String,
    file: String,
    size: u64,
    sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    notes: Option<String>,
}

impl Manifest {
    /// Reads and checks a manifest's JSON (call only on signed bytes).
    pub fn parse(bytes: &[u8]) -> Result<Manifest, UpdateError> {
        let bad = |why: String| UpdateError::BadManifest(why);
        let raw: ManifestFile = serde_json::from_slice(bytes).map_err(|e| bad(e.to_string()))?;
        if raw.schema != 1 {
            return Err(bad(format!("schema {} (this Tenfoot reads 1)", raw.schema)));
        }
        let version: Version = raw.version.parse().map_err(bad)?;
        if raw.file != installer_name(&version) {
            return Err(bad(format!("the file must be called {}", installer_name(&version))));
        }
        if raw.size == 0 || raw.size > MAX_INSTALLER_BYTES {
            return Err(bad(format!("size {} is out of range", raw.size)));
        }
        let sha256 = raw.sha256.to_ascii_lowercase();
        if sha256.len() != 64 || !sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(bad("sha256 is not 64 hex digits".into()));
        }
        let notes = raw.notes.as_deref().and_then(launcher_core::changelog::manifest_notes);
        Ok(Manifest { version, file: raw.file, size: raw.size, sha256, notes })
    }

    /// The manifest's JSON, as `installer\build.ps1` writes it (tests sign this).
    pub fn to_json(&self) -> String {
        let raw = ManifestFile {
            schema: 1,
            version: self.version.to_string(),
            file: self.file.clone(),
            size: self.size,
            sha256: self.sha256.clone(),
            notes: self.notes.clone(),
        };
        serde_json::to_string_pretty(&raw).unwrap_or_default()
    }
}

/// Checks `signature` (a `.minisig` file's text) over `bytes` with `key` (a
/// `minisign.pub` file's text), then reads the manifest. Only prehashed
/// signatures (minisign's default since 0.8) are taken.
pub fn verify_manifest(bytes: &[u8], signature: &str, key: &str) -> Result<Manifest, UpdateError> {
    let key = PublicKey::decode(key).map_err(|_| UpdateError::NoKey)?;
    let signature = Signature::decode(signature).map_err(|_| UpdateError::BadSignature)?;
    key.verify(bytes, &signature, false).map_err(|_| UpdateError::BadSignature)?;
    Manifest::parse(bytes)
}

// ----- errors -----------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdateError {
    /// No connection, or the server could not be reached.
    Offline(String),
    /// The release or one of its files is not there.
    NotFound,
    /// The signature is missing, malformed, made with another key, or wrong.
    BadSignature,
    /// Signed, but not a manifest this Tenfoot reads.
    BadManifest(String),
    /// More bytes than the manifest (or the limit) allows.
    TooLarge,
    /// Fewer bytes than the manifest says: the download broke off.
    Incomplete,
    /// The installer's SHA-256 is not the manifest's.
    BadHash,
    /// The connection broke during a download.
    Interrupted(String),
    /// The download could not be written.
    Disk(String),
    /// This build has no release key (a developer build).
    NoKey,
}

impl UpdateError {
    /// A plain sentence for the TV.
    pub fn message(&self) -> String {
        match self {
            UpdateError::Offline(_) => "Tenfoot could not reach the internet. It will try again later.".into(),
            UpdateError::NotFound => "No update was found on the Tenfoot website. Try again later.".into(),
            UpdateError::BadSignature => {
                "The update did not carry Tenfoot's signature, so it was refused and deleted.".into()
            }
            UpdateError::BadManifest(_) => "The update's description could not be read, so it was not used.".into(),
            UpdateError::TooLarge | UpdateError::BadHash => {
                "The download was not the right file, so it was refused and deleted.".into()
            }
            UpdateError::Incomplete | UpdateError::Interrupted(_) => {
                "The download stopped before the end. Tenfoot will try again later.".into()
            }
            UpdateError::Disk(_) => "The update could not be saved on this TV. Is the disk full?".into(),
            UpdateError::NoKey => {
                "This copy of Tenfoot was built without the release key, so it cannot update itself.".into()
            }
        }
    }
}

// ----- fetching -----------------------------------------------------------------------

/// Why a GET failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FetchError {
    Offline(String),
    NotFound,
    /// More than `limit` bytes.
    TooLarge,
    /// The body broke off.
    Broken(String),
    /// Writing what came failed.
    Write(String),
}

impl From<FetchError> for UpdateError {
    fn from(e: FetchError) -> UpdateError {
        match e {
            FetchError::Offline(d) => UpdateError::Offline(d),
            FetchError::NotFound => UpdateError::NotFound,
            FetchError::TooLarge => UpdateError::TooLarge,
            FetchError::Broken(d) => UpdateError::Interrupted(d),
            FetchError::Write(d) => UpdateError::Disk(d),
        }
    }
}

/// A GET over HTTPS (`http::UreqFetch`), or a fake release in tests.
pub trait Fetch: Send + Sync {
    /// Writes the body of `url` into `sink`, at most `limit` bytes (more is
    /// [`FetchError::TooLarge`]). `progress` gets the bytes so far. Returns
    /// how many bytes came.
    fn get(
        &self,
        url: &str,
        limit: u64,
        sink: &mut dyn Write,
        progress: &mut dyn FnMut(u64),
    ) -> Result<u64, FetchError>;
}

/// No network (the default in tests and on other platforms).
pub struct NoFetch;

impl Fetch for NoFetch {
    fn get(&self, _: &str, _: u64, _: &mut dyn Write, _: &mut dyn FnMut(u64)) -> Result<u64, FetchError> {
        Err(FetchError::Offline("no network in this build".into()))
    }
}

/// `https://github.com/<repo>/releases/latest/download/<name>`.
pub fn latest_url(repo: &str, name: &str) -> String {
    format!("https://github.com/{repo}/releases/latest/download/{name}")
}

/// The installer of one release (tag `v<version>`), so a release published
/// between the manifest and the download cannot mix the two.
pub fn installer_url(repo: &str, manifest: &Manifest) -> String {
    format!("https://github.com/{repo}/releases/download/v{}/{}", manifest.version, manifest.file)
}

fn fetch_small(fetch: &dyn Fetch, url: &str, limit: u64) -> Result<Vec<u8>, UpdateError> {
    let mut body = Vec::new();
    fetch.get(url, limit, &mut body, &mut |_| {})?;
    Ok(body)
}

/// Lower-case hex SHA-256 of a file.
pub fn sha256_file(path: &Path) -> std::io::Result<String> {
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        hasher.update(&buffer[..n]);
    }
    Ok(hasher.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// The installer at `path` is the one `manifest` describes (size, then hash).
pub fn installer_matches(path: &Path, manifest: &Manifest) -> bool {
    std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() == manifest.size)
        && sha256_file(path).is_ok_and(|h| h == manifest.sha256)
}

// ----- a check ------------------------------------------------------------------------

/// What one check found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CheckOutcome {
    /// The latest release is not newer (or is the version that was rolled back).
    UpToDate { latest: Version },
    /// A newer installer is downloaded and checked.
    Ready { manifest: Manifest, installer: PathBuf },
}

/// What a check needs.
pub struct CheckInput<'a> {
    pub fetch: &'a dyn Fetch,
    /// A `minisign.pub` file's text.
    pub key: &'a str,
    pub repo: &'a str,
    pub current: Version,
    /// Where the download goes (`%LOCALAPPDATA%\tv-launcher\updates`).
    pub downloads: &'a Path,
    /// A version not to download again (the one Tenfoot went back from); only
    /// the automatic check passes one.
    pub skip: Option<Version>,
}

/// Fetches and checks the manifest, then downloads a newer installer. A
/// blocking call: run it as a background job. `progress` gets 0–100.
pub fn check(input: &CheckInput, progress: &mut dyn FnMut(Version, u8)) -> Result<CheckOutcome, UpdateError> {
    // An unusable key is found before anything is fetched.
    PublicKey::decode(input.key).map_err(|_| UpdateError::NoKey)?;
    let manifest_bytes = fetch_small(input.fetch, &latest_url(input.repo, MANIFEST_NAME), MAX_MANIFEST_BYTES)?;
    let signature = fetch_small(input.fetch, &latest_url(input.repo, SIGNATURE_NAME), MAX_SIGNATURE_BYTES)?;
    let signature = String::from_utf8(signature).map_err(|_| UpdateError::BadSignature)?;
    let manifest = verify_manifest(&manifest_bytes, &signature, input.key)?;
    if manifest.version <= input.current || input.skip == Some(manifest.version) {
        return Ok(CheckOutcome::UpToDate { latest: manifest.version });
    }
    let installer = download_installer(input, &manifest, progress)?;
    Ok(CheckOutcome::Ready { manifest, installer })
}

/// Downloads the installer through `<file>.part` and keeps it only when the
/// size and SHA-256 are the manifest's. Other installers in the folder (older
/// downloads) are removed first; a copy already there and right is kept.
fn download_installer(
    input: &CheckInput,
    manifest: &Manifest,
    progress: &mut dyn FnMut(Version, u8),
) -> Result<PathBuf, UpdateError> {
    let disk = |e: std::io::Error| UpdateError::Disk(e.to_string());
    std::fs::create_dir_all(input.downloads).map_err(disk)?;
    let dest = input.downloads.join(&manifest.file);
    remove_downloads(input.downloads, Some(&manifest.file));
    if installer_matches(&dest, manifest) {
        progress(manifest.version, 100);
        return Ok(dest);
    }
    let part = input.downloads.join(format!("{}.part", manifest.file));
    let result = (|| {
        let mut file = std::fs::File::create(&part).map_err(disk)?;
        let mut hashing = HashingWriter { inner: &mut file, hasher: Sha256::new() };
        let size = manifest.size;
        let mut report = |got: u64| progress(manifest.version, ((got.min(size) * 100) / size) as u8);
        let got = input.fetch.get(&installer_url(input.repo, manifest), size, &mut hashing, &mut report)?;
        let hash: String = hashing.hasher.finalize().iter().map(|b| format!("{b:02x}")).collect();
        file.sync_all().map_err(disk)?;
        drop(file);
        if got != size {
            return Err(UpdateError::Incomplete);
        }
        if hash != manifest.sha256 {
            return Err(UpdateError::BadHash);
        }
        std::fs::rename(&part, &dest).map_err(disk)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&part);
        let _ = std::fs::remove_file(&dest);
    }
    result.map(|()| dest)
}

struct HashingWriter<'a> {
    inner: &'a mut dyn Write,
    hasher: Sha256,
}

impl Write for HashingWriter<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let n = self.inner.write(buf)?;
        self.hasher.update(&buf[..n]);
        Ok(n)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

/// Removes downloaded installers and `.part` files, except `keep`.
pub fn remove_downloads(dir: &Path, keep: Option<&str>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let ours = name.starts_with(INSTALLER_PREFIX) && (name.ends_with(INSTALLER_SUFFIX) || name.ends_with(".part"));
        if ours && keep != Some(name.as_str()) && entry.path().is_file() {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

// ----- the previous version -------------------------------------------------------------

/// The newest installer kept in `<install>\versions\` that is older than
/// `current`: what "Go back to the previous version" installs.
pub fn previous_version(install_dir: &Path, current: Version) -> Option<(Version, PathBuf)> {
    let entries = std::fs::read_dir(install_dir.join(VERSIONS_DIR)).ok()?;
    entries
        .flatten()
        .filter(|e| e.path().is_file())
        .filter_map(|e| installer_version(&e.file_name().to_string_lossy()).map(|v| (v, e.path())))
        .filter(|(v, _)| *v < current)
        .max_by_key(|(v, _)| *v)
}

/// True when `dir` looks like an installed Tenfoot (`...\Tenfoot`), not a
/// development build: only then may an installer be pointed at it.
pub fn is_install_folder(dir: &Path) -> bool {
    dir.file_name().is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(INSTALL_FOLDER_NAME))
        && !dir.to_string_lossy().contains('"')
}

// ----- the record --------------------------------------------------------------------------

/// An installer run that has not been confirmed yet.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Pending {
    pub from: String,
    pub to: String,
    /// Going back (asked, or after failed starts), not forward.
    #[serde(default)]
    pub rollback: bool,
}

/// `updates\state.json`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Record {
    /// Unix seconds of the last check that reached the release (automatic or asked).
    pub last_check: Option<u64>,
    /// Checks that failed in a row since then (the automatic retry backs off).
    pub failed_checks: u32,
    /// Unix seconds of the last failed check.
    pub last_failure: Option<u64>,
    pub pending: Option<Pending>,
    /// Starts of the new version that have not been confirmed by a ready
    /// screen yet (a daemon that dies before its screen starts counts too).
    pub probation_starts: u32,
    /// The version Tenfoot went back from: the automatic check leaves it alone.
    pub skip: Option<String>,
}

impl Record {
    pub fn file(downloads: &Path) -> PathBuf {
        downloads.join("state.json")
    }

    /// A missing or broken file reads as a fresh record. A broken one is logged: a pending update it
    /// held (probation, going back after failed starts) is lost; the safe default then is the owner's
    /// call (`docs/STATUS.md`).
    pub fn load(downloads: &Path) -> Record {
        let path = Record::file(downloads);
        match launcher_core::config::read_json(&path) {
            Ok(record) => record.unwrap_or_default(),
            Err(e) => {
                eprintln!("launcherd: {} did not read ({e}); starting from a fresh update record", path.display());
                Record::default()
            }
        }
    }

    pub fn save(&self, downloads: &Path) -> Result<(), String> {
        launcher_core::config::write_json(&Record::file(downloads), self).map_err(|e| e.to_string())
    }
}

/// What the record says about this start.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StartKind {
    /// Nothing was being installed.
    Normal,
    /// An update to this version was just installed: confirmed once the UI
    /// starts, rolled back after 3 failed starts.
    Probation { from: String },
    /// The new version started this often without its screen ever being
    /// ready (the daemon died or hung first): go back before anything else.
    ProbationFailed { from: String },
    /// Tenfoot went back to this version.
    RolledBack { from: String },
    /// An installer ran but this is still the old version.
    DidNotInstall { to: String },
}

/// Reads the pending install against the running version (and clears it,
/// except during probation, which the run loop clears on confirmation).
pub fn start_kind(record: &mut Record, current: Version) -> StartKind {
    let Some(pending) = record.pending.clone() else {
        record.probation_starts = 0;
        return StartKind::Normal;
    };
    if pending.rollback || pending.to.parse::<Version>().ok() != Some(current) {
        record.probation_starts = 0;
    }
    let landed = pending.to.parse::<Version>().ok() == Some(current);
    match (landed, pending.rollback) {
        (true, false) => {
            record.probation_starts = record.probation_starts.saturating_add(1);
            if record.probation_starts >= PROBATION_STARTS {
                StartKind::ProbationFailed { from: pending.from }
            } else {
                StartKind::Probation { from: pending.from }
            }
        }
        (true, true) => {
            record.pending = None;
            StartKind::RolledBack { from: pending.from }
        }
        (false, _) => {
            record.pending = None;
            StartKind::DidNotInstall { to: pending.to }
        }
    }
}

/// What the check job sends back to the run loop (`Incoming::Update`).
#[derive(Debug)]
pub enum UpdateEvent {
    Progress { version: Version, percent: u8 },
    Checked { result: Result<CheckOutcome, UpdateError>, automatic: bool },
}

// ----- running the installer -----------------------------------------------------------------

/// Runs an installer silently, detached from the daemon, which leaves right
/// after: the installer stops Tenfoot, replaces its files and starts it again.
/// `platform/windows/installer.rs` on Windows; tests record the calls.
pub trait RunInstaller: Send + Sync {
    fn run(&self, installer: &Path, install_dir: &Path) -> Result<(), String>;
}

/// Runs nothing (the default; other platforms).
pub struct NoInstaller;

impl RunInstaller for NoInstaller {
    fn run(&self, _: &Path, _: &Path) -> Result<(), String> {
        Err("Tenfoot cannot install updates on this computer.".into())
    }
}

/// What the run loop's updater uses (`Services::update`).
#[derive(Clone)]
pub struct UpdateServices {
    pub fetch: Arc<dyn Fetch>,
    pub runner: Arc<dyn RunInstaller>,
    /// A `minisign.pub` file's text; `None`: this build cannot update.
    pub key: Option<String>,
    pub repo: String,
    pub current: Version,
    /// `%LOCALAPPDATA%\tv-launcher\updates` (downloads and `state.json`).
    pub downloads: Option<PathBuf>,
    /// The folder `launcherd.exe` runs from.
    pub install_dir: Option<PathBuf>,
    /// Unix seconds (a fake clock in tests).
    pub unix_now: Arc<dyn Fn() -> u64 + Send + Sync>,
}

pub fn unix_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

impl Default for UpdateServices {
    fn default() -> UpdateServices {
        UpdateServices {
            fetch: Arc::new(NoFetch),
            runner: Arc::new(NoInstaller),
            key: None,
            repo: REPO.into(),
            current: Version::this_build(),
            downloads: None,
            install_dir: None,
            unix_now: Arc::new(unix_now),
        }
    }
}

impl UpdateServices {
    /// The real ones: HTTPS, the built-in key, the folders of this install.
    pub fn real(runner: Arc<dyn RunInstaller>) -> UpdateServices {
        let downloads = std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join("tv-launcher").join("updates"));
        let install_dir = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf));
        UpdateServices {
            fetch: Arc::new(http::UreqFetch::new()),
            runner,
            key: release_key().map(str::to_owned),
            downloads,
            install_dir,
            ..UpdateServices::default()
        }
    }
}

#[cfg(test)]
mod tests;
