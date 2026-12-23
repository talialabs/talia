//! The command palette, for pictures.

use std::sync::Arc;

use rune::TextEdit;
use talia_native_client::tabs::Direction;

use crate::app::App;
use crate::app::palette::Page;
use crate::find_scenes::{answered, file_by_project, lamp_matches};
use crate::scenes::{self, NOW};

/// The palette as it opens, or with `typed` in its field and the messages' answer in.
pub(crate) fn open(app: &mut App, dark: bool, typed: &str) {
    scenes::tools(app, dark);
    let Some(main) = app.main_mut() else { return };
    file_by_project(main);
    let mut shell = (*main.view.shell).clone();
    for row in &mut shell.threads {
        let row = Arc::make_mut(row);
        row.used.activity_at = Some(row.at);
        row.root = format!(
            "/home/keeper/code/{}",
            row.project.to_lowercase().replace(' ', "-")
        );
    }
    for project in &mut shell.projects {
        let project = Arc::make_mut(project);
        let folder = project.title.to_lowercase().replace(' ', "-");
        project.workspace_root = format!("/home/keeper/code/{folder}");
    }
    main.view.shell = Arc::new(shell);
    let view = main.view.clone();
    main.show_at_once(view);
    main.open_palette(NOW);
    if typed.is_empty() {
        return;
    }
    if let Some(input) = main.palette_input() {
        *input = TextEdit::new(typed);
    }
    main.palette_changed(NOW - 1_000);
    main.palette_tick(NOW);
    answered(main, lamp_matches());
}

/// One of the lists that open from the first page; the layout's with a second pane to go to.
pub(crate) fn list(app: &mut App, page: Page) {
    open(app, false, "");
    let Some(main) = app.main_mut() else { return };
    if page == Page::Layout {
        main.close_palette();
        main.new_pane(Direction::Right);
        main.open_palette(NOW);
    }
    main.palette_enter(page);
}
