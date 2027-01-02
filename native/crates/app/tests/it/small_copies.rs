//! Pictures from another computer, which come with as many pixels as they are drawn with
//! (`viewer/sized.rs`): what is asked for, and where the file itself is got.

use std::sync::Arc;

use rune::{Runtime, clipboard};
use serde_json::{Value, json};
use talia_native::app::viewer::Origin;
use talia_native::app::{App, Main};
use talia_native_client::attached::{File, Source};
use talia_native_client::client::InUse;
use talia_native_client::connection::State;
use talia_native_client::thread::Kind;
use talia_native_client::{Action, Event, NOT_REACHED, Refusal};

use crate::far_pictures::{FAR, NEAR, connection, opened};
use crate::small_menus::{entries, right};
use crate::viewer::go_and_come_back;
use crate::window::{actions, main_of};
use crate::{FRAME, later, scene, settle};

/// The picture that was made, and what this server makes of it for a small room.
const WHOLE: (u32, u32) = (1600, 1000);
const SMALL: (u32, u32) = (800, 500);

/// The picture an answer names.
const NAMED: &str = "charts/new-curves.png";

fn png((width, height): (u32, u32)) -> Vec<u8> {
    let pixels = vec![200; usize::try_from(width * height * 4).expect("a size")];
    rune::image::encode_png_rgba8(width, height, &pixels).expect("a PNG")
}

/// A server that makes copies, or one from before there were any. It answers what was asked since
/// `done`; what it is asked for next is not answered.
struct Host {
    copies: bool,
    /// Its files are not reached; the copies were.
    away: bool,
    done: usize,
}

impl Host {
    fn new(copies: bool) -> Self {
        Self {
            copies,
            away: false,
            done: 0,
        }
    }

    /// Every question of where a picture is, with the room it is wanted for. A project's sign is
    /// none.
    fn answer(&mut self, runtime: &mut Runtime<App>) -> Vec<Value> {
        let asked = self.tell(runtime);
        settle(runtime);
        asked
    }

    /// The same, and nothing is drawn yet.
    fn tell(&mut self, runtime: &mut Runtime<App>) -> Vec<Value> {
        let new = actions(runtime)[self.done..].to_vec();
        self.done += new.len();
        let mut asked = Vec::new();
        let main = main_mut(runtime);
        for action in new {
            match action {
                Action::Call { number, call } if call.method == "assets.createUrl" => {
                    let small = self.copies && call.payload.get("fit").is_some();
                    let at = if small { "small" } else { "whole" };
                    let answer = json!({
                        "relativeUrl": format!("/api/assets/{at}/shot.png"),
                        "imageDimensions": { "width": WHOLE.0, "height": WHOLE.1 },
                        "fileRevision": "first",
                    });
                    if call.payload["resource"]["_tag"] != "project-favicon" {
                        asked.push(call.payload);
                    }
                    main.heard(Event::Answered {
                        number,
                        answer: Ok(answer),
                    });
                }
                Action::Fetch {
                    number,
                    source,
                    decode,
                } => {
                    if self.away
                        && !matches!(&source, Source::Path(path) if path.contains("/small/"))
                    {
                        let refusal = Refusal {
                            tag: NOT_REACHED.to_owned(),
                            text: "The line is cut".to_owned(),
                        };
                        let file = Err(refusal);
                        main.heard(Event::Fetched { number, file });
                        continue;
                    }
                    let bytes: Arc<[u8]> = match source {
                        // What the session is, which nobody here asks about.
                        Source::Own(_) => continue,
                        Source::Path(path) if path.contains("/small/") => png(SMALL).into(),
                        Source::Path(_) => png(WHOLE).into(),
                        Source::File(bytes) => bytes,
                        // Nor about what else a connection that is back asks for.
                        _ => continue,
                    };
                    let decoded = decode(&bytes);
                    let file = Ok(File { bytes, decoded });
                    main.heard(Event::Fetched { number, file });
                }
                _ => {}
            }
        }
        asked
    }

    fn answer_all(&mut self, runtime: &mut Runtime<App>) -> Vec<Value> {
        let mut all = Vec::new();
        while actions(runtime).len() > self.done {
            all.extend(self.answer(runtime));
        }
        all
    }
}

fn main_mut(runtime: &mut Runtime<App>) -> &mut Main {
    runtime.state.main_mut().expect("the main screen")
}

