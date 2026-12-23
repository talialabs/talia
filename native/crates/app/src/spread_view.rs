//! "Run on": the machine of a new thread, in its strip, and "Load balancing" in the settings of
//! linked machines (`BranchToolbar.tsx`, `LoadBalancingSettings.tsx`).

use rune::{El, Key, KeyEvent, Tx, col, el, icon, row, text};
use rune_kit::{Button, ButtonVariant, SegmentedControl};
use talia_native_client::spread::PREFERENCES;

use crate::app::spread::{Choice, Facts};
use crate::app::threads::Menu;
use crate::app::{App, Main, pins};
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY, TINY_MEDIUM};
use crate::pin_view::pin;
use crate::starts_view::{dim, frame, heading, line, words};
use crate::{composer, icons, pane_view};

const NOTE: &str = "New threads in shared projects start on the machine with the most free CPU and \
                    memory, weighted by each machine's preference.";

/// The button of the strip, where the project is on more than one machine.
pub(crate) fn chip(app: &App, look: &Look, main: &Main) -> Option<El> {
    let facts = app.spread_facts()?;
    if facts.machines.len() < 2 {
        return None;
    }
    let label = facts.label();
    let offline = { facts.machines.iter() }.any(|one| one.current && !one.connected);
    let said = if offline && !facts.auto {
        format!("Run on: {label} (offline)")
    } else {
        format!("Run on: {label}")
    };
    Some(
        row()
            .key("run-on")
            .role("button")
            .focusable(true)
            .label(said)
            .expanded(main.threads.menu == Some(Menu::Machine))
            .h(22.0)
            .px(5.0)
            .gap(5.0)
            .radius(6.0)
            .items_center()
            .hover_fill(look.hover)
            .child(text(label).font(TINY_MEDIUM).color(if offline {
                look.waiting
            } else {
                look.muted
            }))
            .child(icon(&icons::CHEVRON_DOWN, 11.0).color(look.muted))
            .on_press(|app: &mut App, tx: &mut Tx| {
                if let Some(main) = app.main_mut() {
                    main.open_machine_menu();
                }
                focus(app, tx, false);
                app.spread_tick(tx);
            }),
    )
}

/// Gives the keyboard to the chosen line of the open list of machines.
pub(crate) fn focus(app: &App, tx: &mut Tx, ring: bool) {
    let Some(main) = app.main() else {
        return;
    };
    if main.threads.menu != Some(Menu::Machine) {
        return;
    }
    let Some(facts) = app.spread_facts() else {
        return;
    };
    let current = facts.machines.iter().find(|one| one.current);
    let chosen = match current {
        Some(one) if !facts.auto => one.environment.as_str(),
        _ => "auto",
    };
    pane_view::focus_now(main, tx, &format!("run-on:{chosen}"), ring);
}

/// The list of the button: the machines, then "Auto balance".
pub(crate) fn menu(app: &App, look: &Look, main: &Main) -> El {
    let Some(facts) = app.spread_facts() else {
        return el().key("draft-menu");
    };
    let shown = main.threads.menu == Some(Menu::Machine);
    let mut list = frame(look, "Run on").child(heading(look, "run-on-head".into(), "Run on"));
    let mut machines: Vec<&Choice> = facts.machines.iter().collect();
    let held = main.run_on_pins();
    machines.sort_by_key(|one| !held.contains(&one.environment));
    let pinned: Vec<bool> = { machines.iter() }
        .map(|one| main.machine_pinned(&one.environment))
        .collect();
    for (at, one) in machines.into_iter().enumerate() {
        if pins::boundary(pinned.iter().copied(), at) {
            list = list.child(divider(look).key("run-on-pinned"));
        }
        let chosen = !facts.auto && one.current;
        list = list.child(machine(look, one, chosen, pinned[at]));
    }
    if facts.offered {
        list = list.child(automatic(look, &facts));
    }
    list.focus_group()
        .on_key_preview(move |app: &mut App, event: &KeyEvent, tx: &mut Tx| {
            let escape = shown && event.key == Key::Escape;
            if escape && let Some(main) = app.main_mut() {
                main.threads.menu = None;
                composer::focus(main, tx);
            }
            escape
        })
}

