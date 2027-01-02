//! The pictures and files of a sent message, above its words and at the same side, as in the web
//! app (`TimelineUserMessageRow`), and what an answer names, shown in it (`ChatMarkdownMedia`).

use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use rune::{
    Color, El, Image, ImageCache, ImageMenu, IntersectionEntry, IntersectionSpec, PointerPress,
    SurfaceFit, Transition, Tx, col, el, icon, row, text,
};
use rune_kit::Markdown;
use talia_native_client::attached::Attached;
use talia_native_client::pictures::{self, Media, Named};
use talia_native_client::raw_audio::voice_duration;
use talia_native_client::thread::Kind;
use talia_native_client::timeline::{Looked, Row};
use talia_native_client::unloaded::Unloaded;
use talia_native_parts::Kept;
use talia_native_parts::button::{IconButton, Square, Variant};

use crate::app::conversation::{Loaded, Picture};
use crate::app::notices::Notice;
use crate::app::viewer::{self, Origin};
use crate::app::{App, Main, PaneId};
use crate::icons;
use crate::late::{self, Stand, Told, What};
use crate::look::{BODY, Look, TINY};
use crate::pane_view;
use crate::player_view::{self, Inks};
use crate::pressed_words;

pub(crate) mod lined;

/// The box several pictures share, and a file's card.
const WIDTH: f32 = 256.0;
const LONE_HEIGHT: f32 = 192.0;
const LONE_SIDE: f32 = 24.0;
const RADIUS: f32 = 16.0;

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
    in_sight_of(main.pane(), shown, names, want)
}

/// The same for the pane it stands in.
pub(crate) fn in_sight_of(
    pane: PaneId,
    shown: El,
    names: Vec<String>,
    want: impl Fn(&mut Main) + 'static,
) -> El {
    // What comes into sight is said to no pane, and the keyboard may be in another one.
    shown.on_intersection(
        IntersectionSpec::new(),
        move |app: &mut App, entry: IntersectionEntry, tx: &mut Tx| {
            // What is ahead of it is got next ([`viewer::ahead`]).
            tx.request_poll();
            pane_view::act_in(app, pane, |app| {
                let Some(main) = app.main_mut() else {
                    return;
                };
                for name in &names {
                    main.seen_mut().see(name, entry.is_intersecting);
                }
                if entry.is_intersecting {
                    main.rows_are_placed();
                    want(main);
                }
            });
        },
    )
}

/// The pictures of a sent message, or one that is shown apart from it: got once `shown` is
/// seen. `beside` names the side chat or subagent that shows it, none in the conversation.
pub(crate) fn sent_in_sight(main: &Main, shown: El, beside: Option<&str>, ids: Vec<String>) -> El {
    let mut names: Vec<_> = ids.iter().map(|id| viewer::attached_key(id)).collect();
    if beside.is_some() {
        names.extend(ids.iter().map(|id| viewer::beside_name(id)));
    }
    // The margin is measured in the conversation's list only.
    let shown = match beside {
        None => viewer::sent_when_near(main, shown, &ids),
        Some(_) => shown,
    };
    let beside = beside.map(str::to_owned);
    in_sight(main, shown, names, move |main| {
        main.want_sent_pictures(beside.as_deref(), &ids);
    })
}

/// The pictures, the players of the voice messages, then the cards of the other files. `all`:
/// the folded ones too. `player` draws one voice message that lasts that many seconds.
pub fn above(
    look: &Look,
    attached: &[Attached],
    loaded: &HashMap<String, Loaded>,
    item: &str,
    all: bool,
    (main, beside): (&Main, Option<&str>),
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
    let of = (main, beside);
    let shown = match pictures.as_slice() {
        [] => None,
        [one] => Some(lone(look, one, loaded.get(&one.id), of)),
        // By its first, as a lone one is by itself: with another name a picture is seen anew.
        many @ [first, ..] => {
            Some(shared(look, many, loaded, of).key(format!("pictures:{}", first.id)))
        }
    };
    let ids: Vec<String> = pictures.iter().map(|one| one.id.clone()).collect();
    let shown = shown.map(|shown| sent_in_sight(main, shown, beside, ids));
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
        pressed_words::act(words)
            .build(look.paint())
            .key("more-files")
            .expanded(all)
            .on_press(move |app: &mut App, tx: &mut Tx| crate::rows::toggle(app, tx, &key))
    });
    shown
        .into_iter()
        .chain(recordings)
        .chain(files.iter().take(first).map(|file| sent(look, file, main)))
        .chain(toggle)
        .collect()
}

