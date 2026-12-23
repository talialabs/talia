//! What agents are given: MCP servers: what is drawn.

mod approvals;
mod attention;

use rune::{El, Icon, ScrollSpec, Tx, col, el, icon, row, text};
use rune_kit::{
    Button, ButtonVariant, Checkbox, SegmentedControl, Select, SelectOption, TextArea, TextInput,
};
use talia_native_client::tools::{self, Found, Held, Kind, Listed, Note, Problem, SignIn, Tone};

use crate::app::tools::{Editor, Field, Mode, Signer, Step};
use crate::app::{App, Main, Screen};
use crate::icons;
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY, TINY_MEDIUM, TITLE};
use crate::settings_page::{card, heading, switch};
use crate::sign_in_view::{alert, button, over_window, words};

/// Settings, Tools: the server's MCP servers and those found in the agents.
pub(crate) fn tools(look: &Look, _app: &App, main: &Main, layer: &mut Vec<El>) -> El {
    let add = button(
        look,
        "mcp-add",
        "Add server",
        ButtonVariant::Neutral,
        false,
        Main::add_mcp_server,
    );
    let add = managed(add, main.mcp_add_managed().as_deref());
    col()
        .gap(10.0)
        .children(attention::failures(look, main))
        .children(attention::projects(look, main))
        .child(
            row()
                .key("mcp-head")
                .items_center()
                .gap(8.0)
                .child(heading(look, "MCP servers").grow(1.0))
                // Until the settings are here, a new name could be one that is taken.
                .children(main.server_config().loaded().then_some(add)),
        )
        .child(
            about(
                look,
                "Agents that already run keep the servers they started with.",
            )
            .key("mcp-about"),
        )
        .child(servers(look, main).key("mcp-servers"))
        .child(agents(look, main, layer).key("mcp-agents"))
        .children(approvals::remembered(look, main))
}

/// A row that says one thing, with a control at the right.
pub(crate) fn saying(look: &Look, title: &str, about: Option<El>, control: Option<El>) -> El {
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
                .child(text(title.to_owned()).font(TITLE).color(look.text))
                .children(about),
        )
        .children(control)
}

pub(crate) fn about(look: &Look, words_: &str) -> El {
    text(words_.to_owned())
        .font(SMALL.lh(18.0))
        .color(look.muted)
        .wrap()
}

const GATEWAY: &str = "Agents reach HTTP MCP servers through talia, which signs them in and keeps \
    the sign-in out of the agent's config. Servers signed in elsewhere sign in again here. Open \
    threads switch over when their agent restarts.";

/// A control an administrator's policy turns off: shown inert, with the policy's reason.
pub(super) fn managed(control: El, reason: Option<&str>) -> El {
    match reason {
        Some(reason) => control
            .aria_disabled(true)
            .opacity(0.5)
            .help(reason.to_owned()),
        None => control,
    }
}

/// A line under a field.
fn hint(look: &Look, words_: &str) -> El {
    text(words_.to_owned()).font(TINY).color(look.muted).wrap()
}

/// The list of the server's own servers.
fn servers(look: &Look, main: &Main) -> El {
    let settings = main.server_config().settings();
    let configs = tools::configs(settings);
    let Some(listed) = main.mcp_servers() else {
        let row = match main.mcp_list_lost() {
            None => saying(look, "Checking your MCP servers…", None, None)
                .key("mcp-checking")
                .role("status"),
            Some(why) => saying(
                look,
                "Couldn't check your MCP servers",
                Some(alert(look, why)),
                Some(button(
                    look,
                    "mcp-retry",
                    "Try again",
                    ButtonVariant::Neutral,
                    false,
                    Main::check_servers,
                )),
            )
            .key("mcp-lost"),
        };
        return col().child(card(look, vec![row]));
    };
    if listed.is_empty() {
        let row = saying(
            look,
            "No MCP servers",
            Some(about(
                look,
                "Add one here, or from the servers your agents use below.",
            )),
            None,
        );
        return col().child(card(look, vec![row]));
    }
    let mut rows = Vec::new();
    let off = tools::gateway_off(tools::gateway_on(settings), listed);
    if let Some(said) = off {
        rows.push(
            row()
                .key("mcp-gateway-off")
                .px(16.0)
                .py(10.0)
                .gap(12.0)
                .items_center()
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(4.0)
                        .child(hint(look, said))
                        .child(hint(look, GATEWAY)),
                )
                .child(button(
                    look,
                    "mcp-gateway-on",
                    "Turn on MCP gateway",
                    ButtonVariant::Neutral,
                    false,
                    Main::turn_mcp_gateway_on,
                )),
        );
    }
    let (groups, headings) = tools::grouped(listed);
    for (group, servers) in groups {
        let mut of = Vec::new();
        if headings {
            of.push(
                row().px(16.0).pt(10.0).pb(4.0).child(
                    text(group.heading())
                        .role("heading")
                        .font(TINY_MEDIUM)
                        .color(look.muted),
                ),
            );
        }
        of.extend(servers.iter().enumerate().map(|(at, server)| {
            let line = server_row(look, main, None, server, configs.get(&server.name));
            if at > 0 {
                line.border_sides([1.0, 0.0, 0.0, 0.0], look.line)
            } else {
                line
            }
        }));
        rows.push(col().key(group.heading()).children(of));
    }
    col().child(card(look, rows))
}

