//! The light that runs over a title while the server writes another (`ActivityShimmerOverlay`).

use rune::{Easing, El, LoopSpec, el};

use crate::look::Look;

/// `live-activity-focus`: from before the words to behind them in 2.2 s, in 30 steps.
const LENGTH: f64 = 2.2;
const STEPS: f32 = 30.0;
/// Three minutes, after which a server has given a title up (`LIMIT` of the agents that write one). One
/// that is gone says nothing: the light, which has the window drawn at each step, ends by itself.
const TIMES: u32 = 82;
/// The light, and how far it takes to be whole from either edge. The web app's is 72 wide and falls
/// off faster than Rune's fade does, which comes to the same.
const BAND: f32 = 64.0;
const FADE: f32 = BAND / 2.0;

/// `title`, words on one line in the colour they have meanwhile, and a brighter light over them.
/// It rests where the signs of work do, and with "Reduce motion".
pub(crate) fn over(look: &Look, title: El) -> El {
    look.signs.set(true);
    let words = el().shrink().child(title.clone());
    if look.away.get() || look.still.get() {
        return words.key("rests");
    }
    let slide = |by| {
        let slide = LoopSpec::slide(LENGTH, [0.0; 2], [by, 0.0]).easing(Easing::LINEAR);
        slide.fps(STEPS / LENGTH as f32).follow_clock(true)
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
                    .loop_times(TIMES)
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
        .loop_times(TIMES)
        .child(ends);
    words.key("light").child(light.a11y_hidden().inert())
}