/// A picture, or what stands for it: one is in the other's place in one frame. Rune would lay them
/// over each other for a third of a second where a picture is here so soon that the key or the
/// button that opened its thread is let go in the same frame.
pub(crate) fn stands(part: El) -> El {
    part.transition(Transition::none())
}

/// The two sides of a picture or a video, in points.
#[expect(clippy::cast_precision_loss, reason = "sizes of pictures")]
fn sides((width, height): (u32, u32)) -> (f32, f32) {
    (width.max(1) as f32, height.max(1) as f32)
}

/// A lone picture keeps its own shape. `of` has the side chat or subagent that shows it.
fn lone(look: &Look, one: &Attached, loaded: Option<&Loaded>, of: (&Main, Option<&str>)) -> El {
    let room = |box_: El, (width, height): (f32, f32)| {
        let shown_height = height.min(LONE_HEIGHT);
        let shown_width = (shown_height * width / height).max(LONE_SIDE.min(width));
        box_.w(shown_width)
            .max_w_full()
            .aspect_ratio(shown_width / shown_height)
            .radius(RADIUS)
    };
    let Some(Loaded::Ready(picture)) = loaded else {
        let shape = of.0.shape_of(&viewer::attached_key(&one.id)).map(sides);
        let size = shape.map_or((WIDTH, LONE_HEIGHT), |(width, height)| {
            let high = height.min(LONE_HEIGHT);
            ((high * width / height).max(LONE_SIDE.min(width)), high)
        });
        let waiting = waiting(look, one, of, size);
        return match shape {
            Some(shape) => room(waiting, shape),
            None => waiting.size(WIDTH, LONE_HEIGHT).radius(RADIUS),
        };
    };
    let shown = room(pressed(one, of.1, stands(el())), picture.natural)
        .border(1.0, look.line)
        .pixels_fit(picture.pixels(), SurfaceFit::Fit);
    copyable(shown, one, picture)
}

/// Several share one rounded shape, split by hairlines.
fn shared(
    look: &Look,
    many: &[&Attached],
    loaded: &HashMap<String, Loaded>,
    of: (&Main, Option<&str>),
) -> El {
    let tile = |one: &Attached, (wide, high): (f32, f32)| match loaded.get(&one.id) {
        Some(Loaded::Ready(picture)) => {
            let shown = pressed(one, of.1, stands(el()));
            let shown = shown.pixels_fit(picture.pixels(), SurfaceFit::Fill);
            copyable(shown, one, picture).size(wide, high)
        }
        _ => waiting(look, one, of, (wide, high)).size(wide, high),
    };
    let half = (WIDTH - 1.0) / 2.0;
    let line = |height: f32| row().h(height).gap(1.0);
    let body = match many {
        [first, second] => line(154.0)
            .child(tile(first, (half, 154.0)))
            .child(tile(second, (half, 154.0))),
        [first, second, third] => line(154.0).child(tile(first, (153.0, 154.0))).child(
            col()
                .gap(1.0)
                .child(tile(second, (102.0, 76.5)))
                .child(tile(third, (102.0, 76.5))),
        ),
        _ => col().gap(1.0).children(many.chunks(2).map(|pair| {
            match pair {
                [first, second] => line(77.0)
                    .child(tile(first, (half, 77.0)))
                    .child(tile(second, (half, 77.0))),
                last => line(77.0).children(last.iter().map(|one| tile(one, (WIDTH, 77.0)))),
            }
        })),
    };
    el().w(WIDTH)
        .fill(look.text.alpha(0.09))
        .clip_rounded(RADIUS)
        .child(body)
}

