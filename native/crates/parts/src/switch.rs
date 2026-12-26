//! A switch (`components/ui/switch.tsx`). The knob takes its time also where the value comes from a
//! server and nobody pressed: its place in the row changes, and it moves there by itself.
//! `rune-kit`'s own switch is not used: it has looks of its own, and places its knob so that a
//! server's answer makes it jump.
//!
//! The way is `El::reflow_motion`, whose end is where the knob is laid out, so it always arrives:
//! - `El::animated_width` before it does not. Where Rune draws a second time before it shows the
//!   first, as when something that comes in does something (`El::on_mount`), it takes the new width
//!   for one already reached, and the knob stays until the switch is drawn from nothing.
//! - `El::offset` arrives, but jumps where nobody pressed.

use rune::{Cursor, El, Spring, el, row};

use crate::Paint;
use crate::values::{self, ease};

/// How large a switch is (`--thumb-size`).
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub enum Size {
    /// In the settings and where else one stands alone.
    #[default]
    Usual,
    /// Beside words of a small size.
    Small,
    /// In a row of a menu.
    Tiny,
}

/// A switch without its name and what a press does.
#[derive(Clone, Copy, Default)]
pub struct Switch {
    on: bool,
    size: Size,
    mixed: bool,
    disabled: bool,
}

impl Switch {
    #[must_use]
    pub fn new(on: bool) -> Self {
        Self {
            on,
            ..Self::default()
        }
    }

    #[must_use]
    pub fn size(self, size: Size) -> Self {
        Self { size, ..self }
    }

    /// On for some and off for others: the knob stands in the middle.
    #[must_use]
    pub fn mixed(self, mixed: bool) -> Self {
        Self { mixed, ..self }
    }

    /// Seen dimmed, and not reached by the keyboard. Leave what a press does off as well.
    #[must_use]
    pub fn disabled(self, disabled: bool) -> Self {
        Self { disabled, ..self }
    }

    #[must_use]
    pub fn build(self, paint: Paint) -> El {
        let thumb = match self.size {
            Size::Usual => values::THUMB,
            Size::Small => values::THUMB_SMALL,
            Size::Tiny => values::THUMB_TINY,
        };
        let edge = values::SWITCH_EDGE;
        let (wide, high, knob) = (2.0 * thumb - 2.0, thumb + 2.0, thumb - 2.0);
        let way = wide - 2.0 * edge - knob;
        let at = match (self.mixed, self.on) {
            (true, _) => way / 2.0,
            (false, true) => way,
            (false, false) => 0.0,
        };
        let filled = self.on && !self.mixed;
        // On a dark ground a knob of the ground's colour would be lost on a track that is not filled.
        let knob_fill = if paint.kit.dark && !filled {
            paint.muted
        } else {
            paint.raised
        };
        let mut turned = el()
            .size(knob, knob)
            .radius(knob / 2.0)
            .fill(knob_fill)
            .reflow_motion(ease(values::KNOB));
        if self.mixed {
            turned = turned.opacity(values::MIXED);
        }
        let track = row()
            .w(wide)
            .h(high)
            .padding(edge)
            .radius(high / 2.0)
            .role("switch")
            .focus_ring(values::RING, -values::RING, paint.ring())
            .motion(Spring::new(values::HOVER, 0.0))
            .fill(if filled { paint.words } else { paint.input })
            .child(el().w(at))
            .child(turned);
        let track = if self.mixed {
            track.checked_mixed()
        } else {
            track.checked(self.on)
        };
        if self.disabled {
            track
                .focusable(false)
                .disabled(true)
                .cursor(Cursor::NotAllowed)
                .opacity(values::DIMMED)
        } else {
            track
                .focusable(true)
                .press_on_return()
                .cursor(Cursor::Pointer)
        }
    }
}

/// A switch of the usual size, turned on or off.
#[must_use]
pub fn switch(paint: Paint, on: bool) -> El {
    Switch::new(on).build(paint)
}
