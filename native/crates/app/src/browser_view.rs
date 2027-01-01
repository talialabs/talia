//! What a browser tab of the panel holds: the address row, and under it the page as the server
//! draws it or as this computer's web engine runs it ([`browser_here_view`]), with what a browser
//! shows around a page.

use rune::{
    Align, Color, Cursor, Drag, El, Icon, Key, KeyEvent, MagnifyEvent, Mods, Phase, PointerButton,
    PointerEvent, ScrollSpec, SurfaceFit, Tx, WheelEvent, col, el, icon, row, text,
};
use rune_kit::TextInput;
use talia_native_client::browser::history::{self, Visit};
use talia_native_client::browser::stream::{GONE, SET_UP_THE_HOST, UNAVAILABLE, host_setup};
use talia_native_client::browser::{Act, Button as Mouse, Controller, Input, Tab, modifiers};
use talia_native_client::places::actions::address;
use talia_native_parts::button::{Button, IconButton, Size, Square, Variant};
use talia_native_parts::values;

use crate::app::browser::{ADDRESS, Area, Live, PAGE, Pressed, VIEW};
use crate::app::notices::Notice;
use crate::app::{App, Main};
use crate::left::Left as _;
use crate::look::{Look, SMALL, TINY, TITLE};
use crate::pressed_words;
use crate::rows::copy_button;
use crate::{
    browser_extras, browser_extras_more, browser_float_view, browser_here_view, icons, pane_view,
};

/// What Chrome's codes of a page that did not answer mean (`PREVIEW_ERROR_CODE_MESSAGES`).
const ERRORS: [(&str, &str); 14] = [
    ("ERR_NAME_NOT_RESOLVED", "DNS address could not be found"),
    (
        "ERR_NAME_RESOLUTION_FAILED",
        "DNS address could not be found",
    ),
    ("ERR_CONNECTION_REFUSED", "Connection refused"),
    (
        "ERR_SOCKS_CONNECTION_FAILED",
        "Could not reach this port on the environment",
    ),
    ("ERR_CONNECTION_RESET", "Connection was reset"),
    ("ERR_CONNECTION_CLOSED", "Connection was closed"),
    ("ERR_CONNECTION_TIMED_OUT", "Connection timed out"),
    ("ERR_INTERNET_DISCONNECTED", "No internet connection"),
    ("ERR_TIMED_OUT", "Connection timed out"),
    (
        "ERR_CERT_AUTHORITY_INVALID",
        "Certificate authority is not trusted",
    ),
    (
        "ERR_CERT_COMMON_NAME_INVALID",
        "Certificate hostname mismatch",
    ),
    (
        "ERR_CERT_DATE_INVALID",
        "Certificate is expired or not yet valid",
    ),
    ("ERR_TOO_MANY_REDIRECTS", "Too many redirects"),
    ("", "Network error"),
];

/// `can_save`: there is a folder that a download can be saved into.
pub fn view(look: &Look, main: &Main, tab: &str, can_save: bool) -> El {
    let Some(tab) = main.browser_tab(tab) else {
        return col()
            .grow(1.0)
            .center()
            .child(text("Opening the browser…").font(SMALL).color(look.muted));
    };
    let live = main.page.live.as_ref().filter(|live| live.tab == tab.id);
    col()
        .key(VIEW)
        .grow(1.0)
        .min_h(0.0)
        .child(chrome(look, main, tab, live, can_save))
        .children(strip(look, live, tab).filter(|_| !tab.here))
        .children(browser_extras_more::toolbar(look, main, tab))
        .children(browser_here_view::find_bar(look, main, live))
        .child(page(look, main, tab, live, can_save))
}

/// Somebody else moves the page, or this session may only look.
fn read_only(live: Option<&Live>) -> bool {
    let control = live.and_then(|live| live.control.as_ref());
    control.is_some_and(|control| {
        !control.operate || matches!(control.controller, Controller::Agent | Controller::Another)
    })
}

fn sends(input: Input) -> impl Fn(&mut App) + 'static {
    move |app: &mut App| {
        if let Some(main) = app.main_mut() {
            main.tell_browser(&input);
        }
    }
}

fn button(look: &Look, sign: &'static Icon, name: &'static str, input: Input, on: bool) -> El {
    let button = IconButton::new(sign, name)
        .size(Square::Xs)
        .icon_size(14.0)
        .disabled(!on)
        .build(look.paint())
        .key(format!("browser:{name}"));
    if on {
        button.on_press(sends(input))
    } else {
        button
    }
}