/// Its room until it is there, and why it is not when it cannot be got.
fn waiting(
    look: &Look,
    one: &Attached,
    (main, beside): (&Main, Option<&str>),
    size: (f32, f32),
) -> El {
    let key = viewer::attached_key(&one.id);
    let at = sent_place(beside, &one.id);
    let place = stands(el()).fill(look.raised);
    match missing(look, place, size, (main, &at), &key, &one.name) {
        (told, true) => told,
        (place, false) => place.label(one.name.as_str()),
    }
    .key(at)
}

/// `place`, which is this large, with why the picture under `key` is not in it. The place as it was
/// while that is only on its way, and then false. `at` is the key of its
/// place.
fn missing(
    look: &Look,
    place: El,
    size: (f32, f32),
    (main, at): (&Main, &str),
    key: &str,
    name: &str,
) -> (El, bool) {
    let what = What::Image(name);
    let Some(told) = late::told(what, &main.picture_stand(key)) else {
        return (place, false);
    };
    let again = told
        .retry
        .map(|asked| late::retry_image(look.paint(), name, asked, (key, at)));
    // For the keyboard, which was on "Retry". It stays here while the next connection asks again.
    let holds = main.seen().is_tried(at);
    let shown = late::in_box(look, place, size, &told, again);
    (if holds { shown.focusable(true) } else { shown }, true)
}

/// Its right-click menu, with "Copy Image".
fn copyable(shown: El, one: &Attached, picture: &Picture) -> El {
    if picture.is_copy() {
        let (origin, name) = (Origin::Attachment(one.id.clone()), one.name.clone());
        return shown.on_secondary_press(move |app: &mut App, at: PointerPress, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.open_media_menu(None, &origin, &name, false, false, at);
            }
        });
    }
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

/// Said of one that is in no place that pictures are got from.
const NOWHERE: &str = "Images are not loaded from its address.";

/// Why a picture of an answer is not here. None while it is only on its way. `cwd` is the folder of
/// [`Main::picture_folder`].
fn stand_of(source: &str, main: &Main, beside: Option<&str>, cwd: Option<&str>) -> Option<Stand> {
    let (key, seen) = (viewer::kept(beside, source), main.seen());
    if seen.picture(&key).is_some() && !seen.gone(&key) {
        return None;
    }
    let mut stand = main.picture_stand(&key);
    if stand.why.is_none() {
        // A chip of a sent message is no picture.
        if source.is_empty() || source.starts_with("t3-context:") {
            return None;
        }
        // Without a folder a path from there leads nowhere.
        if pictures::named(source, cwd) == Named::Blocked {
            stand.why = Some(Unloaded::for_good(NOWHERE));
        } else if !stand.away || !viewer::pictured(source, cwd) {
            return None;
        }
    }
    Some(stand)
}

/// Between the words and "Retry" under them.
const STACKED: f32 = 4.0;

/// How the sign, the words and "Retry" stand in the box of a picture that is not here.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Laid {
    Line,
    /// "Retry" under the words, and no sign.
    Under,
    /// In the middle, the sign over the words.
    Middle,
    /// Only the sign: what it says is its name and its help.
    Sign,
}

/// A picture that an answer names, and where.
#[derive(Clone, Copy)]
struct Of<'a> {
    source: &'a str,
    alt: &'a str,
    item: &'a str,
    beside: Option<&'a str>,
    /// The key of its place ([`place_of`]).
    place: &'a str,
    /// Its "Retry" was pressed last.
    tried: bool,
}

/// The colours of what stands for a picture.
#[derive(Clone, Copy)]
struct Bare {
    ink: Color,
    failed: Color,
    fill: Color,
    line: Color,
}

impl Bare {
    fn of(look: &Look) -> Self {
        Self {
            ink: look.muted,
            failed: look.failed,
            fill: look.raised,
            line: look.line,
        }
    }

