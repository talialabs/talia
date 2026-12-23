//! Settings › Layout (`LayoutSettings`): where a terminal and the side pane open, what the side
//! pane shows first, where a new tab goes, and the panes the user drew
//! ([`crate::layout_template`]). Kept on this device under one key, as the web app keeps it.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::layout_template::Template;
use crate::preferences::Device;
use crate::tabs::{At, Companion, Destination, Direction, Layout, NewTabAt};

/// Where it is kept.
pub const KEY: &str = "layout";

/// "Shared panel width", a choice of the page Appearance: what stands beside a conversation is as
/// wide in every thread. Off, each thread keeps the width it was given.
pub const SHARED_WIDTH: &str = "sharedPanelWidth";

/// Where ⌘J opens the terminal.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TerminalPlacement {
    #[default]
    AttachedBelow,
    NewTab,
    NewColumn,
}

/// Where the side pane opens: diffs, files, the browser, pull requests.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SidePanePlacement {
    #[default]
    BesideChat,
    NewTab,
    NewColumn,
}

/// The tab the side pane shows first.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum OpensOn {
    #[default]
    LastUsed,
    Diff,
    Files,
    Browser,
    PullRequest,
}

/// Where ⌘T adds a tab.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum NewTabPosition {
    #[default]
    AfterCurrent,
    End,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct LayoutPrefs {
    pub template: Template,
    pub terminal_placement: TerminalPlacement,
    pub side_pane_placement: SidePanePlacement,
    pub side_pane_opens_on: OpensOn,
    pub new_tab_position: NewTabPosition,
    /// [`SHARED_WIDTH`], which is kept by itself.
    #[serde(skip)]
    pub shared_width: bool,
}

/// How a kind of companion is placed, from either of the two settings.
enum Place {
    Attached,
    NewTab,
    NewColumn,
}

impl LayoutPrefs {
    /// What this device has chosen; what cannot be read is as if nothing was.
    #[must_use]
    pub fn of(device: &Device) -> Self {
        let mut kept = Self::deserialize(device.value(KEY)).unwrap_or_default();
        kept.shared_width = device.on(SHARED_WIDTH);
        if kept.template.is_sound() {
            kept
        } else {
            Self {
                template: Template::default(),
                ..kept
            }
        }
    }

    /// As it is kept: nothing where everything is as it would be anyway.
    #[must_use]
    pub fn to_value(&self) -> Value {
        if *self == Self::default() {
            return Value::Null;
        }
        serde_json::to_value(self).unwrap_or_default()
    }

    #[must_use]
    pub fn new_tab_at(&self) -> NewTabAt {
        match self.new_tab_position {
            NewTabPosition::AfterCurrent => NewTabAt::AfterCurrent,
            NewTabPosition::End => NewTabAt::End,
        }
    }

    /// The share the drawn layout gives a companion; none where it places none.
    #[must_use]
    pub fn drawn_share(&self, kind: Companion) -> Option<f64> {
        let (panel, terminal) = self.template.companion_shares();
        match kind {
            Companion::Panel => panel,
            Companion::Terminal => terminal,
        }
    }

    fn place(&self, kind: Companion) -> Place {
        match kind {
            Companion::Terminal => match self.terminal_placement {
                TerminalPlacement::AttachedBelow => Place::Attached,
                TerminalPlacement::NewTab => Place::NewTab,
                TerminalPlacement::NewColumn => Place::NewColumn,
            },
            Companion::Panel => match self.side_pane_placement {
                SidePanePlacement::BesideChat => Place::Attached,
                SidePanePlacement::NewTab => Place::NewTab,
                SidePanePlacement::NewColumn => Place::NewColumn,
            },
        }
    }

    /// Whether it gets a pane of its own below or beside its chat, which is then given its share.
    #[must_use]
    pub fn is_attached(&self, kind: Companion) -> bool {
        matches!(self.place(kind), Place::Attached)
    }

    /// Where a thread's first companion of a kind goes, with its chat at `chat`
    /// (`layoutSurfaceDestination`).
    #[must_use]
    pub fn destination(&self, layout: &Layout, chat: At, kind: Companion) -> Destination {
        let pane = layout.pane_at(chat);
        let workspace = &layout.workspaces[chat.workspace];
        match self.place(kind) {
            Place::NewTab => Destination::Pane {
                pane: pane.id.clone(),
                index: Some(match self.new_tab_position {
                    NewTabPosition::End => pane.tabs.len(),
                    NewTabPosition::AfterCurrent => chat.tab + 1,
                }),
            },
            Place::NewColumn => Destination::Column {
                workspace: workspace.id.clone(),
                index: match kind {
                    Companion::Terminal => chat.column + 1,
                    Companion::Panel => workspace.columns.len(),
                },
            },
            Place::Attached => Destination::split(
                &pane.id,
                match kind {
                    Companion::Terminal => Direction::Down,
                    Companion::Panel => Direction::Right,
                },
            ),
        }
    }

    /// Whether the tab at `tab` is where [`Self::destination`] would put it (`atDestination`).
    #[must_use]
    pub fn holds(&self, layout: &Layout, tab: At, chat: At, kind: Companion) -> bool {
        if tab.workspace != chat.workspace {
            return false;
        }
        let same_column = tab.column == chat.column;
        match self.place(kind) {
            Place::NewTab => same_column && tab.pane == chat.pane,
            Place::NewColumn => match kind {
                Companion::Terminal => tab.column == chat.column + 1,
                Companion::Panel => {
                    let columns = layout.workspaces[chat.workspace].columns.len();
                    !same_column && tab.column + 1 == columns
                }
            },
            Place::Attached => match kind {
                Companion::Terminal => same_column && tab.pane == chat.pane + 1,
                Companion::Panel => tab.column == chat.column + 1,
            },
        }
    }
}
