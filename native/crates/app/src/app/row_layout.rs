//! How a thread's row is arranged: what is read for drawing it, and what the settings' editor
//! changes. The choice is this device's, as the web app keeps it in the browser.

use rune::Key;
use serde_json::Value;
use talia_native_client::glance::preview::seed_of;
use talia_native_client::row_layout::{Form, KEPT, KEPT_AT, Layout, Line, edited_at, newest_agent};
use talia_native_client::shell::ThreadRow;

use super::{App, Main};
use crate::row_layout_view;
use crate::sidebar::{CARD, CARD_TOP, PITCH};

impl Main {
    #[must_use]
    pub fn row_layout(&self) -> Layout {
        Layout::resolve(&self.device().value(KEPT))
    }
}

impl App {
    /// Whether some project has copies on more than one machine
    /// (`projectGroupsSpanEnvironments`).
    pub(crate) fn projects_span_machines(&self, main: &Main) -> bool {
        let groups = self.project_groups(main);
        let mut servers =
            { groups.iter() }.flat_map(|group| group.members.iter().map(|member| member.server));
        let first = servers.next();
        servers.any(|server| Some(server) != first)
    }

    /// How the cards are arranged, if not as they come. To be read once for the whole list.
    pub(crate) fn own_row_layout(&self) -> Option<Layout> {
        let layout = self.main().map(Main::row_layout)?;
        (!layout.is_default()).then_some(layout)
    }

    /// The place a card takes in the list before it has been measured. `own`: [`Self::own_row_layout`].
    pub(crate) fn card_pitch(&self, own: Option<&Layout>, server: &str, thread: &ThreadRow) -> f32 {
        let Some((layout, screen)) = own.zip(self.server_screen(server)) else {
            return PITCH;
        };
        let marks = screen.row_marks(thread);
        let card = row_layout_view::height(layout, thread, &screen.environment, &marks);
        card + CARD_TOP + (PITCH - CARD - CARD_TOP)
    }
}

pub(crate) fn line_name(line: Line) -> &'static str {
    match line {
        Line::Top => "Top",
        Line::Middle => "Middle",
        Line::Bottom => "Bottom",
        Line::Hidden => "Hidden",
    }
}

/// The editor of the settings' "Sidebar thread rows".
#[derive(Default)]
pub struct Editor {
    open: bool,
    /// The item whose options are shown, by its key.
    picked: Option<String>,
    /// What is dragged: an item's key, or [`NEW_SPACER`].
    carried: Option<String>,
    /// Where it would land: a line, and how many of the line's other items stand before it.
    mark: Option<(Line, usize)>,
    /// What the last move did, for a screen reader.
    said: String,
    /// Whether the samples run on more than one machine, once chosen.
    several: Option<bool>,
    /// Of the mix of sample threads; without one they are the fixed ones.
    seed: Option<u32>,
    /// How wide the card and the samples are drawn, once chosen; without it, as wide as the
    /// thread list. It is not kept: the editor starts with the list's width again.
    width: Option<f32>,
    /// While the samples' edge is dragged: the choice before it, for a drag given up.
    before: Option<Option<f32>>,
}

/// The narrowest and the widest the samples' edge can be taken to (`PREVIEW_MIN_WIDTH`,
/// `PREVIEW_MAX_WIDTH`). A wider thread list is still shown as wide as it is until then.
pub(crate) const SAMPLE_MIN_WIDTH: f32 = 208.0;
pub(crate) const SAMPLE_MAX_WIDTH: f32 = 352.0;

/// The spacer of the shelf, which adds one where it is let go.
pub const NEW_SPACER: &str = "new-spacer";

/// What an item of the editor carries while it is dragged; which one is kept in the editor.
pub(crate) struct RowItem;

impl Main {
    #[must_use]
    pub fn row_editor_open(&self) -> bool {
        self.glance.editor.open
    }

    #[must_use]
    pub fn row_editor_picked(&self) -> Option<&str> {
        self.glance.editor.picked.as_deref()
    }

    pub fn toggle_row_editor(&mut self) {
        self.glance.editor = Editor {
            open: !self.glance.editor.open,
            ..Editor::default()
        };
    }

    #[must_use]
    pub(crate) fn row_editor_carried(&self) -> Option<&str> {
        self.glance.editor.carried.as_deref()
    }

    #[must_use]
    pub(crate) fn row_editor_mark(&self) -> Option<(Line, usize)> {
        self.glance.editor.mark
    }

