//! The player of a video or a sound, where a message or an answer has it, and of a video that
//! fills the window (`MediaVideoPlayer.tsx`, `AudioPreview.tsx`).

use std::rc::Rc;

use rune::{
    Color, Cursor, Drag, El, Icon, Key, KeyEvent, Mods, Phase, PointerEvent, PointerPress, Tx, col,
    el, icon, row, text,
};

use talia_native_parts::Paint;

use crate::app::players::{Face, Lost, Shown};
use crate::app::{App, Main};
use crate::look::{BODY, Look, TINY};
use crate::{icons, media, pane_view, pressed_words};

/// The most a video takes, across and down.
pub(crate) const VIDEO: (f32, f32) = (480.0, 360.0);
/// Under this its controls have no room; one that is narrower stands between two dark strips.
const NARROWEST: f32 = 260.0;
/// Of a video whose size was not known when it was first drawn.
const SHAPE: f32 = 16.0 / 9.0;
/// A sound's card in an answer, and in a message, where it is as wide as any file's.
const SOUND: (f32, f32) = (320.0, 256.0);
/// The most a video and a sound take in a tab of their own, across.
pub(crate) const TAB: (f32, f32) = (1024.0, 576.0);
/// A video that is narrower or flatter than this stands between dark strips there: its controls want
/// room.
const TALLEST: f32 = 9.0 / 16.0;
const FLATTEST: f32 = 2.4;
/// How high what stands under a sound's name is.
const LINE: f32 = 18.0;
/// As the pictures and the cards of files have it.
const RADIUS: f32 = 16.0;
/// Behind what lies on a video.
const SHADE: f32 = 0.6;
/// The widest its controls get, where it fills the window.
const BAR: f32 = 640.0;
/// How far an arrow key moves, in seconds.
const STEP: f64 = 5.0;
/// On a video, in every theme.
const OVER: Color = Color::WHITE;

/// A player's colours.
#[derive(Clone, Copy)]
pub(crate) struct Inks {
    pub fill: Color,
    pub hover: Color,
    pub muted: Color,
    pub text: Color,
    line: Color,
}

impl Inks {
    pub(crate) fn of(look: &Look) -> Self {
        Self {
            fill: look.bubble,
            hover: look.hover,
            muted: look.muted,
            text: look.text,
            line: look.line,
        }
    }
}

/// Its colours, and what its buttons with words are drawn with.
pub(crate) type Dressed<'a> = (Inks, Paint<'a>);

pub(crate) type Act = Rc<dyn Fn(&mut App)>;
pub(crate) type Menu = Rc<dyn Fn(&mut App, PointerPress, &mut Tx)>;

/// What is played, and what else can be done with it.
#[derive(Clone)]
pub(crate) struct Of {
    /// What the pane keeps its player under.
    pub key: String,
    pub name: String,
    /// What is said of it where it is missing: the words written for it, else its name.
    pub caption: String,
    pub video: bool,
    /// It is of a message that was sent, where it is as wide as any file's card.
    pub sent: bool,
    /// Opens it in the system's program.
    pub open: Act,
    /// Puts its file into the folder for downloads.
    pub save: Option<Act>,
    pub menu: Option<Menu>,
}

impl Of {
    fn kind(&self) -> &'static str {
        if self.video { "video" } else { "audio" }
    }
}

