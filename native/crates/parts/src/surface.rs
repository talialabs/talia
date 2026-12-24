//! One box, held at the middle of its bottom edge, that glides to the size of whatever is in it
//! (refurnish's pill: `ComposerActivityPill.css`). It comes and goes with a fade, and what is new
//! in it fades in.
//!
//! It takes no room where it is put: it floats upward from there, over what is above. Nothing
//! `rune-kit` has does this, and Rune has no width that follows its content, so the content is
//! measured where it lies and the box is told its size.
//!
//! Where nobody pressed (a server's news, a timer) the size still glides, but the box comes, goes
//! and turns its corner at once unless the change asks to move ([`crate::news`]).

use std::cell::Cell;
use std::hash::{BuildHasher, BuildHasherDefault, DefaultHasher};
use std::rc::Rc;

use rune::{Beat, Curve, Easing, El, Sequence, Spring, Transition, Tx, Vec2, col, el, row};

use crate::news;
use crate::values::ease;

// The times and lengths of `ComposerActivityPill.css` (refurnish 121103fdb0).
/// `width var(--pill-move)` (:52, :57) and `height 0.24s` (:58), both on [`glide`].
const WIDTH: f32 = 0.26;
const HEIGHT: f32 = 0.24;
/// `border-radius 0.22s ease` (:59).
const CORNER: f32 = 0.22;
/// `opacity 150ms ease` (:55), from 3 points lower and smaller by `scale(0.94)` (:70-75) in the
/// 260 ms of `--pill-move` (:56). It goes in 140 ms (:61-68).
const SEEN: f32 = 0.15;
const COME: f32 = 0.26;
const GO: f32 = 0.14;
const LOWER: f32 = 3.0;
const SMALLER: f32 = 0.94;
/// What is new in it: `activity-reveal 180ms ease-out`, from 2 points lower (:382-396).
const NEW: f32 = 0.18;
const NEW_FROM: &[Beat] = &[
    Beat::new(0.0).opacity(0.0).translate(0.0, 2.0),
    Beat::new(NEW as f64).easing(Easing::EASE_OUT),
];

/// Room on either side in which the content lies, so that the width of the box never wraps it; and
/// room above the place where the box stands, so that the place never changes and what leaves it
/// stays where it was.
const ASIDE: f32 = 4000.0;

/// `cubic-bezier(0.2, 0.8, 0.2, 1)`.
#[must_use]
fn glide(time: f32) -> Curve {
    Curve::tween(time, Easing::ENTER)
}

/// What one surface keeps from one drawing to the next. The caller holds one for each.
#[derive(Clone, Default)]
pub struct Surface(Rc<Kept>);

#[derive(Default)]
struct Kept {
    shown: Cell<bool>,
    /// The content's own size, once it has been laid out.
    size: Cell<Option<[f32; 2]>>,
    /// The middle of the bottom edge, in the window.
    foot: Cell<Option<[f32; 2]>>,
    /// The content's name.
    face: Cell<Option<u64>>,
    /// When the last movement is over, on Rune's clock.
    rests: Cell<f64>,
}

impl Kept {
    fn moving_for(&self, tx: &Tx, time: f32) {
        self.rests
            .set(self.rests.get().max(tx.clock() + f64::from(time)));
    }
}

impl Surface {
    /// Since when its place and size have not moved, and nothing new has come into it: seconds on
    /// Rune's clock ([`Tx::clock`]). `None` while it moves, and where it is not there.
    #[must_use]
    pub fn still_since(&self, now: f64) -> Option<f64> {
        let rests = self.0.rests.get();
        (self.0.shown.get() && now >= rests).then_some(rests)
    }

    /// The surface where it is put, with `content` in `frame`. `frame` has its look (ground, line,
    /// shadow) and its name; `content` is named, so that another name is new content, and has its
    /// own width where it is not to be as wide as its longest line. `None` takes it away.
    /// `reduced` is [`rune::Cx::is_reduced_motion`].
    #[must_use]
    pub fn draw(&self, frame: El, corner: f32, content: Option<(&str, El)>, reduced: bool) -> El {
        let place = row()
            .pin(Some(0.0), Some(-ASIDE), Some(0.0), Some(0.0))
            .justify_center()
            .items_end();
        let holder = el().w_full().h(0.0);
        let Some((name, content)) = content else {
            self.0.shown.set(false);
            self.0.size.set(None);
            self.0.foot.set(None);
            self.0.face.set(None);
            return holder.child(place);
        };
        holder.child(place.child(self.boxed(frame, corner, name, content, reduced)))
    }

    fn boxed(&self, frame: El, corner: f32, name: &str, content: El, reduced: bool) -> El {
        let face = BuildHasherDefault::<DefaultHasher>::default().hash_one(name);
        let still = move |time: f32| if reduced { 0.0 } else { time };
        let (mounted, measured, moved) = (self.0.clone(), self.0.clone(), self.0.clone());
        let content = el()
            .key(format!("face-{name}"))
            .shrink_by(0.0)
            .sequence(Sequence::new(NEW_FROM))
            .on_mount_any(move |tx| {
                if !mounted.shown.replace(true) {
                    mounted.moving_for(tx, still(COME));
                } else if mounted.face.get() != Some(face) {
                    mounted.moving_for(tx, still(NEW));
                }
                mounted.face.set(Some(face));
                tx.live_only();
            })
            .on_layout_any(move |[_, _, width, height], tx| {
                let new = [width, height];
                let old = measured.size.replace(Some(new));
                match old {
                    Some(old) if near(old, new) => tx.live_only(),
                    Some(old) => {
                        let time = if near([old[0], 0.0], [new[0], 0.0]) {
                            HEIGHT
                        } else {
                            WIDTH
                        };
                        measured.moving_for(tx, still(time));
                    }
                    None => {}
                }
            })
            .child(content);
        let inside = col()
            .pin(Some(-ASIDE), None, Some(-ASIDE), Some(0.0))
            .items_center()
            .child(content);

        let mut frame = frame
            .key("surface")
            .shrink_by(0.0)
            .radius(corner)
            .clip_rounded(corner)
            .motion(Spring::new(CORNER, 0.0))
            .origin(0.5, 1.0)
            .on_layout_any(move |[x, y, width, height], tx| {
                let new = [x + width / 2.0, y + height];
                if moved
                    .foot
                    .replace(Some(new))
                    .is_some_and(|old| !near(old, new))
                {
                    moved.moving_for(tx, 0.0);
                }
                tx.live_only();
            })
            .child(inside);
        if let Some([width, height]) = self.0.size.get() {
            frame = frame
                .animated_width(width, glide(WIDTH))
                .animated_height(height, glide(HEIGHT));
        }
        news::moves(if reduced {
            frame.transition(Transition::none())
        } else {
            frame
                .transition(
                    Transition::offset(0.0, LOWER)
                        .combined(Transition::scale_anchor(SMALLER, Vec2::new(0.5, 1.0))),
                )
                .transition_motion(glide(COME), glide(GO))
                .transition_opacity_motion(ease(SEEN), ease(GO))
        })
    }
}

/// Within half a point, as Rune reports layout.
fn near(one: [f32; 2], other: [f32; 2]) -> bool {
    (one[0] - other[0]).abs() <= 0.5 && (one[1] - other[1]).abs() <= 0.5
}
