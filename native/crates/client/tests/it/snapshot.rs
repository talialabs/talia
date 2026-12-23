//! SnapShots with the system stood in by scripts in place of the Mac's programs. No picture of a
//! screen is ever taken here.

use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, SystemTime};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};
use talia_native_client::send::{LARGEST_PICTURE, Picture, with_sources};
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
            &format!("echo \"$@\" >> {at}/called; cat >> {at}/asked; cat {at}/seen.json"),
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
        id: "window-1".to_owned(),
        running: Arc::new(true.into()),
        not_process: Some(1),
        flash: true,
    };
    // The flash is held at a pipe until the picture is here.
    for pipe in ["go", "flashed"] {
        let made = std::process::Command::new("mkfifo")
            .arg(folder.join(pipe))
            .status()
            .expect("mkfifo");
        assert!(made.success());
    }
    let at = folder.display();
    script(
        folder,
        "osascript",
        &format!(
            "cat >> {at}/asked; if [ $# -gt 4 ]; then read go < {at}/go; echo \"$@\" >> {at}/called; \
             echo > {at}/flashed; else echo \"$@\" >> {at}/called; cat {at}/seen.json; fi"
        ),
    );
    let taken = mac.take(&ask).expect("taken");
    let before = std::fs::read_to_string(folder.join("called")).expect("called");
    assert_eq!(
        before.lines().count(),
        3,
        "the picture does not wait for the flash: {before}"
    );
    std::fs::write(folder.join("go"), "go\n").expect("go");
    std::fs::read_to_string(folder.join("flashed")).expect("flashed");
    assert_eq!(taken.png, png(800, 500), "brought down to the window");
    assert_eq!(taken.app_name, "Notes");
    assert_eq!(
        taken.window_title, "Notes",
        "a window without a title is named by its app"
    );
    assert_eq!(taken.app_identifier.as_deref(), Some("test.Notes"));
    let called = std::fs::read_to_string(folder.join("called")).expect("called");
    let lines: Vec<&str> = called.lines().collect();
    let [lookup, capture, resize, flash] = lines[..] else {
        panic!("four programs: {called}");
    };
    assert!(flash.starts_with("-l JavaScript - "), "{flash}");
    assert!(flash.ends_with(" 800 500"), "over the window: {flash}");
    assert_eq!(lookup, "-l JavaScript - 1", "this app is passed over");
    let file = capture
        .strip_prefix("-l 20 -o -x -t png ")
        .expect("capture");
    assert_eq!(resize, format!("-z 500 800 {file}"));
    assert!(file.ends_with("talia-snapshot-window-1.png"), "{file}");
    assert!(Path::new(file).starts_with(folder));
    assert!(!Path::new(file).exists(), "no file is left");
    let asked = std::fs::read_to_string(folder.join("asked")).expect("asked");
    assert!(asked.contains("CGWindowListCopyWindowInfo"));
    assert!(asked.contains("setIgnoresMouseEvents(true)"));

    let unflashed = Ask {
        flash: false,
        ..ask.clone()
    };
    let answer = snapshot::answer(&mac, &unflashed, "2026-01-02T03:04:05.006Z").expect("answer");
    assert!(!ask.running.load(Ordering::Acquire), "it no longer runs");
    let shot = snapshot::shot(&answer).expect("picture");
    assert_eq!(shot.name, "window-2026-01-02T03-04-05.006Z.png");
    assert_eq!(
        *shot.source,
        json!({
            "kind": "snap-shot", "capturedAt": "2026-01-02T03:04:05.006Z",
            "appName": "Notes", "windowTitle": "Notes", "appIdentifier": "test.Notes",
        })
    );
}

#[test]
fn a_mac_that_cannot_take_it_says_so() {
    let home = tempfile::tempdir().expect("folder");
    let folder = home.path();
    let seen = json!({ "front": 2, "windows": [window(20, 2, "Notes", "x", (800, 500))] });
    let ask = Ask {
        folder: folder.to_owned(),
        id: "window-2".to_owned(),
        running: Arc::new(true.into()),
        not_process: None,
        flash: false,
    };
    let failing = mac(folder, &seen, "echo no >&2; exit 1");
    let failure = failing.take(&ask).expect_err("no picture");
    assert!(
        matches!(&failure, Failure::Failed(why) if why.ends_with("no")),
        "{failure:?}"
    );
    assert_eq!(failure.to_string(), "Could not capture the active window.");

    // Nor is a file left when a later step fails.
    let half = format!(
        "for last; do :; done; cp {}/large.png \"$last\"; exit 1",
        folder.display()
    );
    mac(folder, &seen, &half)
        .take(&ask)
        .expect_err("no picture");
    assert!(!folder.join("talia-snapshot-window-2.png").exists());

    let empty = mac(folder, &json!({ "front": 2, "windows": [] }), "exit 0");
    assert!(matches!(empty.take(&ask), Err(Failure::NoWindow)));
}

