//! The lines added and removed, as the web app says them beside a turn (`DiffStatBlocks`): the two
//! counts and five squares, filled by the size of the change and split by its mix.
//!
//! Everywhere in the app removed lines have a hyphen before them, as in the web app.

use std::fmt::Display;

use rune::{El, el, row, text};

use crate::look::{Look, TINY};

pub fn view(look: &Look, added: u64, removed: u64) -> El {
    let squares = squares(added, removed).into_iter().map(|square| {
        let fill = match square {
            Square::Added => look.added,
            Square::Removed => look.removed,
            Square::Empty => look.line,
        };
        el().size(7.0, 7.0).radius(2.0).fill(fill)
    });
    row()
        .gap(10.0)
        .items_center()
        .child(lines(look, added, removed))
        .child(row().gap(2.0).children(squares))
}

/// `+9 -4`: how many lines were added and removed, in the colours chosen for a diff.
pub fn lines(look: &Look, added: u64, removed: u64) -> El {
    let count = |words: String, ink| {
        text(words)
            .font(TINY)
            .color(ink)
            .font_features([(*b"tnum", 1)])
            .nowrap()
    };
    let [more, less] = signed(grouped(added), grouped(removed));
    row()
        .gap(4.0)
        .shrink_by(0.0)
        .role("img")
        .label(format!("{added} additions, {removed} deletions"))
        .child(count(more, look.added))
        .child(count(less, look.removed))
}

/// [`lines`], where there are any.
pub fn any_lines(look: &Look, added: u64, removed: u64) -> Option<El> {
    (added > 0 || removed > 0).then(|| lines(look, added, removed))
}

/// The two counts with their signs, for where they are drawn in another way.
pub fn signed(added: impl Display, removed: impl Display) -> [String; 2] {
    [format!("+{added}"), format!("-{removed}")]
}

/// `12345` as `12,345`.
pub fn grouped(count: u64) -> String {
    let digits = count.to_string();
    let mut grouped = String::with_capacity(digits.len() * 4 / 3);
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    grouped
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Square {
    Added,
    Removed,
    Empty,
}

fn squares(added: u64, removed: u64) -> [Square; 5] {
    let total = added.saturating_add(removed);
    let filled: u64 = match total {
        0 => 0,
        1..5 => 1,
        5..20 => 2,
        20..100 => 3,
        100..1_000 => 4,
        _ => 5,
    };
    // Rounded to the nearest, halves up, as `Math.round`.
    let share = (u128::from(filled) * u128::from(added) * 2 + u128::from(total))
        .checked_div(u128::from(total) * 2)
        .map_or(0, |share| u64::try_from(share).unwrap_or(filled));
    let mut additions = share;
    if added > 0 && additions == 0 {
        additions = 1;
    }
    if removed > 0 && additions == filled && filled > 1 {
        additions = filled - 1;
    }
    let deletions = if removed > 0 {
        filled.saturating_sub(additions)
    } else {
        0
    };
    std::array::from_fn(|index| {
        let index = index as u64;
        if index < additions {
            Square::Added
        } else if index < additions + deletions {
            Square::Removed
        } else {
            Square::Empty
        }
    })
}

#[cfg(test)]
mod tests {
    use super::{Square, grouped, squares};

    /// The web app's own function on the same pairs.
    #[test]
    fn the_squares_fill_as_the_web_apps_do() {
        let said = |added, removed| {
            let mark = |square| match square {
                Square::Added => '+',
                Square::Removed => '-',
                Square::Empty => '.',
            };
            squares(added, removed).map(mark).iter().collect::<String>()
        };
        assert_eq!(said(0, 0), ".....");
        assert_eq!(said(3, 0), "+....");
        assert_eq!(said(0, 3), "-....");
        assert_eq!(said(2, 2), "+....");
        assert_eq!(said(9, 1), "+-...");
        assert_eq!(said(50, 49), "++-..");
        assert_eq!(said(1, 500), "+---.");
        assert_eq!(said(4_000, 1), "++++-");
        assert_eq!(said(12, 0), "++...");
    }

    #[test]
    fn large_counts_have_separators() {
        assert_eq!(grouped(7), "7");
        assert_eq!(grouped(1_234), "1,234");
        assert_eq!(grouped(123_456), "123,456");
        assert_eq!(grouped(1_234_567), "1,234,567");
    }
}
