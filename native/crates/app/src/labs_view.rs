//! The Labs page (`LabsSettingsPanel.tsx`): the warning once on a device, then the switches of
//! the unfinished features. Only switches that do something in this app are listed.

use rune::{El, col, icon, row, text};
use rune_kit::{Button, ButtonVariant};
use serde_json::json;
use talia_native_client::preferences;

use crate::app::settings::Page;
use crate::app::{App, Main};
use crate::icons;
use crate::look::{Look, SMALL, TITLE};
use crate::preferences_view::marked;
use crate::settings_page::{card, heading, setting, switch};

/// This device has read what Labs is (`labsWarningAccepted`).
const ACCEPTED: &str = "labsWarningAccepted";

/// A row's id in the settings search, the server's key, and what it says.
const ROWS: [(&str, &str, &str); 3] = [
    (
        "thread-groups",
        "threadGroupsEnabled",
        "In the sidebar, choose Add to group… or Move to group… (under Organize if shown). Forks \
         and agent-started threads join automatically. Subagents stay separate.",
    ),
    (
        "workflows-beta",
        "workflowsEnabled",
        "Run multi-step workflows from files in the workflows folder of this server's talia home. \
         Open them from the command palette. While off, nothing in that folder runs; runs wait \
         until it is on again.",
    ),
    (
        "mcp-gateway-beta",
        "mcpGatewayEnabled",
        "Agents reach HTTP MCP servers through talia, which signs them in and keeps the sign-in \
         out of the agent's config. Servers signed in elsewhere sign in again here. Open threads \
         switch over when their agent restarts.",
    ),
];

pub(crate) fn page(look: &Look, main: &Main) -> El {
    let body = col().key("settings-labs").gap(16.0);
    if !main.device().on(ACCEPTED) {
        return body.child(warning(look));
    }
    let rows = ROWS.iter().map(|&(id, key, about)| {
        let on = main.value_of(key).is_some_and(|value| value == true);
        let title = preferences::item(id).map_or(id, |item| item.title.as_str());
        let control = switch(look, on)
            .key(format!("set-{id}"))
            .label(title)
            .on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.change_scoped(key, json!(!on));
                }
            });
        marked(
            look,
            main,
            id,
            setting(look, title, about, None, vec![control]),
        )
    });
    let mut rows: Vec<El> = rows.collect();
    rows.insert(1, tint(look, main));
    body.child(
        col()
            .key("section-Beta")
            .gap(10.0)
            .child(heading(look, "Beta"))
            .child(card(look, rows)),
    )
}

/// "Group color background", a choice of this device.
fn tint(look: &Look, main: &Main) -> El {
    let (id, key) = ("thread-group-tint", "sidebarThreadGroupTint");
    let on = main.device().on(key);
    let title = preferences::item(id).map_or(id, |item| item.title.as_str());
    let control = switch(look, on)
        .key(format!("set-{id}"))
        .label(title)
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.keep_preference(key, json!(!on));
            }
        });
    let about = "Tint a thread group and its threads with the group's icon color.";
    marked(
        look,
        main,
        id,
        setting(look, title, about, None, vec![control]),
    )
}

fn warning(look: &Look) -> El {
    let button = |key: &str, label: &str, variant, press: fn(&mut App)| {
        Button::new(label)
            .variant(variant)
            .on_press(press)
            .build(&look.kit)
            .key(key.to_owned())
            .press_on_return()
    };
    let said = |words: &str| {
        text(words.to_owned())
            .font(SMALL.lh(18.0))
            .color(look.muted)
            .wrap()
    };
    let back = button("labs-back", "Go back", ButtonVariant::Neutral, |app| {
        if let Some(main) = app.main_mut() {
            main.open_settings(Page::General);
        }
    });
    let accept = button(
        "labs-accept",
        "I understand",
        ButtonVariant::Submit,
        |app| {
            if let Some(main) = app.main_mut() {
                main.keep_preference(ACCEPTED, json!(true));
            }
        },
    );
    col()
        .key("labs-warning")
        .role("dialog")
        .label("Labs features are not stable")
        .gap(12.0)
        .padding(24.0)
        .radius(12.0)
        .border(1.0, look.line)
        .fill(look.raised)
        .child(icon(&icons::FLASK, 24.0).color(look.muted))
        .child(
            text("Labs features are not stable")
                .font(TITLE)
                .color(look.text),
        )
        .child(said(
            "Everything in Labs is still being built. Features here can change, break, or go away \
             in any update, and some act on your threads and machines.",
        ))
        .child(said(
            "Turn on only what you want to try. You can turn any of them off here later.",
        ))
        .child(
            row()
                .gap(8.0)
                .pt(6.0)
                .justify_end()
                .child(back)
                .child(accept.autofocus()),
        )
}
