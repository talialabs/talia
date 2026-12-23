//! Projects' own icons: asked of the server, kept on this device and drawn wherever a project is
//! named (`ProjectFavicon`). What is drawn is put on a shelf that every look holds, so that the
//! views need no other state.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use rune::{Pixels, TextEdit, Waker};
use talia_native_client::NOT_REACHED;
use talia_native_client::attached::{Decoded, Source};
use talia_native_client::browse;
use talia_native_client::connection::State as Connection;
use talia_native_client::favicons::{self, Given, Kept};
use talia_native_client::time::Millis;

use super::notices::Notice;
use super::{App, Main};

/// The side a kept or drawn icon is made to (`PROJECT_FAVICON_THUMBNAIL_SIZE`).
const SIDE: u32 = 96;

/// What stands for a project where it is named.
#[derive(Clone)]
pub enum Mark {
    Picture(Pixels),
    Given(Given),
}

impl Mark {
    fn same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Picture(one), Self::Picture(two)) => one.signature() == two.signature(),
            (Self::Given(one), Self::Given(two)) => one == two,
            _ => false,
        }
    }
}

#[derive(Default)]
struct Shelf {
    kept: Kept,
    file: Option<PathBuf>,
    by_id: HashMap<String, Mark>,
    /// Only the names that mean one thing: a name two projects share with different icons has none.
    by_name: HashMap<String, Mark>,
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

/// The most sites whose icons are asked for in one run of the app.
const MOST_SITES: usize = 500;

/// Shared by the app, its servers' screens and its looks.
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

    #[must_use]
    pub fn of_id(&self, project: &str) -> Option<Mark> {
        self.lock().by_id.get(project).cloned()
    }

