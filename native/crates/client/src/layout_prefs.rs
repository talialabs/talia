//! Settings › Layout (`LayoutSettings`): where a terminal and the side pane open, what the side
//! pane shows first, where a new tab goes, and the panes the user drew
//! ([`crate::layout_template`]). Kept on this device under one key, as the web app keeps it.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::layout_template::Template;
use crate::preferences::Device;
use crate::tabs::{Companion, NewTabAt};

/// Where it is kept.
pub const KEY: &str = "layout";

/// "Shared panel width", a choice of the page Appearance: what stands beside a conversation is as
/// wide in every thread. Off, each thread keeps the width it was given.
pub const SHARED_WIDTH: &str = "sharedPanelWidth";

/// Where ⌘J opens the terminal. `NewColumn` is the side panel.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TerminalPlacement {
    #[default]
    AttachedBelow,
    NewTab,
    NewColumn,
}

/// Where diffs, files, the browser and pull requests open. `NewColumn`, which the web app has,
/// is the same as beside the chat: there is one side panel.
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
}
