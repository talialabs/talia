//! SnapShots on Linux with the compositor, its programs and the session bus stood in: a socket
//! that answers as Niri does, scripts in place of `hyprctl`, `grim` and `niri`, a temporary home,
//! and a bus of this test's own. Nothing of this machine's session is reached.

use std::io::{BufRead as _, BufReader, Write as _};
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use serde_json::{Value, json};
use talia_native_client::snapshot::linux::config::{Desktop, ShortcutConfig};
use talia_native_client::snapshot::linux::edit::Operation;
use talia_native_client::snapshot::linux::{Env, hyprland, keys, niri, setup, shortcut};
use talia_native_client::snapshot::{Ask, Failure};

const PATIENCE: Duration = Duration::from_secs(20);

/// The start of a PNG of this size, which is all that is read of one that needs no resizing.
fn png(width: u32, height: u32) -> Vec<u8> {
    let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
    png.extend(width.to_be_bytes());
    png.extend(height.to_be_bytes());
    png.extend(*b"\x08\x06\0\0\0");
    png
}

fn script(folder: &Path, name: &str, body: &str) {
    let path = folder.join(name);
    std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).expect("write");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).expect("chmod");
}

/// A home, a folder of programs and a folder for pictures, all in one that goes away.
struct Place {
    root: tempfile::TempDir,
    env: Env,
}

impl Place {
    fn new() -> Self {
        let root = tempfile::tempdir().expect("a folder");
        for name in ["bin", "home/.config", "pictures"] {
            std::fs::create_dir_all(root.path().join(name)).expect("a folder");
        }
        let env = Env {
            home: root.path().join("home"),
            tools: Some(root.path().join("bin")),
            ..Env::default()
        };
        Self { root, env }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.root.path().join(name)
    }

    fn program(&self, name: &str, body: &str) {
        script(&self.path("bin"), name, body);
    }

    fn write(&self, name: &str, text: &str) -> PathBuf {
        let path = self.path(name);
        std::fs::create_dir_all(path.parent().expect("a folder")).expect("folders");
        std::fs::write(&path, text).expect("write");
        path
    }

    fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.path(name)).unwrap_or_default()
    }

    fn ask(&self, not_process: Option<u32>) -> Ask {
        Ask {
            folder: self.path("pictures"),
            id: "window-1".to_owned(),
            running: Arc::new(AtomicBool::new(true)),
            not_process,
            flash: false,
            text: false,
        }
    }

    fn names(&self, folder: &str) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(self.path(folder))
            .expect("a folder")
            .map(|entry| {
                entry
                    .expect("an entry")
                    .file_name()
                    .into_string()
                    .expect("text")
            })
            .collect();
        names.sort();
        names
    }
}

fn window(title: &str) -> Value {
    json!({
        "id": 5, "pid": 100, "title": title, "app_id": "org.example.Notes",
        "layout": { "window_size": [800, 600] },
    })
}

/// A compositor that answers as Niri does. `after` is the focused window's title once the picture
/// is taken. What it was asked to focus is kept.
fn fake_niri(socket: &Path, version: &'static str, after: &'static str) -> Arc<Mutex<Vec<u64>>> {
    let listener = UnixListener::bind(socket).expect("a socket");
    let focused = Arc::new(Mutex::new(Vec::new()));
    let stream_of_events: Arc<Mutex<Option<UnixStream>>> = Arc::default();
    let kept = Arc::clone(&focused);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { return };
            let mut line = String::new();
            let mut reader = BufReader::new(stream.try_clone().expect("a stream"));
            if reader.read_line(&mut line).is_err() {
                continue;
            }
            let request: Value = serde_json::from_str(&line).expect("json");
            let shot = &request["Action"]["ScreenshotWindow"];
            let reply = if request == "Version" {
                json!({ "Version": version })
            } else if request == "EventStream" {
                writeln!(stream, "{}", json!({ "Ok": "Handled" })).ok();
                writeln!(stream, "{}", json!({ "WindowsChanged": { "windows": [] } })).ok();
                *stream_of_events.lock().expect("a lock") = Some(stream);
                continue;
            } else if request == "FocusedWindow" {
                json!({ "FocusedWindow": window("Shopping") })
            } else if let Some(path) = shot["path"].as_str() {
                assert_eq!(shot["id"], 5);
                assert_eq!(shot["show_pointer"], false);
                std::fs::write(path, png(800, 600)).expect("a picture");
                if let Some(events) = stream_of_events.lock().expect("a lock").as_mut() {
                    let done = json!({ "ScreenshotCaptured": { "path": path } });
                    writeln!(events, "{done}").ok();
                }
                json!("Handled")
            } else if request == "Windows" {
                let mut own = window("talia");
                own["id"] = 9.into();
                own["pid"] = 42.into();
                json!({ "Windows": [window(after), own] })
            } else if let Some(id) = request["Action"]["FocusWindow"]["id"].as_u64() {
                kept.lock().expect("a lock").push(id);
                json!("Handled")
            } else {
                writeln!(stream, "{}", json!({ "Err": "not known" })).ok();
                continue;
            };
            writeln!(stream, "{}", json!({ "Ok": reply })).ok();
        }
    });
    focused
}

