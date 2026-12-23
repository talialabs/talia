//! A task box of the description, pressed: the body is rewritten on the host, the way a
//! rewritten description is saved (a change there is shown first and nothing goes over it).

use talia_native_client::pull_description;
use talia_native_client::time::Millis;

use super::Main;
use super::notices::Notice;
use super::pull_edit::Part;

/// What the boxes were drawn from, at the time they were drawn.
#[derive(Clone, Debug)]
pub struct Drawn {
    pub page: String,
    pub body: String,
    /// The words the markdown was given, which the place of a box is counted in.
    pub words: String,
}

impl Main {
    /// Whether the boxes of the description may be ticked now.
    #[must_use]
    pub fn pull_tasks_open(&self) -> bool {
        let detail = self.pull_page().and_then(|page| page.detail.as_ref());
        self.pull_may_write()
            && detail.is_some_and(talia_native_client::pull_edit::can_edit)
            && self.pull_field(Part::Body).is_none()
    }

    /// Ticks the box at `at` of the words as they were drawn, and saves the body. Nothing is
    /// done where another page is shown by now, or another body than the box was drawn from.
    pub fn tick_pull_task(&mut self, pressed: &Drawn, at: usize, checked: bool, now: Millis) {
        if !self.pull_tasks_open() || self.pull_key().as_ref() != Some(&pressed.page) {
            return;
        }
        let shown = { self.pull_page() }.and_then(|page| page.detail.as_ref());
        if shown.is_none_or(|detail| detail.body != pressed.body) {
            return;
        }
        let Some(ticked) = pull_description::ticked(&pressed.body, &pressed.words, at, checked)
        else {
            let said = "Which box of the text this is could not be told. Edit the description.";
            self.notify(Notice::error("Could not tick the box").text(said));
            return;
        };
        self.pull_tick_field(ticked);
        self.save_pull_edit(&pressed.page, Part::Body, now);
    }
}
