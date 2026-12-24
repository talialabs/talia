//! The rows that add a project, and the forms of a new project and of a repository looked up.

use rune::{El, Tx, col, el, icon, row, text};
use rune_kit::{ButtonVariant, TextInput};
use talia_native_client::starts::projects::{self, Host};

use super::pull::button;
use super::{over, switch_line};
use crate::app::adding::Machine;
use crate::app::places::Step;
use crate::app::starts::create::{Form, Kind};
use crate::app::{App, Main, Screen};
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY, TITLE};
use crate::{composer, icons};

/// The row under the list of projects that adds one.
pub(crate) fn add_project(look: &Look) -> El {
    row()
        .key(super::ADD_PROJECT)
        .role("listitem")
        .focusable(true)
        .press_on_return()
        .focus_ring(2.0, -2.0, look.kit.c.border_focus)
        .label("Add project\u{2026}")
        .h(34.0)
        .px(10.0)
        .gap(10.0)
        .items_center()
        .radius(8.0)
        .hover_fill(look.hover)
        .child(icon(&icons::FOLDER_PLUS, 16.0).color(look.muted))
        .child(
            text("Add project\u{2026}")
                .font(SMALL_MEDIUM)
                .color(look.text),
        )
        .on_press(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.open_add_project();
            }
        })
}

/// The rows of the first step of the dialog that adds a project.
pub(crate) fn sources(look: &Look, main: &Main, highlighted: Option<usize>) -> Vec<El> {
    let all = main.add_sources().into_iter().enumerate();
    all.map(|(index, source)| {
        let on = highlighted == Some(index);
        let sign = match source.kind {
            Kind::New => &icons::PLUS,
            Kind::Step(Step::Folder) => &icons::FOLDER_PLUS,
            Kind::Step(_) => &icons::BRANCH,
            Kind::Host(..) => &icons::GLOBE,
        };
        let line = row()
            .key(source.key)
            .role("option")
            .focusable(true)
            .label(source.title.clone())
            .a11y_selected(on)
            .px(10.0)
            .py(5.0)
            .gap(10.0)
            .items_center()
            .radius(8.0)
            .hover_fill(look.hover)
            .child(icon(sign, 16.0).color(look.muted))
            .child(
                col()
                    .gap(2.0)
                    .grow(1.0)
                    .min_w(0.0)
                    .child(text(source.title).font(SMALL_MEDIUM).color(look.text))
                    .child(text(source.said).font(TINY).color(look.muted).truncate()),
            )
            .on_press(move |app: &mut App, tx: &mut Tx| {
                if let Some(main) = app.main_mut() {
                    main.choose_add_source(index);
                    let step = main.places.adding.as_ref().map(|one| &one.step);
                    if step.is_some_and(|step| *step != Step::Source) {
                        tx.focus("add-input", false);
                    }
                }
            });
        let line = if on { line.fill(look.hover) } else { line };
        // The dialog opens on the first.
        if index == 0 { line.autofocus() } else { line }
    })
    .collect()
}

fn close(app: &mut App, tx: &mut Tx) {
    if let Some(main) = app.main_mut() {
        main.close_making();
        composer::focus(main, tx);
    }
}

fn card(
    look: &Look,
    title: &str,
    sign: &'static rune::Icon,
    machine: Option<&Machine>,
    rows: Vec<El>,
) -> El {
    col()
        .key("making-dialog")
        .role("dialog")
        .label(title.to_owned())
        .w(520.0)
        .max_w_full()
        .padding(20.0)
        .gap(12.0)
        .radius(14.0)
        .fill(look.raised)
        .border(1.0, look.line)
        .box_shadow(look.raised_shadow)
        .modal(true, |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.close_making();
            }
        })
        .child(
            row()
                .key("making-head")
                .gap(8.0)
                .items_center()
                .child(icon(sign, 16.0).color(look.text))
                .child(text(title.to_owned()).font(TITLE).color(look.text)),
        )
        .children(machine.map(|machine| crate::add_project::machine(look, machine)))
        .children(rows)
}

fn buttons(look: &Look, words: &str, waits: bool, go: fn(&mut Main)) -> El {
    row()
        .key("making-buttons")
        .gap(8.0)
        .justify_end()
        .child(button(
            look,
            "making-cancel",
            "Cancel",
            ButtonVariant::Neutral,
            false,
            close,
        ))
        .child(button(
            look,
            "making-go",
            words,
            ButtonVariant::Contrast,
            waits,
            move |app: &mut App, _: &mut Tx| {
                if let Some(main) = app.main_mut() {
                    go(main);
                }
            },
        ))
}