fn tone(look: &Look, tone: Tone) -> rune::Color {
    match tone {
        Tone::Ready => look.muted.alpha(0.5),
        Tone::Muted => look.muted.alpha(0.3),
        Tone::Warning => look.waiting,
        Tone::Error => look.failed,
    }
}

fn noted(look: &Look, note: Note) -> El {
    row()
        .key("note")
        .label(format!("{}: {}", note.label, note.detail))
        .help(note.detail)
        .gap(6.0)
        .items_center()
        .child(el().size(6.0, 6.0).radius(3.0).fill(tone(look, note.tone)))
        .child(text(note.label).font(TINY).color(look.muted))
}

/// A button that is only an icon.
fn sign(look: &Look, drawn: &'static Icon, key: &str, name: String) -> El {
    el().key(key)
        .size(26.0, 26.0)
        .radius(7.0)
        .center()
        .role("button")
        .focusable(true)
        .label(name.clone())
        .help(name)
        .hover_fill(look.hover)
        .child(icon(drawn, 13.0).color(look.muted))
}

fn naming(look: &Look, drawn: &'static Icon, name: &str, about: &str, dimmed: bool) -> El {
    let ink = if dimmed { look.muted } else { look.text };
    row()
        .grow(1.0)
        .min_w(0.0)
        .gap(10.0)
        .items_center()
        .child(icon(drawn, 14.0).color(look.muted))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(text(name.to_owned()).font(TITLE).color(ink).truncate())
                .child(
                    text(about.to_owned())
                        .key("about")
                        .help(about.to_owned())
                        .font(TINY.mono())
                        .color(look.muted)
                        .truncate(),
                ),
        )
}

/// A row of a list of talia's: of the environment's, or of this project's own.
fn server_row(
    look: &Look,
    main: &Main,
    project: Option<&str>,
    server: &Listed,
    config: Option<&serde_json::Value>,
) -> El {
    let name = server.name.clone();
    let owner = project.map(str::to_owned);
    let local = config.is_some_and(|config| tools::address(config).is_none());
    let drawn = if local {
        &icons::TERMINAL
    } else {
        &icons::GLOBE
    };
    let off = config.is_some_and(|config| !tools::switched_on(config));
    let note = tools::note(server, config);
    let locked = config.and(main.mcp_managed(&format!("mcpServers.{name}")));
    let mut actions = row().key("actions").gap(6.0).items_center();
    if server.sign_in == SignIn::SignedIn {
        let out = main.signing_out_of(project, &name);
        let of = name.clone();
        let owner = owner.clone();
        let words_ = if out { "Signing out…" } else { "Sign out" };
        actions = actions.child(
            button(
                look,
                "mcp-sign-out",
                words_,
                ButtonVariant::Neutral,
                out,
                move |main| main.sign_out_mcp_server(owner.as_deref(), &of),
            )
            .label(format!("Sign out of {name}")),
        );
    } else if Main::offers_mcp_sign_in(server) {
        let of = name.clone();
        let owner = owner.clone();
        actions = actions.child(
            button(
                look,
                "mcp-sign-in",
                "Sign in",
                ButtonVariant::Contrast,
                false,
                move |main| match &owner {
                    Some(project) => main.begin_project_sign_in(project, &of),
                    None => main.begin_sign_in(&of),
                },
            )
            .label(format!("Sign in to {name}")),
        );
    } else if note.is_some_and(|note| note.tone == Tone::Error) {
        let checking = match project {
            Some(project) => main
                .project_servers(project)
                .is_some_and(|own| own.checking()),
            None => main.checking_servers(),
        };
        let owner = owner.clone();
        let words_ = if checking {
            "Checking…"
        } else {
            "Check again"
        };
        actions = actions.child(
            button(
                look,
                "mcp-check",
                words_,
                ButtonVariant::Neutral,
                checking,
                move |main| match &owner {
                    Some(project) => main.check_project_servers(project),
                    None => main.check_servers(),
                },
            )
            .label(format!("Check {name} again")),
        );
    }
    if let (Some(owner), Some(_)) = (&owner, config) {
        // A project's own can't be switched off or edited, only removed.
        let (owner, removed) = (owner.clone(), name.clone());
        let remove = remove_sign(look, &name).on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.ask_remove_project_server(&owner, &removed);
            }
        });
        actions = actions.child(managed(remove, locked.as_deref()));
    } else if config.is_some() {
        let turned = name.clone();
        let said = if off {
            format!("Turn {name} back on for agents in talia")
        } else {
            format!("Turn off {name} for agents in talia")
        };
        let toggle = switch(look, !off)
            .key("mcp-switch")
            .label(said.clone())
            .help(said)
            .on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.switch_mcp_server(&turned, off);
                }
            });
        let edited = name.clone();
        let edit = sign(look, &icons::PENCIL, "mcp-edit", format!("Edit {name}")).on_press(
            move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.edit_mcp_server(&edited);
                }
            },
        );
        let removed = name.clone();
        let remove = remove_sign(look, &name).on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.ask_remove_mcp_server(&removed);
            }
        });
        let why = locked.as_deref();
        actions = actions
            .child(managed(toggle, why))
            .child(managed(edit, why))
            .child(managed(remove, why));
    }
    let key = match project {
        Some(project) => format!("mcp-{project}-{name}"),
        None => format!("mcp-{name}"),
    };
    row()
        .key(key)
        .role("listitem")
        .label(name.clone())
        .px(16.0)
        .py(10.0)
        .gap(12.0)
        .items_center()
        .child(naming(look, drawn, &name, &server.summary, off))
        .children(locked.map(|why| {
            row()
                .key("mcp-managed")
                .role("img")
                .label(why.clone())
                .help(why)
                .child(icon(&icons::BUILDING, 13.0).color(look.muted))
        }))
        .children(note.map(|note| noted(look, note)))
        .child(actions)
}

