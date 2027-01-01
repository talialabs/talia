//! The update of the app: its sign at the foot of the sidebar (`SidebarUpdatePill.tsx`), its words
//! and button on the About page, and the question before the restart.

use rune::{El, Tx};
use talia_native_client::updater::states::{Action, Status, Update};
use talia_native_parts::button::Variant;
use talia_native_parts::dialog::Question;

use crate::app::App;
use crate::keys;
use crate::release_view::notes;

/// Three buttons stand in one row.
const WIDE: f32 = 420.0;

fn words(app: &App, update: &Update) -> String {
    if let Some(stands) = app.updater.versions.stands() {
        let version = update.version().unwrap_or_default();
        return format!("Update {version} is ready. {}.", stands.words());
    }
    update.words()
}

/// What the About page says of the update, while there is something to say, and its button when that
/// does not look for one (`AboutVersionSection` in `SettingsPanels.tsx`).
pub fn about(app: &App, update: &Update) -> (Option<String>, Option<&'static str>) {
    let button = match (update.status, update.action()) {
        (Status::Downloading, _) => Some("Downloading…"),
        (_, Action::Download) => Some("Download"),
        (_, Action::Install) => Some("Install"),
        (_, Action::None) => None,
    };
    let says = button.is_some() || update.status == Status::Disabled || update.refused.is_some();
    (says.then(|| words(app, update)), button)
}

/// Asked before the app restarts into the new version. Nothing else installs one.
pub fn question(app: &App, dark: bool) -> Option<El> {
    let state = &app.updater;
    let update = state.update().filter(|_| state.asking())?;
    let look = &app.look(dark);
    let (here, elsewhere) = app.threads_running();
    let (title, said) = update.question(here, elsewhere);
    let preparing = state.preparing();
    let words = state.release().map_or("", |release| release.notes.trim());
    let when_done = (here > 0 && !preparing).then(|| {
        let waits = |app: &mut App, _: &mut Tx| app.update_when_done();
        keys::act("update-when-done", "When they are done", waits).variant(Variant::Secondary)
    });
    let restarts = if preparing {
        "Restarting…"
    } else {
        "Restart to update"
    };
    let restart = keys::act("update-restart", restarts, |app, _| app.restart_to_update());
    let later = |app: &mut App, _: &mut Tx| app.update_later();
    let no = ("update-later", "Later");
    let mut question = Question::new("update-question", "update-card", title, later, no)
        .wide(WIDE)
        // As on the web: "Install update" was pressed just now.
        .begins_at_act()
        .words(said)
        .body((!words.is_empty()).then(|| notes(look, words)));
    if let Some(when_done) = when_done {
        question = question.act(when_done);
    }
    Some(question.act(restart.busy(preparing)).build(look.paint()))
}