/// The web app's small `secondary` button, with a sign before its words or none.
fn pill(look: &Look, size: Size, sign: Option<&'static Icon>, words: &str, on: bool) -> El {
    let pill = Button::new(words)
        .size(size)
        .variant(Variant::Secondary)
        .disabled(!on);
    match sign {
        Some(sign) => pill.icon(sign).icon_size(12.0),
        None => pill,
    }
    .build(look.paint())
}

fn open_outside(app: &mut App, tx: &mut Tx, url: &str) {
    if tx.open_url(url).is_err()
        && let Some(main) = app.main_mut()
    {
        main.notify(Notice::error("This link cannot be opened here").text(url.to_owned()));
    }
}

/// In a narrower panel the address needs the room of that button while the button is not seen.
const NARROW: f32 = 440.0;
/// What an address of this computer needs with the longest port, `http://localhost:65535/`, and the
/// button that comes with the pointer: cut in its port, it would name another server.
const WITH_PORT: f32 = 180.0;
/// What else stands in one line with it. In a panel with less room than for both, the address has a
/// line of its own, under the buttons.
const BESIDE_PORT: f32 = 226.0;
/// How much wider the button of a recording is while it says the time.
const RECORDING: f32 = 60.0;
/// Beside the address in a line of its own: the room at both ends, and before the address.
const AROUND: f32 = 30.0;
/// The least of a profile's name that says anything.
const LEAST_NAME: f32 = 48.0;

/// The address in the computer's own browser, on the pointer's arrival at the field. `at_once`: it
/// does not fade, as the words take its place when it goes.
fn outside(look: &Look, url: &str, at_once: bool) -> El {
    let url = url.to_owned();
    let button = IconButton::new(&icons::EXTERNAL, "Open in system browser")
        .size(Square::Xs)
        .icon_size(13.0)
        .build(look.paint())
        .key("browser-outside")
        .group_opacity(0.0, 1.0)
        .on_press(move |app: &mut App, tx: &mut Tx| open_outside(app, tx, &url));
    let button = if at_once {
        talia_native_parts::list::at_once(button)
    } else {
        button
    };
    row()
        .key("browser-outside-place")
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .pr(3.0)
        .items_center()
        .justify_end()
        .child(button)
}

/// Back, forward, reload and the address.
fn to_address(app: &mut App, tx: &mut Tx, ring: bool) {
    if let Some(main) = app.main() {
        tx.focus_in(main.pane_key(), ADDRESS, ring);
    }
}

