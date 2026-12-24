//! The machine these pages are about, in their head, when there is more than one. Picking another
//! one shows that machine, with the same page open: everything on the page, and every question it
//! asks, is then of that machine. There is no "All machines" here, so a change is never sent to more
//! than the one that is named.

use rune::el::El;
use rune_kit::{Select, SelectOption};
use talia_native_client::Machine;

use crate::app::settings::{Choice, Page};
use crate::app::{App, Main, pins};
use crate::look::Look;

/// The pages that are about one machine and say which.
const PAGES: [Page; 3] = [Page::Worktrees, Page::Maintenance, Page::Diagnostics];

const CHOICE: Choice = Choice::Setting("settings-machine");

pub(crate) fn machine_picker(
    look: &Look,
    app: &App,
    main: &Main,
    page: Page,
    layer: &mut Vec<El>,
) -> Option<El> {
    let known = &app.machines.known;
    if !PAGES.contains(&page) || known.len() < 2 {
        return None;
    }
    let current = app.machines.current.clone()?;
    let named = |label: &str| known.iter().filter(|one| one.label == label).count();
    let each = |one: &Machine| {
        let option = SelectOption::new(one.environment_id.clone(), one.label.clone());
        if named(&one.label) > 1 {
            option.detail(one.origin.clone())
        } else {
            option
        }
    };
    let mut listed: Vec<&Machine> = known.iter().collect();
    pins::pinned_first(&mut listed, &main.pinned_machines(), |one| {
        &one.environment_id
    });
    let options: Vec<_> = listed.into_iter().map(each).collect();
    let select = Select::options("settings-machine", options)
        .label("Machine")
        .current(Some(&current))
        .open(main.choosing() == Some(CHOICE))
        .on_toggle(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.toggle_choice(CHOICE);
            }
        })
        .on_close(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.close_choice();
            }
        })
        .on_choose(move |app: &mut App, id, tx| {
            if let Some(main) = app.main_mut() {
                main.close_choice();
            }
            app.leave_for(id);
            app.settings_of_machine(id, page, tx);
        });
    Some(select.build(&look.kit, layer))
}
