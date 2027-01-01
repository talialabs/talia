//! What is kept, counted, refused and listed.

use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::Path;

use serde_json::Value;
use talia_prims::DateTimeUtc;
use talia_reports::{Circumstances, Draft, FiledBy, Folder, Refusal, version_in};

fn draft(actual: &str) -> Draft {
    Draft {
        kind: "bug".to_owned(),
        place: "approvals".to_owned(),
        subject: None,
        expected: "One command runs.".to_owned(),
        actual: actual.to_owned(),
        steps: "Two approvals wait. Double click on the upper one.".to_owned(),
    }
}

fn around(id: u32, minute: u32, filed_by: FiledBy) -> Circumstances {
    let at = format!("2026-12-24T{:02}:{:02}:00.000Z", minute / 60, minute % 60);
    Circumstances {
        id: format!("report-{id}"),
        now: DateTimeUtc::parse(&at).unwrap(),
        filed_by,
        version: "0.1.0 (abc1234)".to_owned(),
        system: "linux x86_64".to_owned(),
        agent: Some("codex".to_owned()),
        private: vec!["Rocket Launchpad".to_owned()],
    }
}

fn mode(path: &Path) -> u32 {
    std::fs::metadata(path).unwrap().permissions().mode() & 0o777
}

#[test]
fn a_report_is_one_file_only_its_owner_reads() {
    let state = tempfile::tempdir().unwrap();
    let folder = Folder::of(state.path());
    let told = folder
        .file(
            &draft("Both commands of Rocket Launchpad ran."),
            &around(1, 0, FiledBy::Agent),
        )
        .unwrap();
    assert_eq!(told["status"], "kept");
    assert_eq!(told["actual"], "Both commands of [redacted] ran.");
    assert_eq!(
        told["note"],
        "Kept in a folder on this machine. Nothing was sent."
    );

    let file = folder.path().join("report-1.json");
    assert_eq!((mode(&file), mode(folder.path())), (0o600, 0o700));
    let kept: Value = serde_json::from_str(&std::fs::read_to_string(file).unwrap()).unwrap();
    for (key, value) in [
        ("state", "open"),
        ("filedBy", "agent"),
        ("place", "approvals"),
        ("version", "0.1.0 (abc1234)"),
        ("system", "linux x86_64"),
        ("agent", "codex"),
        ("createdAt", "2026-12-24T00:00:00.000Z"),
    ] {
        assert_eq!(kept[key], value, "{key}");
    }
    assert!(!kept.to_string().contains("Rocket"));
}

#[test]
fn the_same_fault_is_counted_once_more() {
    let state = tempfile::tempdir().unwrap();
    let folder = Folder::of(state.path());
    let file = |actual: &str, id, place: &str| {
        let mut draft = draft(actual);
        draft.place = place.to_owned();
        folder
            .file(&draft, &around(id, id, FiledBy::Person))
            .unwrap()
    };
    file("A double click allowed both commands.", 1, "approvals");
    let again = file("Double click allowed both commands!", 2, "approvals");
    assert_eq!(
        (&again["status"], &again["id"]),
        (&"known".into(), &"report-1".into())
    );
    assert_eq!(again["seen"], 2);
    // The second reporter reads their own words, not the first one's.
    assert_eq!(again["actual"], "Double click allowed both commands!");
    // Another place, or other words, is another fault.
    assert_eq!(
        file("A double click allowed both commands.", 3, "diff")["status"],
        "kept"
    );
    assert_eq!(
        file("The card covers the Approve button.", 4, "approvals")["status"],
        "kept"
    );
    let listed = folder.list().unwrap();
    let ids: Vec<&str> = listed
        .reports
        .iter()
        .filter_map(|it| it["id"].as_str())
        .collect();
    assert_eq!(ids, ["report-4", "report-3", "report-1"]);
}

#[test]
fn agents_have_a_limit_and_a_person_has_none() {
    let state = tempfile::tempdir().unwrap();
    let folder = Folder::of(state.path());
    // Repeats count too: an agent in a loop files the same one.
    let file = |id, minute, by| folder.file(&draft("Both of them ran."), &around(id, minute, by));
    for id in 0..10 {
        file(id, id, FiledBy::Agent).unwrap();
    }
    let refused = file(10, 10, FiledBy::Agent).unwrap_err();
    assert!(
        refused.to_string().contains("already filed 10 reports"),
        "{refused}"
    );
    file(11, 11, FiledBy::Person).unwrap();
    file(12, 70, FiledBy::Agent).unwrap();
}

