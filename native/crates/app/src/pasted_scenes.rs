//! Keys that were pasted into the message field, for pictures and tests. The keys are made up, and
//! put together here so that nothing in the sources looks like one.

use std::sync::Arc;

use serde_json::json;

use crate::app::{App, Main};
use crate::scenes;

/// The thread with tools, on a server that saves keys.
fn saving(app: &mut App, dark: bool) -> Option<&mut Main> {
    scenes::tools(app, dark);
    let main = app.main_mut()?;
    main.set_config(&json!({"pastedSecretFiles": true}));
    Some(main)
}

/// Two keys wait under the field, one with its card open.
pub(crate) fn keys(app: &mut App, dark: bool) {
    let Some(main) = saving(app, dark) else {
        return;
    };
    main.draft.insert("Deploy the signal with these.\n");
    let first = format!("ghp_{}", "aQZ7".repeat(9));
    let second = format!("ghp_{}", "mT4k".repeat(9));
    main.paste_keys(&format!("{first}\nexport DEPLOY_TOKEN={second}\n"));
    main.toggle_key(2);
}

/// "Add a secret", with a value typed.
pub(crate) fn add(app: &mut App, dark: bool) {
    let Some(main) = saving(app, dark) else {
        return;
    };
    main.open_add_secret(None);
    if let Some(dialog) = &mut main.pasted.dialog {
        dialog.value.insert(&format!("ghp_{}", "aQZ7".repeat(9)));
    }
    main.secret_value_changed();
}

/// A key waits in the field of a side chat.
pub(crate) fn side(app: &mut App, dark: bool) {
    const ASIDE: &str = "glass-thread";
    let Some(main) = saving(app, dark) else {
        return;
    };
    let Some(parent) = main.thread_id().map(str::to_owned) else {
        return;
    };
    let mut view = main.view.clone();
    let shell = Arc::make_mut(&mut view.shell);
    let Some(mut row) = shell.thread(&parent).map(|row| (**row).clone()) else {
        return;
    };
    ASIDE.clone_into(&mut row.id);
    "Polishing the glass".clone_into(&mut row.title);
    row.kin.side_chat = true;
    row.kin.parent = Some(parent);
    shell.threads.push(Arc::new(row));
    main.show_at_once(view);
    main.open_side_chat(ASIDE);
    if let Some(field) = main.side_field(ASIDE) {
        field.insert("Fetch the log with ");
    }
    main.paste_side_keys(ASIDE, &format!("ghp_{}", "aQZ7".repeat(9)));
}
