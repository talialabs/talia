//! Pictures that move: they play while they are seen, and nothing asks for a frame otherwise.

use std::sync::Arc;
use std::time::{Duration, Instant};

use rune::Runtime;
use talia_native::app::right::Surface;
use talia_native::app::settings::Page;
use talia_native::app::{App, Server};
use talia_native_client::attached::{File, Source};
use talia_native_client::send::Picture;
use talia_native_client::{Action, Event};

use crate::{rests, scene_in, scene_timed, settle};

/// How long each frame of [`gif`] stands.
const STANDS: Duration = Duration::from_millis(50);

/// A GIF of `frames` pictures, each of one of four colours.
fn gif(side: u16, frames: u8) -> Vec<u8> {
    let mut file = b"GIF89a".to_vec();
    let size = [side.to_le_bytes(), side.to_le_bytes()].concat();
    file.extend(&size);
    file.extend([0b1000_0001, 0, 0]);
    file.extend([200, 60, 60, 60, 160, 90, 60, 90, 200, 240, 220, 90]);
    file.extend(b"\x21\xff\x0bNETSCAPE2.0\x03\x01\0\0\0");
    for frame in 0..frames {
        // 5 hundredths of a second.
        file.extend([0x21, 0xf9, 4, 0, 5, 0, 0, 0]);
        file.extend([0x2c, 0, 0, 0, 0]);
        file.extend(&size);
        file.extend([0, 2]);
        // The table is thrown away before it grows, so that every code has three bits.
        let color = u32::from(frame % 4);
        let dots = u32::from(side) * u32::from(side);
        let codes = (0..dots.div_ceil(2)).flat_map(|_| [4, color, color]);
        let (mut bytes, mut held, mut bits) = (Vec::new(), 0_u32, 0);
        for code in codes.chain([5]) {
            held |= code << bits;
            bits += 3;
            while bits >= 8 {
                bytes.push(held.to_le_bytes()[0]);
                held >>= 8;
                bits -= 8;
            }
        }
        bytes.push(held.to_le_bytes()[0]);
        for part in bytes.chunks(255) {
            file.push(u8::try_from(part.len()).expect("at most 255"));
            file.extend(part);
        }
        file.push(0);
    }
    file.push(0x3b);
    file
}

/// The window comes to rest, and polls as it does when something wakes it.
fn drawn(runtime: &mut Runtime<App>) {
    runtime.update(|app, tx| {
        talia_native::app::poll(app, 0.0, tx);
    });
    settle(runtime);
}

/// An hour ahead of the real clock, which Rune holds the app's timers against. None of them can then
/// come due while a test runs: by the real clock one armed a second ago does, on a loaded machine,
/// and by a scene's own, which stands long ago, all of them are due at once.
fn ahead() -> i64 {
    talia_native::clock() + 3_600_000
}

/// Whether something is to be drawn again as soon as a picture's next frame.
fn plays(runtime: &Runtime<App>) -> bool {
    runtime.next_wake().is_some_and(|wake| wake <= STANDS)
}

fn with_picture(file: Vec<u8>) -> Runtime<App> {
    let mut runtime = scene_timed("sent-pictures", ahead);
    drawn(&mut runtime);
    assert!(!plays(&runtime), "the window has something else that moves");
    let main = runtime.state.main_mut().expect("the main screen");
    main.keep_picture_file("chart", file);
    drawn(&mut runtime);
    runtime
}

/// Its frames are read on a thread of their own.
fn playing(file: Vec<u8>) -> Runtime<App> {
    let mut runtime = with_picture(file);
    let start = Instant::now();
    while !plays(&runtime) {
        assert!(start.elapsed().as_secs() < 20, "it does not move");
        std::thread::yield_now();
        drawn(&mut runtime);
    }
    runtime
}

#[test]
fn a_sent_picture_moves_and_stands_still_under_reduced_motion() {
    let mut runtime = playing(gif(64, 3));
    runtime.set_system_reduced_motion(true);
    drawn(&mut runtime);
    drawn(&mut runtime);
    assert!(!plays(&runtime));
    runtime.set_system_reduced_motion(false);
    drawn(&mut runtime);
    drawn(&mut runtime);
    assert!(plays(&runtime));
}

