//! What the list by project folders draws (`SidebarProjectFolderHeader`, the folder rows of
//! `SidebarThreadRow`): the folders' headings, their threads' rows, "Show more", and a folder's
//! menu. What a press does is in `app/folders.rs`.

use std::sync::Arc;

use rune::{El, Key, KeyEvent, PayloadHover, PointerPress, Tx, col, el, icon, row, text};
use rune_kit::{Menu, MenuItem};
use talia_native_client::folders::Dot;
use talia_native_client::glance::Shown;
use talia_native_client::row_layout::Layout;
use talia_native_client::shell::Section;
use talia_native_client::time::Millis;
use talia_native_parts::button::{IconButton, Square, Variant};
use talia_native_parts::fold;
use talia_native_parts::list::{self, Pointed};

use crate::app::drag::DISTANCE;
use crate::app::folders::{Folder, Tree};
use crate::app::glance::Marks;
use crate::app::one_list::Listed;
use crate::app::thread_groups::Entry;
use crate::app::{App, Main};
use crate::look::{BODY, Look, SMALL_MEDIUM, TINY, TITLE};
use crate::project_setup_view::icon as project_icon;
use crate::sidebar::{self, ThreadDrag};
use crate::{glance_view, icons, short_list, title_light};

/// A folder's heading with the room above it.
pub(crate) const HEADING: f32 = 40.0;
/// A row of one line, and of two, with the room under it.
pub(crate) const ROW: f32 = 37.0;
pub(crate) const TWO: f32 = 54.0;
/// The short row of a thread under a group's heading.
pub(crate) const OUTLINE: f32 = 55.0;
/// "Show more" and "Show less".
pub(crate) const MORE: f32 = 23.0;

/// A folder that is being put somewhere else.
struct FolderDrag {
    key: String,
    pinned: bool,
    archived: bool,
}

/// The list the folders make of `all`: its rows in the order they are drawn, and the lines. The
/// pinned ones stand above, with their groups' headings.
pub(crate) fn lines(
    app: &App,
    main: &Main,
    all: &[Listed],
    tree: Tree,
) -> (Arc<[Listed]>, Arc<[Entry]>) {
    let pinned: Vec<Listed> = { tree.pinned.iter() }
        .filter_map(|&at| all.get(at).cloned())
        .collect();
    let mut lines: Vec<Entry> =
        match app.group_lines(main, &pinned, talia_native_client::shell::Section::Active) {
            Some(lines) => lines.to_vec(),
            None => (0..pinned.len()).map(Entry::Row).collect(),
        };
    let mut rows = pinned;
    for folder in tree.folders {
        let more = folder.open && folder.hidden > 0 || folder.can_show_less;
        let folder = Arc::new(folder);
        lines.push(Entry::Folder(Arc::clone(&folder)));
        for &at in &folder.rows {
            if let Some(it) = all.get(at) {
                lines.push(Entry::Folded(rows.len()));
                rows.push(it.clone());
            }
        }
        if more {
            lines.push(Entry::More(folder));
        }
    }
    (rows.into(), lines.into())
}

/// How high a line is.
pub(crate) fn height(entry: &Entry, two: bool) -> Option<f32> {
    match entry {
        Entry::Folder(_) => Some(HEADING),
        Entry::Folded(_) => Some(if two { TWO } else { ROW }),
        Entry::More(_) => Some(MORE),
        Entry::Head(_) | Entry::Row(_) => None,
    }
}

