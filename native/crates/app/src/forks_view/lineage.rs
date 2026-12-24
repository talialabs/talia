//! "Lineage" in the card: the thread's relatives, each a way there, the button that merges a fork
//! back, and the menu with "Disconnect agent session".

use rune::{Color, El, Icon, Tx, col, el, icon, row, text};
use rune_kit::{HoverCard, Menu, MenuItem, Placement, Spinner};
use talia_native_client::forks::lineage::Relation;
use talia_native_client::thread::agent::{State as Doing, elapsed_compact};
use talia_native_client::thread::agent_model::Speed;
use talia_native_client::thread::panel::Target;
use talia_native_client::time::Millis;

use crate::agent_sign::{self, Kept};
use crate::app::forks::{Agent, Agents, Card, Group, Line, Merge, Parent, Section};
use crate::app::glance::card::Part;
use crate::app::{App, Main};
use crate::details_card_view::{heading, section_body};
use crate::glance_card_view;
use crate::icons;
use crate::keys;
use crate::look::{Look, SMALL_MEDIUM, TINY};
use crate::steady::SHOWN_FOR;

/// The menu of "Lineage actions", by its name in Rune.
const ACTIONS: &str = "lineage-menu";

/// The section, which a thread with no relatives and no subagents does not have.
pub fn section(look: &Look, app: &App, main: &Main, now: Millis) -> Option<El> {
    let section = app.lineage(main)?;
    let column = col()
        .key("lineage")
        .role("group")
        .label("Lineage")
        .child(head(look, &section, main.thread_id()));
    Some(column.children((!section.folded).then(|| body(look, app, &section, now))))
}

fn head(look: &Look, section: &Section, thread: Option<&str>) -> El {
    let running = section.agents.running();
    let count = match running {
        0 => (section.folded).then(|| {
            let parent = usize::from(section.parent.is_some());
            (parent + section.lines.len() + section.agents.count()).to_string()
        }),
        running => Some(format!("{running} running")),
    };
    let heading = heading(look, "Lineage")
        .key("lineage-heading")
        .role("button")
        .focusable(true)
        .label("Lineage")
        .expanded(!section.folded)
        .hover_fill(look.hover)
        .on_press(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.fold_lineage();
            }
        })
        .children(count.map(|count| text(count).font(TINY).color(look.muted)));
    let actions = section
        .actions
        .map(|(open, busy)| dots(look, thread.unwrap_or_default(), open, busy));
    let panel = section.panel.map(|open| {
        let words = if open {
            "Close right panel"
        } else {
            "Open subagents in panel"
        };
        el().key("lineage-panel")
            .role("button")
            .focusable(true)
            .label(words)
            .help(words)
            .expanded(open)
            .size(28.0, 28.0)
            .radius(7.0)
            .center()
            .hover_fill(look.hover)
            .on_press(|app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.toggle_lineage_panel();
                }
            })
            .child(icon(&icons::PANEL_RIGHT, 14.0).color(look.muted))
    });
    row().child(heading).children(panel).children(actions)
}

/// "⋯", which puts up the menu of "Lineage actions". Off while something is under way.
fn dots(look: &Look, thread: &str, open: bool, busy: bool) -> El {
    // It goes with the card, its section or its thread, and the menu with it: that is not up
    // again when they are back.
    let gone = el()
        .key(format!("lineage-actions-of:{thread}"))
        .a11y_hidden()
        .absolute(0.0, 0.0)
        .size(0.0, 0.0)
        .on_unmount(|app: &mut App, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.close_lineage_actions();
            }
        });
    let button = el()
        .key("lineage-actions")
        .role("button")
        .focusable(true)
        .label("Lineage actions")
        .expanded(open)
        .size(28.0, 28.0)
        .radius(7.0)
        .center()
        .child(icon(&icons::DOTS, 14.0).color(look.muted))
        .child(gone);
    let button = if busy {
        button.aria_disabled(true).opacity(0.45)
    } else {
        button.hover_fill(look.hover)
    };
    let menu = Menu::new(ACTIONS).trigger(button).open(open);
    let menu = if busy {
        menu
    } else {
        menu.on_toggle(|app: &mut App| {
            let now = app.time();
            if let Some(main) = app.main_mut() {
                main.lineage_actions(now);
            }
        })
    };
    menu.build_trigger(&look.kit)
}

