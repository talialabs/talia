//! Cleaning up and finding faults: worktrees, logs, background activity, processes, traces: what is drawn.

use rune::{El, col};

use crate::app::{App, Main};
use crate::look::Look;

pub(crate) fn worktrees(_look: &Look, _app: &App, _main: &Main, _layer: &mut Vec<El>) -> El {
    col()
}

pub(crate) fn maintenance(_look: &Look, _app: &App, _main: &Main, _layer: &mut Vec<El>) -> El {
    col()
}

pub(crate) fn diagnostics(_look: &Look, _app: &App, _main: &Main, _layer: &mut Vec<El>) -> El {
    col()
}
