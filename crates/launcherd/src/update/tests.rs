//! The updater's checks against a fake release (no network): signatures,
//! sizes, hashes, broken downloads, versions, the kept previous version and
//! the record. The key pair is made here, at test time, and thrown away.

use std::io::Cursor;
use std::path::PathBuf;

use proptest::prelude::*;

use super::fake::FakeRelease;
use super::*;

/// A throwaway key pair: (`minisign.pub` text, signer).
struct TestKey {
    public: String,
    pair: minisign::KeyPair,
}

impl TestKey {
    fn new() -> TestKey {
        let pair = minisign::KeyPair::generate_unencrypted_keypair().unwrap();
        let public = pair.pk.to_box().unwrap().into_string();
        TestKey { public, pair }
    }

    fn sign(&self, bytes: &[u8]) -> String {
        minisign::sign(Some(&self.pair.pk), &self.pair.sk, Cursor::new(bytes), None, None).unwrap().into_string()
    }
}

fn manifest_for(version: Version, installer: &[u8]) -> Manifest {
    let mut hasher = Sha256::new();
    hasher.update(installer);
    Manifest {
        version,
        file: installer_name(&version),
        size: installer.len() as u64,
        sha256: hasher.finalize().iter().map(|b| format!("{b:02x}")).collect(),
        notes: None,
    }
}

struct Site {
    key: TestKey,
    release: FakeRelease,
    dir: PathBuf,
}