fn remove_sign(look: &Look, name: &str) -> El {
    sign(
        look,
        &icons::TRASH,
        "mcp-remove",
        format!("Remove {name} from talia"),
    )
}

/// The servers the agents' own configs name.
fn agents(look: &Look, main: &Main, layer: &mut Vec<El>) -> El {
    let settings = main.server_config().settings();
    let section = |rows: Vec<El>, filter: Option<El>| {
        col()
            .gap(8.0)
            .pt(14.0)
            .child(
                row()
                    .key("agents-head")
                    .gap(8.0)
                    .items_center()
                    .child(heading(look, "Found in your agents").grow(1.0))
                    .children(filter),
            )
            .child(about(
                look,
                "Servers from your agents' own configs. Adding one copies it to talia without \
                 changing their files.",
            ))
            .child(card(look, rows).key("agent-servers"))
    };
    let Some(found) = main.agent_servers() else {
        let row = match main.agent_servers_lost() {
            None => saying(look, "Reading your agents' configs…", None, None).role("status"),
            Some(why) => saying(
                look,
                "Couldn't read your agents' configs",
                Some(alert(look, why)),
                Some(button(
                    look,
                    "agents-retry",
                    "Try again",
                    ButtonVariant::Neutral,
                    false,
                    Main::read_agent_servers,
                )),
            ),
        };
        return section(vec![row], None);
    };
    // The agents found, once each, in the order they first appear.
    let mut agents: Vec<(&str, &str)> = Vec::new();
    for source in found.iter().flat_map(|server| &server.sources) {
        if !agents.iter().any(|(driver, _)| *driver == source.driver) {
            agents.push((&source.driver, &source.agent));
        }
    }
    let shown = main
        .agent_filter()
        .filter(|one| agents.iter().any(|(driver, _)| driver == one));
    let configs = tools::configs(settings);
    let mut order: Vec<usize> = (0..found.len())
        .filter(|at| {
            shown.is_none_or(|driver| found[*at].sources.iter().any(|one| one.driver == driver))
        })
        .collect();
    // Those talia can take first, then those it has, then those it cannot run.
    order.sort_by_key(|at| {
        let one = &found[*at];
        let rank = if one.transport.is_none() {
            2
        } else {
            u8::from(tools::in_talia(one, &configs))
        };
        (rank, one.name.to_lowercase(), one.name.clone())
    });
    // A server switched off may come from a file talia does not read, such as a plugin's.
    let unlisted: Vec<&str> = match shown {
        Some(_) => Vec::new(),
        None => settings["disabledAgentMcpServers"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(serde_json::Value::as_str)
            .filter(|name| {
                tools::agent_server_off(settings, name)
                    && !found.iter().any(|one| one.name == *name)
            })
            .collect(),
    };
    let mut rows: Vec<El> = order
        .iter()
        .map(|at| found_row(look, main, &configs, *at, &found[*at]))
        .collect();
    rows.extend(unlisted.iter().map(|name| {
        row()
            .key(format!("off-{name}"))
            .role("listitem")
            .label((*name).to_owned())
            .px(16.0)
            .py(10.0)
            .gap(12.0)
            .items_center()
            .child(
                text((*name).to_owned())
                    .font(TITLE)
                    .color(look.muted)
                    .truncate()
                    .grow(1.0),
            )
            .child(turn_on_agent(look, main, name))
    }));
    if rows.is_empty() {
        rows.push(saying(
            look,
            "No MCP servers found",
            Some(about(
                look,
                "None of Claude, Codex, Grok Build, Kiro, Antigravity or fx names one in its \
                 config.",
            )),
            None,
        ));
    }
    let filter = (agents.len() > 1).then(|| {
        let mut options = vec![SelectOption::new("", "All agents")];
        options.extend(
            agents
                .iter()
                .map(|(driver, agent)| SelectOption::new(*driver, *agent)),
        );
        Select::options("mcp-agent-filter", options)
            .label("Show servers from")
            .current(Some(shown.unwrap_or("")))
            .open(main.agent_filter_open())
            .on_toggle(|app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.toggle_agent_filter();
                }
            })
            .on_close(|app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.close_agent_filter();
                }
            })
            .on_choose(|app: &mut App, id, _| {
                if let Some(main) = app.main_mut() {
                    main.filter_agent_servers((!id.is_empty()).then_some(id));
                }
            })
            .build(&look.kit, layer)
    });
    section(rows, filter)
}

