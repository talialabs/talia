//! The reset credits that wait, kept in the app's own folder so that a restart does not forget
//! them. Logins and times; no secret.

use std::io;

use serde_json::{Value, json};

use crate::Store;

const FILE: &str = "credit-locks.json";

impl Store {
    /// What [`Store::keep_credit_locks`] kept last; an empty list before that.
    #[must_use]
    pub fn credit_locks(&self) -> Value {
        let bytes = std::fs::read(self.folder().join(FILE)).unwrap_or_default();
        serde_json::from_slice(&bytes).unwrap_or_else(|_| json!([]))
    }

    /// # Errors
    /// When the file cannot be written.
    pub fn keep_credit_locks(&self, locks: &Value) -> io::Result<()> {
        let _lock = self.hold_choices()?;
        self.put_file(FILE, talia_json::stringify(locks).as_bytes())
    }
}
