//! The arrows of a tree of files, as the web's tree (`@pierre/trees`) has them: Right opens a
//! closed folder and from an open one goes to its first line, Left closes an open folder and from
//! anything else goes to the folder it is in. Up, Down, Home and End are the focus group's.

use rune::{Key, KeyEvent, Mods, Tx};

/// What the arrows ask of a line: how deep it is, and whether it is a folder and open.
#[derive(Clone, Copy)]
pub(crate) struct Shape {
    pub depth: usize,
    pub folder: bool,
    pub open: bool,
}

/// What an arrow does.
pub(crate) enum Arrow<'a, T> {
    /// Opens or closes the folder of this line.
    Turn(&'a T),
    /// Gives the keyboard to this line.
    Go(&'a T),
}

/// What `event` does on line `at` of `lines`.
pub(crate) fn arrow<'a, T>(
    lines: &'a [T],
    at: usize,
    event: &KeyEvent,
    shape: impl Fn(&T) -> Shape,
) -> Option<Arrow<'a, T>> {
    let here = lines.get(at).filter(|_| event.mods == Mods::NONE)?;
    let Shape {
        depth,
        folder,
        open,
    } = shape(here);
    match event.key {
        Key::Right if open => {
            let next = lines.get(at + 1).filter(|one| shape(one).depth > depth);
            next.map(Arrow::Go)
        }
        Key::Left if !open => {
            let mut above = lines.iter().take(at).rev();
            above.find(|one| shape(one).depth < depth).map(Arrow::Go)
        }
        Key::Right | Key::Left if folder => Some(Arrow::Turn(here)),
        _ => None,
    }
}

/// Gives the keyboard to the row keyed `row` of the list keyed `list`, which draws only the rows
/// in view.
pub(crate) fn go(tx: &mut Tx, list: &str, row: &str) {
    tx.scroll_into_view_in(list, row);
    tx.focus_when_shown_in(list, row, true);
}
