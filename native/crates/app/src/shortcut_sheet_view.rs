//! The sheet of every shortcut (`layout.shortcutSheet`, `LayoutShortcutSheet`): the layout's keys
//! first, then every other command that has one.

use rune::{El, ScrollFade, ScrollSpec, col, el, row, text};
use talia_native_client::shortcuts::sheet::{self, Chord, Group};
use talia_native_parts::dialog::Dialog;
use talia_native_parts::values::{DIALOG_FADE, DIALOG_PAD};

use crate::app::shortcuts::WAITING;
use crate::app::{App, Main};
use crate::icons;
use crate::look::{Look, SMALL, TINY};

/// Three columns.
const WIDE: f32 = 760.0;
/// The width of a column of the grid.
const COLUMN: f32 = 220.0;

pub(crate) fn dialog(look: &Look, main: &Main) -> Option<El> {
    if !main.shows_shortcut_sheet() {
        return None;
    }
    let mac = cfg!(target_os = "macos");
    let rules = main.rules();
    let shown = sheet::sheet(&rules, mac, WAITING);
    let modifier = shown.modifier.map(|keys| {
        row()
            .gap(5.0)
            .items_center()
            .child(text("Layout Mod is").font(TINY).color(look.text))
            .child(cap(look, keys))
    });
    let leave = row()
        .gap(5.0)
        .items_center()
        .child(text("Press").font(TINY).color(look.muted))
        .child(cap(look, "Esc".to_owned()))
        .child(text("to close").font(TINY).color(look.muted));
    let head = row()
        .flex_wrap()
        .gap(16.0)
        .items_center()
        .children(modifier)
        .child(el().grow(1.0))
        .child(leave);
    let note = (!mac).then(|| {
        text("Off macOS, Ctrl takes the place of ⌘ and Alt+Shift moves focus.")
            .font(TINY)
            .color(look.muted)
            .wrap()
    });
    // It has the keyboard, so that the arrows scroll it.
    let body = col()
        .key("shortcut-sheet-body")
        .role("region")
        .label("Shortcuts")
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .scroll_fade(ScrollFade::feather(DIALOG_FADE))
        .focusable(true)
        .child(
            col()
                .px(DIALOG_PAD)
                .pb(DIALOG_PAD)
                .gap(18.0)
                .child(head)
                .child(grid(look, &shown.layout))
                .child(col().h(1.0).w_full().fill(look.line))
                .child(grid(look, &shown.others))
                .children(note),
        );
    let close = |app: &mut App| {
        if let Some(main) = app.main_mut() {
            main.close_shortcut_sheet();
        }
    };
    Some(
        Dialog::new(
            "shortcut-sheet-backdrop",
            "shortcut-sheet",
            "Keyboard shortcuts",
            close,
        )
        .wide(WIDE)
        .plain(body, "shortcut-sheet-body")
        .cross("shortcut-sheet-close", &icons::CLOSE)
        .closes_outside(true)
        .build(look.paint()),
    )
}

fn grid(look: &Look, groups: &[Group]) -> El {
    let columns = groups.iter().map(|group| {
        let lines = group.lines.iter().map(|line| {
            col()
                .gap(3.0)
                .child(
                    text(line.label.as_str())
                        .font(SMALL)
                        .color(look.text)
                        .wrap(),
                )
                .child(
                    row()
                        .flex_wrap()
                        .gap(4.0)
                        .children(line.chords.iter().map(|chord| keys(look, chord))),
                )
        });
        col()
            .w(COLUMN)
            .gap(8.0)
            .child(text(group.label).font(TINY).color(look.muted))
            .children(lines)
    });
    row().flex_wrap().gap(20.0).items_start().children(columns)
}

/// One chord: its modifiers, then the keys.
fn keys(look: &Look, chord: &Chord) -> El {
    let parts = (!chord.modifiers.is_empty())
        .then_some(&chord.modifiers)
        .into_iter()
        .chain(&chord.keys);
    let words: Vec<&str> = parts.map(String::as_str).collect();
    cap(look, words.join(" "))
}

fn cap(look: &Look, words: String) -> El {
    row()
        .h(20.0)
        .min_w(20.0)
        .px(5.0)
        .radius(5.0)
        .center()
        .border(1.0, look.line)
        .fill(look.panel)
        .child(text(words).font(TINY).color(look.muted))
}
