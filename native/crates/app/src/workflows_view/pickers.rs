//! The pickers beside the list's filter: the workflow under "All runs", the kind and the order of
//! the questions under "Needs you".

use rune::El;
use rune_kit::{Select, SelectOption};
use talia_native_client::workflows::Snapshot;

use super::kind_label;
use crate::app::workflows::{Picker, Scope};
use crate::app::{App, Main};
use crate::look::Look;

/// What stands for no narrowing: no workflow and no kind is named so.
const EVERY: &str = "\u{1}";

pub(super) fn row(look: &Look, main: &Main, snapshot: &Snapshot, layer: &mut Vec<El>) -> Vec<El> {
    let every = |label: &str| SelectOption::new(EVERY, label.to_owned());
    if main.workflows_scope() == Scope::All {
        let names = main.workflow_names();
        if names.len() < 2 {
            return Vec::new();
        }
        let options = std::iter::once(every("All workflows"))
            .chain((names.iter()).map(|name| SelectOption::new(name.clone(), name.clone())))
            .collect();
        let current = main.workflow_filter().unwrap_or(EVERY);
        let picker = (Picker::Workflow, "workflows-by-workflow", "Workflow");
        return vec![
            select(main, picker, options, current, |main, id| {
                main.filter_workflow((id != EVERY).then_some(id));
            })
            .build(&look.kit, layer),
        ];
    }
    let kinds = main.question_kinds().into_iter().map(|(kind, count)| {
        let declared = (!kind.is_empty()).then_some(kind.as_str());
        let label = format!("{} ({count})", kind_label(snapshot, declared));
        SelectOption::new(kind, label)
    });
    let mut kinds: Vec<_> = std::iter::once(every("All kinds")).chain(kinds).collect();
    let current = main.kind_filter().unwrap_or(EVERY);
    // A kind picked before stays named once no question has it: it still narrows the list.
    let gone = current != EVERY
        && !(main.question_kinds().iter()).any(|(kind, _)| kind.as_str() == current);
    if gone {
        let declared = (!current.is_empty()).then_some(current);
        let label = kind_label(snapshot, declared);
        kinds.push(SelectOption::new(current.to_owned(), label));
    }
    let picker = (Picker::Kind, "workflows-by-kind", "Kind of question");
    let kind = select(main, picker, kinds, current, |main, id| {
        main.filter_kind((id != EVERY).then_some(id));
    })
    .build(&look.kit, layer);
    let orders = vec![
        SelectOption::new("oldest", "Oldest first"),
        SelectOption::new("newest", "Newest first"),
    ];
    let current = if main.newest_first() {
        "newest"
    } else {
        "oldest"
    };
    let picker = (Picker::Order, "workflows-order", "Order");
    let order = select(main, picker, orders, current, |main, id| {
        main.order_questions(id == "newest");
    })
    .build(&look.kit, layer);
    vec![kind, order]
}

/// Whose runs are shown: there once another server than the one in front has some to show.
pub(super) fn servers(app: &App, look: &Look, main: &Main, layer: &mut Vec<El>) -> Option<El> {
    let current = app.shown_server().to_owned();
    let mut servers = app.workflow_servers(main);
    if !servers.iter().any(|(id, _)| *id != current) {
        return None;
    }
    // The one in front stays named also when it has nothing to show.
    if !servers.iter().any(|(id, _)| *id == current) {
        servers.insert(0, (current.as_str(), main.environment.as_str()));
    }
    let options = (servers.iter())
        .map(|(id, name)| SelectOption::new((*id).to_owned(), (*name).to_owned()))
        .collect();
    let picker = (Picker::Server, "workflows-server", "Environment");
    let select = opened(main, picker, options, &current);
    let select = select.on_choose(|app: &mut App, id, tx| {
        if let Some(main) = app.main_mut() {
            main.close_workflows_picker();
        }
        app.show_workflows_of(id, tx);
    });
    Some(select.build(&look.kit, layer))
}

fn select(
    main: &Main,
    (picker, key, name): (Picker, &'static str, &'static str),
    options: Vec<SelectOption>,
    current: &str,
    then: impl Fn(&mut Main, &str) + Clone + 'static,
) -> Select {
    opened(main, (picker, key, name), options, current).on_choose(move |app: &mut App, id, _| {
        if let Some(main) = app.main_mut() {
            main.close_workflows_picker();
            then(main, id);
        }
    })
}

/// A picker that opens and closes, without what a choice does.
fn opened(
    main: &Main,
    (picker, key, name): (Picker, &'static str, &'static str),
    options: Vec<SelectOption>,
    current: &str,
) -> Select {
    Select::options(key, options)
        .label(name)
        .current(Some(current))
        .open(main.workflows_picker() == Some(picker))
        .on_toggle(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.toggle_workflows_picker(picker);
            }
        })
        .on_close(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.close_workflows_picker();
            }
        })
}