/// The menu of "Lineage actions", over everything else (`ThreadRelationshipsControl.tsx`).
pub fn actions_menu(app: &App, main: &Main, dark: bool, layer: &mut Vec<El>) {
    if !main.lineage_menu_up() {
        return;
    }
    // The keyboard is on the entry as soon as the menu is up, and a second Return was meant for
    // "⋯": a key is heard once the menu has stood. The pointer's entry is at another place than
    // "⋯", so of its presses only the second of two at one place is not heard. The menu stays
    // where nothing was.
    let chosen = keys::meant_for(Main::disconnect_session);
    let disconnect = MenuItem::new("Disconnect agent session")
        .key("disconnect-session")
        .icon(&icons::UNPLUG)
        .close_on_select(false)
        .on_select_tx(move |app: &mut App, tx: &mut Tx| {
            let since = app.main().and_then(Main::lineage_menu_since);
            let age = since.map(|since| app.time() - since);
            let young = age.is_some_and(|age| (0..SHOWN_FOR).contains(&age));
            if !(tx.by_keys() && young) {
                chosen(app, tx);
            }
        });
    Menu::new(ACTIONS)
        .label("Lineage actions")
        .placement(Placement::BottomEnd)
        .min_width(240.0)
        .open(true)
        .on_close(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.close_lineage_actions();
            }
        })
        .item(disconnect)
        .build_overlay(&app.look(dark).kit, layer);
}

fn body(look: &Look, app: &App, section: &Section, now: Millis) -> El {
    let lines = section.lines.iter().take(section.shown).map(|line| {
        let merge = { section.merge.as_ref() }.filter(|merge| merge.into == line.thread);
        relative(look, line, merge)
    });
    let related = (section.lines.len(), section.shown);
    let related = paged(look, "lineage-more", related, |main| main.more_lineage());
    let agents = &section.agents;
    let at_work = group(look, app, agents, &agents.active, now);
    let at_work_more = (agents.active.rows.len(), agents.active.shown);
    let at_work_more = paged(look, "lineage-more-agents", at_work_more, |main| {
        main.more_agents(false);
    });
    let earlier = (!agents.previous.rows.is_empty()).then(|| previous(look, agents));
    let open = agents.previous_open;
    let gone = open.then(|| group(look, app, agents, &agents.previous, now));
    let gone_more = (agents.previous.rows.len(), agents.previous.shown);
    let gone_more = paged(look, "lineage-more-previous", gone_more, |main| {
        main.more_agents(true);
    });
    let preparing = (agents.preparing > 0).then(|| preparing(look, agents.preparing));
    section_body()
        .children(section.parent.as_ref().map(|one| delegator(look, one)))
        .children(lines)
        .children(related)
        .children(at_work)
        .children(at_work_more)
        .children(earlier)
        .children(gone.into_iter().flatten())
        .children(gone_more.filter(|_| open))
        .children(preparing)
}

fn group<'a>(
    look: &'a Look,
    app: &'a App,
    agents: &'a Agents,
    group: &'a Group,
    now: Millis,
) -> impl Iterator<Item = El> + 'a {
    let shown = group.rows.iter().take(group.shown);
    shown.map(move |one| agent(look, app, agents, one, now))
}