fn chrome(look: &Look, main: &Main, tab: &Tab, live: Option<&Live>, can_save: bool) -> El {
    let control = live.and_then(|live| live.control.as_ref());
    let yours = control.is_some_and(|control| control.yours());
    let reload = if tab.loading {
        button(look, &icons::CLOSE, "Stop", Input::Stop, yours)
    } else {
        let can = yours && !tab.url.is_empty();
        button(look, &icons::SYNC, "Refresh", Input::Reload, can)
    };
    let pane = main.pane();
    let address = TextInput::new(&main.page.address)
        .label("Search or enter URL")
        .placeholder("Search or enter URL")
        .width(None)
        .height(30.0)
        .text_style(SMALL)
        .select_all_on_focus(true)
        .read_only(read_only(live))
        .on_edit(move |app: &mut App| app.text_in(pane, |pane| Some(&mut pane.page.address)))
        .on_key_preview(|app: &mut App, event: &KeyEvent, tx: &mut Tx| {
            // Escape brings the page's address back.
            if event.key != Key::Escape {
                return false;
            }
            if let Some(main) = app.main_mut() {
                main.typing_address(false);
            }
            tx.blur();
            true
        })
        .on_submit(|app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.submit_address();
                main.typing_address(false);
                tx.focus_in(main.pane_key(), PAGE, false);
            }
        })
        .build(&look.kit)
        .key(ADDRESS)
        // What has the keyboard is the field within.
        .on_focus_within_change(|app: &mut App, focused: bool, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.typing_address(focused);
            }
        });
    let web = tab.url.starts_with("http://") || tab.url.starts_with("https://");
    // A long address ends before the button that comes with the pointer: always, or in a narrow panel
    // while it is there. The words begin at the left and stay where they are.
    let narrow = main.page.area.is_some_and(|area| area.width < NARROW);
    let is_there = main.page.address_pointed || main.page.address_reached;
    let address = if web && !main.page.typing && (is_there || !narrow) {
        address.pr(30.0)
    } else {
        address
    };
    // An empty tab has the keyboard in its address, ready for one.
    let address = if tab.url.is_empty() && yours {
        address.autofocus()
    } else {
        address
    };
    // The first click takes the whole address, as in a browser: a click in the field itself only
    // places the caret.
    let first = (!main.page.typing).then(|| {
        el().key("browser-address-first")
            .role("button")
            .label("Edit address")
            .absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .cursor(Cursor::Text)
            .on_press(|app: &mut App, tx: &mut Tx| to_address(app, tx, false))
    });
    let outside = (web && !main.page.typing).then(|| outside(look, &tab.url, narrow));
    let moves = row()
        .key("browser-moves")
        .gap(2.0)
        .child(button(
            look,
            &icons::BACK,
            "Back",
            Input::Back,
            yours && tab.back,
        ))
        .child(button(
            look,
            &icons::FORWARD,
            "Forward",
            Input::Forward,
            yours && tab.forward,
        ))
        .child(reload);
    let field = el()
        .key("browser-field")
        .hover_group()
        .on_hover_change(move |app: &mut App, on: bool, _: &mut Tx| {
            if let Some(main) = app.main_with_mut(pane) {
                main.in_pane(pane, |main| main.page.address_pointed = on);
            }
        })
        // A press leaves the keyboard on the button too, which is not seen for that.
        .on_focus_within_change(move |app: &mut App, on: bool, tx: &mut Tx| {
            let reached = on && tx.focus_visible();
            if let Some(main) = app.main_with_mut(pane) {
                main.in_pane(pane, |main| main.page.address_reached = reached);
            }
        })
        .child(address)
        .children(first)
        .children(outside);
    let width = main.page.area.map(|area| area.width);
    // In a very narrow panel the name gives way, and the address is still read whole.
    let name = width.map_or(values::PROFILE_WIDE, |width| width - AROUND - WITH_PORT);
    let name = name.clamp(LEAST_NAME, values::PROFILE_WIDE);
    let profile = browser_extras_more::badge(look, main, tab, name);
    let recording = main.page_recording_time(&tab.id).map_or(0.0, |_| RECORDING);
    let named = { profile.as_ref() }.map_or(0.0, |_| values::PROFILE_WIDE + 6.0);
    let least = WITH_PORT + BESIDE_PORT + named + recording;
    let low = width.is_some_and(|width| width < least);
    let high = if low { 84.0 } else { 50.0 };
    // The page's way to being there, under the row: over it, so nothing moves when it goes.
    let loading = tab.loading.then(|| {
        el().key("browser-loading")
            .role("progressbar")
            .label("Loading")
            .absolute(0.0, high - 2.0)
            .w_full()
            .h(2.0)
            .fill(look.link)
    });
    let line = row()
        .key("browser-row")
        .children(loading)
        .h(high)
        .px(12.0)
        .gap(6.0)
        .items_center();
    let after = [
        crate::browser_mark_view::button(look, main, &tab.id),
        record_button(look, main, tab, live, can_save),
        Some(browser_float_view::float_button(look, &tab.id)),
        Some(browser_extras_more::more(look, main, tab)),
    ];
    let after = after.into_iter().flatten();
    // Keyed, and the field in it: the profile's badge before them is only sometimes there.
    let address = row()
        .key("browser-address-room")
        .min_w(0.0)
        .gap(6.0)
        .items_center();
    let field = field.grow(1.0).min_w(0.0);
    if low {
        // The first line has no room for a name beside the buttons.
        line.flex_wrap()
            .child(moves)
            .child(el().grow(1.0))
            .children(after)
            .child(address.w_full().children(profile).child(field))
    } else {
        line.child(moves)
            .children(profile)
            .child(address.grow(1.0).child(field))
            .children(after)
    }
}

/// Starts a recording of the page, or, with the time it has run, ends it.
fn record_button(
    look: &Look,
    main: &Main,
    tab: &Tab,
    live: Option<&Live>,
    can_save: bool,
) -> Option<El> {
    let time = main.page_recording_time(&tab.id);
    let is_drawn = live.is_some_and(|live| live.size.is_some() || live.here);
    let seen = is_drawn && (!tab.here || main.shows_page_here()) && !tab.url.is_empty();
    if time.is_none() && !(can_save && seen) {
        return None;
    }
    let id = tab.id.clone();
    let button = match time {
        Some(time) => Button::new(time)
            .size(Size::Xs)
            .variant(Variant::DestructiveOutline)
            .icon(&icons::STOP)
            .icon_size(12.0)
            .build(look.paint())
            .label("Stop recording"),
        None => IconButton::new(&icons::CIRCLE, "Record page")
            .size(Square::Xs)
            .icon_size(14.0)
            .build(look.paint()),
    };
    let button = button.key("browser-record");
    Some(button.on_press(move |app: &mut App| app.toggle_page_recording(&id)))
}

