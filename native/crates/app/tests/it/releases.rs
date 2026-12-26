//! That a newer version of the app is out. Nothing here goes to the net: the list of releases is
//! given, or served by this test.

use std::io::{BufRead as _, BufReader, Write as _};
use std::path::Path;
use std::time::{Duration, Instant};

use rune::{Env, Runtime};
use talia_native::app::App;
use talia_native::app::settings::Page;
use talia_native::menu;
use talia_native::{SIZE, host_with, scenes};
use talia_native_client::Store;
use talia_native_client::releases::Newer;
use talia_native_client::updater::states::{Status, Update};

use crate::{scene, settle};

const PAGE: &str = "https://github.com/talialabs/talia/releases/tag/v0.2.0";
const ASSET: &str = "app.zip";
const NEWER: &str = r#"[{"tag_name":"v0.2.0","assets":[{"name":"app.zip"}]}]"#;

/// The scene of a thread, with its own folder for what is kept.
fn kept_in(folder: &Path) -> Runtime<App> {
    let host = host_with(Store::new(folder), || scenes::NOW);
    let mut runtime = host.headless_runtime(SIZE, Env::new(false, 1.0));
    let (_, fill) = { scenes::ALL.iter() }
        .find(|(scene, _)| *scene == "light")
        .expect("a scene");
    fill(&mut runtime.state);
    settle(&mut runtime);
    runtime
}

fn newer(runtime: &mut Runtime<App>) {
    runtime.update(|app, _| {
        app.releases.found(Newer {
            version: "0.2.0".to_owned(),
            page: PAGE.to_owned(),
            notes: String::new(),
            folder: None,
        });
    });
    settle(runtime);
}

/// Answers each request with the next of `answers`: a status and a body.
fn serve(answers: &'static [(&str, &str)]) -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a port");
    let address = listener.local_addr().expect("an address");
    std::thread::spawn(move || {
        for (status, body) in answers {
            let (mut socket, _) = listener.accept().expect("a request");
            for line in BufReader::new(&socket).lines() {
                if line.expect("a line").is_empty() {
                    break;
                }
            }
            let head = format!(
                "HTTP/1.1 {status}\r\ncontent-length: {}\r\n\r\n",
                body.len()
            );
            socket.write_all(head.as_bytes()).expect("the head");
            socket.write_all(body.as_bytes()).expect("the list");
        }
    });
    format!("http://{address}/releases")
}

/// Makes `app` a release that asks at `list`.
fn released(app: &mut App, list: String) {
    app.releases.this = Some("0.1.0".to_owned());
    app.releases.download = Some(ASSET);
    app.releases.list = list;
}

/// Ticks at `now` until an answer has been taken. Answers when the next wake is.
fn answered(app: &mut App, now: i64) -> Option<i64> {
    heard(app, now).0
}

/// The same, and whether there is something new to draw.
fn heard(app: &mut App, now: i64) -> (Option<i64>, bool) {
    let start = Instant::now();
    loop {
        let told = app.releases_tick(now);
        if !app.releases.asked() {
            return told;
        }
        assert!(start.elapsed() < Duration::from_secs(20), "no answer");
        std::thread::yield_now();
    }
}

/// Takes the answer of a press, which the window's own run may take first.
fn pressed(runtime: &mut Runtime<App>) {
    let start = Instant::now();
    while runtime.state.releases.checking() {
        runtime.state.releases_tick(scenes::NOW);
        assert!(start.elapsed() < Duration::from_secs(20), "no answer");
        std::thread::yield_now();
    }
    runtime.update(|_, _| ());
    settle(runtime);
}

fn says(runtime: &Runtime<App>, words: &str) -> bool {
    { runtime.elements().into_iter() }.any(|element| {
        [element.text, element.label, element.accessible_name]
            .into_iter()
            .flatten()
            .any(|said| said.contains(words))
    })
}

