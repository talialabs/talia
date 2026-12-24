//! What folds open under a line of a list: the chevron that says whether it is.

use std::f32::consts::FRAC_PI_2;

use rune::{Color, El, Icon, Spring, icon};

use crate::values::USUAL;

/// `right` is a chevron that points to the right, as it does while what it folds is shut. It
/// turns to point down.
#[must_use]
pub fn chevron(right: &'static Icon, size: f32, color: Color, open: bool) -> El {
    icon(right, size)
        .color(color)
        .icon_rotation(if open { FRAC_PI_2 } else { 0.0 })
        .motion(Spring::new(USUAL, 0.0))
        // It turns also where what it folds is there at once.
        .animated_changes()
}