/// The folder's name and picture, how much is in it, and the button for a new thread.
pub(crate) fn heading(app: &App, folder: &Arc<Folder>, dark: bool) -> El {
    let look = &app.look(dark);
    let key = &folder.key;
    let name = &folder.name;
    let said = match folder.dot {
        Some(dot) => format!("{name}, {}", dot.words()),
        None => name.clone(),
    };
    let count = (!folder.open && folder.hidden > 0).then(|| folder.hidden);
    let dot = folder.dot.map(|dot| {
        let color = match dot {
            Dot::Attention => look.waiting,
            Dot::Failed => look.failed,
            Dot::Working => look.working,
            Dot::Unread => look.done,
        };
        el().key("folder-dot")
            .size(6.0, 6.0)
            .radius(3.0)
            .fill(color)
    });
    let picture = project_icon::on(app, look, &folder.server, &folder.project, 16.0);
    let toggled = Arc::clone(folder);
    let menu = key.clone();
    let turned = Arc::clone(folder);
    let line = row()
        .key("folder")
        .w_full()
        .h(32.0)
        .px(8.0)
        .gap(10.0)
        .items_center()
        .radius(8.0)
        .role("button")
        .focusable(true)
        .press_on_return()
        .label(said)
        .expanded(folder.open)
        // The line's, so that the count makes way also while the pointer is on the button.
        .group_fill(look.hover)
        .on_press(move |app: &mut App, tx: &mut Tx| {
            if sidebar::line_counts(app, tx) {
                app.turn_folder(&toggled, !toggled.open);
            }
        })
        .on_secondary_press(move |app: &mut App, at: PointerPress, _: &mut Tx| {
            app.open_folder_menu(&menu, at);
        })
        .on_key(move |app: &mut App, event: &KeyEvent, _: &mut Tx| {
            // Right opens a closed folder, Left closes an open one (`sidebarTree.ts`).
            let mods = event.mods;
            let plain = !(mods.alt || mods.ctrl || mods.cmd || mods.logo || mods.shift);
            match event.key {
                Key::Right if plain => app.turn_folder(&turned, true),
                Key::Left if plain => app.turn_folder(&turned, false),
                _ => false,
            }
        })
        .child(picture)
        .child(
            text(name.clone())
                .font(SMALL_MEDIUM)
                .color(look.text.alpha(0.9))
                .truncate()
                .grow(1.0)
                .min_w(0.0),
        )
        .children(folder.pinned.then(|| {
            el().key("folder-pinned")
                .role("img")
                .label("Pinned")
                .child(icon(&icons::PIN, 12.0).color(look.faint))
        }))
        .children(dot)
        .children(count.map(|count| {
            list::under(
                text(count.to_string())
                    .key("folder-count")
                    .font(TINY)
                    .color(look.faint),
            )
        }))
        .child(fold::chevron(
            &icons::CHEVRON,
            12.0,
            look.faint,
            folder.open,
        ));
    let new = {
        let folder = Arc::clone(folder);
        IconButton::new(&icons::PLUS, format!("New thread in {name}"))
            .size(Square::Xs)
            .variant(Variant::GhostMuted)
            .build(look.paint())
            .key("folder-new")
            .press_on_return()
            .on_press(move |app: &mut App, tx: &mut Tx| {
                if sidebar::line_counts(app, tx) {
                    app.new_in_folder(&folder, tx);
                }
            })
    };
    // Over the count, left of the chevron.
    let over = row()
        .absolute(0.0, 0.0)
        .w_full()
        .h(32.0)
        .pr(24.0)
        .items_center()
        .justify_end()
        .child(list::over(new));
    let moves = app.main().is_some_and(|main| app.folders_move(main));
    let line = if moves { movable(line, folder) } else { line };
    let line = if folder.lifted {
        line.opacity(0.5)
    } else if folder.over {
        line.fill(look.hover).border(1.0, look.link)
    } else {
        line
    };
    let place = el().w_full().h(32.0).hover_group().child(line).child(over);
    col()
        .key(format!("folder:{key}"))
        .h(HEADING)
        .pt(HEADING - 32.0)
        .child(takes(place, folder))
}

/// The heading can be taken to another place among its like.
fn movable(line: El, folder: &Arc<Folder>) -> El {
    let carried = FolderDrag {
        key: folder.key.clone(),
        pinned: folder.pinned,
        archived: folder.archived,
    };
    let key = folder.key.clone();
    line.drag_payload(carried)
        .drag_threshold(DISTANCE)
        .click_slop(DISTANCE)
        .on_payload_drag_start(move |app: &mut App, _, _: &mut Tx| app.lift_folder(&key))
        .on_payload_drag_end(|app: &mut App, _, _: &mut Tx| app.end_folder_drag())
}

/// A folder takes another of its section, which goes to its place, and a thread of its server,
/// which the dialog then moves to its project.
fn takes(place: El, folder: &Arc<Folder>) -> El {
    let hovered = Arc::clone(folder);
    let onto = Arc::clone(folder);
    let into = Arc::clone(folder);
    place
        .on_payload_hover(move |app: &mut App, hover: &PayloadHover, _: &mut Tx| {
            if hover.left() {
                app.folder_over(None);
            } else if would_take(app, &hovered, hover) {
                app.folder_over(Some(&hovered.key));
            }
        })
        .on_payload_drop_as(move |app: &mut App, dragged: &FolderDrag, _, _: &mut Tx| {
            app.end_folder_drag();
            if same_section(dragged, &onto) {
                app.drop_folder(&dragged.key, &onto.key);
            }
        })
        .on_payload_drop_as(move |app: &mut App, row: &ThreadDrag, _, _: &mut Tx| {
            app.end_folder_drag();
            app.end_drag();
            if row.heading.is_none() {
                app.move_to_folder(&row.server, &row.thread, &into);
            }
        })
}

fn same_section(dragged: &FolderDrag, target: &Folder) -> bool {
    dragged.key != target.key
        && dragged.archived == target.archived
        && (dragged.archived || dragged.pinned == target.pinned)
}

