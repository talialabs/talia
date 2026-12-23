//! What agents are given: MCP servers and saved secrets: what is drawn.

use rune::{El, col};

use crate::app::{App, Main};
use crate::look::Look;

pub(crate) fn tools(_look: &Look, _app: &App, _main: &Main, _layer: &mut Vec<El>) -> El {
    col()
}

pub(crate) fn secrets(_look: &Look, _app: &App, _main: &Main, _layer: &mut Vec<El>) -> El {
    col()
}
