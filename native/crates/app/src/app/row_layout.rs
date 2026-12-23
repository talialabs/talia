//! How a thread's row is arranged: what is read for drawing it, and what the settings' editor
//! changes. The choice is this device's, as the web app keeps it in the browser.

use serde_json::Value;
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
    /// The place a card takes in the list before it has been measured.
    pub(crate) fn card_pitch(&self, server: &str, thread: &ThreadRow) -> f32 {
        let layout = self.main().map(Main::row_layout).unwrap_or_default();
        let Some(screen) = self.server_screen(server).filter(|_| !layout.is_default()) else {
            return PITCH;
        };
        let marks = screen.row_marks(thread);
        let card = row_layout_view::height(&layout, thread, &screen.environment, &marks);
        card + CARD_TOP + (PITCH - CARD - CARD_TOP)
    }
}

/// The editor of the settings' "Sidebar thread rows".
#[derive(Default)]
pub struct Editor {
    open: bool,
    /// The item whose options are shown, by its key.
    picked: Option<String>,
}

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
        self.glance.editor.open = !self.glance.editor.open;
        self.glance.editor.picked = None;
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
    Spacer(Line),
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
            Edit::Spacer(line) => layout.with_spacer(*line, usize::MAX),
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