    #[must_use]
    pub fn of_name(&self, project: &str) -> Option<Mark> {
        self.lock().by_name.get(project).cloned()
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

    /// Takes the marks of all projects there are. True when something is drawn differently.
    fn show(&self, projects: Vec<(String, String, Option<Mark>)>) -> bool {
        let mut by_id = HashMap::new();
        let mut named: HashMap<String, Option<Mark>> = HashMap::new();
        for (id, name, mark) in projects {
            if let Some(mark) = &mark {
                by_id.insert(id, mark.clone());
            }
            named
                .entry(name)
                .and_modify(|held| {
                    let same = match (held.as_ref(), mark.as_ref()) {
                        (Some(one), Some(two)) => one.same(two),
                        (None, None) => true,
                        _ => false,
                    };
                    if !same {
                        *held = None;
                    }
                })
                .or_insert(mark);
        }
        let by_name: HashMap<String, Mark> = named
            .into_iter()
            .filter_map(|(name, mark)| Some((name, mark?)))
            .collect();
        let mut shelf = self.lock();
        let unchanged = |old: &HashMap<String, Mark>, new: &HashMap<String, Mark>| {
            old.len() == new.len()
                && old
                    .iter()
                    .all(|(key, mark)| new.get(key).is_some_and(|other| mark.same(other)))
        };
        if unchanged(&shelf.by_id, &by_id) && unchanged(&shelf.by_name, &by_name) {
            return false;
        }
        shelf.by_id = by_id;
        shelf.by_name = by_name;
        true
    }

    fn kept(&self, server: &str, root: &str, path: Option<&str>) -> Option<(String, Vec<u8>)> {
        let shelf = self.lock();
        let entry = shelf.kept.get(server, root, path)?;
        Some((entry.revision.clone(), entry.bytes()?))
    }

    fn change_kept(&self, change: impl FnOnce(&mut Kept) -> bool) {
        let mut shelf = self.lock();
        if change(&mut shelf.kept)
            && let Some(file) = &shelf.file
        {
            shelf.kept.save(file);
        }
    }
}

struct Project {
    root: String,
    path: Option<String>,
    picture: Option<Pixels>,
    /// The version of the file that is drawn.
    revision: Option<String>,
    asked: Option<Millis>,
    /// The number of the question that is under way or was asked last.
    number: u64,
}

/// The files to choose a project's icon from (`ProjectFaviconPickerDialog`).
pub struct Picker {
    pub project: String,
    root: String,
    pub query: TextEdit,
    pub entries: Vec<String>,
    /// The number of the search that is under way; none once it is answered.
    searching: Option<u64>,
    pub error: Option<String>,
    /// The files asked for, with their pictures once they are here.
    pub thumbnails: HashMap<String, Option<Pixels>>,
}

impl Picker {
    #[must_use]
    pub fn is_searching(&self) -> bool {
        self.searching.is_some()
    }
}

#[derive(Default)]
pub struct State {
    projects: HashMap<String, Project>,
    questions: u64,
    pub picker: Option<Picker>,
    /// A new icon was sent and not answered yet.
    saving: bool,
}

/// The pixels of an icon file, no larger than [`SIDE`]; `None` for what is too large or cannot
/// be drawn. An SVG is drawn by Rune, which fetches nothing it names.
pub(crate) fn drawn(file: &[u8]) -> Option<Decoded> {
    if file.len() > favicons::LARGEST_ICON {
        return None;
    }
    if let Some(raster) = super::conversation::decode(file, SIDE, SIDE) {
        return Some(raster);
    }
    let options = rune::image::SvgRasterOptions::new(SIDE);
    let (width, height, rgba) = rune::image::svg_rgba_with_options(file, &options).ok()?;
    Some(Decoded {
        natural: (width, height),
        size: (width, height),
        rgba,
    })
}

fn pixels(decoded: Decoded) -> Pixels {
    Pixels::from_rgba(decoded.size.0, decoded.size.1, decoded.rgba)
}

/// The file that is kept of an icon: itself when it is small, else a thumbnail of it. A large
/// SVG is not kept, as the web app's.
fn thumbnail(file: &[u8], decoded: &Decoded) -> Option<Vec<u8>> {
    if file.len() <= favicons::LARGEST_KEPT {
        return Some(file.to_vec());
    }
    rune::image::probe_raster(file, rune::image::ImageLimits::default()).ok()?;
    let mut made = Vec::new();
    let mut encoder = png::Encoder::new(&mut made, decoded.size.0, decoded.size.1);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder
        .write_header()
        .ok()?
        .write_image_data(&decoded.rgba)
        .ok()?;
    Some(made)
}

impl Main {
    /// Looks after the icons of this server's projects: draws what is kept, and asks the server
    /// for what is missing or old while it is there.
    pub(super) fn follow_icons(&mut self, icons: &Icons, now: Millis) {
        let connected = matches!(self.view.connection, Connection::Connected { .. });
        let shell = Arc::clone(&self.view.shell);
        if shell.loaded {
            self.favicons
                .projects
                .retain(|id, _| shell.projects.iter().any(|one| one.id == *id));
        }
        for project in &shell.projects {
            // What the user gave the project stands, and no file is asked for.
            if project
                .project_icon
                .as_ref()
                .is_some_and(|icon| favicons::given(icon).is_some())
            {
                self.favicons.projects.remove(&project.id);
                continue;
            }
            let root = project.workspace_root.clone();
            let path = project.favicon_path.clone().filter(|path| !path.is_empty());
            if root.is_empty() {
                continue;
            }
            let changed = self
                .favicons
                .projects
                .get(&project.id)
                .is_none_or(|held| held.root != root || held.path != path);
            if changed {
                let kept = icons.kept(&self.origin, &root, path.as_deref());
                let (revision, picture) = kept
                    .and_then(|(revision, file)| Some((revision, pixels(drawn(&file)?))))
                    .unzip();
                let held = Project {
                    root: root.clone(),
                    path: path.clone(),
                    picture,
                    revision,
                    asked: None,
                    number: 0,
                };
                self.favicons.projects.insert(project.id.clone(), held);
            }
            let Some(held) = self.favicons.projects.get_mut(&project.id) else {
                continue;
            };
            // A new connection asks again.
            if !connected {
                held.asked = None;
                continue;
            }
            if held
                .asked
                .is_some_and(|asked| now - asked < favicons::RENEW_AFTER_MS)
            {
                continue;
            }
            self.favicons.questions += 1;
            let number = self.favicons.questions;
            held.asked = Some(now);
            held.number = number;
            self.ask_icon(icons.clone(), project.id.clone(), number);
        }
    }