/// Who moves the page, and the button that changes it. Without a word from the server the page is
/// not live, and this line says so.
fn strip(look: &Look, live: Option<&Live>, tab: &Tab) -> Option<El> {
    let control = live.and_then(|live| live.control.as_ref());
    let yours = control.is_some_and(|control| control.yours());
    if tab.url.is_empty() && (yours || control.is_none()) {
        return None;
    }
    let (words, input) = if yours {
        ("Release control", Input::ReleaseControl)
    } else {
        ("Take control", Input::TakeControl)
    };
    let change = control.filter(|control| control.operate).map(|control| {
        let on = control.controller != Controller::Another;
        let button = pill(look, Size::Xs, None, words, on).key("browser-control");
        if on {
            button.on_press(sends(input))
        } else {
            button
        }
    });
    let said = control.map_or("Connecting...", |control| control.label());
    Some(
        row()
            .key("browser-strip")
            .h(32.0)
            .px(8.0)
            .gap(8.0)
            .items_center()
            .border_sides([0.0, 0.0, 1.0, 0.0], look.line)
            .child(
                text(said)
                    .font(TINY)
                    .color(look.muted)
                    .grow(1.0)
                    .min_w(0.0)
                    .truncate()
                    .help(said),
            )
            .children(change),
    )
}

/// The room for the page.
pub(crate) fn page(look: &Look, main: &Main, tab: &Tab, live: Option<&Live>, can_save: bool) -> El {
    let blank = tab.url.is_empty();
    // A page of this computer's own is an element in the room.
    let room = if tab.here && !blank {
        el().key(browser_here_view::ROOM)
    } else {
        let label = if blank {
            "Browser".to_owned()
        } else {
            tab.label()
        };
        el().key(PAGE).role("document").label(label)
    };
    let mut room = room
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .clip_rounded(0.0)
        .on_layout_tx(|app: &mut App, rect: [f32; 4], tx: &mut Tx| {
            let now = app.time();
            let scale = tx.scale();
            if let Some(main) = app.main_mut() {
                let area = Area {
                    width: rect[2],
                    height: rect[3],
                    scale,
                };
                main.browser_area(area, now);
            }
        });
    if blank {
        // A browser that cannot start says so over the empty page: nothing there would answer.
        let over = live.filter(|live| live.over.is_some());
        return room
            .child(empty(look, main))
            .children(over.and_then(|live| notice(look, tab, Some(live))));
    }
    // Under the download cards, which say where the file went.
    let mut file = browser_extras_more::not_shown(look, tab, can_save);
    let covered = file.is_some();
    if let Some(live) = live {
        room = if live.here {
            let page = browser_here_view::page(main, tab);
            let over = (page.is_some() && browser_here_view::is_marked(main)).then(|| {
                let over = el().key(PAGE).role("document").label(tab.label());
                let over = takes_input(over.absolute(0.0, 0.0).w_full().h_full(), live);
                crate::browser_mark_view::pointed(browser_here_view::with_keys(over, main), main)
            });
            room.children(page).children(over)
        } else {
            takes_input(room, live).child(
                el().absolute(0.0, 0.0)
                    .w_full()
                    .h_full()
                    .pixels_fit(&live.picture, SurfaceFit::Fit),
            )
        };
        let control = live.control.as_ref();
        let yours = control.is_some_and(|control| control.yours());
        let agent = control.is_some_and(|control| control.controller == Controller::Agent);
        room = room.children(browser_extras::pointer(look, main, tab, agent));
        room = room.children(choices(look, main, live));
        // Under what the page asks: the marking covers no dialog and no password.
        room = crate::browser_mark_view::over(room, look, main, &tab.id);
        room = room.children(
            browser_extras::sign_in(look, main, yours).or_else(|| dialog(look, main, live)),
        );
        room = room.children(file.take());
        room = room.children(browser_extras::overlays(
            look, main, &tab.id, yours, can_save,
        ));
    }
    let here = live.filter(|live| live.here);
    let own = here.and_then(|_| browser_here_view::notice(look, main, tab));
    room.children(file)
        .children(own.or_else(|| notice(look, tab, live)).filter(|_| !covered))
}

