//! The reset credits that wait, kept in the app's own folder so that a restart does not forget
//! them. Logins and times; no secret.

use std::fs::File;
use std::io::{self, Write};

use serde_json::{Value, json};

use crate::Store;

const FILE: &str = "credit-locks.json";

impl Store {
    /// What [`Store::keep_credit_locks`] kept last; an empty list before that.
    ///
    /// # Errors
    /// When the file is there and cannot be read: what waits is then not known.
    pub fn credit_locks(&self) -> io::Result<Value> {
        match std::fs::read(self.folder().join(FILE)) {
            Ok(bytes) => serde_json::from_slice::<Value>(&bytes)
                .ok()
                .filter(Value::is_array)
                .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidData)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(json!([])),
            Err(error) => Err(error),
        }
    }

    /// The file is on the disk when this returns: a credit goes out right after.
    ///
    /// # Errors
    /// When the file cannot be written.
    pub fn keep_credit_locks(&self, locks: &Value) -> io::Result<()> {
        let _lock = self.hold_choices()?;
        let new = self.folder().join(format!("{FILE}.new"));
        let write = || {
            let mut file = File::create(&new)?;
            file.write_all(talia_json::stringify(locks).as_bytes())?;
            file.sync_all()?;
            std::fs::rename(&new, self.folder().join(FILE))?;
            #[cfg(unix)]
            File::open(self.folder())?.sync_all()?;
            Ok(())
        };
        write().inspect_err(|_: &io::Error| {
            let _ = std::fs::remove_file(&new);
        })
    }
}
