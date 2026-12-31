//! Settings → Source control: the tools and hosts, the tokens of a host and the tracker accounts.

use rune::{El, TextEdit, Tx, col, row, text};
use rune_kit::TextInput;
use talia_native_client::providers;
use talia_native_client::trackers::{self, Account, State, Tool};
use talia_native_parts::button::{Button, Size, Variant};
use talia_native_parts::group::Group;
use talia_native_parts::values;

use crate::app::notices::Notice;
use crate::app::providers::SourceAt;
use crate::app::trackers::{Form, Removal, Target};
use crate::app::{App, Main};
use crate::look::{Look, SMALL_MEDIUM, TINY, TINY_MEDIUM, TITLE};
use crate::opened::opened;
use crate::preferences_view::{around, only_here};
use crate::secret_source_view::{Referenced, reference_field, source_select};
use crate::settings_page::{card, switch};
use crate::sign_in_view::{alert, button, over_window, redacted, strong, words};
use crate::trackers_writing_view;

mod app_sign_in;
mod rules;

pub fn page(look: &Look, main: &Main, layer: &mut Vec<El>) -> El {
    col()
        .key("source-control")
        .gap(values::GROUP_APART)
        .children(only_here(look, main, "Tools and accounts are those of"))
        .child(tools(look, main, layer))
        .child(accounts(look, main))
        .children(trackers_writing_view::settings(look, main, layer))
}

/// A group that keeps its place when a problem comes above it. `list` is its card, or what is said
/// until there is one.
fn titled(look: &Look, name: &str, actions: Vec<El>, list: El) -> El {
    Group::new(name, list)
        .actions(actions)
        .build(look.paint())
        .key(format!("title:{name}"))
}

fn failed(look: &Look, key: &str, what: &str, why: &str, again: fn(&mut Main)) -> El {
    col()
        .key(key.to_owned())
        .gap(6.0)
        .child(alert(look, &format!("{what}: {why}")))
        .child(row().child(button(
            look,
            &format!("{key}-retry"),
            "Retry",
            Variant::Secondary,
            false,
            again,
        )))
}

fn tools(look: &Look, main: &Main, layer: &mut Vec<El>) -> El {
    let rescan = button(
        look,
        "rescan",
        if main.scanning_tools() {
            "Scanning…"
        } else {
            "Rescan"
        },
        Variant::Ghost,
        main.scanning_tools(),
        Main::scan_tools,
    );
    let mut section = col().key("tools").gap(values::GROUP_APART);
    let problem = main.tools_problem().map(|why| {
        let what = "Could not scan the server environment";
        failed(look, "scan-problem", what, why, Main::scan_tools)
    });
    section = section.children(problem);
    let Some(all) = main.tools() else {
        let waiting = main
            .scanning_tools()
            .then(|| words(look, "Looking at the server…"));
        let waiting = col().children(waiting);
        return section.child(titled(
            look,
            "Source control providers",
            vec![rescan],
            waiting,
        ));
    };
    let (providers, systems): (Vec<&Tool>, Vec<&Tool>) = all.iter().partition(|tool| tool.provider);
    let mut rows = |of: &[&Tool]| of.iter().map(|one| tool(look, main, layer, one)).collect();
    section
        .child(titled(
            look,
            "Version control",
            vec![rescan],
            card(look, rows(&systems)).key("version-control"),
        ))
        .child(titled(
            look,
            "Source control providers",
            Vec::new(),
            card(look, rows(&providers)).key("providers"),
        ))
}

fn chip(look: &Look, words: &str, state: State) -> El {
    let color = match state {
        State::Good => look.text,
        State::Plain => look.muted,
        State::Off => look.faint,
    };
    row()
        .px(7.0)
        .h(20.0)
        .radius(6.0)
        .border(1.0, look.line)
        .items_center()
        .child(text(words.to_owned()).font(TINY_MEDIUM).color(color))
}

/// A login, hidden until it is pressed: neither drawn nor said until then. `what` names which
/// logins the press shows.
fn login(look: &Look, main: &Main, key: &str, name: &str, what: &str) -> El {
    let shown = main.login_shown(what);
    let mut label = "Toggle source control account visibility".to_owned();
    let (face, help) = if shown {
        label = format!("{label}: {name}");
        (name, "Click to hide account")
    } else {
        ("••••••", "Click to reveal account")
    };
    let what = what.to_owned();
    redacted(
        key,
        label,
        help,
        words(look, face.to_owned()),
        move |main| {
            main.toggle_login(&what);
        },
    )
}