    /// Asks for one project's icon. An answer to an older question is let go.
    fn ask_icon(&mut self, icons: Icons, id: String, number: u64) {
        let Some(held) = self.favicons.projects.get(&id) else {
            return;
        };
        let call = favicons::ask(&held.root, held.path.as_deref());
        self.call(call, move |main, answer| {
            // A refusal or an answer that cannot be read leaves what is drawn.
            let Some(read) = answer.ok().and_then(|value| favicons::answer(&value).ok()) else {
                return;
            };
            let server = main.origin.clone();
            let Some(held) = main.favicons.projects.get_mut(&id) else {
                return;
            };
            if held.number != number {
                return;
            }
            let Some((url, revision)) = read else {
                held.picture = None;
                held.revision = None;
                icons.change_kept(|kept| kept.remove(&server, &held.root, held.path.as_deref()));
                return;
            };
            if held.revision.as_deref() == Some(revision.as_str()) && held.picture.is_some() {
                return;
            }
            main.get_file(Source::Path(url), drawn, move |main, file| {
                let Ok(file) = file else {
                    return;
                };
                let server = main.origin.clone();
                let Some(held) = main.favicons.projects.get_mut(&id) else {
                    return;
                };
                if held.number != number {
                    return;
                }
                let kept = file
                    .decoded
                    .as_ref()
                    .and_then(|decoded| thumbnail(&file.bytes, decoded));
                held.picture = file.decoded.map(pixels);
                held.revision = held.picture.is_some().then(|| revision.clone());
                let (root, path) = (&held.root, held.path.as_deref());
                icons.change_kept(|all| match &kept {
                    Some(bytes) => {
                        all.put(&server, root, path, &revision, bytes);
                        true
                    }
                    None => all.remove(&server, root, path),
                });
            });
        });
    }

    /// Opens the files of the project whose dialog is open.
    pub fn pick_icon(&mut self) {
        let Some((_, project)) = self.edited() else {
            return;
        };
        self.favicons.picker = Some(Picker {
            project: project.id.clone(),
            root: project.workspace_root.clone(),
            query: TextEdit::new(""),
            entries: Vec::new(),
            searching: None,
            error: None,
            thumbnails: HashMap::new(),
        });
        self.search_icons();
    }

    /// The files of the open dialog's project, while they are chosen from.
    #[must_use]
    pub fn icon_picker(&self) -> Option<&Picker> {
        let (editing, _) = self.edited()?;
        let picker = self.favicons.picker.as_ref()?;
        (picker.project == editing.project).then_some(picker)
    }

    pub fn close_icon_picker(&mut self) {
        self.favicons.picker = None;
    }

    #[must_use]
    pub fn icon_is_saving(&self) -> bool {
        self.favicons.saving
    }

    /// Searches for what is written. The rows of the search before stay until it is answered.
    pub fn search_icons(&mut self) {
        self.favicons.questions += 1;
        let number = self.favicons.questions;
        let Some(picker) = &mut self.favicons.picker else {
            return;
        };
        picker.searching = Some(number);
        let call = favicons::search(&picker.root, &picker.query.text);
        self.call(call, move |main, answer| {
            let Some(picker) = &mut main.favicons.picker else {
                return;
            };
            if picker.searching != Some(number) {
                return;
            }
            picker.searching = None;
            match answer {
                Ok(value) => {
                    let (entries, _) = browse::found(&value);
                    picker.entries = entries.into_iter().map(|entry| entry.path).collect();
                    picker.error = None;
                    main.draw_thumbnails();
                }
                Err(refusal) => {
                    picker.entries.clear();
                    picker.error = Some(refusal.text);
                }
            }
        });
    }

