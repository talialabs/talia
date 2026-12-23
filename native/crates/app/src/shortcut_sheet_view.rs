//! The sheet of every shortcut (`layout.shortcutSheet`, `LayoutShortcutSheet`): the layout's keys
//! first, then every other command that has one.

use rune::{Color, El, ScrollSpec, col, row, text};
use talia_native_client::shortcuts;
use talia_native_client::shortcuts::sheet::{self, Chord, Group};

use crate::app::shortcuts::WAITING;
use crate::app::{App, Main};
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY};

/// The width of a column of the grid.
const COLUMN: f32 = 220.0;

pub(crate) fn dialog(look: &Look, main: &Main, window: (f32, f32)) -> Option<El> {
    if !main.shows_shortcut_sheet() {
        return None;
    }
    let mac = cfg!(target_os = "macos");
    let rules = shortcuts::rules(&main.server_config().value()["keybindings"]);
    let shown = sheet::sheet(&rules, mac, WAITING);
    let head = row()
        .gap(16.0)
        .items_center()
        .child(
            col()
                .grow(1.0)
                .gap(4.0)
                .child(
                    text("Keyboard shortcuts")
                        .font(SMALL_MEDIUM)
                        .color(look.text),
                )
                .children(shown.modifier.map(|keys| {
                    row()
                        .gap(5.0)
                        .items_center()
                        .child(text("Layout Mod is").font(TINY).color(look.text))
                        .child(cap(look, keys))
                })),
        )
        .child(
            row()
                .gap(5.0)
                .items_center()
                .child(text("Press").font(TINY).color(look.muted))
                .child(cap(look, "Esc".to_owned()))
                .child(text("to close").font(TINY).color(look.muted)),
        );
    let note = (!mac).then(|| {
        text("Off macOS, Ctrl takes the place of ⌘ and Alt+Shift moves focus.")
            .font(TINY)
            .color(look.muted)
            .wrap()
    });
    let body = col()
        .key("shortcut-sheet-body")
        .role("region")
        .label("Shortcuts")
        .max_h((window.1 - 130.0).max(120.0))
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .focusable(true)
        .gap(18.0)
        .child(grid(look, &shown.layout))
        .child(col().h(1.0).w_full().fill(look.line))
        .child(grid(look, &shown.others))
        .children(note);
    let panel = col()
        .key("shortcut-sheet")
        .role("dialog")
        .label("Keyboard shortcuts")
        .w(760.0)
        .max_w_full()
        .px(20.0)
        .py(20.0)
        .gap(18.0)
        .radius(14.0)
        .fill(look.raised)
        .border(1.0, look.line)
        .box_shadow(look.raised_shadow)
        .modal(true, |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.close_shortcut_sheet();
            }
        })
        .child(head)
        .child(body);
    Some(
        col()
            .key("shortcut-sheet-backdrop")
            .absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .items_center()
            .justify_center()
            .px(24.0)
            .fill(Color::BLACK.alpha(0.2))
            .hit()
            .child(panel),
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