/// Whether what is dragged over the folder can be let go here.
fn would_take(app: &App, folder: &Folder, hover: &PayloadHover) -> bool {
    if let Some(dragged) = hover.downcast_ref::<FolderDrag>() {
        return same_section(dragged, folder);
    }
    hover.downcast_ref::<ThreadDrag>().is_some_and(|row| {
        row.heading.is_none()
            && app
                .folder_target(&row.server, &row.thread, folder)
                .is_some()
    })
}

/// "Show N more" or "Show less" under a folder.
pub(crate) fn more(look: &Look, folder: &Arc<Folder>) -> El {
    let words = if folder.open && folder.hidden > 0 {
        format!("Show {} more", folder.hidden)
    } else {
        "Show less".to_owned()
    };
    let key = folder.key.clone();
    col().key(format!("more:{}", folder.key)).h(MORE).child(
        row()
            .key("folder-more")
            .mx(2.0)
            .h(22.0)
            .px(8.0)
            .items_center()
            .radius(8.0)
            .role("button")
            .focusable(true)
            .press_on_return()
            .label(words.clone())
            .hover_fill(look.hover)
            .on_press(move |app: &mut App, tx: &mut Tx| {
                if sidebar::line_counts(app, tx) {
                    app.toggle_folder_all(&key);
                }
            })
            .child(text(words).font(TINY).color(look.faint)),
    )
}

/// What a folder's row shows besides its title.
pub(crate) struct Folded<'a> {
    pub when: &'a str,
    pub marks: &'a Marks,
    pub now: Millis,
    /// The field, while the thread is being renamed.
    pub title: Option<El>,
    pub snoozable: bool,
    /// The buttons stay without the pointer.
    pub held: bool,
    /// It is on the pointer, and has none.
    pub carried: bool,
    /// With two lines, what stands beside the title and on the line under it.
    pub second: Option<(Vec<El>, Vec<El>)>,
    /// The project's icon, on the row of a thread under a group's heading (`outline`): no folder
    /// names the project there, and the corner has the status's sign alone.
    pub icon: Option<El>,
    pub layout: &'a Layout,
}

/// The corner of a row under a group: the status's sign without its word, and no time; for one
/// that is asleep, when it wakes.
fn outline_corner(look: &Look, section: Section, shown: Shown, when: &str) -> El {
    if when == sidebar::DELETING {
        return text(when).font(TINY).color(look.faint);
    }
    if section == Section::Snoozed {
        return row()
            .gap(4.0)
            .items_center()
            .child(icon(&icons::ALARM, 12.0).color(look.working))
            .child(text(when).font(TINY).color(look.working));
    }
    match shown.mark {
        Some(mark) => el()
            .key("mark")
            .role("img")
            .label(mark.said())
            .child(glance_view::sign_of(look, mark)),
        None => el(),
    }
}

