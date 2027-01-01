//! The head of an open file: its path in steps, each with the list of what is in the folder
//! (`FileBreadcrumbs.tsx`), and the button that opens it in an editor with the list of the others
//! (`OpenInPicker.tsx`).

use rune::{Color, El, Tx, el, icon, row, text};
use rune_kit::{Menu, MenuItem, Placement};
use talia_native_client::browse::{self as calls, Entry};

use super::{button, clear_filter, file_sign, list_key};
use crate::app::browse::head::{self, Contents, Head, Shows};
use crate::app::{App, Main};
use crate::look::{Look, SMALL, SMALL_MEDIUM};
use crate::{git_actions, icons, pane_view};

/// How wide a step may be (`max-w-40`).
const STEP: f32 = 160.0;
const EDITORS: &str = "file-editors";
/// How high a list is before it scrolls is the kit's; this is how wide it is.
const NARROWEST: f32 = 200.0;
const WIDEST: f32 = 320.0;

fn with(app: &mut App, then: impl FnOnce(&mut Main)) {
    if let Some(main) = app.main_mut() {
        then(main);
    }
}

/// The key of the list of a step, which also anchors it: no other pane has it.
fn step_key(main: &Main, folder: &str) -> String {
    format!("file-step:{}:{folder}", main.pane_key())
}

/// The path of an open file, from its project on.
pub(crate) fn steps(look: &Look, main: &Main, path: &str, stacked: bool) -> El {
    let steps = head::steps(&main.thread_project_name(), path);
    let outside = head::outside(path);
    let last = steps.len().saturating_sub(1);
    let end = format!("file-steps-end:{}", main.pane_key());
    let mut drawn = Vec::new();
    for (index, step) in steps.into_iter().enumerate() {
        let name = |color: Color, font| {
            text(step.label.clone())
                .font(font)
                .color(color)
                .truncate()
                .max_w(STEP)
        };
        if index == last {
            drawn.push(
                row()
                    .key("file-step-last")
                    .gap(4.0)
                    .px(2.0)
                    .items_center()
                    .label(step.label.clone())
                    .child(file_sign(look, path))
                    .child(name(look.text, SMALL_MEDIUM)),
            );
            // The end of a long path is what is seen of it, also when its tab is shown again. Not
            // the name: one wider than the room is in sight at its beginning too.
            let to = end.clone();
            drawn.push(
                el().key(end.clone())
                    .size(1.0, 1.0)
                    .on_mount_any(move |tx: &mut Tx| {
                        tx.live_only();
                        tx.scroll_into_view(to.clone());
                    }),
            );
            continue;
        }
        if outside {
            drawn.push(
                row()
                    .key(format!("step:{}", step.path))
                    .items_center()
                    .child(name(look.muted, SMALL))
                    .child(icon(&icons::CHEVRON, 14.0).color(look.faint)),
            );
            continue;
        }
        let (folder, file) = (step.path.clone(), path.to_owned());
        let go = el()
            .key("step")
            .role("button")
            .focusable(true)
            .label(step.label.clone())
            .px(2.0)
            .radius(4.0)
            .hover_fill(look.hover)
            .on_press(move |app: &mut App, tx: &mut Tx| {
                // What is looked for in the tree would hide the folder.
                clear_filter(app, tx);
                with(app, |main| {
                    main.show_folder(&folder, &file, stacked);
                    if !folder.is_empty() {
                        tx.scroll_into_view_in(list_key(&main.pane_key()), folder.clone());
                    }
                });
            })
            .child(name(look.muted, SMALL));
        let open = main.file_head().is_some_and(|head| {
            head.file == path
                && matches!(&head.shows, Shows::Folder { root, .. } if *root == step.path)
        });
        let key = step_key(main, &step.path);
        let (folder, file) = (step.path.clone(), path.to_owned());
        let more = el()
            .key("step-list")
            .role("button")
            .focusable(true)
            .label(format!("Browse {}", step.label))
            .help(format!("Browse {}", step.label))
            .expanded(open)
            .size(18.0, 20.0)
            .center()
            .radius(4.0)
            .hover_fill(look.hover)
            .on_press(move |app: &mut App| {
                with(app, |main| {
                    let shows = Shows::Folder {
                        root: folder.clone(),
                        at: folder.clone(),
                    };
                    main.toggle_file_head(&file, shows);
                });
            })
            .child(icon(&icons::CHEVRON, 14.0).color(look.muted));
        drawn.push(
            row()
                .key(format!("step:{}", step.path))
                .items_center()
                .child(go)
                .child(
                    Menu::new(key)
                        .trigger(more)
                        .open(open)
                        .build_trigger(&look.kit),
                ),
        );
    }
    let file = path.to_owned();
    row()
        .key("file-steps")
        .role("navigation")
        .label("File path")
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .items_center()
        .scroll_x()
        .scroll_edge_fade(16.0)
        .on_layout_tx(move |app: &mut App, [_, _, wide, _], tx: &mut Tx| {
            tx.live_only();
            if app
                .main_mut()
                .is_some_and(|main| main.steps_drawn(&file, wide))
            {
                tx.scroll_into_view(end.clone());
            }
        })
        .children(drawn)
}