/// `m:ss`, or `h:mm:ss`.
fn clock(seconds: f64) -> String {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "seconds of a file"
    )]
    let all = seconds.max(0.0) as u64;
    let (hours, minutes, seconds) = (all / 3600, all / 60 % 60, all % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

/// The player, or what is said of one that cannot be.
pub(crate) fn inline((inks, paint): Dressed<'_>, of: &Of, shown: &Shown) -> El {
    let whole = if of.video {
        framed((inks, paint), of, shown)
    } else if shown.face.lost.is_some() {
        lost((inks, paint), of, &shown.face)
    } else {
        sound(inks, of, shown)
    };
    told_of(of, whole)
}

/// The player where it has a tab of its own: a video as large as there is room, a sound in the middle.
pub(crate) fn tab((inks, paint): Dressed<'_>, of: &Of, shown: &Shown) -> El {
    let whole = if of.video {
        // Until its own shape is known it has the usual one. Nothing stands beside it that would move.
        let face = &shown.face;
        let shape = shape(face.size.or(face.room)).clamp(TALLEST, FLATTEST);
        let place = el()
            .aspect_fit(shape)
            .max_w(TAB.0)
            .radius(RADIUS)
            .clip_rounded(RADIUS)
            .border(1.0, inks.line);
        filled((inks, paint), of, shown, place)
    } else if shown.face.lost.is_some() {
        lost((inks, paint), of, &shown.face).w(TAB.1)
    } else {
        sound(inks, of, shown).w(TAB.1)
    };
    col()
        .key("tab-player")
        .grow(1.0)
        .min_h(0.0)
        .w_full()
        .padding(16.0)
        .center()
        .child(told_of(of, whole).key("player"))
}

/// A player with its name, and with its menu.
fn told_of(of: &Of, whole: El) -> El {
    let whole = whole
        .role("group")
        .label(format!("{} {}", titled(of), of.name));
    match of.menu.clone() {
        Some(menu) => {
            whole.on_secondary_press(move |app: &mut App, at: PointerPress, tx: &mut Tx| {
                menu(app, at, tx);
            })
        }
        None => whole,
    }
}

fn titled(of: &Of) -> &'static str {
    if of.video { "Video" } else { "Audio" }
}

fn name_of(inks: Inks, name: &str) -> El {
    text(name.to_owned())
        .font(BODY)
        .color(inks.text)
        .truncate()
        .shrink()
        .min_w(0.0)
}

fn act(key: &str, run: impl Fn(&mut Main, &str) + 'static) -> impl Fn(&mut App) + 'static {
    let key = key.to_owned();
    move |app| {
        if let Some(main) = app.main_mut() {
            run(main, &key);
        }
    }
}

fn button(key: &'static str, label: String, side: f32, hover: Color) -> El {
    el().key(key)
        .role("button")
        .focusable(true)
        .label(label.clone())
        .help(label)
        .size(side, side)
        .radius(6.0)
        .center()
        .hover_fill(hover)
}

fn signed(one: El, sign: &'static Icon, size: f32, color: Color) -> El {
    one.child(icon(sign, size).color(color))
}

/// Puts the file itself into the folder for downloads.
fn download(of: &Of, hover: Color, ink: Color) -> Option<El> {
    let save = of.save.clone()?;
    let label = format!("Download {}", of.name);
    let one = button("download", label, 26.0, hover);
    let one = signed(one, &icons::DOWNLOAD, 14.0, ink);
    Some(one.on_press(move |app: &mut App| save(app)))
}

fn play_label(of: &Of, face: &Face) -> String {
    let does = if face.playing { "Pause" } else { "Play" };
    format!("{does} {}", of.kind())
}

/// Where it is, and its length.
fn both(face: &Face) -> String {
    match face.length {
        Some(length) => format!("{} / {}", clock(face.at), clock(length)),
        None => clock(face.at),
    }
}

/// A sound's length until it is started, then where it is; `short`, without the length.
fn told(face: &Face, short: bool) -> String {
    match face.length {
        Some(length) if face.at <= 0.0 && !face.playing => clock(length),
        _ if short => clock(face.at),
        _ => both(face),
    }
}

fn time(words: String, color: Color) -> El {
    text(words)
        .font(TINY)
        .color(color)
        .nowrap()
        .font_features([(*b"tnum", 1)])
}

/// Where it is, to be pressed, dragged and moved with the arrows. `drawn` is what lies in it.
fn slider(of: &Of, face: &Face, drawn: El) -> El {
    let length = face.length.unwrap_or(0.0);
    let bar = drawn
        .key("position")
        .role("slider")
        .label(format!("{} position", titled(of)))
        .range_value(face.at.min(length), 0.0, length)
        .range_step(STEP)
        .a11y_value(format!("{} of {}", clock(face.at), clock(length)))
        .cursor(Cursor::Pointer)
        .grow(1.0)
        .min_w(0.0)
        .radius(4.0);
    if length <= 0.0 {
        return bar.disabled(true);
    }
    let (dragged, stepped, set, pressed) = (
        of.key.clone(),
        of.key.clone(),
        of.key.clone(),
        of.key.clone(),
    );
    bar.focusable(true)
        .hit()
        .on_drag(move |app: &mut App, drag: &mut Drag, _: &mut Tx| {
            if drag.w > 0.0
                && let Some(main) = app.main_mut()
            {
                let part = f64::from((drag.x / drag.w).clamp(0.0, 1.0));
                main.drag_player(&dragged, part * length, drag.phase != Phase::Up);
            }
        })
        .on_step(move |app: &mut App, steps: i32, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.move_player(&stepped, f64::from(steps) * STEP);
            }
        })
        .on_set_value(move |app: &mut App, to: f64, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.drag_player(&set, to, false);
            }
        })
        .on_key(move |app: &mut App, event: &KeyEvent, _: &mut Tx| {
            let Some(main) = app.main_mut().filter(|_| event.mods == Mods::NONE) else {
                return false;
            };
            match &event.key {
                Key::Text(typed) if typed == " " => main.press_player(&pressed),
                Key::Home => main.drag_player(&pressed, 0.0, false),
                Key::End => main.drag_player(&pressed, length, false),
                _ => return false,
            }
            true
        })
}

