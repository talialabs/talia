//! The lower part of a project's page: the folders it works in besides its own, the commands its
//! `t3.json` sets up worktrees with, and its removal.

use rune::{El, ScrollSpec, Tx, col, icon, row, text};
use rune_kit::{ButtonVariant, ScrollBar, ScrollBarStyle, TextInput};
use talia_native_client::places::{projects, removal};
use talia_native_client::project_setup::folders::{self, Declared, MAX_FOLDERS};
use talia_native_client::starts::approval;
use talia_native_client::wire;

use crate::app::project_setup::folders::Adding;
use crate::app::{App, Main, Screen};
use crate::icons;
use crate::look::{Look, SMALL, TINY, TITLE};
use crate::settings_page::{card, heading, setting};
use crate::sign_in_view::{button, over_window};

/// How many folders the listing of the dialog shows.
const SHOWN: usize = 100;

/// A line of the page about its card.
fn note(look: &Look, words: &str) -> El {
    col()
        .px(16.0)
        .py(10.0)
        .child(text(words.to_owned()).font(TINY).color(look.muted).wrap())
}

pub(super) fn repositories(look: &Look, main: &Main, project: &wire::Project) -> Vec<El> {
    let places = main.project_places();
    let tracked = places.tracked.as_deref().unwrap_or_default();
    let off = places.saving || places.tracked.is_none();
    let id = project.id.clone();
    let add = button(
        look,
        "add-folder",
        "Add folder",
        ButtonVariant::Neutral,
        off || tracked.len() >= MAX_FOLDERS,
        Main::open_add_folder,
    );
    let mut rows = vec![setting(
        look,
        "Folder",
        &project.workspace_root,
        None,
        vec![add],
    )];
    if places.tracked.is_some() && tracked.is_empty() {
        let words = "Repositories inside this folder are part of the project as soon as they are \
                     there. Add a folder to bring in one from somewhere else.";
        rows.push(note(look, words).key("folders-none"));
    }
    for folder in tracked {
        let mut controls = Vec::new();
        if let Some(state) = folder.state {
            let color = if state == folders::State::Missing {
                look.failed
            } else {
                look.muted
            };
            controls.push(text(state.words()).font(TINY).color(color));
        }
        // A repository inside the project's folder is there for as long as it is on disk.
        if !folder.discovered {
            let (project, path) = (id.clone(), folder.path.clone());
            let remove = button(
                look,
                &format!("untrack-{}", folder.path),
                "Remove",
                ButtonVariant::Ghost,
                off,
                move |main| main.untrack_folder(&project, &path),
            );
            controls.push(remove.label(format!("Remove {} from the project", folder.name)));
        }
        let shown = folders::shown_path(&folder.path, &project.workspace_root);
        let line = setting(look, &folder.name, shown, None, controls);
        rows.push(line.key(format!("folder-of-{}", folder.path)));
    }
    for folder in &places.suggested {
        let (project_id, offered) = (id.clone(), folder.clone());
        let add = button(
            look,
            &format!("track-{}", folder.path),
            "Add",
            ButtonVariant::Ghost,
            off,
            move |main| main.track_folder(&project_id, &offered),
        )
        .label(format!("Add {} to the project", folder.name));
        let from = text("In workspace file").font(TINY).color(look.muted);
        let shown = folders::shown_path(&folder.path, &project.workspace_root);
        let line = setting(look, &folder.name, shown, None, vec![from, add]);
        rows.push(line.key(format!("offered-{}", folder.path)));
    }
    if let Some(problem) = &places.problem {
        rows.push(note(look, problem).key("folders-problem"));
    }
    vec![heading(look, "Repositories"), card(look, rows)]
}