#[test]
fn the_notice_opens_the_download_page_and_does_no_more() {
    let mut runtime = scene("release");
    assert!(runtime.find("release-notice").is_some());
    assert!(runtime.find("release-notes").is_some());
    drop(runtime.take_url_requests());
    runtime.click("release-open");
    settle(&mut runtime);
    assert_eq!(runtime.take_url_requests(), [PAGE]);
    assert!(runtime.find("release-notice").is_none());
    // The sign stays until the version is put away.
    runtime.click("release");
    settle(&mut runtime);
    assert!(runtime.find("release-notice").is_some());
}

#[test]
fn a_dismissed_version_is_not_told_about_unasked_again() {
    let folder = tempfile::tempdir().expect("a folder");
    let mut runtime = kept_in(folder.path());
    assert!(runtime.find("release").is_none());
    newer(&mut runtime);
    runtime.click("release");
    settle(&mut runtime);
    runtime.click("release-dismiss");
    settle(&mut runtime);
    assert!(runtime.find("release").is_none());

    // Nor after the next start, when the same version is found again. The About page still says it.
    let mut again = kept_in(folder.path());
    released(&mut again.state, serve(&[("200 OK", NEWER)]));
    // By the window's own clock, or its next frame asks once more, and nobody answers that.
    again.state.releases_tick(scenes::NOW);
    again.state.releases_tick(scenes::NOW + 15_000);
    answered(&mut again.state, scenes::NOW + 16_000);
    again.update(|app, _| {
        app.main_mut().expect("a window").open_settings(Page::About);
    });
    settle(&mut again);
    assert!(again.find("release").is_none());
    assert!(again.find("release-downloads").is_some());
    drop(again.take_url_requests());
    again.click("release-downloads");
    settle(&mut again);
    assert_eq!(again.take_url_requests(), [PAGE]);
}

#[test]
fn a_released_program_asks_after_its_start_then_every_ten_minutes_and_tries_a_failure_once_more() {
    let folder = tempfile::tempdir().expect("a folder");
    let mut runtime = kept_in(folder.path());
    let app = &mut runtime.state;
    // Built from source: nothing is asked.
    assert_eq!(app.releases_tick(0), (None, false));

    let list = serve(&[
        ("500 Internal Server Error", ""),
        ("500 Internal Server Error", ""),
        ("200 OK", NEWER),
    ]);
    released(app, list);
    assert_eq!(app.releases_tick(1_000), (Some(16_000), false));
    assert_eq!(app.releases_tick(16_000), (Some(616_000), false));
    // It failed: two minutes later once more, and after that every ten minutes.
    assert_eq!(answered(app, 20_000), Some(140_000));
    assert_eq!(app.releases_tick(140_000), (Some(740_000), false));
    assert_eq!(answered(app, 141_000), Some(740_000));
    assert!(app.releases.told().is_none());
    app.releases_tick(740_000);
    answered(app, 741_000);
    assert_eq!(app.releases.told().map(|one| one.page.as_str()), Some(PAGE));
}

#[test]
fn a_look_that_finds_nothing_new_draws_nothing() {
    let folder = tempfile::tempdir().expect("a folder");
    let mut runtime = kept_in(folder.path());
    let app = &mut runtime.state;
    released(app, serve(&[("200 OK", "[]"), ("200 OK", "[]")]));
    app.releases_tick(0);
    app.releases_tick(15_000);
    assert_eq!(heard(app, 16_000), (Some(615_000), true));
    assert!(app.releases.current());
    assert_eq!(app.releases_tick(614_999), (Some(615_000), false));
    assert!(!app.releases.asked());
    // The computer slept longer than that: once is enough.
    assert_eq!(app.releases_tick(9_000_000), (Some(9_600_000), false));
    assert_eq!(heard(app, 9_001_000), (Some(9_600_000), false));
}

