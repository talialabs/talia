//! The first start: what is drawn of the server on this computer.

use rune::{Align, El, ScrollSpec, Tx, col, el, row, text};
use serde_json::Value;
use talia_native_client::first_run::welcome::{self, Agent, Candidate, Scan, State};
use talia_native_client::first_run::{Status, app_import};
use talia_native_client::time::{self, Millis};
use talia_native_parts::button;
use talia_native_parts::button::{Button, Size, Variant};
use talia_native_parts::checkbox::Checkbox;
use talia_native_parts::values;

use crate::app::first_run::{Pick, Scanned, Welcome};
use crate::app::settings::Page;
use crate::app::welcome_pages::Place;
use crate::app::{App, Main};
use crate::keys::{comes, meant, meant_here};
use crate::logo;
use crate::look::{HEADING, Look, SMALL, SMALL_MEDIUM, TINY, TINY_MEDIUM};
use crate::{
    connect_setup_view, notices_view, offline_view, providers_view, rows, sessions_view,
    settings_page, sign_in_view, updates_view,
};

/// What the import from the other app does.
const OTHER_APP: &str = "An agent brings its threads, projects and settings in a new chat. It \
                         says how much disk space that takes, asks before it starts, and goes \
                         with you through what is left. T3 Code keeps everything.";
const KEYS_COPIED: &str = "talia copies them itself and does not show them to the agent that \
                           imports. Agents that use an account get its key, as in T3 Code. A key \
                           that talia has already stays. Sign-ins, tokens and passwords do not \
                           come.";
/// The width of the welcome's column, as the web app's (`max-w-3xl`).
const WIDTH: f32 = 768.0;