    /// The sign, the words and "Retry" in the place of a picture that is not here, with its menu.
    /// `room` is as large as they need, and they take `within` of its width.
    fn told(
        self,
        room: El,
        told: &Told,
        of: Of,
        kept: Option<&Kept>,
        laid: Laid,
        within: f32,
    ) -> El {
        let origin = Origin::Named {
            item: of.item.to_owned(),
            source: of.source.to_owned(),
        };
        let menu = menu_of(of.beside, origin, viewer::name_of(of.source, ""), false);
        let ink = if told.failed { self.failed } else { self.ink };
        let said = text(told.words.as_str()).font(TINY).color(ink);
        let said = said.wrap_anywhere().shrink().min_w(0.0);
        let sign = icon(&icons::WARNING, 14.0).color(ink).shrink_by(0.0);
        let again = told.retry.zip(kept).map(|(asked, kept)| {
            let key = viewer::kept(of.beside, of.source);
            late::retry_image(kept.paint(), of.alt, asked, (&key, of.place))
        });
        let held = match laid {
            Laid::Line => row().items_center().gap(6.0).child(sign).child(said),
            Laid::Under => col().items_start().gap(STACKED).child(said),
            Laid::Middle => col().items_center().gap(EDGE).child(sign).child(said),
            Laid::Sign => row().child(sign),
        };
        let held = held.max_w((within - 2.0 * EDGE).max(SIGN));
        let room = match laid {
            Laid::Sign => room.help(told.words.as_str()),
            _ => room,
        };
        stands(room)
            .key(of.place)
            .focusable(of.tried)
            .role("group")
            .label(told.words.as_str())
            .fill(self.fill)
            .border(1.0, self.line)
            .on_secondary_press(menu)
            .child(held.shrink().min_w(0.0).children(again))
    }

    /// The room of a picture that has a paragraph for itself: its own as soon as its size is known.
    fn frame(self, shape: Option<(u32, u32)>) -> El {
        let (wide, high) = frame_size(shape);
        el().w_full()
            .max_w(wide)
            .aspect_ratio(wide / high)
            .center()
            .clip_rounded(8.0)
    }

    fn loading(self, shape: Option<(u32, u32)>) -> El {
        self.waits(self.frame(shape))
    }

    /// The room of a picture that is on its way.
    fn waits(self, room: El) -> El {
        stands(room)
            .fill(self.fill)
            .border(1.0, self.line)
            .role("status")
            .label("Loading image")
    }
}

/// How large that room is where the message is wide enough.
fn frame_size(shape: Option<(u32, u32)>) -> (f32, f32) {
    let (width, height) = shape.map_or((16.0, 9.0), sides);
    let wide = match shape {
        Some(_) => inline_width((width, height)),
        None => INLINE,
    };
    (wide, wide * height / width)
}

/// Beside and over what stands for a picture, in its box.
const EDGE: f32 = 8.0;
const OVER: f32 = 5.0;
/// The sign over the words, with more room between them.
const SIGN: f32 = 26.0;
/// What a box that is wide enough for one line has beside its words: its edges, the sign and a gap.
const SIGNED: f32 = 2.0 * EDGE + 24.0;
/// The room of "Retrying…", with a gap before it, and its height.
const RETRY: (f32, f32) = (82.0, 26.0);

/// How large the box is of a picture that is not here, where it may be this wide: its words go on
/// in another line where they must. `narrow`: "Retry" stands under them.
fn told_size(told: &Told, most: f32, narrow: bool) -> (f32, f32) {
    let beside = match (narrow, told.retry) {
        (true, _) => 2.0 * EDGE + 2.0,
        (false, None) => SIGNED,
        (false, Some(_)) => SIGNED + RETRY.0,
    };
    let (wide, high) = rune::text::measure(&told.words, &[], TINY, None);
    let (wide, high) = if wide.ceil() + beside <= most {
        (wide.ceil() + beside, high)
    } else {
        let room = (most - beside).max(1.0);
        let (_, high) = rune::text::measure(&told.words, &[], TINY, Some(room));
        (most, high)
    };
    let high = high.ceil();
    let high = match (narrow, told.retry) {
        (true, None) => high,
        (true, Some(_)) => high + STACKED + RETRY.1,
        // As high without "Retry": it goes with the connection.
        (false, _) => high.max(RETRY.1),
    };
    (wide, high + 2.0 * OVER)
}