/// A copy that the app can replace, whose sign and About page say more.
#[test]
fn a_look_of_a_copy_that_updates_itself_draws_only_what_is_new() {
    let folder = tempfile::tempdir().expect("a folder");
    let mut runtime = kept_in(folder.path());
    let app = &mut runtime.state;
    let list = serve(&[
        ("200 OK", "[]"),
        ("200 OK", "[]"),
        ("500 Internal Server Error", ""),
        ("429 Too Many Requests", ""),
        ("200 OK", NEWER),
    ]);
    released(app, list);
    app.updater.show(Update::new("0.1.0", true, true), None);
    let status = |app: &App| app.updater.update().expect("an update").status;
    app.releases_tick(0);
    app.releases_tick(15_000);
    assert_eq!(status(app), Status::Checking);
    assert_eq!(heard(app, 15_000), (Some(615_000), true));
    assert_eq!(status(app), Status::UpToDate);
    app.releases_tick(615_000);
    assert_eq!(status(app), Status::UpToDate, "nobody asked");
    assert_eq!(heard(app, 615_000), (Some(1_215_000), false));

    // What went wrong before GitHub refused is not said any more.
    app.releases_tick(1_215_000);
    assert_eq!(heard(app, 1_215_000), (Some(1_335_000), true));
    assert!(app.releases.failed().is_some());
    app.releases_tick(1_335_000);
    assert_eq!(heard(app, 1_335_000), (Some(1_935_000), true));
    assert_eq!(app.releases.failed(), None);
    assert_eq!(status(app), Status::Idle);

    // A version that could not be fetched is found again: that stays said.
    let mut failed = Update::new("0.1.0", true, true);
    failed.found("0.2.0");
    failed.download_failed("Away.");
    app.updater.show(failed.clone(), None);
    app.releases_tick(1_935_000);
    heard(app, 1_935_000);
    assert_eq!(
        app.updater.update().expect("an update").message,
        failed.message
    );
}

#[test]
fn a_look_that_is_over_its_time_is_done_when_the_window_is_seen_again() {
    let folder = tempfile::tempdir().expect("a folder");
    let mut runtime = kept_in(folder.path());
    let app = &mut runtime.state;
    assert_eq!(app.releases.put_overdue(9_000, 0), None, "from source");
    released(
        app,
        serve(&[("429 Too Many Requests\r\nretry-after: 5000", "")]),
    );
    app.releases_tick(0);
    assert_eq!(app.releases.put_overdue(14_999, 0), None);
    app.releases_tick(15_000);
    assert_eq!(heard(app, 20_000).0, Some(5_020_000));
    // GitHub wants none yet.
    assert_eq!(app.releases.put_overdue(5_019_999, 0), None);
    assert_eq!(app.releases.put_overdue(6_000_000, 15_000), Some(6_015_000));
    assert_eq!(app.releases_tick(6_000_000), (Some(6_015_000), false));
    assert!(!app.releases.asked(), "the network comes first");
    assert_eq!(app.releases.put_overdue(6_020_000, 0), Some(6_020_000));
}

#[test]
fn after_too_many_requests_it_waits_as_long_as_github_says_and_shows_no_error() {
    let folder = tempfile::tempdir().expect("a folder");
    let mut runtime = kept_in(folder.path());
    let app = &mut runtime.state;
    let list = serve(&[
        // Until the second 2000 of the clock on the wall.
        (
            "403 Forbidden\r\nx-ratelimit-remaining: 0\r\nx-ratelimit-reset: 2000",
            "",
        ),
        ("429 Too Many Requests\r\nretry-after: 5000", ""),
        // Sooner than the next look anyway.
        ("429 Too Many Requests\r\nretry-after: 60", ""),
        // A clock that is wrong by years.
        (
            "403 Forbidden\r\nx-ratelimit-remaining: 0\r\nx-ratelimit-reset: 1900000000",
            "",
        ),
        ("200 OK", NEWER),
    ]);
    released(app, list);
    app.releases_tick(0);
    app.releases_tick(15_000);
    assert_eq!(heard(app, 20_000), (Some(2_000_000), false));
    for (due, next) in [
        (2_000_000, 7_000_000),
        (7_000_000, 7_600_000),
        (7_600_000, 11_200_000),
    ] {
        app.releases_tick(due);
        assert_eq!(heard(app, due), (Some(next), false));
        assert_eq!(app.releases.failed(), None);
        assert!(!app.releases.current(), "nothing is known");
    }
    app.releases_tick(11_200_000);
    assert!(heard(app, 11_200_000).1);
    assert!(app.releases.told().is_some());
}

