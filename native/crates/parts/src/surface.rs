//! One box, held at the middle of its bottom edge, that glides to the size of whatever is in it
//! (refurnish's pill: `ComposerActivityPill.css`). It comes and goes with a fade, and what is new
//! in it later fades in.
//!
//! It takes no room where it is put: it floats upward from there, over what is above. Nothing
//! `rune-kit` has does this, and Rune has no width that follows its content, so the content is
//! measured where it lies and the box is told its size. It is measured with [`Cx::layout`], in the
//! drawing that changes it, so that there is no moment at which the box says it stands still while
//! what is in it has already moved.
//!
//! Where nobody pressed (a server's news, a timer) the size still glides: what is in the box lies
//! at its new place at once, and only the box's edges travel. The box comes, goes and turns its
//! corner at once then, unless the drawing moves this place ([`crate::news::News`]).
//!
//! Where the line it stands on gets another width, or its content is another's ([`Surface::belongs_to`]),
//! the box has its size at once.
//!
//! The corner turns on a spring of [`GROW_CORNER`], since Rune has no curve for a corner alone.

use std::cell::{Cell, RefCell};
use std::hash::{BuildHasher, BuildHasherDefault, DefaultHasher};
use std::rc::Rc;
use std::time::Duration;

use rune::{Cx, El, Live, Spring, Transition, Tween, TxHandler, Vec2, col, el, row};

use crate::values::{
    GROW_CORNER, GROW_HIGH, GROW_WIDE, NEW, NEW_LOWER, SURFACE_GONE, SURFACE_LOWER, SURFACE_SEEN,
    SURFACE_SMALLER, ease, glide,
};

/// What fades in when it comes into the window, from `lower` points below. Evenly, where the
/// browser has its `ease-out`: Rune has a curve for what begins by itself only in a sequence.
///
/// And a [`rune::Sequence`] will not do: one that is over still counts as a loop for Rune, for as long as its
/// element is there, and then no spinner anywhere in the window can be drawn alone.
#[derive(Default)]
struct Comes(RefCell<Option<Coming>>);

/// One coming, which begins when it is first drawn.
struct Coming {
    name: u64,
    seen: Tween<f32>,
    place: Tween<[f32; 2]>,
}

impl Comes {
    /// `new` is called `name`: another name comes anew. `stands`: what comes into nothing is there
    /// from the first frame, as it comes with what it is in.
    fn draw(&self, name: u64, new: El, lower: f32, stands: bool) -> El {
        let mut coming = self.0.borrow_mut();
        let coming = match &mut *coming {
            Some(coming) if coming.name == name => coming,
            other => {
                let time = Duration::from_secs_f32(NEW);
                let (seen, lower) = match other {
                    None if stands => (1.0, 0.0),
                    _ => (0.0, lower),
                };
                other.insert(Coming {
                    name,
                    seen: Tween::linear(seen, 1.0, time),
                    place: Tween::linear([0.0, lower], [0.0; 2], time),
                })
            }
        };
        new.live_opacity(&coming.seen).live_offset(&coming.place)
    }

    fn gone(&self) {
        self.0.take();
    }
}

/// Room on either side in which the content lies, so that the width of the box never wraps it: only
/// the line it stands on does.
const ASIDE: f32 = 4000.0;

/// What one surface keeps from one drawing to the next. The caller holds one for each.
#[derive(Clone, Default)]
pub struct Surface(Rc<Kept>);

#[derive(Default)]
struct Kept {
    /// The content's own size, once it has been laid out, which the box glides to.
    ///
    /// Not `El::animated_width`: where a second drawing follows before the first is shown, as with
    /// what is measured here, Rune takes the new width for one already reached, and the box stays
    /// as small as it was, with what is in it cut off.
    size: RefCell<Option<[Live<f32>; 2]>>,
    /// How wide the line was in which the content got that size.
    line: Cell<f32>,
    /// What was last drawn; nothing while the surface is away.
    drawn: Cell<Option<Drawn>>,
    /// Whose content it has in this drawing.
    whose: Cell<u64>,
    /// When the last movement is over, on Rune's clock.
    rests: Cell<f64>,
    /// What is new in it, and what opens in that.
    new: Comes,
    opens: Comes,
}

