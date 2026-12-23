//! Setting up a project: icon, defaults, checkouts, repositories, worktree layout: what is drawn.

use rune::{El, col};

use crate::app::{App, Main};
use crate::first_run_view;
use crate::look::Look;

pub(crate) fn page(look: &Look, app: &App, _main: &Main, _layer: &mut Vec<El>) -> El {
    col().child(first_run_view::import_entry(app, look))
}