/// The small picture over the message being written, until it is taken away.
#[test]
fn an_attached_picture_moves_in_its_tile() {
    let mut runtime = scene_timed("sent-pictures", ahead);
    let main = runtime.state.main_mut().expect("the main screen");
    main.attach(Picture::new("buoy.gif", gif(64, 3)).expect("a picture"));
    // Its still copy is made beside the window.
    let Server::Scripted(actions) = &main.server else {
        panic!("a scene has no server");
    };
    let asked = actions.iter().find_map(|action| match action {
        Action::Fetch {
            number,
            source: Source::File(bytes),
            decode,
        } => Some((*number, Arc::clone(bytes), *decode)),
        _ => None,
    });
    let (number, bytes, decode) = asked.expect("asked for");
    let decoded = decode(&bytes);
    let file = Ok(File { bytes, decoded });
    main.heard(Event::Fetched { number, file });
    let start = Instant::now();
    while !plays(&runtime) {
        assert!(start.elapsed().as_secs() < 20, "it does not move");
        std::thread::yield_now();
        drawn(&mut runtime);
    }
    runtime.click("remove-picture");
    drawn(&mut runtime);
    drawn(&mut runtime);
    assert!(!plays(&runtime));
}

/// A file's page is a pane without a conversation: its frames too are heard of, or it would stand
/// still until something else draws the window. Under the settings nothing of it runs.
#[test]
fn a_files_picture_moves_by_itself_and_not_under_the_settings() {
    let mut runtime = scene_timed("tools", ahead);
    let news = |runtime: &mut Runtime<App>| {
        let mut news = false;
        runtime.update(|app, tx| news = talia_native::app::poll(app, 0.0, tx));
        news
    };
    let formulas = rune_kit::math::Client::default();
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_surface(Surface::File("shots/buoy.gif".to_owned()));
    drawn(&mut runtime);
    formulas.changed();
    drawn(&mut runtime);
    assert!(rests(&mut runtime, &formulas), "something else is new");
    let main = runtime.state.main_mut().expect("the main screen");
    main.keep_file_picture_of("shots/buoy.gif", &gif(64, 3));
    let start = Instant::now();
    while !news(&mut runtime) {
        assert!(start.elapsed().as_secs() < 20, "nobody hears of its frames");
        std::thread::yield_now();
    }
    settle(&mut runtime);
    assert!(plays(&runtime));

    let main = runtime.state.main_mut().expect("the main screen");
    main.open_settings(Page::General);
    drawn(&mut runtime);
    drawn(&mut runtime);
    assert!(!plays(&runtime));
    let main = runtime.state.main_mut().expect("the main screen");
    main.close_settings();
    drawn(&mut runtime);
    drawn(&mut runtime);
    assert!(plays(&runtime));
}

/// One frame is a picture like another.
#[test]
fn a_gif_of_one_frame_asks_for_nothing() {
    let mut runtime = with_picture(gif(64, 1));
    let start = Instant::now();
    while start.elapsed() < Duration::from_millis(300) {
        std::thread::yield_now();
        drawn(&mut runtime);
        assert!(!plays(&runtime));
    }
}

/// A short one, whose frames are all kept, and a long one, of which only two are.
#[test]
fn nothing_runs_for_a_picture_that_is_scrolled_away() {
    for (side, frames) in [(64, 3), (400, 40)] {
        // The conversation's end is shown, and the picture is in its first message.
        let mut runtime = scene_in("sent-pictures", (1000.0, 460.0), ahead);
        let main = runtime.state.main_mut().expect("the main screen");
        main.keep_picture_file("chart", gif(side, frames));
        let start = Instant::now();
        while start.elapsed() < Duration::from_millis(300) {
            std::thread::yield_now();
            drawn(&mut runtime);
            assert!(!plays(&runtime), "it runs before it was seen");
        }
        runtime.wheel(600.0, 200.0, 5000.0);
        let start = Instant::now();
        while !plays(&runtime) {
            assert!(start.elapsed().as_secs() < 20, "it does not move");
            std::thread::yield_now();
            drawn(&mut runtime);
        }
        runtime.wheel(600.0, 200.0, -5000.0);
        drawn(&mut runtime);
        drawn(&mut runtime);
        assert!(!plays(&runtime), "{side}, {frames}");
        crate::still::forget();
    }
}
