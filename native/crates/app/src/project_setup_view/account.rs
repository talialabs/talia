//! The row of a project's own GitHub login, among its defaults.

use rune::{El, row};
use rune_kit::SelectOption;
use talia_native_parts::button::Variant;

use crate::app::Main;
use crate::app::settings::Choice;
use crate::app::trackers::project_account::ProjectAccount;
use crate::look::Look;
use crate::settings_page::{Pick, pick, setting};
use crate::sign_in_view::button;

/// The choice that follows the owner; a login holds no space.
const DEFAULT: &str = "active cli account";

const HIDDEN: &str = "••••••";

pub(super) fn account(look: &Look, main: &Main, layer: &mut Vec<El>, project: &str) -> Option<El> {
    let one = main.project_account(project)?;
    let shown = main.project_accounts_shown();
    let off = !main.may_choose_project_account();
    let mut control = vec![button(
        look,
        "project-account-show",
        if shown { "Hide" } else { "Show" },
        Variant::Ghost,
        false,
        move |main| main.show_project_accounts(!shown),
    )];
    if one.stale {
        let project = project.to_owned();
        control.push(button(
            look,
            "project-account-clear",
            "Clear override",
            Variant::Secondary,
            off,
            move |main| main.choose_project_account(&project, None),
        ));
    }
    if main.settings_unreadable() {
        control.push(button(
            look,
            "project-account-read-again",
            "Read again",
            Variant::Outline,
            false,
            Main::read_settings_again,
        ));
    }
    control.push(picker(look, main, layer, project, &one, off));
    let about = about(&one);
    let locked = main.project_account_locked();
    let about = match locked {
        Some(why) => format!("{about} {why}"),
        None => about,
    };
    let control = row().gap(6.0).items_center().children(control);
    Some(setting(look, "GitHub account", &about, None, vec![control]).key("project-account-row"))
}

fn about(one: &ProjectAccount) -> String {
    if let Some(variable) = &one.variable {
        format!("{variable} is set on the server, so it overrides this choice until it is unset.")
    } else if one.stale {
        "The chosen login is no longer signed in, so the default account is used.".to_owned()
    } else {
        format!(
            "The login pull requests in {} are read and written as. Default follows the {} owner in \
             Source control settings.",
            one.repository, one.owner
        )
    }
}

fn picker(
    look: &Look,
    main: &Main,
    layer: &mut Vec<El>,
    project: &str,
    one: &ProjectAccount,
    off: bool,
) -> El {
    let shown = main.project_accounts_shown();
    let default = match &one.default {
        Some(login) => {
            let login = if shown { login.as_str() } else { HIDDEN };
            format!("Default ({login})")
        }
        None => "Default".to_owned(),
    };
    let mut options = vec![SelectOption::new(DEFAULT, default)];
    options.extend(one.accounts.iter().enumerate().map(|(at, login)| {
        let words = if shown {
            login.clone()
        } else {
            format!("Account {}", at + 1)
        };
        SelectOption::new(login.clone(), words)
    }));
    let current = one.rule.as_deref().filter(|_| !one.stale);
    let project = project.to_owned();
    let select = pick(
        look,
        main,
        layer,
        Pick {
            choice: Choice::Setting("project-account"),
            key: "project-account",
            name: "GitHub account",
            options,
            current: Some(current.unwrap_or(DEFAULT).to_owned()),
            words: None,
            sign: None,
        },
        move |main: &mut Main, login: &str| {
            let login = (login != DEFAULT).then(|| login.to_owned());
            main.choose_project_account(&project, login);
        },
    );
    // Keyed: "Clear override" comes and goes before it.
    let held = row().key("project-account-pick").child(select);
    if off || !one.enabled {
        held.disabled(true).opacity(0.5)
    } else {
        held
    }
}