/// A change of the shown server's state, from a press.
fn on_main(change: impl Fn(&mut Main) + 'static) -> impl Fn(&mut App) + 'static {
    move |app: &mut App| {
        if let Some(main) = app.main_mut() {
            change(main);
        }
    }
}

fn small(look: &Look, words: &str, variant: Variant, press: impl Fn(&mut App) + 'static) -> El {
    Button::new(words)
        .variant(variant)
        .size(Size::Compact)
        .build(look.paint())
        .on_press(press)
        .key(words.to_owned())
}

fn muted(look: &Look, words: impl Into<String>) -> El {
    text(words.into())
        .font(SMALL.lh(19.0))
        .color(look.muted)
        .wrap()
}

/// The whole window while the welcome is shown: agents, then projects, then "Start".
pub(crate) fn welcome(
    app: &App,
    main: &Main,
    welcome: &Welcome,
    dark: bool,
    window: (f32, f32),
) -> El {
    let look = &app.look(dark);
    let mut questions = Vec::new();
    updates_view::dialog(app, main, dark, &mut questions);
    let config = main.server_config().value();
    let later = match welcome.place {
        Place::Agents => None,
        Place::OtherApp => Some(other_app_page(look, config, main.import_copies_keys())),
        Place::Connect => Some(connect_setup_view::last_page(look, app, welcome.imports)),
    };
    if let Some(page) = later {
        return frame(app, main, dark, window, page, questions);
    }
    let (first, others) = welcome::agents(config);
    let all = first.iter().chain(&others);
    let ready = all.filter(|one| one.state == State::Ready).count();
    let (title, words) = match ready {
        0 => (
            "Set up your agents.",
            "Install, sign in, paste a code.".to_owned(),
        ),
        1 => ("You're set.", "1 agent ready.".to_owned()),
        many => ("You're set.", format!("{many} agents ready.")),
    };
    let sources = main.projects_open().then(|| welcome::sources(config));
    let sources = sources.flatten();
    let (title, words) = match &sources {
        Some(sources) if welcome.review => (
            "Import projects and their threads",
            format!("From your {sources} history."),
        ),
        _ => ("Welcome to talia", format!("{title} {words}")),
    };
    let problem = main.settings_problem().map(|words| {
        text(words.to_owned())
            .role("alert")
            .font(TINY)
            .color(look.failed)
            .wrap()
    });
    // Those that are on this computer are shown; "more" is for the ones that are off or not here,
    // and for the ACP Registry's.
    let found = |one: &&Agent| matches!(one.state, State::Ready | State::SignIn | State::Attention);
    let toggle = if welcome.more {
        "Fewer agents"
    } else {
        "Add more agents"
    };
    // An organization's policy can leave no registry.
    let allowed = main.registry_allowed();
    let more = (allowed || others.iter().any(|one| !found(&one))).then(|| {
        row()
            .key("add")
            .child(small(look, toggle, Variant::Ghost, on_main(Main::welcome_more)).key("more"))
    });
    let shown = (first.iter()).chain((others.iter()).filter(|one| welcome.more || found(one)));
    let agents = col()
        .key("agents")
        .gap(8.0)
        .child(agents_head(look, welcome, config))
        .children(shown.map(|one| agent(look, main, one, config)))
        .children(more)
        .children((welcome.more && allowed).then(|| registry(look, main)));
    let projects = match &welcome.listing.result {
        // Also when no agent is ready any more.
        Some(came) => Some(projects_part(look).child(sessions_view::result(look, came))),
        None => sources.map(|sources| projects(app, look, main, welcome, &sources)),
    };
    let end = footer(app, main, look, welcome, ready);
    // What it was opened for comes first. The first start has a page of its own for the other app.
    let parts: Vec<El> = if welcome.review {
        let other = main
            .other_app_is_there()
            .then(|| other_app(look, main, config, welcome.importing));
        (other.into_iter().chain(projects))
            .chain([end, agents])
            .collect()
    } else {
        // Opened again it is this page alone, so the other app's card stands on it.
        let other = (welcome.reopened && main.other_app_is_there())
            .then(|| other_app(look, main, config, welcome.importing));
        ([agents].into_iter().chain(projects))
            .chain(other)
            .chain([end])
            .collect()
    };
    let page = col()
        .key("welcome-page")
        .w_full()
        .max_w(WIDTH)
        .px(24.0)
        .pt(24.0)
        .pb(32.0)
        .gap(24.0)
        .child(
            col()
                .gap(4.0)
                .child(logo::large(look).mb(12.0))
                .child(text(title).role("heading").font(HEADING).color(look.text))
                .child(muted(look, words)),
        )
        .children(problem)
        .children(parts);
    frame(app, main, dark, window, page, questions)
}

/// What stands around either page of the welcome.
fn frame(
    app: &App,
    main: &Main,
    dark: bool,
    window: (f32, f32),
    page: El,
    questions: Vec<El>,
) -> El {
    let look = &app.look(dark);
    col()
        .key("welcome")
        .role("main")
        .label("Welcome")
        .w_full()
        .h_full()
        .fill(look.window)
        // The window is moved by it.
        .child(el().h(44.0).w_full().window_drag())
        // A server that is away is said here too.
        .children(offline_view::on_page(look, main))
        .child(
            col()
                .key("welcome-scroll")
                .grow(1.0)
                .min_h(0.0)
                .items_center()
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(page),
        )
        // The wizard of "Browse".
        .children(providers_view::dialogs(look, main, window))
        .children(sign_in_view::dialogs(look, main, window))
        // The question before a downloaded program is removed.
        .children(questions)
        .children(notices_view::view(app, main, dark, window.0))
        .child(notices_view::hears_dialogs())
}

/// "More agents in the ACP Registry".
fn registry(look: &Look, main: &Main) -> El {
    let browse = Button::new("Browse")
        .variant(Variant::Outline)
        .size(Size::Compact)
        .disabled(main.providers_read_only())
        .build(look.paint())
        .on_press(on_main(Main::welcome_browse_agents))
        .key("browse-registry");
    row()
        .key("registry")
        .gap(8.0)
        .items_center()
        .child(muted(look, "More agents in the ACP Registry"))
        .child(el().grow(1.0))
        .child(browse)
}

fn heading(look: &Look, words: &'static str) -> El {
    text(words)
        .role("heading")
        .font(TINY_MEDIUM)
        .color(look.section)
}

fn card(look: &Look) -> El {
    col()
        .padding(12.0)
        .gap(6.0)
        .radius(values::CARD)
        .fill(look.raised)
        .border(1.0, look.line)
}

/// "Agents", and "Set up all" where there is more than one to set up.
fn agents_head(look: &Look, welcome: &Welcome, config: &Value) -> El {
    let all = welcome::to_set_up(config);
    let queued = (all.iter()).all(|one| welcome.setup.contains(&one.instance));
    let set_up = (all.len() > 1).then(|| {
        Button::new("Set up all")
            .variant(Variant::Ghost)
            .size(Size::Compact)
            .disabled(queued)
            .build(look.paint())
            .on_press(on_main(Main::welcome_set_up_all))
            .key("set-up-all")
    });
    row()
        .items_center()
        .child(heading(look, "Agents"))
        .child(el().grow(1.0))
        .children(set_up)
}

fn agent(look: &Look, main: &Main, one: &Agent, config: &Value) -> El {
    let state = match one.state {
        State::Off => "Off",
        State::Checking => "Checking…",
        State::Install => "Not installed",
        State::SignIn => "Not signed in",
        State::Ready => "Ready",
        State::Attention => "Needs attention",
    };
    let id = one.instance.clone();
    let check = {
        let id = id.clone();
        move || {
            let id = id.clone();
            small(
                look,
                "Check again",
                Variant::Ghost,
                on_main(move |main| main.refresh_provider(&id)),
            )
        }
    };
    let action = match one.state {
        // Its version is known not to work: the update is on the providers' page.
        state if one.broken && state != State::Off => {
            let press = on_main(move |main| {
                main.open_settings(Page::Providers);
                main.show_provider(&id);
            });
            Some(small(look, "Update", Variant::Outline, press))
        }
        State::Off => {
            let agent = one.clone();
            let press = on_main(move |main| main.welcome_turn_on(&agent));
            Some(small(look, "Turn on", Variant::Outline, press))
        }
        State::SignIn if one.signs_in => {
            let press = on_main(move |main| main.open_sign_in(&id, false));
            Some(small(look, "Sign in", Variant::Outline, press))
        }
        State::SignIn | State::Install | State::Attention => Some(check()),
        State::Checking | State::Ready => None,
    };
    let said = one
        .message
        .as_deref()
        .filter(|_| one.state == State::Attention)
        .map(|words| muted(look, words));
    let how = match one.state {
        State::Install => Some(install(look, main, one, config)),
        State::SignIn if !one.signs_in && !one.broken => {
            let words = format!("Sign {} in from a terminal, then check again.", one.name);
            Some(in_a_terminal(look, one, config, words))
        }
        _ => None,
    };
    card(look)
        .key(format!("agent:{}", one.instance))
        .role("group")
        .label(one.name.clone())
        .child(
            row()
                .items_center()
                .gap(8.0)
                .child(text(one.name.as_str()).font(SMALL_MEDIUM).color(look.text))
                .child(text(state).font(TINY).color(look.muted))
                .child(el().grow(1.0))
                .children(action),
        )
        .children(said)
        .children(how)
}

/// How an agent that is not there is put on this computer: by the server where it can, else from
/// a terminal. The one place for it.
fn install(look: &Look, main: &Main, one: &Agent, config: &Value) -> El {
    let by_server = one
        .installs
        .then(|| updates_view::install(look, main, &one.instance));
    by_server.flatten().unwrap_or_else(|| {
        let words = format!("Install {} on this computer, then check again.", one.name);
        in_a_terminal(look, one, config, words)
    })
}

/// What to do, and the command for it where there is a known one.
fn in_a_terminal(look: &Look, one: &Agent, config: &Value, words: String) -> El {
    col()
        .key("how")
        .gap(4.0)
        .child(muted(look, words))
        .children(welcome::in_a_terminal(one, config).map(|command| {
            row()
                .items_center()
                .gap(8.0)
                .child(
                    text(command.clone())
                        .font(TINY.mono())
                        .color(look.text)
                        .wrap_anywhere(),
                )
                .child(rows::copy_button(
                    look.muted,
                    look.hover,
                    "copy",
                    "Copy command",
                    &command,
                ))
        }))
}

fn projects_part(look: &Look) -> El {
    col()
        .key("projects")
        .gap(8.0)
        .child(heading(look, "Projects"))
}

fn projects(app: &App, look: &Look, main: &Main, welcome: &Welcome, sources: &str) -> El {
    let part = projects_part(look);
    let looking = |look: &Look| {
        let words = format!("Looking for projects in your {sources} history…");
        muted(look, words).role("status")
    };
    let cut = |look: &Look| {
        muted(
            look,
            "Scan limit reached. Some projects or conversations may be missing.",
        )
    };
    match &welcome.scan {
        Scanned::Not => {
            let words = format!(
                "talia can read your {sources} session history to find the folders you worked in, and their git remotes."
            );
            part.child(
                card(look)
                    .child(
                        text("Bring in your projects")
                            .font(SMALL_MEDIUM)
                            .color(look.text),
                    )
                    .child(muted(look, words))
                    .child(row().child(small(
                        look,
                        "Find my projects",
                        Variant::Outline,
                        on_main(Main::find_projects),
                    )))
                    .child(
                        Checkbox::new(welcome.usage_too)
                            .label("Also show my usage stats from these agents, which can read their sign-in to check limits")
                            .wrap()
                            .on_toggle(on_main(Main::welcome_usage))
                            .build(look.paint())
                            .key("usage-too"),
                    ),
            )
        }
        Scanned::Looking => part.child(looking(look)),
        Scanned::Failed(error) => part
            .child(
                text(format!("Could not check projects. {error}"))
                    .role("alert")
                    .font(SMALL.lh(19.0))
                    .color(look.failed)
                    .wrap(),
            )
            .child(row().child(small(
                look,
                "Retry",
                Variant::Outline,
                on_main(Main::find_projects),
            ))),
        Scanned::Found(scan) => part
            .children(welcome.searching.then(|| looking(look)))
            .children(scan.truncated.then(|| cut(look)))
            .children(
                (!scan.candidates.is_empty())
                    .then(|| found(app, look, main, welcome, scan, sources)),
            ),
        Scanned::Listed(list) => part
            .children(welcome.searching.then(|| looking(look)))
            .children(list.truncated.then(|| cut(look)))
            .children(sessions_view::listed(app, look, welcome, list)),
    }
}

/// The folders that were found: the box over them, and the list when it is asked for.
fn found(app: &App, look: &Look, main: &Main, welcome: &Welcome, scan: &Scan, sources: &str) -> El {
    let now = app.now;
    let selected = welcome.selected(&main.folders(), now);
    let (count, total) = (selected.len(), scan.candidates.len());
    let title = match count {
        0 => "Import projects and their threads".to_owned(),
        1 => "Import 1 project and its threads".to_owned(),
        many => format!("Import {many} projects and their threads"),
    };
    let busy = welcome.importing;
    let over = Checkbox::new(count > 0)
        .label(title)
        .wrap()
        .disabled(busy)
        .on_toggle(on_main(move |main| {
            let folders = main.folders();
            let none = main
                .first_run
                .welcome
                .as_ref()
                .is_some_and(|one| one.selected(&folders, now).is_empty());
            let which = if none { Pick::Usual } else { Pick::None };
            main.welcome_pick_all(which, now);
        }))
        .build(look.paint())
        .key("import-all");
    let review = if welcome.all {
        "Hide".to_owned()
    } else {
        format!("Review all {total}")
    };
    let head = row()
        .items_center()
        .gap(8.0)
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(over)
                .child(muted(look, format!("From your {sources} history"))),
        )
        .child(small(look, &review, Variant::Ghost, on_main(Main::welcome_all)).key("review"));
    let list = welcome.all.then(|| {
        let pick = |words: &'static str, which: Pick, done: bool| {
            Button::new(words)
                .variant(Variant::Ghost)
                .size(Size::Compact)
                .disabled(done)
                .build(look.paint())
                .on_press(on_main(move |main| main.welcome_pick_all(which, now)))
                .key(words)
        };
        let bar = row()
            .items_center()
            .gap(8.0)
            .child(muted(look, format!("{count} of {total} selected")))
            .child(el().grow(1.0))
            .child(pick("Select all", Pick::All, busy || count == total))
            .child(pick("Select none", Pick::None, busy || count == 0));
        let groups = welcome::groups(scan)
            .into_iter()
            .enumerate()
            .map(|(at, group)| {
                let label = group.label.unwrap_or_else(|| "Other folders".to_owned());
                col()
                    .key(format!("group:{at}"))
                    .gap(6.0)
                    .child(text(label).font(TINY_MEDIUM).color(look.section).truncate())
                    .children(group.candidates.iter().filter_map(|at| {
                        let one = scan.candidates.get(*at)?;
                        let on = selected.contains(&one.path);
                        Some(folder(look, one, on, busy, now))
                    }))
            });
        col().key("list").gap(10.0).child(bar).children(groups)
    });
    card(look).key("found").gap(10.0).child(head).children(list)
}

