//! The pages a project's browser was taken to, kept on this device and offered by an empty tab
//! (the web app's `browserHistoryStore`). Newest first; a page is one entry however its machine
//! was named.

use std::io;

use serde_json::{Value, json};
use url::{Host, Url};

use crate::Store;
use crate::browser_settings::normalized;
use crate::device::set_aside_unless;

const FILE: &str = "browser-history.json";
const MOST_VISITS: usize = 50;
const MOST_PROJECTS: usize = 20;
const LONGEST_URL: usize = 2048;
const LONGEST_TITLE: usize = 512;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Visit {
    pub url: String,
    /// Empty until the page has said it.
    pub title: String,
}

/// What is shown of an address: its host, and what follows where that is more than `/`.
#[must_use]
pub fn label(address: &str) -> String {
    let Ok(url) = Url::parse(address) else {
        return address.to_owned();
    };
    let host = crate::browser::host(address).unwrap_or_default();
    let after = &url[url::Position::BeforePath..];
    let after = after
        .strip_prefix('/')
        .filter(|rest| rest.is_empty() || rest.starts_with(['?', '#']));
    let after = after.unwrap_or(&url[url::Position::BeforePath..]);
    format!("{host}{after}")
}

/// An address as it is kept: whole, and without a name or password.
fn kept(address: &str) -> Option<Url> {
    let mut url = Url::parse(&normalized(address)?).ok()?;
    url.set_username("").ok()?;
    url.set_password(None).ok()?;
    (url.as_str().len() <= LONGEST_URL).then_some(url)
}

/// Whether the address is of the machine that asks for it.
fn local(url: &Url) -> bool {
    match url.host() {
        Some(Host::Domain(name)) => {
            let name = name.trim_end_matches('.');
            name == "localhost" || name.ends_with(".localhost")
        }
        Some(Host::Ipv4(ip)) => ip.is_loopback() || ip.is_unspecified(),
        Some(Host::Ipv6(ip)) => ip.is_loopback() || ip.is_unspecified(),
        None => false,
    }
}

/// What two visits of one page have in common: this machine and the server's are `localhost`.
fn key(address: &str, server: &str) -> Option<String> {
    let mut url = Url::parse(address).ok()?;
    if local(&url) || url.host_str() == Some(server) {
        url.set_host(Some("localhost")).ok()?;
    }
    Some(url.into())
}

fn read(project: &Value) -> Vec<Visit> {
    let entries = project["visits"].as_array().into_iter().flatten();
    let visit = |entry: &Value| {
        Some(Visit {
            url: entry["url"].as_str()?.to_owned(),
            title: entry["title"].as_str().unwrap_or_default().to_owned(),
        })
    };
    entries.filter_map(visit).collect()
}

fn written(project: &str, visits: &[Visit]) -> Value {
    let entry = |visit: &Visit| json!({"url": visit.url, "title": visit.title});
    json!({"project": project, "visits": visits.iter().map(entry).collect::<Vec<_>>()})
}

impl Store {
    /// Of each project, the one visited last in front.
    fn all_visits(&self) -> Vec<Value> {
        let text = std::fs::read_to_string(self.folder().join(FILE)).unwrap_or_default();
        serde_json::from_str(&text).unwrap_or_default()
    }

    /// The pages a project's browser was taken to, the last one first.
    #[must_use]
    pub fn visits(&self, project: &str) -> Vec<Visit> {
        let all = self.all_visits();
        let found = all.iter().find(|one| one["project"] == project);
        found.map(read).unwrap_or_default()
    }

    /// Writes a project's pages. `first` moves the project in front.
    fn keep_visits(&self, project: &str, visits: &[Visit], first: bool) -> io::Result<()> {
        let mut all = self.all_visits();
        let at = all.iter().position(|one| one["project"] == project);
        if let Some(at) = at {
            all.remove(at);
        }
        if !visits.is_empty() {
            let at = if first { 0 } else { at.unwrap_or(0) };
            all.insert(at.min(all.len()), written(project, visits));
        }
        all.truncate(MOST_PROJECTS);
        std::fs::create_dir_all(self.folder())?;
        set_aside_unless(&self.folder().join(FILE), |old| {
            serde_json::from_slice::<Vec<Value>>(old).is_ok()
        })?;
        let new = self.folder().join("browser-history.json.new");
        std::fs::write(&new, talia_json::stringify(&Value::Array(all)))?;
        std::fs::rename(new, self.folder().join(FILE))
    }

