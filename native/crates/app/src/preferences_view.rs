//! The general, chat and diff settings, for whom they hold, and finding one: what is drawn.

use rune::{El, col};

use crate::app::{App, Main};
use crate::look::Look;

pub(crate) fn chat(_look: &Look, _app: &App, _main: &Main, _layer: &mut Vec<El>) -> El {
    col()
}

pub(crate) fn diffs(_look: &Look, _app: &App, _main: &Main, _layer: &mut Vec<El>) -> El {
    col()
}