impl Kept {
    /// In the window it is not there yet, or has what belongs to somebody else: nothing that was
    /// seen there grows or gives way, so all of this stands in its first frame.
    fn is_another(&self) -> bool {
        let whose = self.whose.get();
        self.drawn.get().is_none_or(|drawn| drawn.whose != whose)
    }

    /// The content was laid out in a line of another width than before: a pane that gets its room,
    /// or a window that is dragged. `line` is of the same layout as the content's size, which can
    /// come a frame after the line itself: Rune draws only a few times for one frame.
    fn has_other_room(&self, line: f32) -> bool {
        (self.line.replace(line) - line).abs() > 0.5
    }

    fn is_as_large_as(&self, size: [f32; 2], at_once: bool) {
        let mut kept = self.size.borrow_mut();
        let kept = kept.get_or_insert_with(|| size.map(Live::new));
        for (kept, size) in kept.iter().zip(size) {
            if at_once && kept.get() != size {
                kept.snap(size);
            } else {
                kept.set(size);
            }
        }
    }
}

/// What of a drawing moves something when it changes.
#[derive(Clone, Copy, PartialEq)]
struct Drawn {
    /// To whom it belongs.
    whose: u64,
    /// The content's name.
    face: u64,
    size: [f32; 2],
    /// Where the box stands: the left, the top and the width of the line it stands on.
    place: [f32; 3],
}

impl Drawn {
    /// How long the movement from `old` takes.
    fn time(&self, old: Option<Self>) -> f32 {
        let Some(old) = old.filter(|old| old.whose == self.whose) else {
            return GROW_WIDE;
        };
        let changed = |one: f32, other: f32| (one - other).abs() > 0.5;
        let wider = changed(old.size[0], self.size[0])
            || old
                .place
                .iter()
                .zip(self.place)
                .any(|(one, other)| changed(*one, other));
        if wider {
            GROW_WIDE
        } else if changed(old.size[1], self.size[1]) {
            GROW_HIGH
        } else if old.face != self.face {
            NEW
        } else {
            0.0
        }
    }

    fn name(&self) -> u64 {
        // Half a point, as Rune reports layout.
        let half = |one: f32| (one * 2.0).round() as i64;
        let parts = (self.size.map(half), self.place.map(half));
        BuildHasherDefault::<DefaultHasher>::default().hash_one((self.whose, self.face, parts))
    }
}

impl Surface {
    /// Since when its place and size have not moved, and nothing new has come into it: seconds on
    /// Rune's clock ([`rune::Tx::clock`]). `None` while it moves, and where it is not there.
    #[must_use]
    pub fn still_since(&self, now: f64) -> Option<f64> {
        let rests = self.0.rests.get();
        (self.0.drawn.get().is_some() && now >= rests).then_some(rests)
    }

    /// Whose content this drawing has, to be said before all else of it: a thread, where the
    /// surface is a pane's. That of another one is there at once and in its own size, since a
    /// person who goes to a thread reads what it asks, and did not see it come.
    pub fn belongs_to(&self, whose: &str) {
        let whose = BuildHasherDefault::<DefaultHasher>::default().hash_one(whose);
        self.0.whose.set(whose);
    }

    /// The part of the content that opens, which fades in where it does: in a surface that is there
    /// already. In a new one it comes with that. `None` while it is shut.
    #[must_use]
    pub fn opens(&self, part: Option<El>) -> Option<El> {
        let another = self.0.is_another();
        if part.is_none() || another {
            self.0.opens.gone();
        }
        part.map(|part| self.0.opens.draw(0, part, 0.0, another))
    }

