//! Whether the app runs a server on this computer. Kept on this device, as the web app's desktop
//! shell keeps it; off is a mark that is there.

use std::io;

use crate::store::Store;

const OFF: &str = "local-environment-off";

impl Store {
    /// The person turned the local environment off.
    #[must_use]
    pub fn local_off(&self) -> bool {
        self.folder().join(OFF).exists()
    }

    /// # Errors
    /// When the mark cannot be written or removed.
    pub fn set_local_off(&self, off: bool) -> io::Result<()> {
        let _lock = self.hold_choices()?;
        if off {
            return self.put_file(OFF, b"off");
        }
        match std::fs::remove_file(self.folder().join(OFF)) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn on_until_turned_off_and_read_again() {
        let home = tempfile::tempdir().expect("a home");
        let store = Store::in_home(home.path());
        assert!(!store.local_off());
        store.set_local_off(false).expect("nothing to remove");
        store.set_local_off(true).expect("kept");
        assert!(Store::in_home(home.path()).local_off());
        store.set_local_off(false).expect("removed");
        assert!(!store.local_off());
    }
}
