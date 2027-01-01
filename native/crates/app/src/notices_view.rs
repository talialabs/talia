//! The messages over the window, as the web app's toasts: what is drawn. The newest is on top; two
//! more peek under it, and all of them are spread out while the pointer is over them. The state is
//! in `app/notices.rs`.

use rune::{
    El, Icon, Key, KeyEvent, LiveRegion, ScrollSpec, Tx, col, el, icon, row, row_reverse, text,
};
use talia_native_client::notices::{Hold, VISIBLE, is_long};
use talia_native_parts::button::{Button, IconButton, Size, Square, Variant};
use talia_native_parts::dialog;
use talia_native_parts::link::{Link, Tone};
use talia_native_parts::news::comes_and_goes;
use talia_native_parts::notice;

use crate::app::notices::{Kind, Notice, Place};
use crate::app::{App, Main};
use crate::icons;
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY, TINY_MEDIUM};

/// The key of the element the messages stand in.
pub(crate) const NOTICES: &str = "notices";
/// Below the title bar.
const TOP: f32 = 52.0;
/// The height of the row of tools of a page or a device under it.
const TOOLS: f32 = 50.0;
const INSET: f32 = 16.0;
const WIDTH: f32 = 360.0;
/// How far one behind the front peeks out below it, and how much narrower it is on each side.
pub(crate) const PEEK: f32 = 12.0;
const NARROWER: f32 = 18.0;
/// How far the cross stands out over the corner.
const OVERHANG: f32 = 7.0;
/// How far the button that copies reaches past the line of the title, over it and under it.
const COPY_OUT: f32 = 3.0;
/// A long text that was opened scrolls from this height.
const OPEN: f32 = 192.0;

/// The messages of every server on the window: those of one beside the one with the keyboard stand
/// left of its, and what is pressed there is done on that server.
pub fn all(app: &App, main: &Main, dark: bool, window: f32) -> Vec<El> {
    let mut all: Vec<El> = view(app, main, dark, window).into_iter().collect();
    for (server, beside) in app.on_screen(main).skip(1) {
        let right = INSET + depth(all.len()) * (WIDTH + INSET);
        all.extend(of_server(app, server, beside, dark, window, right));
    }
    // A server out of sight keeps the messages whose buttons are its own, and the web app has
    // every message on the window.
    for (server, aside) in app.machines.every_parked_by_id() {
        if aside.speaks_from_aside() {
            let right = INSET + depth(all.len()) * (WIDTH + INSET);
            all.extend(of_server(app, server, aside, dark, window, right));
        }
    }
    all
}

/// Hears when a dialog comes over the window or goes: what stood there goes under it. It is not
/// seen.
pub fn hears_dialogs() -> El {
    let open = dialog::open();
    el().key(format!("dialogs-open:{}:{}", open.cards, open.came))
        .a11y_hidden()
        .absolute(0.0, 0.0)
        .on_mount(move |app: &mut App, tx: &mut Tx| {
            if !app.dialogs_are(open) {
                tx.live_only();
            }
        })
}

fn of_server(
    app: &App,
    server: &str,
    main: &Main,
    dark: bool,
    window: f32,
    right: f32,
) -> Option<El> {
    let region = app.drawn_in(server, || view(app, main, dark, window))?;
    let region = region
        .key(format!("{NOTICES}:{server}"))
        .label(format!("Notifications of {}", main.environment))
        .pin(None, Some(top(main)), Some(right), None);
    Some(crate::pane_view::own(main.pane(), region))
}

/// The messages that are on the screen, the newest first.
pub(crate) fn visible(main: &Main) -> Vec<(u64, &Notice)> {
    { main.notices.stack.entries().iter() }
        .filter(|entry| main.shows_notice(&entry.item))
        .take(VISIBLE)
        .map(|entry| (entry.id, &entry.item))
        .collect()
}