fn pressed(button: PointerButton) -> Mouse {
    match button {
        PointerButton::Secondary => Mouse::Right,
        PointerButton::Middle => Mouse::Middle,
        _ => Mouse::Left,
    }
}

fn held(mods: Mods) -> u8 {
    modifiers(mods.alt, mods.ctrl, mods.logo, mods.shift)
}

/// How far a pinch is as a wheel's `deltaY`.
fn pinched(event: &MagnifyEvent) -> f32 {
    if !event.wheel {
        // Chromium's `touchpad_pinch_event_queue.cc`. No pinch makes it smaller than nothing.
        return -100.0 * (1.0 + event.delta).max(0.01).ln();
    }
    // It was one, which Rune has made into a scale (`pinch_wheel`): back to a wheel's size,
    // without the app's own zoom.
    event
        .ticks
        .map_or(-200.0 * event.delta, |ticks| -120.0 * ticks)
}

/// The pointer, the wheel and the keys go to the page.
fn takes_input(room: El, live: &Live) -> El {
    let connected = live.connected;
    let room = room
        .focusable(true)
        .pointer_buttons([
            PointerButton::Primary,
            PointerButton::Secondary,
            PointerButton::Middle,
            PointerButton::Back,
            PointerButton::Forward,
        ])
        .on_drag(|app: &mut App, drag: &mut Drag, tx: &mut Tx| {
            // The mouse's thumb buttons go back and forward, as in a browser; the page is not
            // pressed by them.
            let history = match tx.button() {
                PointerButton::Back => Some(Input::Back),
                PointerButton::Forward => Some(Input::Forward),
                _ => None,
            };
            let button = pressed(tx.button());
            let Some(main) = app.main_mut() else { return };
            if let Some(history) = history {
                if matches!(drag.phase, Phase::Up) {
                    main.tell_browser(&history);
                }
                return;
            }
            let act = match drag.phase {
                Phase::Down => {
                    tx.focus_in(main.pane_key(), PAGE, false);
                    Act::Down
                }
                Phase::Move => Act::Move,
                Phase::Up => Act::Up,
            };
            let at = (drag.x, drag.y);
            main.browser_mouse(act, at, button, drag.clicks, held(drag.press_mods));
        })
        .on_pointer_move_local(|app: &mut App, event: PointerEvent, _: &mut Tx| {
            if event.pressing {
                return;
            }
            if let Some(main) = app.main_mut() {
                main.browser_mouse(Act::Move, (event.x, event.y), Mouse::None, 0, 0);
            }
        })
        .on_hover_change(|app: &mut App, inside, _: &mut Tx| {
            if let Some(main) = app.main_mut()
                && !inside
            {
                main.browser_pointer_left();
            }
        })
        .on_wheel(|app: &mut App, event: WheelEvent, _: &mut Tx| {
            let Some(main) = app.main_mut() else {
                return false;
            };
            // The wheel says where the content goes; the page hears where the view goes.
            main.browser_wheel((event.x, event.y), (-event.dx, -event.dy), held(event.mods));
            true
        })
        // With this, Rune hands over the wheel with Control here, not above, on all but a Mac.
        .on_magnify(|app: &mut App, event: MagnifyEvent, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                let mods = held(tx.mods()) | modifiers(false, true, false, false);
                main.browser_pinch((event.x, event.y), pinched(&event), mods);
            }
            true
        })
        .on_key(|app: &mut App, event: &KeyEvent, tx: &mut Tx| key(app, true, event, tx))
        .on_key_up(|app: &mut App, event: &KeyEvent, tx: &mut Tx| key(app, false, event, tx))
        .on_focus_change(|app: &mut App, focused: bool, _: &mut Tx| {
            if let Some(main) = app.main_mut()
                && !focused
            {
                main.leave_browser_page();
            }
        });
    if connected {
        room.cursor(Cursor::Default)
    } else {
        room
    }
}

fn key(app: &mut App, down: bool, event: &KeyEvent, tx: &mut Tx) -> bool {
    let Some(main) = app.main_mut() else {
        return false;
    };
    match main.browser_key(down, event) {
        Pressed::No => false,
        Pressed::Done => true,
        Pressed::Leave => {
            tx.blur();
            true
        }
        Pressed::Paste => {
            let pane = main.pane();
            tx.read_clipboard(move |app: &mut App, content, _| {
                pane_view::act_in(app, pane, |app| {
                    if let Some(main) = app.main_mut() {
                        main.browser_type(content.text().to_owned());
                    }
                });
            });
            true
        }
    }
}

