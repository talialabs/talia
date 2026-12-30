//! What of projects' icons stays on this device, the icons of other sites beside links and on the
//! browser's tabs, and those of the ACP registry's agents. What they are drawn from is held on a
//! shelf that every look holds.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;

use rune::{Color, Pixels, WakeKey, Waker};
use talia_native_client::attached::{Decoded, Source};
use talia_native_client::favicons::{self, Kept, Version};
use talia_native_client::time::Millis;

use super::{App, Main};

/// The side a site's icon is made to.
const SIDE: u32 = 64;

/// The most sites whose icons are asked for in one run of the app.
const MOST_SITES: usize = 500;

/// The most agents whose icons are asked for in one run of the app.
const MOST_AGENTS: usize = 500;

/// The icons of a start come one by one, and each write is of all that are kept: those that come
/// within this time are written together.
const SETTLES: Millis = 1_000;

pub(super) const WAKE: WakeKey = WakeKey::new(299);

/// What agents' icons are kept under: no server's address.
const AGENTS: &str = "acp-registry";

/// An agent's icon: its shape, and the pictures of it in the colours it was drawn in.
struct Shape {
    drawn: Decoded,
    inked: Vec<([u8; 4], Pixels)>,
}

impl Shape {
    /// The shape filled with `ink`, as the web app draws it in the colour of the text around.
    /// Each is made once, so that it keeps one identity.
    fn inked(&mut self, ink: Color) -> Option<Pixels> {
        let ink = u32::from_str_radix(ink.hex().get(1..)?, 16)
            .ok()?
            .to_be_bytes();
        if let Some((_, made)) = self.inked.iter().find(|(of, _)| *of == ink) {
            return Some(made.clone());
        }
        let mut rgba = self.drawn.rgba.clone();
        for pixel in rgba.as_chunks_mut::<4>().0 {
            let alpha = u16::from(pixel[3]) * u16::from(ink[3]) / 255;
            *pixel = [
                ink[0],
                ink[1],
                ink[2],
                u8::try_from(alpha).unwrap_or(u8::MAX),
            ];
        }
        let made = Pixels::from_rgba(self.drawn.size.0, self.drawn.size.1, rgba);
        self.inked.push((ink, made.clone()));
        Some(made)
    }
}