/// A subagent's row: a press goes to it, and its Stop shows under the pointer.
fn agent(look: &Look, app: &App, agents: &Agents, one: &Agent, now: Millis) -> El {
    let stopping = agents.stopping.is_some() && agents.stopping == one.thread;
    let trail = if one.failed {
        Some(
            text("Failed")
                .font(TINY)
                .color(look.failed)
                .key("agent-failed"),
        )
    } else if one.running {
        let spin = Spinner::new().size(12.0).color(look.muted).build(&look.kit);
        Some(el().key("agent-running").label("Running").child(spin))
    } else {
        None
    };
    let took = one
        .times
        .map(|(from, to)| elapsed_compact(to.unwrap_or(now) - from));
    let when = (!one.failed)
        .then(|| took.or_else(|| (!one.running).then(|| one.status.to_owned())))
        .flatten();
    let at = { one.remote.as_ref() }.map(|remote| format!("on {}", remote.label));
    let second = { one.model.iter().chain(one.effort.iter()) }
        .cloned()
        .chain(at)
        .chain(when)
        .collect::<Vec<_>>()
        .join("  ");
    let open = row()
        .key(format!("agent-open:{}", one.key))
        .role("button")
        .focusable(true)
        .label(format!("{} {}", one.title, one.status))
        .h(42.0)
        .grow(1.0)
        .min_w(0.0)
        .pl(10.0)
        .pr(8.0)
        .gap(10.0)
        .items_center()
        .radius(7.0)
        .child(agent_sign::beside(
            look,
            agent_sign::logo(look, &one.driver, 14.0),
            one.account.as_ref().map(Kept::lend),
            look.raised,
        ))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(
                    row()
                        .gap(6.0)
                        .items_center()
                        .child(
                            text(one.title.as_str())
                                .font(SMALL_MEDIUM)
                                .color(look.title)
                                .grow(1.0)
                                .min_w(0.0)
                                .truncate(),
                        )
                        .children(trail),
                )
                .child(text(second).font(TINY).color(look.muted).truncate()),
        );
    // A card of its own where the thread knows the subagent, else the words of a tooltip.
    let open = match (&one.card, &one.remote) {
        (Some(_), _) => glance_card_view::pointed(open, &agents.of, &one.key, Part::Agent),
        (None, Some(remote)) => {
            let paired = (app.machines.known.iter())
                .any(|machine| machine.environment_id == remote.environment_id);
            let hint = crate::subagent::open_hint(paired, &remote.label);
            open.help(format!("{}. {hint}. {}", one.title, one.status))
        }
        (None, None) => open.help(format!("{}. Open subagent. {}", one.title, one.status)),
    };
    let thread = one.thread.clone();
    let open = match one.remote.clone() {
        Some(remote) => {
            let title = one.title.clone();
            open.on_press(move |app: &mut App, tx: &mut Tx| {
                app.close_thread_card();
                crate::subagent::open_on(app, tx, &remote, &title);
            })
        }
        None => {
            let menu = crate::small_menu_view::side(thread.as_deref().unwrap_or_default());
            let open = open.on_secondary_press(move |app: &mut App, at, tx: &mut Tx| {
                app.close_thread_card();
                menu(app, at, tx);
            });
            open.on_press(move |app: &mut App| {
                app.close_thread_card();
                if let (Some(main), Some(thread)) = (app.main_mut(), &thread) {
                    main.open_related(thread);
                }
            })
        }
    };
    let stop = { one.stop.clone() }.map(|target| stop(look, agents, one, target, stopping));
    row()
        .key(format!("agent:{}", one.key))
        .items_center()
        .radius(7.0)
        .hover_fill(look.hover)
        .hover_group()
        .child(open)
        .children(stop)
}

/// The hover card of the row `key` in the card of the thread `of` (`SubagentTooltipContent`).
pub(crate) fn hover_card(
    app: &App,
    main: &Main,
    dark: bool,
    of: &str,
    key: &str,
    layer: &mut Vec<El>,
) {
    // The pane that shows that thread, whichever has the keyboard.
    let one = main.panes().into_iter().find_map(|pane| {
        let found = main.with_pane(pane, |main| {
            let here = main.thread_id() == Some(of);
            here.then(|| main.lineage_row(key)).flatten()
        });
        found.flatten()
    });
    let Some((one, card)) = one.and_then(|mut one| one.card.take().map(|card| (one, card))) else {
        return;
    };
    let look = app.look(dark);
    HoverCard::new("agent-card")
        .anchor_key(Part::Agent.anchor(of, key))
        .open(true)
        .placement(Placement::LeftStart)
        .width(320.0)
        .label("About this subagent")
        .on_hover_tx(glance_card_view::hover_card_itself)
        .child(glance_card_view::keeps_presses(about(
            look, &one, card, app.now,
        )))
        .build_overlay(&look.kit, layer);
}