/// One command, with its whole text. `off` is for both presses; `allowed` is false where a policy
/// turns the commands off, and then only what was approved can be taken back.
fn command_row(look: &Look, one: &Declared, off: bool, allowed: bool) -> El {
    let approved = one.approved;
    let command = &one.command;
    let drawn = one.clone();
    let (words, variant, label) = if approved {
        ("Revoke", ButtonVariant::Ghost, "Revoke approval of the")
    } else {
        ("Approve", ButtonVariant::Neutral, "Approve the")
    };
    let state = text(match (allowed, approved) {
        (false, _) => "Off",
        (true, true) => "Approved",
        (true, false) => "Needs approval",
    });
    let act = rune_kit::Button::new(words)
        .variant(variant)
        .disabled(off || (!approved && !allowed))
        .on_press(move |app: &mut App, _: &mut Tx| {
            let now = app.time();
            if let Some(main) = app.main_mut() {
                main.approve_command(&drawn, now);
            }
        })
        .build(&look.kit)
        .key(format!("approve-{}", command.kind))
        .label(format!("{label} {} command", command.kind));
    let title = match command.kind.as_str() {
        "create" => "Create command",
        "remove" => "Remove command",
        other => other,
    };
    let head = setting(
        look,
        title,
        command.when(),
        None,
        vec![state.font(TINY).color(look.muted), act],
    );
    // Said outside the box, so that nothing below its edge goes unnoticed.
    let length = command.length().map(|length| {
        col()
            .key("command-length")
            .px(16.0)
            .pb(6.0)
            .child(text(length).font(TINY).color(look.text).wrap())
    });
    let written = col()
        .key(format!("command-{}", command.kind))
        .mx(16.0)
        .mb(12.0)
        .px(10.0)
        .py(8.0)
        .max_h(190.0)
        .radius(7.0)
        .fill(look.hover)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(
            text(command.shown())
                .font(TINY.mono())
                .color(look.text)
                .wrap_anywhere()
                .selectable(true),
        )
        .scroll_bar_styled(
            ScrollBarStyle::native(look.muted, look.text)
                .inside()
                .always_visible(),
        );
    col()
        .key(format!("command-of-{}", command.kind))
        .child(head)
        .children(length)
        .child(written)
}

/// Nothing for a project that declares no commands, as most do.
pub(super) fn worktree(look: &Look, main: &Main) -> Vec<El> {
    let places = main.project_places();
    if places.commands.is_empty() {
        let problem = places.commands_problem.as_ref();
        return problem.map_or_else(Vec::new, |problem| {
            let words = format!("Could not load the worktree layout commands. {problem}");
            let again = button(
                look,
                "retry-commands",
                "Retry",
                ButtonVariant::Neutral,
                false,
                Main::read_commands_again,
            );
            let again = row().px(16.0).pb(10.0).child(again);
            vec![
                heading(look, "Worktree layout"),
                card(look, vec![note(look, &words), again]),
            ]
        });
    }
    let allowed = approval::policy_allows(main.server_config().value());
    let words = if allowed {
        "This project's t3.json sets up worktree threads with its own commands. They run on this \
         environment's machine with your permissions, outside any agent sandbox, and only as \
         approved here: a command whose text changes needs approval again."
    } else {
        "A managed policy turns a project's worktree commands off here."
    };
    let off = places.approving || places.barred;
    let commands = places.commands.iter();
    let rows = commands.map(|one| command_row(look, one, off, allowed));
    let barred = places.barred.then(|| {
        note(
            look,
            "This connection cannot approve commands. Use a client that can use the terminal.",
        )
        .key("commands-barred")
    });
    let all = std::iter::once(note(look, words).key("commands-about"))
        .chain(rows)
        .chain(barred);
    vec![heading(look, "Worktree layout"), card(look, all.collect())]
}

/// Nothing for a folder without a repository: another machine could not get it.
pub(super) fn elsewhere(look: &Look, project: &wire::Project) -> Vec<El> {
    if project.repository_identity.is_none() {
        return Vec::new();
    }
    let id = project.id.clone();
    // Where it can go is found at the press, which says when there is nowhere.
    let add = rune_kit::Button::new("Add to another machine…")
        .variant(ButtonVariant::Neutral)
        .on_press(move |app: &mut App| app.ask_add_project(&id, None, None))
        .build(&look.kit)
        .key("project-add-elsewhere");
    let said = "Clones its repository on a machine this app is connected to.";
    let row = setting(look, "Add to another machine", said, None, vec![add]);
    vec![heading(look, "Machines"), card(look, vec![row])]
}

