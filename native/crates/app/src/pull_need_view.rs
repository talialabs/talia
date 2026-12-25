//! What a row that needs the viewer offers: the one button for what comes next, in the place of its
//! time while the pointer or the keyboard is on the row (`PullRequestNeedAction`).

use rune::{El, Tx, row};
use rune_kit::{Button, ButtonVariant, ControlSize};
use talia_native_client::pull_list::Entry;
use talia_native_client::pull_need::Need;

use crate::app::{App, Main};
use crate::keys;
use crate::look::Look;
use crate::pulls_view::act;

/// The room for the button, and for its question.
const BUTTON: f32 = 62.0;
const ASKING: f32 = 112.0;

/// The time of this row, and the button that takes its place.
pub(crate) fn instead_of(look: &Look, main: &Main, one: &Entry, need: Need, time: El) -> El {
    // With Shift held the quick actions are there instead.
    if main.pull_review.speed() || main.pull_review.running(&one.key()).is_some() {
        return time;
    }
    let asking = main.row_merge_asked(&one.key()).is_some();
    let shown = |rest: f32, over: f32| if asking { over } else { rest };
    row()
        .key("pull-when")
        .h(16.0)
        .min_w(if asking { ASKING } else { BUTTON })
        .justify_end()
        .items_center()
        .child(time.group_opacity(shown(1.0, 0.0), 0.0))
        .child(
            row()
                .absolute(0.0, 0.0)
                .w_full()
                .h_full()
                .justify_end()
                .items_center()
                .group_opacity(shown(0.0, 1.0), 1.0)
                .child(button(look, main, one, need, asking)),
        )
}

fn button(look: &Look, main: &Main, one: &Entry, need: Need, asking: bool) -> El {
    let (entry, number) = (one.clone(), one.number);
    let merges = need == Need::Merge
        && one.stack.is_none()
        && main.pull_may_write()
        && main.pull_review.offered(one).contains(&"merge");
    let key = format!("pull-need:{}", one.key());
    if !merges {
        let words = if need == Need::Review {
            "Review"
        } else {
            "Open"
        };
        return Button::new(words)
            .variant(ButtonVariant::Neutral)
            .control_size(ControlSize::Mini)
            .on_press(move |app: &mut App| act(app, |main| main.select_pull(&entry)))
            .build(&look.kit)
            .key(key)
            .label(format!("{words} #{number}"));
    }
    let of = one.key();
    let words = if asking { "Confirm merge?" } else { "Merge" };
    let button = Button::new(words)
        .variant(ButtonVariant::Contrast)
        .control_size(ControlSize::Mini)
        .on_press(keys::confirms(
            move |main| main.row_merge_asked(&of),
            move |app: &mut App, _: &mut Tx| {
                let now = app.time();
                act(app, |main| main.merge_row(&entry, now));
            },
        ))
        .build(&look.kit)
        .key(key)
        .label(if asking {
            format!("Confirm merge #{number}?")
        } else {
            format!("Merge #{number}")
        });
    if !asking {
        return button;
    }
    // The question ends with a press anywhere else.
    let pane = main.keyboard_pane();
    button.on_any_press(move |app: &mut App, _, at, _| {
        let outside = at.x < 0.0 || at.y < 0.0 || at.x > at.w || at.y > at.h;
        if let Some(main) = app.main_with_mut(pane).filter(|_| outside) {
            main.disarm_row_merge();
        }
    })
}