#[test]
fn niri_takes_the_focused_window() {
    let mut place = Place::new();
    let socket = place.path("niri.sock");
    let focused = fake_niri(&socket, "25.11 (abc)", "Shopping");
    place.env.current_desktop = "niri".to_owned();
    place.env.niri_socket = Some(socket);
    assert_eq!(niri::check(&place.env), Ok(()));

    let taken = niri::take(&place.env, &place.ask(Some(42))).expect("a picture");
    assert_eq!(taken.png, png(800, 600));
    assert_eq!(taken.window_title, "Shopping");
    assert_eq!(taken.app_name, "org.example.Notes");
    assert_eq!(taken.app_identifier.as_deref(), Some("org.example.Notes"));
    assert_eq!(*focused.lock().expect("a lock"), [9]);
    // The folder of the picture is gone.
    assert_eq!(place.names("pictures"), Vec::<String>::new());
}

#[test]
fn a_window_that_changed_gives_no_words_and_an_old_niri_is_said() {
    let mut place = Place::new();
    let socket = place.path("niri.sock");
    let focused = fake_niri(&socket, "25.08", "Another");
    place.env.current_desktop = "niri".to_owned();
    place.env.niri_socket = Some(socket);
    assert_eq!(
        niri::check(&place.env),
        Err("SnapShots require Niri 25.11 or newer.".to_owned())
    );
    let taken = niri::take(&place.env, &place.ask(None)).expect("a picture");
    assert_eq!(taken.window_title, "Active window");
    assert_eq!(taken.app_name, "Active window");
    assert_eq!(taken.app_identifier, None);
    assert!(focused.lock().expect("a lock").is_empty());
}

/// `hyprctl` and `grim` as scripts; what `hyprctl` was told to do is kept in `asked`.
fn fake_hyprland(place: &Place, locked: bool) {
    let window = json!({
        "address": "0x55", "pid": 100, "title": "Shopping", "class": "notes",
        "at": [10, 20], "size": [640, 480], "mapped": true, "hidden": false,
    });
    place.write("window.json", &window.to_string());
    std::fs::write(place.path("picture.png"), png(640, 480)).expect("a picture");
    let root = place.root.path().display();
    place.program(
        "hyprctl",
        &format!(
            r#"echo "$*" >> '{root}/asked'
case "$*" in
  "-j locked") echo '{{"locked":{locked}}}' ;;
  "-j activewindow") cat '{root}/window.json' ;;
esac"#
        ),
    );
    place.program(
        "grim",
        &format!(r#"echo "grim $1 $2" >> '{root}/asked'; cp '{root}/picture.png' "$3""#),
    );
}

#[test]
fn hyprland_takes_the_part_of_the_screen_the_window_is_on() {
    let place = Place::new();
    fake_hyprland(&place, false);
    let taken = hyprland::take(&place.env, &place.ask(Some(42))).expect("a picture");
    assert_eq!(taken.png, png(640, 480));
    assert_eq!(
        (taken.window_title.as_str(), taken.app_name.as_str()),
        ("Shopping", "notes")
    );
    assert_eq!(
        place.read("asked").lines().collect::<Vec<_>>(),
        [
            "-j locked",
            "-j activewindow",
            "grim -g 10,20 640x480",
            "-j activewindow",
            "dispatch focuswindow pid:42",
        ]
    );
    assert_eq!(place.names("pictures"), Vec::<String>::new());
    assert_eq!(
        hyprland::state(&place.env).status,
        setup::HelperStatus::Ready
    );
}

#[test]
fn hyprland_without_grim_or_behind_a_lock_takes_nothing() {
    let place = Place::new();
    assert_eq!(
        hyprland::state(&place.env).status,
        setup::HelperStatus::Error
    );
    fake_hyprland(&place, true);
    let locked = hyprland::take(&place.env, &place.ask(None));
    assert!(matches!(locked, Err(Failure::Refused)), "{locked:?}");
    assert_eq!(place.read("asked"), "-j locked\n");
    std::fs::remove_file(place.path("bin/grim")).expect("remove");
    assert_eq!(
        hyprland::state(&place.env).status,
        setup::HelperStatus::NotInstalled
    );
    let without = hyprland::take(&place.env, &place.ask(None));
    assert!(matches!(without, Err(Failure::Setup(_))), "{without:?}");
}

