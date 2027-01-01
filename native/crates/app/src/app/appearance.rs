//! Fonts, sizes, themes, contrast, the width of the conversation: the state, and what changes it.
//! What was chosen is kept with the other settings of this device; what it comes to is put into
//! the [`Look`](crate::look::Look), which is made anew.

use rune::{Curve, Easing, Tx};
use serde_json::Value;
use talia_native_client::appearance::{self, Face, kept};
use talia_native_client::preferences::HIDE_WINDOW_CONTROLS;

use super::issues::IssueViews;
use super::pulls::PullViews;
use super::settings::Page;
use super::{App, Main};

mod server_themes;
mod theme_search;
mod themes;

pub use theme_search::Search;
pub(crate) use themes::own_look;
pub use themes::{Adding, Answer, Editor, GROUPS, Imports, SIMPLE};

/// A list of the page that can be open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Open {
    Width,
    PreviewWidth,
    Family(Face),
    Size(Face),
    /// The menu of the card "Light".
    LightChrome,
    /// What the thread details card shows.
    ThreadDetails,
}

#[derive(Default)]
pub struct State {
    open: Option<Open>,
    /// "Advanced" of Typography is unfolded.
    advanced: bool,
    pub imports: Imports,
    /// The little window that shows the panel animations has its panels shut.
    pub(super) motion_shut: bool,
    /// The own look's card was turned to the classic colours.
    pub(super) classic: bool,
    /// The cards of themes' packages.
    pub(super) packages: super::theme_previews::Packages,
    /// What the server last published, as it is kept; none until it says.
    server_themes: Option<Value>,
    /// "Restore device defaults" was pressed and is asked about.
    pub(super) restore: Option<super::restore::Asked>,
}

impl Main {
    #[must_use]
    pub(crate) fn motion_preview_shut(&self) -> bool {
        self.appearance.motion_shut
    }

    /// The change being made opens or closes a panel: it moves for as long as "Panel animations"
    /// says, and not at all at zero. Where the system asks for less movement Rune keeps it still.
    pub(crate) fn move_panels(&self, tx: &mut Tx) {
        match appearance::panel_animation(self.device()) {
            0 => tx.instant(),
            ms => tx.motion_curve(Curve::tween(f32::from(ms) / 1000.0, Easing::EASE_OUT)),
        }
    }

    /// The same for the panes. At zero they are drawn at once whichever way led to them, with the
    /// tabs over them ([`PageTurns`]). Where no pane comes, goes or moves, the tabs still do.
    ///
    /// [`PageTurns`]: super::page_turns::PageTurns
    pub(crate) fn move_panes(&self, tx: &mut Tx) {
        if !self.panels_stand() {
            self.move_panels(tx);
        }
    }

    /// Whether panels open and close at once.
    pub(crate) fn panels_stand(&self) -> bool {
        appearance::panel_animation(self.device()) == 0
    }

    #[must_use]
    pub fn theme_imports(&self) -> &Imports {
        &self.appearance.imports
    }

    /// Asks before a theme is removed; none takes the question back.
    pub fn ask_to_remove_theme(&mut self, id: Option<&str>) {
        self.appearance.imports.removing = id.map(str::to_owned);
    }

    /// A question about a theme or a saved view that is no longer drawn, because its page went from
    /// under it, is not there to be answered later. True when one was taken away.
    pub(crate) fn drop_unseen_questions(&mut self) -> bool {
        let theme = self.settings_page() != Some(Page::Appearance) && {
            let one = self.appearance.imports.removing.take().is_some();
            one | self.appearance.packages.leaving.take().is_some()
        };
        let issues = self.drop_unseen_view::<IssueViews>();
        let pulls = self.drop_unseen_view::<PullViews>();
        theme || issues || pulls
    }

    #[must_use]
    pub fn appearance_open(&self) -> Option<Open> {
        self.appearance.open
    }

    pub fn toggle_appearance_list(&mut self, list: Open) {
        self.appearance.open = (self.appearance.open != Some(list)).then_some(list);
    }

    pub fn close_appearance_list(&mut self) {
        self.appearance.open = None;
    }

    #[must_use]
    pub fn typography_unfolded(&self) -> bool {
        self.appearance.advanced
    }

    pub fn unfold_typography(&mut self) {
        self.appearance.advanced = !self.appearance.advanced;
    }
}

impl App {
    /// A press on the little window of "Panel animations" shuts its panels or opens them.
    pub(crate) fn replay_panel_animation(&mut self, tx: &mut Tx) {
        if let Some(main) = self.main_mut() {
            main.appearance.motion_shut = !main.appearance.motion_shut;
            main.move_panels(tx);
        }
    }

    /// Chooses how the app looks: `key` is the web app's client setting. Null takes it back.
    pub fn set_look(&mut self, key: &str, value: Value) {
        self.set_looks([(key, value)]);
    }

    /// Several choices that are one, as a font's reset is its family and its size.
    pub fn set_looks<'a>(&mut self, chosen: impl IntoIterator<Item = (&'a str, Value)>) {
        let Some(main) = self.main_mut() else {
            return;
        };
        for (key, value) in chosen {
            main.keep_preference(key, kept(key, value));
        }
        main.close_appearance_list();
        let device = main.device().clone();
        self.restyle(&device);
    }
}

impl Main {
    /// Whether the window's own buttons are put away: the sidebar is collapsed, and the setting
    /// says they go with it.
    #[must_use]
    pub fn window_controls_hidden(&self) -> bool {
        self.sidebar_hidden && self.device().on(HIDE_WINDOW_CONTROLS)
    }
}