fn divider(look: &Look) -> El {
    el().h(1.0)
        .mx(6.0)
        .my(3.0)
        .fill(look.line)
        .role("separator")
}

fn machine(look: &Look, one: &Choice, chosen: bool, pinned: bool) -> El {
    let status = if one.connected { "Online" } else { "Offline" };
    let environment = one.environment.clone();
    line(
        look,
        format!("run-on:{}", one.environment),
        format!("{}, {status}", one.label),
        Some(chosen),
    )
    .child(words(look, &one.label))
    .child(dim(look, status))
    // The arrows go from machine to machine.
    .child(
        pin(
            look,
            format!("run-on-pin:{}", one.environment),
            &one.environment,
            &one.label,
            pinned,
        )
        .focus_group_item(false),
    )
    .children(chosen.then(|| icon(&icons::CHECK, 14.0).color(look.text)))
    .on_press(move |app: &mut App, tx: &mut Tx| app.choose_machine(&environment, tx))
}

fn automatic(look: &Look, facts: &Facts) -> El {
    let label = if facts.auto {
        facts.label()
    } else {
        "Auto balance".to_owned()
    };
    line(
        look,
        "run-on:auto".into(),
        format!("{label}, Least busy machine"),
        Some(facts.auto),
    )
    .child(text(label).font(TINY_MEDIUM).color(look.text))
    .child(
        row()
            .grow(1.0)
            .min_w(0.0)
            .child(dim(look, "Least busy machine")),
    )
    .children(
        facts
            .auto
            .then(|| icon(&icons::CHECK, 14.0).color(look.text)),
    )
    .on_press(|app: &mut App, tx: &mut Tx| app.choose_auto_machine(tx))
}

/// "Load balancing": on or off, and what each machine is preferred by. None with one machine.
pub(crate) fn settings(app: &App, look: &Look) -> Option<El> {
    let mut machines = app.balanced_machines();
    if machines.len() < 2 {
        return None;
    }
    if let Some(main) = app.main() {
        machines.sort_by_key(|one| !main.machine_pinned(&one.0));
    }
    let chosen = app.balancing();
    let on = chosen.enabled;
    let switch = Button::new(if on { "On" } else { "Off" })
        .variant(if on {
            ButtonVariant::Contrast
        } else {
            ButtonVariant::Neutral
        })
        .on_press(move |app: &mut App, tx: &mut Tx| {
            app.set_balancing(!on);
            app.spread_tick(tx);
        })
        .build(&look.kit)
        .key("balancing-switch")
        .label("Automatically balance load")
        .role("switch")
        .checked(on);
    let head = row()
        .key("balancing-head")
        .gap(8.0)
        .items_center()
        .child(text("Load balancing").font(SMALL_MEDIUM).color(look.text))
        .child(el().grow(1.0))
        .child(switch);
    let names: Vec<&str> = PREFERENCES.iter().map(|one| one.0).collect();
    let rows = machines.into_iter().map(|(environment, label)| {
        let weight = chosen.preference(&environment);
        let at = PREFERENCES.iter().position(|one| one.1 == weight);
        let id = environment.clone();
        let preference = SegmentedControl::new(&names, at)
            .on_pick(move |app: &mut App, at, tx: &mut Tx| {
                if let Some((_, weight)) = PREFERENCES.get(at) {
                    app.set_load_preference(&id, *weight);
                    app.spread_tick(tx);
                }
            })
            .build(&look.kit)
            .key(format!("balancing-preference:{environment}"))
            .label(format!("{label} load preference"));
        row()
            .key(format!("balancing:{environment}"))
            .gap(8.0)
            .items_center()
            .child(text(label).font(SMALL).color(look.text))
            .child(el().grow(1.0))
            .child(preference)
    });
    Some(
        col()
            .key("balancing")
            .gap(8.0)
            .pt(12.0)
            .child(head)
            .child(text(NOTE).font(TINY).color(look.muted).wrap())
            .children(
                on.then(|| crate::settings_page::card(look, rows.collect()).key("balancing-list")),
            ),
    )
}
