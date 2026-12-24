//! A switch (`components/ui/switch.tsx`). The knob takes its time also where the value comes from a
//! server and nobody pressed: its place is a width that moves by itself.

use rune::{El, el, row};

use crate::Paint;
use crate::values::{self, ease};

const TRACK: [f32; 2] = [34.0, 20.0];
const EDGE: f32 = 2.0;
const KNOB: f32 = 16.0;

/// Without its name and what a press does.
#[must_use]
pub fn switch(paint: Paint, on: bool) -> El {
    let [wide, high] = TRACK;
    let way = wide - 2.0 * EDGE - KNOB;
    row()
        .w(wide)
        .h(high)
        .padding(EDGE)
        .radius(high / 2.0)
        .role("switch")
        .focusable(true)
        .checked(on)
        .fill(if on {
            paint.words
        } else {
            paint.muted.alpha(0.3)
        })
        .child(el().animated_width(if on { way } else { 0.0 }, ease(values::KNOB)))
        .child(el().size(KNOB, KNOB).radius(KNOB / 2.0).fill(paint.raised))
}