/// The field of the open form.
fn edited(app: &mut App) -> &mut rune::TextEdit {
    match &mut app.screen {
        Screen::Main(main) => match &mut main.starts.making.form {
            Some(Form::New { name, .. }) => name,
            Some(Form::Lookup { field, .. }) => field,
            None => &mut app.nowhere,
        },
        Screen::Pairing(_) => &mut app.nowhere,
    }
}

fn publish(look: &Look, main: &Main, on: bool, root: &str) -> Vec<El> {
    let (targets, chosen) = main.publish_targets();
    let Some(target) = chosen.and_then(|index| targets.get(index)) else {
        return Vec::new();
    };
    let several = targets.len() > 1;
    let label = target.host.label;
    let title = if several {
        "Create private repository".to_owned()
    } else {
        format!("Create private repository on {label}")
    };
    let said = match (&target.owner, root) {
        (_, root) if !root.is_empty() => projects::repository_name(target.owner.as_deref(), root),
        (Some(owner), _) => owner.clone(),
        (None, _) => format!("Your {label} account"),
    };
    let toggle = switch_line(look, "new-project-publish", &title, &said, on, |main| {
        main.toggle_publish();
    });
    let mut rows = vec![toggle];
    if several {
        let chips = targets.iter().map(|one| {
            let kind = one.host.kind;
            button(
                look,
                &format!("publish:{kind}"),
                one.host.label,
                ButtonVariant::Neutral,
                false,
                move |app: &mut App, _: &mut Tx| {
                    if let Some(main) = app.main_mut() {
                        main.publish_to(kind);
                    }
                },
            )
            .checked(one.host == target.host)
        });
        rows.push(row().key("publish-hosts").gap(6.0).children(chips));
    }
    rows
}

fn new_project(
    look: &Look,
    main: &Main,
    machine: Option<&Machine>,
    name: &rune::TextEdit,
    publishes: bool,
) -> El {
    let typed = name.text.trim();
    let root = main.new_projects_root().unwrap_or_default();
    let path = (!typed.is_empty()).then(|| projects::preview(root, typed));
    let (title, line) = match &path {
        Some(path) => (typed, format!("Creates {path}")),
        None => ("New project", format!("Goes in {root}")),
    };
    let field = TextInput::new(name)
        .label("Project name")
        .placeholder("Project name")
        .width(None)
        .on_submit(|app: &mut App, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.make_project();
            }
        })
        .on_edit(edited)
        .build(&look.kit)
        .key("new-project-name")
        .autofocus();
    let summary = col()
        .key("new-project-summary")
        .role("status")
        .label(line.clone())
        .gap(2.0)
        .child(text(title.to_owned()).font(SMALL_MEDIUM).color(look.text))
        .child(text(line).font(TINY).color(look.muted).wrap());
    let busy = main.starts.making.busy;
    let words = if busy { "Creating..." } else { "Create" };
    let mut rows = vec![field, summary];
    rows.extend(publish(
        look,
        main,
        publishes,
        path.as_deref().unwrap_or_default(),
    ));
    rows.push(buttons(
        look,
        words,
        busy || typed.is_empty(),
        Main::make_project,
    ));
    card(look, "New project", &icons::PLUS, machine, rows)
}

fn lookup(
    look: &Look,
    host: &Host,
    machine: Option<&Machine>,
    typed: &rune::TextEdit,
    looking: bool,
) -> El {
    let title = format!("{} repository", host.label);
    let field = TextInput::new(typed)
        .label(title.clone())
        .placeholder(format!("Enter {} repository ({})", host.picker, host.hint))
        .width(None)
        .on_submit(|app: &mut App, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.look_up();
            }
        })
        .on_edit(edited)
        .build(&look.kit)
        .key("lookup-repository")
        .autofocus();
    let words = if looking { "Looking up..." } else { "Continue" };
    let waits = looking || typed.text.trim().is_empty();
    let hint = el().key("lookup-said").child(
        text("Its address is looked up, then you choose where the clone goes.")
            .font(SMALL)
            .color(look.muted)
            .wrap(),
    );
    let rows = vec![field, hint, buttons(look, words, waits, Main::look_up)];
    card(look, &title, &icons::GLOBE, machine, rows)
}

/// The open form, over the window.
pub(crate) fn dialog(app: &App, main: &Main, dark: bool, layer: &mut Vec<El>) {
    let look = &app.look(dark);
    let machine = app.adding_on(main);
    let machine = machine.as_ref();
    let card = match &main.starts.making.form {
        Some(Form::New { name, publish, .. }) => new_project(look, main, machine, name, *publish),
        Some(Form::Lookup {
            host,
            field,
            looking,
            ..
        }) => lookup(look, host, machine, field, *looking),
        None => return,
    };
    layer.push(over("making-scrim", card));
}
