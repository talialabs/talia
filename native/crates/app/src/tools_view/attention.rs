//! The first two sections of Settings, Tools: what needs attention, and the projects' own servers.

use rune::{El, col, el, row, text};
use talia_native_client::tools::{self, Failure};
use talia_native_parts::button::{Button, Size, Variant};

use super::{about, saying, server_row};
use crate::app::{App, Main};
use crate::look::{Look, TINY, TITLE};
use crate::settings_page::{card, heading};
use crate::sign_in_view::{alert, button};

/// "Needs attention": the servers agents could not start.
pub(super) fn failures(look: &Look, main: &Main) -> Option<El> {
    let config = main.server_config();
    let failures = main.mcp_failures();
    if !config.loaded() || failures.is_empty() {
        return None;
    }
    let rows = failures
        .iter()
        .enumerate()
        .map(|(at, failure)| {
            let line = failure_row(look, main, failure);
            if at > 0 {
                line.border_sides([1.0, 0.0, 0.0, 0.0], look.line)
            } else {
                line
            }
        })
        .collect();
    Some(
        col()
            .key("mcp-failures")
            .gap(10.0)
            .pb(14.0)
            .child(heading(look, "Needs attention"))
            .child(card(look, rows)),
    )
}

/// The project as the row names it: its title, or its folder when another has the same title.
pub(super) fn checkout(main: &Main, project: &str) -> String {
    let projects = &main.view.shell.projects;
    let Some(one) = projects.iter().find(|one| one.id == project) else {
        return project.to_owned();
    };
    let shared = projects.iter().filter(|other| other.title == one.title);
    if shared.count() > 1 {
        one.workspace_root.clone()
    } else {
        one.title.clone()
    }
}

fn failure_row(look: &Look, main: &Main, failure: &Failure) -> El {
    let name = failure.name.clone();
    let shown = tools::server_shown(&name).to_owned();
    let key = format!(
        "failed-{}-{:?}-{}-{name}",
        failure.instance,
        failure.defined_by,
        failure.project.as_deref().unwrap_or("")
    );
    let title = row()
        .key("failed-name")
        .gap(8.0)
        .items_center()
        .child(el().size(8.0, 8.0).radius(4.0).fill(look.waiting))
        .child(text(name.clone()).font(TITLE).color(look.text).truncate())
        .children(failure.project.as_deref().map(|project| {
            text(checkout(main, project))
                .font(TINY)
                .color(look.muted)
                .truncate()
        }));
    let said = if failure.session.is_some() {
        format!("{} needs a sign-in", failure.provider)
    } else {
        format!("Failed to start in {}", failure.provider)
    };
    let mut status = row().key("failed-said").gap(8.0).items_center();
    status = status.child(text(said.clone()).font(TINY).color(look.muted).wrap());
    let mut actions = row().key("actions").gap(6.0).items_center();
    if let Some(session) = &failure.session {
        let thread = session.thread.clone();
        status = status.child(
            Button::new("Open thread")
                .variant(Variant::Ghost)
                .size(Size::Xs)
                .build(look.paint())
                .on_press(move |app: &mut App| {
                    if let Some(main) = app.main_mut() {
                        main.leave_settings_to_thread();
                        main.open_thread(&thread);
                    }
                })
                .key("failed-thread"),
        );
        let (session, of) = (session.clone(), name.clone());
        actions = actions.child(
            button(
                look,
                "failed-sign-in",
                "Sign in",
                Variant::Default,
                false,
                move |main| main.begin_session_sign_in(&session, &of),
            )
            .label(format!("Sign in to {shown}")),
        );
    }
    if tools::held(main.server_config().settings(), failure).is_some() {
        let removed = failure.clone();
        let remove = button(
            look,
            "failed-remove",
            "Remove",
            Variant::Secondary,
            false,
            move |main| main.ask_remove_failed(&removed),
        )
        .label(format!("Remove {shown} from talia"));
        let why = main.mcp_managed(&failure.setting());
        actions = actions.child(super::managed(remove, why.as_deref()));
    }
    row()
        .key(key)
        .role("listitem")
        .label(format!("{name}: {said}"))
        .px(16.0)
        .py(10.0)
        .gap(12.0)
        .items_center()
        // The buttons go under what is said where it needs the line for itself.
        .flex_wrap()
        .justify_end()
        .child(
            col()
                .grow(1.0)
                .shrink()
                .flex_basis(230.0)
                .min_w(0.0)
                .gap(2.0)
                .child(title)
                .child(status),
        )
        .child(actions)
}

/// The projects' own servers, a section each, in the order of the projects.
pub(super) fn projects(look: &Look, main: &Main) -> Vec<El> {
    if !main.server_config().loaded() {
        return Vec::new();
    }
    let settings = main.server_config().settings();
    let mut sections = Vec::new();
    for project in &main.view.shell.projects {
        let Some(own) = main.project_servers(&project.id) else {
            continue;
        };
        let configs = tools::project_configs(settings, &project.id);
        let rows = match (&own.servers, &own.lost) {
            (Some(servers), _) if servers.is_empty() => continue,
            (Some(servers), _) => servers
                .iter()
                .enumerate()
                .map(|(at, server)| {
                    let config = configs.get(&server.name);
                    let line = server_row(look, main, Some(&project.id), server, config);
                    if at > 0 {
                        line.border_sides([1.0, 0.0, 0.0, 0.0], look.line)
                    } else {
                        line
                    }
                })
                .collect(),
            (None, None) => vec![
                saying(look, "Checking your MCP servers…", None, None)
                    .key("mcp-checking")
                    .role("status"),
            ],
            (None, Some(why)) => {
                let id = project.id.clone();
                let again = button(
                    look,
                    "mcp-retry",
                    "Try again",
                    Variant::Secondary,
                    false,
                    move |main| main.check_project_servers(&id),
                );
                let why = Some(alert(look, why));
                let title = "Couldn't check your MCP servers";
                vec![saying(look, title, why, Some(again)).key("mcp-lost")]
            }
        };
        sections.push(
            col()
                .key(format!("project-mcp-{}", project.id))
                .gap(8.0)
                .pb(14.0)
                .child(heading(look, "This project's servers"))
                .child(about(
                    look,
                    "Only agents working in this project get these.",
                ))
                .child(
                    text(project.workspace_root.clone())
                        .font(TINY.mono())
                        .color(look.muted)
                        .truncate(),
                )
                .child(card(look, rows)),
        );
    }
    sections
}