fn folder(look: &Look, one: &Candidate, on: bool, busy: bool, now: Millis) -> El {
    let path = one.path.clone();
    let threads = one.threads;
    let count = if threads == 1 { "thread" } else { "threads" };
    let names: Vec<&str> = (one.sources.iter())
        .map(|driver| welcome::source_name(driver))
        .collect();
    let mut about = vec![format!("{threads} {count}")];
    if !names.is_empty() {
        about.insert(0, names.join(", "));
    }
    about.extend(one.last_active.map(|then| time::age(then, now)));
    row()
        .key(format!("folder:{}", one.path))
        .items_center()
        .gap(8.0)
        .child(
            Checkbox::new(on)
                .label(one.path.as_str())
                .wrap()
                .disabled(busy)
                .on_toggle(on_main(move |main| main.welcome_pick(&path, now)))
                .build(look.paint())
                .key("pick"),
        )
        .child(el().grow(1.0))
        .child(text(about.join(" · ")).font(TINY).color(look.muted))
}

fn footer(app: &App, main: &Main, look: &Look, welcome: &Welcome, ready: usize) -> El {
    if let Some(came) = &welcome.listing.result {
        return row()
            .key("end")
            .items_center()
            .gap(12.0)
            .child(el().grow(1.0))
            .children(sessions_view::after_result(look, came));
    }
    let part = row().key("end").items_center().gap(12.0);
    // "Back": it was opened from the settings, and leaves without importing.
    let back = (welcome.review || welcome.reopened).then(|| {
        Button::new("Back")
            .variant(Variant::Ghost)
            .size(Size::Compact)
            .disabled(welcome.importing)
            .build(look.paint())
            .on_press(|app: &mut App| {
                app.leave_welcome();
            })
            .key("Back")
    });
    let without = (ready == 0).then(|| {
        Button::new("Start without an agent")
            .variant(Variant::Ghost)
            .size(Size::Compact)
            .disabled(welcome.importing)
            .build(look.paint())
            .on_press(|app: &mut App| app.start_welcome())
            .key("Start without an agent")
    });
    let waiting = (ready == 0 && !welcome.review)
        .then(|| muted(look, "Projects · after your first agent is ready"));
    let part = part
        .children(waiting)
        .child(el().grow(1.0))
        .children(back)
        .children(without);
    if ready == 0 && !welcome.review {
        return part;
    }
    if let Scanned::Listed(_) = &welcome.scan {
        let (words, can) = sessions_view::import_button(welcome, main.projects_open());
        return part.child(start(look, words, can && (ready > 0 || welcome.review)));
    }
    let folders = main.folders();
    let selected = welcome.selected(&folders, app.now);
    let new = match &welcome.scan {
        Scanned::Found(scan) => { scan.candidates.iter() }
            .filter(|one| selected.contains(&one.path))
            .filter(|one| welcome::project_of(one, &folders).is_none())
            .count(),
        _ => 0,
    };
    let words = match (welcome.importing, selected.is_empty()) {
        (true, true) => "Starting…".to_owned(),
        (true, false) => "Importing…".to_owned(),
        (false, _) => welcome::start_words(new, selected.len()),
    };
    part.child(start(look, words, ready > 0 && !welcome.importing))
}