fn about(look: &Look, one: &Agent, card: Card, now: Millis) -> El {
    let line = |sign: &'static Icon, color: Color, words: String| {
        row()
            .gap(8.0)
            .items_center()
            .child(icon(sign, 12.0).color(color))
            .child(
                text(words)
                    .font(TINY)
                    .color(look.muted)
                    .grow(1.0)
                    .min_w(0.0)
                    .truncate(),
            )
    };
    let working = card.state.is_live() && card.state != Doing::Waiting;
    let (sign, color) = match card.state {
        Doing::Completed => (&icons::CHECK, look.done),
        Doing::Failed => (&icons::CLOSE, look.failed),
        _ if working => (&icons::CIRCLE_DASHED, look.working),
        _ => (&icons::CIRCLE_DASHED, look.muted),
    };
    let took = one
        .times
        .map(|(from, to)| elapsed_compact(to.unwrap_or(now) - from));
    let state = row()
        .gap(6.0)
        .items_center()
        .child(icon(sign, 12.0).color(color))
        .child(text(card.word).font(TINY).color(color).grow(1.0))
        .children(took.map(|took| text(took).font(TINY).color(look.muted)));
    let speed = card.speed.map(|speed| {
        let (sign, words) = match speed {
            Speed::Fast => (&icons::ZAP_ON, "Fast mode on"),
            Speed::Ultrafast => (&icons::ULTRAFAST, "Ultrafast mode on"),
        };
        icon(sign, 12.0).color(look.muted).label(words)
    });
    let model = row()
        .gap(8.0)
        .items_center()
        .child(agent_sign::logo(look, &one.driver, 12.0))
        .child(
            text(card.model)
                .font(TINY)
                .color(look.muted)
                .min_w(0.0)
                .truncate(),
        )
        // The account's name in full, after the model (`SubagentTooltipContent`).
        .children(one.account.as_ref().map(|account| {
            let name = text(account.name.clone()).font(TINY).color(look.muted);
            name.key("agent-account").min_w(0.0).truncate()
        }))
        .children(speed)
        .children(card.effort.map(|effort| {
            let effort = text(effort).font(TINY).color(look.muted);
            effort.key("agent-effort")
        }));
    let places = card.places.into_iter().map(|place| {
        let branch = place.starts_with("Branch: ");
        let sign = if branch {
            &icons::BRANCH
        } else {
            &icons::FOLDER
        };
        line(sign, look.muted, place)
    });
    let preview = (card.preview).map(|words| line(&icons::TERMINAL, look.muted, words));
    col()
        .key("agent-about")
        .px(10.0)
        .py(8.0)
        .gap(6.0)
        .child(
            text(one.title.as_str())
                .font(SMALL_MEDIUM)
                .color(look.title)
                .truncate(),
        )
        .child(model)
        .child(state)
        .children(places)
        .children(preview)
}

fn stop(look: &Look, agents: &Agents, one: &Agent, target: Target, stopping: bool) -> El {
    let (name, help) = match target {
        Target::Workflow { .. } => ("Stop entire workflow".to_owned(), "Stop entire workflow"),
        _ => (format!("Stop subagent {}", one.title), "Stop subagent"),
    };
    let sign = if stopping {
        Spinner::new().size(12.0).color(look.muted).build(&look.kit)
    } else {
        icon(&icons::STOP, 12.0).color(look.muted)
    };
    let button = el()
        .key(format!("agent-stop:{}", one.key))
        .role("button")
        .focusable(true)
        .label(name)
        .help(help)
        .size(24.0, 24.0)
        .radius(7.0)
        .center()
        .mr(4.0)
        .child(sign);
    if agents.busy {
        return button.aria_disabled(true).opacity(0.45);
    }
    let thread = one.thread.clone().unwrap_or_default();
    button
        .group_opacity(0.0, 1.0)
        .hover_fill(look.hover)
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.stop_agent(&thread, &target);
            }
        })
}

