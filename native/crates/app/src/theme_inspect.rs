//! What a colour of the theme editor paints, and which colour paints what is pressed. The app
//! wears colours a few shades off for one frame and reads which of its elements took them, as the
//! web app's `themeInspector.ts` does with its CSS variables.

use std::collections::HashMap;

use rune::{Color, El, ElementInfo, Tx, el};
use talia_native_client::themes::{self, Colors, Mode};

use crate::app::App;
use crate::app::appearance::{GROUPS, SIMPLE, Uses};
use crate::look::bytes;

/// No theme paints with this: the outlines of the uses, and the value that shows which roles go
/// with one.
const OUTLINE: &str = "#ff00ff";

/// More outlines than a window has room to tell apart.
const OUTLINES: usize = 300;

/// What an element is painted with: its background, its edge and its words.
fn paint(element: &ElementInfo) -> [Option<Color>; 4] {
    [
        element.effective_fill,
        Some(element.fill),
        element.border_color,
        element.text_color,
    ]
}

/// Whether the element is part of the editor itself.
fn of_editor(elements: &[ElementInfo], element: &ElementInfo) -> bool {
    let mut one = Some(element);
    while let Some(held) = one {
        if held.key.as_deref().is_some_and(|key| {
            key == "theme-editor" || key == "theme-pick" || key.starts_with("theme-use-")
        }) {
            return true;
        }
        one = held.parent.and_then(|at| elements.get(at));
    }
    false
}

/// The role's colour `by` away in each channel, towards the middle, so that nobody sees it.
fn shifted(colors: &Colors, role: &str, by: [u8; 3]) -> String {
    let [r, g, b, a] = bytes(colors, role);
    let step = |v: u8, by: u8| if v > 127 { v - by } else { v + by };
    let (r, g, b) = (step(r, by[0]), step(g, by[1]), step(b, by[2]));
    format!("#{r:02x}{g:02x}{b:02x}{a:02x}")
}

/// The roles that paint what "{role}" paints: its family in the advanced list, and in the simple
/// one every role of the same colour.
fn family(colors: &Colors, mode: Mode, role: &str, advanced: bool) -> Vec<&'static str> {
    let changed = advanced.then(|| themes::changed(colors, mode, role, OUTLINE));
    let roles = themes::roles().iter().map(String::as_str);
    roles
        .filter(|one| {
            *one == role
                || match &changed {
                    Some(changed) => changed.get(one) != colors.get(one),
                    None => colors.get(one) == colors.get(role),
                }
        })
        .collect()
}

/// The colour on the screen and both sets of colours as they are.
fn worn(app: &App, screen: Mode) -> Option<(Mode, [Colors; 2], bool)> {
    let editor = app.theme_editor.as_ref()?;
    Some((editor.mode(screen), editor.colors.clone(), editor.advanced))
}

/// "Show {role} usage" and "Hide {role} usage".
pub(crate) fn toggle(
    app: &mut App,
    tx: &mut Tx,
    screen: Mode,
    role: &'static str,
    name: &'static str,
) {
    let Some(editor) = app.theme_editor.as_mut() else {
        return;
    };
    let shown = editor.uses.take().is_some_and(|uses| uses.role == role);
    if !shown {
        count(tx, screen, role, name);
    }
}

/// Outlines what the role paints: what differs between this frame and one that wears it shifted.
fn count(tx: &mut Tx, screen: Mode, role: &'static str, name: &'static str) {
    tx.read_elements(move |app: &mut App, before, tx| {
        let Some((mode, colors, advanced)) = worn(app, screen) else {
            return;
        };
        let held = before.iter();
        let before: HashMap<String, _> = held.map(|one| (one.path.clone(), paint(one))).collect();
        let mut probe = colors.clone();
        let at = usize::from(mode == Mode::Dark);
        for other in family(&colors[at], mode, role, advanced) {
            let value = shifted(&colors[at], other, [12, 12, 12]);
            probe[at].set(other, value);
        }
        app.theme_editor_probe(Some(probe));
        tx.read_elements(move |app: &mut App, after, _| {
            let rects = after
                .iter()
                .filter(|one| {
                    before
                        .get(&one.path)
                        .is_some_and(|held| *held != paint(one))
                })
                .filter(|one| !of_editor(after, one))
                .map(|one| one.visible)
                .filter(|rect| rect[2] > 0.0 && rect[3] > 0.0)
                .collect();
            app.theme_editor_probe(None);
            if let Some(editor) = app.theme_editor.as_mut() {
                editor.uses = Some(Uses { role, name, rects });
            }
        });
    });
}