/// Words over the page, when there is something to say.
pub(crate) fn cover(look: &Look, children: Vec<El>) -> El {
    col()
        .key("browser-notice")
        .role("status")
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .center()
        .gap(8.0)
        .px(24.0)
        .fill(look.panel)
        .children(children)
}

pub(crate) fn line(look: &Look, words: impl Into<String>) -> El {
    text(words.into()).font(SMALL).color(look.muted).wrap()
}

pub(crate) fn title(look: &Look, words: impl Into<String>) -> El {
    text(words.into()).font(TITLE).color(look.text).wrap()
}

pub(crate) fn again(look: &Look, words: &'static str, press: impl Fn(&mut App) + 'static) -> El {
    pressed_words::act(words)
        .build(look.paint())
        .on_press(press)
        .key("browser-again")
}

/// The server's machine lacks what its browser needs: what to run there once.
fn host(look: &Look, reason: &str, press: impl Fn(&mut App) + 'static) -> Vec<El> {
    let setup = host_setup(reason);
    let words = if setup.sandbox {
        "This server's host blocks the sandbox its browser runs in. Run this once on the host, \
         then try again:"
    } else {
        "This server's host is missing libraries its browser needs. Run this once on the host, \
         then try again:"
    };
    let command = command_row(look, &setup.command);
    vec![line(look, words), command, again(look, "Try again", press)]
}

/// What to run in a terminal, with a button that copies it.
pub(crate) fn command_row(look: &Look, command: &str) -> El {
    row()
        .max_w(460.0)
        .gap(8.0)
        .items_center()
        .px(10.0)
        .py(6.0)
        .radius(8.0)
        .border(1.0, look.edge)
        .fill(look.raised)
        .child(
            text(command.to_owned())
                .font(TINY.mono())
                .color(look.text)
                .shrink()
                .min_w(0.0)
                .wrap_anywhere(),
        )
        .child(copy_button(
            look.muted,
            look.hover,
            "browser-setup-copy",
            "Copy command",
            command,
        ))
}

/// Why there is no page to see.
fn notice(look: &Look, tab: &Tab, live: Option<&Live>) -> Option<El> {
    let reconnect = |app: &mut App| {
        if let Some(main) = app.main_mut() {
            main.reconnect_browser();
        }
    };
    if let Some(live) = live
        && let Some((code, reason)) = &live.over
    {
        let children = match *code {
            GONE => vec![title(look, "This browser tab is closed.")],
            UNAVAILABLE => {
                let why = live.unavailable.as_ref().unwrap_or(reason);
                vec![
                    title(look, "The server's browser is not available."),
                    line(look, why.clone()),
                    again(look, "Try again", reconnect),
                ]
            }
            SET_UP_THE_HOST => host(look, reason, reconnect),
            _ => vec![
                title(look, "Browser connection was refused."),
                again(look, "Reconnect", reconnect),
            ],
        };
        return Some(cover(look, children));
    }
    if let Some(failure) = &tab.failure {
        let host = talia_native_client::browser::host(&tab.url).unwrap_or_else(|| tab.url.clone());
        let tries = [
            "Confirming the dev server is running",
            "Checking the proxy and the firewall",
            "Checking your connection",
        ];
        let said = failure.description.as_str();
        let code = if said.is_empty() {
            format!("ERR_{}", failure.code.unsigned_abs())
        } else {
            said.to_owned()
        };
        let meaning = ERRORS.iter().find(|(name, _)| *name == said);
        let mut children = vec![title(look, format!("{host} isn’t responding"))];
        children.extend(meaning.map(|(_, words)| line(look, *words)));
        children.extend([line(look, code), line(look, "Try:")]);
        children.extend(tries.map(|one| line(look, format!("• {one}"))));
        let url = tab.url.clone();
        let outside = pressed_words::act("Open in system browser")
            .build(look.paint())
            .on_press(move |app: &mut App, tx: &mut Tx| open_outside(app, tx, &url))
            .key("browser-unreachable-outside");
        let retry = again(look, "Retry", sends(Input::Reload));
        children.push(row().gap(8.0).child(outside).child(retry));
        return Some(cover(look, children));
    }
    let live = live?;
    if live.here || live.size.is_some() {
        return None;
    }
    let words = if live.connected && live.stalled {
        "The server's browser loaded this page but is not drawing it. Try reloading, or open the \
         page in a browser on this computer."
    } else if live.connected {
        "Loading the page…"
    } else {
        "Connecting to the server's browser…"
    };
    Some(cover(look, vec![line(look, words)]))
}