/// Every message on the window, by its server and its number.
pub(crate) fn standing(app: &App) -> Vec<(String, u64)> {
    let mut all = Vec::new();
    let mut of = |server: &str, main: &Main| {
        all.extend({ visible(main).into_iter() }.map(|(id, _)| (server.to_owned(), id)));
    };
    let Some(main) = app.main() else {
        return Vec::new();
    };
    for (server, main) in app.on_screen(main) {
        of(server, main);
    }
    for (server, aside) in app.machines.every_parked_by_id() {
        if aside.speaks_from_aside() {
            of(server, aside);
        }
    }
    all
}

/// Where the stack starts. The web app's always starts below the title bar.
pub(crate) fn top(main: &Main) -> f32 {
    let under = visible(main).iter().any(|(_, one)| one.below_tools);
    if under { TOP + TOOLS } else { TOP }
}

pub fn view(app: &App, main: &Main, dark: bool, window: f32) -> Option<El> {
    let shown = visible(main);
    let left = main.notices.left().map(|place| left(place, top(main)));
    if shown.is_empty() {
        let place = col()
            .key("notices-left")
            .a11y_hidden()
            .pin(None, Some(top(main)), Some(INSET), None)
            .w(WIDTH.min(window - 2.0 * INSET))
            .raise()
            .modal_exempt(true);
        return left.map(|left| place.child(left));
    }
    let look = app.look(dark);
    let spread = main.notices.stack.is_spread();
    let cards = shown.into_iter().enumerate().map(|(place, (id, notice))| {
        let card = card(
            look,
            id,
            notice,
            main.notices.is_copied(id),
            place == 0 || spread,
        );
        if spread || place == 0 {
            // Over the ones that peek from under it.
            return card.paint_order(VISIBLE_ORDER);
        }
        let down = PEEK * depth(place);
        let narrower = NARROWER * depth(place);
        card.pin(Some(narrower), Some(down), Some(narrower), Some(-down))
            .paint_order(VISIBLE_ORDER - i16::try_from(place).unwrap_or(VISIBLE_ORDER))
    });
    Some(
        notice::stack(comes_and_goes(col().key(NOTICES)), INSET)
            .role("region")
            .label("Notifications")
            .pin(None, Some(top(main)), Some(INSET), None)
            .w(WIDTH.min(window - 2.0 * INSET))
            .gap(PEEK)
            // Over Settings and a dialog that was open before it, and pressable there.
            .raise()
            .modal_exempt(true)
            .on_hover_change(|app: &mut App, over: bool, _: &mut Tx| {
                let now = app.time();
                if let Some(main) = app.main_mut() {
                    main.hold_notices(Hold::Pointer, over, now);
                }
            })
            .on_focus_within_change(|app: &mut App, within: bool, tx: &mut Tx| {
                let now = app.time();
                // A press focuses a button too; only the keyboard holds the messages.
                let on = within && tx.focus_visible();
                if let Some(main) = app.main_mut() {
                    main.hold_notices(Hold::Keyboard, on, now);
                }
            })
            .on_layout_tx(|app: &mut App, [.., high]: [f32; 4], tx: &mut Tx| {
                if let Some(main) = app.main_mut() {
                    main.notices.stands(high);
                }
                tx.live_only();
            })
            .children(left)
            // The gaps between spread cards are the messages' too: the one under the pointer when
            // they spread is where a peeking card was.
            .child(ground("ground").pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)))
            .children(cards),
    )
}

/// Takes the presses on its empty places: `hit` alone lets them through to what is underneath.
fn ends_here(el: El) -> El {
    el.hit()
        .preserve_focus_on_press(true)
        .on_press(|_: &mut App| {})
}

/// What lies under the cards and only takes presses.
fn ground(key: &'static str) -> El {
    ends_here(el().key(key)).role("group").a11y_hidden()
}

/// Where a card that just left stood, with its cross over the corner: the second press of a
/// double one ends here, as on the web app's card while it slides out. `from` is where the
/// messages start now.
fn left(place: Place, from: f32) -> El {
    let down = place.top - from - OVERHANG;
    ground("message-gone")
        .pin(Some(0.0), Some(down), Some(-OVERHANG), None)
        .h(place.high + OVERHANG)
}

