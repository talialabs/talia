//! "Pull request sharing" on the page of machines: which of them may lend each other their
//! access to a code host. Folded until looked at; every machine is "Off" at first.

use rune::{El, col, el, icon, row, text};
use rune_kit::{Select, SelectOption};
use talia_native_client::pull_sharing::{Permission, connection_key, permission_of};

use crate::app::{App, Main};
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY};

const NOTE: &str = "Machines you trust here can read PR data through each other's source control \
    access. Enable both machines. Read and act may use broader permissions than the machine that \
    owns them. This applies only to this device.";

const CHOICES: [(&str, &str, Permission); 3] = [
    ("off", "Off", Permission::Off),
    ("read", "Read PRs", Permission::Read),
    ("read-write", "Read and act", Permission::ReadWrite),
];

/// None with one machine.
pub(crate) fn settings(app: &App, look: &Look, main: &Main, layer: &mut Vec<El>) -> Option<El> {
    let machines = app.balanced_machines();
    if machines.len() < 2 {
        return None;
    }
    let trusted = app.pull_sharing();
    // Each with its address, when it has one that trust can be tied to, and what it may.
    let machines: Vec<(String, String, Option<String>, Permission)> = machines
        .into_iter()
        .map(|(id, label)| {
            let origin = app
                .machine_origin(&id)
                .filter(|origin| connection_key(&id, origin).is_some());
            let permission = origin.as_ref().map_or(Permission::Off, |origin| {
                permission_of(&trusted, &id, origin)
            });
            (id, label, origin, permission)
        })
        .collect();
    let open = main.sharing.unfolded;
    let head = row()
        .key("sharing-head")
        .role("button")
        .focusable(true)
        .label("Pull request sharing")
        .expanded(open)
        .px(16.0)
        .py(10.0)
        .gap(8.0)
        .items_center()
        .hover_fill(look.hover)
        .child(
            icon(
                if open {
                    &crate::icons::CHEVRON_DOWN
                } else {
                    &crate::icons::CHEVRON
                },
                12.0,
            )
            .color(look.muted),
        )
        .child(
            text("Pull request sharing")
                .font(SMALL_MEDIUM)
                .color(look.text),
        )
        .child(
            col().grow(1.0).min_w(0.0).gap(4.0).children(
                summary(&machines)
                    .into_iter()
                    .map(|words| text(words).font(TINY).color(look.muted).wrap()),
            ),
        )
        .on_press(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.sharing.unfolded = !main.sharing.unfolded;
                main.sharing.choosing = None;
            }
        });
    let mut rows = vec![head];
    if open {
        rows.push(
            col()
                .key("sharing-note")
                .px(16.0)
                .py(10.0)
                .child(text(NOTE).font(TINY).color(look.muted).wrap()),
        );
        for (id, label, origin, permission) in machines {
            rows.push(machine(look, main, layer, (id, label, origin, permission)));
        }
    }
    Some(
        col()
            .key("sharing")
            .pt(12.0)
            .child(crate::settings_page::card(look, rows)),
    )
}

/// Who may do what, a line for each of the two, or "Off".
fn summary(machines: &[(String, String, Option<String>, Permission)]) -> Vec<String> {
    let mut lines = Vec::new();
    for (wanted, words) in [
        (Permission::ReadWrite, "read and act"),
        (Permission::Read, "read PRs"),
    ] {
        let labels: Vec<&str> = machines
            .iter()
            .filter(|one| one.3 == wanted)
            .map(|one| one.1.as_str())
            .collect();
        if !labels.is_empty() {
            lines.push(format!("{} {words}", labels.join(", ")));
        }
    }
    if lines.is_empty() {
        lines.push("Off".to_owned());
    }
    lines
}

fn machine(
    look: &Look,
    main: &Main,
    layer: &mut Vec<El>,
    (id, label, origin, permission): (String, String, Option<String>, Permission),
) -> El {
    let mut chosen = CHOICES[0];
    for one in CHOICES {
        if one.2 == permission {
            chosen = one;
        }
    }
    let name = format!("{label} pull request routing");
    let control = match &origin {
        None => text("Off").font(SMALL).color(look.muted),
        Some(_) => {
            let options: Vec<SelectOption> = CHOICES
                .iter()
                .map(|one| SelectOption::new(one.0, one.1))
                .collect();
            let toggled = id.clone();
            let set = id.clone();
            Select::options(format!("sharing-permission:{id}"), options)
                .label(name)
                .current(Some(chosen.0))
                .current_label(Some(chosen.1))
                .open(main.sharing.choosing.as_deref() == Some(id.as_str()))
                .on_toggle(move |app: &mut App| {
                    if let Some(main) = app.main_mut() {
                        let open = main.sharing.choosing.as_deref() == Some(toggled.as_str());
                        main.sharing.choosing = (!open).then(|| toggled.clone());
                    }
                })
                .on_close(|app: &mut App| {
                    if let Some(main) = app.main_mut() {
                        main.sharing.choosing = None;
                    }
                })
                .on_choose(move |app: &mut App, value, _| {
                    if let Some(main) = app.main_mut() {
                        main.sharing.choosing = None;
                    }
                    let Some(one) = CHOICES.iter().find(|one| one.0 == value) else {
                        return;
                    };
                    app.choose_pull_sharing(&set, one.2);
                })
                .build(&look.kit, layer)
        }
    };
    row()
        .key(format!("sharing:{id}"))
        .px(16.0)
        .py(10.0)
        .gap(8.0)
        .items_center()
        .child(
            col()
                .min_w(0.0)
                .child(text(label).font(SMALL).color(look.text))
                .children(origin.map(|origin| text(origin).font(TINY).color(look.muted))),
        )
        .child(el().grow(1.0))
        .child(control)
}