    fn draw_thumbnails(&mut self) {
        let Some(picker) = &mut self.favicons.picker else {
            return;
        };
        let wanted: Vec<String> = { picker.entries.iter() }
            .filter(|path| !picker.thumbnails.contains_key(*path))
            .cloned()
            .collect();
        let root = picker.root.clone();
        for path in &wanted {
            picker.thumbnails.insert(path.clone(), None);
        }
        for path in wanted {
            let call = favicons::thumbnail(&root, &path);
            let root = root.clone();
            self.call(call, move |main, answer| {
                let read = answer.ok().and_then(|value| favicons::answer(&value).ok());
                // Without a picture the row keeps the file's sign.
                let Some(Some((url, _))) = read else {
                    return;
                };
                main.get_file(Source::Path(url), drawn, move |main, file| {
                    let picture = file.ok().and_then(|file| file.decoded).map(pixels);
                    if let Some(picker) = &mut main.favicons.picker
                        && picker.root == root
                        && let Some(held) = picker.thumbnails.get_mut(&path)
                    {
                        *held = picture;
                    }
                });
            });
        }
    }

    /// Sends the file chosen for the open dialog's project, or takes the choice back with `None`.
    pub fn choose_icon(&mut self, path: Option<String>) {
        let Some((editing, _)) = self.edited() else {
            return;
        };
        if self.favicons.saving {
            return;
        }
        let project = editing.project.clone();
        self.favicons.picker = None;
        self.favicons.saving = true;
        let command = self.new_id("command");
        let call = favicons::choose(&command, &project, path.as_deref());
        self.call(call, move |main, answer| {
            main.favicons.saving = false;
            match answer {
                // The same file as before may have said "missing" when it was last asked.
                Ok(_) => main.renew_icon(&project),
                Err(refusal) => {
                    let words = if refusal.tag == NOT_REACHED {
                        format!("No answer came; it may have been done. {}", refusal.text)
                    } else {
                        refusal.text
                    };
                    main.notify(Notice::error("Failed to update project icon").text(words));
                }
            }
        });
    }

    /// Gets the icons of the sites that were drawn without one.
    fn ask_sites(&mut self, icons: &Icons) {
        for (host, asked) in icons.take_wanted() {
            let icons = icons.clone();
            self.get_file(Source::Web(asked), drawn, move |_, file| {
                let picture = file.ok().and_then(|file| file.decoded).map(pixels);
                icons.arrive(&host, picture);
            });
        }
    }

    /// Asks for a project's icon again at once: its file was chosen, or it has just been cloned.
    pub(crate) fn renew_icon(&mut self, project: &str) {
        if let Some(held) = self.favicons.projects.get_mut(project) {
            held.asked = None;
        }
    }

    /// When an icon is due to be asked for again.
    pub(super) fn icons_due(&self) -> Option<Millis> {
        let asked = self
            .favicons
            .projects
            .values()
            .filter_map(|held| held.asked);
        asked.min().map(|asked| asked + favicons::RENEW_AFTER_MS)
    }

    /// Each project with what stands for it.
    fn icon_marks(&self) -> impl Iterator<Item = (String, String, Option<Mark>)> + '_ {
        self.view.shell.projects.iter().map(|project| {
            let given = project.project_icon.as_ref().and_then(favicons::given);
            let mark = given.map(Mark::Given).or_else(|| {
                let held = self.favicons.projects.get(&project.id)?;
                held.picture.clone().map(Mark::Picture)
            });
            (project.id.clone(), project.title.clone(), mark)
        })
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

    /// Follows the icons of every server's projects. True when something is drawn differently.
    pub(crate) fn icons_tick(&mut self, now: Millis) -> bool {
        let icons = self.icons.clone();
        for parked in self.machines.every_parked() {
            parked.follow_icons(&icons, now);
        }
        if let Some(main) = self.main_mut() {
            main.follow_icons(&icons, now);
            main.ask_sites(&icons);
        }
        let mut all = Vec::new();
        if let Some(main) = self.main() {
            all.extend(main.icon_marks());
        }
        all.extend(self.machines.parked_screens().flat_map(Main::icon_marks));
        icons.show(all)
    }
}