    #[must_use]
    pub(crate) fn row_editor_said(&self) -> &str {
        &self.glance.editor.said
    }

    /// Whether the samples run on more than one machine: as chosen, else as the projects do.
    #[must_use]
    pub(crate) fn row_samples_several(&self, spans: bool) -> bool {
        self.glance.editor.several.unwrap_or(spans)
    }

    pub(crate) fn set_row_samples_several(&mut self, several: bool) {
        self.glance.editor.several = Some(several);
    }

    #[must_use]
    pub(crate) fn row_samples_seed(&self) -> Option<u32> {
        self.glance.editor.seed
    }

    /// "Randomize": a new mix of sample threads.
    pub(crate) fn shuffle_row_samples(&mut self) {
        let id = self.new_id("rows");
        self.glance.editor.seed = Some(seed_of(&id));
    }

    /// How wide the card and the samples are drawn.
    #[must_use]
    pub(crate) fn row_samples_width(&self) -> f32 {
        let list = self.list_wanted().max(SAMPLE_MIN_WIDTH);
        self.glance.editor.width.unwrap_or(list)
    }

    pub(crate) fn set_row_samples_width(&mut self, width: f32) {
        let width = width.round().clamp(SAMPLE_MIN_WIDTH, SAMPLE_MAX_WIDTH);
        self.glance.editor.width = Some(width);
    }

    /// The samples are as wide as the thread list again.
    pub(crate) fn reset_row_samples_width(&mut self) {
        self.glance.editor.width = None;
    }

    #[must_use]
    pub(crate) fn row_samples_edge_held(&self) -> bool {
        self.glance.editor.before.is_some()
    }

    pub(crate) fn take_row_samples_edge(&mut self) {
        let editor = &mut self.glance.editor;
        editor.before = Some(editor.width);
    }

    /// The edge is let go; a drag that was given up leaves the width as it was before.
    pub(crate) fn leave_row_samples_edge(&mut self, given_up: bool) {
        let editor = &mut self.glance.editor;
        if let Some(before) = editor.before.take()
            && given_up
        {
            editor.width = before;
        }
    }

    pub(crate) fn lift_row_item(&mut self, key: &str) {
        let editor = &mut self.glance.editor;
        editor.carried = Some(key.to_owned());
        editor.picked = None;
        editor.mark = None;
    }

    pub(crate) fn aim_row_item(&mut self, mark: Option<(Line, usize)>) {
        let editor = &mut self.glance.editor;
        if editor.carried.is_some() {
            editor.mark = mark;
        }
    }

    pub(crate) fn end_row_item(&mut self) {
        self.glance.editor.carried = None;
        self.glance.editor.mark = None;
    }

    /// True when there were options to close.
    pub(crate) fn close_row_options(&mut self) -> bool {
        self.glance.editor.picked.take().is_some()
    }

    pub fn pick_row_item(&mut self, key: &str) {
        let picked = &mut self.glance.editor.picked;
        *picked = (picked.as_deref() != Some(key)).then(|| key.to_owned());
    }
}

/// One thing done in the editor.
#[derive(Clone, Debug)]
pub enum Edit {
    Move(String, Line, usize),
    Form(String, Form),
    Spacer(Line, usize),
    Keep(bool),
    Reset,
}

impl App {
    /// Changes the layout and keeps it, with the time of the change.
    pub fn edit_rows(&mut self, edit: &Edit) {
        let now = self.time();
        let Some(main) = self.main_mut() else { return };
        let layout = main.row_layout();
        let next = match edit {
            Edit::Move(key, line, at) => layout.moved(key, *line, *at),
            Edit::Form(key, form) => layout.with_form(key, *form),
            Edit::Spacer(line, at) => layout.with_spacer(*line, *at),
            Edit::Keep(kept) => layout.with_kept(*kept),
            Edit::Reset => Layout::default(),
        };
        // A spacer that was taken away has no options left.
        if let Some(picked) = &main.glance.editor.picked
            && next.find(picked).is_none()
        {
            main.glance.editor.picked = None;
        }
        let set_at = main.device().value(KEPT_AT);
        let set_at = edited_at(set_at.as_str().unwrap_or(""), now);
        main.keep_preference(KEPT, next.stored());
        main.keep_preference(KEPT_AT, set_at.into());
    }

