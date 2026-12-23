//! The account rules under GitHub, and the projects under a tracker's account.

use rune::{El, col, row, text};
use rune_kit::ButtonVariant;
use serde_json::Value;
use talia_native_client::trackers::Account;
use talia_native_client::trackers_rules::{self as rules, Change, Group};

use crate::app::{App, Main};
use crate::look::{Look, SMALL, SMALL_MEDIUM};
use crate::settings_page::switch;
use crate::sign_in_view::{button, words};

/// What shows every login of the rules.
const SHOWN: &str = "rules";

/// A login as it is said in a list: by its place until the logins are asked for.
fn said(main: &Main, group: &Group, login: &str) -> String {
    if main.login_shown(SHOWN) {
        return login.to_owned();
    }
    match group.selectable.iter().position(|one| one == login) {
        Some(at) => format!("Account {}", at + 1),
        None => "Hidden account".to_owned(),
    }
}

/// One choice of a list: its key, its words, whether it is chosen and what a press does.
type Choice = (String, String, bool, Box<dyn Fn(&mut Main)>);

/// A button that says what is chosen, and while it is open the choices under it: the key, whether
/// it is off, and each choice with its words, whether it is chosen and what a press does.
fn chooser(
    look: &Look,
    main: &Main,
    (key, name, current): (&str, &str, &str),
    off: bool,
    many: bool,
    options: Vec<Choice>,
) -> El {
    let open = main.chooser() == Some(key);
    let kept = key.to_owned();
    let head = button(
        look,
        key,
        current,
        ButtonVariant::Neutral,
        off,
        move |main| main.toggle_chooser(&kept),
    )
    .label(format!("{name}: {current}"))
    .expanded(open);
    let list = open.then(|| {
        let rows = options.into_iter().map(|(id, said, on, press)| {
            let mark = text(if on { "✓" } else { "" }).font(SMALL).color(look.text);
            let row = row()
                .key(format!("{key}:{id}"))
                .role(if many { "checkbox" } else { "option" })
                .focusable(true)
                .label(said.clone())
                .checked(on)
                .h(26.0)
                .px(8.0)
                .gap(8.0)
                .radius(6.0)
                .items_center()
                .hover(look.hover)
                .child(col().w(12.0).child(mark))
                .child(text(said).font(SMALL).color(look.text));
            if off {
                return row.aria_disabled(true).opacity(0.5);
            }
            row.on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    press(main);
                }
            })
        });
        col()
            .key(format!("{key}-list"))
            .px(4.0)
            .py(4.0)
            .gap(1.0)
            .radius(8.0)
            .border(1.0, look.line)
            .children(rows.collect::<Vec<_>>())
    });
    col()
        .key(format!("{key}-chooser"))
        .gap(4.0)
        .child(row().justify_end().child(head))
        .children(list)
}

/// A line with words on the left and a control on the right.
fn line(look: &Look, key: &str, said: &str, end: El) -> El {
    row()
        .key(key.to_owned())
        .gap(12.0)
        .items_start()
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .pt(5.0)
                .child(words(look, said.to_owned())),
        )
        .child(col().w(260.0).child(end))
}

/// Which `gh` login each host uses. Shown while GitHub's row is open.
pub fn accounts(look: &Look, main: &Main) -> El {
    let section = col().key("account-rules").px(16.0).pb(14.0).gap(14.0);
    let groups = main.github_groups();
    if main.tools().is_none() || !main.knows_tokens() {
        return section.child(words(look, "Reading the accounts…"));
    }
    if groups.is_empty() {
        return section.child(words(
            look,
            "Sign in with `gh auth login` on the server host, then rescan to choose accounts here.",
        ));
    }
    let why = main.rules_locked();
    let shown = main.login_shown(SHOWN);
    let (eye, eye_name) = if shown {
        ("Hide accounts", "Hide GitHub accounts")
    } else {
        ("Reveal accounts", "Reveal GitHub accounts")
    };
    let eye = button(
        look,
        "reveal-accounts",
        eye,
        ButtonVariant::Ghost,
        false,
        |main| main.toggle_login(SHOWN),
    )
    .label(eye_name);
    section
        .child(words(
            look,
            "Choose which gh login each GitHub host uses, or turn a host off.",
        ))
        .child(row().justify_end().child(eye))
        .children(
            groups
                .iter()
                .map(|group| host(look, main, group, why.is_some())),
        )
        .children(why.map(|why| words(look, why).key("rules-locked")))
        .children(main.settings_unreadable().then(|| {
            row().child(button(
                look,
                "read-settings-again",
                "Read again",
                ButtonVariant::Outline,
                false,
                Main::read_settings_again,
            ))
        }))
}