/// The name of a tool or host with what is said of it: first `first`, then `about`.
fn head(
    look: &Look,
    name: &str,
    beside: Option<&str>,
    first: Option<El>,
    about: &str,
    end: Vec<El>,
) -> El {
    row()
        .px(16.0)
        .py(12.0)
        .gap(12.0)
        .items_center()
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(3.0)
                .child(
                    row()
                        .gap(8.0)
                        .items_center()
                        .child(text(name.to_owned()).font(TITLE).color(look.text))
                        .children(
                            beside.map(|words| text(words.to_owned()).font(TINY).color(look.faint)),
                        ),
                )
                .children(first)
                .children((!about.is_empty()).then(|| words(look, about))),
        )
        .children(end)
}

fn toggle(look: &Look, main: &Main, key: &str, name: &str, target: Target) -> El {
    let open = main.tracker_form().is_some_and(|form| form.of == target);
    let label = if open { "Close" } else { "Manage" };
    button(look, key, label, Variant::Ghost, false, move |main| {
        main.toggle_tracker_form(target.clone());
    })
    .label(format!("{label} {name}"))
}

fn tool(look: &Look, main: &Main, layer: &mut Vec<El>, one: &Tool) -> El {
    let keyed = trackers::keyed(&one.kind).filter(|_| one.provider);
    let fielded = trackers::fielded(&one.kind).filter(|_| one.provider);
    let mut end = vec![chip(look, one.chip.0, one.chip.1)];
    let managed = keyed.map(|one| (one.kind, one.label));
    if let Some((kind, label)) = managed.or(fielded.map(|one| (one.kind, one.label))) {
        let key = format!("host:{kind}");
        end.push(toggle(look, main, &key, label, Target::Host(kind)));
    }
    let account = one.account.as_deref().map(|account| {
        let what = format!("tool:{}", one.kind);
        let key = format!("login:{what}");
        row()
            .gap(4.0)
            .child(words(look, "Signed in as"))
            .child(login(look, main, &key, account, &what))
    });
    let version = one.version.as_deref();
    let head = head(look, &one.label, version, account, &one.summary, end);
    let logins = one.logins.iter().enumerate().map(|(at, found)| {
        let state = if found.authenticated {
            "signed in"
        } else {
            "not accepted"
        };
        let what = format!("login:{}:{at}", one.kind);
        let rest = format!("on {} · {state}", found.host);
        row()
            .px(16.0)
            .pb(4.0)
            .gap(4.0)
            .child(login(look, main, &what, &found.account, &what))
            .child(words(look, rest))
    });
    let logins: Vec<El> = logins.collect();
    let form_of = |kind| {
        main.tracker_form()
            .filter(|form| form.of == Target::Host(kind))
    };
    let open = match (keyed, fielded) {
        (Some(keyed), _) => {
            form_of(keyed.kind).map(|form| host_form(look, main, layer, keyed, form))
        }
        (None, Some(fielded)) => {
            form_of(fielded.kind).map(|form| fields_form(look, main, fielded, form))
        }
        (None, None) => None,
    };
    let rules = (one.kind == "github" && open.is_some()).then(|| rules::accounts(look, main));
    let offered = main.host_offered(&one.kind).filter(|_| one.provider);
    let offered = offered.map(|on| offer(look, main, one, on));
    // Only where the server has an app to sign in with.
    let sign_in = (one.kind == "github" && one.app_sign_in && open.is_some())
        .then(|| app_sign_in::part(look, main, one));
    let all = col()
        .key(format!("tool:{}", one.kind))
        .child(head)
        .children(logins)
        .children(offered)
        .children(sign_in)
        .children(open)
        .children(rules);
    // The hosts that have settings of their own are found one by one.
    if keyed.is_some() || fielded.is_some() {
        let id = format!("source-control-host-{}", one.kind);
        around(look, main, &id, all)
    } else {
        all
    }
}

