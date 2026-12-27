//! The pictures and files of a sent message, above its words and at the same side, as in the web
//! app (`TimelineUserMessageRow`), and what an answer names, shown in it (`ChatMarkdownMedia`).

use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use rune::{
    Color, El, Image, ImageCache, ImageMenu, IntersectionEntry, IntersectionSpec, PointerPress,
    SurfaceFit, Tx, col, el, icon, row, text,
};
use rune_kit::Markdown;
use talia_native_client::attached::Attached;
use talia_native_client::pictures::{self, Media, Named};
use talia_native_client::raw_audio::voice_duration;
use talia_native_client::thread::Kind;
use talia_native_client::timeline::{Looked, Row};

use crate::app::conversation::{Loaded, Picture};
use crate::app::notices::Notice;
use crate::app::viewer::{self, Origin};
use crate::app::{App, Main};
use crate::icons;
use crate::look::{BODY, Look, TINY};
use crate::pane_view;
use crate::player_view::{self, Inks};

pub(crate) mod lined;

/// The box several pictures share, and a file's card.
const WIDTH: f32 = 256.0;
const LONE_HEIGHT: f32 = 192.0;
const LONE_SIDE: f32 = 24.0;
const RADIUS: f32 = 16.0;
/// How far above and below the window a row is near: as far as the web app's list makes its rows in
/// the direction somebody scrolls (one and a half times the 250 of `drawDistance`), and its pictures
/// with them. What lies behind was seen.
const NEAR: f32 = 375.0;

/// Past this many files, a message shows one fewer and folds the rest (`USER_FILE_CARDS_FOLD_AT`).
const FOLD_AT: usize = 4;

/// What opens the rest of a message's files.
pub(crate) fn files_key(item: &str) -> String {
    format!("files:{item}")
}

/// Has `want` run when `shown` comes onto the screen, as a page gets a picture that is
/// `loading="lazy"`: rows are laid out half a window above and below it too. While it is there
/// [`viewer::Seen::sees`] says so of each of `names`.
pub(crate) fn in_sight(
    main: &Main,
    shown: El,
    names: Vec<String>,
    want: impl Fn(&mut Main) + 'static,
) -> El {
    // What comes into sight is said to no pane, and the keyboard may be in another one.
    let pane = main.pane();
    shown.on_intersection(
        IntersectionSpec::new(),
        move |app: &mut App, entry: IntersectionEntry, _: &mut Tx| {
            pane_view::act_in(app, pane, |app| {
                let Some(main) = app.main_mut() else {
                    return;
                };
                for name in &names {
                    main.seen_mut().see(name, entry.is_intersecting);
                }
                if entry.is_intersecting {
                    want(main);
                }
            });
        },
    )
}

/// Has `want` run also when `shown` is only near the window, once nothing that is seen is on its way
/// ([`Main::get_near_pictures`]): who scrolls on finds the picture there. For what stands in the
/// conversation; elsewhere nothing is near.
pub(crate) fn near(
    main: &Main,
    shown: El,
    names: &[String],
    want: impl Fn(&mut Main) + 'static,
) -> El {
    let Some(name) = names.first().cloned() else {
        return shown;
    };
    let (pane, gone, want) = (main.pane(), name.clone(), Rc::new(want) as viewer::Want);
    let margin = [NEAR, 0.0, NEAR, 0.0];
    // An element has one observer, and that of `shown` tells what is seen.
    let edge = el()
        .key("near")
        .size(0.0, 0.0)
        .absolute(0.0, 0.0)
        .on_intersection(
            IntersectionSpec::new()
                .root(crate::thread::SCROLL)
                .root_margin(margin),
            move |app: &mut App, entry: IntersectionEntry, tx: &mut Tx| {
                let want = entry.is_intersecting.then(|| Rc::clone(&want));
                // Not now: rows further down, which are seen, are told after this one.
                if want.is_some() {
                    tx.wake_at_unix_key(viewer::NEAR_WAKE, app.time());
                }
                pane_view::act_in(app, pane, |app| {
                    if let Some(main) = app.main_mut() {
                        main.seen_mut().set_near(&name, want);
                    }
                });
            },
        )
        // Nobody is told that a row left the screen in one leap.
        .on_unmount(move |app: &mut App, _: &mut Tx| {
            pane_view::act_in(app, pane, |app| {
                if let Some(main) = app.main_mut() {
                    main.seen_mut().set_near(&gone, None);
                }
            });
        });
    shown.child(edge)
}

