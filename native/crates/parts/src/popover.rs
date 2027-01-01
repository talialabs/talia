//! A popover (`components/ui/popover.tsx`): a panel that floats beside what opened it and never
//! pushes the layout. It fades in and grows from 98% out of the corner that touches its anchor, and
//! leaves the same way; while it leaves it takes no press.
//!
//! As in the web app, it is drawn over the window ([`layer`], [`float`]), so that a pane narrower
//! than it does not cut it: only the window's edge moves it.
//!
//! rune-kit's `Popover` is not used: it takes the keyboard when it opens and gives it back when it
//! closes, and grows from 96% on the kit's spring, none of which can be set from outside. The app's
//! open lists keep their own rules for the keyboard.

use rune::memo::layout_with;
use rune::{Align, El, ElementInfo, IntoPressHandler, Side, Transition, TxHandler, Vec2, col, el};

use crate::Paint;
use crate::values::{CARD, GAP, MENU_WIDE, SMALLER, USUAL, even};

/// Farther than any window reaches.
const FAR: f32 = 16_384.0;

/// The line around the panel, which lies inside its box and takes no room by itself.
pub(crate) const EDGE: f32 = 1.0;

/// The name of the layer what floats is drawn in.
const LAYER: &str = "floats";

/// The layer itself: once in a window, after all that a popover floats over.
#[must_use]
pub fn layer() -> El {
    el().key(LAYER).absolute(0.0, 0.0).overlay_target(LAYER)
}

/// `content`, drawn in the layer, so that nothing around the place where it is put cuts it. It
/// takes no room there.
#[must_use]
pub fn float(key: impl Into<String>, content: impl IntoIterator<Item = El>) -> El {
    let owner = el().key(key.into()).absolute(0.0, 0.0);
    content
        .into_iter()
        .fold(owner, |owner, one| owner.portal(LAYER, one))
}

/// What [`float`] put into the layer from `owner`. It is not among its children, so whatever walks
/// a tree of elements has to come here too.
pub fn floated(owner: &mut El) -> impl Iterator<Item = &mut El> {
    let rare = owner.cold.rare_get_mut_if_some();
    let portals = rare.and_then(|rare| rare.portal.as_deref_mut());
    { portals.into_iter() }
        .flat_map(|portals| portals.portals.iter_mut().map(|one| &mut one.content))
}

/// The same for who only looks.
pub fn floating(owner: &El) -> impl Iterator<Item = &El> {
    let portals = { owner.cold.rare_get() }.and_then(|rare| rare.portal.as_deref());
    { portals.into_iter() }.flat_map(|portals| portals.portals.iter().map(|one| &one.content))
}

/// What a popover stands beside.
#[derive(Clone, Debug, PartialEq)]
pub enum Anchor {
    /// The element with this key.
    Key(String),
    /// A point of the window, as of a right press. There is no gap to it.
    Point([f32; 2]),
}

impl From<String> for Anchor {
    fn from(key: String) -> Self {
        Self::Key(key)
    }
}

impl From<&str> for Anchor {
    fn from(key: &str) -> Self {
        Self::Key(key.to_owned())
    }
}

/// Where a popover stands.
pub struct At {
    pub anchor: Anchor,
    pub side: Side,
    pub align: Align,
}

impl At {
    /// With a corner at this point of the window, below it and to its right where there is room.
    #[must_use]
    pub const fn point(x: f32, y: f32) -> Self {
        Self {
            anchor: Anchor::Point([x, y]),
            side: Side::Bottom,
            align: Align::Start,
        }
    }
}

/// What closes a popover on a press beside it, under the popover and over everything else.
///
/// It lies over all that is drawn before it. `anchor` is the key of something drawn before it too
/// (a key that comes after it would lift it over everything), so that what comes after it, such as
/// the other buttons of a line, still takes its own press.
///
/// It is cut where what it is put into is cut; [`beyond`] covers the rest of the window. Never put
/// it straight into something that scrolls, which would count its size as its own length.
#[must_use]
pub fn scrim<M>(
    key: impl Into<String>,
    anchor: impl Into<String>,
    close: impl IntoPressHandler<M>,
) -> El {
    el().key(key.into())
        .a11y_hidden()
        .absolute(0.0, 0.0)
        .size(FAR, FAR)
        .anchored_backdrop(anchor)
        .on_press(close)
}