/// Whether adding and publishing a project offer this host.
fn offer(look: &Look, main: &Main, one: &Tool, on: bool) -> El {
    let waiting = main.offering(&one.kind);
    let name = format!("Offer {} when adding or publishing a project", one.label);
    let switch = switch(look, on)
        .key(format!("offer:{}", one.kind))
        .label(name);
    let allowed = main.may_write_tokens();
    let switch = if waiting || !allowed {
        switch.aria_disabled(true).opacity(0.5)
    } else {
        let (kind, label) = (one.kind.clone(), one.label.clone());
        switch.on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.set_offered(&kind, &label, !on);
            }
        })
    };
    let why = main.locked(false).filter(|_| !allowed);
    row()
        .key("offered")
        .px(16.0)
        .pb(12.0)
        .gap(12.0)
        .items_center()
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .child(words(look, "Offer when adding or publishing a project"))
                .children(why.map(|why| words(look, why).key("locked"))),
        )
        .child(switch)
}

/// Opens a page in the browser.
fn link(look: &Look, key: &str, label: &str, url: String) -> El {
    let button = Button::new(label.to_owned())
        .variant(Variant::Ghost)
        .size(Size::Xs)
        .build(look.paint())
        .on_press(move |app: &mut App, tx: &mut Tx| {
            if tx.open_url(&url).is_err()
                && let Some(main) = app.main_mut()
            {
                main.notify(Notice::error("Unable to open link").text(url.clone()));
            }
        })
        .key(key.to_owned());
    row().child(button)
}

fn labelled(look: &Look, label: &str, input: El) -> El {
    col()
        .gap(4.0)
        .child(text(label.to_owned()).font(SMALL_MEDIUM).color(look.text))
        .child(input)
}

fn input(
    look: &Look,
    key: &str,
    label: &str,
    input: TextInput,
    off: bool,
    edit: impl Fn(&mut Main) -> Option<&mut TextEdit> + 'static,
) -> El {
    input
        .label(label.to_owned())
        .width(None)
        .disabled(off)
        .on_edit(move |app: &mut App| app.field(|main| edit(main)))
        .on_submit(|app: &mut App, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.save_token();
            }
        })
        .build(&look.kit)
        .key(key.to_owned())
}

/// The hidden field of the form's token.
fn token(look: &Look, label: &str, form: &Form) -> El {
    let field = TextInput::new(&form.token).secure();
    let field = input(
        look,
        "token",
        label,
        field,
        form.saving,
        Main::tracker_token_mut,
    );
    labelled(look, label, opened(field, "token"))
}

fn save(look: &Look, main: &Main, label: &str, form: &Form) -> El {
    let label = if form.saving { "Saving…" } else { label };
    let account = !matches!(form.of, Target::Host(_));
    let off = form.saving
        || main.locked(account).is_some()
        || main.form_managed().is_some()
        || !main.has_token_to_save();
    button(
        look,
        "save-token",
        label,
        Variant::Secondary,
        off,
        Main::save_token,
    )
}

fn remove(look: &Look, main: &Main, label: &str, removal: Removal) -> El {
    let key = format!("remove:{}", removal.key());
    button(
        look,
        &key,
        label,
        Variant::Ghost,
        main.locked(removal.is_account()).is_some() || main.removal_managed(&removal).is_some(),
        move |main| {
            main.ask_forget(removal.clone());
        },
    )
}

/// Beside the buttons that are off: why they are.
fn why_locked(look: &Look, main: &Main, account: bool) -> Option<El> {
    let managed = main.form_managed().filter(|_| !account);
    let why = managed.or_else(|| main.locked(account).map(str::to_owned))?;
    let line = col().grow(1.0).min_w(0.0).child(words(look, why));
    Some(line.key("locked"))
}

