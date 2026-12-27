//! Which policies let other devices in, and which are not understood: as
//! upstream's desktop app has it (`tests/upstream/policy.mjs`).

use std::fs;
use std::path::PathBuf;

use serde_json::{Value, json};
use talia_prims::ManualClock;
use talia_tailscale::policy::{Places, denial};

const UNUSABLE: &str = "cannot be used";

struct Computer(tempfile::TempDir);

impl Computer {
    fn new() -> Self {
        Self(tempfile::tempdir().expect("a folder"))
    }

    fn file(&self, name: &str) -> PathBuf {
        self.0.path().join(name)
    }

    /// With a `plutil` that gives what the profile holds as it is.
    fn places(&self) -> Places {
        Places {
            file: self.file("policy.json"),
            profile: Some((self.file("profile"), self.file("plutil"))),
        }
    }

    async fn denial(&self) -> Option<String> {
        denial(&self.places(), &ManualClock::default()).await
    }
}

#[tokio::test]
async fn it_reads_a_policy_as_upstream_does() {
    let rows: Vec<Value> =
        serde_json::from_str(include_str!("../upstream/policy.json")).expect("policy.json");
    assert!(rows.len() > 50);
    let computer = Computer::new();
    for row in rows {
        let text = row["text"].as_str().expect("a policy");
        fs::write(computer.file("policy.json"), text).expect("written");
        let said = computer.denial().await;
        if row["usable"] == true {
            assert_eq!(said.as_deref(), row["denied"].as_str(), "{text}");
        } else {
            let said = said.unwrap_or_default();
            assert!(said.contains(UNUSABLE), "{text}: {said}");
        }
    }
}

#[tokio::test]
async fn without_a_policy_nothing_is_denied() {
    assert_eq!(Computer::new().denial().await, None);
}

#[tokio::test]
async fn a_policy_that_cannot_be_read_denies() {
    let computer = Computer::new();
    fs::create_dir(computer.file("policy.json")).expect("a folder in its place");
    let said = computer.denial().await.expect("denied");
    assert!(said.contains("the file cannot be read"), "{said}");
}

#[tokio::test]
async fn a_profile_is_read_with_and_without_its_wrapper() {
    let computer = Computer::new();
    let program = computer.file("plutil");
    fs::write(&program, "#!/bin/sh\nexec cat \"$5\"\n").expect("written");
    let runs = std::os::unix::fs::PermissionsExt::from_mode(0o755);
    fs::set_permissions(&program, runs).expect("set");
    let closed = json!({"schemaVersion": 1, "organization": "Example Corp",
        "limits": {"clients": ["desktop"]}, "PayloadUUID": "x", "_manualProfile": true});
    let wrapped = json!({"Forced": [{"mcx_preference_settings": closed}], "PayloadUUID": "x"});
    for profile in [&closed, &wrapped] {
        fs::write(computer.file("profile"), profile.to_string()).expect("written");
        let said = computer.denial().await.expect("denied");
        assert!(said.starts_with("Example Corp's policy"), "{said}");
    }
    // Two are never mixed.
    let file = json!({"schemaVersion": 1, "organization": "Example Corp"});
    fs::write(computer.file("policy.json"), file.to_string()).expect("written");
    let said = computer.denial().await.expect("denied");
    assert!(said.contains("a policy file as well"), "{said}");
    fs::remove_file(computer.file("policy.json")).expect("removed");
    fs::write(&program, "#!/bin/sh\nexit 1\n").expect("written");
    let said = computer.denial().await.expect("denied");
    assert!(said.contains("the profile cannot be read"), "{said}");
}