/// "Open in …" and, beside it, the list of the editors. Those of this computer for a file of
/// another one. Where there are none, the list says so.
pub(super) fn open_in(look: &Look, main: &Main, path: &str) -> El {
    let preferred = main.folder_preferred();
    let words = "Open file in preferred editor";
    let first = button(look, "file-open", words, &icons::EXTERNAL);
    let first = match preferred {
        Some((editor, name)) => {
            let file = path.to_owned();
            first
                .label(format!("Open in {name}"))
                .help(format!("Open in {name}"))
                .on_press(move |app: &mut App| {
                    with(app, |main| main.open_file_in(&file, editor, name));
                })
        }
        None => first.aria_disabled(true).focusable(false).opacity(0.4),
    };
    let open =
        { main.file_head() }.is_some_and(|head| head.file == path && head.shows == Shows::Editors);
    let file = path.to_owned();
    let choose = button(
        look,
        "file-open-choose",
        "Choose editor",
        &icons::CHEVRON_DOWN,
    )
    .help("Choose editor")
    .w(18.0)
    .expanded(open)
    .on_press(move |app: &mut App| {
        with(app, |main| main.toggle_file_head(&file, Shows::Editors));
    });
    let key = format!("{EDITORS}:{}", main.pane_key());
    row()
        .key("file-open-in")
        .role("group")
        .label("Open in editor")
        .items_center()
        .child(first)
        .child(
            Menu::new(key)
                .trigger(choose)
                .open(open)
                .build_trigger(&look.kit),
        )
}

/// The list that is open in the head of a file.
pub(crate) fn menu(app: &App, main: &Main, dark: bool, layer: &mut Vec<El>) {
    let Some(head) = main.file_head() else {
        return;
    };
    let look = app.look(dark);
    let pane = head.pane;
    let listed = match &head.shows {
        Shows::Editors => editors(main, head),
        Shows::Folder { root, at } => folder(look, main, head, root, at),
    };
    listed
        .open(true)
        .on_close(move |app: &mut App| {
            pane_view::act_in(app, pane, |app| with(app, Main::close_file_head));
        })
        .build_overlay(&look.kit, layer);
}

fn editors(main: &Main, head: &Head) -> Menu {
    let pane = head.pane;
    let mut menu = Menu::new(format!("{EDITORS}:{}", main.pane_key()))
        .label("Choose editor")
        .placement(Placement::BottomEnd)
        .group_label("Open in…");
    let preferred = main.folder_preferred().map(|(id, _)| id);
    let installed = main.folder_editors();
    let unreachable = main.folder_unreachable();
    let none = installed.is_empty() && unreachable.is_none();
    for (id, name) in installed {
        let file = head.file.clone();
        menu = menu.item(
            MenuItem::new(name)
                .key(format!("open-file-in:{id}"))
                .radio(preferred == Some(id))
                .on_select(move |app: &mut App| {
                    pane_view::act_in(app, pane, |app| {
                        with(app, |main| main.open_file_in(&file, id, name));
                    });
                }),
        );
    }
    let none = none.then(|| git_actions::NO_EDITORS.to_owned());
    let said = { none.into_iter() }
        .chain(unreachable)
        .chain(main.folder_hint());
    for words in said {
        menu = menu.item(MenuItem::new(words).disabled(true));
    }
    menu
}

/// An entry that shows another folder in the same list.
fn goes(pane: crate::app::PaneId, words: String, key: String, to: &str) -> MenuItem {
    let to = to.to_owned();
    MenuItem::new(words)
        .key(key)
        .close_on_select(false)
        .on_select(move |app: &mut App| {
            pane_view::act_in(app, pane, |app| with(app, |main| main.step_to(&to)));
        })
}

fn folder(look: &Look, main: &Main, head: &Head, root: &str, at: &str) -> Menu {
    let pane = head.pane;
    let mut menu = Menu::new(step_key(main, root))
        .label("Folder contents")
        .placement(Placement::BottomStart)
        .min_width(NARROWEST)
        .max_width(WIDEST);
    if at != root {
        let parent = calls::parent(at);
        let name = match calls::name(parent) {
            "" => main.thread_project_name(),
            name => name.to_owned(),
        };
        let back = goes(
            pane,
            format!("Back to {name}"),
            "step-back".to_owned(),
            parent,
        );
        menu = menu.item(back.icon(&icons::ARROW_LEFT)).separator();
    }
    let said = |words: &str| MenuItem::new(words).key("step-said").aria_disabled(true);
    let entries = match main.contents(at) {
        Contents::Loading => return menu.item(said("Loading folder…")),
        Contents::Failed => {
            let words = "Retry loading folder".to_owned();
            return menu.item(goes(pane, words, "step-retry".to_owned(), at));
        }
        Contents::Entries([]) => return menu.item(said("This folder is empty.")),
        Contents::Entries(entries) => entries,
    };
    for entry in entries {
        menu = menu.item(line(look, head, entry));
    }
    menu
}

fn line(look: &Look, head: &Head, entry: &Entry) -> MenuItem {
    let pane = head.pane;
    let (name, key) = (calls::name(&entry.path), format!("step-to:{}", entry.path));
    if entry.folder {
        return goes(pane, name.to_owned(), key, &entry.path)
            .lead(icon(&icons::FOLDER, 14.0).color(look.muted))
            .badge("›");
    }
    let path = entry.path.clone();
    MenuItem::new(name)
        .key(key)
        .lead(file_sign(look, &entry.path))
        .selected(entry.path == head.file)
        .on_select(move |app: &mut App| {
            pane_view::act_in(app, pane, |app| {
                with(app, |main| {
                    main.close_file_head();
                    main.open_project_file(&path, None, false);
                });
            });
        })
}
