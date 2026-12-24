//! The machine a page is about, in the head of the pages that are about one, when there is more
//! than one. Picking another one shows its page here, and the window stays as it is: everything on
//! the page, and every question it asks, is then of that machine (`app/settings_machine.rs`). There
//! is no "All machines" here, so a change is never sent to more than the one that is named.

use rune::el::El;
use rune_kit::{Select, SelectOption};
use talia_native_client::Machine;

use crate::app::settings::{Choice, Page};
use crate::app::settings_machine::ONE_MACHINE;
use crate::app::{App, Main, pins};
use crate::look::Look;

const CHOICE: Choice = Choice::Setting("settings-machine");

pub(crate) fn machine_picker(
    look: &Look,
    app: &App,
    main: &Main,
    page: Page,
    layer: &mut Vec<El>,
) -> Option<El> {
    let known = &app.machines.known;
    if !ONE_MACHINE.contains(&page) || known.len() < 2 {
        return None;
    }
    let about = main.settings_about().map(str::to_owned);
    let current = about.or_else(|| app.machines.current.clone())?;
    let named = |label: &str| known.iter().filter(|one| one.label == label).count();
    let each = |one: &Machine| {
        let option = SelectOption::new(one.environment_id.clone(), one.label.clone());
        // One that could not be opened has no page to show.
        if !app.has_screen(&one.environment_id) {
            option.detail("Not connected").disabled(true)
        } else if named(&one.label) > 1 {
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
        .on_choose(move |app: &mut App, id, _| {
            if let Some(main) = app.main_mut() {
                main.close_choice();
            }
            app.open_settings_of(id, page);
        });
    Some(select.build(&look.kit, layer))
}
