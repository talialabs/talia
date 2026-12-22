//! The rules of the stored values and files (`SecretRequests.ts`).

use std::fs::{self, File};
use std::os::unix::fs::PermissionsExt as _;
use std::sync::Arc;
use std::time::{Duration, UNIX_EPOCH};

use talia_contracts_rpc::SecretRequestFailureReason as Reason;
use talia_prims::SeededRandom;
use talia_provider::Secret;
use tempfile::TempDir;

use super::vault::{TTL_MS, Vault};
use super::{SecretError, pasted_item};

const THREAD: &str = "t-running";
const NOW: i64 = 1_800_000_000_000;

/// A vault with the salt of the recording (`TaliaMcpSecrets.test.ts`).
fn vault() -> (TempDir, Vault) {
    let directory = tempfile::tempdir().unwrap();
    let secrets = directory.path().join("secrets");
    fs::create_dir(&secrets).unwrap();
    let salt: Vec<u8> = (0..32).collect();
    fs::write(secrets.join("secret-request-salt.bin"), salt).unwrap();
    let vault = open(&directory);
    (directory, vault)
}

fn open(directory: &TempDir) -> Vault {
    Vault::new(directory.path(), Arc::new(SeededRandom::from_number(7)))
}

fn item(id: &str) -> String {
    format!("turn-item:secret-request:{THREAD}:run%3At-running%3A1%3A{id}")
}

fn value(vault: &Vault, reference: &str, project: &str, now: i64) -> Result<String, Reason> {
    let secret = vault.consume(reference, project, now)?;
    Ok(secret.reveal().to_owned())
}

/// The names left in the secret store, without the salt.
fn stored(directory: &TempDir) -> Vec<String> {
    let entries = fs::read_dir(directory.path().join("secrets")).unwrap();
    let names = entries.map(|entry| entry.unwrap().file_name().into_string().unwrap());
    let mut names: Vec<String> = names
        .filter(|name| name.starts_with("secret-request-") && name != "secret-request-salt.bin")
        .collect();
    names.sort();
    names
}

#[test]
fn refs_and_file_names_are_upstreams() {
    let (_directory, vault) = vault();
    for (item, field, name) in [
        (item("ref"), None, "e15b67c6a07bd9fd59a9a6648c8d9619"),
        (item("file"), None, "f80d5fa3b813a78e309c648cf575e143"),
        (
            item("fields"),
            Some("email"),
            "0eb41220a270b42606a254d59e088f3f",
        ),
        (
            item("fields"),
            Some("password"),
            "b1cd81cae502970748588a6454d7c3b2",
        ),
        (
            pasted_item("namespace-talia", "pasted"),
            None,
            "fb5336093cb545fd8514a15564f03b5a",
        ),
    ] {
        let reference = vault.reference(THREAD, &item, field).unwrap();
        assert_eq!(reference, format!("secret-ref:{name}"), "{item} {field:?}");
    }
}

#[test]
fn a_salt_is_made_once() {
    let directory = tempfile::tempdir().unwrap();
    let first = open(&directory).reference(THREAD, "item", None).unwrap();
    let salt = fs::read(directory.path().join("secrets/secret-request-salt.bin")).unwrap();
    assert_eq!(salt.len(), 32);
    // A server started again makes the same refs.
    assert_eq!(
        open(&directory).reference(THREAD, "item", None).unwrap(),
        first
    );
}

#[test]
fn a_ref_is_used_once_by_its_project_and_in_time() {
    let (directory, vault) = vault();
    let secret = Secret::new("s3cret".to_owned());
    let reference = vault.reference(THREAD, "a", None).unwrap();
    for bad in [
        "",
        "secret-ref:",
        "secret-ref:../x",
        &reference[..reference.len() - 1],
    ] {
        assert_eq!(
            value(&vault, bad, "p", NOW),
            Err(Reason::InvalidRef),
            "{bad}"
        );
    }
    assert_eq!(
        value(&vault, &reference, "p", NOW),
        Err(Reason::RefUnavailable)
    );

    vault.put(&reference, "p", &secret, NOW).unwrap();
    assert!(vault.holds(&reference));
    // Another project's use does not take it away.
    assert_eq!(
        value(&vault, &reference, "q", NOW),
        Err(Reason::RefUnavailable)
    );
    assert_eq!(
        value(&vault, &reference, "p", NOW + TTL_MS).unwrap(),
        "s3cret"
    );
    assert_eq!(
        value(&vault, &reference, "p", NOW),
        Err(Reason::RefUnavailable)
    );

    vault.put(&reference, "p", &secret, NOW).unwrap();
    let late = value(&vault, &reference, "p", NOW + TTL_MS + 1);
    assert_eq!(late, Err(Reason::RefExpired));
    assert_eq!(stored(&directory), Vec::<String>::new());
}

#[test]
fn a_ref_that_cannot_be_deleted_is_not_handed_out() {
    let (directory, vault) = vault();
    let reference = vault.reference(THREAD, "a", None).unwrap();
    vault
        .put(&reference, "p", &Secret::new("s".to_owned()), NOW)
        .unwrap();
    let secrets = directory.path().join("secrets");
    let mode = |mode| fs::set_permissions(&secrets, fs::Permissions::from_mode(mode)).unwrap();
    mode(0o500);
    // Whoever may write anywhere can delete it all the same.
    if File::create(secrets.join("probe")).is_err() {
        assert_eq!(
            value(&vault, &reference, "p", NOW),
            Err(Reason::ConsumeFailed)
        );
    }
    mode(0o700);
}