/// The pictures of a sent message, or one that is shown apart from it: got once `shown` is seen, or
/// is near.
pub(crate) fn sent_in_sight(main: &Main, shown: El, ids: Vec<String>) -> El {
    let names: Vec<_> = ids.iter().map(|id| viewer::attached_key(id)).collect();
    let want = |ids: &[String]| {
        let ids = ids.to_vec();
        move |main: &mut Main| main.want_sent_pictures(&ids)
    };
    in_sight(
        main,
        near(main, shown, &names, want(&ids)),
        names,
        want(&ids),
    )
}

/// The pictures, the players of the voice messages, then the cards of the other files. `all`:
/// the folded ones too. `player` draws one voice message that lasts that many seconds.
pub fn above(
    look: &Look,
    attached: &[Attached],
    loaded: &HashMap<String, Loaded>,
    item: &str,
    all: bool,
    main: &Main,
    player: impl Fn(&Attached, f32) -> El,
) -> Vec<El> {
    let (pictures, files): (Vec<_>, Vec<_>) = attached.iter().partition(|one| one.picture);
    let mut recordings = Vec::new();
    let files: Vec<&Attached> = files
        .into_iter()
        .filter(|one| {
            let size = usize::try_from(one.size).unwrap_or(usize::MAX);
            let total = voice_duration(&one.name, &one.mime, size);
            recordings.extend(total.map(|total| player(one, total)));
            total.is_none()
        })
        .collect();
    let shown = match pictures.as_slice() {
        [] => None,
        [one] => Some(lone(look, one, loaded.get(&one.id), main)),
        // By its first, as a lone one is by itself: with another name a picture is seen anew.
        many @ [first, ..] => {
            Some(shared(look, many, loaded).key(format!("pictures:{}", first.id)))
        }
    };
    let ids: Vec<String> = pictures.iter().map(|one| one.id.clone()).collect();
    let shown = shown.map(|shown| sent_in_sight(main, shown, ids));
    let folds = files.len() > FOLD_AT;
    let first = if folds && !all {
        FOLD_AT - 1
    } else {
        files.len()
    };
    let hidden = files.len() - first;
    let toggle = folds.then(|| {
        let words = if all {
            "Show less".to_owned()
        } else {
            format!("Show {hidden} more")
        };
        let key = files_key(item);
        row()
            .key("more-files")
            .role("button")
            .focusable(true)
            .label(words.as_str())
            .expanded(all)
            .h(24.0)
            .px(8.0)
            .radius(6.0)
            .items_center()
            .hover_fill(look.hover)
            .child(text(words).font(TINY).color(look.muted))
            .on_press(move |app: &mut App, tx: &mut Tx| crate::rows::toggle(app, tx, &key))
    });
    shown
        .into_iter()
        .chain(recordings)
        .chain(files.iter().take(first).map(|file| sent(look, file, main)))
        .chain(toggle)
        .collect()
}

/// The two sides of a picture or a video, in points.
#[expect(clippy::cast_precision_loss, reason = "sizes of pictures")]
fn sides((width, height): (u32, u32)) -> (f32, f32) {
    (width.max(1) as f32, height.max(1) as f32)
}

/// A lone picture keeps its own shape.
fn lone(look: &Look, one: &Attached, loaded: Option<&Loaded>, main: &Main) -> El {
    let room = |box_: El, (width, height): (f32, f32)| {
        let shown_height = height.min(LONE_HEIGHT);
        let shown_width = (shown_height * width / height).max(LONE_SIDE.min(width));
        box_.w(shown_width)
            .max_w_full()
            .aspect_ratio(shown_width / shown_height)
            .radius(RADIUS)
    };
    let Some(Loaded::Ready(picture)) = loaded else {
        let waiting = waiting(look, one, loaded).key(format!("picture-room:{}", one.id));
        return match main.shape_of(&viewer::attached_key(&one.id)) {
            Some(shape) => room(waiting.px(0.0), sides(shape)),
            None => waiting.size(WIDTH, LONE_HEIGHT).radius(RADIUS),
        };
    };
    let shown = room(pressed(one, el()), picture.natural)
        .border(1.0, look.line)
        .pixels_fit(picture.pixels(), SurfaceFit::Fit);
    copyable(shown, picture)
}

