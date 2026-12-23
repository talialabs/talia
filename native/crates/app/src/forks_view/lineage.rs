//! "Lineage" in the card: the thread's relatives, each a way there, the button that merges a fork
//! back, and "Disconnect agent session".

use rune::{Color, El, Shadow, col, el, icon, row, text};
use talia_native_client::forks::lineage::Relation;

use crate::app::forks::{Line, Merge, Section};
use crate::app::{App, Main};
use crate::icons;
use crate::look::{Look, SMALL_MEDIUM, TINY};

/// The section, which a thread with no relatives does not have.
pub fn section(look: &Look, main: &Main) -> Option<El> {
    let section = main.lineage()?;
    let column = col()
        .key("lineage")
        .role("group")
        .label("Lineage")
        .gap(4.0)
        .child(head(look, &section));
    Some(column.children((!section.folded).then(|| body(look, &section))))
}

fn head(look: &Look, section: &Section) -> El {
    let count = section.folded.then(|| section.lines.len().to_string());
    let heading = row()
        .key("lineage-heading")
        .role("button")
        .focusable(true)
        .label("Lineage")
        .expanded(!section.folded)
        .h(28.0)
        .grow(1.0)
        .pl(12.0)
        .pr(8.0)
        .items_center()
        .radius(7.0)
        .hover_fill(look.hover)
        .on_press(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.fold_lineage();
            }
        })
        .child(
            text("Lineage")
                .font(SMALL_MEDIUM)
                .color(look.muted)
                .grow(1.0),
        )
        .children(count.map(|count| text(count).font(TINY).color(look.muted)));
    let actions = section.actions.map(|(open, _)| {
        el().key("lineage-actions")
            .role("button")
            .focusable(true)
            .label("Lineage actions")
            .expanded(open)
            .size(28.0, 28.0)
            .radius(7.0)
            .center()
            .hover_fill(look.hover)
            .on_press(|app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.lineage_actions();
                }
            })
            .child(icon(&icons::DOTS, 14.0).color(look.muted))
    });
    row().child(heading).children(actions)
}

fn body(look: &Look, section: &Section) -> El {
    let dark = look.kit.dark;
    let alpha = if dark { 0.24 } else { 0.06 };
    let menu = section
        .actions
        .filter(|(open, _)| *open)
        .map(|(_, busy)| disconnect(look, busy));
    let lines = section.lines.iter().take(section.shown).map(|line| {
        let merge = { section.merge.as_ref() }.filter(|merge| merge.into == line.thread);
        relative(look, line, merge)
    });
    let paged = section.lines.len() > section.shown || section.shown > 5;
    col()
        .padding(2.0)
        .radius(10.0)
        .fill(look.raised)
        .box_shadow(Shadow {
            y: 1.0,
            blur: 2.0,
            color: Color::BLACK.alpha(alpha),
            ..Shadow::default()
        })
        .children(menu)
        .children(lines)
        .children(paged.then(|| more(look, section)))
}

fn relative(look: &Look, line: &Line, merge: Option<&Merge>) -> El {
    let thread = line.thread.clone();
    // The menu and other relatives come and go before it.
    let key = format!("kin-{}", line.thread);
    let claude = { line.agent.as_ref() }.is_some_and(|(provider, ..)| provider == "claudeAgent");
    let sign = match (&line.agent, line.relation) {
        (Some(_), _) if claude => icon(&icons::CLAUDE, 14.0).color(look.claude),
        (Some(_), _) => icon(&icons::AGENT, 14.0).color(look.muted),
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

fn disconnect(look: &Look, busy: bool) -> El {
    let entry = row()
        .key("disconnect-session")
        .role("button")
        .focusable(true)
        .label("Disconnect agent session")
        .h(28.0)
        .pl(10.0)
        .pr(8.0)
        .gap(10.0)
        .items_center()
        .radius(7.0)
        .child(icon(&icons::UNPLUG, 14.0).color(look.muted))
        .child(
            text("Disconnect agent session")
                .font(SMALL_MEDIUM)
                .color(look.title)
                .truncate(),
        );
    if busy {
        return entry.aria_disabled(true).opacity(0.45);
    }
    entry.hover_fill(look.hover).on_press(|app: &mut App| {
        if let Some(main) = app.main_mut() {
            main.disconnect_session();
        }
    })
}

fn more(look: &Look, section: &Section) -> El {
    let hidden = section.lines.len() - section.shown;
    let (words, sign) = if hidden == 0 {
        ("Show less".to_owned(), &icons::CHEVRON_DOWN)
    } else {
        (
            format!("Show {} more", hidden.min(12)),
            &icons::CHEVRON_DOWN,
        )
    };
    row()
        .key("lineage-more")
        .role("button")
        .focusable(true)
        .label(words.clone())
        .h(28.0)
        .pl(10.0)
        .gap(10.0)
        .items_center()
        .radius(7.0)
        .hover_fill(look.hover)
        .on_press(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.more_lineage();
            }
        })
        .child(icon(sign, 14.0).color(look.muted))
        .child(text(words).font(TINY).color(look.muted))
}
