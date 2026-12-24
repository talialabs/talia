//! "Open in …" over SSH, against what the web app's own code answers
//! (`../upstream/remote_open.mjs`).

use std::ffi::OsString;

use serde_json::{Value, json};
use talia_native_client::remote_open::{self, Host, Reach};
use talia_native_client::ssh::Target;

const EXPECTED: &str = include_str!("../upstream/expected/remote_open.json");

fn expected() -> Value {
    serde_json::from_str(EXPECTED).expect("the expectations are JSON")
}

fn text(value: &Value) -> Option<String> {
    value.as_str().map(str::to_owned)
}

#[test]
fn the_link_of_an_editor_over_ssh_is_the_web_apps() {
    let all = expected();
    let cases = all["urls"].as_array().expect("the links");
    assert!(cases.len() > 80);
    for case in cases {
        let host = Host {
            name: text(&case["host"]).expect("a host"),
            username: text(&case["username"]),
        };
        let made = remote_open::url(
            case["editor"].as_str().expect("an editor"),
            &host,
            case["path"].as_str().expect("a path"),
            case["isFile"] == true,
        );
        assert_eq!(made, text(&case["url"]), "{case}");
    }
}

#[test]
fn whom_the_link_is_for_is_as_the_web_app_says() {
    let all = expected();
    for case in all["hosts"].as_array().expect("the hosts") {
        let target = case["alias"].as_str().map(|alias| Target {
            alias: alias.to_owned(),
            hostname: "unused".to_owned(),
            username: text(&case["username"]),
            port: None,
        });
        let config = json!({ "remoteOpenTargets": case["advertised"] });
        let made = remote_open::reach(false, target.as_ref(), "http://far:3773", &config);
        let state = &case["state"];
        let web = match state["mode"].as_str() {
            Some("remote-links") => Reach::Over(Host {
                name: text(&state["host"]["host"]).expect("a host"),
                username: text(&state["host"]["username"]),
            }),
            Some("remote-unavailable") => Reach::Nowhere,
            _ => Reach::Here,
        };
        assert_eq!(made, web, "{case}");
    }
}

#[test]
fn a_server_of_this_computer_opens_its_own_editors() {
    let config = json!({ "remoteOpenTargets": [{ "kind": "mdns", "host": "tower.local" }] });
    let target = Target {
        alias: "tower".to_owned(),
        hostname: "tower".to_owned(),
        username: None,
        port: None,
    };
    let near = |here, target, origin, config| remote_open::reach(here, target, origin, config);
    // Its files are this computer's, whatever else is known of it.
    assert_eq!(
        near(true, Some(&target), "http://far:3773", &config),
        Reach::Here
    );
    // Nothing is known before the server has said what it is.
    assert_eq!(
        near(false, Some(&target), "http://far:3773", &Value::Null),
        Reach::Here
    );
    assert_eq!(
        near(false, None, "http://127.0.0.1:3773", &config),
        Reach::Here
    );
    // Over SSH the app connects to a door on this computer, which says nothing of where it goes.
    assert!(matches!(
        near(false, Some(&target), "http://127.0.0.1:3773", &config),
        Reach::Over(Host { name, .. }) if name == "tower"
    ));
}

#[test]
fn no_name_that_ssh_would_take_for_an_option_goes_into_a_link() {
    let host = |name: &str, username: Option<&str>| Host {
        name: name.to_owned(),
        username: username.map(str::to_owned),
    };
    // `{"hostName":"-o"}` in hex, which an extension reads back.
    let object = "7b22686f73744e616d65223a222d6f227d";
    for editor in ["vscode", "zed", "idea"] {
        for bad in [
            host(object, None),
            host("tower", Some(object)),
            host(r"\x2doProxyCommand=touch", None),
            host("-oProxyCommand=touch", None),
            host("tower", Some("-oProxyCommand=touch")),
            host("to wer", None),
            host("tower\n", None),
            host("tower", Some("sam\u{0}")),
            host("", None),
            host("tower", Some("")),
        ] {
            assert_eq!(
                remote_open::url(editor, &bad, "/srv/a", false),
                None,
                "{bad:?}"
            );
        }
    }
    // A Windows domain's user is a name like any other.
    let domain = host("tower", Some(r"WORK\sam"));
    assert!(remote_open::url("vscode", &domain, "/srv/a", false).is_some());
    // A folder's name is only ever part of the link: it cannot end it or begin an option.
    let url = remote_open::url(
        "vscode",
        &host("tower", None),
        "/srv/-x ?&#$(touch a)",
        false,
    )
    .expect("a link");
    assert!(
        url.starts_with("vscode://vscode-remote/ssh-remote+tower/srv/-x%20%3F%26%23%24(touch%20a)")
    );
    let (program, arguments) = remote_open::command(&url);
    let opens = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    assert_eq!((program, arguments), (opens, vec![OsString::from(url)]));
}

#[cfg(unix)]
#[test]
fn the_editors_of_this_computer_are_those_on_its_path() {
    use std::os::unix::fs::PermissionsExt as _;

    let folder = tempfile::tempdir().expect("a folder");
    let program = |name: &str, mode: u32| {
        let file = folder.path().join(name);
        std::fs::write(&file, "").expect("written");
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(mode)).expect("set");
    };
    program("zeditor", 0o755);
    program("webstorm", 0o755);
    // Not a program.
    program("cursor", 0o644);
    let path = folder.path().as_os_str();
    let ids = |path| -> Vec<&str> {
        let found = remote_open::installed(path);
        found.iter().map(|(id, _)| *id).collect()
    };
    let found = ids(Some(path));
    assert!(
        found.contains(&"zed") && found.contains(&"webstorm"),
        "{found:?}"
    );
    assert!(!found.contains(&"cursor") || cfg!(target_os = "macos"));
    if !cfg!(target_os = "macos") {
        assert_eq!(ids(None), ["vscode"]);
    }
}