    /// The browser was taken to `address`. `server` is the host of talia's server.
    ///
    /// # Errors
    /// When the file cannot be written.
    pub fn visit(&self, project: &str, address: &str, server: &str) -> io::Result<()> {
        let Some(url) = kept(address) else {
            return Ok(());
        };
        let Some(wanted) = key(url.as_str(), server) else {
            return Ok(());
        };
        let mut visits = self.visits(project);
        let same = |visit: &Visit| key(&visit.url, server).as_ref() == Some(&wanted);
        let entry = match visits.iter().position(same) {
            Some(at) => {
                let mut entry = visits.remove(at);
                // The way this machine is named is kept: it means the same on every device.
                let stable = |address: &str| Url::parse(address).is_ok_and(|url| local(&url));
                if !stable(&entry.url) && stable(url.as_str()) {
                    entry.url = url.into();
                }
                entry
            }
            None => Visit {
                url: url.into(),
                title: String::new(),
            },
        };
        visits.insert(0, entry);
        visits.truncate(MOST_VISITS);
        self.keep_visits(project, &visits, true)
    }

    /// The page at a visited address said its title.
    ///
    /// # Errors
    /// When the file cannot be written.
    pub fn title_visit(
        &self,
        project: &str,
        address: &str,
        title: &str,
        server: &str,
    ) -> io::Result<()> {
        let title: String = title.trim().chars().take(LONGEST_TITLE).collect();
        let without_slash =
            |address: &str| key(address, server).map(|key| key.trim_end_matches('/').to_owned());
        let Some(url) = kept(address) else {
            return Ok(());
        };
        let wanted = without_slash(url.as_str());
        let mut visits = self.visits(project);
        let exact = visits.iter().position(|visit| visit.url == url.as_str());
        let near = || { visits.iter() }.position(|visit| without_slash(&visit.url) == wanted);
        let Some(at) = exact.or_else(near) else {
            return Ok(());
        };
        if title.is_empty() || visits[at].title == title {
            return Ok(());
        }
        visits[at].title = title;
        self.keep_visits(project, &visits, false)
    }

    /// Takes one page out of a project's pages.
    ///
    /// # Errors
    /// When the file cannot be written.
    pub fn forget_visit(&self, project: &str, address: &str) -> io::Result<()> {
        let mut visits = self.visits(project);
        visits.retain(|visit| visit.url != address);
        self.keep_visits(project, &visits, false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_history_that_cannot_be_read_is_set_aside_before_the_next_visit() {
        let folder = tempfile::tempdir().unwrap();
        let store = Store::new(folder.path().to_path_buf());
        let half = r#"[{"project":"p","visits":[{"url""#;
        std::fs::write(folder.path().join(FILE), half).unwrap();
        store.visit("p", "example.test", "box.test").unwrap();
        let aside = folder.path().join(format!("{FILE}.bad"));
        assert_eq!(std::fs::read_to_string(aside).expect("set aside"), half);
        assert_eq!(store.visits("p").len(), 1);
    }

    #[test]
    fn a_page_is_one_entry_however_its_machine_is_named() {
        let home = tempfile::tempdir().unwrap();
        let store = Store::in_home(home.path());
        let visit = |address| store.visit("p", address, "box.test").unwrap();
        visit("http://box.test:5173/a");
        visit("example.test");
        visit("localhost:5173/a");
        visit("http://me:secret@127.0.0.1:5173/a");
        visit("file:///etc/hosts");
        store
            .title_visit("p", "https://example.test/", " Example ", "box.test")
            .unwrap();
        let urls: Vec<String> = store.visits("p").into_iter().map(|one| one.url).collect();
        assert_eq!(urls, ["http://localhost:5173/a", "https://example.test/"]);
        assert_eq!(store.visits("p")[1].title, "Example");
        assert_eq!(label(&urls[0]), "localhost:5173/a");
        assert_eq!(label(&urls[1]), "example.test");
        store.forget_visit("p", &urls[0]).unwrap();
        assert_eq!(store.visits("p").len(), 1);
        assert!(store.visits("q").is_empty());
    }
}