/// Pictures are read on a thread of their own, which wakes nothing here.
fn until(runtime: &mut Runtime<App>, what: &str, there: impl Fn(&Runtime<App>) -> bool) {
    let start = std::time::Instant::now();
    while !there(runtime) {
        assert!(start.elapsed().as_secs() < 30, "no {what}");
        std::thread::yield_now();
        runtime.update(|app, tx| {
            talia_native::app::poll(app, 0.0, tx);
        });
        settle(runtime);
    }
}

/// The picture of the answer, once it is here.
fn shown(runtime: &Runtime<App>) -> Option<String> {
    let mut elements = runtime.elements().into_iter();
    let key = |key: &str| key.starts_with("image-");
    let found = elements.find(|one| one.role == "button" && one.key.as_deref().is_some_and(key));
    found.map(|one| one.path)
}

fn whole_is_viewed(runtime: &Runtime<App>) -> bool {
    let open = main_of(runtime).viewer().expect("the viewer");
    { open.tile().file.as_ref() }.is_some_and(|file| **file == *png(WHOLE))
}

fn width_of(runtime: &Runtime<App>, key: &str) -> f32 {
    let elements = runtime.elements();
    let found = elements.iter().find(|one| one.key.as_deref() == Some(key));
    found.unwrap_or_else(|| panic!("no {key}")).rect[2]
}

#[test]
fn a_sent_picture_is_asked_for_as_large_as_it_is_drawn_and_opened_whole() {
    let mut runtime = opened(FAR);
    let mut host = Host::new(true);
    let asked = host.answer_all(&mut runtime);
    assert!(!asked.is_empty());
    for one in &asked {
        assert_eq!(one["fit"], json!({ "width": 1200, "height": 768 }), "{one}");
    }
    let shown = &main_of(&runtime).sent_pictures()["shot-23"];
    let talia_native::app::conversation::Loaded::Ready(shown) = shown else {
        panic!("not here");
    };
    assert!(shown.is_copy());
    assert_eq!(shown.natural, (1600.0, 1000.0), "its own size");

    // The viewer shows what is here at once, as large as the file, and gets that.
    let origin = Origin::Attachment("shot-23".to_owned());
    main_mut(&mut runtime).open_picture(&origin);
    settle(&mut runtime);
    let coming = width_of(&runtime, "picture-coming");
    let asked = host.answer_all(&mut runtime);
    let of = |asked: &Value| asked["resource"]["attachmentId"].clone();
    assert!(asked.iter().any(|one| of(one) == "shot-23"), "{asked:?}");
    assert!(
        asked.iter().all(|one| one.get("fit").is_none()),
        "{asked:?}"
    );
    until(&mut runtime, "whole picture", |runtime| {
        main_of(runtime)
            .viewer()
            .is_some_and(|open| open.tile().full.is_some())
    });
    assert!(whole_is_viewed(&runtime));
    assert!((width_of(&runtime, "viewer-area") - coming).abs() < 1.0);
    let (_, saved) = main_of(&runtime).saved_picture().expect("it can be saved");
    assert_eq!(*saved, *png(WHOLE));
}

/// It may be here in the frame in which the key that opened its thread is let go, which for Rune is
/// a reason to fade: it stands in the place of its box all the same. Only what is here is pressed.
#[test]
fn a_picture_that_comes_while_a_key_is_let_go_stands_at_once() {
    let mut runtime = opened(FAR);
    let mut host = Host::new(true);
    host.answer(&mut runtime);
    let of = |runtime: &Runtime<App>| {
        { runtime.elements().into_iter() }
            .filter(|one| one.key.as_deref() == Some("picture:shot-23"))
            .map(|one| (one.role == "button", one.opacity))
            .collect::<Vec<_>>()
    };
    assert_eq!(of(&runtime), [(false, 1.0)]);
    host.tell(&mut runtime);
    runtime.update(|_, tx| tx.animated());
    runtime.frame(FRAME);
    assert_eq!(of(&runtime), [(true, 1.0)]);
}

#[test]
fn the_file_of_a_sent_picture_is_what_is_copied() {
    let mut runtime = opened(FAR);
    let board = clipboard::memory();
    runtime.use_clipboard(&board);
    let mut host = Host::new(true);
    host.answer_all(&mut runtime);
    let id = "shot-23";
    main_mut(&mut runtime).arm_picture(id);
    let main = main_of(&runtime);
    assert!(main.armed_picture().is_none(), "never the copy");
    settle(&mut runtime);
    right(&mut runtime, "picture:shot-23");
    assert_eq!(entries(&runtime), ["Copy image"]);
    runtime.click_by_role("menuitem", "Copy image");
    settle(&mut runtime);
    let asked = host.answer_all(&mut runtime);
    assert_eq!(asked.len(), 1, "{asked:?}");
    assert_eq!(asked[0]["resource"]["attachmentId"], id);
    assert!(asked[0].get("fit").is_none());
    until(&mut runtime, "word that it was copied", |runtime| {
        let mut elements = runtime.elements().into_iter();
        elements.any(|one| one.text.as_deref() == Some("Image copied"))
    });
}