/// `niri validate`, which refuses a file that says `REFUSE`.
fn fake_validator(place: &Place) {
    let root = place.root.path().display();
    place.program(
        "niri",
        &format!(r#"echo "$1 $2 ${{3##*/}}" >> '{root}/asked'; ! grep -q REFUSE "$3""#),
    );
}

#[test]
fn a_niri_config_is_saved_through_its_link_with_the_old_one_kept() {
    let place = Place::new();
    fake_validator(&place);
    let before = "binds {\n    Mod+Q { close-window; }\n}\n";
    let target = place.write("dotfiles/niri.kdl", before);
    std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o640)).expect("chmod");
    let chosen = place.path("home/.config/niri/config.kdl");
    std::fs::create_dir_all(chosen.parent().expect("a folder")).expect("folders");
    symlink(&target, &chosen).expect("a link");

    let mut config = ShortcutConfig::new(place.env.clone());
    let preview = config
        .preview(Desktop::Niri, &chosen, Operation::Install, None, "one")
        .expect("a preview");
    assert_eq!(preview.before, before);
    assert!(preview.after.contains("Ctrl+Shift+2 repeat=false"));
    assert_eq!(
        preview.resolved_path,
        std::fs::canonicalize(&target).expect("there")
    );
    // Nothing is written by looking.
    assert_eq!(place.read("dotfiles/niri.kdl"), before);
    assert!(config.apply("other", Desktop::Niri).is_err());
    assert!(config.apply("one", Desktop::Hyprland).is_err());

    let applied = config.apply("one", Desktop::Niri).expect("saved");
    assert_eq!(place.read("dotfiles/niri.kdl"), preview.after);
    let backup = applied.backup_path.expect("the old one");
    assert_eq!(std::fs::read_to_string(backup).expect("kept"), before);
    assert!(
        std::fs::symlink_metadata(&chosen)
            .expect("there")
            .is_symlink()
    );
    let mode = std::fs::metadata(&target)
        .expect("there")
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o640);
    assert_eq!(
        place.names("dotfiles"),
        ["niri.kdl", "niri.kdl.talia-capture-backup-one"]
    );
    assert_eq!(place.names("home/.config/niri"), ["config.kdl"]);
    assert!(
        place
            .read("asked")
            .starts_with("validate --config .talia-capture-one.tmp")
    );
    // A preview is for one saving.
    assert!(config.apply("one", Desktop::Niri).is_err());
}

#[test]
fn a_config_that_niri_refuses_or_that_changed_meanwhile_is_left_alone() {
    let place = Place::new();
    fake_validator(&place);
    let before = "// REFUSE\n";
    let chosen = place.write("home/.config/niri/config.kdl", before);
    let mut config = ShortcutConfig::new(place.env.clone());
    config
        .preview(Desktop::Niri, &chosen, Operation::Install, None, "one")
        .expect("a preview");
    let refused = config.apply("one", Desktop::Niri).expect_err("refused");
    assert!(refused.0.contains("couldn't validate"), "{refused}");
    assert_eq!(place.read("home/.config/niri/config.kdl"), before);
    assert_eq!(place.names("home/.config/niri"), ["config.kdl"]);

    std::fs::write(&chosen, "\n").expect("write");
    config
        .preview(Desktop::Niri, &chosen, Operation::Install, None, "two")
        .expect("a preview");
    std::fs::write(&chosen, "// edited\n").expect("write");
    let changed = config.apply("two", Desktop::Niri).expect_err("changed");
    assert!(
        changed.0.contains("changed since this preview"),
        "{changed}"
    );
    assert_eq!(place.read("home/.config/niri/config.kdl"), "// edited\n");
    assert_eq!(place.names("home/.config/niri"), ["config.kdl"]);
}