/// A host's token: typed here, or read from a secret provider.
fn host_token(
    look: &Look,
    main: &Main,
    layer: &mut Vec<El>,
    keyed: &trackers::Keyed,
    form: &Form,
) -> El {
    let sources = providers::sources(main.server_config().value());
    let committed = main.forge_reference();
    let provider = form.source.provider(committed.as_ref());
    let label = format!("{} token", keyed.label);
    let source = source_select(
        look,
        main,
        layer,
        &sources,
        SourceAt::Forge,
        ("token-source".to_owned(), &label),
        provider,
    );
    let value = match provider {
        Some(provider) => {
            let one = Referenced {
                key: "token".to_owned(),
                label: label.clone(),
                known: sources.iter().any(|one| one.id == provider),
                committed: committed.as_ref(),
                draft: &form.source,
            };
            let path = TextInput::new(&form.source.reference)
                .placeholder(providers::placeholder(one.known))
                .on_blur(|app: &mut App, _: &mut Tx| {
                    if let Some(main) = app.main_mut() {
                        main.commit_reference(SourceAt::Forge);
                    }
                });
            let path = input(
                look,
                "token-reference",
                &format!("{label} reference"),
                path,
                form.saving,
                |main| main.tracker_path_mut(),
            );
            labelled(look, "Token", reference_field(look, main, one, Some(path)))
        }
        None => token(look, "Token", form),
    };
    let source = source.map(|source| col().justify_end().child(source));
    row()
        .gap(6.0)
        .items_end()
        .children(source)
        .child(col().grow(1.0).min_w(0.0).child(value))
}

fn host_form(
    look: &Look,
    main: &Main,
    layer: &mut Vec<El>,
    keyed: &trackers::Keyed,
    form: &Form,
) -> El {
    let about = format!(
        "A token saved here is used before {} and the {} login, so {} works without the {}. Give it \
         {}.",
        keyed.variable, keyed.cli, keyed.label, keyed.cli_label, keyed.access
    );
    let saved = main.saved_hosts(keyed);
    let unknown =
        (!main.knows_tokens()).then(|| words(look, "Reading which tokens the server keeps…"));
    let none = (main.knows_tokens() && saved.is_empty()).then(|| {
        words(
            look,
            format!(
                "No token saved; the server uses {} or the {} login.",
                keyed.variable, keyed.cli
            ),
        )
    });
    let held = saved.into_iter().map(|host| {
        let removal = Removal::Token {
            kind: keyed.kind,
            host: host.clone(),
        };
        row()
            .key(format!("saved:{host}"))
            .gap(8.0)
            .items_center()
            .child(
                col()
                    .grow(1.0)
                    .min_w(0.0)
                    .child(words(look, format!("Saved for {host}."))),
            )
            .child(
                remove(look, main, "Remove", removal).label(format!("Remove the token of {host}")),
            )
    });
    let typed = TextInput::new(&form.host).on_change(|app: &mut App, _: &mut Tx| {
        if let Some(main) = app.main_mut() {
            main.tracker_host_typed();
        }
    });
    let host = input(
        look,
        "token-host",
        "Host",
        typed,
        form.saving,
        Main::tracker_host_mut,
    );
    let problem = form
        .problem
        .as_deref()
        .map(|why| alert(look, why).key("form-problem"));
    let create = keyed.new_token_url(&form.host.text);
    let create = create.map(|url| link(look, "new-token", "Create a token", url).key("create"));
    col()
        .key("host-form")
        .px(16.0)
        .pb(14.0)
        .gap(10.0)
        .child(words(look, about))
        .children(create)
        .children(unknown)
        .children(none)
        .child(col().key("saved-tokens").gap(6.0).children(held))
        .child(
            row()
                .key("token-fields")
                .gap(8.0)
                .child(col().w(180.0).child(labelled(look, "Host", host)))
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .child(host_token(look, main, layer, keyed, form)),
                ),
        )
        .children(problem)
        .child(
            row()
                .key("token-save")
                .gap(8.0)
                .justify_end()
                .children(why_locked(look, main, false))
                .child(save(look, main, "Save", form)),
        )
}