#[derive(Default)]
struct Shelf {
    kept: Kept,
    file: Option<PathBuf>,
    /// Something is kept that is not written yet, and since when that is known.
    changed: bool,
    since: Option<Millis>,
    writing: Option<JoinHandle<()>>,
    /// Counts the writes, for tests.
    writes: u64,
    /// The service the icons of other sites are asked of; none, and nothing is asked.
    service: Option<String>,
    /// By host: its picture, or nothing while it is asked for and where there is none.
    sites: HashMap<String, Option<Pixels>>,
    /// Hosts that were drawn without having been asked for.
    wanted: Vec<String>,
    /// By address: an agent's icon, or nothing while it is asked for and where there is none.
    agents: HashMap<String, Option<Shape>>,
    /// Agents' icons that were drawn without having been asked for.
    agents_wanted: Vec<String>,
    /// Counts the pictures of sites and agents that have arrived.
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
    ) -> Option<(Version, Vec<u8>)> {
        let shelf = self.lock();
        let entry = shelf.kept.get(server, root, path)?;
        Some((entry.version.clone(), entry.bytes()?))
    }

    /// Changes what is kept. It is written a moment later if `change` says that it did.
    pub(super) fn change_kept(&self, change: impl FnOnce(&mut Kept) -> bool) {
        let mut shelf = self.lock();
        shelf.changed |= change(&mut shelf.kept);
    }

    /// Writes what has changed once it is due, on a thread of its own: it can be some megabytes.
    /// When to look again, while there is something to write.
    pub(super) fn write_due(&self, now: Millis) -> Option<Millis> {
        let mut shelf = self.lock();
        if !shelf.changed {
            return None;
        }
        let file = shelf.file.clone()?;
        let due = *shelf.since.get_or_insert(now) + SETTLES;
        if now < due {
            return Some(due);
        }
        // Never two at a time, or the older could be the last.
        if { shelf.writing.as_ref() }.is_some_and(|writing| !writing.is_finished()) {
            return Some(now + SETTLES);
        }
        (shelf.changed, shelf.since) = (false, None);
        shelf.writes += 1;
        let kept = shelf.kept.clone();
        shelf.writing = Some(std::thread::spawn(move || kept.save(&file)));
        None
    }

    /// The app closes: what waits is written now.
    pub(super) fn write_now(&self) {
        let mut shelf = self.lock();
        if let Some(writing) = shelf.writing.take() {
            let _ = writing.join();
        }
        if std::mem::take(&mut shelf.changed)
            && let Some(file) = &shelf.file
        {
            shelf.kept.save(file);
        }
        shelf.since = None;
    }

    /// For tests: how often what is kept was written while the app ran.
    #[doc(hidden)]
    #[must_use]
    pub fn writes(&self) -> u64 {
        self.lock().writes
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

    /// The agent's icon at `address` in `ink`, when it is here. Else it is noted and asked for.
    #[must_use]
    pub fn agent(&self, address: &str, ink: Color) -> Option<Pixels> {
        let mut shelf = self.lock();
        if let Some(held) = shelf.agents.get_mut(address) {
            return held.as_mut()?.inked(ink);
        }
        if shelf.agents.len() >= MOST_AGENTS {
            return None;
        }
        shelf.agents.insert(address.to_owned(), None);
        shelf.agents_wanted.push(address.to_owned());
        if let Some(waker) = &shelf.waker {
            waker();
        }
        None
    }

    fn agent_arrived(&self, address: &str, drawn: Decoded) {
        let mut shelf = self.lock();
        shelf.arrived += 1;
        let shape = Shape {
            drawn,
            inked: Vec::new(),
        };
        shelf.agents.insert(address.to_owned(), Some(shape));
    }

    /// What the drawn links depend on besides their address, and the rows that show an agent.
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

/// An agent's icon as a square, centred, as `object-contain` sets it; `None` for one that is too
/// large, cannot be drawn or has nothing to see, where the general sign stays.
fn agent_shape(file: &[u8]) -> Option<Decoded> {
    if file.len() > favicons::LARGEST_ICON {
        return None;
    }
    let drawn = super::project_setup::drawn(file, SIDE)?;
    let (width, height) = drawn.size;
    if drawn
        .rgba
        .as_chunks::<4>()
        .0
        .iter()
        .all(|pixel| pixel[3] == 0)
    {
        return None;
    }
    let side = width.max(height);
    let mut rgba = vec![0; side as usize * side as usize * 4];
    let (left, top) = ((side - width) / 2, (side - height) / 2);
    for (y, line) in drawn.rgba.chunks_exact(width as usize * 4).enumerate() {
        let at = ((top as usize + y) * side as usize + left as usize) * 4;
        rgba[at..at + line.len()].copy_from_slice(line);
    }
    Some(Decoded {
        natural: drawn.natural,
        size: (side, side),
        rgba,
    })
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
    /// Gets the icons of the agents that were drawn without one: of what this device kept, else of
    /// the registry. True when one is here now.
    fn ask_agents(&mut self, icons: &Icons) -> bool {
        let wanted = std::mem::take(&mut icons.lock().agents_wanted);
        let mut here = false;
        for address in wanted {
            let kept = icons.kept(AGENTS, &address, None);
            if let Some(drawn) = kept.and_then(|(_, file)| agent_shape(&file)) {
                icons.agent_arrived(&address, drawn);
                here = true;
                continue;
            }
            let icons = icons.clone();
            let source = Source::AgentIcon(address.clone());
            self.get_file(source, agent_shape, move |_, file| {
                let Ok(file) = file else {
                    return;
                };
                if let Some(drawn) = file.decoded {
                    icons.change_kept(|all| {
                        all.put(AGENTS, &address, None, &Version::default(), &file.bytes);
                        true
                    });
                    icons.agent_arrived(&address, drawn);
                }
            });
        }
        here
    }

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

    /// Writes the icons that are not on the disk yet: the app closes.
    pub fn keep_icons(&self) {
        self.icons.write_now();
    }

    /// For tests: see [`Icons::writes`].
    #[doc(hidden)]
    #[must_use]
    pub fn icon_writes(&self) -> u64 {
        self.icons.writes()
    }

    /// Looks after every server's project pictures and asks for the sites' and agents' icons. True when
    /// something is drawn differently.
    pub(crate) fn icons_tick(&mut self, now: Millis) -> bool {
        let icons = self.icons.clone();
        let mut changed = false;
        for parked in self.machines.every_parked() {
            parked.follow_project_pictures(&icons, now);
        }
        if let Some(main) = self.main_mut() {
            changed = main.follow_project_pictures(&icons, now);
            changed |= main.ask_agents(&icons);
            main.ask_sites(&icons);
        }
        changed
    }
}