fn turn_on_agent(look: &Look, main: &Main, name: &str) -> El {
    let of = name.to_owned();
    let turn = button(
        look,
        "agent-turn-on",
        "Turn on",
        ButtonVariant::Neutral,
        false,
        move |main| main.switch_agent_server_on(&of),
    )
    .label(format!("Turn {name} back on for agents in talia"));
    managed(turn, main.mcp_managed("disabledAgentMcpServers").as_deref())
}

fn found_row(
    look: &Look,
    main: &Main,
    configs: &serde_json::Map<String, serde_json::Value>,
    at: usize,
    one: &Found,
) -> El {
    let settings = main.server_config().settings();
    let added = tools::in_talia(one, configs);
    let off = tools::agent_server_off(settings, &one.name);
    let summary = one.transport.as_ref().map(tools::summary);
    let local = one
        .transport
        .as_ref()
        .is_some_and(|one| one["type"] == "stdio");
    let drawn = if local {
        &icons::TERMINAL
    } else {
        &icons::GLOBE
    };
    let control = if off {
        turn_on_agent(look, main, &one.name)
    } else if added {
        row()
            .key("added")
            .gap(5.0)
            .items_center()
            .label("Already in talia.")
            .help("Already in talia.")
            .child(icon(&icons::CHECK, 13.0).color(look.muted))
            .child(text("Added").font(TINY).color(look.muted))
    } else if one.transport.is_none() {
        row()
            .key("unsupported")
            .gap(6.0)
            .items_center()
            .label("Uses SSE, which talia doesn't support.")
            .help("Uses SSE, which talia doesn't support.")
            .child(el().size(6.0, 6.0).radius(3.0).fill(look.waiting))
            .child(text("Unsupported").font(TINY).color(look.muted))
    } else {
        let add = button(
            look,
            "agent-add",
            "Add",
            ButtonVariant::Neutral,
            false,
            move |main| main.take_agent_server(at),
        )
        .label(format!("Add {} to talia", one.name));
        managed(add, main.mcp_add_managed().as_deref())
    };
    let from = tools::from_short(&one.sources);
    let long = tools::from_long(&one.sources);
    row()
        .key(format!("found-{at}"))
        .role("listitem")
        .label(one.name.clone())
        .px(16.0)
        .py(10.0)
        .gap(12.0)
        .items_center()
        .child(naming(
            look,
            drawn,
            &one.name,
            summary.as_deref().unwrap_or("SSE transport"),
            added || off || one.transport.is_none(),
        ))
        .child(
            text(from)
                .key("from")
                .help(long)
                .font(TINY)
                .color(look.muted)
                .truncate()
                .max_w(150.0),
        )
        .child(control)
}

// ---- the dialogs ----

/// The dialogs of the page, over the window.
pub(crate) fn dialogs(look: &Look, main: &Main, window: (f32, f32)) -> Vec<El> {
    let mut all = Vec::new();
    all.extend(server_dialog(look, main, window));
    all.extend(removal_dialog(look, main, window));
    all.extend(sign_in_dialog(look, main, window));
    all
}

fn title(look: &Look, words_: String) -> El {
    text(words_)
        .role("heading")
        .font(TITLE)
        .color(look.title)
        .wrap()
}