/// The field of the editor that holds `role`: the simple one if it has it, else the one of its
/// family in the advanced list.
fn field(
    colors: &Colors,
    mode: Mode,
    role: &str,
    advanced: bool,
) -> Option<(&'static str, &'static str, bool)> {
    if !advanced && let Some((role, name)) = SIMPLE.iter().find(|one| one.0 == role) {
        return Some((role, name, false));
    }
    let listed = || GROUPS.iter().flat_map(|(_, roles)| roles.iter());
    let with = |head: &str| {
        family(colors, mode, head, true)
            .iter()
            .any(|one| *one == role)
    };
    let found = listed().find(|one| one.0 == role);
    let found = found.or_else(|| listed().find(|one| with(one.0)))?;
    Some((found.0, found.1, true))
}

/// A press while picking: the innermost colour under it opens its field and shows its uses.
pub(crate) fn pick(app: &mut App, tx: &mut Tx, screen: Mode) {
    let Some(point) = tx.press_point() else {
        return;
    };
    let (x, y) = (point.window_x, point.window_y);
    let Some(editor) = app.theme_editor.as_mut() else {
        return;
    };
    editor.picking = false;
    editor.uses = None;
    tx.read_elements(move |app: &mut App, _, tx| {
        let Some((mode, colors, _)) = worn(app, screen) else {
            return;
        };
        let at = usize::from(mode == Mode::Dark);
        let mut probe = colors.clone();
        // Each role its own few shades, so that two of the same colour are told apart.
        let mut marks: Vec<(&'static str, Color)> = Vec::new();
        for (index, role) in (0_u8..).zip(themes::roles()) {
            let by = [index % 5 * 3, index / 5 % 5 * 3, index / 25 * 3];
            probe[at].set(role, shifted(&colors[at], role, by));
            let [r, g, b, _] = bytes(&probe[at], role);
            marks.push((role, Color::srgba_u8(r, g, b, 255)));
        }
        app.theme_editor_probe(Some(probe));
        tx.read_elements(move |app: &mut App, after, tx| {
            app.theme_editor_probe(None);
            let under = after.iter().rev().filter(|one| {
                let [left, top, width, height] = one.visible;
                x >= left && x < left + width && y >= top && y < top + height
            });
            let found = under
                .filter(|one| !of_editor(after, one))
                .flat_map(paint)
                .flatten()
                .filter(|color| color.a > 0.0)
                .find_map(|color| {
                    let same = |mark: &Color| {
                        let apart = (mark.r - color.r).abs()
                            + (mark.g - color.g).abs()
                            + (mark.b - color.b).abs();
                        apart < 0.000_5
                    };
                    marks.iter().find(|one| same(&one.1)).map(|one| one.0)
                });
            eprintln!("DBG point {x} {y} found {found:?}");
            for (role, mark) in marks.iter().filter(|one| one.0.starts_with("sidebar")) {
                eprintln!("DBG mark {role} {mark:?}");
            }
            for one in after.iter() {
                let [l, t, w, h] = one.visible;
                if x >= l && x < l + w && y >= t && y < t + h {
                    eprintln!("DBG after {} eff={:?}", one.path, one.effective_fill);
                }
            }
            let advanced = app.theme_editor.as_ref().is_some_and(|one| one.advanced);
            let found = found.and_then(|role| field(&colors[at], mode, role, advanced));
            match found {
                Some((role, name, advanced_field)) => {
                    app.theme_editor_show(name, advanced_field);
                    count(tx, screen, role, name);
                }
                // Nothing of a theme there; the next press is asked.
                None => {
                    if let Some(editor) = app.theme_editor.as_mut() {
                        editor.picking = true;
                    }
                }
            }
        });
    });
}

/// The outlines of the uses, over the app.
pub(crate) fn outlines(app: &App) -> Vec<El> {
    let Some(uses) = app.theme_editor.as_ref().and_then(|one| one.uses.as_ref()) else {
        return Vec::new();
    };
    let edge = Color::srgba_u8(255, 0, 255, 255);
    let rects = uses.rects.iter().take(OUTLINES).enumerate();
    rects
        .map(|(at, [left, top, width, height])| {
            el().key(format!("theme-use-{at}"))
                .pin(Some(*left), Some(*top), None, None)
                .size(*width, *height)
                .radius(4.0)
                .border(1.5, edge)
        })
        .collect()
}
