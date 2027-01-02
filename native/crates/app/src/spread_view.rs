//! "Run on": the machine of a new thread, in its strip, and "Load balancing" in the settings of
//! linked machines (`BranchToolbar.tsx`, `LoadBalancingSettings.tsx`).

use rune::{El, Key, KeyEvent, Tx, el, icon, row, text};
use rune_kit::{Select, SelectOption};
use talia_native_client::spread::PREFERENCES;

use crate::app::spread::{Choice, Facts};
use crate::app::threads::Menu;
use crate::app::{App, Main, pins};
use crate::look::{Look, SMALL, TINY_MEDIUM};
use crate::pin_view::pin;
use crate::pull_sharing_view::{Head, environment_row, folded, note};
use crate::starts_view::{dim, heading, line, mark_of, words};
use crate::{composer, glance_view, icons, pane_view, settings_page};

const NOTE: &str = "New threads in shared projects start on the machine with the most free CPU and \
                    memory, weighted by each machine's preference.";

/// The machine in the strip: a button where the project is on more than one, else its name, as
/// soon as another machine is known.
pub(crate) fn chip(app: &App, look: &Look, main: &Main) -> Option<El> {
    let facts = app.spread_facts()?;
    if facts.machines.len() < 2 {
        let (name, connected) = app.only_machine(main)?;
        return Some(only(look, name, connected));
    }
    let label = facts.label();
    let offline = { facts.machines.iter() }.any(|one| one.current && !one.connected);
    let said = if offline && !facts.auto {
        format!("Run on: {label} (offline)")
    } else {
        format!("Run on: {label}")
    };
    Some(pane_view::opens(
        main,
        mark_of(Menu::Machine),
        row()
            .key("run-on")
            .role("button")
            .focusable(true)
            .label(said)
            .expanded(main.draft_menu() == Some(Menu::Machine))
            .h(22.0)
            .px(5.0)
            .gap(5.0)
            .radius(6.0)
            .items_center()
            .hover_fill(look.hover)
            .child(match main.drawn_machine() {
                Some(kind) => icon(glance_view::machine_sign(kind), 13.0).color(look.muted),
                None => el().size(13.0, 13.0),
            })
            .child(text(label).font(TINY_MEDIUM).color(if offline {
                look.waiting
            } else {
                look.muted
            }))
            .child(icon(&icons::CHEVRON_DOWN, 11.0).color(look.muted))
            .on_press(|app: &mut App, tx: &mut Tx| open(app, tx, false)),
    ))
}

/// Opens the list, from the strip or from the details card.
pub(crate) fn open(app: &mut App, tx: &mut Tx, card: bool) {
    if let Some(main) = app.main_mut() {
        main.open_machine_menu();
        main.starts.on_card = card;
    }
    focus(app, tx, false);
    app.spread_tick(tx);
}

/// The widest a machine's name may be where it is only said. It does not give way to a long branch
/// in a narrow pane: the branch does.
const NAME: f32 = 160.0;

/// The one machine a new thread can start on: there is nothing to choose.
pub(crate) fn only(look: &Look, name: String, connected: bool) -> El {
    let (said, ink) = if connected {
        (format!("Run on: {name}"), look.muted)
    } else {
        (format!("Run on: {name} (offline)"), look.waiting)
    };
    row()
        .key("run-on-only")
        .label(said.clone())
        .help(said)
        .h(22.0)
        .px(5.0)
        .items_center()
        .max_w(NAME)
        .child(text(name).font(TINY_MEDIUM).color(ink).truncate())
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
    // The list stands with the conversation, also when what is beside that has the keyboard.
    main.with_pane(main.talk_pane(), |main| {
        pane_view::focus_now(main, tx, &format!("run-on:{chosen}"), ring);
    });
}