fn removal_dialog(look: &Look, main: &Main, window: (f32, f32)) -> Option<El> {
    let removal = main.mcp_removal()?;
    let said = match removal.held {
        Held::Agent => {
            "Agents in talia will stop loading this server. The original config stays in place. \
             You can turn it back on under Found in your agents."
        }
        Held::Environment { http: true } | Held::Project { http: true, .. } => {
            "talia signs out unless another configuration uses this sign-in."
        }
        Held::Environment { .. } | Held::Project { .. } => "Agents stop getting it from talia.",
    };
    let folder = removal.folder.as_ref().map(|folder| {
        text(folder.clone())
            .key("mcp-remove-folder")
            .font(TINY.mono())
            .color(look.muted)
            .wrap()
    });
    let content = col()
        .gap(10.0)
        .child(title(look, format!("Remove {}?", removal.name)))
        .children(folder)
        .child(words(look, said).key("mcp-remove-said"))
        .child(
            row()
                .key("mcp-remove-buttons")
                .gap(8.0)
                .justify_end()
                .child(
                    button(
                        look,
                        "mcp-remove-no",
                        "Cancel",
                        ButtonVariant::Neutral,
                        removal.busy,
                        Main::keep_mcp_server,
                    )
                    .autofocus(),
                )
                .child(button(
                    look,
                    "mcp-remove-yes",
                    "Remove",
                    ButtonVariant::Danger,
                    removal.busy,
                    Main::remove_mcp_server,
                )),
        );
    Some(over_window(
        look,
        "Remove MCP server",
        420.0_f32.min(window.0 - 32.0),
        Main::keep_mcp_server,
        content,
    ))
}

fn sign_in_dialog(look: &Look, main: &Main, window: (f32, f32)) -> Option<El> {
    let signing_in = main.mcp_sign_in()?;
    let mut content = col()
        .gap(10.0)
        .child(title(look, format!("Sign in to {}", signing_in.shown())))
        .child(words(
            look,
            "Approve access in your browser. It then opens a page that may not load: copy that \
             page's address and paste it here.",
        ));
    if matches!(signing_in.step, Step::Starting) {
        content = content.child(words(look, "Starting the sign-in…").role("status"));
    }
    let finishing = matches!(signing_in.step, Step::Finishing(_));
    if let Some(page) = signing_in.page() {
        let opened = page.to_owned();
        let copied = page.to_owned();
        content = content
            .child(
                row()
                    .key("mcp-page")
                    .gap(8.0)
                    .child(
                        Button::new("Open sign-in page")
                            .variant(ButtonVariant::Neutral)
                            .on_press(move |app: &mut App, tx: &mut Tx| {
                                open_page(app, tx, &opened);
                            })
                            .build(&look.kit)
                            .key("mcp-open"),
                    )
                    .child(
                        Button::new("Copy link")
                            .variant(ButtonVariant::Neutral)
                            .on_press(move |_: &mut App, tx: &mut Tx| tx.copy(copied.clone()))
                            .build(&look.kit)
                            .key("mcp-copy"),
                    ),
            )
            .child(
                col()
                    .key("mcp-callback-field")
                    .gap(4.0)
                    .child(
                        text("Address of the page your browser opened")
                            .font(SMALL_MEDIUM)
                            .color(look.text),
                    )
                    .child(
                        TextInput::new(&signing_in.callback)
                            .label("Address of the page your browser opened")
                            .width(None)
                            .disabled(finishing)
                            .on_edit(|app: &mut App| match &mut app.screen {
                                Screen::Main(main) => match main.mcp_callback_mut() {
                                    Some(edit) => edit,
                                    None => &mut app.nowhere,
                                },
                                Screen::Pairing(_) => &mut app.nowhere,
                            })
                            .on_submit(|app: &mut App, _: &mut Tx| {
                                if let Some(main) = app.main_mut() {
                                    main.finish_sign_in();
                                }
                            })
                            .build(&look.kit)
                            .key("mcp-callback"),
                    ),
            );
    }
    if let Step::Failed { why, .. } = &signing_in.step {
        content = content.child(alert(look, why).key("mcp-sign-in-failure"));
    }
    let cancel = button(
        look,
        "mcp-sign-in-cancel",
        "Cancel",
        ButtonVariant::Neutral,
        false,
        Main::close_mcp_sign_in,
    );
    let (server, signer) = (signing_in.server.clone(), signing_in.signer.clone());
    let go = if signing_in.page().is_none() && matches!(signing_in.step, Step::Failed { .. }) {
        button(
            look,
            "mcp-sign-in-again",
            "Try again",
            ButtonVariant::Contrast,
            false,
            move |main| match &signer {
                Signer::Gateway(Some(project)) => main.begin_project_sign_in(project, &server),
                Signer::Gateway(None) => main.begin_sign_in(&server),
                Signer::Session(session) => main.begin_session_sign_in(session, &server),
            },
        )
    } else {
        let empty = signing_in.callback.text.trim().is_empty();
        button(
            look,
            "mcp-sign-in-finish",
            "Finish sign-in",
            ButtonVariant::Contrast,
            signing_in.page().is_none() || finishing || empty,
            Main::finish_sign_in,
        )
    };
    content = content.child(
        row()
            .key("mcp-sign-in-buttons")
            .gap(8.0)
            .justify_end()
            .child(cancel)
            .child(go),
    );
    Some(over_window(
        look,
        "MCP sign-in",
        480.0_f32.min(window.0 - 32.0),
        Main::close_mcp_sign_in,
        content,
    ))
}

