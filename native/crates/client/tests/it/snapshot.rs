//! SnapShots with the system stood in by scripts in place of the Mac's programs. No picture of a
//! screen is ever taken here.

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, SystemTime};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};
use talia_native_client::send::{LARGEST_PICTURE, Picture, with_sources};
use talia_native_client::snapshot::app_text::{self, Captured, Element, Rect};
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

pub(crate) fn script(folder: &Path, name: &str, body: &str) -> PathBuf {
    let path = folder.join(name);
    // Written by a program of its own: a file this process still holds open for writing, or has
    // handed to another test's child, cannot be run ("Text file busy").
    let mut writer = std::process::Command::new("/bin/sh")
        .args(["-c", "cat > \"$0\" && chmod 755 \"$0\""])
        .arg(&path)
        .stdin(std::process::Stdio::piped())
        .spawn()
        .expect("sh");
    let mut input = writer.stdin.take().expect("its input");
    write!(input, "#!/bin/sh\n{body}\n").expect("write");
    drop(input);
    assert!(writer.wait().expect("sh ends").success());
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
        text: false,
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
        text: false,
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

#[test]
fn what_is_read_of_a_window_is_what_upstream_reads() {
    let kept = include_str!("../upstream/expected/snapshot_text.json");
    let kept: Value = serde_json::from_str(kept).expect("json");
    let cases = kept["cases"].as_array().expect("cases");
    assert!(cases.len() > 100);
    let said = |case: &Value, name: &str| case[name].as_str().expect("words").to_owned();
    for (number, case) in cases.iter().enumerate() {
        let windows: Vec<Element> =
            serde_json::from_value(case["windows"].clone()).expect("windows");
        let (title, source_title, bundle) = (
            said(case, "title"),
            said(case, "sourceTitle"),
            said(case, "bundle"),
        );
        let captured = Captured {
            title: &title,
            source_title: &source_title,
            bounds: Rect {
                x: 100.0,
                y: 50.0,
                width: 800.0,
                height: 500.0,
            },
            bundle: &bundle,
        };
        let side = |at: usize| u32::try_from(case["image"][at].as_u64().expect("size"));
        let image = (side(0).expect("width"), side(1).expect("height"));
        let read = app_text::find_window(&windows, &captured)
            .map(|at| app_text::context(&windows[at], &captured, image, false));
        let mut ours = json!({});
        if let Some(read) = &read {
            read.put(&mut ours);
        }
        let ours = if ours == json!({}) { Value::Null } else { ours };
        assert_eq!(ours, case["expected"], "case {number}: {}", case["windows"]);
    }
    for case in kept["resized"].as_array().expect("resized") {
        let side = |at: usize| u32::try_from(case["to"][at].as_u64().expect("size"));
        let to = (side(0).expect("width"), side(1).expect("height"));
        let resized = app_text::resize_source(&case["source"], to);
        assert_eq!(resized.unwrap_or(Value::Null), case["expected"], "{to:?}");
    }
}

#[test]
fn a_reading_cut_short_says_so() {
    let window: Element = serde_json::from_value(json!({
        "role": "window", "name": "Notes",
        "children": [{"role": "static_text", "value": "milk"}],
    }))
    .expect("window");
    let captured = Captured {
        title: "Notes",
        source_title: "Notes",
        bounds: Rect {
            x: 0.0,
            y: 0.0,
            width: 8.0,
            height: 5.0,
        },
        bundle: "",
    };
    let read = app_text::context(&window, &captured, (8, 5), true);
    assert_eq!(read.text.as_deref(), Some("Notes\nmilk"));
    let tree = read.tree.expect("tree");
    assert_eq!(tree["format"], "element-tree");
    assert_eq!(tree["truncated"], true);
}

/// A tree that is deeper than talia's own JSON can go is cut, and the words are kept.
#[test]
fn a_very_deep_window_does_not_break_the_message() {
    let mut element = json!({"role": "static_text", "value": "at the bottom"});
    for level in 0..60 {
        element = json!({"role": "button", "name": format!("{level}"), "children": [element]});
    }
    let window: Element = serde_json::from_value(element).expect("window");
    let captured = Captured {
        title: "",
        source_title: "",
        bounds: Rect {
            x: 0.0,
            y: 0.0,
            width: 8.0,
            height: 5.0,
        },
        bundle: "",
    };
    let read = app_text::context(&window, &captured, (8, 5), false);
    let mut source = json!({"attachments": [{"source": {}}]});
    read.put(&mut source["attachments"][0]["source"]);
    let sent = json!({"payload": source}).to_string();
    serde_json::from_str::<Value>(&sent).expect("can be read back");
    assert!(
        read.text
            .is_some_and(|text| text.ends_with("at the bottom"))
    );
}

/// The Mac's programs with an `osascript` that answers the reading of the text with `read`.
fn reading(folder: &Path, seen: &Value, read: &str) -> Mac {
    let mut mac = mac(
        folder,
        seen,
        &format!(
            "for last; do :; done; cp {}/large.png \"$last\"",
            folder.display()
        ),
    );
    std::fs::write(folder.join("read.sh"), read).expect("write");
    let at = folder.display();
    mac.osascript = script(
        folder,
        "osascript",
        &format!(
            "cat > {at}/now; echo \"$@\" >> {at}/called; \
             if grep -q '^const ASK' {at}/now; then cp {at}/now {at}/asked-text; . {at}/read.sh; \
             else cat {at}/seen.json; fi"
        ),
    );
    mac
}

#[test]
fn a_mac_reads_the_window_s_words_only_when_asked() {
    let home = tempfile::tempdir().expect("folder");
    let folder = home.path();
    let mut seen_window = window(20, 2, "Notes", "Shopping", (800, 500));
    seen_window["bundle"] = "test.Notes".into();
    let seen = json!({ "front": 2, "windows": [seen_window] });
    let bounds = |x: u32, width: u32| json!({"x": x, "y": 0, "width": width, "height": 20});
    let nodes = json!([
        {"depth": 0, "role": "AXWindow", "title": "Shopping",
         "bounds": {"x": 0, "y": 0, "width": 800, "height": 500}},
        {"depth": 1, "role": "AXGroup"},
        {"depth": 2, "role": "AXCheckBox", "title": "Done", "value": "1", "bounds": bounds(10, 40),
         "actions": ["AXPress", "AXScrollToVisible"], "enabled": true},
        {"depth": 2, "role": "AXStaticText", "value": "milk", "bounds": bounds(10, 100)},
        {"depth": 1, "role": "AXButton", "title": "", "description": "Share",
         "bounds": bounds(700, 40), "enabled": false},
    ]);
    let answer = json!({"cut": false, "windows": [{"active": true, "nodes": nodes}]});
    std::fs::write(folder.join("words.json"), answer.to_string()).expect("write");
    let cat = format!("cat {}/words.json", folder.display());
    let mac = reading(folder, &seen, &cat);
    let ask = Ask {
        folder: folder.to_owned(),
        id: "window-3".to_owned(),
        running: Arc::new(true.into()),
        not_process: None,
        flash: false,
        text: true,
    };
    let answer = snapshot::answer(&mac, &ask, "2026-01-02T03:04:05.006Z").expect("answer");
    let source = &answer["source"];
    assert_eq!(source["accessibleText"], "Shopping\nDone\nmilk\nShare");
    let pixels = |x: u32, width: u32| json!({"x": x, "y": 0, "width": width, "height": 20});
    assert_eq!(
        source["accessibility"],
        json!({
            "format": "element-tree", "coordinateSpace": "captured-image",
            "imageSize": {"width": 800, "height": 500}, "truncated": false,
            "root": {"role": "window", "name": "Shopping",
                "bounds": {"x": 0, "y": 0, "width": 800, "height": 500},
                "state": {"active": true}, "children": [
                    {"role": "group", "bounds": null, "children": [
                        {"role": "check_box", "name": "Done", "bounds": pixels(10, 40),
                         "state": {"checked": "on"}, "actions": ["press"], "children": []},
                        {"role": "static_text", "value": "milk", "bounds": pixels(10, 100),
                         "children": []},
                    ]},
                    {"role": "button", "name": "Share", "bounds": pixels(700, 40),
                     "state": {"enabled": false}, "children": []},
                ]},
        })
    );
    let asked = std::fs::read_to_string(folder.join("asked-text")).expect("asked");
    let first = asked.lines().next().expect("a line");
    let first = first.strip_prefix("const ASK = ").expect("the request");
    let request: Value = serde_json::from_str(first.trim_end_matches(';')).expect("json");
    assert_eq!(
        request,
        json!({"pid": 2, "ms": 2500, "titles": ["Shopping", "Shopping"],
               "x": 0.0, "y": 0.0, "width": 800.0, "height": 500.0})
    );
    let called = std::fs::read_to_string(folder.join("called")).expect("called");
    assert!(
        !called.contains("Shopping"),
        "nothing in arguments: {called}"
    );

    // Not asked for: nothing is read.
    std::fs::remove_file(folder.join("asked-text")).expect("remove");
    let quiet = Ask {
        text: false,
        ..ask.clone()
    };
    let answer = snapshot::answer(&mac, &quiet, "2026-01-02T03:04:05.006Z").expect("answer");
    assert_eq!(answer["source"].get("accessibleText"), None);
    assert!(!folder.join("asked-text").exists());

    // A reading that fails loses nothing of the picture.
    for failing in ["echo no >&2; exit 1", "echo '{'", ":"] {
        let mac = reading(folder, &seen, failing);
        let answer = snapshot::answer(&mac, &ask, "2026-01-02T03:04:05.006Z").expect("answer");
        assert_eq!(answer["source"].get("accessibility"), None, "{failing}");
        assert_eq!(answer["source"]["windowTitle"], "Shopping");
    }
}
