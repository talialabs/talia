//! Over the message field while the thread's folder is gone (`ThreadWorkspaceDialog.tsx`,
//! `missingWorkspaceBannerItem`).

use rune::text::MiddleTruncate;
use rune::{El, Tx, icon, row, text};
use rune_kit::{Button, ButtonVariant, ControlSize};
use talia_native_client::middle;

use crate::app::missing_folder::MISSING;
use crate::app::{App, Main};
use crate::look::{Look, SMALL_MEDIUM, TINY};
use crate::{add_project, icons};

pub fn view(look: &Look, main: &Main) -> Option<El> {
    let missing = main.missing_folder()?;
    // The path's end names the folder, so its start gives way.
    let path = text(missing.path.clone())
        .key("missing-folder-path")
        .font(TINY.mono())
        .color(look.muted)
        .grow(1.0)
        .min_w(0.0);
    let path = match middle::tail(&missing.path) {
        Some(tail) => path.truncate_middle_with(MiddleTruncate {
            tail_graphemes: Some(tail),
            ..MiddleTruncate::default()
        }),
        None => path.truncate(),
    };
    let words = if missing.checking {
        "Checking…"
    } else {
        "Check again"
    };
    let check = Button::new(words)
        .variant(ButtonVariant::Ghost)
        .control_size(ControlSize::Small)
        .disabled(missing.checking)
        .on_press(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.check_folder();
            }
        })
        .build(&look.kit)
        .key("check-folder");
    let movable = main.thread_row().filter(|row| main.may_change_folder(row));
    let moves = movable.map(|row| {
        // Without a folder of its own the thread works in its project's, which every thread of the
        // project misses as much.
        let project = !row.worktree && !main.menu_support(row).scratch;
        let choose = if project {
            "Change project folder"
        } else {
            "Choose folder"
        };
        let act = |key: &'static str, words: &'static str, run: fn(&mut Main, &str, bool)| {
            let thread = row.id.clone();
            Button::new(words)
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .on_press(move |app: &mut App, tx: &mut Tx| {
                    if let Some(main) = app.main_mut() {
                        run(main, &thread, project);
                    }
                    add_project::focus(app, tx);
                })
                .build(&look.kit)
                .key(key)
        };
        let leave = main.may_leave_project(row).then(|| {
            act(
                "leave-project",
                "Continue without project",
                |main, thread, _| {
                    main.open_leave_project(thread);
                },
            )
        });
        let choose = act("choose-folder", choose, |main, thread, project| {
            main.open_workspace_folder(thread, project);
        });
        [Some(choose), leave]
    });
    let said = row()
        .min_w(0.0)
        .gap(10.0)
        .items_center()
        .child(icon(&icons::FOLDER_X, 16.0).color(look.waiting))
        .child(text(MISSING).font(SMALL_MEDIUM).color(look.title))
        .child(path.help(missing.path).help_above());
    // Beside three buttons the path would have no room: it has a line of its own then.
    let said = if moves.is_some() {
        said.w_full()
    } else {
        said.grow(1.0)
    };
    Some(
        row()
            .key("missing-folder")
            .role("group")
            .label(MISSING)
            .px(14.0)
            .py(6.0)
            .gap(4.0)
            .items_center()
            .flex_wrap()
            .child(said)
            .children(moves.into_iter().flatten().flatten())
            .child(check),
    )
}
