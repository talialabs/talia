//! The tooltip of every control (`components/ui/tooltip.tsx`).
//!
//! The part is Rune's own: an element says `help("Archive")`, and `help_keys` for the keys that do
//! the same. Rune waits, places it, opens it for the keyboard too, puts it away at a press or a
//! scroll, and starts none while something is dragged or under what a menu lays over the window. It
//! takes no press. Here is how it looks and how long it takes, to be set once for a window.
//!
//! It fades on Rune's two curves, in on `ease-out` and out on `ease-in`; the web app has the one of
//! its class for both.

use rune::{HelpLook, Side, TextStyle};

use crate::Paint;
use crate::values::{
    KBD, KEY_GAP, KEY_GROUND, KEY_HIGH, KEY_PAD, SMALLER, TIP_AGAIN, TIP_GAP, TIP_LEADING,
    TIP_MARGIN, TIP_PAD_HIGH, TIP_PAD_WIDE, TIP_ROUND, TIP_TEXT, TIP_WAIT, TIP_WIDE, USUAL,
};

/// For [`rune::Cx::help_look`], in the drawing of the window.
#[must_use]
pub fn look(paint: Paint) -> HelpLook {
    let words = TextStyle::new(TIP_TEXT, 400.0).lh(TIP_TEXT * TIP_LEADING);
    let key = TextStyle::new(TIP_TEXT, 500.0).lh(TIP_TEXT);
    HelpLook::system(paint.kit.dark)
        .fill(paint.raised)
        .ink(paint.words)
        .ring(1.0, paint.line)
        .shadows([paint.float()])
        .radius(TIP_ROUND)
        .padding(TIP_PAD_WIDE, TIP_PAD_HIGH)
        .font(words)
        .max_width(Some(TIP_WIDE))
        .side(Side::Top)
        .gap(TIP_GAP)
        .margin(TIP_MARGIN)
        .delay(f64::from(TIP_WAIT))
        .skip_delay(f64::from(TIP_AGAIN))
        .on_focus(true)
        .fade(f64::from(USUAL), f64::from(USUAL), SMALLER)
        .keycaps(paint.words.alpha(KEY_GROUND), paint.muted, key, false)
        // The web app puts no key beside a tooltip's words; the first stands off them by the
        // padding beside them.
        .keycap_shape(KEY_HIGH, KEY_PAD, KBD, KEY_GAP, TIP_PAD_WIDE)
}