/// Several share one rounded shape, split by hairlines.
fn shared(look: &Look, many: &[&Attached], loaded: &HashMap<String, Loaded>) -> El {
    let tile = |one: &Attached| match loaded.get(&one.id) {
        Some(Loaded::Ready(picture)) => {
            let shown = pressed(one, el()).pixels_fit(picture.pixels(), SurfaceFit::Fill);
            copyable(shown, picture)
        }
        other => waiting(look, one, other),
    };
    let half = (WIDTH - 1.0) / 2.0;
    let line = |height: f32| row().h(height).gap(1.0);
    let body = match many {
        [first, second] => line(154.0)
            .child(tile(first).w(half).h(154.0))
            .child(tile(second).w(half).h(154.0)),
        [first, second, third] => line(154.0).child(tile(first).w(153.0).h(154.0)).child(
            col()
                .gap(1.0)
                .child(tile(second).size(102.0, 76.5))
                .child(tile(third).size(102.0, 76.5)),
        ),
        _ => col().gap(1.0).children(many.chunks(2).map(|pair| {
            match pair {
                [first, second] => line(77.0)
                    .child(tile(first).size(half, 77.0))
                    .child(tile(second).size(half, 77.0)),
                last => line(77.0).children(last.iter().map(|one| tile(one).size(WIDTH, 77.0))),
            }
        })),
    };
    el().w(WIDTH)
        .fill(look.text.alpha(0.09))
        .clip_rounded(RADIUS)
        .child(body)
}

/// Its name, until it is there or when it cannot be got.
fn waiting(look: &Look, one: &Attached, loaded: Option<&Loaded>) -> El {
    let words = match loaded {
        Some(Loaded::Gone) => one.name.as_str(),
        _ => "",
    };
    el().center()
        .px(8.0)
        .fill(look.raised)
        .label(one.name.as_str())
        .child(text(words).font(TINY).color(look.muted).truncate())
}

/// Its right-click menu, with "Copy Image".
fn copyable(shown: El, picture: &Picture) -> El {
    match &picture.copyable {
        Some(image) => shown.image_menu(ImageMenu::new(image)),
        None => shown,
    }
}

/// Makes the picture ready for that menu when the pointer or the keys come to it.
fn arm(id: String) -> impl Fn(&mut App, bool, &mut Tx) {
    move |app, on, _| {
        if on && let Some(main) = app.main_mut() {
            main.arm_picture(&id);
        }
    }
}

/// The most an answer's picture takes, across and down (`30rem`).
const INLINE: f32 = 480.0;

/// How wide a picture of an answer is at most.
fn inline_width((width, height): (f32, f32)) -> f32 {
    width.min(INLINE).min(INLINE * width / height)
}

/// Whether a picture cannot be had: it was asked for in vain, or nothing is asked for it.
/// `cwd` is the folder of [`Main::picture_folder`].
fn gone(source: &str, seen: &viewer::Seen, beside: Option<&str>, cwd: Option<&str>) -> bool {
    let key = viewer::kept(beside, source);
    if seen.gone(&key) {
        return true;
    }
    // Without a folder a path from there leads nowhere. A chip of a sent message is no picture.
    seen.picture(&key).is_none()
        && !source.is_empty()
        && !source.starts_with("t3-context:")
        && pictures::named(source, cwd) == Named::Blocked
}

/// What stands for a picture that cannot be had (`ChatMarkdownMediaUnavailableLabel`).
fn gone_words(alt: &str) -> String {
    match alt.trim() {
        "" => "Image unavailable".to_owned(),
        alt => format!("Image unavailable · {alt}"),
    }
}

/// The colours of what stands for a picture.
#[derive(Clone, Copy)]
struct Bare {
    ink: Color,
    fill: Color,
    line: Color,
}

impl Bare {
    fn of(look: &Look) -> Self {
        Self {
            ink: look.muted,
            fill: look.raised,
            line: look.line,
        }
    }

