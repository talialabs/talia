//! Pictures of what a message takes along without it being copied into its words.

use rune::PointerPress;

use crate::app::{App, Main};
use crate::terminal_scenes;

/// Output of the shell is selected: the lines of the test run.
fn selected(app: &mut App, dark: bool) -> Option<&mut Main> {
    terminal_scenes::terminal(app, dark);
    let main = app.main_mut()?;
    // The size the panel has in these pictures: a later change of it takes the selection away.
    main.terminal_measured("term-1", 59, 46);
    main.terminal_press("term-1", (0, 6, false), 1, false);
    main.terminal_drag("term-1", (34, 9, true), 0);
    main.terminal_release("term-1", (34, 9, true));
    Some(main)
}

/// The menu of a terminal, over its selected output.
pub fn menu(app: &mut App, dark: bool) {
    if let Some(main) = selected(app, dark) {
        main.open_terminal_menu(
            "term-1",
            PointerPress {
                x: 1010.0,
                y: 230.0,
            },
        );
    }
}

/// That output as a chip in the message field.
pub fn chip(app: &mut App, dark: bool) {
    let Some(main) = selected(app, dark) else {
        return;
    };
    main.set_draft_words("Why does this one fail?");
    main.open_terminal_menu(
        "term-1",
        PointerPress {
            x: 1010.0,
            y: 230.0,
        },
    );
    let words = main.terminal_menu().and_then(|menu| menu.selected.clone());
    main.close_terminal_menu();
    if let Some(words) = words {
        main.add_terminal_context("term-1", &words);
    }
}