impl Drop for Site {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Site {
    fn new(name: &str) -> Site {
        let dir = std::env::temp_dir().join(format!("tvl-update-unit-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        Site { key: TestKey::new(), release: FakeRelease::default(), dir }
    }

    /// Publishes a release: the manifest (signed by `signer`), its signature
    /// and the installer bytes.
    fn publish(&self, manifest: &Manifest, installer: &[u8], signer: &TestKey) {
        let json = manifest.to_json();
        self.release.put(latest_url(REPO, MANIFEST_NAME), json.clone());
        self.release.put(latest_url(REPO, SIGNATURE_NAME), signer.sign(json.as_bytes()));
        self.release.put(installer_url(REPO, manifest), installer.to_vec());
    }

    fn check(&self, current: Version) -> Result<CheckOutcome, UpdateError> {
        let input = CheckInput {
            fetch: &self.release,
            key: &self.key.public,
            repo: REPO,
            current,
            downloads: &self.dir,
            skip: None,
        };
        check(&input, &mut |_, _| {})
    }

    fn files(&self) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(&self.dir)
            .map(|r| r.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect())
            .unwrap_or_default();
        names.sort();
        names
    }
}

const V010: Version = Version::new(0, 1, 0);
const V020: Version = Version::new(0, 2, 0);

#[test]
fn a_newer_signed_release_is_downloaded_and_checked() {
    let site = Site::new("newer");
    let installer = vec![42u8; 5000];
    let manifest = manifest_for(V020, &installer);
    site.publish(&manifest, &installer, &site.key);
    let mut seen = Vec::new();
    let input = CheckInput {
        fetch: &site.release,
        key: &site.key.public,
        repo: REPO,
        current: V010,
        downloads: &site.dir,
        skip: None,
    };
    let outcome = check(&input, &mut |_, p| seen.push(p)).unwrap();
    let CheckOutcome::Ready { manifest: got, installer: path } = outcome else { panic!("not ready") };
    assert_eq!(got, manifest);
    assert_eq!(std::fs::read(&path).unwrap(), installer);
    assert_eq!(site.files(), vec!["Tenfoot-Setup-0.2.0.exe"]);
    assert_eq!(seen.last(), Some(&100));
    // The installer comes from the release the manifest names, not "latest".
    assert!(site.release.asked().last().unwrap().ends_with("/releases/download/v0.2.0/Tenfoot-Setup-0.2.0.exe"));
}

#[test]
fn same_and_older_versions_are_up_to_date_and_nothing_is_downloaded() {
    let site = Site::new("same");
    let installer = vec![1u8; 100];
    site.publish(&manifest_for(V020, &installer), &installer, &site.key);
    assert_eq!(site.check(V020), Ok(CheckOutcome::UpToDate { latest: V020 }));
    assert_eq!(site.check(Version::new(1, 0, 0)), Ok(CheckOutcome::UpToDate { latest: V020 }));
    assert!(site.files().is_empty());
    assert_eq!(site.release.asked().len(), 4, "only manifests and signatures");
}

#[test]
fn the_rolled_back_version_is_skipped_when_asked() {
    let site = Site::new("skip");
    let installer = vec![1u8; 100];
    site.publish(&manifest_for(V020, &installer), &installer, &site.key);
    let input = CheckInput {
        fetch: &site.release,
        key: &site.key.public,
        repo: REPO,
        current: V010,
        downloads: &site.dir,
        skip: Some(V020),
    };
    assert_eq!(check(&input, &mut |_, _| {}), Ok(CheckOutcome::UpToDate { latest: V020 }));
}

#[test]
fn a_signature_by_another_key_is_refused_before_any_download() {
    let site = Site::new("other-key");
    let installer = vec![1u8; 100];
    let stranger = TestKey::new();
    site.publish(&manifest_for(V020, &installer), &installer, &stranger);
    assert_eq!(site.check(V010), Err(UpdateError::BadSignature));
    assert!(site.files().is_empty());
}

#[test]
fn a_changed_manifest_is_refused() {
    let site = Site::new("tampered");
    let installer = vec![1u8; 100];
    let manifest = manifest_for(V020, &installer);
    site.publish(&manifest, &installer, &site.key);
    // Someone swaps the manifest for one pointing at other bytes; the old
    // signature stays.
    let evil = manifest_for(V020, &[9u8; 100]);
    site.release.put(latest_url(REPO, MANIFEST_NAME), evil.to_json());
    assert_eq!(site.check(V010), Err(UpdateError::BadSignature));
}

#[test]
fn a_missing_or_garbled_signature_is_refused() {
    let site = Site::new("no-sig");
    let installer = vec![1u8; 100];
    site.publish(&manifest_for(V020, &installer), &installer, &site.key);
    site.release.put(latest_url(REPO, SIGNATURE_NAME), "untrusted comment: x\nnot a signature\n");
    assert_eq!(site.check(V010), Err(UpdateError::BadSignature));
    site.release.files.lock().unwrap().remove(&latest_url(REPO, SIGNATURE_NAME));
    assert_eq!(site.check(V010), Err(UpdateError::NotFound));
    site.release.put(latest_url(REPO, SIGNATURE_NAME), vec![0xff, 0xfe, 0x00]);
    assert_eq!(site.check(V010), Err(UpdateError::BadSignature));
}

#[test]
fn a_bad_hash_is_refused_and_deleted() {
    let site = Site::new("bad-hash");
    let installer = vec![1u8; 3000];
    let manifest = manifest_for(V020, &installer);
    site.publish(&manifest, &[2u8; 3000], &site.key);
    assert_eq!(site.check(V010), Err(UpdateError::BadHash));
    assert!(site.files().is_empty(), "{:?}", site.files());
}

#[test]
fn a_wrong_size_is_refused_and_deleted() {
    let site = Site::new("size");
    let installer = vec![1u8; 3000];
    let manifest = manifest_for(V020, &installer);
    // Longer than the manifest says.
    site.publish(&manifest, &[1u8; 3001], &site.key);
    assert_eq!(site.check(V010), Err(UpdateError::TooLarge));
    assert!(site.files().is_empty());
    // Shorter.
    site.publish(&manifest, &[1u8; 2999], &site.key);
    assert_eq!(site.check(V010), Err(UpdateError::Incomplete));
    assert!(site.files().is_empty());
}

#[test]
fn an_interrupted_download_leaves_nothing_and_the_next_check_finishes_it() {
    let site = Site::new("interrupted");
    let installer: Vec<u8> = (0..50_000u32).map(|i| (i % 251) as u8).collect();
    site.publish(&manifest_for(V020, &installer), &installer, &site.key);
    site.release.set_cut_after(Some(20_000));
    assert!(matches!(site.check(V010), Err(UpdateError::Interrupted(_))));
    assert!(site.files().is_empty(), "{:?}", site.files());
    site.release.set_cut_after(None);
    assert!(matches!(site.check(V010), Ok(CheckOutcome::Ready { .. })));
}

#[test]
fn no_network_is_offline() {
    let site = Site::new("offline");
    site.release.set_offline(true);
    assert!(matches!(site.check(V010), Err(UpdateError::Offline(_))));
    assert!(site.files().is_empty());
}

#[test]
fn a_build_without_a_key_never_fetches() {
    let site = Site::new("nokey");
    let input = CheckInput {
        fetch: &site.release,
        key: RELEASE_KEY_PLACEHOLDER_FOR_TESTS,
        repo: REPO,
        current: V010,
        downloads: &site.dir,
        skip: None,
    };
    assert_eq!(check(&input, &mut |_, _| {}), Err(UpdateError::NoKey));
    assert!(site.release.asked().is_empty());
}

const RELEASE_KEY_PLACEHOLDER_FOR_TESTS: &str = "untrusted comment: PLACEHOLDER\n";

#[test]
fn an_earlier_right_download_is_reused_and_old_ones_are_removed() {
    let site = Site::new("reuse");
    let installer = vec![5u8; 2000];
    let manifest = manifest_for(V020, &installer);
    site.publish(&manifest, &installer, &site.key);
    std::fs::create_dir_all(&site.dir).unwrap();
    std::fs::write(site.dir.join("Tenfoot-Setup-0.1.5.exe"), b"old").unwrap();
    std::fs::write(site.dir.join("Tenfoot-Setup-0.1.6.exe.part"), b"half").unwrap();
    std::fs::write(site.dir.join("state.json"), b"{}").unwrap();
    std::fs::write(site.dir.join(&manifest.file), &installer).unwrap();
    site.release.set_offline(false);
    assert!(matches!(site.check(V010), Ok(CheckOutcome::Ready { .. })));
    assert_eq!(site.files(), vec!["Tenfoot-Setup-0.2.0.exe", "state.json"]);
    // The installer itself was not fetched again.
    assert!(!site.release.asked().iter().any(|u| u.ends_with(".exe")));
}

#[test]
fn manifests_are_strict() {
    let ok = r#"{"schema":1,"version":"1.2.3","file":"Tenfoot-Setup-1.2.3.exe","size":10,"sha256":"ABABABABABABABABABABABABABABABABABABABABABABABABABABABABABABABAB"}"#;
    let m = Manifest::parse(ok.as_bytes()).unwrap();
    assert_eq!(m.sha256, "ab".repeat(32));
    for bad in [
        ok.replace("\"schema\":1", "\"schema\":2"),
        ok.replace("Tenfoot-Setup-1.2.3.exe", "..\\\\evil.exe"),
        ok.replace("Tenfoot-Setup-1.2.3.exe", "Tenfoot-Setup-1.2.4.exe"),
        ok.replace("\"size\":10", "\"size\":0"),
        ok.replace("\"size\":10", "\"size\":999999999999"),
        ok.replace("ABAB", "ZZZZ"),
        ok.replace("1.2.3\",\"file", "1.2\",\"file"),
        "[]".into(),
    ] {
        assert!(matches!(Manifest::parse(bad.as_bytes()), Err(UpdateError::BadManifest(_))), "{bad}");
    }
}

#[test]
fn a_manifests_notes_are_read_as_plain_lines() {
    let ok = r#"{"schema":1,"version":"1.2.3","file":"Tenfoot-Setup-1.2.3.exe","size":10,"sha256":"ABABABABABABABABABABABABABABABABABABABABABABABABABABABABABABABAB""#;
    let with = |notes: &str| format!("{ok},\"notes\":{}}}", serde_json::to_string(notes).unwrap());
    assert_eq!(Manifest::parse(format!("{ok}}}").as_bytes()).unwrap().notes, None);
    let m = Manifest::parse(with("- **New**: rows.\n\n- See [the guide](https://x).").as_bytes()).unwrap();
    assert_eq!(m.notes.as_deref(), Some("New: rows.\nSee the guide."));
    assert_eq!(Manifest::parse(with(" \n- ").as_bytes()).unwrap().notes, None);
    assert_eq!(Manifest::parse(m.to_json().as_bytes()).unwrap(), m);
}

#[test]
fn versions_and_installer_names() {
    assert_eq!("0.10.2".parse::<Version>(), Ok(Version::new(0, 10, 2)));
    assert!(Version::new(0, 10, 0) > Version::new(0, 9, 9));
    for bad in ["", "1", "1.2", "1.2.3.4", "v1.2.3", "01.2.3", "1.2.-3", "1.2.3-beta", " 1.2.3", "1..3"] {
        assert!(bad.parse::<Version>().is_err(), "{bad}");
    }
    assert_eq!(installer_version("Tenfoot-Setup-1.2.3.exe"), Some(Version::new(1, 2, 3)));
    assert_eq!(installer_version("Tenfoot-Setup-1.2.3.exe.part"), None);
    assert_eq!(installer_version("Other-Setup-1.2.3.exe"), None);
    assert!(Version::this_build() > Version::new(0, 0, 0));
}

#[test]
fn the_previous_version_is_the_newest_older_one_kept() {
    let dir = std::env::temp_dir().join(format!("tvl-update-prev-{}", std::process::id())).join("Tenfoot");
    let versions = dir.join(VERSIONS_DIR);
    std::fs::create_dir_all(&versions).unwrap();
    assert_eq!(previous_version(&dir, V020), None);
    for name in ["Tenfoot-Setup-0.1.0.exe", "Tenfoot-Setup-0.1.5.exe", "Tenfoot-Setup-0.2.0.exe", "notes.txt"] {
        std::fs::write(versions.join(name), b"x").unwrap();
    }
    let (v, path) = previous_version(&dir, V020).unwrap();
    assert_eq!(v, Version::new(0, 1, 5));
    assert!(path.ends_with("Tenfoot-Setup-0.1.5.exe"));
    assert_eq!(previous_version(&dir, V010), None);
    assert!(is_install_folder(&dir));
    assert!(!is_install_folder(&dir.join("..").join("target")));
    let _ = std::fs::remove_dir_all(dir.parent().unwrap());
}

#[test]
fn the_record_tells_each_start_apart() {
    let pending = |from: &str, to: &str, rollback| Some(Pending { from: from.into(), to: to.into(), rollback });
    let mut r = Record { pending: pending("0.1.0", "0.2.0", false), ..Record::default() };
    assert_eq!(start_kind(&mut r, V020), StartKind::Probation { from: "0.1.0".into() });
    assert!(r.pending.is_some(), "kept until the UI starts");
    let mut r = Record { pending: pending("0.1.0", "0.2.0", false), ..Record::default() };
    assert_eq!(start_kind(&mut r, V010), StartKind::DidNotInstall { to: "0.2.0".into() });
    assert!(r.pending.is_none());
    let mut r = Record { pending: pending("0.2.0", "0.1.0", true), ..Record::default() };
    assert_eq!(start_kind(&mut r, V010), StartKind::RolledBack { from: "0.2.0".into() });
    assert!(r.pending.is_none());
    assert_eq!(start_kind(&mut Record::default(), V010), StartKind::Normal);
}

#[test]
fn starts_that_never_reach_a_ready_screen_are_counted() {
    let pending = Some(Pending { from: "0.1.0".into(), to: "0.2.0".into(), rollback: false });
    let mut r = Record { pending, ..Record::default() };
    assert_eq!(start_kind(&mut r, V020), StartKind::Probation { from: "0.1.0".into() });
    assert_eq!(r.probation_starts, 1);
    assert_eq!(start_kind(&mut r, V020), StartKind::Probation { from: "0.1.0".into() });
    assert_eq!(start_kind(&mut r, V020), StartKind::ProbationFailed { from: "0.1.0".into() });
    assert_eq!(r.probation_starts, PROBATION_STARTS);
    // A start with nothing pending forgets the count.
    let mut r = Record { probation_starts: 2, ..Record::default() };
    assert_eq!(start_kind(&mut r, V010), StartKind::Normal);
    assert_eq!(r.probation_starts, 0);
}

#[test]
fn a_failed_check_is_retried_sooner_then_less_often() {
    assert_eq!(retry_after(0), 0);
    assert_eq!(retry_after(1), 60 * 60);
    assert_eq!(retry_after(2), 2 * 60 * 60);
    assert_eq!(retry_after(3), 4 * 60 * 60);
    assert_eq!(retry_after(6), CHECK_EVERY_SECS, "never more than a day");
    assert_eq!(retry_after(u32::MAX), CHECK_EVERY_SECS);
}

// ----- properties -----------------------------------------------------------------

fn version() -> impl Strategy<Value = Version> {
    (0u32..1000, 0u32..1000, 0u32..100_000).prop_map(|(a, b, c)| Version::new(a, b, c))
}

fn manifest() -> impl Strategy<Value = Manifest> {
    (version(), 1u64..MAX_INSTALLER_BYTES, proptest::collection::vec(any::<u8>(), 32)).prop_map(|(v, size, h)| {
        Manifest {
            version: v,
            file: installer_name(&v),
            size,
            sha256: h.iter().map(|b| format!("{b:02x}")).collect(),
            notes: None,
        }
    })
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 64, ..ProptestConfig::default() })]

    #[test]
    fn version_text_round_trips(v in version()) {
        prop_assert_eq!(v.to_string().parse::<Version>(), Ok(v));
    }

    #[test]
    fn versions_order_like_their_numbers(a in version(), b in version()) {
        prop_assert_eq!(a.cmp(&b), (a.major, a.minor, a.patch).cmp(&(b.major, b.minor, b.patch)));
    }

    #[test]
    fn any_text_parses_only_to_its_own_version(s in "\\PC{0,20}|[0-9.]{0,14}") {
        if let Ok(v) = s.parse::<Version>() {
            prop_assert_eq!(v.to_string(), s);
        }
    }

    #[test]
    fn a_manifest_round_trips(m in manifest()) {
        prop_assert_eq!(Manifest::parse(m.to_json().as_bytes()), Ok(m));
    }

    #[test]
    fn any_bytes_are_a_bad_manifest_never_a_panic(bytes in proptest::collection::vec(any::<u8>(), 0..300)) {
        let _ = Manifest::parse(&bytes);
    }

    #[test]
    fn any_text_as_a_signature_or_key_never_panics(sig in "\\PC{0,200}", key in "\\PC{0,120}") {
        let _ = verify_manifest(b"{}", &sig, &key);
    }
}