    /// The sign and the words in the place of a picture that cannot be had, with its menu.
    fn told(self, room: El, source: &str, alt: &str, item: &str, beside: Option<&str>) -> El {
        let origin = Origin::Named {
            item: item.to_owned(),
            source: source.to_owned(),
        };
        let menu = menu_of(beside, origin, viewer::name_of(source, ""), false);
        let words = gone_words(alt);
        let said = text(words.clone()).font(TINY).color(self.ink);
        room.key("gone")
            .role("img")
            .label(words)
            .fill(self.fill)
            .border(1.0, self.line)
            .on_secondary_press(menu)
            .child(
                row()
                    .max_w_full()
                    .gap(6.0)
                    .items_center()
                    .child(icon(&icons::WARNING, 14.0).color(self.ink))
                    .child(said.wrap_anywhere().shrink().min_w(0.0)),
            )
    }

    /// The room of a picture that has a paragraph for itself: its own as soon as its size is known.
    fn frame(self, shape: Option<(u32, u32)>) -> El {
        let (most, shape) = match shape.map(sides) {
            Some(size) => (inline_width(size), size.0 / size.1),
            None => (INLINE, 16.0 / 9.0),
        };
        el().w_full()
            .max_w(most)
            .aspect_ratio(shape)
            .center()
            .clip_rounded(8.0)
    }

    fn loading(self, shape: Option<(u32, u32)>) -> El {
        self.waits(self.frame(shape))
    }

    /// The room of a picture that is on its way.
    fn waits(self, room: El) -> El {
        room.fill(self.fill)
            .border(1.0, self.line)
            .role("status")
            .label("Loading image")
    }
}

/// Shows the pictures the words name, as far as they are here, and opens one that is pressed;
/// a video or a sound is its player, where the words have it. `beside` is the side chat or
/// subagent whose words they are, `None` for the thread's.
pub fn inline(
    look: &Look,
    markdown: Markdown,
    item: &str,
    words: &str,
    main: &Main,
    beside: Option<&str>,
    cwd: Option<&str>,
) -> Markdown {
    if !words.contains("![") {
        return markdown;
    }
    let seen = main.seen();
    let mut ready = HashMap::new();
    let mut players = HashMap::new();
    // Those that are not here, whether they never will be, and their size where it is known.
    let mut absent = HashMap::new();
    for (index, source) in pictures::sources(words).into_iter().enumerate() {
        let key = viewer::kept(beside, &source);
        if let Some(said) = played_as(&source) {
            let address = seen.played(&key).map(str::to_owned);
            let media = match said {
                "video" => Media::Video,
                _ => Media::Audio,
            };
            // Nothing is asked for one that is in no place it could be got from.
            let shown = match pictures::named(&source, cwd) {
                Named::Web(_) | Named::File { .. } => main.player(&key, media),
                Named::Data(_) | Named::Blocked => seen.player(&key),
            };
            players.insert(source.clone(), (index, said, address, key, shown));
            ready.insert(source, stand());
            continue;
        }
        let gone = gone(&source, seen, beside, cwd);
        let image = seen.picture(&key).filter(|image| image.is_ready());
        if let Some(image) = image.filter(|_| !gone) {
            ready.insert(source, image.clone());
        } else if gone || viewer::pictured(&source, cwd) {
            let shape = main.picture_shape(beside, item, &source);
            absent.insert(source.clone(), (gone, shape));
            ready.insert(source, stand());
        }
    }
    let bare = Bare::of(look);
    let inks = Inks::of(look);
    let item = item.to_owned();
    let beside = beside.map(str::to_owned);
    markdown
        .images(move |source| ready.get(source).cloned())
        .image_frame(move |shown, frame| {
            if let Some((index, said, address, key, player_shown)) = players.get(frame.src) {
                let name = viewer::name_of(frame.src, "");
                let menu = (*said == "video").then(|| {
                    let origin = Origin::Named {
                        item: item.clone(),
                        source: frame.src.to_owned(),
                    };
                    menu_of(beside.as_deref(), origin, name.clone(), true)
                });
                let (item, beside) = (item.clone(), beside.clone());
                let open = opens(address.clone(), move |main| {
                    main.want_players_of(beside.as_deref(), &item);
                });
                let index = format!("media-{index}");
                if let Some(shown) = player_shown {
                    let save = saves_played(key, &name);
                    let of = player_view::Of {
                        key: key.clone(),
                        name,
                        caption: viewer::name_of(frame.src, frame.alt),
                        video: *said == "video",
                        sent: false,
                        open: Rc::new(open),
                        save: Some(save),
                        menu: menu.map(|menu| Rc::new(menu) as player_view::Menu),
                    };
                    return player_view::inline(inks, &of, shown).key(index);
                }
                let card = player(inks, &name, format!("Open {said} {name}")).key(index);
                let card = card.on_press(open);
                return match menu {
                    Some(menu) => card.on_secondary_press(menu),
                    None => card,
                };
            }
            match absent.get(frame.src) {
                Some((true, shape)) => {
                    let room = bare.frame(*shape).px(8.0);
                    return bare.told(room, frame.src, frame.alt, &item, beside.as_deref());
                }
                Some((false, shape)) => return bare.loading(*shape),
                None => {}
            }
            let [width, height] = frame.image.size().unwrap_or([1, 1]);
            let shown = shown.max_w(inline_width(sides((width, height))));
            opening(shown, frame.src, frame.alt, &item, beside.as_deref())
        })
}