/// "2 previous agents", which opens and closes them.
fn previous(look: &Look, agents: &Agents) -> El {
    let count = agents.previous.rows.len();
    let words = if count == 1 {
        "1 previous agent".to_owned()
    } else {
        format!("{count} previous agents")
    };
    let sign = if agents.previous_open {
        &icons::CHEVRON_DOWN
    } else {
        &icons::CHEVRON
    };
    let failed = (agents.failed > 0).then(|| {
        text(format!("{} failed", agents.failed))
            .font(TINY)
            .color(look.failed)
    });
    row()
        .key("lineage-previous")
        .role("button")
        .focusable(true)
        .label(words.clone())
        .expanded(agents.previous_open)
        .h(32.0)
        .pl(10.0)
        .pr(8.0)
        .gap(10.0)
        .items_center()
        .radius(7.0)
        .hover_fill(look.hover)
        .on_press(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.toggle_previous_agents();
            }
        })
        .child(icon(&icons::HISTORY, 14.0).color(look.muted))
        .child(
            text(words)
                .font(SMALL_MEDIUM)
                .color(look.title)
                .grow(1.0)
                .min_w(0.0)
                .truncate(),
        )
        .children(failed)
        .child(icon(sign, 12.0).color(look.muted))
}

fn preparing(look: &Look, count: usize) -> El {
    let agents = if count == 1 { "agent" } else { "agents" };
    let words = format!("{count} running {agents} preparing threads");
    row()
        .key("lineage-preparing")
        .h(28.0)
        .pl(10.0)
        .items_center()
        .child(text(words).font(TINY).color(look.muted))
}

/// The parent on a linked machine, which opens there where this app has that machine.
fn delegator(look: &Look, parent: &Parent) -> El {
    let on = parent.on.as_deref();
    let hint = match (parent.paired, on) {
        (true, Some(on)) => format!("Open parent agent on {on}"),
        (true, None) => "Open parent agent".to_owned(),
        (false, Some(on)) => {
            format!("Delegated from {on}. Connect to it to open the parent thread.")
        }
        (false, None) => {
            "Delegated from a linked environment. Connect to it to open the parent thread."
                .to_owned()
        }
    };
    let on = on.map(|on| format!("on {on}"));
    let name = [Some(parent.title.clone()), on.clone()];
    let line = row()
        .key("lineage-parent")
        .role("button")
        .focusable(true)
        .label(name.into_iter().flatten().collect::<Vec<_>>().join(" "))
        .help(format!("{}. {hint}", parent.title))
        .h(36.0)
        .min_w(0.0)
        .pl(10.0)
        .pr(8.0)
        .gap(10.0)
        .items_center()
        .radius(7.0)
        .child(icon(&icons::PARENT, 14.0).color(look.muted))
        .child(
            text(parent.title.as_str())
                .font(SMALL_MEDIUM)
                .color(look.title)
                .grow(1.0)
                .min_w(0.0)
                .truncate(),
        )
        .children(on.map(|on| text(on).font(TINY).color(look.muted).truncate()));
    if !parent.paired {
        return line.aria_disabled(true);
    }
    let (machine, thread) = (parent.machine.clone(), parent.thread.clone());
    line.hover_fill(look.hover)
        .on_press(move |app: &mut App, tx: &mut Tx| app.open_delegator(tx, &machine, &thread))
}

