//! Where the panel of an annotation stands (`positionCompactEditor` of `PickPreload.ts`): beside
//! what is marked, to the right, else to the left, below or above, wherever least of it would be
//! outside, and then held inside.

const GAP: f32 = 8.0;

/// The panel's corner. `marked` is left, top, width and height of all that is marked, `panel` and
/// `room` are widths and heights.
#[must_use]
pub fn beside(marked: [f32; 4], (wide, high): (f32, f32), room: (f32, f32)) -> (f32, f32) {
    let [x, y, width, height] = marked;
    let candidates = [
        (x + width + GAP, y),
        (x - wide - GAP, y),
        (x + width - wide, y + height + GAP),
        (x + width - wide, y - high - GAP),
    ];
    let outside = |(left, top): (f32, f32)| {
        (-left).max(0.0)
            + (-top).max(0.0)
            + (left + wide - room.0).max(0.0)
            + (top + high - room.1).max(0.0)
    };
    let mut best = candidates[0];
    for candidate in &candidates[1..] {
        if outside(*candidate) < outside(best) {
            best = *candidate;
        }
    }
    let held = |at: f32, size: f32, room: f32| at.max(GAP).min((room - size - GAP).max(GAP));
    (held(best.0, wide, room.0), held(best.1, high, room.1))
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    /// `tests/upstream/browser_place.mjs`.
    #[test]
    fn the_panel_stands_where_upstreams_does() {
        let recorded = include_str!("../../tests/upstream/expected/browser_place.json");
        let cases: Vec<Value> = serde_json::from_str(recorded).expect("recorded");
        for case in &cases {
            let numbers = |name: &str| -> Vec<f32> {
                serde_json::from_value(case[name].clone()).expect("numbers")
            };
            let (marked, panel, room, at) = (
                numbers("marked"),
                numbers("panel"),
                numbers("room"),
                numbers("at"),
            );
            let got = super::beside(
                [marked[0], marked[1], marked[2], marked[3]],
                (panel[0], panel[1]),
                (room[0], room[1]),
            );
            assert_eq!(got, (at[0], at[1]), "{case}");
        }
    }
}