fn fields_form(look: &Look, main: &Main, one: &trackers::Fielded, form: &Form) -> El {
    let removal = main.removal_of_fields(one.kind);
    let saved = removal.as_ref().map(|removal| {
        let line = format!("Saved: {}.", main.name_of(removal));
        col()
            .grow(1.0)
            .min_w(0.0)
            .child(words(look, line.replacen("the saved ", "", 1)))
    });
    let remove = removal.map(|removal| {
        let name = format!("Remove {}", main.name_of(&removal));
        remove(look, main, "Remove", removal).label(name)
    });
    let slots = one.slots.iter().zip(&form.fields).enumerate();
    let fields = slots.map(|(index, (slot, (_, edit)))| {
        let mut field = TextInput::new(edit).placeholder(slot.placeholder);
        if slot.secret {
            field = field.secure();
        }
        let field = input(
            look,
            &format!("field:{}", slot.key),
            slot.label,
            field,
            form.saving || !main.knows_tokens(),
            move |main| main.tracker_field_mut(index),
        );
        labelled(look, slot.label, field).child(words(look, slot.about))
    });
    let problem = form
        .problem
        .as_deref()
        .map(|why| alert(look, why).key("form-problem"));
    let create = one
        .link
        .map(|(label, url)| link(look, "new-token", label, url.to_owned()).key("create"));
    let label = if form.saving { "Saving…" } else { "Save" };
    let idle = !main.knows_tokens() || !main.has_fields_to_send();
    let off = form.saving || idle || main.locked(false).is_some();
    let save = button(
        look,
        "save-token",
        label,
        Variant::Secondary,
        off,
        Main::save_token,
    );
    col()
        .key("fields-form")
        .px(16.0)
        .pb(14.0)
        .gap(10.0)
        .children(fields)
        .children(create)
        .children(problem)
        .child(
            row()
                .key("token-save")
                .gap(8.0)
                .items_center()
                .justify_end()
                .children(saved.map(|saved| saved.key("saved")))
                .children(why_locked(look, main, false))
                .children(remove)
                .child(save),
        )
}

fn accounts(look: &Look, main: &Main) -> El {
    let mut section = col().key("trackers").gap(values::GROUP_GAP);
    let problem = main.accounts_problem().map(|why| {
        let what = "Could not load issue trackers";
        failed(look, "trackers-load", what, why, Main::read_accounts)
    });
    section = section.children(problem);
    // Shown once the list above it has its length, so that no button moves away under the pointer.
    let above = main.tools().is_some() || main.tools_problem().is_some();
    let Some(all) = main.tracker_accounts().filter(|_| above) else {
        let waiting = main
            .accounts_problem()
            .is_none()
            .then(|| words(look, "Looking for issue trackers…"));
        let waiting = col().children(waiting);
        return section.child(titled(look, "Issue trackers", Vec::new(), waiting));
    };
    if all.is_empty() {
        return section;
    }
    // A tracker that has an account can get another.
    let more: Vec<&Account> = all
        .iter()
        .filter(|one| one.id.is_none() && main.adds_accounts())
        .filter(|first| {
            first.connected
                || all
                    .iter()
                    .any(|one| one.tracker == first.tracker && one.id.is_some())
        })
        .collect();
    // One account at a time: a second press would put the form away, with what is typed.
    let adding_one = main
        .tracker_form()
        .is_some_and(|form| matches!(form.of, Target::Add(_)));
    let adds = more.iter().map(|first| {
        let target = Target::Add(first.tracker.clone());
        let label = if more.len() == 1 {
            "Add account".to_owned()
        } else {
            format!("Add {} account", first.name)
        };
        let key = format!("add:{}", first.tracker);
        button(
            look,
            &key,
            &label,
            Variant::Ghost,
            adding_one,
            move |main| {
                main.toggle_tracker_form(target.clone());
            },
        )
    });
    let adds: Vec<El> = adds.collect();
    let mut rows: Vec<El> = all.iter().map(|one| account(look, main, one)).collect();
    let adding = main.tracker_form().and_then(|form| match &form.of {
        Target::Add(tracker) => {
            let first = all.iter().find(|one| &one.tracker == tracker)?;
            Some(new_account(look, main, first, form))
        }
        _ => None,
    });
    rows.extend(adding);
    section.child(titled(
        look,
        "Issue trackers",
        adds,
        card(look, rows).key("tracker-accounts"),
    ))
}

