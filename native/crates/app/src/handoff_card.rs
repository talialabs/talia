//! The card of a thread the agent asks to move to another machine, and the line of one that was
//! answered (the web app's `HandoffRequestCard.tsx`). What is picked lives in `app/handoff.rs`.

use rune::{El, Icon, Tx, col, el, icon, row, text};
use rune_kit::{ButtonVariant, Select, SelectOption};
use talia_native_client::handoff_request::{Asked, State, can_take, line as line_of};
use talia_native_client::store::Machine;
use talia_native_client::thread::Item;

use crate::app::handoff_request::{Form, List};
use crate::app::{App, Main};
use crate::look::{Look, SMALL, TITLE};
use crate::rows::Shown;
use crate::sign_in_view::{alert, button, words};
use crate::{handoff_link_view, icons};

const TITLE_LINE: &str = "Move this thread";

pub fn view(item: &Item, asked: &Asked, shown: &Shown) -> El {
    match shown.handoffs.form(&item.id) {
        Some(form) if asked.state == State::Pending => {
            let allowed = shown.handoffs.allowed();
            card(&item.id, form, allowed, shown.machines, shown.look)
        }
        _ => line(asked, shown.look),
    }
}

fn line(asked: &Asked, look: &Look) -> El {
    let sign: &'static Icon = match asked.state {
        State::Pending | State::Elsewhere => &icons::LOCK,
        State::Accepted(_) => &icons::CHECK,
        State::Declined | State::Closed => &icons::MINUS,
    };
    let said = format!("{TITLE_LINE}  {}", asked.state.outcome());
    row()
        .py(6.0)
        .gap(8.0)
        .child(el().pt(1.0).child(icon(sign, 14.0).color(look.muted)))
        .child(
            text(said.trim_end().to_owned())
                .font(SMALL)
                .color(look.muted)
                .grow(1.0)
                .wrap_anywhere()
                .selectable(true),
        )
}

/// Why the list has nothing to choose, or not what the agent suggested.
fn missing(form: &Form, machines: &[Machine]) -> Option<String> {
    let targets = form.offered.as_ref()?.as_ref().ok()?;
    // One that can be linked from here is no news: the card says so itself.
    let linkable = &form.link.linkable;
    let unlinked = form.suggested_machine().filter(|id| {
        !targets.iter().any(|one| one.environment_id == *id)
            && !linkable.iter().any(|(one, _)| one == id)
    });
    if let Some(id) = unlinked {
        let known = machines.iter().find(|one| one.environment_id == id);
        let name = known.map_or("The suggested machine", |one| one.label.as_str());
        return Some(format!("{name} is not linked to this server."));
    }
    let none = !targets.iter().any(can_take) && linkable.is_empty();
    none.then(|| "No linked machine can take this thread. Link one first.".to_owned())
}

