use std::time::Duration;

use super::*;
use crate::access::Extent;
use crate::store::{Session, Store};

fn file(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

#[test]
fn the_program_beside_the_app_goes_before_the_installed_one() {
    let home = tempfile::tempdir().unwrap();
    let app = home.path().join("bundle/talia-native");
    assert_eq!(program(Some(&app), home.path()), None);

    let installed = home.path().join(".local/share/talia-app/talia");
    file(&installed, "");
    assert_eq!(program(Some(&app), home.path()), Some(installed));

    let beside = home.path().join("bundle/talia");
    file(&beside, "");
    assert_eq!(program(Some(&app), home.path()), Some(beside));
}

#[test]
fn the_wait_doubles_and_then_there_is_none() {
    let waits: Vec<_> = (1..=TRIES)
        .map(|failed| restart_after(failed, FIRST_DELAY))
        .collect();
    let millis = |millis| Some(Duration::from_millis(millis));
    assert_eq!(
        waits,
        [millis(500), millis(1000), millis(2000), millis(4000), None]
    );
    assert_eq!(
        restart_after(4, Duration::from_secs(8)),
        Some(LONGEST_DELAY)
    );
}

#[test]
fn a_service_is_one_of_this_data_folder() {
    let home = tempfile::tempdir().unwrap();
    let base = home.path().join(".talia");
    assert!(!service_installed(home.path(), None, &base));

    let unit = home.path().join(".config/systemd/user/talia.service");
    // As `talia service install` writes it.
    let written =
        |folder: &str| format!("ExecStart=\"talia\" \"serve\" \"--base-dir\" \"{folder}\"\n");
    let folder = base.display().to_string();
    // Another folder, whose name begins or ends the same.
    for other in [
        format!("{folder}-dev"),
        format!("{folder}/inside"),
        format!("/other{folder}"),
    ] {
        file(&unit, &written(&other));
        assert!(!service_installed(home.path(), None, &base), "{other}");
    }
    file(
        &unit,
        &format!("ExecStart=talia serve --base-dir={folder}/\n"),
    );
    assert!(service_installed(home.path(), None, &base));
    let percent = home.path().join("50%");
    file(
        &unit,
        &written(&percent.display().to_string().replace('%', "%%")),
    );
    assert!(service_installed(home.path(), None, &percent));
    file(&unit, &written(&folder));
    assert!(service_installed(home.path(), None, &base));
    assert!(!service_installed(
        home.path(),
        None,
        &home.path().join("other")
    ));
    // systemd's units are where `XDG_CONFIG_HOME` says.
    assert!(!service_installed(home.path(), Some(home.path()), &base));

    std::fs::remove_file(&unit).unwrap();
    let plist = home
        .path()
        .join("Library/LaunchAgents/dev.talialabs.talia.service.plist");
    file(&plist, &format!("<string>{}</string>", base.display()));
    assert!(service_installed(home.path(), None, &base));
}

#[test]
fn what_is_shown_of_a_server_holds_no_secret() {
    let printed = "talia 1\nPairing URL: http://127.0.0.1:1/pair#token=SECRET\n\
                   App link: talia://SECRET\nToken: SECRET\n";
    assert_eq!(
        pairing_url(printed),
        Some("http://127.0.0.1:1/pair#token=SECRET")
    );
    assert_eq!(shown_lines(printed.lines()), ["talia 1"]);

    let log = "2026-01-01T00:00:00Z  INFO listening\n\
               2026-01-01T00:00:01Z ERROR the port is taken\n\
               2026-01-01T00:00:02Z ERROR the port is taken\n\
               2026-01-01T00:00:03Z ERROR bad token abc\n";
    assert_eq!(log_errors(log), ["the port is taken"]);

    let many: Vec<String> = (0..20).map(|number| format!("line {number}")).collect();
    let shown = shown_lines(many.iter().map(String::as_str));
    assert_eq!(shown.first().map(String::as_str), Some("line 14"));
    assert_eq!(shown.len(), 6);
}

#[test]
fn what_is_left_over_of_other_sign_ins() {
    let mut gone = std::process::Command::new("true").spawn().unwrap();
    let ended = gone.id();
    gone.wait().unwrap();
    let made = |session: &str, by: u32| Made {
        by,
        ..Made::here(session)
    };
    // The computer was started anew, and the number is another process's by now.
    let before = Made {
        boot: Some("the run before".to_owned()),
        ..Made::here("before")
    };
    let here = std::process::id();
    let mut marker = Marker {
        replaces: vec!["old".to_owned()],
        made: vec![made("lost", ended), before, made("under way", here)],
        ..Marker::default()
    };
    assert_eq!(marker.left_over("new"), ["old", "lost", "before"]);
    assert_eq!(
        marker.left_over("old"),
        ["lost", "before"],
        "not gone over yet"
    );
    assert_eq!(marker.left_over("lost"), ["old", "before"]);
    assert_eq!(marker.made_here(), ["under way"]);

    marker.went_by("before", Extent::Every, false);
    marker.went_by("under way", Extent::Every, false);
    assert_eq!(marker.made, [made("lost", ended)]);
    assert_eq!(marker.less, Some(false));
    marker.went_by("theirs", Extent::Less, false);
    // What is made in its place has the standard scopes, and is still in the place of one for less.
    marker.went_by("instead", Extent::Standard, false);
    assert_eq!(marker.less, Some(true));
}

#[test]
fn a_server_is_looked_after_when_none_is_saved_or_this_computers_is() {
    let home = tempfile::tempdir().unwrap();
    let store = Store::in_home(home.path());
    assert!(wanted(&store));

    let session = |id: &str| Session {
        origin: "http://127.0.0.1:1".to_owned(),
        environment_id: id.to_owned(),
        label: id.to_owned(),
        token: "token".into(),
    };
    store.save(&session("elsewhere")).unwrap();
    assert!(!wanted(&store));

    let marker = Marker {
        environment_id: Some("here".to_owned()),
        ..Marker::default()
    };
    marker.write(&store).unwrap();
    assert!(!wanted(&store));
    store.save(&session("here")).unwrap();
    assert!(wanted(&store));
    assert_eq!(Marker::read(&store), marker);
}

#[test]
fn a_sign_in_that_is_bound_to_the_key_runs_out_and_is_not_ended() {
    let mut marker = Marker::default();
    marker.went_by("by a link", Extent::Standard, true);
    marker.is_replaced("by a link");
    assert_eq!(marker.left_over("new"), Vec::<String>::new());
    // Any other is ended as ever, also one that followed it.
    marker.is_replaced("older");
    marker.went_by("new", Extent::Every, false);
    marker.is_replaced("new");
    marker.is_replaced("new");
    assert_eq!(marker.left_over("newest"), ["older", "new"]);
}