    /// The dragged item was let go at a place of the editor.
    pub(crate) fn drop_row_item(&mut self, line: Line, at: usize) {
        let carried = self.main().and_then(Main::row_editor_carried);
        let Some(key) = carried.map(str::to_owned) else {
            return;
        };
        if let Some(main) = self.main_mut() {
            main.end_row_item();
        }
        if key == NEW_SPACER {
            self.add_row_spacer(line, at);
        } else {
            self.place_row_item(&key, line, at);
        }
    }

    /// Puts an item at a place and says so. The key is what now holds the keyboard: the item, or
    /// for a spacer that was taken away what stands in its place.
    pub(crate) fn place_row_item(&mut self, key: &str, line: Line, at: usize) -> Option<String> {
        let layout = self.main()?.row_layout();
        let (from, index, token) = layout.find(key)?;
        let next = layout.moved(key, line, at);
        if next == layout {
            return None;
        }
        self.edit_rows(&Edit::Move(key.to_owned(), line, at));
        // Saving numbers the spacers by where they stand.
        let saved = self.main()?.row_layout();
        let item = token.item.label();
        let (said, held) = match next.find(key) {
            Some((line, index, _)) => {
                let (name, of) = (line_name(line), saved.line(line).len());
                let said = format!("{item} moved to {name}, position {} of {of}.", index + 1);
                (said, saved.line(line).get(index))
            }
            None => {
                let tokens = saved.line(from);
                let held = tokens.get(index);
                let held = held.or_else(|| tokens.get(index.checked_sub(1)?));
                (format!("Removed {item}."), held)
            }
        };
        let held = held.map(|token| token.key());
        self.main_mut()?.glance.editor.said = said;
        held
    }

    /// A spacer from the shelf, at this place of a card's line.
    pub(crate) fn add_row_spacer(&mut self, line: Line, at: usize) -> Option<String> {
        if line == Line::Hidden {
            return None;
        }
        let index = at.min(self.main()?.row_layout().line(line).len());
        self.edit_rows(&Edit::Spacer(line, index));
        let saved = self.main()?.row_layout();
        let held = saved.line(line).get(index)?.key();
        let (name, of) = (line_name(line), saved.line(line).len());
        let said = format!("Spacer moved to {name}, position {} of {of}.", index + 1);
        self.main_mut()?.glance.editor.said = said;
        Some(held)
    }

    /// The keyboard on an item of the editor (`moveWithKey`): left and right within its line, up
    /// and down to another, Delete to hide. None for a key that is not the editor's; else what
    /// takes the keyboard next.
    pub(crate) fn key_row_item(&mut self, key: &str, pressed: &Key) -> Option<Option<String>> {
        if key == NEW_SPACER {
            let up = *pressed == Key::Up;
            return up.then(|| self.add_row_spacer(Line::Bottom, usize::MAX));
        }
        let layout = self.main()?.row_layout();
        let (line, index, _) = layout.find(key)?;
        let lines = Line::ALL;
        let at = lines.iter().position(|one| *one == line)?;
        let other = |to: usize| {
            lines
                .get(to)
                .map(|to| (*to, index.min(layout.line(*to).len())))
        };
        let target = match pressed {
            Key::Backspace | Key::Delete => Some((Line::Hidden, usize::MAX)),
            Key::Left => index.checked_sub(1).map(|to| (line, to)),
            Key::Right => (index + 1 < layout.line(line).len()).then_some((line, index + 1)),
            Key::Up => at.checked_sub(1).and_then(other),
            Key::Down => other(at + 1),
            _ => return None,
        };
        Some(target.and_then(|(line, at)| self.place_row_item(key, line, at)))
    }

    /// Takes a layout that an agent set on one of the servers since this device's last changed
    /// (`newestAgentSidebarRowLayout`). Each is taken once, so later edits here win.
    pub(crate) fn follow_agent_rows(&mut self) {
        let Some(main) = self.main() else { return };
        let set_at = main.device().value(KEPT_AT);
        let settings = { self.every_screen(main) }
            .map(|(_, screen)| &screen.server_config().value()["settings"]);
        let found = newest_agent(settings, set_at.as_str().unwrap_or(""));
        let Some((layout, at)) = found else { return };
        let layout = Layout::resolve(&layout).stored();
        if let Some(main) = self.main_mut() {
            main.keep_preference(KEPT, layout);
            main.keep_preference(KEPT_AT, Value::String(at));
        }
    }
}
