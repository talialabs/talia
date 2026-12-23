//! Keys that were pasted into the message field, for pictures and tests. The keys are made up, and
//! put together here so that nothing in the sources looks like one.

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