#[test]
fn what_is_no_report_is_refused() {
    let state = tempfile::tempdir().unwrap();
    let folder = Folder::of(state.path());
    let refused = |change: &dyn Fn(&mut Draft)| {
        let mut draft = draft("Both of them ran.");
        change(&mut draft);
        match folder.file(&draft, &around(1, 0, FiledBy::Person)) {
            Err(Refusal::Invalid(why)) => why,
            other => panic!("{other:?}"),
        }
    };
    assert!(refused(&|it| it.kind = "rant".to_owned()).starts_with("The kind must be one of: bug"));
    assert!(refused(&|it| it.place = "/etc".to_owned()).starts_with("The place must be one of"));
    assert!(refused(&|it| it.subject = Some("../x".to_owned())).starts_with("The subject is"));
    assert!(refused(&|it| it.actual = " ".to_owned()).starts_with("Say what you expected"));
    assert!(refused(&|it| it.actual = "x".repeat(301)).contains("300 characters at most"));
    assert!(!folder.path().exists(), "a refused report leaves nothing");
}

#[test]
fn a_foreign_file_is_left_alone() {
    let state = tempfile::tempdir().unwrap();
    let folder = Folder::of(state.path());
    let file = |id| {
        folder.file(
            &draft("Both of them ran."),
            &around(id, id, FiledBy::Person),
        )
    };
    file(1).unwrap();
    std::fs::write(folder.path().join("notes.json"), "mine").unwrap();
    std::fs::write(state.path().join("elsewhere"), "mine").unwrap();
    symlink(
        state.path().join("elsewhere"),
        folder.path().join("report-9.json"),
    )
    .unwrap();
    let listed = folder.list().unwrap();
    assert_eq!((listed.reports.len(), listed.unreadable), (1, 2));
    assert_eq!(file(2).unwrap()["status"], "known");
    // A report is not written through a link.
    symlink(
        state.path().join("elsewhere"),
        folder.path().join(".report-3.new"),
    )
    .unwrap();
    let mut other = draft("Something else entirely went wrong.");
    other.place = "server".to_owned();
    folder
        .file(&other, &around(3, 3, FiledBy::Person))
        .unwrap_err();
    assert_eq!(
        std::fs::read_to_string(state.path().join("elsewhere")).unwrap(),
        "mine"
    );
}

#[test]
fn agents_are_offered_it_until_a_person_switches_it_off() {
    let state = tempfile::tempdir().unwrap();
    let folder = Folder::of(state.path());
    assert!(folder.offered_to_agents());
    folder.offer_to_agents(true).unwrap();
    assert!(!folder.path().exists());
    folder.offer_to_agents(false).unwrap();
    assert!(!folder.offered_to_agents());
    folder.offer_to_agents(true).unwrap();
    assert!(folder.offered_to_agents());
}

#[test]
fn the_version_is_only_a_release_and_a_commit() {
    assert_eq!(version_in("talia abc1234\nweb app def5678\n"), "abc1234");
    assert_eq!(
        version_in("talia abc1234\nrelease 0.1.0-rehearsal.10\n"),
        "0.1.0-rehearsal.10 (abc1234)"
    );
    assert_eq!(
        version_in("talia abc1234\nrelease 0.2.10\n"),
        "0.2.10 (abc1234)"
    );
    assert_eq!(version_in("talia /home/jane\nrelease a b\n"), "unknown");
    assert_eq!(version_in(""), "unknown");
}

/// A report that cannot be public is said why, and the same fault in plain
/// words takes its place.
#[test]
fn a_report_said_anew_in_plain_words_replaces_the_first() {
    let state = tempfile::tempdir().unwrap();
    let folder = Folder::of(state.path());
    let first = "Both commands of the hooli list ran.";
    let told = folder.file(&draft(first), &around(1, 0, FiledBy::Agent));
    let told = told.unwrap();
    assert_eq!(told["canBePublic"], false);
    assert!(told["why"].as_str().unwrap().ends_with(": hooli"), "{told}");

    let anew = "Both commands of the list ran.";
    let told = folder.file(&draft(anew), &around(2, 1, FiledBy::Agent));
    let told = told.unwrap();
    assert_eq!(
        (&told["status"], &told["id"]),
        (&"known".into(), &"report-1".into())
    );
    assert_eq!(told["canBePublic"], true);
    assert!(told.get("why").is_none());
    assert_eq!(folder.list().unwrap().reports[0]["actual"], anew);

    // A worse text does not take the place of a good one.
    folder
        .file(&draft(first), &around(3, 2, FiledBy::Agent))
        .unwrap();
    let kept = folder.list().unwrap().reports;
    assert_eq!((kept.len(), &kept[0]["actual"]), (1, &Value::from(anew)));
}
