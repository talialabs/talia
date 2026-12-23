//! SnapShots with the system stood in: scripts for the Mac's programs, and a bus and portal of
//! the test's own for Linux. No picture of a screen is ever taken here.

use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use talia_native_client::snapshot::mac::{Mac, active_window, smaller};
use talia_native_client::snapshot::{self, Ask, Desktop, Failure};

/// The start of a PNG of this size, which is all that is read of one here.
fn png(width: u32, height: u32) -> Vec<u8> {
    let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
    png.extend(width.to_be_bytes());
    png.extend(height.to_be_bytes());
    png.extend(*b"\x08\x06\0\0\0");
    png
}

fn script(folder: &Path, name: &str, body: &str) -> PathBuf {
    let path = folder.join(name);
    std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).expect("write");
    let runs = std::fs::Permissions::from_mode(0o755);
    std::fs::set_permissions(&path, runs).expect("chmod");
    path
}

fn window(id: u64, pid: u64, app: &str, title: &str, size: (u32, u32)) -> Value {
    json!({
        "id": id, "pid": pid, "app": app, "bundle": format!("test.{app}"), "title": title,
        "x": 0, "y": 0, "width": size.0, "height": size.1, "alpha": 1,
    })
}

#[test]
fn the_window_picked_is_the_one_upstream_picks() {
    let cases = include_str!("../upstream/expected/snapshot_window.json");
    let cases: Vec<Value> = serde_json::from_str(cases).expect("json");
    assert!(cases.len() > 500);
    for case in &cases {
        let windows: Vec<Value> = case["windows"]
            .as_array()
            .expect("windows")
            .iter()
            .map(|w| {
                let mut ours = w["bounds"].clone();
                for name in ["id", "title", "alpha"] {
                    ours[name] = w[name].clone();
                }
                ours["pid"] = 7.into();
                ours
            })
            .collect();
        let printed = json!({ "front": 7, "windows": windows }).to_string();
        let picked = active_window(&printed, None).map(|w| w.id);
        assert_eq!(picked, case["picked"].as_u64(), "{case}");
    }
}

#[test]
fn asked_from_this_app_the_window_behind_it_is_taken() {
    let printed = json!({ "front": 1, "windows": [
        window(10, 1, "talia", "talia", (900, 600)),
        window(20, 2, "Notes", "Shopping", (800, 500)),
        window(21, 2, "Notes", "Older", (800, 500)),
    ] })
    .to_string();
    assert_eq!(active_window(&printed, None).map(|w| w.id), Some(10));
    assert_eq!(active_window(&printed, Some(1)).map(|w| w.id), Some(20));
    let alone = json!({ "front": 1, "windows": [window(10, 1, "talia", "", (9, 9))] }).to_string();
    assert_eq!(active_window(&alone, Some(1)), None);
    assert_eq!(active_window("", None), None);
}

#[test]
fn a_picture_larger_than_its_window_is_brought_down_to_it() {
    assert_eq!(smaller((1600, 1000), (800.0, 500.0)), Some((800, 500)));
    assert_eq!(smaller((800, 500), (800.0, 500.0)), None);
    assert_eq!(smaller((6000, 2000), (5000.0, 1600.0)), Some((2560, 853)));
}

/// The Mac's three programs, each noting what it was called with.
fn mac(folder: &Path, seen: &Value, capture: &str) -> Mac {
    std::fs::write(folder.join("seen.json"), seen.to_string()).expect("write");
    std::fs::write(folder.join("large.png"), png(1600, 1000)).expect("write");
    std::fs::write(folder.join("small.png"), png(800, 500)).expect("write");
    let at = folder.display();
    Mac {
        osascript: script(
            folder,
            "osascript",
            &format!("echo \"$@\" >> {at}/called; cat > {at}/asked; cat {at}/seen.json"),
        ),
        screencapture: script(
            folder,
            "screencapture",
            &format!("echo \"$@\" >> {at}/called; {capture}"),
        ),
        sips: script(
            folder,
            "sips",
            &format!("echo \"$@\" >> {at}/called; cp {at}/small.png \"$4\""),
        ),
    }
}