/// Opens the sign-in page. The link holds secrets of the attempt, so Rune keeps it out of its logs.
fn open_page(app: &mut App, tx: &mut Tx, page: &str) {
    let asked_from = app.place();
    let asked = tx.open_url_redacted_then(page, move |app: &mut App, result, _| {
        if result.is_err()
            && app.place() == asked_from
            && let Some(main) = app.main_mut()
        {
            main.mcp_page_not_opened();
        }
    });
    if asked.is_err()
        && let Some(main) = app.main_mut()
    {
        main.mcp_page_not_opened();
    }
}

fn server_dialog(look: &Look, main: &Main, window: (f32, f32)) -> Option<El> {
    let editor = main.mcp_editor()?;
    let (heading_, said) = match &editor.mode {
        Mode::Add => (
            "Add an MCP server".to_owned(),
            "Every agent in this environment gets it.",
        ),
        Mode::Edit(name) => (
            format!("Edit {name}"),
            "Every agent in this environment gets it.",
        ),
        Mode::Take { name, .. } => (
            format!("Add {name} to talia"),
            "Every agent gets it from talia. The agent's own config stays as it is.",
        ),
    };
    let problem = main.mcp_problem();
    let fields = form_fields(look, editor, problem)
        .key("mcp-form-fields")
        .max_h((window.1 - 220.0).max(160.0))
        .scroll(ScrollSpec {
            stick_bottom: false,
        });
    let removed = editor
        .removed
        .then(|| alert(look, "This MCP server no longer exists.").key("mcp-form-gone"));
    let failure = editor.failure.as_deref();
    let failure = failure.map(|why| alert(look, why).key("mcp-form-failure"));
    let off = editor.saving || editor.removed;
    let save = if matches!(editor.mode, Mode::Edit(_)) {
        "Save"
    } else {
        "Add server"
    };
    let content = col()
        .gap(10.0)
        .child(title(look, heading_))
        .child(words(look, said))
        .child(fields)
        .children(removed)
        .children(failure)
        .child(
            row()
                .key("mcp-form-buttons")
                .gap(8.0)
                .justify_end()
                .child(button(
                    look,
                    "mcp-cancel",
                    "Cancel",
                    ButtonVariant::Neutral,
                    false,
                    Main::close_mcp_editor,
                ))
                .child(button(
                    look,
                    "mcp-save",
                    save,
                    ButtonVariant::Contrast,
                    off,
                    Main::save_mcp_server,
                )),
        );
    Some(over_window(
        look,
        "MCP server",
        560.0_f32.min(window.0 - 32.0),
        Main::close_mcp_editor,
        content,
    ))
}

/// Keyed, so that a field keeps its place when others come and go before it.
fn labelled(look: &Look, label: &str, control: El, problem: Option<Problem>) -> El {
    col()
        .key(label.to_owned())
        .gap(5.0)
        .child(text(label.to_owned()).font(SMALL_MEDIUM).color(look.text))
        .child(control)
        .children(problem.map(|one| wrong(look, one)))
}

fn wrong(look: &Look, problem: Problem) -> El {
    text(problem.words())
        .key("problem")
        .role("alert")
        .font(TINY)
        .color(look.failed)
        .wrap()
}

/// An edit of one field of the dialog, or nowhere when it is gone.
fn edited(which: Field) -> impl Fn(&mut App) -> &mut rune::TextEdit + 'static {
    move |app: &mut App| match &mut app.screen {
        Screen::Main(main) => match main.mcp_editor_mut().and_then(|one| one.edit_mut(which)) {
            Some(edit) => edit,
            None => &mut app.nowhere,
        },
        Screen::Pairing(_) => &mut app.nowhere,
    }
}

struct Input<'a> {
    which: Field,
    key: String,
    label: &'a str,
    placeholder: &'a str,
    secret: bool,
    off: bool,
}

fn input(look: &Look, editor: &Editor, one: Input<'_>) -> El {
    let Some(edit) = editor.edit(one.which) else {
        return el();
    };
    let mut field = TextInput::new(edit)
        .label(one.label)
        .placeholder(one.placeholder);
    if one.secret {
        field = field.secure();
    }
    field
        .width(None)
        .disabled(one.off)
        .on_submit(|app: &mut App, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.save_mcp_server();
            }
        })
        .on_edit(edited(one.which))
        .build(&look.kit)
        .key(one.key)
}