#[test]
fn a_server_on_this_computer_is_asked_for_the_file() {
    let mut runtime = opened(NEAR);
    let asked = Host::new(true).answer_all(&mut runtime);
    assert!(!asked.is_empty());
    assert!(
        asked.iter().all(|one| one.get("fit").is_none()),
        "{asked:?}"
    );
}

#[test]
fn an_older_server_sends_its_file_once() {
    let mut runtime = opened(FAR);
    let mut host = Host::new(false);
    host.answer_all(&mut runtime);
    main_mut(&mut runtime).open_picture(&Origin::Attachment("shot-23".to_owned()));
    settle(&mut runtime);
    let again = host.answer_all(&mut runtime);
    let again = again.iter().map(|one| &one["resource"]["attachmentId"]);
    assert_eq!(again.filter(|id| **id == "shot-23").count(), 0);
    assert!(whole_is_viewed(&runtime));
}

/// The scene's own pictures are here: while they are on their way, others wait for them.
fn answered() -> (Runtime<App>, Host) {
    let mut runtime = scene("gone-pictures");
    let mut host = Host::new(true);
    host.answer_all(&mut runtime);
    (runtime, host)
}

/// An answer that names a picture comes from a server on another computer.
fn says_it(runtime: &mut Runtime<App>, quick: bool) {
    let main = main_mut(runtime);
    main.view.way = Some(InUse {
        saved: FAR.to_owned(),
        origin: FAR.to_owned(),
        refused: Vec::new(),
        pairs: false,
        quick,
    });
    let mut view = main.view.clone();
    let mut thread = (**view.thread.as_ref().expect("a thread")).clone();
    let mut items = thread.items.to_vec();
    let said = items.iter_mut().find(|item| item.id == "said");
    let said = Arc::make_mut(said.expect("the answer"));
    said.kind = Kind::Assistant {
        text: format!("![The curves]({NAMED})"),
        streaming: false,
    };
    thread.items = items.into();
    view.thread = Some(Arc::new(thread));
    main.show_at_once(view);
    main.want_answer_media("said");
    settle(runtime);
}

#[test]
fn a_picture_of_an_answer_is_small_and_gets_sharper_with_the_window() {
    let (mut runtime, mut host) = answered();
    says_it(&mut runtime, false);
    let asked = host.answer_all(&mut runtime);
    let sides = |asked: &[Value]| -> Vec<Option<Value>> {
        asked.iter().map(|one| one.get("fit").cloned()).collect()
    };
    let room = |side: u32| json!({ "width": side, "height": side });
    assert_eq!(sides(&asked), [Some(room(960))]);
    until(&mut runtime, "picture", |runtime| shown(runtime).is_some());
    let origin = Origin::Named {
        item: "said".to_owned(),
        source: NAMED.to_owned(),
    };

    // Its menu copies the file.
    let board = clipboard::memory();
    runtime.use_clipboard(&board);
    let picture = shown(&runtime).expect("a picture");
    right(&mut runtime, &picture);
    runtime.click_by_role("menuitem", "Copy image");
    settle(&mut runtime);
    let asked = host.answer_all(&mut runtime);
    assert_eq!(sides(&asked), [None]);

    // Larger letters and pictures, or a sharper screen: got anew, and the coarse one stays till then.
    main_mut(&mut runtime).see_scale(3.0);
    let asked = host.answer_all(&mut runtime);
    assert_eq!(sides(&asked), [Some(room(1440))]);
    // And nothing for less.
    main_mut(&mut runtime).see_scale(1.0);
    assert!(host.answer_all(&mut runtime).is_empty());

    main_mut(&mut runtime).open_picture(&origin);
    settle(&mut runtime);
    let asked = host.answer_all(&mut runtime);
    // "Copy image" got the file, and nothing changed since.
    assert!(
        asked.iter().all(|one| one.get("fit").is_none()),
        "{asked:?}"
    );
    assert!(whole_is_viewed(&runtime));
}