#[test]
fn a_mac_takes_the_window_by_its_number_and_leaves_no_file() {
    let home = tempfile::tempdir().expect("folder");
    let folder = home.path();
    let seen = json!({ "front": 2, "windows": [window(20, 2, "Notes", "", (800, 500))] });
    let capture = format!(
        "for last; do :; done; cp {}/large.png \"$last\"",
        folder.display()
    );
    let mac = mac(folder, &seen, &capture);
    let ask = Ask {
        folder: folder.to_owned(),
        not_process: Some(1),
    };
    let taken = mac.take(&ask).expect("taken");
    assert_eq!(taken.png, png(800, 500), "brought down to the window");
    assert_eq!(taken.app_name, "Notes");
    assert_eq!(
        taken.window_title, "Notes",
        "a window without a title is named by its app"
    );
    assert_eq!(taken.app_identifier.as_deref(), Some("test.Notes"));
    let called = std::fs::read_to_string(folder.join("called")).expect("called");
    let lines: Vec<&str> = called.lines().collect();
    let [lookup, capture, resize] = lines[..] else {
        panic!("three programs: {called}");
    };
    assert_eq!(lookup, "-l JavaScript -");
    let file = capture
        .strip_prefix("-l 20 -o -x -t png ")
        .expect("capture");
    assert_eq!(resize, format!("-z 500 800 {file}"));
    assert!(Path::new(file).starts_with(folder));
    assert!(!Path::new(file).exists(), "no file is left");
    let asked = std::fs::read_to_string(folder.join("asked")).expect("asked");
    assert!(asked.contains("CGWindowListCopyWindowInfo"));

    let answer = snapshot::answer(&mac, &ask, "2026-01-02T03:04:05.006Z").expect("answer");
    let picture = snapshot::picture(&answer).expect("picture");
    assert_eq!(&*picture.name, "window-2026-01-02T03-04-05.006Z.png");
    assert_eq!(
        picture.source.as_deref(),
        Some(&json!({
            "kind": "snap-shot", "capturedAt": "2026-01-02T03:04:05.006Z",
            "appName": "Notes", "windowTitle": "Notes", "appIdentifier": "test.Notes",
        }))
    );
}

#[test]
fn a_mac_that_cannot_take_it_says_so() {
    let home = tempfile::tempdir().expect("folder");
    let folder = home.path();
    let seen = json!({ "front": 2, "windows": [window(20, 2, "Notes", "x", (800, 500))] });
    let ask = Ask {
        folder: folder.to_owned(),
        not_process: None,
    };
    let failing = mac(folder, &seen, "echo no >&2; exit 1");
    let failure = failing.take(&ask).expect_err("no picture");
    assert!(
        matches!(&failure, Failure::Failed(why) if why.ends_with("no")),
        "{failure:?}"
    );
    assert_eq!(failure.to_string(), "Could not capture the active window.");

    let empty = mac(folder, &json!({ "front": 2, "windows": [] }), "exit 0");
    assert!(matches!(empty.take(&ask), Err(Failure::NoWindow)));
}

#[cfg(not(target_os = "macos"))]
mod portal {
    use std::collections::HashMap;
    use std::io::{BufRead as _, BufReader};
    use std::process::{Child, Command, Stdio};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use rune_dbus::{
        CallContext, Connection, Decoder, EncodedBody, Interface, MatchRule, MethodError,
        ObjectPath, Value, VarDict, dbus_properties,
    };
    use talia_native_client::snapshot::portal::Portal;
    use talia_native_client::snapshot::{Ask, Desktop, Failure};

    const PATH: &str = "/org/freedesktop/portal/desktop";
    const WAIT: Duration = Duration::from_secs(10);

    /// A bus of this test's own.
    struct Bus(Child, String);

    impl Drop for Bus {
        fn drop(&mut self) {
            self.0.kill().ok();
            self.0.wait().ok();
        }
    }

    fn bus(folder: &std::path::Path) -> Option<Bus> {
        let mut child = Command::new("dbus-daemon")
            .args(["--session", "--nofork", "--print-address=1"])
            .arg(format!("--address=unix:path={}/bus", folder.display()))
            .stdout(Stdio::piped())
            .spawn()
            .ok()?;
        let mut address = String::new();
        BufReader::new(child.stdout.take()?)
            .read_line(&mut address)
            .ok()?;
        Some(Bus(child, address.trim().to_owned()))
    }

    /// Whether the chooser was asked for, and which target.
    type Asked = (bool, Option<u32>);

    /// What the portal is like, and what it was asked.
    #[derive(Clone)]
    struct Screenshot {
        version: u32,
        status: u32,
        uri: String,
        asked: Arc<Mutex<Vec<Asked>>>,
    }

    impl Interface for Screenshot {
        fn name(&self) -> &'static str {
            "org.freedesktop.portal.Screenshot"
        }