    /// The surface where it is put, with `content` in `frame`, which is keyed `key` and has the
    /// look (ground, line, shadow) and the name. `content` is named, so that another name is new
    /// content, and has its own width where it is not to be as wide as its longest line. `None`
    /// takes the surface away.
    #[must_use]
    pub fn draw<S>(
        &self,
        cx: &mut Cx<S>,
        key: &str,
        frame: El,
        corner: f32,
        content: Option<(&str, El)>,
    ) -> El {
        let holder = row()
            .key(format!("{key}-place"))
            .w_full()
            .h(0.0)
            .justify_center()
            .items_end();
        let Some((name, content)) = content else {
            self.0.size.take();
            self.0.drawn.set(None);
            self.0.new.gone();
            self.0.opens.gone();
            return holder;
        };
        let reduced = cx.is_reduced_motion();
        let face = BuildHasherDefault::<DefaultHasher>::default().hash_one(name);
        let lies = format!("{key}-face-{name}");
        let measured = cx.layout_size(&lies);
        let place = cx.layout(&format!("{key}-place"));
        let another = self.0.is_another();
        if another {
            self.0.new.gone();
        }
        // It glides for what is in it, and not after the room around it.
        let laid_in = format!("{key}-line");
        let [line, _] = cx.layout_size(&laid_in).unwrap_or_default();
        if let Some(measured) = measured {
            let room = self.0.has_other_room(line);
            self.0.is_as_large_as(measured, reduced || another || room);
        }

        // Rune's own fade for what a press puts in or takes out would lay the old content over
        // the new, fade what is in the new a second time, and is left on under reduced motion.
        let mut content = row()
            .key(lies)
            .shrink_by(0.0)
            .mount_whole()
            .transition(Transition::none())
            .child(content);
        // Never wider than its line (the pill's `max-width: 100%`).
        let mut laid = el().key(laid_in).h(0.0).shrink_by(0.0);
        if let Some([_, _, line, _]) = place {
            content = content.max_w(line);
            laid = laid.w(line);
        }
        let inside = col()
            .pin(Some(-ASIDE), None, Some(-ASIDE), Some(0.0))
            .items_center()
            .child(laid)
            .child(if reduced {
                content
            } else {
                self.0.new.draw(face, content, NEW_LOWER, true)
            });
        let mut frame = frame
            .key(key.to_owned())
            .shrink_by(0.0)
            .radius(corner)
            .clip_rounded(corner)
            .motion(Spring::new(GROW_CORNER, 0.0))
            .origin(0.5, 1.0)
            // A press on its ground stops there, not at what lies under it.
            .on_background_press(TxHandler::any(rune::Tx::live_only))
            .child(inside);
        // The size last measured, also in the pass that has not yet measured new content.
        if let Some([width, height]) = &*self.0.size.borrow() {
            frame = frame
                .live_width(width.smooth_with(glide(GROW_WIDE)))
                .live_height(height.smooth_with(glide(GROW_HIGH)));
        }
        let frame = if reduced {
            frame.transition(Transition::none())
        } else {
            frame
                .transition(Transition::offset(0.0, SURFACE_LOWER).combined(
                    Transition::scale_anchor(SURFACE_SMALLER, Vec2::new(0.5, 1.0)),
                ))
                // The way takes as long as the width's.
                .transition_motion(glide(GROW_WIDE), glide(SURFACE_GONE))
                .transition_opacity_motion(ease(SURFACE_SEEN), ease(SURFACE_GONE))
        };
        let holder = holder.child(frame);

        let (Some(size), Some([x, y, width, _])) = (measured, place) else {
            return holder;
        };
        let drawn = Drawn {
            whose: self.0.whose.get(),
            face,
            size,
            place: [x, y, width],
        };
        // Rune draws three times for one frame at most: the line can have its width by then, and the
        // content not yet. Then it is drawn once more, where nothing else asks for it.
        let settled = (line - width).abs() <= 0.5;
        // Comes into the window in the frame that first shows the change, and takes the time.
        let kept = self.0.clone();
        holder.child(
            el().key(format!("{key}-at-{}", drawn.name()))
                .pin(Some(0.0), Some(0.0), None, None)
                .on_mount_any(move |tx| {
                    let old = kept.drawn.replace(Some(drawn));
                    let time = if reduced { 0.0 } else { drawn.time(old) };
                    kept.rests
                        .set(kept.rests.get().max(tx.clock() + f64::from(time)));
                    if settled {
                        tx.live_only();
                    }
                }),
        )
    }
}