fn plain(look: &Look, editor: &Editor, which: Field, key: &str, label: &str, hint: &str) -> El {
    let one = Input {
        which,
        key: key.to_owned(),
        label,
        placeholder: hint,
        secret: false,
        off: false,
    };
    input(look, editor, one)
}

fn picked(
    look: &Look,
    options: [(&str, &str); 2],
    at: usize,
    name: &str,
    pick: fn(&mut Main, usize),
) -> El {
    let [(first, first_key), (second, second_key)] = options;
    SegmentedControl::new(&[first, second], Some(at))
        .label(name)
        .segment_key(0, first_key)
        .segment_key(1, second_key)
        .on_pick(move |app: &mut App, chosen, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                pick(main, chosen);
            }
        })
        .build(&look.kit)
}

fn form_fields(look: &Look, editor: &Editor, problem: Option<Problem>) -> El {
    let http = editor.kind == Kind::Url;
    let of = |wanted: &dyn Fn(Problem) -> bool| problem.filter(|one| wanted(*one));
    let name = input(
        look,
        editor,
        Input {
            which: Field::Name,
            key: "mcp-name".to_owned(),
            label: "Name",
            placeholder: "",
            secret: false,
            off: matches!(editor.mode, Mode::Edit(_)),
        },
    );
    let mut fields = col().gap(14.0).child(labelled(
        look,
        "Name",
        name,
        of(&|one| matches!(one, Problem::Name { .. })),
    ));
    if editor.mode == Mode::Add {
        fields = fields.child(
            row().key("mcp-kind-row").child(
                picked(
                    look,
                    [("Command", "mcp-kind-command"), ("URL", "mcp-kind-url")],
                    usize::from(http),
                    "How talia reaches it",
                    |main, at| {
                        main.choose_mcp_kind(if at == 1 { Kind::Url } else { Kind::Command })
                    },
                )
                .key("mcp-kind"),
            ),
        );
    }
    if http {
        let url = plain(look, editor, Field::Url, "mcp-url", "URL", "https://");
        let url = col().gap(5.0).child(url).child(hint(
            look,
            "Saved and shown as written. Put a secret in a header.",
        ));
        fields = fields.child(labelled(
            look,
            "URL",
            url,
            of(&|one| matches!(one, Problem::Url { .. })),
        ));
    } else {
        let command = plain(
            look,
            editor,
            Field::Command,
            "mcp-command",
            "Command",
            "npx",
        );
        fields = fields.child(labelled(
            look,
            "Command",
            command,
            of(&|one| one == Problem::Command),
        ));
        let args = col().gap(5.0).child(arguments(look, editor)).child(hint(
            look,
            "Saved and shown as written. Put a secret in a variable.",
        ));
        fields = fields.child(labelled(look, "Arguments, one per line", args, None));
        // What agents will run, all of it, however long.
        if let Some(line) = tools::command_line(&editor.form()) {
            fields = fields.child(
                col()
                    .key("mcp-runs")
                    .gap(4.0)
                    .child(text("Agents run").font(SMALL_MEDIUM).color(look.text))
                    .child(
                        col().px(10.0).py(8.0).radius(8.0).fill(look.code).child(
                            text(line)
                                .key("mcp-command-line")
                                .font(TINY.mono())
                                .color(look.text)
                                .wrap(),
                        ),
                    ),
            );
        }
    }
    fields = fields.child(variables(look, editor, problem));
    if http {
        fields = fields.child(registration(look, editor, problem));
    }
    if let Mode::Take { dropped, .. } = &editor.mode
        && !dropped.is_empty()
    {
        fields = fields.child(words(
            look,
            format!("talia doesn't keep these settings: {}.", dropped.join(", ")),
        ));
    }
    fields
}

fn arguments(look: &Look, editor: &Editor) -> El {
    let Some(edit) = editor.edit(Field::Args) else {
        return el();
    };
    TextArea::new(edit)
        .label("Arguments, one per line")
        .width(None)
        .return_inserts_newline(true)
        .auto_grow(3, 10)
        .on_edit(edited(Field::Args))
        .build(&look.kit)
        .key("mcp-args")
}

