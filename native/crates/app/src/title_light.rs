//! The light that runs over a title while the server writes another (`ActivityShimmerOverlay`).

use rune::{Easing, El, LoopSpec, Transition, el};
use talia_native_client::shell::ThreadRow;
use talia_native_client::time::Millis;

use crate::look::Look;

/// `live-activity-focus`: from before the words to behind them in 2.2 s, in 30 steps.
const LENGTH: f64 = 2.2;
const STEPS: f32 = 30.0;
/// How long a server waits for an agent to write a title before it gives it up (`LIMIT` of those that
/// write one).
const GIVEN_UP: Millis = 180_000;
/// The light, and how far it takes to be whole from either edge. The web app's is 72 wide and falls
/// off faster than Rune's fade does, which comes to the same.
const BAND: f32 = 64.0;
const FADE: f32 = BAND / 2.0;

/// The title in a thread's row, with the light and without. By key: the pencil before it comes and
/// goes, and would take its place, so that the title stood there twice while one of them faded.
pub(crate) const TITLED: &str = "titled";

/// When the light over the title of `thread` goes out though its server still says that it writes one.
pub(crate) fn ends_at(thread: &ThreadRow) -> Option<Millis> {
    let since = thread.retitling_since.filter(|_| thread.retitling)?;
    Some(since + GIVEN_UP)
}

/// Whether the light runs over it. Each step has the window drawn, and a server that lost the title
/// never says so. Not by a number of runs: Rune ends those whenever something lands at once, as the
/// list does when a thread is opened, and an ended one still keeps other signs from being drawn alone.
pub(crate) fn runs(thread: &ThreadRow, now: Millis) -> bool {
    thread.retitling && ends_at(thread).is_none_or(|end| now < end)
}

/// `title`, words on one line in the colour they have meanwhile, and a brighter light over them.
/// It rests where the signs of work do, and with "Reduce motion". All of it comes and goes at once:
/// what faded would do so under the plain title, which has other words by then.
pub(crate) fn over(look: &Look, title: El) -> El {
    look.signs.set(true);
    let below = title.clone().transition(Transition::none());
    let words = el().key(TITLED).shrink().child(below);
    if look.away.get() || look.still.get() {
        return words;
    }
    let slide = |by| {
        let slide = LoopSpec::slide(LENGTH, [0.0; 2], [by, 0.0]).easing(Easing::LINEAR);
        slide.fps(STEPS / LENGTH as f32)
    };
    let beside = |from: f32| el().pin(Some(from), Some(0.0), Some(-from), Some(0.0));
    // The words are as wide as they are, so everything here is as wide as they and the light on
    // both sides, and is moved by just that. One box ends where the light begins and one where it
    // ends; the words go back as far as the boxes go on, and so stay where they are.
    let still = el()
        .left_frac(1.0)
        .right_frac(-1.0)
        .top_frac(0.0)
        .bottom_frac(0.0)
        .child(
            beside(-BAND).child(
                el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                    .key("words")
                    .looping(slide(-1.0))
                    .child(
                        el().pin(Some(BAND), Some(0.0), Some(BAND), Some(0.0))
                            .child(title.color(look.text).w_full()),
                    ),
            ),
        );
    let ends = el()
        .left_frac(-1.0)
        .right_frac(1.0)
        .top_frac(0.0)
        .bottom_frac(0.0)
        .child(beside(BAND).clip_fade_x_edges(0.0, FADE).child(still));
    let light = el()
        .pin(Some(-BAND), Some(0.0), Some(-BAND), Some(0.0))
        .clip_fade_x_edges(FADE, 0.0)
        .looping(slide(1.0))
        .child(ends);
    words.child(light.a11y_hidden().inert().transition(Transition::none()))
}
