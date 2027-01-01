//! The table of a CSV or TSV file: read once for a text, and where a wide one is scrolled to.

use std::cell::RefCell;
use std::rc::Rc;

use talia_native_client::file_tools::table::Table;

use super::Main;

/// The last table that was read, and of what.
struct Read {
    path: String,
    text: String,
    complete: bool,
    table: Option<Rc<Table>>,
}

#[derive(Default)]
pub struct State {
    /// Filled by the view, which asks each time it draws.
    read: RefCell<Option<Read>>,
    /// The first column of a wide table that is drawn.
    first_column: usize,
    /// How wide the room of the table is, once it was laid out.
    width: f32,
}

impl State {
    /// Another file is shown.
    pub(super) fn left(&mut self) {
        self.first_column = 0;
    }
}

impl Main {
    /// The table of `text`, which is the whole file when `complete`.
    #[must_use]
    pub fn file_table(&self, path: &str, text: &str, complete: bool) -> Option<Rc<Table>> {
        let mut read = self.table.read.borrow_mut();
        let same = read
            .as_ref()
            .is_some_and(|one| one.path == path && one.complete == complete && one.text == text);
        if !same {
            *read = Some(Read {
                path: path.to_owned(),
                text: text.to_owned(),
                complete,
                table: Table::read(path, text, complete).map(Rc::new),
            });
        }
        read.as_ref().and_then(|one| one.table.clone())
    }

    /// The first column drawn and the width of the room, as last heard.
    #[must_use]
    pub fn table_place(&self) -> (usize, f32) {
        (self.table.first_column, self.table.width)
    }

    /// None is said of a table that the tree of a narrow pane hides.
    pub(crate) fn table_room(&mut self, width: f32) {
        if width > 0.0 {
            self.table.width = width;
        }
    }

    /// True when other columns are to be drawn.
    pub(crate) fn table_scrolled(&mut self, first: usize) -> bool {
        let changed = self.table.first_column != first;
        self.table.first_column = first;
        changed
    }
}