/// A thread's row in a folder: the title, lined up with the folder's name, and how it is doing;
/// with two lines, what a card has under them. Under a group's heading it has its project's icon
/// before the title and its two lines start at the icon.
pub(crate) fn thread(look: &Look, it: sidebar::Row, line: Folded) -> El {
    let Folded {
        when,
        marks,
        now,
        title,
        snoozable,
        held,
        carried,
        second,
        icon: project,
        layout,
    } = line;
    let outline = project.is_some();
    let sidebar::Row {
        thread,
        server,
        shown,
        chosen,
        hint,
        draft,
        swept,
        lit,
        ..
    } = it;
    let whole = chosen || carried || title.is_some();
    let (font, ink) = if chosen {
        (TITLE, look.title)
    } else if shown.recedes && thread.section == Section::Settled {
        (BODY, look.muted)
    } else if shown.recedes {
        (BODY, look.title.alpha(0.75))
    } else {
        (BODY, look.title)
    };
    let corner = if thread.pending {
        sidebar::waits_to_sync(look)
    } else if outline {
        outline_corner(look, thread.section, shown, when)
    } else {
        glance_view::corner(look, shown, when, now)
    };
    let corner = match hint {
        _ if swept.is_some() => short_list::verb_badge(look, swept),
        Some(keys) => sidebar::jump_hint(look, corner, keys),
        None => corner,
    };
    // One that rests is taken back, one that does not is put away.
    // (A folder has no rows of those that rest: they are below the folders.)
    let actions = sidebar::slim_action(look, server, thread)
        .filter(|_| outline)
        .or_else(|| sidebar::actions(look, &it, snoozable));
    // A title that is being written keeps its whole line.
    let offered = when != sidebar::DELETING && !carried && title.is_none();
    let actions = actions.filter(|_| offered);
    let one = second.is_none();
    let (beside, under) = second.unwrap_or_default();
    // One line has the terminals, the issues and the pull request, those the layout does not hide.
    let beside = if one {
        let signs = glance_view::marks(look, (server, &thread.id), marks, 0);
        signs.shown(layout).collect()
    } else {
        beside
    };
    // Keyed: a card of the same thread, outside the folders, has other things in the same places.
    let lead = match project {
        // Dim, as on the other rows of those that are done.
        Some(icon) if thread.section == Section::Settled => {
            el().w(16.0).child(sidebar::dimmed(look, icon))
        }
        Some(icon) => el().w(16.0).child(icon),
        // Past the folder's picture.
        None => el().w(16.0),
    };
    let pointed = if held {
        Pointed::Always
    } else if hint.is_some() || swept.is_some() {
        Pointed::Never
    } else {
        Pointed::Pointer
    };
    let top = row()
        .h(if outline { 24.0 } else { 20.0 })
        .gap(10.0)
        .items_center()
        .child(lead)
        .children(draft.then(|| sidebar::unsent(look)))
        .child(match title {
            Some(field) => field,
            None if lit => sidebar::retitled(look, thread, font).grow(1.0),
            None => list::at_once(text(thread.title.as_str()).font(font).color(ink))
                .key(title_light::TITLED)
                .group_color(look.title)
                .truncate()
                .grow(1.0)
                .min_w(0.0),
        })
        .children(beside)
        .children(
            thread
                .pinned
                .then(|| sidebar::unpin(look, server, &thread.id)),
        );
    // Keyed: what comes and goes before it would else move its buttons.
    let ends = |end: El| {
        let place = row().key("corner").min_w(32.0).h(20.0);
        place.items_center().justify_end().child(end)
    };
    // Under a group's heading the corner has no age, only when one that sleeps wakes.
    let aged = if outline {
        thread.section == Section::Snoozed
    } else {
        shown.mark.is_none()
    };
    let when = if aged { when } else { "" };
    let said = sidebar::said_at_end(thread, when, actions.is_some());
    let top = match actions {
        Some(actions) => {
            let buttons = top.clone().child(ends(actions));
            list::either(top.child(ends(corner)), buttons, pointed)
        }
        None => list::alone(top.child(ends(corner))),
    };
    let top = top.key("folded");
    let height = match (outline, one) {
        (true, _) => OUTLINE,
        (false, true) => ROW,
        (false, false) => TWO,
    };
    let lines = col()
        .child(top)
        // In the title's column; under a group's heading from the icon on.
        .children((!one).then(|| {
            let line = row().gap(6.0).items_center();
            let line = if outline {
                line.h(20.0)
            } else {
                line.mt(2.0).h(16.0).child(el().w(20.0))
            };
            line.children(under)
        }));
    let body = col()
        .h(height - 1.0)
        .pl(if outline { 12.0 } else { 10.0 })
        .pr(10.0)
        .justify_center()
        .child(sidebar::at_work(lines, whole, shown));
    sidebar::surface(look, body, it, said)
}

/// The open menu of a folder, over the window.
pub(crate) fn menus(app: &App, main: &Main, dark: bool, layer: &mut Vec<El>) {
    let Some((folder, at)) = app.folder_menu(main) else {
        return;
    };
    let look = app.look(dark);
    let folder = Arc::new(folder);
    let name = &folder.name;
    let mut menu = Menu::new("folder-menu")
        .label(format!("Actions for {name}"))
        .at(at.x, at.y)
        .open(true)
        .on_close(|app: &mut App| app.close_folder_menu());
    let entry = |id: &str, label: &str, act: fn(&mut App, &Folder, &mut Tx)| {
        let folder = Arc::clone(&folder);
        MenuItem::new(label.to_owned())
            .key(format!("folder-{id}"))
            .on_select_tx(move |app: &mut App, tx: &mut Tx| {
                app.close_folder_menu();
                act(app, &folder, tx);
            })
    };
    menu = menu
        .item(entry("new", "New thread", |app, folder, tx| {
            app.new_in_folder(folder, tx);
        }))
        .item(entry("copy", "Copy path", |app, folder, tx| {
            tx.copy(folder.root.clone());
            if let Some(main) = app.main_mut() {
                main.copied_reference("Path copied", &folder.root);
            }
        }));
    if app.can_pin_folder(&folder) {
        menu = menu.item(if folder.pinned {
            entry("unpin", "Unpin project", |app, folder, _| {
                app.pin_folder(folder, false);
            })
        } else {
            entry("pin", "Pin project", |app, folder, _| {
                app.pin_folder(folder, true);
            })
        });
    }
    menu = menu.item(entry("settings", "Project settings", |app, folder, _| {
        app.open_project_page_on(&folder.server, &folder.project);
    }));
    menu.build_overlay(&look.kit, layer);
}