/// A picture of an answer, that opens when it is pressed.
fn opening(shown: El, source: &str, alt: &str, item: &str, beside: Option<&str>) -> El {
    let origin = Origin::Named {
        item: item.to_owned(),
        source: source.to_owned(),
    };
    let name = match alt {
        "" => "Preview image".to_owned(),
        alt => format!("Preview {alt}"),
    };
    let called = viewer::name_of(source, "");
    let menu = menu_of(beside, origin.clone(), called, false);
    let beside = beside.map(str::to_owned);
    shown
        .key("picture")
        .role("button")
        .focusable(true)
        .label(name)
        .on_secondary_press(menu)
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.open_picture_of(beside.as_deref(), &origin);
            }
        })
}

/// How high a tool's picture is in its open row (`10rem`), and as wide at most.
const LOOKED: (f32, f32) = (160.0, 280.0);

/// A tool's picture at the height a row shows one, or what stands for it until it is here: as large
/// as it, where that is known, and else as one of 16:9.
fn looked(look: &Look, key: &str, name: &str, main: &Main) -> El {
    let seen = main.seen();
    let room = |shape: (u32, u32)| {
        let (width, height) = sides(shape);
        let high = height.min(LOOKED.0).min(LOOKED.1 * height / width);
        el().size(high * width / height, high)
    };
    let here = seen
        .picture(key)
        .and_then(|image| Some((image, image.size()?)));
    let shown = match here {
        Some((image, [width, height])) => {
            room((width, height)).pixels_fit(image.pixels(), SurfaceFit::Fit)
        }
        None => {
            let said = if seen.failed(key) {
                format!("Image unavailable: {name}")
            } else {
                "Loading image…".to_owned()
            };
            room(main.shape_of(key).unwrap_or((1920, 1080)))
                .center()
                .clip_rounded(8.0)
                .fill(look.raised)
                .child(text(said).font(TINY).color(look.muted).wrap())
        }
    };
    shown.radius(8.0).border(1.0, look.line)
}

/// The pictures a tool answered with or looked at, under its open row; each opens large.
pub fn of_tool(
    look: &Look,
    item: &str,
    entries: Vec<viewer::Entry>,
    main: &Main,
    beside: Option<&str>,
) -> El {
    let item = item.to_owned();
    let pictures = entries.into_iter().enumerate().map(|(index, entry)| {
        let key = viewer::kept(beside, &viewer::tool_key(&entry.origin));
        let name = entry.name;
        let origin = entry.origin;
        let menu = menu_of(beside, origin.clone(), name.clone(), false);
        let beside = beside.map(str::to_owned);
        looked(look, &key, &name, main)
            .key(format!("tool-picture-{index}"))
            .role("button")
            .focusable(true)
            .label(format!("Preview {name}"))
            .on_secondary_press(menu)
            .on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.open_picture_of(beside.as_deref(), &origin);
                }
            })
    });
    let (again, of) = (item.clone(), beside.map(str::to_owned));
    let (seen, seen_beside) = (item.clone(), of.clone());
    let name = viewer::kept(beside, &format!("tool:{item}"));
    let beside = beside.map(str::to_owned);
    let shown = row()
        .key("tool-pictures")
        .flex_wrap()
        .gap(8.0)
        .pt(8.0)
        .items_start()
        .children(pictures)
        // What could not be got is asked for again when the row comes back, as the web app's
        // pictures are when they are mounted anew.
        .on_mount(move |app: &mut App, _| {
            if let Some(main) = app.main_mut() {
                main.retry_tool_media(of.as_deref(), &again);
            }
        })
        // And one that came to a step that is on the screen.
        .on_layout({
            let name = name.clone();
            move |app: &mut App, _| {
                if let Some(main) = app.main_mut()
                    && main.seen().sees(&name)
                {
                    main.want_tool_media_of(beside.as_deref(), &item);
                }
            }
        });
    let names = vec![name];
    let want = move |main: &mut Main| main.want_tool_media_of(seen_beside.as_deref(), &seen);
    in_sight(main, near(main, shown, &names, want.clone()), names, want)
}

