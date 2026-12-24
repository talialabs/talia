//! The sign before a row's title (`InboxRowMark`).

use rune::{El, LoopSpec, el, icon, row};
use talia_native_client::shell::inbox::Mark;

use super::icons;
use super::values::{DOT, MARK, NO_WIFI, RING, RING_ARC, RING_INK, TITLE_LINE, TURN, TURN_RATE};
use crate::look::Look;

/// The mark's column, as high as the title's line; empty without a mark.
pub(super) fn slot(look: &Look, mark: Option<Mark>) -> El {
    let slot = row().w(MARK).h(TITLE_LINE).center();
    slot.children(mark.map(|mark| sign(look, mark)))
}

pub(super) fn sign(look: &Look, mark: Mark) -> El {
    let dot = |color| el().size(DOT, DOT).radius(DOT / 2.0).fill(color);
    let sign = match mark {
        Mark::Needs => dot(look.waiting),
        Mark::Failed => dot(look.failed),
        Mark::Unread => dot(look.title),
        Mark::Working | Mark::Waiting => {
            let turns = mark == Mark::Working;
            let top = if turns { RING_ARC } else { RING_INK };
            let part = |sign, ink| {
                let part = icon(sign, RING).color(look.title.alpha(ink));
                el().absolute(0.0, 0.0).child(part)
            };
            let ring = el()
                .size(RING, RING)
                .child(part(&icons::RING_REST, RING_INK))
                .child(part(&icons::RING_TOP, top));
            if turns {
                ring.looping(LoopSpec::rotation(f64::from(TURN)).fps(TURN_RATE))
            } else {
                ring
            }
        }
        Mark::NoWifi => icon(&icons::WIFI_OFF, NO_WIFI).color(look.section),
    };
    sign.key("mark")
}