/// The part of its length it has played.
#[expect(clippy::cast_possible_truncation, reason = "a part of 1")]
fn part(face: &Face) -> f32 {
    let length = face.length.unwrap_or(0.0);
    if length > 0.0 {
        (face.at / length).clamp(0.0, 1.0) as f32
    } else {
        0.0
    }
}

/// A line that is filled as far as it was played.
fn line(face: &Face, done: Color, rest: Color) -> El {
    el().w_full()
        .h(4.0)
        .radius(2.0)
        .fill(rest)
        .child(el().w_frac(part(face)).h(4.0).radius(2.0).fill(done))
}

/// Keys of whatever is focused in a player: K plays and pauses, the arrows move, M is for the
/// sound and F for the full window.
fn keyed(of: &Of, whole: El) -> El {
    let (key, name, video) = (of.key.clone(), of.name.clone(), of.video);
    whole.on_key(move |app: &mut App, event: &KeyEvent, _: &mut Tx| {
        let now = app.time();
        let Some(main) = app.main_mut() else {
            return false;
        };
        main.stir_player(&key, None, now);
        if event.mods != Mods::NONE {
            return false;
        }
        match &event.key {
            Key::Left => main.move_player(&key, -STEP),
            Key::Right => main.move_player(&key, STEP),
            Key::Text(typed) => match typed.as_str() {
                "k" => main.press_player(&key),
                "m" if video => main.mute_player(&key),
                "f" if video => main.fill_with_player(&key, &name),
                _ => return false,
            },
            _ => return false,
        }
        true
    })
}

/// Its width over its height.
fn shape(size: Option<(u32, u32)>) -> f32 {
    let (width, height) = size.unwrap_or((0, 0));
    #[expect(clippy::cast_precision_loss, reason = "sizes of pictures")]
    let shape = width as f32 / height as f32;
    if width > 0 && height > 0 {
        shape
    } else {
        SHAPE
    }
}

/// A video where the conversation has it. Its room is the same from the first picture on, whether it
/// loads, is there or is lost.
fn framed((inks, paint): Dressed<'_>, of: &Of, shown: &Shown) -> El {
    let shape = shape(shown.face.room);
    let across = VIDEO.0.min(VIDEO.1 * shape).max(NARROWEST);
    let down = (across / shape).min(VIDEO.1);
    let place = el()
        .w(across)
        .max_w_full()
        .aspect_ratio(across / down)
        .radius(RADIUS)
        .clip_rounded(RADIUS)
        .border(1.0, inks.line);
    filled((inks, paint), of, shown, place)
}