/// The pictures a run of steps looked at, under its line, opened or not
/// (`ViewedImagesTimelineRow`). Pressed, one opens among the others of the line. One a step under
/// way is opening is not asked for yet.
pub fn strip(look: &Look, pictures: &[Looked], main: &Main, beside: Option<&str>) -> El {
    let entries: Vec<viewer::Entry> = (pictures.iter())
        .filter(|picture| !picture.pending)
        .map(|picture| viewer::Entry {
            name: viewer::name_of(&picture.path, ""),
            origin: viewer::Origin::Viewed {
                item: picture.item.clone(),
                path: picture.path.clone(),
            },
        })
        .collect();
    let mut at = 0;
    let shown = pictures.iter().enumerate().map(|(index, picture)| {
        let name = viewer::name_of(&picture.path, "");
        let origin = viewer::Origin::Viewed {
            item: picture.item.clone(),
            path: picture.path.clone(),
        };
        let key = viewer::kept(beside, &viewer::tool_key(&origin));
        let shown = looked(look, &key, &name, main).key(format!("viewed-picture-{index}"));
        if picture.pending {
            return shown;
        }
        let (entries, this) = (entries.clone(), at);
        let menu = menu_of(beside, origin, name.clone(), false);
        let beside = beside.map(str::to_owned);
        at += 1;
        shown
            .role("button")
            .focusable(true)
            .label(format!("Preview {name}"))
            .on_secondary_press(menu)
            .on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.open_among(beside.as_deref(), entries.clone(), this);
                }
            })
    });
    let shown: Vec<El> = shown.collect();
    let (again, of) = (entries.clone(), beside.map(str::to_owned));
    let beside = beside.map(str::to_owned);
    // Another node once a read has ended: what it opened is asked for then.
    let ended = entries.len();
    let pictures = row()
        .key(format!("viewed-pictures-{ended}"))
        .flex_wrap()
        .gap(8.0)
        .items_start()
        .children(shown)
        .on_mount(move |app: &mut App, _| {
            if let Some(main) = app.main_mut() {
                main.retry_pictures(of.as_deref(), &again);
            }
        });
    let name = entries.first().map(|entry| viewer::tool_key(&entry.origin));
    let name = name.map(|name| viewer::kept(beside.as_deref(), &format!("strip:{name}")));
    let names: Vec<String> = name.into_iter().collect();
    let want = move |main: &mut Main| main.want_pictures(beside.as_deref(), &entries);
    let pictures = near(main, pictures, &names, want.clone());
    let pictures = in_sight(main, pictures, names, want);
    col().pb(8.0).child(pictures)
}

/// Whether a row can have a player in it: only such a row is drawn again when one moves.
pub(crate) fn may_play(row: &Row) -> bool {
    let (Row::Item(item) | Row::Answer(item) | Row::Member(item)) = row else {
        return false;
    };
    match &item.kind {
        Kind::User {
            text, attachments, ..
        } => !attachments.is_empty() || text.contains("!["),
        Kind::Assistant { text, .. } | Kind::Plan { text, .. } | Kind::SentMessage(text) => {
            text.contains("![")
        }
        _ => false,
    }
}

/// What a source is played as, if it is a video or a sound.
fn played_as(source: &str) -> Option<&'static str> {
    match pictures::media(source)? {
        Media::Video => Some("video"),
        Media::Audio => Some("audio"),
        Media::Picture => None,
    }
}

