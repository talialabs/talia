//! The card of a thread the agent asks to move to another machine, and the line of one that was
//! answered (the web app's `HandoffRequestCard.tsx`). What is picked lives in `app/handoff.rs`.

use rune::{El, Icon, Tx, col, el, icon, row, text};
use rune_kit::{Select, SelectOption};
use talia_native_client::approval_text;
use talia_native_client::handoff::{Known, Target};
use talia_native_client::handoff_request::{Asked, State, line as line_of};
use talia_native_client::store::Machine;
use talia_native_client::thread::Item;
use talia_native_parts::button::{Button, Size, Variant};

use crate::app::handoff_request::{Around, Form, Held, List, around};
use crate::app::second_machine::Then;
use crate::app::{App, Main};
use crate::look::{Look, SMALL, TITLE};
use crate::rows::Shown;
use crate::sign_in_view::{alert, button, words};
use crate::{ask, handoff_link_view, icons};

const TITLE_LINE: &str = "Move this thread";

pub fn view(item: &Item, asked: &Asked, shown: &Shown) -> El {
    match shown.handoffs.form(&item.id) {
        Some(form) if asked.state == State::Pending => {
            let allowed = shown.handoffs.allowed();
            let ask = (item.id.as_str(), asked);
            let stands = (allowed, shown.links.no_answer_now());
            card(ask, form, stands, shown.around, shown.machines, shown.look)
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
    let none = !targets.iter().any(Target::open) && linkable.is_empty();
    none.then(|| "No linked machine can take this thread. Link one first.".to_owned())
}

/// What is sent there once the thread has arrived.
fn first_message(look: &Look, message: Option<&str>) -> El {
    let said = match message {
        Some(_) => "The agent's message below is sent there first, and work goes on at once.",
        None => "A short message to continue is sent there, and work goes on at once.",
    };
    let message = message.map(|message| {
        col()
            .key("then-words")
            .role("note")
            .label(approval_text::named(message))
            .padding(8.0)
            .radius(8.0)
            .border(1.0, look.line)
            .child(
                crate::approval::exact(look, message)
                    .font(SMALL)
                    .color(look.muted),
            )
    });
    col()
        .key("then")
        .gap(4.0)
        .child(words(look, said))
        .children(message)
}

/// Which project there the work goes into where none has to be chosen, open to a change. The web
/// app shows less, since it takes the agent's or the server's choice as it is.
fn named_project(item: &str, form: &Form, around: &Around, off: bool, look: &Look) -> Option<El> {
    if form.needs_project() {
        return None;
    }
    let current = form.named()?;
    let target = form.target()?;
    let projects = form.projects(&around.known);
    let what = projects.iter().find(|one| one.id == current).map_or_else(
        || format!("the project with the id {current}"),
        |one| format!("the project {} ({})", one.title, one.workspace_root),
    );
    let who = match () {
        () if form.changed() => "",
        () if form.agents() => ", chosen by the agent",
        () => ", found there by the same repository",
    };
    let said = format!("Into {what}{who}");
    let other = projects.iter().any(|one| one.id != current);
    let change = other
        .then(|| project_list(item, form, &around.known))
        .flatten()
        .map(|list| {
            row()
                .key("change")
                .child(list.disabled(off).build_trigger(&look.kit))
        });
    let away = (!other && around.known.on(&target.environment_id).is_none()).then(|| {
        let label = &target.label;
        let said = format!("To choose another project, connect this app to {label}.");
        row().key("away").child(words(look, said))
    });
    Some(
        col()
            .key("into")
            .gap(4.0)
            .child(
                col()
                    .key("into-words")
                    .role("status")
                    .label(said.clone())
                    .child(words(look, said)),
            )
            .children(change)
            .children(away),
    )
}

/// Whether the machine can get the project, while none there is chosen.
fn can_add(form: &Form, around: &Around) -> bool {
    form.link.chosen.is_none() && form.project(&around.known).is_none() && { form.target() }
        .is_some_and(|target| {
            form.needs_project() && crate::handoff_view::clonable(&around.clonable, target)
        })
}

/// A button of the card while the connection is cut: it keeps its place and the keyboard, and says
/// why. What is chosen in the card stays.
pub(crate) fn waits(look: &Look, label: &str, variant: Variant, away: &str) -> El {
    let button = Button::new(label).variant(variant).size(Size::Compact);
    ask::reached(button.unavailable(true).help(away).build(look.paint()))
}

/// "Add project and move", see [`can_add`].
fn add_button(
    ask: (&str, &Asked),
    form: &Form,
    around: &Around,
    away: Option<&str>,
    look: &Look,
) -> Option<El> {
    let target = form.target().filter(|_| can_add(form, around))?;
    let environment = target.environment_id.clone();
    let (item, thread) = (ask.0.to_owned(), ask.1.thread.clone());
    let key = format!("handoff-add-project:{item}:{environment}");
    let label = "Add project and move";
    if let Some(away) = away {
        return Some(waits(look, label, Variant::Default, away).key(key));
    }
    let button = Button::new(label)
        .variant(Variant::Default)
        .size(Size::Compact)
        .build(look.paint())
        .on_press(move |app: &mut App| {
            let Some(main) = app.main() else { return };
            let project = { main.view.shell.thread(&thread) }.map(|row| row.project_id.clone());
            let then = Then::Card {
                item: item.clone(),
                thread: thread.clone(),
            };
            if let Some(project) = project {
                app.ask_add_project(&project, Some(&environment), Some(then));
            }
        });
    Some(button.key(key))
}

fn card(
    ask: (&str, &Asked),
    form: &Form,
    (allowed, away): (bool, Option<&str>),
    around: &Around,
    machines: &[Machine],
    look: &Look,
) -> El {
    let item = ask.0;
    let off = around.held.as_ref().is_some_and(Held::busy) || !allowed;
    let away = away.filter(|_| !off);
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
        .then(|| match project_list(item, form, &around.known) {
            Some(list) => Some(
                row()
                    .key("project")
                    .child(list.disabled(off).build_trigger(&look.kit)),
            ),
            None if can_add(form, around) => None,
            None => {
                let target = form.target();
                let reason = target.and_then(|one| one.reason.clone());
                let mut said =
                    reason.unwrap_or_else(|| "No project is available on this machine.".to_owned());
                if let Some(target) = target
                    && around.known.on(&target.environment_id).is_none()
                {
                    said = format!("{said} {}", crate::handoff_view::connect(&target.label));
                }
                Some(row().key("no-project").child(words(look, said)))
            }
        })
        .flatten();
    let failed = form.offered.as_ref().and_then(|one| one.as_ref().err());
    let error = match &around.held {
        Some(Held::Failed(why)) => Some(why.as_str()),
        _ => None,
    };
    let problem = match error.or(failed.map(String::as_str)) {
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
        match away {
            Some(away) => waits(look, again, Variant::Ghost, away).key("retry"),
            None => button(look, "retry", again, Variant::Ghost, false, move |main| {
                main.retry_handoff(&item);
            }),
        }
    });
    let declining = item.to_owned();
    let first = handoff_link_view::button(item, form, off, away, look)
        .or_else(|| add_button(ask, form, around, away, look).filter(|_| !off));
    let move_on = first.unwrap_or_else(|| {
        let nowhere = off || form.destination(&around.known).is_none();
        let known = around.known.clone();
        let item = item.to_owned();
        let label = match around.held {
            Some(Held::Adding) => "Adding the project…",
            _ => "Move",
        };
        if let Some(away) = away {
            return waits(look, label, Variant::Default, away).key("move");
        }
        button(
            look,
            "move",
            label,
            Variant::Default,
            nowhere,
            move |main| main.move_thread(&item, &known),
        )
    });
    let not_now = match away {
        Some(away) => waits(look, "Not now", Variant::Ghost, away).key("not-now"),
        None => button(
            look,
            "not-now",
            "Not now",
            Variant::Ghost,
            off,
            move |main| main.decline_handoff(&declining),
        ),
    };
    let actions = row()
        .key("actions")
        .gap(6.0)
        .justify_end()
        .flex_wrap()
        .children(retry)
        .child(not_now)
        .child(move_on);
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
            .child(first_message(look, ask.1.message.as_deref()))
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
            .children(named_project(item, form, around, off, look))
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
    opens(Select::options(key, options).label(name), item, form, which)
}

/// What opens and closes this list of the card, and takes what is chosen in it.
pub(crate) fn opens(list: Select, item: &str, form: &Form, which: List) -> Select {
    let (toggled, closed, chosen) = (item.to_owned(), item.to_owned(), item.to_owned());
    list.open(form.open == Some(which))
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
            SelectOption::new(one.environment_id.clone(), line_of(one)).disabled(!one.open())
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

/// Nothing when there is no project to offer on the machine.
fn project_list(item: &str, form: &Form, known: &Known) -> Option<Select> {
    let projects = form.projects(known);
    let options = crate::handoff_view::options(&projects)?;
    let current = match form.needs_project() {
        true => form.project(known).map(|one| one.id.as_str()),
        false => form.named(),
    };
    let shown = projects.iter().find(|one| Some(one.id.as_str()) == current);
    let list = list(item, form, List::Project, "Choose a project", options)
        .current(current)
        .current_label(shown.map(|one| one.title.as_str()))
        .placeholder("Choose a project");
    Some(list)
}

/// The open menu of a card, over everything else.
pub fn menu(app: &App, main: &Main, dark: bool, layer: &mut Vec<El>) {
    let Some((item, form)) = main.handoff_cards.opened() else {
        return;
    };
    let look = &app.look(dark);
    let open = match form.open {
        Some(List::Machine) => machine_list(item, form),
        Some(List::Access) => handoff_link_view::access_list(item, form, look),
        Some(List::Project) => {
            let asked = main.handoff_asked(item);
            let around = asked.map(|asked| around(app, main, item, asked));
            match around.and_then(|around| project_list(item, form, &around.known)) {
                Some(list) => list,
                None => return,
            }
        }
        None => return,
    };
    open.build_overlay(&look.kit, layer);
}