fn account(look: &Look, main: &Main, one: &Account) -> El {
    let target = Target::Account(one.key());
    let key = format!("tracker:{}", one.key());
    let end = vec![toggle(look, main, &key, &one.name, target.clone())];
    let head = head(
        look,
        &one.name,
        one.workspace.as_deref(),
        None,
        &one.summary(),
        end,
    );
    let open = main
        .tracker_form()
        .filter(|form| form.of == target)
        .map(|form| {
            let label = if one.connected { "Replace" } else { "Connect" };
            let disconnect = one.connected.then(|| {
                remove(look, main, "Disconnect", Removal::of(one))
                    .label(format!("Disconnect {}", one.name))
            });
            let about = format!("New {}. Stored on the server.", one.key_label);
            credentials(look, one, form, &about).child(
                row()
                    .key("token-save")
                    .gap(8.0)
                    .justify_end()
                    .children(why_locked(look, main, true))
                    .children(disconnect)
                    .child(save(look, main, label, form)),
            )
        });
    let bindings = open.as_ref().and_then(|_| rules::bindings(look, main, one));
    col()
        .key(format!("account:{}", one.key()))
        .child(head)
        .children(open)
        .children(bindings)
}

fn new_account(look: &Look, main: &Main, first: &Account, form: &Form) -> El {
    let about = format!("For the new {} account.", first.name);
    let tracker = first.tracker.clone();
    let cancel = button(
        look,
        "add-cancel",
        "Cancel",
        Variant::Ghost,
        false,
        move |main| main.toggle_tracker_form(Target::Add(tracker.clone())),
    );
    col()
        .key("new-account")
        .child(
            row()
                .px(16.0)
                .py(12.0)
                .child(strong(look, format!("New {} account", first.name))),
        )
        .child(
            credentials(look, first, form, &about).child(
                row()
                    .key("token-save")
                    .gap(8.0)
                    .justify_end()
                    .children(why_locked(look, main, true))
                    .child(cancel)
                    .child(save(look, main, "Connect", form)),
            ),
        )
}

/// The tracker's own fields and its key.
fn credentials(look: &Look, one: &Account, form: &Form, about: &str) -> El {
    let fields =
        one.fields
            .iter()
            .zip(&form.fields)
            .enumerate()
            .map(|(index, (field, (_, edit)))| {
                let input = input(
                    look,
                    &format!("field:{}", field.key),
                    &field.label,
                    TextInput::new(edit).placeholder(field.placeholder.clone()),
                    form.saving,
                    move |main| main.tracker_field_mut(index),
                );
                labelled(look, &field.label, input)
            });
    let problem = form
        .problem
        .as_deref()
        .map(|why| alert(look, why).key("form-problem"));
    col()
        .key("credentials")
        .px(16.0)
        .pb(14.0)
        .gap(10.0)
        .children(fields)
        .child(token(look, &one.key_label, form).key("token-field"))
        .child(words(look, about))
        .children(problem)
}

/// The question before a token or an account is taken away.
pub fn question(look: &Look, main: &Main, window: (f32, f32)) -> Option<El> {
    let asked = main.forget_asked()?.clone();
    let name = main.name_of(&asked);
    let (ask, yes) = match &asked {
        Removal::Token { .. } | Removal::Fields { .. } => (format!("Remove {name}?"), "Remove"),
        Removal::Account { projects, .. } => {
            let lose = match projects {
                0 => "No project is bound to it.".to_owned(),
                1 => "1 project bound to it loses its binding.".to_owned(),
                n => format!("{n} projects bound to it lose their binding."),
            };
            (format!("Disconnect {name}? {lose}"), "Disconnect")
        }
    };
    let locked = main.locked(asked.is_account());
    let answer = |key: String, label: &str, variant, yes: bool| {
        let asked = asked.clone();
        button(
            look,
            &key,
            label,
            variant,
            yes && locked.is_some(),
            move |main| {
                main.answer_forget(&asked, yes);
            },
        )
    };
    let why = locked.map(|why| words(look, why).key("locked"));
    let content = col().gap(14.0).child(words(look, ask)).children(why).child(
        row()
            .key("answers")
            .gap(8.0)
            .justify_end()
            .child(answer(
                format!("remove-no:{}", asked.key()),
                "Cancel",
                Variant::Secondary,
                false,
            ))
            .child(answer(
                format!("remove-yes:{}", asked.key()),
                yes,
                Variant::DestructiveOutline,
                true,
            )),
    );
    Some(over_window(
        look,
        "remove-question",
        420.0_f32.min(window.0 - 32.0),
        Main::dismiss_forget,
        content,
    ))
}
