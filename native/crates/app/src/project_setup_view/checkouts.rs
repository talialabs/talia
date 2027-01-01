//! How each checkout of the open project's group joins the sidebar's projects: the web app's
//! "Checkouts" (`ProjectSettingsPanel.tsx`), where each has its grouping rule. The list of projects
//! has one row for all of them, so the page of each other one is reached from here.

use rune::El;
use rune_kit::{Select, SelectOption};
use talia_native_client::shell::groups::{Mode, checkout_key};
use talia_native_client::wire::Project;
use talia_native_parts::button::{Button, Size, Variant};

use crate::app::settings::Choice;
use crate::app::{App, Main};
use crate::look::{Look, SMALL};
use crate::settings_page::{card, heading, outlined, setting};

/// The choice that follows the device's rule.
const INHERIT: &str = "inherit";

pub(super) fn section(
    look: &Look,
    app: &App,
    main: &Main,
    layer: &mut Vec<El>,
    project: &Project,
) -> Vec<El> {
    let shown = app.shown_server();
    let groups = app.project_groups(main);
    let group = groups.iter().find(|group| {
        let mut members = group.members.iter();
        members.any(|one| one.server == shown && one.project.id == project.id)
    });
    let Some(group) = group else {
        return Vec::new();
    };
    let rules = main.grouping_rules();
    let mut seen = Vec::new();
    let mut rows = Vec::new();
    for member in &group.members {
        let folder = &member.project.workspace_root;
        let checkout = checkout_key(member.server, folder);
        let name = app
            .server_screen(member.server)
            .map(|screen| app.machine_name(member.server, screen))
            .filter(|name| !name.is_empty());
        let on = match &name {
            Some(name) => format!("{name} ({})", member.server),
            None => member.server.to_owned(),
        };
        let title = name.as_deref().unwrap_or("Environment");
        // Another checkout may come before it while its button is pressed.
        let key = format!("checkout-{}:{}", member.server, member.project.id);
        let open = (member.server != shown || member.project.id != project.id).then(|| {
            let (server, id) = (member.server.to_owned(), member.project.id.clone());
            Button::new("Open")
                .variant(Variant::Secondary)
                .size(Size::Xs)
                .build(look.paint())
                .label(format!("Open the settings of {folder} on {on}"))
                .on_press(move |app: &mut App| app.open_copy_page(&server, &id))
                .key(format!(
                    "checkout-open-{}:{}",
                    member.server, member.project.id
                ))
        });
        // Another project at the same folder goes by the folder's rule, but has a page of its own.
        if seen.contains(&checkout) {
            let about = format!("{folder} · {}", member.project.title);
            let row = open.map(|open| setting(look, title, &about, None, vec![open]).key(key));
            rows.extend(row);
            continue;
        }
        let index = seen.len();
        seen.push(checkout.clone());
        let own = rules.overrides.get(&checkout).copied();
        let options: Vec<SelectOption> = [SelectOption::new(INHERIT, "Use global default")]
            .into_iter()
            .chain(Mode::ALL.map(|mode| SelectOption::new(mode.id(), mode.label())))
            .collect();
        let choice = Choice::Checkout(index);
        let mut select = Select::options(format!("checkout-grouping-{index}"), options)
            .label(format!("Grouping rule for {folder} on {on}"))
            .current(Some(own.map_or(INHERIT, Mode::id)))
            .open(main.choosing() == Some(choice))
            .on_toggle(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.toggle_choice(choice);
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
                    main.set_grouping_rule(&checkout, Mode::of_id(id));
                }
            });
        if own.is_none() {
            select = select.current_label(Some(format!("Default ({})", rules.mode.label())));
        }
        let control = outlined(look, select.build(&look.kit, layer));
        let controls = open.into_iter().chain([control]).collect();
        rows.push(setting(look, title, folder, None, controls).key(key));
    }
    let note = "Grouping rule decides how each checkout joins project groups in the sidebar. \
                Changing it can move a checkout to a different project.";
    let about = rune::text(note)
        .font(SMALL.lh(18.0))
        .color(look.muted)
        .wrap();
    vec![
        heading(look, "Checkouts"),
        rune::col().key("checkouts-note").child(about),
        card(look, rows),
    ]
}
