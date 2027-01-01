//! "Add profile" and the import of another browser's cookies: made-up data for their pictures. No
//! browser of this computer is looked at.

use std::rc::Rc;

use serde_json::json;
use talia_native_client::browser_import::wizard::{Check, Step};
use talia_native_client::browser_import::{Imported, Reason, Source, SourceId, SourceProfile};
use talia_native_client::browser_settings::ON_THIS_COMPUTER;

use crate::app::App;
use crate::app::browser_import::{Target, Wizard};
use crate::browser_settings_scenes;
use crate::scenes::Scene;
use crate::web_engine::scripted::Scripted;

fn source(id: SourceId, profiles: Result<&[(&str, Option<i64>)], Reason>) -> Source {
    let named = |(name, cookies): &(&str, Option<i64>)| SourceProfile {
        directory: (*name).to_owned(),
        name: (*name).to_owned(),
        cookies: *cookies,
    };
    Source {
        id,
        profiles: profiles.map(|all| all.iter().map(named).collect()),
    }
}

fn helium() -> Source {
    let profiles = [("Personal", Some(1234)), ("Work", Some(1)), ("Guest", None)];
    source(SourceId::Helium, Ok(&profiles))
}

/// The page, on a computer whose web engine runs tabs and whose server is here.
fn page(app: &mut App, dark: bool) {
    browser_settings_scenes::page(app, dark);
    if let Some(main) = app.main_mut() {
        main.keep_preference(ON_THIS_COMPUTER, json!(true));
        main.set_web_engine(Some(Rc::new(Scripted::default())), None);
        main.note_server_here(Some("/nowhere".into()));
    }
}

fn menu(app: &mut App, dark: bool) {
    page(app, dark);
    app.browser_import.adding = true;
    app.browser_import.found = Some(Ok(vec![
        source(SourceId::Chrome, Err(Reason::BrowserRunning)),
        helium(),
        source(SourceId::Firefox, Ok(&[("default-release", Some(12))])),
        source(SourceId::Safari, Err(Reason::NeedsFullDiskAccess)),
        source(SourceId::Brave, Err(Reason::NotInstalled)),
    ]));
}

fn forbidden(app: &mut App) {
    menu(app, false);
    let words = "Example Corp's policy does not allow importing browser cookies.";
    app.browser_import.found = Some(Err(words.to_owned()));
}

fn wizard(app: &mut App, dark: bool, source: Source, step: Step) {
    page(app, dark);
    if let Some(main) = app.main_mut() {
        main.new_profile();
    }
    let environment = ("env-here".to_owned(), "Desk".to_owned());
    let mut wizard = Wizard::new(source, environment, Target::New);
    wizard.step = step;
    app.browser_import.wizard = Some(wizard);
}

/// The profile that was chosen went away meanwhile.
fn problem(app: &mut App, dark: bool) {
    wizard(app, dark, helium(), Step::Configure);
    if let Some(wizard) = &mut app.browser_import.wizard {
        wizard.into = Target::Existing("gone".to_owned());
    }
}

fn done(imported: usize, skipped_hosts: &[&str]) -> Step {
    Step::Done {
        what: Imported {
            imported,
            skipped: skipped_hosts.len(),
            skipped_hosts: { skipped_hosts.iter() }
                .map(|host| (*host).to_owned())
                .collect(),
        },
        target: "Helium".to_owned(),
    }
}

fn access(app: &mut App, dark: bool, is_granted: bool) {
    let step = Step::FullDiskAccess {
        imports: false,
        checked: false,
    };
    let safari = source(SourceId::Safari, Err(Reason::NeedsFullDiskAccess));
    wizard(app, dark, safari, step);
    if let Some(wizard) = &mut app.browser_import.wizard {
        wizard.is_granted = is_granted;
    }
}

const SKIPPED: &[&str] = &["a.example", "b.example", "c.example", "d.example"];

pub(crate) const ALL: &[(&str, Scene)] = &[
    ("browser-import-menu", |app| menu(app, false)),
    ("browser-import-menu-dark", |app| menu(app, true)),
    ("browser-import-forbidden", forbidden),
    ("browser-import", |app| {
        wizard(app, false, helium(), Step::Configure);
    }),
    ("browser-import-dark", |app| {
        wizard(app, true, helium(), Step::Configure);
    }),
    ("browser-import-problem", |app| problem(app, false)),
    ("browser-import-problem-dark", |app| problem(app, true)),
    ("browser-import-quit", |app| {
        wizard(app, false, helium(), Step::Quit);
    }),
    ("browser-import-access", |app| access(app, false, false)),
    ("browser-import-access-dark", |app| access(app, true, true)),
    ("browser-import-checking", |app| {
        wizard(app, false, helium(), Step::Checking(Check::Browser));
    }),
    ("browser-import-importing", |app| {
        wizard(app, false, helium(), Step::Importing);
    }),
    ("browser-import-done", |app| {
        wizard(app, false, helium(), done(1230, SKIPPED));
    }),
    ("browser-import-done-dark", |app| {
        wizard(app, true, helium(), done(1230, SKIPPED));
    }),
    ("browser-import-blocked", |app| {
        let step = Step::Blocked(Reason::NeedsKeychainApproval.into());
        wizard(app, false, helium(), step);
    }),
];