/// Stands in the words for a video, a sound or a picture that is not here: a picture Rune has at
/// once, in whose place its player or its box is drawn.
fn stand() -> Image {
    thread_local! {
        static STAND: Image = {
            let image = ImageCache::new(Arc::new(|| {})).rgba(1, 1, vec![0; 4]);
            // One pixel: this is at once.
            let _ = image.wait();
            image
        };
    }
    STAND.with(Image::clone)
}

/// A video's or a sound's card.
fn player(inks: Inks, name: &str, label: String) -> El {
    row()
        .max_w(WIDTH)
        .padding(8.0)
        .gap(10.0)
        .items_center()
        .radius(RADIUS)
        .fill(inks.fill)
        .role("button")
        .focusable(true)
        .label(label)
        .hover_fill(inks.hover)
        .child(icon(&icons::PLAY, 16.0).color(inks.muted))
        .child(
            text(name.to_owned())
                .font(BODY)
                .color(inks.text)
                .truncate()
                .shrink()
                .min_w(0.0),
        )
}

/// Opens what [`Main::open_media`] asked about, once the server has answered. True when it did.
pub(crate) fn open_checked(app: &mut App, tx: &mut Tx) -> bool {
    let Some(main) = app.main_mut() else {
        return false;
    };
    let Some(address) = main.take_media_to_open() else {
        return false;
    };
    if tx.open_url(&address).is_err() {
        main.notify(Notice::error("Could not open link"));
    }
    true
}

/// Opens `address` in the program the system has for it; without one yet, it is asked for again.
fn opens(
    address: Option<String>,
    again: impl Fn(&mut Main) + 'static,
) -> impl Fn(&mut App) + 'static {
    move |app: &mut App| {
        let Some(main) = app.main_mut() else {
            return;
        };
        match &address {
            Some(address) => main.open_media(address.clone()),
            None => {
                again(main);
                main.notify(Notice::info("Not ready yet. Press again in a moment."));
            }
        }
    }
}

/// Opens the picture over the window.
fn pressed(one: &Attached, box_: El) -> El {
    let id = one.id.clone();
    box_.key(format!("picture:{}", one.id))
        .role("button")
        .focusable(true)
        .label(format!("Preview {}", one.name))
        .on_hover_change(arm(one.id.clone()))
        .on_focus_change(arm(one.id.clone()))
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.open_picture(&Origin::Attachment(id.clone()));
            }
        })
}

/// A sent file's card: a press previews it, the button beside saves it. A video or a sound is
/// its player.
fn sent(look: &Look, file: &Attached, main: &Main) -> El {
    if file.sending {
        return card(look, file, face(look, file).disabled(true));
    }
    let (said, media) = match pictures::media(&file.name) {
        Some(media @ Media::Video) => ("video", media),
        Some(media @ Media::Audio) => ("audio", media),
        _ => {
            let (id, name) = (file.id.clone(), file.name.clone());
            let face = face(look, file)
                .label(format!("Preview {}", file.label()))
                .on_press(move |app: &mut App| {
                    if let Some(main) = app.main_mut() {
                        main.open_attachment(&id, &name);
                    }
                });
            return card(look, file, face);
        }
    };
    let key = viewer::attached_key(&file.id);
    let address = main.seen().played(&key);
    let id = file.id.clone();
    let laid = file.id.clone();
    let open = opens(address.map(str::to_owned), move |main| {
        main.want_attached_media(&id, media);
    });
    let menu = (said == "video").then(|| {
        let (id, name) = (file.id.clone(), file.name.clone());
        move |app: &mut App, at: PointerPress, _: &mut Tx| {
            let saves = app.downloads.is_some();
            if let Some(main) = app.main_mut() {
                main.open_sent_video_menu(&id, &name, saves, at);
            }
        }
    });
    let shown = if let Some(shown) = main.player(&key, media) {
        let of = player_view::Of {
            key,
            name: file.name.clone(),
            caption: file.name.clone(),
            video: media == Media::Video,
            sent: true,
            open: Rc::new(open),
            save: Some(Rc::new(saves(file))),
            menu: menu.map(|menu| Rc::new(menu) as player_view::Menu),
        };
        let player = player_view::inline(Inks::of(look), &of, &shown);
        player.key(format!("file-card:{}", file.id))
    } else {
        let face = face(look, file).label(format!("Open {said} {}", file.name));
        let card = card(look, file, face.on_press(open));
        match menu {
            Some(menu) => card.on_secondary_press(menu),
            None => card,
        }
    };
    let name = viewer::attached_key(&laid);
    let (again, seen) = (laid.clone(), name.clone());
    // Its player may be lost with the connection while it is on the screen.
    let shown = shown.on_layout(move |app: &mut App, _| {
        if let Some(main) = app.main_mut()
            && main.seen().sees(&seen)
        {
            main.want_attached_media(&again, media);
        }
    });
    in_sight(main, shown, vec![name], move |main| {
        main.want_attached_media(&laid, media);
    })
}