/// An answer's picture from a server that sends its file, as one on this computer does.
fn whole_file() -> (Runtime<App>, Host) {
    let (mut runtime, mut host) = answered();
    host.copies = false;
    says_it(&mut runtime, false);
    host.answer_all(&mut runtime);
    until(&mut runtime, "picture", |runtime| shown(runtime).is_some());
    (runtime, host)
}

fn unpacked(runtime: &Runtime<App>) -> Option<[u32; 2]> {
    main_of(runtime).seen().picture(NAMED)?.size()
}

#[test]
fn a_file_of_an_answer_is_unpacked_as_large_as_it_is_drawn() {
    let (mut runtime, mut host) = whole_file();
    assert_eq!(unpacked(&runtime), Some([960, 600]));
    // Larger letters and pictures, or a sharper screen: from the file that is here.
    for (scale, size) in [(3.0, [1440, 900]), (4.0, [WHOLE.0, WHOLE.1])] {
        main_mut(&mut runtime).see_scale(scale);
        until(&mut runtime, "sharper picture", |runtime| {
            unpacked(runtime) == Some(size)
        });
        assert!(host.answer_all(&mut runtime).is_empty());
    }
}

#[test]
fn a_picture_that_was_made_smaller_is_copied_whole_without_asking() {
    let (mut runtime, mut host) = whole_file();
    let board = clipboard::memory();
    runtime.use_clipboard(&board);
    let picture = shown(&runtime).expect("a picture");
    right(&mut runtime, &picture);
    runtime.click_by_role("menuitem", "Copy image");
    settle(&mut runtime);
    assert!(host.answer_all(&mut runtime).is_empty(), "the file is here");
    until(&mut runtime, "copied picture", |_| {
        let content = board.content();
        let image = content.as_ref().and_then(|content| content.image());
        image.is_some_and(|image| image.size() == WHOLE)
    });
}

#[test]
fn over_a_line_that_answers_at_once_the_files_come() {
    let (mut runtime, mut host) = answered();
    says_it(&mut runtime, false);
    let way = &mut main_mut(&mut runtime).view.way;
    way.as_mut().expect("a way").quick = true;
    // The one that was asked for before that stays as it is.
    assert_eq!(host.answer_all(&mut runtime).len(), 1);
    // Until the screen gets sharper.
    until(&mut runtime, "picture", |runtime| shown(runtime).is_some());
    main_mut(&mut runtime).see_scale(3.0);
    let asked = host.answer_all(&mut runtime);
    assert_eq!(asked.len(), 1, "{asked:?}");
    assert!(asked[0].get("fit").is_none());
    main_mut(&mut runtime).open_picture(&Origin::Named {
        item: "said".to_owned(),
        source: NAMED.to_owned(),
    });
    settle(&mut runtime);
    let asked = host.answer_all(&mut runtime);
    assert!(
        asked.iter().all(|one| one.get("fit").is_none()),
        "{asked:?}"
    );
    assert!(whole_is_viewed(&runtime));
}

#[test]
fn a_picture_on_its_way_when_the_screen_gets_sharper_is_got_again() {
    let (mut runtime, mut host) = answered();
    says_it(&mut runtime, false);
    let mut asked = Vec::new();
    // Where it is, and the picture. The window tells its own scale with each frame between them.
    for _ in 0..2 {
        main_mut(&mut runtime).see_scale(3.0);
        asked.extend(host.answer(&mut runtime));
    }
    asked.extend(host.answer_all(&mut runtime));
    let sides: Vec<_> = asked.iter().map(|one| &one["fit"]["width"]).collect();
    assert_eq!(sides, [960, 1440]);
}

#[test]
fn the_ones_beside_the_opened_picture_wait_for_it() {
    let mut runtime = opened(FAR);
    let mut host = Host::new(true);
    host.answer_all(&mut runtime);
    main_mut(&mut runtime).open_picture(&Origin::Attachment("shot-22".to_owned()));
    settle(&mut runtime);
    let id = |one: &Value| one["resource"]["attachmentId"].as_str().map(str::to_owned);
    let first: Vec<_> = host.answer(&mut runtime).iter().filter_map(id).collect();
    assert_eq!(first, ["shot-22"]);
    let rest = host.answer_all(&mut runtime);
    let rest: Vec<_> = rest.iter().filter_map(id).collect();
    for beside in ["shot-21", "shot-23"] {
        assert!(rest.iter().any(|one| one == beside), "{beside}: {rest:?}");
    }
}

fn says(runtime: &Runtime<App>, words: &str) -> bool {
    let elements = runtime.elements();
    let mut texts = elements.iter().filter_map(|one| one.text.as_deref());
    texts.any(|text| text.contains(words))
}

