//! A code block being written (`scenes.rs`), with the list of languages open.

use crate::app::App;
use crate::scenes::tools;

pub(crate) fn language(app: &mut App, dark: bool) {
    tools(app, dark);
    if let Some(main) = app.main_mut() {
        // A language near the top of the list, so that its tick is in the picture.
        let words =
            "Why does this never start?\n\n```c\nint main(void) {\n    signal_wait();\n}\n```";
        main.set_draft_words(words);
        let inside = main.draft.text.len() - "\n}\n```".len();
        main.draft.set_caret(inside);
        main.open_languages();
    }
}