/// A [`scrim`] that also gives the keyboard back to the button under it: a second press on the
/// button lands on the scrim, and leaves what was there before the first. As in the web app, whose
/// menus do so after a press anywhere beside them (Base UI's `returnFocus`), without the ring.
///
/// The button is `anchor` itself, or what `anchor` is a box round, or what holds it as its child.
/// Not for a list whose `close` moves the keyboard elsewhere.
#[must_use]
pub fn scrim_back<M>(
    key: impl Into<String>,
    anchor: impl Into<String>,
    close: impl IntoPressHandler<M>,
) -> El {
    let anchor = anchor.into();
    scrim(key, anchor.clone(), close).chain_on_press(TxHandler::any(move |tx| {
        let ring = tx.by_keys();
        let anchor = anchor.clone();
        tx.read_elements_erased(move |_, shown, tx| {
            if let Some((place, button)) = button_of(shown, &anchor) {
                tx.focus_in_path(place, button, ring);
            }
        });
    }))
}

/// The path of what holds the button of `anchor`, and the button's key. Another pane of the window
/// can have a button of that key, so the key alone does not say which.
fn button_of(shown: &[ElementInfo], anchor: &str) -> Option<(String, String)> {
    let find = |is_it: &dyn Fn(&ElementInfo) -> bool| shown.iter().find(|one| is_it(one));
    let mark = find(&|one| one.key.as_deref() == Some(anchor) && !one.exiting)?;
    let inside = format!("{}/", mark.path);
    let holder = mark.path.rsplit_once('/').map(|(holder, _)| holder);
    let button = if mark.focusable {
        mark
    } else {
        find(&|one| one.focusable && one.path.starts_with(&inside))
            .or_else(|| find(&|one| one.focusable && Some(one.path.as_str()) == holder))?
    };
    let (place, _) = button.path.rsplit_once('/')?;
    Some((place.to_owned(), button.key.clone()?))
}

/// The same for the window around `room`, the box that cuts the [`scrim`]: four pieces, one on
/// each side of it, which go into the layer with the popover ([`float`]). Their keys are `key` and
/// the side, and end in `-scrim` as the scrim's does.
#[must_use]
pub fn beyond<M>(key: &str, room: &str, close: impl IntoPressHandler<M> + Copy) -> [El; 4] {
    [Side::Left, Side::Right, Side::Top, Side::Bottom].map(|side| {
        el().key(format!("{key}-{side:?}-scrim"))
            .a11y_hidden()
            .size(FAR, FAR)
            .anchored(room, side, Align::Center, 0.0)
            .anchored_flip(false)
            .anchored_flip_align(false)
            .anchored_shift(false)
            .anchored_margin(0.0)
            .on_press(close)
    })
}

/// The panel, with nothing in it yet. Every press on it that nothing in it takes ends here, and the
/// keyboard stays where it was. `role`: what it is to a screen reader. `A` is the app's state.
#[must_use]
pub fn popover<A: 'static>(paint: Paint, at: At, role: &'static str) -> El {
    let origin = origin(at.side, at.align);
    still::<A>(paint, at, role)
        .transition(Transition::scale_anchor(SMALLER, origin).combined(Transition::opacity()))
        .transition_motion(even(USUAL), even(USUAL))
}

/// The same panel, which is there at once and gone at once, as the web app's menus are.
pub(crate) fn still<A: 'static>(paint: Paint, at: At, role: &'static str) -> El {
    let panel = match at.anchor {
        Anchor::Key(key) => col().anchored_fit(key, at.side, at.align, GAP),
        Anchor::Point([x, y]) => col().anchored_rect_fit([x, y, 0.0, 0.0], at.side, at.align, 0.0),
    };
    panel
        .radius(CARD)
        .fill(paint.raised)
        .border(EDGE, paint.line)
        .box_shadow(paint.float())
        .hit()
        .preserve_focus_on_press(true)
        // `hit` alone lets the pointer through to what is underneath.
        .on_press(|_: &mut A| {})
        // After it: what takes a press is a button by itself.
        .role(role)
}

/// At least as wide as the button it hangs on, as the list of a select, and never narrower than a menu.
#[must_use]
pub fn as_wide_as(panel: El, button: &str) -> El {
    let wide = layout_with(button, |rect| rect[2].to_bits()).map(f32::from_bits);
    panel.min_w(wide.unwrap_or_default().max(MENU_WIDE))
}

/// The point of the panel that touches its anchor, as parts of its size.
fn origin(side: Side, align: Align) -> Vec2 {
    let along = match align {
        Align::Start => 0.0,
        Align::End => 1.0,
        _ => 0.5,
    };
    let (x, y) = match side {
        Side::Top => (along, 1.0),
        Side::Bottom => (along, 0.0),
        Side::Left => (1.0, along),
        Side::Right => (0.0, along),
    };
    Vec2 { x, y }
}