#[test]
fn an_original_that_is_not_reached_is_no_deleted_file() {
    let mut runtime = opened(FAR);
    let mut host = Host::new(true);
    host.answer_all(&mut runtime);
    host.away = true;
    main_mut(&mut runtime).open_picture(&Origin::Attachment("shot-23".to_owned()));
    settle(&mut runtime);
    host.answer_all(&mut runtime);
    assert!(says(&runtime, "is not reached"));
    assert!(!says(&runtime, "moved or deleted"));
    assert!(
        runtime.find("picture-coming").is_some(),
        "the small one stays"
    );
    // By hand, in vain.
    runtime.click_by_role("button", "Try again");
    settle(&mut runtime);
    assert!(!says(&runtime, "is not reached"), "it is asked for");
    assert!(!host.answer_all(&mut runtime).is_empty());
    assert!(says(&runtime, "is not reached"));
    // And by itself when the server is back.
    let lost = State::Waiting {
        failures: 1,
        reason: "Connection refused".into(),
    };
    connection(&mut runtime, lost);
    host.away = false;
    connection(&mut runtime, State::Connected { failures: 0 });
    host.answer_all(&mut runtime);
    assert!(whole_is_viewed(&runtime));
    assert!(!says(&runtime, "is not reached"));
}

#[test]
fn a_refusal_that_comes_after_the_server_is_back_is_asked_about_once_more() {
    let mut runtime = opened(FAR);
    let mut host = Host::new(true);
    host.answer_all(&mut runtime);
    main_mut(&mut runtime).open_picture(&Origin::Attachment("shot-23".to_owned()));
    settle(&mut runtime);
    // Its address is here, and the file is on its way when the line goes silent.
    assert_eq!(host.answer(&mut runtime).len(), 1);
    let lost = State::Waiting {
        failures: 1,
        reason: "Connection refused".into(),
    };
    connection(&mut runtime, lost);
    connection(&mut runtime, State::Connected { failures: 0 });
    assert!(!whole_is_viewed(&runtime));
    host.away = true;
    host.answer(&mut runtime);
    assert!(!says(&runtime, "is not reached"), "it is asked for again");
    host.away = false;
    assert!(!host.answer_all(&mut runtime).is_empty());
    assert!(whole_is_viewed(&runtime));
}

#[test]
fn a_file_that_was_got_at_home_is_shown_far_from_it() {
    let (mut runtime, mut host) = answered();
    says_it(&mut runtime, true);
    let of = |asked: Vec<Value>| -> Vec<bool> {
        let ours = { asked.into_iter() }.filter(|one| {
            let path = one["resource"]["path"].as_str();
            path.is_some_and(|path| path.ends_with(NAMED))
        });
        ours.map(|one| one.get("fit").is_some()).collect()
    };
    assert_eq!(of(host.answer_all(&mut runtime)), [false]);
    let got = |runtime: &Runtime<App>| {
        let actions = actions(runtime).iter();
        actions
            .filter(|action| {
                matches!(action, Action::Fetch { source: Source::Path(path), .. }
                    if path.ends_with("/shot.png"))
            })
            .count()
    };
    let before = got(&runtime);
    let way = &mut main_mut(&mut runtime).view.way;
    way.as_mut().expect("a way").quick = false;
    go_and_come_back(&mut runtime);
    // It is asked whether the file is the same, and nothing is got.
    assert_eq!(of(host.answer_all(&mut runtime)), [true]);
    assert_eq!(got(&runtime), before);
}

#[test]
fn a_picture_that_took_long_is_offered_and_not_copied() {
    let mut runtime = opened(FAR);
    let board = clipboard::memory();
    runtime.use_clipboard(&board);
    let mut host = Host::new(true);
    host.answer_all(&mut runtime);
    right(&mut runtime, "picture:shot-23");
    runtime.click_by_role("menuitem", "Copy image");
    runtime.update(|app, tx| {
        talia_native::app::poll(app, 0.0, tx);
    });
    settle(&mut runtime);
    assert!(says(&runtime, "Loading image"));
    later(3.0);
    host.answer_all(&mut runtime);
    until(&mut runtime, "offer", |runtime| {
        says(runtime, "The image is loaded")
    });
    assert!(!says(&runtime, "Image copied"));
    runtime.click_by_role("button", "Copy image");
    until(&mut runtime, "word that it was copied", |runtime| {
        says(runtime, "Image copied")
    });
}
