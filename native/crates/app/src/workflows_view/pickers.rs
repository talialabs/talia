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

fn select(
    main: &Main,
    (picker, key, name): (Picker, &'static str, &'static str),
    options: Vec<SelectOption>,
    current: &str,
    then: impl Fn(&mut Main, &str) + Clone + 'static,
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
        .on_choose(move |app: &mut App, id, _| {
            if let Some(main) = app.main_mut() {
                main.close_workflows_picker();
                then(main, id);
            }
        })
}