fn start(look: &Look, words: String, can: bool) -> El {
    Button::new(words)
        .variant(Variant::Default)
        .size(Size::Compact)
        .disabled(!can)
        .build(look.paint())
        .on_press(|app: &mut App, _: &mut Tx| app.start_welcome())
        .key("start")
}

/// Settings, Projects: the way back to the welcome, at its projects.
pub(crate) fn import_entry(app: &App, look: &Look) -> El {
    let current = app.machines.current.as_ref();
    let label = { app.machines.known.iter() }
        .find(|one| Some(&one.environment_id) == current)
        .map_or("", |one| one.label.as_str());
    let open = button::Button::new("Open")
        .variant(button::Variant::Outline)
        .size(button::Size::Compact)
        .build(look.paint())
        .on_press(|app: &mut App| app.import_projects())
        .key("import-projects");
    let title = "Import projects and their threads";
    // T3 Code has only the machine's name here. Beside "Import from T3 Code" the two look alike.
    let config = app.main().map(|main| main.server_config().value());
    let agents = config.and_then(welcome::sources);
    let agents = agents.as_deref().unwrap_or("your agents");
    let there = match label {
        "" => String::new(),
        label => format!(" on {label}"),
    };
    let about =
        format!("Brings your past sessions of {agents}{there}, each as a thread in its project.");
    let mut settings = vec![settings_page::setting(
        look,
        title,
        &about,
        None,
        vec![open],
    )];
    if app.main().is_some_and(Main::other_app_is_there) {
        let start = Button::new("Import")
            .variant(Variant::Outline)
            .size(Size::Compact)
            .disabled(app.main().is_some_and(Main::welcome_imports))
            .build(look.paint())
            .on_press(|app: &mut App| app.import_other_app())
            .key("import-app");
        let keys = app.main().and_then(Main::import_copies_keys);
        settings.push(settings_page::setting_noted(
            look,
            "Import from T3 Code",
            OTHER_APP,
            keys.map(|on| copies_keys(look, on)),
            None,
            vec![start],
        ));
    }
    settings_page::card(look, settings)
}

