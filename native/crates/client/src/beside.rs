//! The servers that are side by side on the window, for the next start.

use std::io;

use serde_json::Value;

use crate::store::Store;

const FILE: &str = "window-servers.json";

impl Store {
    /// The environments of the servers that were beside each other, from the left. Empty when only
    /// one was shown, or when it cannot be read.
    #[must_use]
    pub fn window_servers(&self) -> Vec<String> {
        let text = std::fs::read_to_string(self.folder().join(FILE)).unwrap_or_default();
        let kept: Vec<String> = serde_json::from_str(&text).unwrap_or_default();
        let mut servers: Vec<String> = Vec::new();
        for one in kept {
            if !servers.contains(&one) {
                servers.push(one);
            }
        }
        if servers.len() > 1 {
            servers
        } else {
            Vec::new()
        }
    }

    /// # Errors
    /// When the file cannot be written.
    pub fn keep_window_servers(&self, servers: &[String]) -> io::Result<()> {
        let _lock = self.hold_choices()?;
        let servers = servers.iter().cloned().map(Value::String).collect();
        self.put_file(
            FILE,
            talia_json::stringify(&Value::Array(servers)).as_bytes(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_servers_beside_each_other_come_back() {
        let folder = std::env::temp_dir().join(format!("talia-beside-{}", std::process::id()));
        let store = Store::new(&folder);
        assert!(store.window_servers().is_empty());
        let both = ["a".to_owned(), "b".to_owned()];
        store.keep_window_servers(&both).expect("kept");
        assert_eq!(store.window_servers(), both);
        // One alone is not beside anything, and none is there twice.
        store.keep_window_servers(&both[..1]).expect("kept");
        assert!(store.window_servers().is_empty());
        let twice = ["a".to_owned(), "a".to_owned()];
        store.keep_window_servers(&twice).expect("kept");
        assert!(store.window_servers().is_empty());
        std::fs::write(folder.join(FILE), "{").expect("written");
        assert!(store.window_servers().is_empty());
        std::fs::remove_dir_all(folder).expect("removed");
    }
}
