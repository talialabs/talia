//! The scrollbar of a terminal (`terminalScrollbarGeometry` and its pointer in the web app's
//! `surface.ts`).

use super::Id;
use crate::app::Main;

/// The least a thumb is high.
const LEAST_THUMB: f32 = 18.0;

/// Where the thumb of a track this high is: its top and its height.
#[must_use]
pub fn thumb(track: f32, above: usize, history: usize, rows: u16) -> Option<(f32, f32)> {
    if track <= 0.0 || rows == 0 || history == 0 {
        return None;
    }
    #[expect(clippy::cast_precision_loss, reason = "a terminal's lines")]
    let (offset, most, len) = (
        history.saturating_sub(above) as f32,
        history as f32,
        f32::from(rows),
    );
    let high = (track * len / (most + len)).max(LEAST_THUMB).min(track);
    Some(((track - high) * (offset / most), high))
}

/// How many lines above the end the screen stands with the thumb's top at `top`.
fn above_at(track: f32, high: f32, top: f32, history: usize) -> usize {
    let travel = track - high;
    if travel <= 0.0 {
        return history;
    }
    #[expect(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "between none and the whole history"
    )]
    let down = ((top.clamp(0.0, travel) / travel) * history as f32).round() as usize;
    history.saturating_sub(down)
}

impl Main {
    /// The room of a drawn terminal for its letters.
    #[must_use]
    pub fn terminal_room(&self, terminal: &str) -> Option<(f32, f32)> {
        let id: Id = self.term_id(terminal)?;
        let &(wide, high, _) = self.terminal.areas.get(&id)?;
        Some((wide, high))
    }

    /// The pointer goes down on the track, `y` from its top: on the thumb it holds it where it
    /// was taken, elsewhere the thumb comes under it.
    pub fn terminal_grab_scrollbar(&mut self, terminal: &str, y: f32, track: f32) {
        let Some(screen) = self.terminal(terminal).map(|term| &term.screen) else {
            return;
        };
        let Some((top, high)) = thumb(track, screen.above, screen.history, screen.size.rows) else {
            return;
        };
        let held = if y >= top && y <= top + high {
            y - top
        } else {
            high / 2.0
        };
        self.terminal.thumb_held = held;
        self.terminal_drag_scrollbar(terminal, y, track);
    }

    pub fn terminal_drag_scrollbar(&mut self, terminal: &str, y: f32, track: f32) {
        let held = self.terminal.thumb_held;
        let Some(screen) = self.terminal(terminal).map(|term| &term.screen) else {
            return;
        };
        let Some((_, high)) = thumb(track, screen.above, screen.history, screen.size.rows) else {
            return;
        };
        let above = above_at(track, high, y - held, screen.history);
        let by = i32::try_from(above).unwrap_or(i32::MAX)
            - i32::try_from(screen.above).unwrap_or(i32::MAX);
        self.terminal_scroll(terminal, by);
    }

    /// Back with a positive number of lines, forward with a negative one.
    pub fn terminal_scroll(&mut self, terminal: &str, lines: i32) {
        let Some(id) = self.term_id(terminal) else {
            return;
        };
        if let Some(term) = self.terminal.terms.get_mut(&id)
            && lines != 0
        {
            term.vt.scroll(lines);
            term.redraw();
            self.point_again(&id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{above_at, thumb};

    #[test]
    fn the_thumb_shows_the_part_in_sight_and_its_place() {
        assert_eq!(thumb(400.0, 0, 0, 20), None);
        assert_eq!(thumb(400.0, 0, 20, 20), Some((200.0, 200.0)));
        assert_eq!(thumb(400.0, 20, 20, 20), Some((0.0, 200.0)));
        // Never too small to take.
        assert_eq!(thumb(400.0, 0, 100_000, 20), Some((382.0, 18.0)));
        assert_eq!(above_at(400.0, 200.0, -5.0, 20), 20);
        assert_eq!(above_at(400.0, 200.0, 100.0, 20), 10);
        assert_eq!(above_at(400.0, 200.0, 900.0, 20), 0);
    }
}
