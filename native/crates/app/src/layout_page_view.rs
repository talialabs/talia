//! Settings › Layout (`LayoutSettings.tsx`): how panes open. "When it doesn't fit" and the
//! three-finger swipe belong to scrolling workspaces, which this app does not have, and are not
//! drawn, as in the web app with that experiment off.

use rune::{El, col};
use rune_kit::{Select, SelectOption};
use talia_native_client::layout_prefs::{
    LayoutPrefs, NewTabPosition, OpensOn, SidePanePlacement, TerminalPlacement,
};

use crate::app::App;
use crate::app::Main;
use crate::app::settings::Choice;
use crate::layout_editor_view;
use crate::look::Look;
use crate::palette_view::keys_of;
use crate::preferences_view::marked;
use crate::settings_page::{group, outlined, reset, setting};
use talia_native_parts::values;

/// One select of "Behavior": its choices by name, which is chosen, and what a choice writes.
struct Behavior<T: 'static> {
    id: &'static str,
    title: &'static str,
    about: String,
    choices: &'static [(T, &'static str)],
    read: fn(&LayoutPrefs) -> T,
    write: fn(&mut LayoutPrefs, T),
}

impl<T: Copy + PartialEq + Default> Behavior<T> {
    fn row(self, look: &Look, main: &Main, layer: &mut Vec<El>) -> El {
        let current = (self.read)(&main.layout_prefs());
        let (read, write, choices) = (self.read, self.write, self.choices);
        let back = (current != T::default()).then(|| {
            let name = format!("Reset {} to default", self.title);
            let key = format!("reset-{}", self.id);
            reset(look, &key, &name, move |main| {
                main.change_layout(|prefs| write(prefs, T::default()));
            })
        });
        let options: Vec<SelectOption> = { choices.iter().enumerate() }
            .map(|(at, choice)| SelectOption::new(at.to_string(), choice.1))
            .collect();
        let chosen = { choices.iter() }
            .position(|choice| choice.0 == read(&main.layout_prefs()))
            .map(|at| at.to_string());
        let choice = Choice::Setting(self.id);
        let select = Select::options(format!("set-{}", self.id), options)
            .label(self.title)
            .current(chosen.as_deref())
            .open(main.choosing() == Some(choice))
            .on_toggle(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.toggle_choice(choice);
                }
            })
            .on_close(|app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.close_choice();
                }
            })
            .on_choose(move |app: &mut App, id, _| {
                let Some(main) = app.main_mut() else { return };
                main.close_choice();
                let chosen = id.parse::<usize>().ok().and_then(|at| choices.get(at));
                if let Some((value, _)) = chosen {
                    main.change_layout(|prefs| write(prefs, *value));
                }
            })
            .build(&look.kit, layer);
        let row = setting(
            look,
            self.title,
            &self.about,
            back,
            vec![outlined(look, select)],
        );
        marked(look, main, self.id, row)
    }
}

pub(crate) fn page(look: &Look, main: &Main, layer: &mut Vec<El>) -> El {
    col()
        .key("settings-layout")
        .gap(values::GROUP_APART)
        .child(layout_editor_view::editor(look, main, layer))
        .child(behavior(look, main, layer))
}

fn behavior(look: &Look, main: &Main, layer: &mut Vec<El>) -> El {
    let keys = |command: &str| keys_of(main, command);
    let said = |command: &str, with: &str, without: &str| {
        keys(command).map_or_else(|| without.to_owned(), |keys| with.replace("{}", &keys))
    };
    let terminal = Behavior {
        id: "layout-terminal-placement",
        title: "Terminal",
        about: said(
            "terminal.toggle",
            "Where {} opens it.",
            "Where the terminal shortcut opens it.",
        ),
        choices: &[
            (TerminalPlacement::AttachedBelow, "Below the chat"),
            (TerminalPlacement::NewTab, "In a new tab"),
            (TerminalPlacement::NewColumn, "In the side panel"),
        ],
        read: |prefs| prefs.terminal_placement,
        write: |prefs, value| prefs.terminal_placement = value,
    };
    let pane = Behavior {
        id: "layout-side-pane-placement",
        title: "Side panel",
        about: said(
            "rightPanel.toggle",
            "Where {} opens diffs, files, the browser and PRs.",
            "Where the side pane shortcut opens diffs, files, the browser and PRs.",
        ),
        choices: &[
            (SidePanePlacement::BesideChat, "In the side panel"),
            (SidePanePlacement::NewTab, "In a new tab"),
        ],
        read: |prefs| match prefs.side_pane_placement {
            // There is one side panel.
            SidePanePlacement::NewColumn => SidePanePlacement::BesideChat,
            other => other,
        },
        write: |prefs, value| prefs.side_pane_placement = value,
    };
    let opens = Behavior {
        id: "layout-side-pane-opens-on",
        title: "Side pane opens on",
        about: said(
            "rightPanel.toggle",
            "The tab {} shows first.",
            "The tab the side pane shows first.",
        ),
        choices: &[
            (OpensOn::LastUsed, "Last used"),
            (OpensOn::Diff, "Diff"),
            (OpensOn::Files, "Files"),
            (OpensOn::Browser, "Browser"),
            (OpensOn::PullRequest, "Pull request"),
        ],
        read: |prefs| prefs.side_pane_opens_on,
        write: |prefs, value| prefs.side_pane_opens_on = value,
    };
    let tabs = Behavior {
        id: "layout-new-tab-position",
        title: "New tabs",
        about: said(
            "tab.new",
            "Where {} adds a tab.",
            "Where a new tab adds a tab.",
        ),
        choices: &[
            (NewTabPosition::AfterCurrent, "After the current tab"),
            (NewTabPosition::End, "At the end"),
        ],
        read: |prefs| prefs.new_tab_position,
        write: |prefs, value| prefs.new_tab_position = value,
    };
    let rows = vec![
        terminal.row(look, main, layer),
        pane.row(look, main, layer),
        opens.row(look, main, layer),
        tabs.row(look, main, layer),
    ];
    group(look, "Behavior", rows)
        .build(look.paint())
        .key("section-Behavior")
}
