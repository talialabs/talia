//! What of projects' icons stays on this device, and the icons of other sites beside links and on
//! the browser's tabs. What a site's icon is drawn from is held on a shelf that every look holds.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use rune::{Pixels, Waker};
use talia_native_client::attached::Source;
use talia_native_client::favicons::{self, Kept};
use talia_native_client::time::Millis;

use super::{App, Main};

/// The side a site's icon is made to.
const SIDE: u32 = 64;

/// The most sites whose icons are asked for in one run of the app.
const MOST_SITES: usize = 500;

#[derive(Default)]
struct Shelf {
    kept: Kept,
    file: Option<PathBuf>,
    /// The service the icons of other sites are asked of; none, and nothing is asked.
    service: Option<String>,
    /// By host: its picture, or nothing while it is asked for and where there is none.
    sites: HashMap<String, Option<Pixels>>,
    /// Hosts that were drawn without having been asked for.
    wanted: Vec<String>,
    /// Counts the pictures of sites that have arrived.
    arrived: u64,
    waker: Option<Waker>,
}

/// Shared by the app and its looks.
#[derive(Clone, Default)]
pub struct Icons(Arc<Mutex<Shelf>>);

impl Icons {
    /// Reads what was kept in `file`, and keeps there from now on.
    pub(crate) fn kept_in(file: PathBuf) -> Self {
        let shelf = Shelf {
            kept: Kept::load(&file),
            file: Some(file),
            ..Shelf::default()
        };
        Self(Arc::new(Mutex::new(shelf)))
    }

    fn lock(&self) -> MutexGuard<'_, Shelf> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The kept file of the folder's icon, with its version.
    pub(super) fn kept(
        &self,
        server: &str,
        root: &str,
        path: Option<&str>,
    ) -> Option<(String, Vec<u8>)> {
        let shelf = self.lock();
        let entry = shelf.kept.get(server, root, path)?;
        Some((entry.revision.clone(), entry.bytes()?))
    }

    /// Changes what is kept, and writes it if `change` says that it did.
    pub(super) fn change_kept(&self, change: impl FnOnce(&mut Kept) -> bool) {
        let mut shelf = self.lock();
        if change(&mut shelf.kept)
            && let Some(file) = &shelf.file
        {
            shelf.kept.save(file);
        }
    }

    /// Asks the icons of other sites of `service` from now on.
    pub fn ask_sites_of(&self, service: &str) {
        self.lock().service = Some(service.to_owned());
    }

    pub(crate) fn set_waker(&self, waker: Waker) {
        self.lock().waker = Some(waker);
    }

    /// The icon of the site of `address`, when it is here. Else it is noted and asked for, if the
    /// web app would ask for it: never for a host of this network.
    #[must_use]
    pub fn site(&self, address: &str) -> Option<Pixels> {
        let host = favicons::site_host(address)?;
        let mut shelf = self.lock();
        if let Some(held) = shelf.sites.get(&host) {
            return held.clone();
        }
        if shelf.service.is_none() || shelf.sites.len() >= MOST_SITES {
            return None;
        }
        shelf.sites.insert(host.clone(), None);
        if favicons::public_host(&host) {
            shelf.wanted.push(host);
            if let Some(waker) = &shelf.waker {
                waker();
            }
        }
        None
    }

    /// What the drawn links depend on besides their address.
    #[must_use]
    pub fn sites_arrived(&self) -> u64 {
        self.lock().arrived
    }

    fn take_wanted(&self) -> Vec<(String, String)> {
        let mut shelf = self.lock();
        let wanted = std::mem::take(&mut shelf.wanted);
        let Some(service) = &shelf.service else {
            return Vec::new();
        };
        wanted
            .into_iter()
            .filter_map(|host| {
                let asked = favicons::provider_url(service, &format!("https://{host}"))?;
                Some((host, asked))
            })
            .collect()
    }

    fn arrive(&self, host: &str, picture: Option<Pixels>) {
        let mut shelf = self.lock();
        if picture.is_some() {
            shelf.arrived += 1;
        }
        shelf.sites.insert(host.to_owned(), picture);
    }
}

/// The pixels of a site's icon; `None` for what is too large or cannot be drawn. An SVG is drawn
/// by Rune, which fetches nothing it names.
fn drawn(file: &[u8]) -> Option<talia_native_client::attached::Decoded> {
    if file.len() > favicons::LARGEST_ICON {
        return None;
    }
    super::project_setup::drawn(file, SIDE)
}

impl Main {
    /// Gets the icons of the sites that were drawn without one.
    fn ask_sites(&mut self, icons: &Icons) {
        for (host, asked) in icons.take_wanted() {
            let icons = icons.clone();
            self.get_file(Source::Web(asked), drawn, move |_, file| {
                let picture = file
                    .ok()
                    .and_then(|file| file.decoded)
                    .map(|one| Pixels::from_rgba(one.size.0, one.size.1, one.rgba));
                icons.arrive(&host, picture);
            });
        }
    }
}

impl App {
    /// The icon drawn for a link to `address`, asked for if it is not here.
    #[must_use]
    pub fn site_icon(&self, address: &str) -> Option<Pixels> {
        self.icons.site(address)
    }

    /// Shows the icons of other sites beside their links, asked of `service`.
    pub fn ask_site_icons_of(&mut self, service: &str) {
        self.icons.ask_sites_of(service);
    }

    /// Looks after every server's project pictures and asks for the sites' icons. True when
    /// something is drawn differently.
    pub(crate) fn icons_tick(&mut self, now: Millis) -> bool {
        let icons = self.icons.clone();
        let mut changed = false;
        for parked in self.machines.every_parked() {
            parked.follow_project_pictures(&icons, now);
        }
        if let Some(main) = self.main_mut() {
            changed = main.follow_project_pictures(&icons, now);
            main.ask_sites(&icons);
        }
        changed
    }
}