#[test]
fn a_file_is_written_once_and_only_its_owner_reads_it() {
    let (directory, vault) = vault();
    let reference = vault.reference(THREAD, "a", None).unwrap();
    assert_eq!(
        vault.deliver(&reference, "p", NOW),
        Err(Reason::RefUnavailable)
    );
    vault
        .put(&reference, "p", &Secret::new("first".to_owned()), NOW)
        .unwrap();
    let file = vault.deliver(&reference, "p", NOW).unwrap();
    assert_eq!(fs::read_to_string(&file).unwrap(), "first");
    let mode = |path: &std::path::Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&file), 0o600);
    assert_eq!(mode(file.parent().unwrap()), 0o700);
    assert_eq!(stored(&directory), Vec::<String>::new());

    // A retry gets the file the first call wrote, and finishes the removal.
    vault
        .put(&reference, "p", &Secret::new("second".to_owned()), NOW)
        .unwrap();
    assert_eq!(vault.deliver(&reference, "p", NOW).unwrap(), file);
    assert_eq!(fs::read_to_string(&file).unwrap(), "first");
    assert_eq!(stored(&directory), Vec::<String>::new());

    // A pasted value never replaces what a command may be reading.
    let pasted = vault.reference(THREAD, "b", None).unwrap();
    let written = vault
        .paste(&pasted, &Secret::new("one".to_owned()))
        .unwrap();
    let again = vault
        .paste(&pasted, &Secret::new("two".to_owned()))
        .unwrap();
    assert_eq!(written, again);
    assert_eq!(fs::read_to_string(again).unwrap(), "one");
}

#[test]
fn a_file_is_not_written_through_a_link_someone_left() {
    let (directory, vault) = vault();
    let reference = vault.reference(THREAD, "a", None).unwrap();
    let files = directory.path().join("secrets/files");
    fs::create_dir(&files).unwrap();
    let name = reference.strip_prefix("secret-ref:").unwrap();
    let elsewhere = directory.path().join("elsewhere");
    std::os::unix::fs::symlink(&elsewhere, files.join(format!("{name}.partial"))).unwrap();
    let file = vault
        .paste(&reference, &Secret::new("v".to_owned()))
        .unwrap();
    assert!(!elsewhere.exists());
    assert_eq!(fs::read_to_string(file).unwrap(), "v");
}

#[test]
fn what_nobody_used_in_time_is_deleted() {
    let (directory, vault) = vault();
    let secret = Secret::new("s".to_owned());
    let old = vault.reference(THREAD, "old", None).unwrap();
    let new = vault.reference(THREAD, "new", None).unwrap();
    vault.put(&old, "p", &secret, NOW).unwrap();
    vault.put(&new, "p", &secret, NOW + 1).unwrap();
    let secrets = directory.path().join("secrets");
    let broken = format!("secret-request-{}.bin", "0".repeat(32));
    fs::write(secrets.join(&broken), "not JSON").unwrap();
    fs::write(secrets.join("secret-request-other.bin"), "kept").unwrap();

    let files = secrets.join("files");
    fs::create_dir(&files).unwrap();
    let written = |name: &str, at: i64| {
        let file = File::create(files.join(name)).unwrap();
        let at = UNIX_EPOCH + Duration::from_millis(u64::try_from(at).unwrap());
        file.set_modified(at).unwrap();
    };
    written(&"a".repeat(32), NOW);
    written(&format!("{}.partial", "b".repeat(32)), NOW);
    written(&"c".repeat(32), NOW + 1);
    written("notes", NOW);

    vault.sweep(NOW + TTL_MS + 1);
    let name = new.strip_prefix("secret-ref:").unwrap();
    assert_eq!(
        stored(&directory),
        [
            format!("secret-request-{name}.bin"),
            "secret-request-other.bin".to_owned()
        ]
    );
    let mut left: Vec<String> = fs::read_dir(&files)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    left.sort();
    assert_eq!(left, ["c".repeat(32), "notes".to_owned()]);
}

#[test]
fn failures_are_in_upstreams_words() {
    let fixture = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/wire/secret-tools.json"
    );
    let fixture = fs::read_to_string(fixture).unwrap();
    let fixture: serde_json::Value = serde_json::from_str(&fixture).unwrap();
    let calls = fixture["calls"].as_array().unwrap();
    let answers = calls
        .iter()
        .flat_map(|call| ["answers", "after"].map(|key| call[key].as_array()))
        .flatten()
        .chain(fixture["orphan"]["answers"].as_array())
        .flatten();
    let mut seen = 0;
    for answer in answers.filter(|answer| answer["error"].is_object()) {
        let error = &answer["error"];
        let error = SecretError {
            reason: serde_json::from_value(error["reason"].clone()).unwrap(),
            provider: error["provider"].as_str().map(str::to_owned),
        };
        assert_eq!(error.to_string(), answer["message"]);
        seen += 1;
    }
    assert!(seen > 10, "{seen}");
}