/// A video in `place`, or what is said there instead of it.
fn filled((inks, paint): Dressed<'_>, of: &Of, shown: &Shown, place: El) -> El {
    if shown.face.lost.is_some() {
        let said = Said::of(of, &shown.face);
        let words = col()
            .max_w_full()
            .min_w(0.0)
            .items_center()
            .child(name_of(inks, &said.title))
            .child(said.why(inks));
        return place.fill(inks.fill).center().child(
            col()
                .max_w_full()
                .px(12.0)
                .gap(6.0)
                .items_center()
                .child(icon(&icons::WARNING, 16.0).color(inks.muted))
                .child(words)
                .child(lost_buttons((inks, paint), of, &shown.face)),
        );
    }
    let place = place.fill(Color::BLACK);
    if shown.face.full {
        return place.center().child(
            text("Playing in the full window")
                .font(TINY)
                .color(OVER.alpha(0.7)),
        );
    }
    stage(of, shown, place)
}

/// A video with its controls over it, in `place`.
fn stage(of: &Of, shown: &Shown, place: El) -> El {
    let face = &shown.face;
    let (hovered, moved, focused) = (of.key.clone(), of.key.clone(), of.key.clone());
    let picture = shown.draw(el().key("picture").absolute(0.0, 0.0).w_full().h_full());
    let start = (face.fresh && !face.playing).then(|| {
        let start = button(
            "start",
            play_label(of, face),
            40.0,
            Color::BLACK.alpha(0.75),
        )
        .radius(20.0)
        .fill(Color::BLACK.alpha(SHADE))
        // It goes once it was pressed: the keyboard and screen readers have the one in the bar.
        .focusable(false)
        .a11y_hidden()
        .on_press(act(&of.key, Main::press_player));
        el().key("start-place")
            .absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .center()
            .child(signed(start, &icons::RESUME, 18.0, OVER))
    });
    let waits = face.loading.then(|| {
        el().key("waits")
            .absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .center()
            .child(
                text("Loading…")
                    .font(TINY)
                    .color(OVER)
                    .px(8.0)
                    .py(4.0)
                    .radius(6.0)
                    .fill(Color::BLACK.alpha(SHADE)),
            )
    });
    // Its length, as long as its controls are not to be seen.
    let length = face.length.filter(|_| face.fresh && !face.controls);
    let length = length.map(|length| {
        let words = text(clock(length)).font(TINY).color(OVER).nowrap();
        let chip = row().h(20.0).px(6.0).items_center().radius(6.0);
        row()
            .key("length-place")
            .absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .padding(8.0)
            .items_end()
            .justify_end()
            .child(chip.fill(Color::BLACK.alpha(SHADE)).child(words))
    });
    let press = el()
        .key("press")
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .on_press(act(&of.key, Main::press_player));
    let bar = bar(of, face);
    // Not to be seen they stay in the tree: the keyboard and screen readers find them, which
    // `opacity` would take them from. A press there is one on the video.
    let layers = if face.controls {
        [press, bar]
    } else {
        [bar.layer_opacity(0.0), press]
    };
    let over = col()
        .key("over")
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .justify_end()
        .children(layers);
    let whole = place
        .child(picture)
        .children(length)
        .child(over)
        .children(start)
        .children(waits)
        .on_hover_change(move |app: &mut App, over: bool, _: &mut Tx| {
            let now = app.time();
            if let Some(main) = app.main_mut() {
                main.stir_player(&hovered, Some(over), now);
            }
        })
        .on_pointer_move_local(move |app: &mut App, _: PointerEvent, tx: &mut Tx| {
            let now = app.time();
            let main = app.main_mut();
            if !main.is_some_and(|main| main.stir_player(&moved, Some(true), now)) {
                tx.live_only();
            }
        })
        .on_focus_within_change(move |app: &mut App, on: bool, _: &mut Tx| {
            let now = app.time();
            if let Some(main) = app.main_mut() {
                main.focus_player(&focused, on, now);
            }
        });
    keyed(of, whole)
}

