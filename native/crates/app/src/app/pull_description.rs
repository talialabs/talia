//! A task box of the description, pressed: the body is rewritten on the host, the way a
//! rewritten description is saved (a change there is shown first and nothing goes over it).

use talia_native_client::pull_description;
use talia_native_client::time::Millis;

use super::Main;
use super::pull_edit::Part;

impl Main {
    /// Whether the boxes of the description may be ticked now.
    #[must_use]
    pub fn pull_tasks_open(&self) -> bool {
        let detail = self.pull_page().and_then(|page| page.detail.as_ref());
        self.pull_may_write()
            && detail.is_some_and(talia_native_client::pull_edit::can_edit)
            && self.pull_field(Part::Body).is_none()
    }

    /// Ticks the box at `at` of the words as they were drawn, and saves the body.
    pub fn tick_pull_task(&mut self, drawn: &str, at: usize, checked: bool, now: Millis) {
        if !self.pull_tasks_open() {
            return;
        }
        let Some(page) = self.pull_key() else { return };
        let body = { self.pull_page() }
            .and_then(|page| page.detail.as_ref())
            .map(|detail| detail.body.clone());
        let Some(ticked) =
            body.and_then(|body| pull_description::ticked(&body, drawn, at, checked))
        else {
            return;
        };
        self.edit_pull(Part::Body);
        let Some(field) = self.pull_field_mut(Part::Body) else {
            return;
        };
        *field = rune::TextEdit::new(ticked);
        self.save_pull_edit(&page, Part::Body, now);
    }
}