#[test]
fn a_front_app_with_only_a_sharing_mark_gives_the_window_behind_it() {
    let printed = json!({ "front": 2, "windows": [
        window(10, 2, "Zoom", "Window", (66, 20)),
        window(20, 3, "Notes", "Shopping", (800, 500)),
    ] })
    .to_string();
    assert_eq!(active_window(&printed, None).map(|w| w.id), Some(20));
}

#[test]
fn a_file_an_ended_run_left_is_swept() {
    let home = tempfile::tempdir().expect("folder");
    let folder = home.path();
    for name in [
        "talia-snapshot-window-1.png",
        "talia-snapshot.txt",
        "other.png",
    ] {
        std::fs::write(folder.join(name), "x").expect("write");
    }
    let left = |folder: &Path| std::fs::read_dir(folder).expect("folder").count();
    // One that may still be being written stays.
    snapshot::sweep(folder, SystemTime::now());
    assert_eq!(left(folder), 3);
    snapshot::sweep(folder, SystemTime::now() + Duration::from_secs(3600));
    assert_eq!(left(folder), 2);
    assert!(!folder.join("talia-snapshot-window-1.png").exists());
}

#[cfg(all(unix, not(target_os = "macos")))]
#[test]
fn a_capture_folder_an_ended_run_left_is_swept() {
    let home = tempfile::tempdir().expect("folder");
    let folder = home.path();
    let picture_in = |name: &str| {
        let made = folder.join(name);
        std::fs::create_dir(&made).expect("folder");
        std::fs::write(made.join("capture.png"), "x").expect("write");
        made.join("capture.png")
    };
    let niri = picture_in("talia-niri-1");
    let hyprland = picture_in("talia-hyprland-2");
    let other = picture_in("someone-else");
    // A link under one of the names leads nowhere.
    std::os::unix::fs::symlink(folder.join("someone-else"), folder.join("talia-niri-3"))
        .expect("link");
    // One with more in it than the picture is left standing.
    let fuller = picture_in("talia-hyprland-4");
    std::fs::write(fuller.with_file_name("notes"), "x").expect("write");

    snapshot::sweep(folder, SystemTime::now());
    assert!(niri.exists() && hyprland.exists() && fuller.exists());
    snapshot::sweep(folder, SystemTime::now() + Duration::from_secs(3600));
    assert!(!folder.join("talia-niri-1").exists());
    assert!(!folder.join("talia-hyprland-2").exists());
    assert!(other.exists());
    assert!(folder.join("talia-niri-3").is_symlink());
    assert!(!fuller.exists() && fuller.with_file_name("notes").exists());
}

#[test]
fn what_a_snapshot_says_goes_along_with_what_the_server_stored() {
    let mut picture = Picture::new("window.png", png(1, 1)).expect("picture");
    let plain = Picture::new("a.png", png(1, 1)).expect("picture");
    picture.source = Some(Arc::new(json!({"kind": "snap-shot"})));
    let stored = json!([{"id": "a"}, {"id": "b"}]);
    assert_eq!(
        with_sources(stored, &[plain, picture]),
        json!([{"id": "a"}, {"id": "b", "source": {"kind": "snap-shot"}}])
    );
}

#[test]
fn a_picture_past_the_server_s_limit_is_still_handed_on_to_be_shrunk() {
    let mut large = png(3000, 2000);
    large.resize(LARGEST_PICTURE + 1, 0);
    let answer = json!({
        "png": STANDARD.encode(&large), "name": "window.png", "source": {"kind": "snap-shot"},
    });
    let shot = snapshot::shot(&answer).expect("picture");
    assert_eq!(shot.png.len(), LARGEST_PICTURE + 1);
}