/// "Settled, Undo" in the free space of the sidebar's foot (`SidebarThreadUndoNotice`).
pub fn undo(app: &App, look: &Look, main: &Main) -> Option<El> {
    let (done, count) = app.newest_undo(main)?;
    // Laid out as the web app's, where whatever does not fit goes to a second line that is cut
    // away. The icon takes no room beside the word, so it is out of sight while the word fits
    // and stands for it where the word does not.
    let button = row()
        .key("undo-last")
        .role("button")
        .focusable(true)
        .label("Undo")
        .h(24.0)
        .min_w(0.0)
        .shrink()
        .flex_wrap()
        .clip_rounded(6.0)
        .justify_end()
        .hover_fill(look.hover)
        .on_press(|app: &mut App| {
            app.undo_newest();
        })
        .child(
            el().key("undo-icon")
                .ml(-16.0)
                .size(16.0, 24.0)
                .center()
                .child(icon(&icons::UNDO, 14.0).color(look.text)),
        )
        .child(
            el().key("undo-word")
                .h(24.0)
                .px(6.0)
                .center()
                .child(text("Undo").font(TINY_MEDIUM).color(look.text)),
        );
    // What was done stands beside the button whole, or not at all.
    let offer = row_reverse()
        .key("undo-notice")
        .role("group")
        .label(format!("{}, Undo", done.summary(count)))
        .w(0.0)
        .grow(1.0)
        .min_w(16.0)
        .h(24.0)
        .flex_wrap()
        .clip_rounded(0.0)
        .items_center()
        .child(button)
        .child(
            text(done.short(count))
                .key("undo-summary")
                .font(TINY)
                .color(look.muted)
                .mr(4.0),
        );
    // Where not even the icon has room, the whole offer goes to the line that is cut away.
    // It has a key, because the buttons before it in the foot are not the same on every page.
    let undo = comes_and_goes(row().key("undo"));
    Some(
        notice::offer(undo)
            .grow(1.0)
            .min_w(0.0)
            .h(24.0)
            .flex_wrap()
            .clip_rounded(0.0)
            .child(el().w(0.0).h(24.0))
            .child(offer),
    )
}

const VISIBLE_ORDER: i16 = 8;

/// How far behind the front one.
fn depth(place: usize) -> f32 {
    f32::from(u8::try_from(place).unwrap_or(u8::MAX))
}

fn sign(look: &Look, kind: Kind) -> (&'static Icon, rune::Color) {
    match kind {
        Kind::Error => (&icons::ERROR, look.failed),
        Kind::Warning => (&icons::WARNING, look.waiting),
        Kind::Success => (&icons::CIRCLE_CHECK, look.done),
        Kind::Info => (&icons::INFO, look.working),
        Kind::Loading => (&icons::RUNNING, look.muted),
    }
}

/// One message; `whole` is false for one that only peeks out from under another.
fn card(look: &Look, id: u64, notice: &Notice, copied: bool, whole: bool) -> El {
    let card = ends_here(col().key(format!("notice-{id}")))
        .radius(12.0)
        .fill(look.raised)
        .border(1.0, look.line)
        .box_shadow(look.raised_shadow);
    let card = notice::message(card, INSET);
    // One that peeks has no width of its own: the pins that hold it make it narrower.
    if !whole {
        // Not a button, which something that takes a press would be by itself.
        return card.role("group").a11y_hidden();
    }
    let card = card.w_full();
    let role = if notice.kind == Kind::Error {
        "alert"
    } else {
        "status"
    };
    let (mark, ink) = sign(look, notice.kind);
    // The spinner stands still, as the list's does: a turning one draws the window without end.
    let mark = icon(mark, 15.0).color(ink);
    card.role(role)
        .label(notice.title.clone())
        // Said by `Main::tell_notices`, once and with its buttons.
        .live_region(LiveRegion::Off)
        .on_key(move |app: &mut App, event: &KeyEvent, tx: &mut Tx| {
            let closes = event.key == Key::Escape;
            if let Some(main) = app.main_mut().filter(|_| closes) {
                main.close_notice(id);
                main.leave_notices(tx);
            }
            closes
        })
        .child(
            row()
                .key("content")
                .pl(12.0)
                .pr(10.0)
                .py(10.0)
                .gap(10.0)
                .items_start()
                .child(el().key("icon").h(18.0).center().child(mark))
                .child(words(look, id, notice))
                .children(notice.copy.then(|| copy(look, id, copied))),
        )
        .child(close(look, id))
}

