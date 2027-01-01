//! The rows that add a project, and the forms of a new project and of a repository looked up.

use rune::{El, Tx, col, icon, row, text};
use rune_kit::TextInput;
use talia_native_client::starts::projects::{self, Host};
use talia_native_parts::button::Variant;
use talia_native_parts::choices::{Choice, Segmented};
use talia_native_parts::dialog::Dialog;

use super::pull::foot;
use super::switch_line;
use crate::app::adding::Machine;
use crate::app::places::Step;
use crate::app::starts::create::{Form, Kind};
use crate::app::{App, Main};
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY};
use crate::{composer, icons};

const WIDE: f32 = 520.0;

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
                app.choose_add_source(index, tx);
                crate::add_project::focus(app, tx);
            });
        let line = if on { line.fill(look.hover) } else { line };
        // The dialog opens on the first.
        if index == 0 { line.autofocus() } else { line }
    })
    .collect()
}

fn close(app: &mut App, tx: &mut Tx) {
    app.close_adding();
    if let Some(main) = app.main() {
        composer::focus(main, tx);
    }
}

/// `rows` over the buttons "Cancel" and `words`, which is off while it `waits`.
fn card(
    look: &Look,
    title: &str,
    sign: &'static rune::Icon,
    machine: Option<&Machine>,
    rows: Vec<El>,
    (words, waits, go): (&str, bool, fn(&mut Main)),
) -> Dialog {
    let cancel = foot(
        look,
        "making-cancel",
        "Cancel",
        Variant::Secondary,
        false,
        close,
    );
    let go = move |app: &mut App, _: &mut Tx| {
        app.on_adding(go);
    };
    let go = foot(look, "making-go", words, Variant::Default, waits, go);
    let machine = machine.map(|machine| crate::add_project::machine(look, machine));
    Dialog::new("making-scrim", "making-dialog", title, App::close_adding)
        .wide(WIDE)
        .sign(icon(sign, 16.0).color(look.text))
        .body(machine.into_iter().chain(rows))
        .foot([cancel, go])
}

/// The field of the open form.
fn edited(app: &mut App) -> &mut rune::TextEdit {
    let server = app.adding_server().unwrap_or_default();
    app.text_on(&server, |main| match main.starts.making.form.as_mut()? {
        Form::New { name, .. } => Some(name),
        Form::Lookup { field, .. } => Some(field),
    })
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
        let hosts = targets.iter().map(|one| {
            let kind = one.host.kind;
            let on = one.host == target.host;
            Choice::new(format!("publish:{kind}"), one.host.label, on).on_press(
                move |app: &mut App| {
                    if let Some(main) = app.adding_main() {
                        main.publish_to(kind);
                    }
                },
            )
        });
        // An arrow only goes: a choice also turns the repository on.
        let hosts = Segmented::new("publish-hosts", "Repository host").choices(hosts);
        rows.push(row().child(hosts.build(look.paint())));
    }
    rows
}

fn new_project(
    look: &Look,
    main: &Main,
    machine: Option<&Machine>,
    name: &rune::TextEdit,
    publishes: bool,
) -> Dialog {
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
            app.on_adding(Main::make_project);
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
    let waits = busy || typed.is_empty();
    let go = (words, waits, Main::make_project as fn(&mut Main));
    // The name is not lost by a press beside it.
    card(look, "New project", &icons::PLUS, machine, rows, go).closes_outside(typed.is_empty())
}

fn lookup(
    look: &Look,
    host: &Host,
    machine: Option<&Machine>,
    typed: &rune::TextEdit,
    looking: bool,
) -> Dialog {
    let title = format!("{} repository", host.label);
    let field = TextInput::new(typed)
        .label(title.clone())
        .placeholder(format!("Enter {} repository ({})", host.picker, host.hint))
        .width(None)
        .on_submit(|app: &mut App, _: &mut Tx| {
            app.on_adding(Main::look_up);
        })
        .on_edit(edited)
        .build(&look.kit)
        .key("lookup-repository")
        .autofocus();
    let words = if looking { "Looking up..." } else { "Continue" };
    let waits = looking || typed.text.trim().is_empty();
    let hint = col().key("lookup-said").child(
        text("Its address is looked up, then you choose where the clone goes.")
            .font(SMALL)
            .color(look.muted)
            .wrap(),
    );
    let go = (words, waits, Main::look_up as fn(&mut Main));
    let empty = typed.text.trim().is_empty();
    card(look, &title, &icons::GLOBE, machine, vec![field, hint], go).closes_outside(empty)
}

/// The open form, over the window.
pub(crate) fn dialog(app: &App, main: &Main, dark: bool, layer: &mut Vec<El>) {
    let look = &app.look(dark);
    let Some((server, main)) = app.adding_screen(main) else {
        return;
    };
    let machine = app.adding_on(&server, main);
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
    layer.push(card.build(look.paint()));
}
