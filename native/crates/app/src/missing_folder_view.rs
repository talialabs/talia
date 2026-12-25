//! At the end of the conversation while the thread's folder is gone (`MissingWorkspaceWarning`).

use rune::{El, Tx, col, icon, row, text};
use rune_kit::{Button, ButtonVariant, ControlSize};

use crate::app::missing_folder::MISSING;
use crate::app::{App, Main};
use crate::look::{COLUMN_PAD, Look, TINY, TINY_MEDIUM};
use crate::{add_project, icons};

pub fn view(look: &Look, main: &Main) -> Option<El> {
    let missing = main.missing_folder()?;
    let pane = main.pane();
    let words = if missing.checking {
        "Checking…"
    } else {
        "Check again"
    };
    let check = Button::new(words)
        .variant(ButtonVariant::Ghost)
        .control_size(ControlSize::Small)
        .disabled(missing.checking)
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_with_mut(pane) {
                main.in_pane(pane, Main::check_folder);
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
        let act =
            |key: &'static str, words: &'static str, variant, run: fn(&mut Main, &str, bool)| {
                let thread = row.id.clone();
                Button::new(words)
                    .variant(variant)
                    .control_size(ControlSize::Small)
                    .on_press(move |app: &mut App, tx: &mut Tx| {
                        if let Some(main) = app.main_with_mut(pane) {
                            run(main, &thread, project);
                        }
                        add_project::focus(app, tx);
                    })
                    .build(&look.kit)
                    .key(key)
            };
        let choose = act(
            "choose-folder",
            choose,
            ButtonVariant::Contrast,
            |main, thread, project| main.open_workspace_folder(thread, project),
        );
        let leave = main.may_leave_project(row).then(|| {
            act(
                "leave-project",
                "Continue without project",
                ButtonVariant::Outline,
                |main, thread, _| main.open_leave_project(thread),
            )
        });
        [Some(choose), leave]
    });
    let said = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(6.0)
        .child(text(MISSING).font(TINY_MEDIUM).color(look.waiting))
        .child(
            text(missing.path)
                .key("missing-folder-path")
                .font(TINY.mono())
                .color(look.title)
                .wrap_anywhere(),
        )
        .child(
            row()
                .gap(6.0)
                .items_center()
                .flex_wrap()
                .children(moves.into_iter().flatten().flatten())
                .child(check),
        );
    let card = row()
        .key("missing-folder")
        .role("group")
        .label(MISSING)
        .w_full()
        .px(12.0)
        .py(8.0)
        .gap(8.0)
        .radius(12.0)
        .fill(look.waiting.alpha(0.08))
        .border(1.0, look.waiting.alpha(0.32))
        .child(icon(&icons::FOLDER_X, 16.0).color(look.waiting))
        .child(said);
    Some(
        row()
            .w_full()
            .max_w(look.column + 2.0 * COLUMN_PAD)
            .px(COLUMN_PAD)
            .py(12.0)
            .child(card),
    )
}
