//! Every default key, keys that were changed, and switching between recent threads: what is drawn.

use rune::{El, col};

use crate::app::{App, Main};
use crate::look::Look;

pub(crate) fn page(_look: &Look, _app: &App, _main: &Main, _layer: &mut Vec<El>) -> El {
    col()
}