/// Under a video, over its lower edge: play, where it is, sound and the full window.
fn bar(of: &Of, face: &Face) -> El {
    let hover = OVER.alpha(0.2);
    let sign = if face.playing {
        &icons::PAUSE
    } else {
        &icons::RESUME
    };
    let play = signed(
        button("play", play_label(of, face), 26.0, hover),
        sign,
        15.0,
        OVER,
    )
    .on_press(act(&of.key, Main::press_player));
    let position = slider(
        of,
        face,
        row()
            .h(20.0)
            .items_center()
            .child(line(face, OVER, OVER.alpha(0.35))),
    );
    let sound = face.sound.then(|| {
        let (label, sign) = if face.muted {
            ("Turn sound on", &icons::VOLUME_OFF)
        } else {
            ("Turn sound off", &icons::VOLUME)
        };
        signed(
            button("sound", label.to_owned(), 26.0, hover),
            sign,
            15.0,
            OVER,
        )
        .on_press(act(&of.key, Main::mute_player))
    });
    let save = download(of, hover, OVER);
    let (label, sign) = if face.full {
        ("Leave full window", &icons::MINIMIZE)
    } else {
        ("Full window", &icons::MAXIMIZE)
    };
    let name = of.name.clone();
    let full = signed(
        button("full", label.to_owned(), 26.0, hover),
        sign,
        14.0,
        OVER,
    )
    .on_press(act(&of.key, move |main, key| {
        main.fill_with_player(key, &name)
    }));
    let controls = row()
        .key("controls")
        .role("toolbar")
        .label("Video controls")
        .w_full()
        .max_w(BAR)
        .h(34.0)
        .px(4.0)
        .gap(6.0)
        .items_center()
        .radius(10.0)
        .fill(Color::BLACK.alpha(SHADE))
        // A press between two of them is none on the video.
        .on_press(|_: &mut App| {})
        .child(play)
        .child(time(both(face), OVER))
        .child(position)
        .children(sound)
        .children(save)
        .child(full);
    // With a key: it changes places with what takes a press on the video, and keeps the keyboard.
    row()
        .key("bar")
        .w_full()
        .padding(8.0)
        .justify_center()
        .child(controls)
}

/// The card of a sound, as a file's is.
fn sound_frame(inks: Inks, of: &Of) -> El {
    let (wide, tight) = SOUND;
    row()
        .key(format!("player-{}", of.name))
        .w(if of.sent { tight } else { wide })
        .max_w_full()
        .padding(8.0)
        .gap(10.0)
        .items_center()
        .radius(RADIUS)
        .fill(inks.fill)
}

fn sound(inks: Inks, of: &Of, shown: &Shown) -> El {
    let face = &shown.face;
    let sign = if face.playing {
        &icons::PAUSE
    } else {
        &icons::RESUME
    };
    let play = button("play", play_label(of, face), 36.0, inks.text.alpha(0.12))
        .radius(8.0)
        .fill(inks.hover)
        .on_press(act(&of.key, Main::press_player));
    let (done, rest) = (inks.text.alpha(0.8), inks.muted.alpha(0.35));
    let drawn = if shown.bars.is_empty() {
        line(face, done, rest)
    } else {
        waveform(face, &shown.bars, done, rest)
    };
    let position = slider(of, face, row().h(LINE).items_center().child(drawn));
    let speed = face.rate;
    let faster = row()
        .key("speed")
        .role("button")
        .focusable(true)
        .label(format!("Speed {speed}×"))
        .help("Change the speed")
        .h(26.0)
        .min_w(26.0)
        .px(4.0)
        .center()
        .radius(6.0)
        .hover_fill(inks.hover)
        .child(
            text(format!("{speed}×"))
                .font(TINY)
                .color(inks.muted)
                .nowrap(),
        )
        .on_press(act(&of.key, Main::change_player_speed));
    let save = download(of, inks.hover, inks.muted);
    // In a message the name needs the whole line: the time stands beside the bar there.
    let tight = of.sent;
    let clock = if face.loading {
        text("Loading…").font(TINY).color(inks.muted).nowrap()
    } else {
        time(told(face, tight), inks.muted)
    };
    let (above, beside) = if tight {
        (None, Some(clock))
    } else {
        (Some(clock), None)
    };
    let line = || row().w_full().gap(8.0).items_center();
    let head = line()
        .child(name_of(inks, &of.name).grow(1.0))
        .children(above);
    let foot = line().child(position).children(beside);
    let middle = col().grow(1.0).min_w(0.0).child(head).child(foot);
    let whole = sound_frame(inks, of)
        .child(signed(play, sign, 16.0, inks.text))
        .child(middle)
        .child(row().items_center().child(faster).children(save));
    keyed(of, whole)
}