fn host(look: &Look, main: &Main, group: &Group, locked: bool) -> El {
    let name = group.host.clone();
    let choice = main.github_hosts()[&group.host].clone();
    let enabled = choice["enabled"].as_bool().unwrap_or(true);
    let pinned = choice["account"].as_str();
    let stale = pinned.is_some_and(|one| !group.selectable.iter().any(|login| login == one));
    let off = locked || !enabled;
    let toggle = switch(look, enabled)
        .key(format!("use:{name}"))
        .label(format!("Use GitHub on {name}"));
    let toggle = if locked {
        toggle.aria_disabled(true).opacity(0.5)
    } else {
        let host = name.clone();
        toggle.on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.change_host_rule(&host, &Change::Enabled(!enabled));
            }
        })
    };
    let signed = match group.selectable.as_slice() {
        [one] => Some(
            row()
                .gap(4.0)
                .child(words(look, "Signed in as"))
                .child(super::login(
                    look,
                    main,
                    &format!("login:{name}"),
                    one,
                    SHOWN,
                )),
        ),
        _ => None,
    };
    let head = row()
        .gap(12.0)
        .items_center()
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .child(text(name.clone()).font(SMALL_MEDIUM).color(look.text))
                .children(signed),
        )
        .child(toggle);
    let mut section = col().key(format!("rules:{name}")).gap(8.0).child(head);
    if group.selectable.len() > 1 {
        let active = group.active.as_ref().filter(|_| main.login_shown(SHOWN));
        let active = active.map_or_else(
            || "Active gh account".to_owned(),
            |one| format!("Active gh account ({one})"),
        );
        let now = match pinned {
            Some(one) if !stale => said(main, group, one),
            _ => active.clone(),
        };
        let mut options = vec![pin(&name, "active", active, pinned.is_none(), None)];
        options.extend(group.selectable.iter().map(|one| {
            pin(
                &name,
                one,
                said(main, group, one),
                pinned == Some(one),
                Some(one.clone()),
            )
        }));
        let key = format!("pin:{name}");
        let label = format!("GitHub account for {name}");
        let pick = chooser(look, main, (&key, &label, &now), off, false, options);
        section = section.child(line(look, "default", "Default account", pick));
    }
    if stale {
        let host = name.clone();
        let back = button(
            look,
            &format!("unpin:{name}"),
            "Use active login",
            ButtonVariant::Neutral,
            locked,
            move |main| main.change_host_rule(&host, &Change::Account(None)),
        );
        section = section.child(line(
            look,
            "stale",
            "The chosen login is no longer signed in, so the active gh login is used.",
            row().justify_end().child(back),
        ));
    }
    let broken = group.broken.iter().enumerate();
    section = section.children(broken.map(|(at, (login, error))| {
        let why = error
            .as_deref()
            .unwrap_or("gh reports this login as invalid.");
        // By its place, so that no key holds the login either.
        let key = format!("login:broken:{name}:{at}");
        row()
            .key(format!("broken:{name}:{at}"))
            .gap(4.0)
            .child(super::login(look, main, &key, login, SHOWN))
            .child(words(look, format!("can't be used: {why}")))
    }));
    let saved = rules::rules(&choice);
    if group.selectable.len() > 1 || !saved.is_empty() {
        section = section.child(overrides(look, main, group, &choice, saved, off));
    }
    let variable = group.variable.as_ref().map(|variable| {
        words(
            look,
            format!(
                "{variable} is set on the server, so it overrides the account chosen here until it \
                 is unset."
            ),
        )
        .key("variable")
    });
    section.children(variable)
}

/// One choice of a host's default account.
fn pin(host: &str, id: &str, said: String, on: bool, account: Option<String>) -> Choice {
    let host = host.to_owned();
    let press = move |main: &mut Main| {
        main.change_host_rule(&host, &Change::Account(account.clone()));
    };
    (id.to_owned(), said, on, Box::new(press))
}

fn overrides(
    look: &Look,
    main: &Main,
    group: &Group,
    choice: &Value,
    saved: Vec<(bool, String, String)>,
    off: bool,
) -> El {
    let host = &group.host;
    let (owners, repositories) = rules::candidates(host, main.identities(), choice);
    let none = owners.is_empty() && repositories.is_empty();
    let add = owners
        .into_iter()
        .map(|one| (true, one))
        .chain(repositories.into_iter().map(|one| (false, one)));
    let options = add
        .filter_map(|(owner, name)| {
            let account = rules::starting(group, choice, owner, &name)?;
            let kind = if owner { "owner" } else { "repository" };
            let said = format!("{name} ({kind})");
            let change = Change::Rule {
                owner,
                name: name.clone(),
                account: Some(account),
            };
            let at = host.clone();
            let press: Box<dyn Fn(&mut Main)> =
                Box::new(move |main| main.change_host_rule(&at, &change));
            Some((format!("{kind}:{name}"), said, false, press))
        })
        .collect();
    let key = format!("add-override:{host}");
    let menu = chooser(
        look,
        main,
        (&key, "Add an override on this host", "Add override"),
        off || none || group.selectable.len() < 2,
        false,
        options,
    );
    let rows = saved
        .into_iter()
        .map(|(owner, name, account)| rule(look, main, group, choice, (owner, name, account), off));
    let rows: Vec<El> = rows.collect();
    let empty = rows.is_empty().then(|| {
        words(
            look,
            "Every repository uses the default account. Add an override to use another login for \
             one owner or repository.",
        )
    });
    col()
        .key("overrides")
        .gap(8.0)
        .child(line(look, "add", "Overrides", menu))
        .children(rows)
        .children(empty)
}