fn card(item: &str, form: &Form, allowed: bool, machines: &[Machine], look: &Look) -> El {
    let off = form.busy || !allowed;
    let title = row()
        .gap(8.0)
        .items_center()
        .child(icon(&icons::SERVER, 16.0).color(look.waiting))
        .child(
            text("Move this thread to another machine?")
                .font(TITLE)
                .color(look.text)
                .grow(1.0)
                .wrap_anywhere(),
        );
    let about = words(
        look,
        "It moves with its conversation and its code, uncommitted changes included. This copy \
         becomes read-only.",
    );
    let project = form
        .needs_project()
        .then(|| match project_list(item, form) {
            Some(list) => row()
                .key("project")
                .child(list.disabled(off).build_trigger(&look.kit)),
            None => {
                let reason = form.target().and_then(|one| one.reason.clone());
                let said =
                    reason.unwrap_or_else(|| "No project is available on this machine.".to_owned());
                row().key("no-project").child(words(look, said))
            }
        });
    let failed = form.offered.as_ref().and_then(|one| one.as_ref().err());
    let problem = match form.error.as_deref().or(failed.map(String::as_str)) {
        Some(error) => Some(row().key("error").child(alert(look, error))),
        None if !allowed => Some(row().key("not-allowed").child(words(
            look,
            "Only someone who can run agents on this machine can move it or decline.",
        ))),
        None => None,
    };
    let short = missing(form, machines);
    let again = match (failed, &short) {
        (Some(_), _) => Some("Try again"),
        (None, Some(_)) => Some("Check again"),
        (None, None) => None,
    };
    let retry = again.map(|again| {
        let item = item.to_owned();
        button(
            look,
            "retry",
            again,
            ButtonVariant::Ghost,
            false,
            move |main| {
                main.retry_handoff(&item);
            },
        )
    });
    let (moving, declining) = (item.to_owned(), item.to_owned());
    let move_on = handoff_link_view::button(item, form, off, look).unwrap_or_else(|| {
        let nowhere = off || form.destination().is_none();
        button(
            look,
            "move",
            "Move",
            ButtonVariant::Contrast,
            nowhere,
            move |main| main.move_thread(&moving),
        )
    });
    let actions = row()
        .key("actions")
        .gap(6.0)
        .justify_end()
        .flex_wrap()
        .children(retry)
        .child(move_on)
        .child(button(
            look,
            "not-now",
            "Not now",
            ButtonVariant::Ghost,
            off,
            move |main| main.decline_handoff(&declining),
        ));
    let none = !matches!(&form.offered, Some(Ok(machines)) if !machines.is_empty())
        && form.link.linkable.is_empty();
    col().py(6.0).child(
        col()
            .key("handoff")
            .role("group")
            .label(TITLE_LINE)
            .padding(12.0)
            .gap(10.0)
            .radius(14.0)
            .fill(look.card)
            .border(1.0, look.line)
            .child(title)
            .child(about)
            .child(
                row().key("machine").child(
                    machine_list(item, form)
                        .disabled(off || none)
                        .build_trigger(&look.kit),
                ),
            )
            .children(short.map(|said| row().key("unlinked").child(words(look, said))))
            .children(handoff_link_view::about(item, form, off, look))
            .children(project)
            .children(problem)
            .child(actions),
    )
}

/// A list of the card. Its button is in the row and its menu over the window, under one key.
pub(crate) fn list(
    item: &str,
    form: &Form,
    which: List,
    name: &'static str,
    options: Vec<SelectOption>,
) -> Select {
    let key = match which {
        List::Machine => format!("handoff-machine-{item}"),
        List::Project => format!("handoff-project-{item}"),
        List::Access => format!("handoff-access-{item}"),
    };
    let (toggled, closed, chosen) = (item.to_owned(), item.to_owned(), item.to_owned());
    Select::options(key, options)
        .label(name)
        .open(form.open == Some(which))
        .on_toggle(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.toggle_handoff_list(&toggled, which);
            }
        })
        .on_close(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.close_handoff_list(&closed);
            }
        })
        .on_choose(move |app: &mut App, id, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.choose_handoff(&chosen, which, id);
            }
        })
}

fn machine_list(item: &str, form: &Form) -> Select {
    let targets = match &form.offered {
        Some(Ok(machines)) => machines.as_slice(),
        _ => &[],
    };
    let options = (targets.iter())
        .map(|one| {
            SelectOption::new(one.environment_id.clone(), line_of(one)).disabled(!can_take(one))
        })
        .chain(handoff_link_view::options(form))
        .collect();
    let target = form.target();
    let chosen = form.link.chosen.as_ref();
    let asking = form.offered.is_none();
    list(item, form, List::Machine, "Machine to continue on", options)
        .current(
            (target.map(|one| one.environment_id.as_str()))
                .or_else(|| chosen.map(|one| one.environment_id.as_str())),
        )
        .placeholder(if asking {
            "Asking linked machines…"
        } else {
            "Choose a machine"
        })
}

/// Nothing when the machine offers no project.
fn project_list(item: &str, form: &Form) -> Option<Select> {
    let choices = Some(form.choices()).filter(|all| !all.is_empty())?;
    let options = (choices.iter())
        .map(|one| {
            SelectOption::new(one.id.clone(), one.title.clone()).detail(one.workspace_root.clone())
        })
        .collect();
    let list = list(item, form, List::Project, "Choose a project", options)
        .current(form.project().map(|one| one.id.as_str()))
        .placeholder("Choose a project");
    Some(list)
}

/// The open menu of a card, over everything else.
pub fn menu(app: &App, main: &Main, dark: bool, layer: &mut Vec<El>) {
    let Some((item, form)) = main.handoff_cards.opened() else {
        return;
    };
    let open = match form.open {
        Some(List::Machine) => machine_list(item, form),
        Some(List::Access) => handoff_link_view::access_list(item, form),
        Some(List::Project) => match project_list(item, form) {
            Some(list) => list,
            None => return,
        },
        None => return,
    };
    open.build_overlay(&app.look(dark).kit, layer);
}