fn waveform(face: &Face, bars: &[f32], done: Color, rest: Color) -> El {
    const HIGH: f32 = 16.0;
    let played = part(face);
    #[expect(clippy::cast_precision_loss, reason = "a few bars")]
    let count = bars.len() as f32;
    #[expect(clippy::cast_precision_loss, reason = "a few bars")]
    let bars = bars.iter().enumerate().map(|(index, loud)| {
        let on = (index as f32) / count < played;
        el().w(2.0)
            .h(2.0 + loud * (HIGH - 2.0))
            .radius(1.0)
            .fill(if on { done } else { rest })
    });
    row()
        .w_full()
        .h(HIGH)
        .items_center()
        .justify_between()
        .children(bars)
}

/// What is said of one that cannot be played here.
struct Said {
    title: String,
    why: String,
}

impl Said {
    fn of(of: &Of, face: &Face) -> Self {
        if face.lost == Some(Lost::Gone) {
            Self {
                title: format!("{} unavailable", titled(of)),
                why: of.caption.clone(),
            }
        } else {
            Self {
                title: of.name.clone(),
                why: "Can’t be played here".to_owned(),
            }
        }
    }

    fn why(self, inks: Inks) -> El {
        text(self.why).font(TINY).color(inks.muted).truncate()
    }
}

/// What can be done with one that cannot be played here.
fn lost_buttons((inks, paint): Dressed<'_>, of: &Of, face: &Face) -> El {
    let word = |key: &'static str, words: &'static str, label: String| {
        pressed_words::act(words).build(paint).key(key).label(label)
    };
    let open = of.open.clone();
    // There is nothing to open of a file that is gone.
    let open = (face.lost != Some(Lost::Gone)).then(|| {
        word("open", "Open", format!("Open {} {}", of.kind(), of.name))
            .on_press(move |app: &mut App| open(app))
    });
    // What another program can play is there to be saved.
    let save = if face.lost == Some(Lost::Gone) {
        None
    } else {
        download(of, inks.hover, inks.muted)
    };
    let again = word("again", "Retry", format!("Retry {} {}", of.kind(), of.name))
        .on_press(act(&of.key, Main::reopen_player));
    row()
        .gap(6.0)
        .items_center()
        .child(again)
        .children(open)
        .children(save)
}

/// A sound that cannot be played here: what it is, why, and what can be done. As high as its
/// player, but in a message: there it is narrow, and what can be done stands below the words.
fn lost((inks, paint): Dressed<'_>, of: &Of, face: &Face) -> El {
    let said = Said::of(of, face);
    let title = name_of(inks, &said.title);
    let why = row().h(LINE).min_w(0.0).items_center();
    let words = col()
        .grow(1.0)
        .min_w(0.0)
        .child(title)
        .child(why.child(said.why(inks).shrink().min_w(0.0)));
    let card = sound_frame(inks, of).child(
        el().size(36.0, 36.0)
            .radius(8.0)
            .center()
            .fill(inks.hover)
            .child(icon(&icons::WARNING, 16.0).color(inks.muted)),
    );
    let buttons = lost_buttons((inks, paint), of, face);
    if of.sent {
        card.items_start()
            .child(words.child(row().pt(6.0).child(buttons)))
    } else {
        card.child(words).child(buttons)
    }
}

/// The video that fills the window. Its presses act in the pane it is of.
pub fn full(main: &Main) -> Option<El> {
    let (pane, key, name) = main.full_player()?;
    let shown = main.with_pane(pane, |main| main.seen().player(key))??;
    let of = Of {
        key: key.to_owned(),
        name: name.to_owned(),
        caption: name.to_owned(),
        video: true,
        sent: false,
        open: Rc::new(|_| {}),
        save: Some(media::saves_played(key, name)),
        menu: None,
    };
    let whole = el()
        .key("full-player")
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .fill(Color::BLACK)
        .role("dialog")
        .label(format!("Video {name}"))
        .modal(false, |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.close_full_player();
            }
        });
    Some(pane_view::own(pane, stage(&of, &shown, whole)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_time_is_told_as_on_a_clock() {
        assert_eq!(clock(0.0), "0:00");
        assert_eq!(clock(107.9), "1:47");
        assert_eq!(clock(3_725.0), "1:02:05");
    }
}