/// Shows the pictures the words name, as far as they are here, and opens one that is pressed;
/// a video or a sound is its player, where the words have it. `lined` are those that it does not
/// draw, and `named` tells the words from others of the message. `beside` is the side chat or
/// subagent whose words they are, `None` for the thread's.
pub fn inline(
    look: &Look,
    markdown: Markdown,
    item: &str,
    (words, named, lined): (&str, &str, Option<&lined::Lined>),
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
    // Those that are not here, why if there is more to say than that they come, and their size
    // where it is known.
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
        let why = stand_of(&source, main, beside, cwd);
        let image = seen.picture(&key).filter(|image| image.is_ready());
        if let Some(image) = image.filter(|_| why.is_none()) {
            ready.insert(source, image.clone());
        } else if why.is_some() || viewer::pictured(&source, cwd) {
            let shape = main.picture_shape(beside, item, &source);
            absent.insert(source.clone(), (why, shape));
            ready.insert(source, stand());
        }
    }
    let bare = Bare::of(look);
    let inks = Inks::of(look);
    // Few words have a player or lack a picture, and only the buttons there are drawn with this.
    let lacks = absent
        .values()
        .any(|(stand, _): &(Option<Stand>, _)| stand.is_some());
    let kept = (lacks || !players.is_empty()).then(|| Kept::of(look.paint()));
    let (item, named) = (item.to_owned(), named.to_owned());
    let beside = beside.map(str::to_owned);
    // The same picture can stand in the text more than once: the toolkit names only its source.
    let mut places = HashMap::<String, Vec<usize>>::new();
    for (at, one) in pictures::held::held(words).into_iter().enumerate() {
        let drawn = one.place != pictures::held::Place::Line;
        if drawn && !lined.is_some_and(|lined| lined.has(at)) {
            places.entry(one.source).or_default().push(at);
        }
    }
    let tried = seen.tried().map(str::to_owned);
    let drawn = RefCell::new(HashMap::<String, usize>::new());
    let near = beside.clone();
    let next_place = move |source: &str| {
        let mut drawn = drawn.borrow_mut();
        let count = drawn.entry(source.to_owned()).or_default();
        let places = places.get(source).map(Vec::as_slice).unwrap_or_default();
        let at = places.get(*count % places.len().max(1)).copied();
        *count += 1;
        let key = viewer::kept(near.as_deref(), source);
        place_of(&key, &lined::spot(&named, at.unwrap_or_default()))
    };
    let (pane, across) = (main.pane(), seen.room(beside.as_deref(), &item));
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
                if let Some((shown, kept)) = player_shown.as_ref().zip(kept.as_ref()) {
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
                    let shown = player_view::inline((inks, kept.paint()), &of, shown).key(index);
                    // Its row may be there while it is not.
                    return in_sight_of(pane, shown, vec![of.key], |_| {});
                }
                let card = player(inks, &name, format!("Open {said} {name}")).key(index);
                let card = card.on_press(open);
                return match menu {
                    Some(menu) => card.on_secondary_press(menu),
                    None => card,
                };
            }
            let place = next_place(frame.src);
            match absent.get(frame.src) {
                Some((Some(stand), shape)) => {
                    let of = Of {
                        source: frame.src,
                        alt: frame.alt,
                        item: &item,
                        beside: beside.as_deref(),
                        place: &place,
                        tried: tried.as_ref() == Some(&place),
                    };
                    if let Some(told) = late::told(What::Image(frame.alt), stand) {
                        // All of it is read, also in the room of a low picture.
                        let (wide, high) = frame_size(*shape);
                        let (wide, high) = (wide.min(across), high * (wide.min(across) / wide));
                        let (_, needs) = told_size(&told, wide, true);
                        let room = bare.frame(*shape).px(EDGE);
                        let (room, laid) = if needs > high {
                            (room.aspect_ratio(wide / needs), Laid::Under)
                        } else if needs + SIGN > high {
                            (room, Laid::Under)
                        } else {
                            (room, Laid::Middle)
                        };
                        return bare.told(room, &told, of, kept.as_ref(), laid, wide);
                    }
                }
                Some((None, shape)) => return bare.loading(*shape).key(place),
                None => {}
            }
            let [width, height] = frame.image.size().unwrap_or([1, 1]);
            let shown = shown.max_w(inline_width(sides((width, height))));
            opening(shown, frame.src, frame.alt, &item, beside.as_deref()).key(place)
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
    stands(shown)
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

