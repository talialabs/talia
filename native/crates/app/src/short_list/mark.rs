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
            let works = mark == Mark::Working;
            let top = if works { RING_ARC } else { RING_INK };
            look.signs.set(look.signs.get() || works);
            // It rests while the user is in another app and in a row that is out of sight. The other key makes it another element: one
            // that loses its turning goes on asking Rune for frames.
            let turns = works && !look.away.get();
            // Each part turns by itself: Rune steps a picture alone, and draws a whole frame for each
            // step of something with others in it.
            let part = |sign, ink| {
                let part = icon(sign, RING).color(look.title.alpha(ink));
                let part = part.absolute(0.0, 0.0);
                if turns {
                    part.looping(LoopSpec::rotation(f64::from(TURN)).fps(TURN_RATE))
                } else {
                    part
                }
            };
            el().size(RING, RING).child(
                el().key(if turns { "turns" } else { "rests" })
                    .size(RING, RING)
                    .child(part(&icons::RING_REST, RING_INK))
                    .child(part(&icons::RING_TOP, top)),
            )
        }
        Mark::NoWifi => icon(&icons::WIFI_OFF, NO_WIFI).color(look.section),
    };
    sign.key("mark")
}
