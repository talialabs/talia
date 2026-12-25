//! The servers that were side by side on the window until December 2026, when each had its own tabs:
//! what `tabs.json` had of them comes into one row ([`crate::tabs::Opened`]).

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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_servers_beside_each_other_come_back() {
        let folder = std::env::temp_dir().join(format!("talia-beside-{}", std::process::id()));
        let store = Store::new(&folder);
        assert!(store.window_servers().is_empty());
        let keep = |kept: &str| std::fs::write(folder.join(FILE), kept).expect("written");
        std::fs::create_dir_all(&folder).expect("made");
        keep(r#"["a","b"]"#);
        assert_eq!(store.window_servers(), ["a", "b"]);
        // One alone is not beside anything, and none is there twice.
        keep(r#"["a"]"#);
        assert!(store.window_servers().is_empty());
        keep(r#"["a","a"]"#);
        assert!(store.window_servers().is_empty());
        keep("{");
        assert!(store.window_servers().is_empty());
        std::fs::remove_dir_all(folder).expect("removed");
    }
}
