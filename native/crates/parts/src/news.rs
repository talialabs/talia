//! What moves when nobody pressed anything.
//!
//! Rune lets a press, a key or the pointer move things by itself. What a server says or a timer
//! brings lands at once unless it asks to move, and most of it should: streamed words, and the
//! buttons of a question, must not slide under the pointer. So a place of the window whose change
//! is to be seen asks ([`News::ask`]), and in the drawing that follows the window holds
//! everything still ([`News::window`]) but the places that asked ([`News::moves`]).

use std::cell::{Cell, RefCell};

use rune::{Anim, El, Tx};

/// Which places of a window move in its next drawing. `P` names them.
#[derive(Clone, Debug)]
pub struct News<P> {
    asked: RefCell<Vec<P>>,
    drawing: RefCell<Vec<P>>,
    held: Cell<bool>,
}

impl<P> Default for News<P> {
    fn default() -> Self {
        Self {
            asked: RefCell::default(),
            drawing: RefCell::default(),
            held: Cell::default(),
        }
    }
}

impl<P: PartialEq> News<P> {
    /// The next drawing moves `place`, whatever caused it. What changes its position there goes on
    /// `curve`, or on that of the place that asked first; what comes and goes has its own.
    pub fn ask(&self, place: P, tx: &mut Tx, curve: impl Into<Anim>) {
        let mut asked = self.asked.borrow_mut();
        if asked.is_empty() {
            tx.motion_curve(curve);
            tx.animated();
        }
        if !asked.contains(&place) {
            asked.push(place);
        }
    }

    /// The window begins to draw itself: what was asked for is for this drawing. Rune may begin it
    /// several times before it shows it, as a list learns how high its new rows are: each of them
    /// has all that was asked for, until it is [`over`].
    ///
    /// [`over`]: Self::over
    pub fn begin(&self) {
        self.drawing
            .borrow_mut()
            .append(&mut self.asked.borrow_mut());
    }

    /// The window hears what is new, so the last drawing is over: call it first of all in what the
    /// host polls, which comes before each new one.
    pub fn over(&self) {
        self.drawing.borrow_mut().clear();
        self.held.set(false);
    }

    /// This drawing lands at once, also what a press or a key changed in it: what the person sent
    /// stands where it belongs from its first moment. The places that asked still move.
    pub fn hold(&self) {
        self.held.set(true);
    }

    /// Whether `place` asked to move in this drawing.
    #[must_use]
    pub fn asked(&self, place: &P) -> bool {
        self.drawing.borrow().contains(place)
    }

    /// The whole window: in a drawing that news move, or that is held ([`hold`]), all of it lands
    /// at once but what [`moves`].
    ///
    /// [`hold`]: Self::hold
    /// [`moves`]: Self::moves
    #[must_use]
    pub fn window(&self, window: El) -> El {
        if self.drawing.borrow().is_empty() && !self.held.get() {
            window
        } else {
            window.instant_changes()
        }
    }

    /// The part of the window that is `place`: it moves also where the rest is still, if it asked.
    #[must_use]
    pub fn moves(&self, place: &P, part: El) -> El {
        if self.asked(place) {
            part.animated_changes()
        } else {
            part
        }
    }
}

/// A part that is itself gone when it has nothing to show. Rune asks what is gone how it was drawn
/// last whether it may be seen going, so this one always says yes; it comes and goes where its
/// place asked, and where a press moves the window.
#[must_use]
pub fn comes_and_goes(part: El) -> El {
    part.animated_changes()
}