/// "Also copy API keys" and what that means. `on` is only ever the person's own press.
fn copies_keys(look: &Look, on: bool) -> El {
    copies_keys_as(look, on, muted(look, KEYS_COPIED))
}

fn copies_keys_as(look: &Look, on: bool, about: El) -> El {
    col()
        .key("import-keys")
        .pt(6.0)
        .gap(2.0)
        .child(
            Checkbox::new(on)
                .label("Also copy API keys")
                .on_toggle(|app: &mut App| {
                    if let Some(main) = app.main_mut() {
                        main.toggle_import_keys();
                    }
                })
                .build(look.paint())
                .key("import-keys-box"),
        )
        .child(about)
}

/// The second page of the first start, where T3 Code is on this computer. `keys` is the box for
/// the API keys, where the server can copy them.
fn other_app_page(look: &Look, config: &Value, keys: Option<bool>) -> El {
    let agent = app_import::agent(config, "");
    let words = |words: &str| muted(look, words).align(Align::Center);
    let keys = keys.filter(|_| agent.is_ok());
    let import = agent.is_ok().then(|| {
        let import = Button::new("Import")
            .variant(Variant::Default)
            .size(Size::Compact)
            .build(look.paint())
            .on_press(meant_here(|app: &mut App, _: &mut Tx| {
                app.answer_other_app(true);
            }))
            .key("other-app-import")
            .press_on_return();
        comes(import, "other-app-import".to_owned())
    });
    let back = agent.is_err().then(|| {
        Button::new("Back to the agents")
            .variant(Variant::Default)
            .size(Size::Compact)
            .build(look.paint())
            .on_press(meant(|app: &mut App, _: &mut Tx| {
                app.leave_other_app_page();
            }))
            .key("other-app-back")
            .press_on_return()
    });
    let skip = Button::new("Skip for now")
        .variant(Variant::Ghost)
        .size(Size::Compact)
        .build(look.paint())
        .on_press(meant(|app: &mut App, _: &mut Tx| {
            app.answer_other_app(false)
        }))
        .key("other-app-skip")
        .press_on_return();
    col()
        .key("other-app-page")
        .w_full()
        .max_w(460.0)
        .px(24.0)
        .py(64.0)
        .gap(12.0)
        .items_center()
        .child(logo::large(look).mb(12.0))
        .child(
            text("Import from T3 Code")
                .role("heading")
                .font(HEADING)
                .color(look.text),
        )
        .child(words(
            "T3 Code is on this computer. Your threads, projects, settings and scheduled tasks can \
             come along, and T3 Code keeps everything.",
        ))
        .child(match agent {
            Ok(_) => words(
                "An agent shows you what would come and how much disk space it takes, and asks \
                 before it starts.",
            ),
            Err(why) => words(why).role("status"),
        })
        .children(keys.map(|on| copies_keys_as(look, on, words(KEYS_COPIED)).items_center()))
        .children(import)
        .children(back)
        .child(skip)
        .child(words("Later you find it in Settings, Projects."))
}

