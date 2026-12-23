//! What a row of the thread list says at a glance: what is drawn.

use rune::{Color, Cycle, El, Icon, hex, icon, row, text};
use talia_native_client::glance::{Mark, Shown};
use talia_native_client::time::{Millis, working};

use crate::icons;
use crate::look::{Look, TINY, TINY_MEDIUM};

/// Ten steps a second are enough for a sign that something runs, and leave the machine alone.
const PULSE: Cycle = Cycle {
    period: 2.0,
    phase: 0.0,
    stops: &[(0.0, 1.0), (0.5, 0.4), (1.0, 1.0)],
    still: 1.0,
    fps: 10.0,
};

/// The web app's sign and colour of each word.
fn sign(look: &Look, mark: Mark) -> (&'static Icon, Color) {
    let dark = look.kit.dark;
    let tint =
        |light: &str, night: &str| hex(if dark { night } else { light }).unwrap_or(look.working);
    match mark {
        Mark::Connecting | Mark::Reconnecting | Mark::Offline => (&icons::UNPLUG, look.muted),
        Mark::SettingUp | Mark::Goal | Mark::Working => (&icons::RUNNING, look.working),
        Mark::Waiting => (&icons::WAITING, look.muted),
        Mark::Approval => (&icons::APPROVAL, look.waiting),
        Mark::Input => (&icons::HELP, tint("#4f46e5", "#a5b4fc")),
        Mark::NeedsYou => (&icons::USER_ALERT, tint("#4f46e5", "#a5b4fc")),
        Mark::Request => (&icons::USER, tint("#c026d3", "#f0abfc")),
        Mark::Limited => (&icons::FAILED, look.waiting),
        Mark::Failed => (&icons::FAILED, look.failed),
        Mark::Woke => (&icons::ALARM, look.working),
        Mark::Done => (&icons::DONE, look.done),
    }
}

/// The corner of a card: the word of the row, with how long it has been so, else `rest`, which is
/// its age.
pub(crate) fn corner(look: &Look, shown: Shown, rest: &str, now: Millis) -> El {
    let Some(mark) = shown.mark else {
        return text(rest).font(TINY).color(look.faint);
    };
    let (picture, color) = sign(look, mark);
    let picture = icon(picture, 14.0).color(color);
    row()
        .gap(4.0)
        .items_center()
        .child(if matches!(mark, Mark::Working | Mark::Goal) {
            picture.cycle(PULSE)
        } else {
            picture
        })
        .child(text(mark.words()).font(TINY_MEDIUM).color(color))
        .children(
            shown
                .since
                .map(|since| text(working(now - since)).font(TINY_MEDIUM).color(color)),
        )
}