proptest! {
    // Key generation and signing cost more: fewer cases.
    #![proptest_config(ProptestConfig { cases: 24, ..ProptestConfig::default() })]

    #[test]
    fn signed_manifests_verify_and_any_changed_byte_is_refused(
        m in manifest(),
        flip in any::<prop::sample::Index>(),
        bit in 0u8..8,
    ) {
        let key = TestKey::new();
        let json = m.to_json();
        let sig = key.sign(json.as_bytes());
        prop_assert_eq!(verify_manifest(json.as_bytes(), &sig, &key.public), Ok(m));
        let mut changed = json.into_bytes();
        let at = flip.index(changed.len());
        changed[at] ^= 1 << bit;
        prop_assert_eq!(verify_manifest(&changed, &sig, &key.public), Err(UpdateError::BadSignature));
    }

    #[test]
    fn a_changed_signature_is_refused(m in manifest(), flip in any::<prop::sample::Index>(), bit in 0u8..8) {
        let key = TestKey::new();
        let json = m.to_json();
        let mut sig = key.sign(json.as_bytes()).into_bytes();
        let at = flip.index(sig.len());
        sig[at] ^= 1 << bit;
        // A changed untrusted comment is not covered by the signature (that
        // is minisign's design); every other change must be refused.
        let comment_end = sig.iter().position(|&b| b == b'\n').unwrap_or(0);
        if let Ok(text) = String::from_utf8(sig)
            && at > comment_end
        {
            prop_assert!(verify_manifest(json.as_bytes(), &text, &key.public).is_err());
        }
    }
}