        fn call(
            &self,
            ctx: &CallContext<'_>,
            member: &str,
            args: &mut Decoder<'_>,
        ) -> Result<EncodedBody, MethodError> {
            if member != "Screenshot" {
                return Err(MethodError::unknown_method(member));
            }
            let failed = |error: rune_dbus::Error| MethodError::failed(error.to_string());
            let _parent: String = rune_dbus::DbusDecode::decode(args).map_err(failed)?;
            let options: VarDict = rune_dbus::DbusDecode::decode(args).map_err(failed)?;
            let bool_of = |name: &str| {
                let value = options.get(name).cloned();
                value.and_then(|value| bool::try_from(value).ok())
            };
            let target = options.get("target").cloned();
            let target = target.and_then(|value| u32::try_from(value).ok());
            let asked = (bool_of("interactive").unwrap_or(false), target);
            self.asked.lock().expect("lock").push(asked);
            let handle = format!(
                "{PATH}/request/test/{}",
                self.asked.lock().expect("lock").len()
            );
            let results = HashMap::from([("uri", Value::from(self.uri.clone()))]);
            ctx.conn
                .emit_signal(
                    None,
                    &handle,
                    "org.freedesktop.portal.Request",
                    "Response",
                    &(self.status, results),
                )
                .map_err(failed)?;
            let handle = ObjectPath::try_from(handle).map_err(|_| MethodError::failed("path"))?;
            Ok(EncodedBody::encode(&(handle,))?)
        }

        dbus_properties! {
            self,
            get: {
                "version": "u" => Ok::<_, MethodError>(self.version),
                "AvailableTargets": "u" => Ok::<_, MethodError>(8_u32),
            }
        }
    }

    /// Serves the portal until dropped.
    struct Served(Arc<AtomicBool>, Option<std::thread::JoinHandle<()>>);

    impl Drop for Served {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Relaxed);
            if let Some(thread) = self.1.take() {
                thread.join().ok();
            }
        }
    }

    fn serve(address: &str, portal: Screenshot) -> Served {
        let connection = Connection::connect_address(address, WAIT).expect("connect");
        connection
            .request_name("org.freedesktop.portal.Desktop", 0, WAIT)
            .expect("name");
        connection.serve_at(PATH, portal);
        let never = connection
            .subscribe(MatchRule::signal().member("Never"), WAIT)
            .expect("subscribe");
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = Arc::clone(&stop);
        let thread = std::thread::spawn(move || {
            while !stopped.load(Ordering::Relaxed) {
                // Calls are answered while it waits.
                connection
                    .wait_signal(never, Some(Duration::from_millis(20)), None)
                    .ok();
            }
        });
        Served(stop, Some(thread))
    }

    #[test]
    fn the_portal_is_asked_for_the_front_window_or_for_its_chooser() {
        let home = tempfile::tempdir().expect("folder");
        let Some(bus) = bus(home.path()) else {
            eprintln!("no dbus-daemon here: the portal is not tried");
            return;
        };
        let file = home.path().join("a picture.png");
        std::fs::write(&file, super::png(4, 3)).expect("write");
        let uri = format!("file://{}", file.display()).replace(' ', "%20");
        let portal = Screenshot {
            version: 3,
            status: 0,
            uri,
            asked: Arc::default(),
        };
        let desktop = Portal::at(bus.1.clone());
        let from_outside = Ask {
            folder: home.path().to_owned(),
            not_process: None,
        };
        let from_here = Ask {
            not_process: Some(1),
            ..from_outside.clone()
        };
        {
            let _served = serve(&bus.1, portal.clone());
            let taken = desktop.take(&from_outside).expect("taken");
            assert_eq!(taken.png, super::png(4, 3));
            desktop.take(&from_here).expect("taken");
            assert!(file.exists(), "the portal's file is left to it");
        }
        {
            let older = Screenshot {
                version: 2,
                ..portal.clone()
            };
            let _served = serve(&bus.1, older);
            desktop.take(&from_outside).expect("taken");
        }
        let asked = portal.asked.lock().expect("lock").clone();
        assert_eq!(asked, [(false, Some(8)), (true, None), (true, None)]);
        for (status, words) in [
            (1, "Snapshot was cancelled."),
            (2, "Your desktop did not allow the snapshot."),
        ] {
            let _served = serve(
                &bus.1,
                Screenshot {
                    status,
                    ..portal.clone()
                },
            );
            let failure = desktop.take(&from_here).expect_err("no picture");
            assert_eq!(failure.to_string(), words);
        }
        let none = desktop.take(&from_here).expect_err("no portal");
        assert!(matches!(none, Failure::Failed(_)), "{none:?}");
    }
}
