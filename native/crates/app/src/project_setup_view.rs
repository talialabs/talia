//! Setting up a project: icon, defaults, checkouts, repositories, worktree layout: what is drawn.

use rune::{El, col};

use crate::app::{App, Main};
use crate::look::Look;

pub(crate) fn page(_look: &Look, _app: &App, _main: &Main, _layer: &mut Vec<El>) -> El {
    col()
}