/// The same in the welcome that was opened from there.
fn other_app(look: &Look, main: &Main, config: &Value, busy: bool) -> El {
    let ready = app_import::agent(config, "").is_ok();
    let press = Button::new("Import from T3 Code")
        .variant(Variant::Outline)
        .size(Size::Compact)
        .disabled(!ready || busy)
        .build(look.paint())
        .on_press(|app: &mut App| app.import_other_app())
        .key("import-app");
    card(look)
        .key("other-app")
        .child(
            text("T3 Code is on this computer")
                .font(SMALL_MEDIUM)
                .color(look.text),
        )
        .child(muted(look, OTHER_APP))
        .children({ main.import_copies_keys() }.map(|on| copies_keys(look, on)))
        .child(row().child(press))
}

/// What the pairing screen says of it while no server is paired.
pub(crate) fn pairing(app: &App, look: &Look) -> Option<El> {
    let off = app.local_environment_offered() && !app.local_environment_on();
    if !off && !app.here.looked_after() && app.here.trouble().is_none() {
        return None;
    }
    let said = |words: &'static str| text(words).font(SMALL).color(look.muted).wrap();
    let part = col().key("here").gap(8.0);
    // Turned off in the settings, which cannot be reached from here.
    if off {
        return Some(
            part.child(said("This app does not run a server on this computer."))
                .child(
                    Button::new("Turn it on")
                        .variant(Variant::Default)
                        .size(Size::Compact)
                        .build(look.paint())
                        .on_press(|app: &mut App| app.set_local_environment(true))
                        .key("here-turn-on"),
                ),
        );
    }
    Some(match &app.here.status {
        None | Some(Status::Starting) => part
            .role("status")
            .child(said("Starting talia on this computer…")),
        Some(Status::Failed { reason, lines }) => part
            .child(
                text(reason.as_str())
                    .role("alert")
                    .font(SMALL.lh(19.0))
                    .color(look.failed)
                    .wrap(),
            )
            .children((!lines.is_empty()).then(|| {
                text(lines.join("\n"))
                    .font(TINY)
                    .color(look.muted)
                    .wrap_anywhere()
            }))
            .child(
                Button::new("Try again")
                    .variant(Variant::Default)
                    .size(Size::Compact)
                    .build(look.paint())
                    .on_press(|app: &mut App| app.retry_here())
                    .key("here-retry"),
            ),
        // Signed in, and the sign-in is gone: the server was removed here.
        Some(Status::Ready { .. }) => part.child(
            Button::new("Connect to this computer")
                .variant(Variant::Default)
                .size(Size::Compact)
                .build(look.paint())
                .on_press(|app: &mut App| app.connect_here())
                .key("here-connect"),
        ),
    })
}