#[test]
fn a_press_says_what_it_found_also_a_failure() {
    // A folder of its own: nothing was dismissed there, whatever ran before.
    let folder = tempfile::tempdir().expect("a folder");
    let mut runtime = kept_in(folder.path());
    released(
        &mut runtime.state,
        serve(&[("403 Forbidden", ""), ("200 OK", "[]"), ("200 OK", NEWER)]),
    );
    runtime.update(|app, _| {
        app.main_mut().expect("a window").open_settings(Page::About);
    });
    settle(&mut runtime);
    let press = |runtime: &mut Runtime<App>| {
        runtime.click("release-check");
        pressed(runtime);
    };
    press(&mut runtime);
    assert!(says(&runtime, "Could not check for updates"));
    assert!(!says(&runtime, "Up to Date"));
    press(&mut runtime);
    assert!(says(&runtime, "Up to Date"));
    press(&mut runtime);
    assert!(says(&runtime, "Update 0.2.0 available."));
    assert!(runtime.find("release-downloads").is_some());
    // And back in the app the sidebar tells of it.
    runtime.update(|app, _| app.main_mut().expect("a window").close_settings());
    settle(&mut runtime);
    assert!(runtime.find("release").is_some());
}

#[test]
fn a_failed_look_leaves_a_sign_that_looks_again() {
    let folder = tempfile::tempdir().expect("a folder");
    let mut runtime = kept_in(folder.path());
    let app = &mut runtime.state;
    released(
        app,
        serve(&[("500 Internal Server Error", ""), ("200 OK", "[]")]),
    );
    // The look after the start, a moment ago: its next try is not due yet.
    app.releases_tick(scenes::NOW - 20_000);
    app.releases_tick(scenes::NOW - 5_000);
    answered(app, scenes::NOW - 4_000);
    runtime.update(|_, _| ());
    settle(&mut runtime);
    assert!(says(&runtime, "Check for updates: "));
    runtime.click("release");
    pressed(&mut runtime);
    // This app's look went well; the machine still looks for newer programs.
    assert!(!says(&runtime, "Check for updates: "));
    assert!(says(&runtime, "Checking for updates…"));
}

#[test]
fn the_menu_bar_of_a_release_looks_and_shows_the_answer() {
    let entry = |released| {
        let items =
            menu::items(true, released, talia_native_client::shortcuts::defaults()).into_iter();
        { items }.find(|item| item.title() == "Check for Updates…")
    };
    assert!(entry(false).is_none());
    let rules = talia_native_client::shortcuts::defaults();
    let all = menu::items(true, true, rules);
    let places = { all.iter() }.filter(|item| item.title() == "Check for Updates…");
    assert_eq!(places.count(), 2, "in the app's menu and under Help");
    let folder = tempfile::tempdir().expect("a folder");
    let mut runtime = kept_in(folder.path());
    released(&mut runtime.state, serve(&[("200 OK", "[]")]));
    let entry = entry(true).expect("an entry");
    runtime.update(|app, tx| assert!(entry.invoke(app, tx)));
    pressed(&mut runtime);
    assert!(says(&runtime, "Up to Date"));
}

#[test]
fn the_about_page_names_two_halves_of_different_commits() {
    let folder = tempfile::tempdir().expect("a folder");
    let mut runtime = kept_in(folder.path());
    released(&mut runtime.state, serve(&[]));
    runtime.update(|app, _| {
        app.main_mut().expect("a window").open_settings(Page::About);
    });
    settle(&mut runtime);
    assert!(runtime.find("release-halves").is_none());
    runtime.state.releases.halves = Some("app 1a2b3c4, server 5d6e7f8".to_owned());
    runtime.update(|_, _| ());
    settle(&mut runtime);
    assert!(says(&runtime, "app 1a2b3c4, server 5d6e7f8"));
}

#[test]
fn a_build_from_source_says_nothing_of_versions() {
    let mut runtime = scene("light");
    runtime.update(|app, _| {
        app.main_mut().expect("a window").open_settings(Page::About);
    });
    settle(&mut runtime);
    assert!(runtime.find("release-check").is_none());
    assert!(runtime.find("release-version").is_none());
}