/// No page yet: what could be opened.
fn empty(look: &Look, main: &Main) -> El {
    // The ones that the project's actions say they serve come first, as in the web app.
    let actions = main.project_actions();
    let configured: Vec<u16> = { actions.iter() }
        .filter_map(|action| address::server_port(action.preview_url()?))
        .collect();
    let mut servers: Vec<_> = main.local_servers().iter().collect();
    servers.sort_by_key(|server| (!configured.contains(&server.port), server.port));
    let cards = servers.into_iter().map(|server| {
        let address = server.url.clone();
        let shown = format!("{}:{}", server.host, server.port);
        let process = server.process.clone().unwrap_or_else(|| "Listening".into());
        let open = pill(
            look,
            Size::Compact,
            Some(&icons::ARROW_UP_RIGHT),
            "Open",
            true,
        )
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.browse_to(address.clone());
            }
        })
        .key(format!("browser-server:{shown}"))
        .label(format!("Open {shown}"));
        row()
            .key(format!("browser-card:{shown}"))
            .w_full()
            .h(56.0)
            .px(12.0)
            .gap(10.0)
            .items_center()
            .radius(values::ROW_CARD)
            .fill(look.card)
            .border(1.0, look.line)
            .child(el().size(7.0, 7.0).radius(3.5).fill(look.done))
            .child(
                col()
                    .grow(1.0)
                    .min_w(0.0)
                    .gap(2.0)
                    .child(
                        text(shown.clone())
                            .font(SMALL.mono())
                            .color(look.text)
                            .truncate(),
                    )
                    .child(text(process).font(TINY).color(look.faint).truncate()),
            )
            .child(open)
    });
    let found = (!main.local_servers().is_empty()).then(|| {
        col()
            .key("browser-servers")
            .w_full()
            .gap(6.0)
            .child(text("Local servers").font(TINY).color(look.muted))
            .children(cards)
    });
    let url = pill(look, Size::Compact, Some(&icons::LINK), "Open URL", true)
        .on_press(|app: &mut App, tx: &mut Tx| to_address(app, tx, true))
        .key("browser-open-url");
    let sign = el()
        .size(40.0, 40.0)
        .radius(20.0)
        .center()
        .border(1.0, look.edge)
        .fill(look.raised)
        .box_shadow(look.raised_shadow)
        .child(icon(&icons::GLOBE, 18.0).color(look.muted));
    let hero = col()
        .w_full()
        .py(16.0)
        .gap(10.0)
        .items_center()
        .child(sign)
        .child(title(look, "No preview yet"))
        .child(
            col().w_full().max_w(300.0).child(
                line(
                    look,
                    "Start a dev server or open a URL. Agents can open pages here too.",
                )
                .w_full()
                .align(Align::Center),
            ),
        )
        .child(el().pt(4.0).child(url));
    let pages = main.recent_pages();
    let recent = (!pages.is_empty()).then(|| {
        col()
            .key("browser-recent")
            .w_full()
            .gap(2.0)
            .child(text("Recently used").font(TINY).color(look.muted))
            .children(pages.into_iter().map(|page| visited(look, page)))
    });
    col()
        .key("browser-empty")
        .w_full()
        .h_full()
        .px(22.0)
        .py(16.0)
        .items_center()
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(
            col()
                .w_full()
                .max_w(576.0)
                .gap(18.0)
                .child(hero)
                .children(found)
                .children(recent),
        )
}

/// One page the browser was taken to before (`PreviewRecentUrlCard`): its title and address,
/// and the cross that takes it out.
fn visited(look: &Look, page: Visit) -> El {
    let label = history::label(&page.url);
    let (open, forget) = (page.url.clone(), page.url.clone());
    let title = (!page.title.is_empty()).then(|| {
        text(page.title.clone())
            .font(SMALL)
            .color(look.text)
            .truncate()
    });
    let address = if title.is_some() {
        text(label.clone()).font(TINY).color(look.faint)
    } else {
        text(label.clone()).font(SMALL).color(look.text)
    };
    let open = row()
        .key(format!("browser-recent:{label}"))
        .role("button")
        .label(format!("Open {label}"))
        .focusable(true)
        .grow(1.0)
        .min_w(0.0)
        .h(32.0)
        .px(10.0)
        .gap(10.0)
        .items_center()
        .radius(7.0)
        .hover_fill(look.hover)
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.browse_to(open.clone());
            }
        })
        .child(icon(&icons::HISTORY, 13.0).color(look.faint))
        .children(title)
        .child(address.truncate());
    let forget = IconButton::new(&icons::CLOSE, format!("Remove {label} from history"))
        .size(Square::Xs)
        .icon_size(13.0)
        .build(look.paint())
        .key(format!("browser-forget:{label}"))
        .group_opacity(0.0, 1.0)
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.forget_page(&forget);
            }
        });
    row()
        .w_full()
        .gap(4.0)
        .items_center()
        .hover_group()
        .child(open)
        .child(forget)
}