fn rule(
    look: &Look,
    main: &Main,
    group: &Group,
    choice: &Value,
    (owner, name, account): (bool, String, String),
    off: bool,
) -> El {
    let host = group.host.clone();
    let kind = if owner { "owner" } else { "repository" };
    let id = format!("{host}:{kind}:{name}");
    let stale = !group.selectable.contains(&account);
    let change = |account: Option<String>| {
        let host = host.clone();
        let change = Change::Rule {
            owner,
            name: name.clone(),
            account,
        };
        move |main: &mut Main| main.change_host_rule(&host, &change)
    };
    let options = group
        .selectable
        .iter()
        .map(|one| {
            let press: Box<dyn Fn(&mut Main)> = Box::new(change(Some(one.clone())));
            (one.clone(), said(main, group, one), *one == account, press)
        })
        .collect();
    let key = format!("rule:{id}");
    let label = format!("GitHub account for {name} on {host}");
    let now = said(main, group, &account);
    let pick = chooser(look, main, (&key, &label, &now), off, false, options);
    let remove = button(
        look,
        &format!("drop:{id}"),
        "Remove",
        ButtonVariant::Ghost,
        off,
        change(None),
    )
    .label(format!("Remove override for {name}"));
    let about = if stale {
        let owners = name
            .split_once('/')
            .and_then(|(owner, _)| choice["owners"][owner].as_str())
            .filter(|login| group.selectable.iter().any(|one| one == login));
        let used = match owners {
            Some(login) if main.login_shown(SHOWN) => format!("the owner's {login}"),
            Some(_) => "the owner's account".to_owned(),
            None => "the default account".to_owned(),
        };
        format!("{name}: this login is no longer signed in, so {used} is used.")
    } else if owner {
        format!("{name} · all of this owner's repositories")
    } else {
        name.clone()
    };
    row()
        .key(format!("override:{id}"))
        .gap(8.0)
        .items_start()
        .child(col().grow(1.0).child(line(look, "rule", &about, pick)))
        .child(remove)
}

/// Which of the tracker's scopes each project reads through this account.
pub fn bindings(look: &Look, main: &Main, one: &Account) -> Option<El> {
    let projects = &main.view.shell.projects;
    let usable = one.connected && one.account.is_some();
    let teams = !one.scopes.is_empty() || !one.bound.is_empty();
    if !usable || !teams || projects.is_empty() {
        return None;
    }
    let noun = &one.scope_noun;
    let off = main.locked(true).is_some();
    let about = format!(
        "Pick one or more {name} {noun}s for each project. Their issues list beside the \
         repository's own, and agents file new issues in the first one unless asked for another.",
        name = one.name
    );
    let rows = projects.iter().map(|project| {
        let bound = one.bound_scopes(&project.id);
        let named = |key: &String| {
            let found = one.scopes.iter().find(|(scope, _)| scope == key);
            found.map_or_else(|| key.clone(), |(_, name)| name.clone())
        };
        let said: Vec<String> = bound.iter().map(named).collect();
        let now = if said.is_empty() {
            "Not bound".to_owned()
        } else {
            said.join(", ")
        };
        let options = rules::scope_options(&one.scopes, &bound)
            .into_iter()
            .filter(|(_, _, addable)| *addable)
            .map(|(scope, name, _)| {
                let on = bound.contains(&scope);
                let (account, id, key) = (one.key(), project.id.clone(), scope.clone());
                let press: Box<dyn Fn(&mut Main)> =
                    Box::new(move |main| main.pick_scope(&account, &id, &key));
                (scope.clone(), format!("{name} ({scope})"), on, press)
            })
            .collect();
        let key = format!("bind:{}:{}", one.key(), project.id);
        let label = format!("{} {noun} for {}", one.name, project.title);
        let pick = chooser(look, main, (&key, &label, &now), off, true, options);
        line(
            look,
            &format!("project:{}", project.id),
            &project.title,
            pick,
        )
    });
    Some(
        col()
            .key("bindings")
            .px(16.0)
            .pb(14.0)
            .gap(8.0)
            .child(words(look, about))
            .children(rows.collect::<Vec<_>>()),
    )
}