/// The list of the button: the machines, then "Auto balance".
pub(crate) fn menu(app: &App, look: &Look, main: &Main, frame: El) -> El {
    let Some(facts) = app.spread_facts() else {
        return frame;
    };
    let shown = main.threads.menu == Some(Menu::Machine);
    let mut list = frame.child(heading(look, "run-on-head".into(), "Run on"));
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
        list = list.child(machine(app, look, main, one, chosen, pinned[at]));
    }
    if facts.offered {
        list = list.child(automatic(look, main, &facts));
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

fn machine(app: &App, look: &Look, main: &Main, one: &Choice, chosen: bool, pinned: bool) -> El {
    let kind = app.server_screen(&one.environment);
    let kind = kind.map(Main::drawn_machine);
    let status = if one.connected { "Online" } else { "Offline" };
    let environment = one.environment.clone();
    line(
        look,
        main,
        format!("run-on:{}", one.environment),
        format!("{}, {status}", one.label),
        Some(chosen),
    )
    .children(kind.map(|kind| glance_view::machine(look, kind)))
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

fn automatic(look: &Look, main: &Main, facts: &Facts) -> El {
    let label = if facts.auto {
        facts.label()
    } else {
        "Auto balance".to_owned()
    };
    line(
        look,
        main,
        "run-on:auto".into(),
        format!("{label}, Least busy machine"),
        Some(facts.auto),
    )
    // The machine's name gives way, and neither what is said of it nor the tick.
    .child(text(label).font(TINY_MEDIUM).color(look.text).truncate())
    .child(dim(look, "Least busy machine"))
    .child(el().grow(1.0))
    .children(
        facts
            .auto
            .then(|| icon(&icons::CHECK, 14.0).color(look.text)),
    )
    .on_press(|app: &mut App, tx: &mut Tx| app.choose_auto_machine(tx))
}

/// "Load balancing": on or off, and what each machine is preferred by, folded until looked at.
/// None with one machine.
pub(crate) fn settings(app: &App, look: &Look, layer: &mut Vec<El>) -> Option<El> {
    let mut machines = app.balanced_machines();
    if machines.len() < 2 {
        return None;
    }
    if let Some(main) = app.main() {
        machines.sort_by_key(|one| !main.machine_pinned(&one.0));
    }
    let chosen = app.balancing();
    let on = chosen.enabled;
    let switch = settings_page::switch(look, on)
        .key("balancing-switch")
        .label("Automatically balance load")
        .on_press(move |app: &mut App, tx: &mut Tx| {
            app.set_balancing(!on);
            app.spread_tick(tx);
        });
    let open = app.spread.unfolded;
    let mut rows = Vec::new();
    if open {
        rows.push(note(look, "balancing-note", NOTE));
        for (environment, label) in machines {
            let weight = chosen.preference(&environment);
            let at = PREFERENCES.iter().position(|one| one.1 == weight);
            let shown = at.and_then(|at| PREFERENCES.get(at)).map(|one| one.0);
            // Off, the preference is shown and cannot be changed, as on the web.
            let control = if on {
                preference(app, look, layer, &environment, &label, shown)
            } else {
                text(shown.unwrap_or_default())
                    .font(SMALL)
                    .color(look.muted)
            };
            let key = format!("balancing:{environment}");
            let origin = app.machine_origin(&environment);
            rows.push(environment_row(look, key, label, origin, control));
        }
    }
    let head = Head {
        key: "balancing",
        title: "Load balancing",
        summary: vec![if on { "On" } else { "Off" }.to_owned()],
        control: Some(switch),
        open,
    };
    let toggle = |app: &mut App| {
        app.spread.unfolded = !app.spread.unfolded;
        app.spread.choosing = None;
    };
    Some(folded(look, head, toggle, rows))
}

/// The list of what a machine can be preferred by.
fn preference(
    app: &App,
    look: &Look,
    layer: &mut Vec<El>,
    environment: &str,
    label: &str,
    shown: Option<&'static str>,
) -> El {
    let options: Vec<SelectOption> = PREFERENCES
        .iter()
        .map(|one| SelectOption::new(one.0, one.0))
        .collect();
    let toggled = environment.to_owned();
    let set = environment.to_owned();
    let select = Select::options(format!("balancing-preference:{environment}"), options)
        .label(format!("{label} load preference"))
        .current(shown)
        .current_label(shown)
        .open(app.spread.choosing.as_deref() == Some(environment))
        .on_toggle(move |app: &mut App| {
            let open = app.spread.choosing.as_deref() == Some(toggled.as_str());
            app.spread.choosing = (!open).then(|| toggled.clone());
        })
        .on_close(|app: &mut App| app.spread.choosing = None)
        .on_choose(move |app: &mut App, value, tx| {
            app.spread.choosing = None;
            if let Some((_, weight)) = PREFERENCES.iter().find(|one| one.0 == value) {
                app.set_load_preference(&set, *weight);
                app.spread_tick(tx);
            }
        })
        .build(&look.kit, layer);
    settings_page::outlined(look, select)
}