/// The list of a `<select>`, which the server's browser does not draw itself.
fn choices(look: &Look, main: &Main, live: &Live) -> Option<El> {
    let menu = live.select.as_ref()?;
    let [left, top, _, height] = menu.rect;
    let (x, y) = main.browser_place(left, top + height)?;
    let options = (menu.options.iter().enumerate()).map(|(index, (words, disabled))| {
        let one = row()
            .key(format!("browser-option:{index}"))
            .role("option")
            .label(words.clone())
            .a11y_selected(usize::try_from(menu.selected) == Ok(index))
            .h(28.0)
            .px(10.0)
            .items_center()
            .radius(6.0)
            .child(
                text(words.clone())
                    .font(SMALL)
                    .color(if *disabled { look.faint } else { look.text })
                    .truncate(),
            );
        if *disabled {
            return one.aria_disabled(true);
        }
        one.focusable(true)
            .hover_fill(look.hover)
            .on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.browser_choose(index);
                }
            })
    });
    Some(
        col()
            .key("browser-options")
            .role("listbox")
            .label("Page select options")
            .closes(|app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.close_browser_choices();
                }
            })
            .absolute(x, y)
            .w(220.0)
            .max_h(240.0)
            .px(4.0)
            .py(4.0)
            .radius(9.0)
            .fill(look.raised)
            .border(1.0, look.edge)
            .box_shadow(look.raised_shadow)
            .hit()
            // It ends here: `hit` alone lets the pointer through to what is underneath.
            .preserve_focus_on_press(true)
            .on_press(|_: &mut App| {})
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .children(options),
    )
}

/// What the page asks with `alert`, `confirm` or `prompt`.
fn dialog(look: &Look, main: &Main, live: &Live) -> Option<El> {
    let control = live.control.as_ref()?;
    let dialog = control.dialog.as_ref()?;
    let answers = move |app: &mut App, accept: bool| {
        if let Some(main) = app.main_mut() {
            main.answer_browser_dialog(accept);
        }
    };
    let answer = |words: &'static str, variant, accept: bool| {
        Button::new(words)
            .variant(variant)
            .size(Size::Compact)
            .build(look.paint())
            .on_press(move |app: &mut App| answers(app, accept))
            .key(format!("browser-dialog:{words}"))
    };
    let pane = main.pane();
    let prompt = (dialog.kind == "prompt" && control.yours()).then(|| {
        TextInput::new(&live.answer)
            .label("Dialog response")
            .width(None)
            .height(28.0)
            .text_style(SMALL)
            .on_edit(move |app: &mut App| {
                app.text_in(pane, |pane| Some(&mut pane.page.live.as_mut()?.answer))
            })
            .on_submit(move |app: &mut App, _: &mut Tx| answers(app, true))
            .build(&look.kit)
            .key("browser-dialog-answer")
    });
    let buttons = if control.yours() {
        let dismiss = (dialog.kind != "alert").then(|| answer("Dismiss", Variant::Ghost, false));
        let row = row().key("browser-dialog-buttons").gap(8.0).justify_end();
        row.children(dismiss)
            .child(answer("Accept", Variant::Default, true))
    } else {
        let words = line(look, "Take control to respond.");
        row().key("browser-dialog-buttons").child(words)
    };
    Some(
        col()
            .key("browser-dialog-backdrop")
            .absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .center()
            .px(20.0)
            .fill(Color::BLACK.alpha(0.25))
            .hit()
            // It ends here: `hit` alone lets the pointer through to what is underneath.
            .preserve_focus_on_press(true)
            .on_press(|_: &mut App| {})
            .child(
                col()
                    .key("browser-dialog")
                    .role("dialog")
                    .label("Page dialog")
                    .w_full()
                    .max_w(360.0)
                    .px(14.0)
                    .py(14.0)
                    .gap(10.0)
                    .radius(12.0)
                    .fill(look.raised)
                    .border(1.0, look.edge)
                    .box_shadow(look.raised_shadow)
                    .child(
                        text(dialog.message.clone())
                            .font(SMALL)
                            .color(look.text)
                            .wrap(),
                    )
                    .children(prompt)
                    .child(buttons),
            ),
    )
}
