//! What is pressed, typed or scrolled in a pane is done in that pane, whichever has the keyboard,
//! and also when it is heard a frame later. Nobody has to think of it where a handler is written:
//! one walk over what a pane has drawn gives its id to all of them.
//!
//! Two things a walk does not reach, and which say their pane themselves: a field's text
//! (`on_edit`, which hands out the text itself: [`App::text_in`], [`App::field_of`]), and rows that are drawn later, whose function
//! calls [`own`] on each. What a handler puts off, such as a file dialog's answer, has to go back
//! to the pane too.
//!
//! A field that does not say its pane edits what the server with the keyboard has. It takes
//! nothing while its pane is of another server on the window.

use std::cell::Cell;
use std::rc::Rc;

use rune::el::{
    DragEndFn, DragFn, EditFn, InputCopyFn, InputKeyFn, InputPasteFn, InputPressFn, LayoutTxFn,
    LinkFn, LinkHandlerFn, LinkHoverFn, LinkHoverHandlerFn, LinkSecondaryFn,
    LinkSecondaryHandlerFn, PillPressFn, PointerFn, PressFn, SelectionChangeFn, SetValueFn, StepFn,
    VisibleRowsFn, WindowFocusFn,
};
use rune::{
    BoolHandler, DragEndHandler, DragHandler, DropFilesHandler, EditLens, El, InputCopyHandler,
    InputPasteHandler, InputPressHandler, Key, KeyEvent, KeyHandler, LayoutHandler, LinkHandler,
    LinkHoverHandler, LinkSecondaryHandler, MagnifyHandler, PillPressHandler, PointerHandler,
    SelectionChangeHandler, StateAccess, StepHandler, Tx, TxHandler, ValueHandler,
    VisibleRowsHandler, WakeKey, WheelHandler,
};
use talia_native_parts::popover;
use talia_native_parts::searched::TOLD;

use crate::app::right::Surface;
use crate::app::{App, Main, PaneId};

/// Whose handler it is.
#[derive(Clone)]
enum Of {
    Pane(PaneId),
    /// A page about a machine, which need not be on the window.
    Machine(Rc<str>),
}