fn words(look: &Look, id: u64, notice: &Notice) -> El {
    let title = text(notice.title.clone())
        .key("title")
        .font(SMALL_MEDIUM)
        .color(look.text)
        .wrap()
        .wrap_anywhere()
        .selectable(true);
    let mut words = col()
        .key("words")
        .grow(1.0)
        .min_w(0.0)
        .gap(2.0)
        // Clear of the close button.
        .pr(8.0)
        .child(title);
    if let Some(said) = &notice.text {
        let long = is_long(notice.kind, said);
        let said = text(said.clone())
            .key("text")
            .font(SMALL)
            .color(look.muted)
            .wrap()
            .wrap_anywhere()
            .selectable(true);
        words = words.child(if long && notice.open {
            col()
                .key("long")
                .max_h(OPEN)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(said)
        } else if long {
            said.max_lines(4)
        } else {
            said
        });
        if long {
            let label = if notice.open {
                "Show less"
            } else {
                "Show more"
            };
            words = words.child(
                Link::new(label)
                    .tone(Tone::Muted)
                    .font(TINY_MEDIUM)
                    .build(look.paint())
                    .key("more")
                    .py(2.0)
                    .self_start()
                    .on_press(move |app: &mut App| {
                        if let Some(main) = app.main_mut() {
                            main.open_notice(id);
                        }
                    }),
            );
        }
    }
    let mut buttons = Vec::new();
    for (at, (label, _)) in notice.kept.iter().enumerate() {
        let kept = action(look, label, false)
            .key(format!("action:{label}"))
            .on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.press_kept(id, at);
                }
            });
        buttons.push(kept);
    }
    for (button, other) in [(&notice.other, true), (&notice.button, false)] {
        let Some((label, _)) = button else { continue };
        let button = action(look, label, !other)
            .key(if other { "other" } else { "action" })
            .on_press(move |app: &mut App, tx: &mut Tx| {
                if let Some(main) = app.main_mut() {
                    main.press_notice(id, other, tx);
                }
            });
        buttons.push(button);
    }
    if !buttons.is_empty() {
        words = words.child(
            row()
                .key("actions")
                .pt(6.0)
                .gap(8.0)
                .flex_wrap()
                .children(buttons),
        );
    }
    words
}

/// A button below what a message says; the one that closes it is the dark one.
fn action(look: &Look, label: &str, main: bool) -> El {
    let variant = if main {
        Variant::Default
    } else {
        Variant::Secondary
    };
    let button = Button::new(label).size(Size::Compact).variant(variant);
    button.build(look.paint())
}

fn small_button(label: &str, sign: &'static Icon) -> IconButton {
    IconButton::new(sign, label)
        .variant(Variant::GhostMuted)
        .help(label)
}

fn copy(look: &Look, id: u64, copied: bool) -> El {
    let (label, mark) = if copied {
        ("Copied error", &icons::CHECK)
    } else {
        ("Copy error", &icons::COPY)
    };
    let button = small_button(label, mark).size(Square::Xs);
    let button = button.build(look.paint()).key("copy");
    // As the web app has it: the line of the title does not grow by it.
    button
        .my(-COPY_OUT)
        .on_press(move |app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.copy_notice(id, tx);
            }
        })
}

/// The round button over the card's corner.
fn close(look: &Look, id: u64) -> El {
    small_button("Dismiss notification", &icons::CLOSE)
        .icon_size(12.0)
        .build(look.paint())
        .key("close")
        .size(22.0, 22.0)
        .radius(11.0)
        .fill(look.raised)
        .border(1.0, look.line)
        .pin(None, Some(-OVERHANG), Some(-OVERHANG), None)
        .on_press(move |app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.close_notice(id);
                main.leave_notices(tx);
            }
        })
}