#[test]
fn keys_that_another_file_or_hyprland_holds_are_refused() {
    let place = Place::new();
    let chosen = place.write("home/.config/niri/config.kdl", "include \"more.kdl\"\n");
    place.write(
        "home/.config/niri/more.kdl",
        "binds {\n    Ctrl+Shift+2 { close-window; }\n}\n",
    );
    let mut config = ShortcutConfig::new(place.env.clone());
    let held = config
        .preview(Desktop::Niri, &chosen, Operation::Install, None, "one")
        .expect_err("held");
    assert!(held.0.contains("is already used in"), "{held}");

    let conf = place.write("home/.config/hypr/hyprland.conf", "monitor = , preferred\n");
    let root = place.root.path().display();
    place.program(
        "hyprctl",
        &format!(
            r#"echo "$*" >> '{root}/asked'
case "$*" in
  "-j binds") cat '{root}/binds.json' ;;
  configerrors) cat '{root}/errors' 2>/dev/null ;;
esac
true"#
        ),
    );
    let used = json!([{ "modmask": 5, "key": "2", "dispatcher": "exec", "arg": "other" }]);
    place.write("binds.json", &used.to_string());
    let held = config
        .preview(Desktop::Hyprland, &conf, Operation::Install, None, "two")
        .expect_err("held");
    assert_eq!(
        held.0,
        "Ctrl+Shift+2 is already used by Hyprland. Choose another shortcut."
    );

    place.write("binds.json", "[]");
    place.write("errors", "line 1: something\n");
    let preview = config
        .preview(Desktop::Hyprland, &conf, Operation::Install, None, "three")
        .expect("a preview");
    assert!(preview.after.contains(&format!(
        "bind = CTRL SHIFT, 2, global, {}:capture-window",
        talia_native_client::snapshot::linux::APP_ID
    )));
    let applied = config.apply("three", Desktop::Hyprland).expect("saved");
    assert!(applied.warning.is_some());
    assert!(place.read("asked").ends_with("reload\nconfigerrors\n"));
}

/// A `dbus-daemon` of this test's own; no service is started by it, and it ends with the test.
struct Bus {
    daemon: Child,
    address: String,
}

impl Bus {
    fn new(folder: &Path) -> Option<Self> {
        let config = folder.join("bus.conf");
        let text = format!(
            r#"<busconfig>
  <type>session</type>
  <listen>unix:dir={}</listen>
  <policy context="default">
    <allow send_destination="*" eavesdrop="true"/>
    <allow eavesdrop="true"/>
    <allow own="*"/>
  </policy>
</busconfig>"#,
            folder.display()
        );
        std::fs::write(&config, text).expect("write");
        let mut daemon = Command::new("dbus-daemon")
            .arg(format!("--config-file={}", config.display()))
            .args(["--nofork", "--print-address"])
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .stdout(Stdio::piped())
            .spawn()
            .ok()?;
        let mut address = String::new();
        let out = daemon.stdout.take().expect("piped");
        BufReader::new(out)
            .read_line(&mut address)
            .expect("an address");
        let address = address.trim().to_owned();
        Some(Self { daemon, address })
    }

    /// The call a compositor's binding makes.
    fn press(&self) -> bool {
        Command::new("gdbus")
            .args(["call", "--address", &self.address, "--dest"])
            .arg("dev.talialabs.talia.native.SnapShot")
            .args(["--object-path", "/dev/talialabs/talia/SnapShot"])
            .args(["--method", "dev.talialabs.talia.SnapShot.Capture"])
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|status| status.success())
    }
}

impl Drop for Bus {
    fn drop(&mut self) {
        self.daemon.kill().ok();
        self.daemon.wait().ok();
    }
}

#[test]
fn the_niri_binding_reaches_the_app_on_the_bus() {
    let mut place = Place::new();
    let Some(bus) = Bus::new(place.root.path()) else {
        eprintln!("no dbus-daemon here: not tried");
        return;
    };
    place.env.bus = Some(bus.address.clone());
    place.env.current_desktop = "niri".to_owned();
    place.env.niri_socket = Some(place.path("niri.sock"));
    let chord = keys::parse("ctrl+shift+2").expect("a chord");
    let listen = || {
        let (send, receive) = mpsc::channel();
        let send = Mutex::new(send);
        let listener = shortcut::listen(
            &place.env,
            &chord,
            Arc::new(move |event| {
                send.lock().expect("a lock").send(event).ok();
            }),
        );
        (listener, receive)
    };
    let registered = |event: shortcut::Event| match event {
        shortcut::Event::State(state) => state.action_registered,
        shortcut::Event::Pressed => None,
    };
    let (listener, events) = listen();
    let first = events.recv_timeout(PATIENCE).expect("a state");
    assert_eq!(registered(first), Some(true));
    assert!(bus.press(), "the call was refused");
    assert_eq!(events.recv_timeout(PATIENCE), Ok(shortcut::Event::Pressed));

    // Another talia does not take the name from the first.
    let (_second, second_events) = listen();
    let said = second_events.recv_timeout(PATIENCE).expect("a state");
    assert_eq!(registered(said), Some(false));

    // Dropped, nobody answers.
    drop(listener);
    assert_eq!(
        events.recv_timeout(PATIENCE),
        Err(mpsc::RecvTimeoutError::Disconnected)
    );
    assert!(!bus.press());
}