/// Runs a handler where it belongs, and not at all when that is gone.
fn run_of<T: Default>(
    mut state: StateAccess<'_>,
    of: &Of,
    run: impl FnOnce(StateAccess<'_>) -> T,
) -> T {
    let id = match of {
        Of::Pane(pane) => return run_in(state, *pane, run),
        Of::Machine(id) => id,
    };
    let app = state.reborrow().cast::<App>();
    let Some(visit) = app.and_then(|app| app.visit_machine(id)) else {
        return T::default();
    };
    let result = run(state.reborrow());
    if let Some(app) = state.cast::<App>() {
        app.end_visit(visit);
    }
    result
}

/// Runs a handler in its pane, and not at all when that is gone.
fn run_in<T: Default>(
    mut state: StateAccess<'_>,
    pane: PaneId,
    run: impl FnOnce(StateAccess<'_>) -> T,
) -> T {
    let app = state.reborrow().cast::<App>();
    let Some(entered) = app.and_then(|app| app.enter_pane(pane)) else {
        return T::default();
    };
    let result = run(state.reborrow());
    if let Some(app) = state.cast::<App>() {
        app.leave_pane(entered);
    }
    result
}

/// Does something in a pane, for what a walk does not reach. Nothing when that is gone.
pub fn act_in<T: Default>(app: &mut App, pane: PaneId, act: impl FnOnce(&mut App) -> T) -> T {
    let Some(entered) = app.enter_pane(pane) else {
        return T::default();
    };
    let result = act(app);
    app.leave_pane(entered);
    result
}

/// Where something was asked for whose answer comes later: the pane and what it showed.
#[derive(Clone)]
pub struct Asked(Option<(PaneId, Option<String>)>);

impl Asked {
    #[must_use]
    pub fn from(main: Option<&Main>) -> Self {
        Self(main.map(|main| (main.pane(), main.thread_id().map(str::to_owned))))
    }

    /// Does something there, whichever pane or server has the keyboard by now. Nothing when the
    /// pane is gone or shows another thread.
    pub fn there(&self, app: &mut App, act: impl FnOnce(&mut Main)) {
        let Some((pane, thread)) = &self.0 else {
            return;
        };
        act_in(app, *pane, |app| {
            if let Some(main) = app.main_mut()
                && main.thread_id() == thread.as_deref()
            {
                act(main);
            }
        });
    }
}

/// What a pane draws later: a row, by what is there then.
pub fn later(app: &App, pane: PaneId, draw: impl FnOnce(&Main) -> El) -> El {
    own(pane, app.drawn_pane(pane, draw).unwrap_or_else(rune::el))
}

/// Gives something in the pane that is worked for the keyboard, once it is there.
///
/// Every pane has the same keys for the same things: a key without its pane is the leftmost
/// pane's, and what is typed next goes to that one's agent or shell. `tests/it/focus.rs` refuses
/// such a key.
pub fn focus(main: &Main, tx: &mut Tx, key: &str) {
    focus_when_shown(main, tx, key, false);
}

/// The same, with `ring` for whether the keyboard asked.
pub(crate) fn focus_when_shown(main: &Main, tx: &mut Tx, key: &str, ring: bool) {
    // Another server on the window has it, and keeps it until a person goes here.
    if main.beside.behind {
        return;
    }
    if alone(main) {
        tx.focus_when_shown(key, ring);
    } else {
        tx.focus_when_shown_in(main.pane_key(), key, ring);
    }
}

/// The down arrow in the search field of a list goes to its first line, of this key. The field
/// keeps the other arrows, and Tab leaves the list.
pub(crate) fn down_to(app: &mut App, event: &KeyEvent, tx: &mut Tx, first: Option<&str>) -> bool {
    let down = event.key == Key::Down && event.mods == rune::Mods::default();
    let (true, Some(first), Some(main)) = (down, first, app.main_mut()) else {
        return false;
    };
    focus_when_shown(main, tx, first, true);
    true
}

thread_local! {
    /// The text that is asked for now was looked up by its pane.
    static ROUTED: Cell<bool> = const { Cell::new(false) };
}

thread_local! {
    /// The machine whose page the text that is asked for now stands on, where that is another one.
    static TYPED_ON: std::cell::RefCell<Option<Rc<str>>> = const { std::cell::RefCell::new(None) };
}

pub(crate) fn typed_on() -> Option<Rc<str>> {
    TYPED_ON.with_borrow(Clone::clone)
}

/// Said by what finds a text by its pane.
pub(crate) fn routed() {
    ROUTED.set(true);
}

/// A field's text, which is never that of another server than the pane's.
fn edited_in(of: Of, access: EditFn) -> EditFn {
    let edited = EditLens::from_erased_opt(move |mut state| {
        let app = state.reborrow().cast::<App>()?;
        let here = match &of {
            Of::Pane(pane) => app.is_fronted(*pane),
            Of::Machine(id) => app.is_front_machine(id),
        };
        ROUTED.set(false);
        // Also where that is the one with the keyboard: its part may stand on a page about another.
        if let Of::Machine(id) = &of {
            TYPED_ON.set(Some(Rc::clone(id)));
        }
        let text = EditLens(Rc::clone(&access)).try_call(state);
        TYPED_ON.take();
        let text = text?;
        (here || ROUTED.get()).then_some(text)
    });
    edited.0
}

/// Nothing that takes keys has the keyboard: at most the pane, which has it after a press on words.
pub(crate) fn is_nowhere(tx: &Tx) -> bool {
    tx.focused().is_none_or(|key| key == crate::surfaces::PANEL)
}

/// The same for what is there already, or comes with this change, and otherwise not at all.
/// `ring` is whether the keyboard asked.
pub fn focus_now(main: &Main, tx: &mut Tx, key: &str, ring: bool) {
    if main.beside.behind {
        return;
    }
    if alone(main) {
        tx.focus(key, ring);
    } else {
        tx.focus_in(main.pane_key(), key, ring);
    }
}

/// Where something of the thread details card is searched: over the window the card lies in no pane.
fn on_card(main: &Main) -> String {
    if main.card_floats() {
        crate::panel::FLOATING.to_owned()
    } else {
        main.pane_key()
    }
}

/// [`focus`] for something on the thread details card, beside the conversation or over it.
pub fn focus_card(main: &Main, tx: &mut Tx, key: &str) {
    if alone(main) || main.beside.behind {
        focus(main, tx, key);
    } else {
        tx.focus_when_shown_in(on_card(main), key, false);
    }
}

/// [`focus_now`] for something on the thread details card.
pub fn focus_card_now(main: &Main, tx: &mut Tx, key: &str, ring: bool) {
    if alone(main) || main.beside.behind {
        focus_now(main, tx, key, ring);
    } else {
        tx.focus_in(on_card(main), key, ring);
    }
}

/// The pane with the caret, or with whatever else has the focus. None when that is over the panes
/// or beside them.
pub(crate) fn with_caret(main: &Main, tx: &Tx) -> Option<PaneId> {
    let holds = |main: &Main| tx.focus_within(&main.pane_key());
    { main.panes().into_iter() }.find(|pane| main.with_pane(*pane, holds) == Some(true))
}

/// The caret of a pane beside which something was pressed: whether it goes away is only known when
/// Rune has done what the press does.
pub(crate) struct Left {
    pane: PaneId,
    /// The frame of the press that took it. None where the keyboard moved without one.
    pressed: Option<u64>,
}

/// A press gave another pane the keyboard than the one with the caret. One in an open menu says
/// nothing new: the menu gives the caret back.
pub(crate) fn pressed_beside(app: &mut App, tx: &Tx) {
    let Some(pane) = app.caret_pane(tx) else {
        return;
    };
    let pressed = Some(tx.frame_id());
    app.caret_left = (Some(pane) != front(app)).then_some(Left { pane, pressed });
}

/// After a link to a thread in another pane, as after a press there: the field of that thread can
/// be missing or take no words, and what waits for it leaves the caret where it was. For every
/// `poll`.
pub(crate) fn note_link(app: &mut App, tx: &Tx) {
    let followed = app.main_mut().map(|main| &mut main.left_by_link);
    if followed.is_some_and(std::mem::take) {
        pressed_beside(app, tx);
    }
}

/// Another pane got the keyboard without a press, such as from a notification, while the caret was
/// over the panes. A dialog that goes away then gives the caret back to the pane that had the
/// keyboard, which would take it along: that is looked at as after a menu. A caret that is in a pane
/// stays with its owner. For every `poll`, before what is over the panes is drawn anew.
pub(crate) fn note_front(app: &mut App, tx: &Tx) {
    let now = front(app);
    let was = std::mem::replace(&mut app.had_keyboard, now);
    if let Some(pane) = was
        && was != now
        && app.caret_left.is_none()
        && app.caret_pane(tx).is_none()
    {
        app.caret_left = Some(Left {
            pane,
            pressed: None,
        });
    }
}

/// The caret comes to a pane. True when it is the one that a press left: a menu gave it back, and
/// it is looked at again.
pub(crate) fn comes_back(app: &App, pane: PaneId, tx: &mut Tx) -> bool {
    let left = app.caret_left.as_ref();
    let back = left.is_some_and(|left| left.pane == pane);
    if back {
        tx.wake_after_key(SETTLE, SETTLES);
    }
    back
}

/// Before Tab: the caret goes where a person takes it, and is looked at no more.
pub(crate) fn walks(app: &mut App, event: &KeyEvent) {
    if event.key == Key::Tab {
        app.caret_left = None;
    }
}

/// A shortcut opens a list in a pane: the keyboard goes there because a person took it there, also
/// where another pane stays in front, and is looked at no more.
pub(crate) fn lists(app: &mut App) {
    app.caret_left = None;
}

/// Takes the caret out of the pane that a press left. Rune leaves it there when a link is pressed
/// or the right button, and gives it back after a menu; then the keys of the window would do
/// something in one pane while the letters go to the other. A blur that is asked for in the press
/// itself would come after the focus of a field that was pressed, and take it away.
pub(crate) fn settle_caret(app: &mut App, tx: &mut Tx) -> bool {
    let Some(left) = &app.caret_left else {
        return false;
    };
    let now = app.caret_pane(tx);
    let pressed_now = left.pressed == Some(tx.frame_id());
    let stays = now == Some(left.pane) && now != front(app);
    if stays && pressed_now {
        tx.wake_after_key(SETTLE, SETTLES);
        return false;
    }
    // It is nowhere while a menu is open, and nowhere at once when plain words were pressed.
    // Nothing wakes for that: [`comes_back`] does when the menu is closed. The note stays until
    // then: a press, Tab or a list opened by its keys ends it before.
    if now.is_none() && !pressed_now {
        return false;
    }
    app.caret_left = None;
    tx.cancel_wake(SETTLE);
    if stays {
        tx.blur();
    }
    stays
}

/// Whether the keyboard is for another side chat now, or for none, on every server of the window. For
/// every `poll`, and before a key.
pub(crate) fn note_side(app: &mut App, tx: &Tx) -> bool {
    app.each_on_window(|app| {
        app.main_mut()
            .is_some_and(|main| main.note_side_keyboard(tx))
    })
}

/// Until Rune has done the press, or has given the caret back.
const SETTLE: WakeKey = WakeKey::new(187);
const SETTLES: std::time::Duration = std::time::Duration::from_millis(50);

/// The pane with the keyboard, of the server with the keyboard.
fn front(app: &App) -> Option<PaneId> {
    app.main().map(Main::keyboard_pane)
}

/// Before a key: the pane with the caret has the keyboard, and so has its server, however another
/// one got it, such as from a notification while somebody was typing. Not where the front
/// one only shows more of that pane's thread ([`shows_more_of`]).
pub(crate) fn follow_caret(app: &mut App, tx: &mut Tx) {
    if let Some(pane) = app.caret_pane(tx)
        && Some(pane) != front(app)
        && !is_looked_at(app, pane)
    {
        app.keyboard_in(pane, tx);
    }
}

/// The front pane shows more of what is in this one, and stays the front one when the caret is or
/// comes here.
pub(crate) fn is_looked_at(app: &App, caret: PaneId) -> bool {
    app.main().is_some_and(|main| shows_more_of(main, caret))
}

/// Whether the front pane shows something to look at of the thread in `caret`'s pane, such as its
/// files or its changes, opened from there. Nothing in it waits for words, so the keys cannot be
/// for another message than the letters, and what is in front stays in front: the palette offers
/// what is seen there.
fn shows_more_of(main: &Main, caret: PaneId) -> bool {
    let thread = |main: &Main| main.thread_id().map(str::to_owned);
    let looks = |main: &Main| {
        let looked_at = matches!(
            main.surface(),
            Some(
                Surface::Files
                    | Surface::Diff
                    | Surface::File(_)
                    | Surface::Attachment { .. }
                    | Surface::PullRequest { .. }
                    | Surface::Issue { .. }
                    | Surface::PullRequests
                    | Surface::Subagents
            )
        );
        looked_at.then(|| thread(main))
    };
    let front = main.with_pane(main.keyboard_pane(), looks).flatten();
    front.is_some_and(|front| main.with_pane(caret, thread) == Some(front))
}

/// Whether there are panes beside each other, or were until this frame.
#[derive(Default)]
pub(crate) enum Split {
    #[default]
    No,
    Yes,
    /// Since this frame there is only one left.
    Ended(u64),
}

/// For [`loses_focus`]: in every `poll`.
pub(crate) fn note_split(app: &mut App, tx: &Tx) {
    app.split = match app.split {
        _ if is_split(app) => Split::Yes,
        Split::Yes => Split::Ended(tx.frame_id()),
        Split::Ended(frame) if frame == tx.frame_id() => Split::Ended(frame),
        Split::Ended(_) | Split::No => Split::No,
    };
}

/// Whether what has the focus and goes away leaves it nowhere. Rune would give it to what comes
/// next in the window, which can be a button of the pane beside: the pane would get the keyboard,
/// and Space, Escape and ⌘W would do something in a thread nobody went to. What closes a menu or a
/// dialog gives the focus back all the same. Also in the frame in which the pane itself goes away.
pub(crate) fn loses_focus(app: &App) -> bool {
    is_split(app) || !matches!(app.split, Split::No)
}

fn is_split(app: &App) -> bool {
    app.main().is_some_and(Main::splits)
}

/// Whether nothing else in the window has the same keys: beside the only pane is its card, which
/// is not in it.
fn alone(main: &Main) -> bool {
    main.is_alone()
}

/// The room of a pane, which what floats in it stays inside: the pane cuts what goes past it.
pub(crate) fn room(main: &Main) -> El {
    let mark = rune::el().key(way_back(main, "room"));
    mark.absolute(0.0, 0.0).w_full().h_full()
}

/// The key of the box round something of the pane that is worked for. The pane is in it, because a
/// menu that gives the keyboard back (`focus_return`) can name nothing but a key.
#[must_use]
pub fn way_back(main: &Main, key: &str) -> String {
    format!("{key}:{}", main.pane_key())
}

/// `button`, under which a list can open: that names [`way_back`] of the same key as its anchor.
///
/// An anchor too is the first of its key in the window. What has the key with the pane lies over
/// the button and is as large, so that the button keeps its own key and its size.
#[must_use]
pub fn opens(main: &Main, key: &str, button: El) -> El {
    let mark = rune::el().key(way_back(main, key));
    button.child(mark.absolute(0.0, 0.0).w_full().h_full())
}

/// A handler that runs in a pane, or for a machine.
trait Owned {
    fn owned(self, of: &Of) -> Self;
}

macro_rules! handle_owned {
    ($($Handler:ident($($arg:ident),*);)*) => {$(
        impl Owned for $Handler {
            fn owned(self, of: &Of) -> Self {
                let of = of.clone();
                $Handler::from_erased(move |state, $($arg),*| {
                    run_of(state, &of, |state| self.call(state, $($arg),*))
                })
            }
        }
    )*};
}

macro_rules! owned {
    ($($Fn:ty, $Handler:ident($($arg:ident),*);)*) => {
        handle_owned! { $($Handler($($arg),*);)* }
        $(impl Owned for $Fn {
            fn owned(self, of: &Of) -> Self {
                $Handler(self).owned(of).0
            }
        })*
    };
}

owned! {
    PressFn, TxHandler(tx);
    WindowFocusFn, BoolHandler(value, tx);
    PointerFn, PointerHandler(event, tx);
    LayoutTxFn, LayoutHandler(rect, tx);
    InputKeyFn, KeyHandler(event, tx);
    InputPasteFn, InputPasteHandler(content, tx);
    InputCopyFn, InputCopyHandler(cut, tx);
    InputPressFn, InputPressHandler(press, tx);
    PillPressFn, PillPressHandler(id, press, tx);
    LinkHandlerFn, LinkHandler(id, tx);
    LinkSecondaryHandlerFn, LinkSecondaryHandler(id, press, tx);
    LinkHoverHandlerFn, LinkHoverHandler(id, rect, tx);
    SelectionChangeFn, SelectionChangeHandler(change, tx);
    VisibleRowsFn, VisibleRowsHandler(rows);
    DragFn, DragHandler(drag, tx);
    DragEndFn, DragEndHandler(outcome, tx);
    SetValueFn, ValueHandler(value, tx);
    StepFn, StepHandler(steps, tx);
}

// What these hold has no name outside Rune.
handle_owned! {
    DropFilesHandler(files, tx);
    WheelHandler(event, tx);
    MagnifyHandler(event, tx);
}

macro_rules! owned_link {
    ($($Fn:ident),*) => {$(
        impl Owned for $Fn {
            fn owned(self, of: &Of) -> Self {
                Self(self.0.owned(of))
            }
        }
    )*};
}

owned_link!(LinkFn, LinkSecondaryFn, LinkHoverFn);

macro_rules! own_all {
    ($of:expr, $held:expr, $($slot:ident),* $(,)?) => {$(
        if let Some(run) = $held.$slot.take() {
            $held.$slot = Some(run.owned($of));
        }
    )*};
}

macro_rules! own_as {
    ($of:expr, $held:expr, $($slot:ident: $Handler:ident),* $(,)?) => {$(
        if let Some(run) = $held.$slot.take() {
            $held.$slot = Some($Handler(run).owned($of).0);
        }
    )*};
}

/// Gives every handler in `drawn` its pane.
pub fn own(pane: PaneId, mut drawn: El) -> El {
    own_in(&Of::Pane(pane), &mut drawn);
    drawn
}

/// The same for a page about a machine: what is pressed or typed in it is that server's.
pub(crate) fn own_machine(id: &str, mut drawn: El) -> El {
    own_in(&Of::Machine(Rc::from(id)), &mut drawn);
    drawn
}

fn own_in(of: &Of, el: &mut El) {
    // It is the window's, and has to be heard also when the page has gone with its machine or pane.
    if el.key_ref() == Some(TOLD) {
        return;
    }
    if let Some(hot) = el.handlers.get_mut_if_some() {
        own_all!(
            of,
            hot,
            on_press,
            on_secondary_press,
            on_hover,
            on_hover_change
        );
        if let Some(mid) = hot.mid.get_mut_if_some() {
            own_all!(
                of,
                mid,
                on_double_press,
                on_middle_press,
                on_focus_change,
                on_focus_within_change,
                on_pressing_change,
                on_pointer_move,
                on_escape,
                on_layout,
                on_visible,
            );
            if let Some(rare) = mid.rare.get_mut_if_some() {
                own_all!(
                    of,
                    rare,
                    on_window_focus,
                    key_layer,
                    key_layer_up,
                    menu_bar_key,
                    menu_shortcut,
                    menu_shortcut_fallback,
                    on_drag,
                    on_drag_start,
                    on_drag_end,
                    on_growth_settled,
                    on_visible_rows,
                    on_fully_visible_rows,
                    on_screen_layout,
                    on_drawn_layout,
                    on_mount,
                    on_unmount,
                    on_selection_change,
                );
                if let Some(modal) = &mut rare.modal {
                    own_all!(of, modal, dismiss);
                }
                if let Some(drop) = &mut rare.drop {
                    own_as!(of, drop, on_drop: DropFilesHandler, on_reject: DropFilesHandler);
                    own_all!(of, drop, on_hover, on_hover_within);
                }
                if let Some(canvas) = &mut rare.gestures {
                    own_as!(of, canvas, wheel: WheelHandler, magnify: MagnifyHandler);
                }
                for action in rare
                    .custom_a11y_actions
                    .iter_mut()
                    .flat_map(|all| all.iter_mut())
                {
                    action.handler = action.handler.clone().owned(of);
                }
                for press in rare
                    .modified_presses
                    .iter_mut()
                    .flat_map(|all| all.iter_mut())
                {
                    press.handler = press.handler.clone().owned(of);
                }
            }
        }
    }
    let typed = { el.cold.get_cold_only() }
        .is_some_and(|cold| cold.input.is_some() || !cold.focus.is_empty());
    if typed {
        let cold = &mut *el.cold;
        if let Some(focus) = cold.focus.get_mut_if_some() {
            own_all!(
                of,
                focus,
                focus_lost,
                set_value,
                step,
                step_limit,
                key_up,
                key,
                key_preview,
            );
        }
        if let Some(input) = &mut cold.input {
            if let Some(access) = input.access.take() {
                input.access = Some(edited_in(of.clone(), access));
            }
            own_all!(
                of,
                input,
                on_pill_press,
                on_input_press,
                submit,
                key,
                change,
                selection_change,
                paste,
                copy,
            );
        }
    }
    let links = el.text.as_ref().is_some_and(|text| {
        text.cold.on_link.is_some()
            || text.cold.on_link_secondary.is_some()
            || text.cold.on_link_hover.is_some()
    });
    if links && let Some(text) = &mut el.text {
        let rare = &mut *text.cold.rare;
        own_all!(of, rare, on_link, on_link_secondary);
        if let Some(extra) = rare.extra.get_mut_if_some() {
            own_all!(of, extra, on_link_hover);
        }
    }
    for child in &mut el.children {
        own_in(of, child);
    }
    for floating in popover::floated(el) {
        own_in(of, floating);
    }
}