pub(super) fn danger(look: &Look, main: &Main, project: &wire::Project) -> Vec<El> {
    let id = project.id.clone();
    let said = removal::described(
        main.server_config().value(),
        &project.workspace_root,
        &project.id,
    );
    let remove = rune_kit::Button::new("Remove project")
        .variant(ButtonVariant::Danger)
        .on_press(move |app: &mut App, _: &mut Tx| {
            let now = app.time();
            if let Some(main) = app.main_mut() {
                main.ask_removal(&id, now);
            }
        })
        .build(&look.kit)
        .key("remove-project");
    vec![
        heading(look, "Danger"),
        card(
            look,
            vec![setting(look, "Remove project", said, None, vec![remove])],
        ),
    ]
}

fn path_lens(app: &mut App) -> &mut rune::TextEdit {
    match &mut app.screen {
        Screen::Main(main) => match main.adding_folder_mut() {
            Some(adding) => &mut adding.path,
            None => &mut app.nowhere,
        },
        Screen::Pairing(_) => &mut app.nowhere,
    }
}

/// A folder of the listing.
fn folder_row(look: &Look, key: String, name: &str, path: String) -> El {
    row()
        .key(key)
        .role("button")
        .focusable(true)
        .label(name.to_owned())
        .h(30.0)
        .px(8.0)
        .gap(8.0)
        .items_center()
        .radius(6.0)
        .hover_fill(look.hover)
        .child(icon(&icons::FOLDER, 14.0).color(look.muted))
        .child(
            text(name.to_owned())
                .font(SMALL)
                .color(look.text)
                .truncate(),
        )
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.set_addable(path.clone());
            }
        })
}

fn listing(look: &Look, adding: &Adding, window: (f32, f32)) -> El {
    let written = &adding.path.text;
    let mut rows = Vec::new();
    if let Some(up) = projects::up(projects::folder_of(written)) {
        rows.push(folder_row(look, "folder-up".to_owned(), "..", up));
    }
    let mut words = None;
    if let Some(problem) = &adding.problem {
        words = Some(problem.clone());
    } else if let Some((_, folders)) = adding.shown() {
        let narrowed = projects::narrowed(folders, projects::leaf(written));
        let hidden = narrowed.len().saturating_sub(SHOWN);
        for folder in narrowed.into_iter().take(SHOWN) {
            let key = format!("folder-{}", folder.name);
            let into = projects::into(written, &folder.name);
            rows.push(folder_row(look, key, &folder.name, into));
        }
        if hidden > 0 {
            words = Some(format!("{hidden} more. Keep typing to narrow the list."));
        }
    } else if projects::is_path(written) {
        words = Some("Loading folders…".to_owned());
    }
    let words = words.map(|words| text(words).font(TINY).color(look.muted).wrap());
    col()
        .key("folder-list")
        .h((window.1 - 320.0).clamp(120.0, 260.0))
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .children(rows)
        .children(words)
}

/// The dialog that adds a folder.
pub(super) fn dialog(look: &Look, main: &Main, window: (f32, f32)) -> Option<El> {
    let adding = main.adding_folder()?;
    let field = TextInput::new(&adding.path)
        .label("Folder path")
        .placeholder("/path/to/repository")
        .width(None)
        .height(32.0)
        .text_style(SMALL.mono())
        .on_edit(path_lens)
        .on_change(|app: &mut App, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.list_addable();
            }
        })
        .on_submit(|app: &mut App, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.add_written_folder();
            }
        })
        .build(&look.kit)
        .key("folder-path")
        .autofocus();
    let cancel = button(
        look,
        "folder-cancel",
        "Cancel",
        ButtonVariant::Neutral,
        false,
        Main::close_add_folder,
    );
    let add = button(
        look,
        "folder-add",
        "Add folder",
        ButtonVariant::Contrast,
        adding.folder().is_none() || main.project_places().saving,
        Main::add_written_folder,
    );
    let content = col()
        .gap(12.0)
        .child(text("Add folder").font(TITLE).color(look.text))
        .child(
            text("Track a repository or folder anywhere on this project's machine.")
                .font(SMALL)
                .color(look.muted)
                .wrap(),
        )
        .child(field)
        .child(listing(look, adding, window))
        .child(row().gap(8.0).justify_end().child(cancel).child(add));
    let width = (window.0 - 48.0).min(480.0);
    Some(over_window(
        look,
        "Add folder",
        width,
        Main::close_add_folder,
        content,
    ))
}
