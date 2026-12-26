//! The light on the row that a quote or a search led to: it pulses, stays for a moment and goes by
//! itself, by the times of the web app's `AssistantCitationSource.tsx`.

use rune::Easing;
use talia_native_client::time::Millis;

/// `CITATION_PULSE_DURATION_MS`, `CITATION_HIGHLIGHT_HOLD_MS`, `CITATION_HIGHLIGHT_FADE_MS` and
/// `CITATION_HIGHLIGHT_TOTAL_MS`.
const PULSE: f32 = 650.0;
const HOLD: f32 = 1_575.0;
const FADE: f32 = 450.0;
const TOTAL: f32 = 1.5 * PULSE + HOLD + FADE;
/// The same as [`TOTAL`].
pub(super) const LASTS: Millis = 3_000;
/// How often it is drawn while it changes.
const FRAME: Millis = 33;

/// When it is how strong; straight in between.
const PULSES: [(f32, f32); 6] = [
    (0.0, 0.0),
    (0.5 * PULSE, 1.0),
    (PULSE, 0.0),
    (1.5 * PULSE, 1.0),
    (TOTAL - FADE, 1.0),
    (TOTAL, 0.0),
];
/// With "Reduce motion".
const STILL: [(f32, f32); 3] = [(0.0, 1.0), (TOTAL - FADE, 1.0), (TOTAL, 0.0)];

/// How strong it is so long after it began, of 255.
#[expect(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "three seconds, and a share of 255"
)]
fn strength(gone: Millis, still: bool) -> u8 {
    if !(0..LASTS).contains(&gone) {
        return 0;
    }
    // The browser eases the whole of it, not each part.
    let at = Easing::EASE_IN_OUT.eval(gone as f32 / TOTAL) * TOTAL;
    let steps = if still { &STILL[..] } else { &PULSES[..] };
    let share = steps
        .windows(2)
        .find(|pair| at <= pair[1].0)
        .map_or(0.0, |pair| {
            let [(from, was), (to, is)] = [pair[0], pair[1]];
            was + (is - was) * (at - from) / (to - from)
        });
    (share.clamp(0.0, 1.0) * 255.0).round() as u8
}

/// It begins when it is first looked at.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Light {
    since: Option<Millis>,
    pub(super) strength: u8,
}

impl Light {
    /// Brings it on. Returns when it looks different next; `None` once it is over.
    pub(super) fn moves(&mut self, now: Millis, still: bool) -> Option<Millis> {
        let since = *self.since.get_or_insert(now);
        self.strength = strength(now - since, still);
        // Also when the computer's clock was set back.
        if !(0..LASTS).contains(&(now - since)) {
            return None;
        }
        let end = since + LASTS;
        let mut next = now + FRAME;
        while next < end && strength(next - since, still) == self.strength {
            next += FRAME;
        }
        Some(next.min(end))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_pulses_twice_stays_and_fades() {
        assert!((TOTAL - 3_000.0).abs() < 0.01);
        let all: Vec<u8> = (0..=LASTS).map(|gone| strength(gone, false)).collect();
        assert_eq!((all[0], all[3_000]), (0, 0));
        // Between the pulses it is all but out.
        let first = all.iter().position(|one| *one > 250).expect("a pulse");
        let low = all[first..2_000].iter().min();
        assert!(low.is_some_and(|low| *low < 5), "{low:?}");
        assert_eq!(all[2_000], 255);
        assert!(all[2_500] < 255 && all[2_500] > 0, "{}", all[2_500]);
    }

    #[test]
    fn with_reduced_motion_it_does_not_pulse() {
        let all: Vec<u8> = (0..=LASTS).map(|gone| strength(gone, true)).collect();
        assert_eq!((all[0], all[2_000], all[3_000]), (255, 255, 0));
        assert!(all.windows(2).all(|pair| pair[1] <= pair[0]));
    }

    #[test]
    fn it_wakes_nobody_while_it_stays_nor_once_it_is_over() {
        let mut light = Light::default();
        let (mut now, mut wakes, mut longest) = (10_000, 0, 0);
        while let Some(next) = light.moves(now, false) {
            assert!(next > now);
            longest = longest.max(next - now);
            (now, wakes) = (next, wakes + 1);
        }
        assert_eq!((now, light.strength), (10_000 + LASTS, 0));
        assert!(longest > 500, "{longest}");
        assert!(wakes < 80, "{wakes}");
        // A clock that is set back ends it.
        let mut light = Light::default();
        light.moves(10_000, false);
        assert_eq!(light.moves(9_000, false), None);
    }
}
