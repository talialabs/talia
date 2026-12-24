//! The machine a page is about, in the head of the pages of a server's settings, when there is more
//! than one. Picking another one shows its page here, and the window stays as it is: everything on
//! the page, and every question it asks, is then of that machine (`app/settings_machine.rs`). The
//! pages of settings that are not of one machine are about "All environments" until one is picked:
//! what is changed there is changed on every connected server (`app/everywhere.rs`).

use rune::el::El;
use rune_kit::{Select, SelectOption};
use talia_native_client::Machine;

use crate::app::everywhere::SHARED;
use crate::app::settings::{Choice, Page};
use crate::app::settings_machine::ONE_MACHINE;
use crate::app::{App, Main, pins};
use crate::look::Look;

/// The id of "All environments", which no server has.
const ALL: &str = "all";
const CHOICE: Choice = Choice::Setting("settings-machine");

pub(crate) fn machine_picker(
    look: &Look,
    app: &App,
    main: &Main,
    page: Page,
    layer: &mut Vec<El>,
) -> Option<El> {
    let known = &app.machines.known;
    let shared = SHARED.contains(&page);
    if !(shared || ONE_MACHINE.contains(&page)) || known.len() < 2 {
        return None;
    }
    let about = main.settings_about().map(str::to_owned);
    let current = if shared && !main.everywhere.alone {
        ALL.to_owned()
    } else {
        about.or_else(|| app.machines.current.clone())?
    };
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
    let all = shared.then(|| SelectOption::new(ALL, "All environments"));
    let options: Vec<_> = { all.into_iter() }
        .chain(listed.into_iter().map(each))
        .collect();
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
            if id == ALL {
                app.open_settings_everywhere(page);
            } else {
                app.open_settings_of(id, page);
            }
        });
    Some(select.build(&look.kit, layer))
}