fn variables(look: &Look, editor: &Editor, problem: Option<Problem>) -> El {
    let http = editor.kind == Kind::Url;
    let (what, add, remove) = if http {
        ("Headers", "Add header", "Remove header")
    } else {
        ("Environment variables", "Add variable", "Remove variable")
    };
    let head = row()
        .gap(8.0)
        .items_center()
        .child(text(what).font(SMALL_MEDIUM).color(look.text).grow(1.0))
        .child(button(
            look,
            "mcp-add-variable",
            add,
            ButtonVariant::Neutral,
            false,
            Main::add_mcp_variable,
        ));
    let rows = editor.rows.iter().enumerate().map(|(at, one)| {
        let id = one.id;
        let name = Input {
            which: Field::VariableName(id),
            key: "mcp-variable-name".to_owned(),
            label: if http { "Header name" } else { "Variable name" },
            placeholder: if http { "Authorization" } else { "API_KEY" },
            secret: false,
            off: false,
        };
        let saved = one.keeps_saved();
        let called = &one.name.text;
        let value_name = if http {
            format!("Value of header {called}")
        } else {
            format!("Value of {called}")
        };
        let value = Input {
            which: Field::VariableValue(id),
            key: "mcp-variable-value".to_owned(),
            label: &value_name,
            placeholder: if saved {
                "Saved. Type to replace it."
            } else {
                "Value"
            },
            secret: one.sensitive,
            off: false,
        };
        let secret = Checkbox::new(one.sensitive)
            .label("Secret")
            .aria_disabled(saved)
            .on_toggle(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.toggle_mcp_secret(id);
                }
            })
            .build(&look.kit)
            .key("mcp-variable-secret");
        let gone = sign(
            look,
            &icons::CLOSE,
            "mcp-variable-remove",
            remove.to_owned(),
        )
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.remove_mcp_variable(id);
            }
        });
        let wrong_ = problem.filter(|one| {
            matches!(one, Problem::VariableName { at: row, .. } | Problem::VariableValue { at: row }
                if *row == at)
        });
        col()
            .key(format!("mcp-variable-{id}"))
            .gap(4.0)
            .child(
                row()
                    .gap(8.0)
                    .items_center()
                    .child(col().w(150.0).child(input(look, editor, name)))
                    .child(col().grow(1.0).min_w(0.0).child(input(look, editor, value)))
                    .child(secret)
                    .child(gone),
            )
            .children(wrong_.map(|one| wrong(look, one)))
    });
    col()
        .key("mcp-variables")
        .gap(8.0)
        .child(head)
        .children(rows)
        .child(
            text("Write ${NAME} to read a value from the environment's variables instead of saving it here.")
                .font(TINY)
                .color(look.muted)
                .wrap(),
        )
}

fn registration(look: &Look, editor: &Editor, problem: Option<Problem>) -> El {
    let manual = editor.manual;
    let head = row()
        .gap(8.0)
        .items_center()
        .child(
            text("Client registration")
                .font(SMALL_MEDIUM)
                .color(look.text)
                .grow(1.0),
        )
        .child(
            picked(
                look,
                [
                    ("Automatic", "mcp-registration-automatic"),
                    ("Manual", "mcp-registration-manual"),
                ],
                usize::from(manual),
                "Client registration",
                |main, at| main.register_mcp_client(at == 1),
            )
            .key("mcp-registration"),
        );
    let said = if manual {
        "Use a client you registered with the server, for servers such as Google's that don't let \
         talia register one."
    } else {
        "talia registers a client itself when the server signs in with OAuth and allows it."
    };
    let mut all = col()
        .key("mcp-client")
        .gap(10.0)
        .child(head)
        .child(text(said).font(TINY).color(look.muted).wrap());
    if !manual {
        return all;
    }
    let of = |wanted: Problem| problem.filter(|one| *one == wanted);
    let id = plain(
        look,
        editor,
        Field::ClientId,
        "mcp-client-id",
        "Client ID",
        "",
    );
    let secret = Input {
        which: Field::ClientSecret,
        key: "mcp-client-secret".to_owned(),
        label: "Client secret",
        placeholder: if editor.secret_saved {
            "Saved. Type to replace it."
        } else {
            "Only if the client has one"
        },
        secret: true,
        off: false,
    };
    let issuer = plain(
        look,
        editor,
        Field::Issuer,
        "mcp-issuer",
        "Issuer, if not the server's own",
        "https://",
    );
    let endpoint = plain(
        look,
        editor,
        Field::TokenEndpoint,
        "mcp-token-endpoint",
        "Token endpoint, if not on the issuer's address",
        "https://",
    );
    let mut secret = col().gap(5.0).child(input(look, editor, secret));
    if editor.retype_secret {
        secret = secret.child(row().child(button(
            look,
            "mcp-client-secret-none",
            "Use no client secret",
            ButtonVariant::Neutral,
            false,
            Main::leave_out_mcp_client_secret,
        )));
    }
    all = all
        .child(labelled(look, "Client ID", id, of(Problem::ClientId)))
        .child(labelled(
            look,
            "Client secret",
            secret,
            of(Problem::ClientSecret),
        ))
        .child(labelled(
            look,
            "Issuer, if not the server's own",
            issuer,
            of(Problem::Issuer),
        ))
        .child(labelled(
            look,
            "Token endpoint, if not on the issuer's address",
            endpoint,
            of(Problem::TokenEndpoint),
        ));
    all
}
