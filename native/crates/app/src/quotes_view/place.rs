//! Where the buttons over a selection stand (`resolveSelectionToolbarPosition` in the web app's
//! `selectionActions.ts`). A box is its left, top, right and bottom.

const GAP: f32 = 6.0;
const MARGIN: f32 = 8.0;
/// Where the pointer is on the first button.
const INSET: [f32; 2] = [16.0, 14.0];

pub(super) struct Space {
    /// What is in sight of the conversation.
    pub(super) bounds: [f32; 4],
    /// All that is selected.
    pub(super) selection: [f32; 4],
    /// The left edge of the message.
    pub(super) left: f32,
    /// Where the pointer let go, if a drag made the selection.
    pub(super) release: Option<[f32; 2]>,
    pub(super) size: [f32; 2],
}

/// Nothing while the selection is out of sight. After a drag the first button is under the
/// pointer, or near the right edge all of them just below it; else they are clear of the pointer,
/// above the selection or below it.
pub(super) fn place(space: &Space) -> Option<[f32; 2]> {
    let [left, top, right, bottom] = space.bounds;
    let [from_x, from, to_x, to] = space.selection;
    if from_x.max(left) >= to_x.min(right) || from.max(top) >= to.min(bottom) {
        return None;
    }
    let [width, height] = space.size;
    let (min_x, max_x) = (left + MARGIN, right - MARGIN - width);
    let (min_y, max_y) = (top + MARGIN, bottom - MARGIN - height);
    let wanted = space.release.map_or(space.left, |[x, _]| x - INSET[0]);
    let x = wanted.min(max_x).max(min_x);
    let Some([_, y]) = space.release else {
        let above = from.max(top) - GAP - height;
        let below = to.min(bottom) + GAP;
        let y = if above >= min_y {
            above
        } else if below <= max_y {
            below
        } else {
            min_y
        };
        return Some([x, y]);
    };
    let on = y - INSET[1];
    if wanted <= max_x && (min_y..=max_y).contains(&on) {
        return Some([x, on]);
    }
    let below = y + GAP;
    let beside = if below <= max_y {
        below
    } else {
        y - GAP - height
    };
    Some([x, beside.min(max_y).max(min_y)])
}

#[cfg(test)]
mod tests {
    use super::{Space, place};

    /// In a conversation of 600 by 400 points at 100, 50.
    fn at(selection: [f32; 4], release: Option<[f32; 2]>) -> Option<[f32; 2]> {
        place(&Space {
            bounds: [100.0, 50.0, 700.0, 450.0],
            selection,
            left: 140.0,
            release,
            size: [200.0, 28.0],
        })
    }

    #[test]
    fn without_a_drag_it_is_above_the_selection_or_below_it() {
        assert_eq!(at([300.0, 200.0, 360.0, 220.0], None), Some([140.0, 166.0]));
        assert_eq!(at([300.0, 60.0, 360.0, 80.0], None), Some([140.0, 86.0]));
        // Half of the first line is above what is in sight.
        assert_eq!(at([300.0, 40.0, 360.0, 60.0], None), Some([140.0, 66.0]));
        // There is room on neither side.
        assert_eq!(at([140.0, 0.0, 600.0, 900.0], None), Some([140.0, 58.0]));
        assert_eq!(at([300.0, 20.0, 360.0, 50.0], None), None, "out of sight");
        assert_eq!(at([300.0, 450.0, 360.0, 470.0], None), None);
    }

    #[test]
    fn after_a_drag_it_is_at_the_pointer() {
        let selection = [200.0, 200.0, 660.0, 240.0];
        assert_eq!(at(selection, Some([400.0, 230.0])), Some([384.0, 216.0]));
        assert_eq!(at(selection, Some([660.0, 230.0])), Some([492.0, 236.0]));
        assert_eq!(at(selection, Some([105.0, 230.0])), Some([108.0, 216.0]));
        // Let go over the message field, and above the conversation.
        assert_eq!(at(selection, Some([400.0, 520.0])), Some([384.0, 414.0]));
        assert_eq!(at(selection, Some([400.0, 20.0])), Some([384.0, 58.0]));
        assert_eq!(at(selection, Some([660.0, 440.0])), Some([492.0, 406.0]));
    }
}