fn relative(look: &Look, line: &Line, merge: Option<&Merge>) -> El {
    let thread = line.thread.clone();
    // The menu and other relatives come and go before it.
    let key = format!("kin-{}", line.thread);
    let sign = match (&line.agent, line.relation) {
        (Some((driver, ..)), _) => {
            let account = line.account.as_ref().map(Kept::lend);
            let logo = agent_sign::logo(look, driver, 14.0);
            agent_sign::beside(look, logo, account, look.raised)
        }
        (None, Relation::ParentThread | Relation::ParentAgent) => {
            icon(&icons::PARENT, 14.0).color(look.muted)
        }
        (None, _) => icon(&icons::FORK, 14.0).color(look.muted),
    };
    let mut second = vec![line.relation.label().to_owned()];
    if let Some((_, model, effort)) = &line.agent {
        second.push(model.clone());
        second.extend(effort.clone());
    }
    let open = row()
        .key(format!("relative-{}", line.thread))
        .role("button")
        .focusable(true)
        .label(format!("{} {}", line.title, line.status))
        .help(format!(
            "{}. {}. {}",
            line.title,
            line.relation.hint(),
            line.status
        ))
        .h(42.0)
        .grow(1.0)
        .min_w(0.0)
        .pl(10.0)
        .pr(8.0)
        .gap(10.0)
        .items_center()
        .radius(7.0)
        .hover_fill(look.hover)
        .on_secondary_press(crate::small_menu_view::side(&thread))
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.open_related(&thread);
            }
        })
        .child(sign)
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(
                    text(line.title.as_str())
                        .font(SMALL_MEDIUM)
                        .color(look.title)
                        .truncate(),
                )
                .child(
                    text(second.join("  "))
                        .font(TINY)
                        .color(look.muted)
                        .truncate(),
                ),
        );
    let Some(merge) = merge else {
        return row().key(key).child(open);
    };
    row()
        .key(key)
        .items_center()
        .child(open)
        .child(back(look, merge))
        .child(text(line.status).font(TINY).color(look.muted).pr(8.0))
}

/// The merge button beside the thread it merges into.
fn back(look: &Look, merge: &Merge) -> El {
    let (label, help) = match &merge.title {
        Some(title) => (
            format!("Merge back to {title}"),
            format!("Merge this conversation back into {title}"),
        ),
        None => (
            "Merge back to source conversation".to_owned(),
            "Merge this conversation back into its source".to_owned(),
        ),
    };
    let help = if merge.ready {
        help
    } else {
        "Complete a run in this fork before merging it back".to_owned()
    };
    let sign = if merge.busy {
        &icons::RUNNING
    } else {
        &icons::MERGE
    };
    let button = el()
        .key("merge-back")
        .role("button")
        .focusable(true)
        .label(label)
        .help(help)
        .size(24.0, 24.0)
        .radius(7.0)
        .center()
        .mr(4.0)
        .child(icon(sign, 12.0).color(look.muted));
    if !merge.ready || merge.busy {
        return button.aria_disabled(true).opacity(0.45);
    }
    button.hover_fill(look.hover).on_press(|app: &mut App| {
        if let Some(main) = app.main_mut() {
            main.merge_back();
        }
    })
}

/// "Show more" or "Show less" under a group of which not all are shown, or more than at first.
fn paged(
    look: &Look,
    key: &str,
    (all, shown): (usize, usize),
    press: impl Fn(&mut Main) + 'static,
) -> Option<El> {
    (all > shown || shown > 5).then(|| {
        let hidden = all - shown;
        let (words, sign) = if hidden == 0 {
            ("Show less".to_owned(), &icons::CHEVRON_UP)
        } else {
            (
                format!("Show {} more", hidden.min(12)),
                &icons::CHEVRON_DOWN,
            )
        };
        row()
            .key(key)
            .role("button")
            .focusable(true)
            .label(words.clone())
            .h(28.0)
            .pl(10.0)
            .gap(10.0)
            .items_center()
            .radius(7.0)
            .hover_fill(look.hover)
            .on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    press(main);
                }
            })
            .child(icon(sign, 14.0).color(look.muted))
            .child(text(words).font(TINY).color(look.muted))
    })
}