/// Puts a sent file into the folder for downloads.
pub(crate) fn saves(file: &Attached) -> impl Fn(&mut App) + 'static {
    let (id, name) = (file.id.clone(), file.name.clone());
    into_downloads(file.label().to_owned(), move |main, folder| {
        main.download_attachment(folder, &id, &name);
    })
}

/// The same for the video or the sound whose player is kept under `key`.
pub(crate) fn saves_played(key: &str, name: &str) -> player_view::Act {
    let (key, name) = (key.to_owned(), name.to_owned());
    Rc::new(into_downloads(name.clone(), move |main, folder| {
        main.download_played(folder, &key, &name);
    }))
}

fn into_downloads(
    shown: String,
    save: impl Fn(&mut Main, PathBuf) + 'static,
) -> impl Fn(&mut App) + 'static {
    move |app: &mut App| {
        let folder = app.downloads.clone();
        let Some(main) = app.main_mut() else { return };
        if let Some(folder) = folder {
            save(main, folder);
        } else {
            let why = Notice::error(format!("Could not download {shown}"));
            main.notify(why.text("There is no folder for downloads."));
        }
    }
}

/// A right press on a picture or a video of a message.
fn menu_of(
    beside: Option<&str>,
    origin: Origin,
    name: String,
    video: bool,
) -> impl Fn(&mut App, PointerPress, &mut Tx) + 'static {
    let beside = beside.map(str::to_owned);
    move |app, at, _| {
        let saves = app.downloads.is_some();
        if let Some(main) = app.main_mut() {
            let beside = beside.as_deref();
            main.open_media_menu(beside, &origin, &name, video, saves, at);
        }
    }
}

/// Its sign, name and facts: what of a card is pressed to open it.
fn face(look: &Look, file: &Attached) -> El {
    row()
        .key("open-file")
        .role("button")
        .focusable(true)
        .grow(1.0)
        .min_w(0.0)
        .gap(12.0)
        .items_center()
        .radius(10.0)
        .child(
            el().size(36.0, 36.0)
                .radius(8.0)
                .center()
                .fill(look.hover)
                .child(icon(&icons::FILE, 16.0).color(look.muted)),
        )
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .child(text(file.label()).font(BODY).color(look.text).truncate())
                .child(text(file.facts()).font(TINY).color(look.muted)),
        )
}

fn card(look: &Look, file: &Attached, face: El) -> El {
    let label = file.label();
    // Nothing of a message on its way is got from the server yet.
    if file.sending {
        let wait = el()
            .key("download")
            .role("button")
            .label("Sending attachment")
            .size(26.0, 26.0)
            .center()
            .disabled(true)
            .child(icon(&icons::DOWNLOAD, 14.0).color(look.faint));
        return framed(look, file, face, wait);
    }
    let save = el()
        .key("download")
        .role("button")
        .focusable(true)
        .label(format!("Download {label}"))
        .size(26.0, 26.0)
        .radius(6.0)
        .center()
        .hover_fill(look.hover)
        .on_press(saves(file))
        .child(icon(&icons::DOWNLOAD, 14.0).color(look.muted));
    framed(look, file, face, save)
}

fn framed(look: &Look, file: &Attached, face: El, save: El) -> El {
    row()
        .key(format!("file-card:{}", file.id))
        .w(WIDTH)
        .max_w_full()
        .padding(8.0)
        .gap(4.0)
        .items_center()
        .radius(RADIUS)
        .fill(look.bubble)
        .child(face)
        .child(save)
}