/// The key of the place of the picture under `key` at `spot`: a message, and where in it. It is the
/// same whatever stands there, so that the keyboard finds the picture after its "Retry" and no
/// control moves in the tree. Without the spot two places of one picture would have one key.
fn place_of(key: &str, spot: &str) -> String {
    let mut hasher = DefaultHasher::new();
    (key, spot).hash(&mut hasher);
    format!("image-{:x}", hasher.finish())
}

/// The same for a picture of a sent message, which only a side chat of a fork shows once more.
fn sent_place(beside: Option<&str>, id: &str) -> String {
    match beside {
        Some(thread) => format!("picture:{thread}:{id}"),
        None => format!("picture:{id}"),
    }
}

/// How high a tool's picture is in its open row (`10rem`), and as wide at most.
const LOOKED: (f32, f32) = (160.0, 280.0);

/// A tool's picture at the height a row shows one, or what stands for it until it is here: as large
/// as it, where that is known, and else as one of 16:9. And whether that says why it is not here.
fn looked(look: &Look, key: &str, name: &str, of: (&Main, &str)) -> (El, bool) {
    let main = of.0;
    let seen = main.seen();
    let size = |shape: (u32, u32)| {
        let (width, height) = sides(shape);
        let high = height.min(LOOKED.0).min(LOOKED.1 * height / width);
        (high * width / height, high)
    };
    let edged = |shown: El| shown.radius(8.0).border(1.0, look.line);
    let here = { seen.picture(key) }.and_then(|image| Some((image, image.size()?)));
    if let Some((image, [width, height])) = here {
        let (wide, high) = size((width, height));
        let shown = el().size(wide, high);
        return (
            edged(shown.pixels_fit(image.pixels(), SurfaceFit::Fit)),
            false,
        );
    }
    let (wide, high) = size(main.shape_of(key).unwrap_or((1920, 1080)));
    let place = stands(el().size(wide, high))
        .clip_rounded(8.0)
        .fill(look.raised);
    match missing(look, place, (wide, high), of, key, name) {
        (told, true) => (edged(told), true),
        (place, false) => {
            let said = text("Loading image…").font(TINY).color(look.muted).wrap();
            (edged(place.center().child(said)), false)
        }
    }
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
        let at = place_of(&key, &format!("tool-picture-{index}"));
        let (shown, told) = looked(look, &key, &name, (main, &at));
        let shown = shown.key(at);
        if told {
            return shown.on_secondary_press(menu);
        }
        shown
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
    in_sight(main, shown, names, want)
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
        let place = place_of(&key, &format!("viewed-picture-{index}"));
        let (shown, told) = looked(look, &key, &name, (main, &place));
        let shown = shown.key(place);
        if picture.pending {
            return shown;
        }
        let (entries, this) = (entries.clone(), at);
        let menu = menu_of(beside, origin, name.clone(), false);
        let beside = beside.map(str::to_owned);
        at += 1;
        if told {
            return shown.on_secondary_press(menu);
        }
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
    let near = names.first().cloned().unwrap_or_default();
    let pictures = viewer::when_near(main, pictures, near, want.clone());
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
pub(crate) fn opens(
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
fn pressed(one: &Attached, beside: Option<&str>, box_: El) -> El {
    let id = one.id.clone();
    box_.key(sent_place(beside, &one.id))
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
        let player = player_view::inline((Inks::of(look), look.paint()), &of, &shown);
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
    let name = if file.sending {
        "Sending attachment".to_owned()
    } else {
        format!("Download {}", file.label())
    };
    let save = IconButton::new(&icons::DOWNLOAD, name)
        .size(Square::Xs)
        .variant(Variant::GhostMuted)
        .disabled(file.sending)
        .build(look.paint())
        .key("download");
    // Nothing of a message on its way is got from the server yet.
    let save = if file.sending {
        save
    } else {
        save.on_press(saves(file))
    };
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
