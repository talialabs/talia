//! One icon for all copies of a project. Each server finds the icon in its own checkout, so an old
//! checkout has an old logo: here every copy is drawn with the icon of the newest file among them,
//! and one that somebody chose for a copy goes before those that were only found. The copies are
//! those at the same folder of the repository, as the lists group them (`shell::groups`); none is
//! changed on its server.
//!
//! A picture that was chosen from outside the project's folder is known by what is in the file, so the
//! same one at another path on another machine is one choice. Where really different ones were
//! chosen, a copy that has no icon at all is drawn with one of them, always the same: letters would
//! say less.
//!
//! A machine that is away counts with what this device kept of it, so nothing changes while
//! machines come and go. One that does not say when its file changed counts as the oldest, and
//! where none says it each keeps its own.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::sync::Arc;

use rune::Pixels;
use serde_json::Value;
use talia_native_client::favicons::Version;
use talia_native_client::project_setup::icon::Chosen;
use talia_native_client::shell::ShellView;
use talia_native_client::shell::groups::{Member, Rules, groups, same_folder};
use talia_native_client::wire;

use super::kept_list::same_projects;
use super::project_copies::{is_outside, kept_digest, picture_name};
use super::project_setup::{Found, Icon};
use super::{App, Main};

/// The icon a project is drawn with.
pub(crate) enum Shown<'a> {
    Chosen(Chosen),
    Picture(&'a Pixels),
}

/// The icon of another copy, which a project is drawn with instead of its own.
#[derive(Clone, Debug)]
pub(crate) struct Lent {
    /// The picture the project itself had chosen then.
    of: Option<String>,
    pixels: Option<Icon>,
    /// What was chosen for the other copy; neither where its picture was only found.
    picture: Option<String>,
    /// Which picture that is.
    pub(crate) picked: Option<Picked>,
    icon: Option<Value>,
}

impl PartialEq for Lent {
    fn eq(&self, other: &Self) -> bool {
        let drawn = match (&self.pixels, &other.pixels) {
            (Some(one), Some(other)) => one.is_as(other),
            (one, other) => one.is_none() && other.is_none(),
        };
        drawn
            && (&self.of, &self.picture) == (&other.of, &other.picture)
            && (&self.picked, &self.icon) == (&other.picked, &other.icon)
    }
}

/// By the project's id.
pub(crate) type LentIcons = HashMap<String, Lent>;

/// What the icons were last put together from.
#[derive(Default)]
pub(super) struct Source {
    rules: Rules,
    servers: Vec<(String, Arc<ShellView>, Arc<()>)>,
}

/// A copy with the picture its server found.
#[derive(Clone, Copy)]
struct Twin<'a> {
    member: Member<'a>,
    found: Option<Found<'a>>,
}

/// Which picture was chosen, the same for the same one on every machine.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Picked {
    /// From outside the project's folder and not seen, or its server does not say what is in it: the
    /// path, and the machine whose disk that is of.
    OfDisk(String, String),
    /// A file of the project, by its place there, whatever is in it: a checkout may be older.
    Inside(String),
    /// From outside the project's folder, by the SHA-256 of the file.
    File(String),
}

impl Picked {
    fn of(server: &str, path: &str, found: Option<Found<'_>>) -> Self {
        if !is_outside(path) {
            return Self::Inside(picture_name(path).to_owned());
        }
        let seen = found.filter(|found| holds(path, *found) == Some(true));
        let digest = kept_digest(path).or_else(|| seen?.version.digest());
        match digest {
            Some(digest) => Self::File(digest.to_owned()),
            None => Self::OfDisk(path.to_owned(), server.to_owned()),
        }
    }
}

/// Whether the picture that was chosen, by its path, is the one that was found: a checkout without
/// that file has its automatic icon. `None` while its server has not said.
fn holds(path: &str, found: Found<'_>) -> Option<bool> {
    let source = found.version.source.as_deref()?;
    Some(picture_name(source) == picture_name(path))
}

/// One icon that somebody chose, on one machine or on several.
#[derive(PartialEq)]
enum Choice {
    Icon(Chosen),
    Picture(Picked),
}

impl Choice {
    /// Of different ones the greatest is for the copies without any: a picture before a symbol, and
    /// by nothing that differs between two starts or machines.
    fn rank(&self) -> (Option<Picked>, Option<String>) {
        match self {
            Choice::Icon(icon) => (None, Some(icon.value().to_string())),
            Choice::Picture(picked) => (Some(picked.clone()), None),
        }
    }
}

impl<'a> Twin<'a> {
    fn project(&self) -> &'a wire::Project {
        self.member.project
    }

    fn icon(&self) -> Option<Chosen> {
        self.project().project_icon.as_ref().and_then(Chosen::read)
    }

    fn picture(&self) -> Option<&'a str> {
        let path = self.project().favicon_path.as_deref()?;
        self.icon().is_none().then_some(path)
    }

    fn holds(&self) -> Option<bool> {
        holds(self.picture()?, self.found?)
    }

    fn picked(&self) -> Option<Picked> {
        Some(Picked::of(self.member.server, self.picture()?, self.found))
    }

    /// What was chosen, if it is there.
    fn choice(&self) -> Option<Choice> {
        if let Some(icon) = self.icon() {
            return Some(Choice::Icon(icon));
        }
        let picked = self.picked()?;
        (self.holds() == Some(true)).then_some(Choice::Picture(picked))
    }

    /// The picture nobody chose.
    fn automatic(&self) -> Option<Found<'a>> {
        let own = self.picture().is_none() || self.holds() == Some(false);
        self.found.filter(|_| self.icon().is_none() && own)
    }

    fn lent(&self, found: Option<Found<'a>>, to: &Twin<'_>) -> Lent {
        let (picked, icon) = match self.choice() {
            Some(Choice::Picture(picked)) => (Some(picked), None),
            Some(Choice::Icon(_)) => (None, self.project().project_icon.clone()),
            None => (None, None),
        };
        let path = self.project().favicon_path.clone();
        Lent {
            of: to.project().favicon_path.clone(),
            pixels: found.map(|one| one.icon.clone()),
            picture: path.filter(|_| picked.is_some()),
            picked,
            icon,
        }
    }
}

/// The newer file is the greater. The rest only makes all copies choose the same of two that are
/// as new.
fn newer(one: &Version, other: &Version) -> Ordering {
    (one.changed_at, &one.revision).cmp(&(other.changed_at, &other.revision))
}

/// Of these the copy with the newest file; none has a time, none is the newest.
fn newest<'a>(all: impl Iterator<Item = (Twin<'a>, Found<'a>)>) -> Option<(Twin<'a>, Found<'a>)> {
    let place = |one: &Twin<'a>| (one.member.server, &one.project().id);
    all.max_by(|(a, one), (b, other)| {
        newer(one.version, other.version).then_with(|| place(a).cmp(&place(b)))
    })
}

/// The icon `to` is drawn with instead of its own, of the copies in `from`.
fn lend<'a>(to: &Twin<'a>, from: &[Twin<'a>]) -> Option<Lent> {
    let holders = |wanted: &Choice| {
        let all = from.iter().copied();
        let all = all.filter(|one| one.choice().as_ref() == Some(wanted));
        newest(all.filter_map(|one| Some((one, one.found?))))
    };
    if to.icon().is_some() {
        return None;
    }
    if let Some(picked) = to.picked() {
        if let Some((one, found)) = holders(&Choice::Picture(picked)) {
            let own = to.holds() == Some(true) && found.version.changed_at.is_none();
            return (!own).then(|| one.lent(Some(found), to));
        }
        // Its own stays until its server has said which file that is.
        if to.found.is_some() && to.holds().is_none() {
            return None;
        }
    }
    let mut choices: Vec<(Choice, Twin<'a>)> = Vec::new();
    for one in from {
        if let Some(choice) = one.choice()
            && !choices.iter().any(|(known, _)| *known == choice)
        {
            choices.push((choice, *one));
        }
    }
    let give = |(choice, one): &(Choice, Twin<'a>)| match choice {
        Choice::Icon(_) => Some(one.lent(None, to)),
        Choice::Picture(_) => {
            let (one, found) = holders(choice)?;
            Some(one.lent(Some(found), to))
        }
    };
    if let [one] = &choices[..] {
        return give(one);
    }
    let automatic = { from.iter() }.filter_map(|one| Some((*one, one.automatic()?)));
    if let Some((one, found)) = newest(automatic)
        && found.version.changed_at.is_some()
    {
        return Some(one.lent(Some(found), to));
    }
    let has_none = to.found.is_none() && to.picture().is_none();
    let best = { choices.iter() }.max_by_key(|(choice, _)| choice.rank());
    best.filter(|_| has_none).and_then(give)
}

/// The icons that the copies in `all`, one project on all machines, are drawn with.
fn share<'a>(all: &[Twin<'a>], lent: &mut HashMap<&'a str, LentIcons>) {
    // One that was put away gives its icon to none while another is there.
    let open = all.iter().any(|one| !one.project().archived);
    let from = { all.iter().copied() }.filter(|one| !(open && one.project().archived));
    let from: Vec<Twin<'a>> = from.collect();
    for to in all {
        if let Some(one) = lend(to, &from) {
            let of = lent.entry(to.member.server).or_default();
            of.insert(to.project().id.clone(), one);
        }
    }
}

impl App {
    /// Has every copy of a project drawn with the same icon. True when one is drawn differently.
    pub(crate) fn share_project_icons(&mut self) -> bool {
        let screens: Vec<(&str, &Main)> = self.all_screens().collect();
        let Some((_, first)) = screens.first() else {
            return false;
        };
        let rules = first.grouping_rules();
        let servers = { screens.iter() }.map(|(id, main)| {
            let pictures = Arc::clone(main.project_pictures_state());
            ((*id).to_owned(), Arc::clone(&main.view.shell), pictures)
        });
        let source = Source {
            rules,
            servers: servers.collect(),
        };
        let was = &self.icons_from;
        let same = source.rules == was.rules && source.servers.len() == was.servers.len() && {
            source.servers.iter().zip(&was.servers)
        }
        .all(|(now, was)| {
            now.0 == was.0 && Arc::ptr_eq(&now.2, &was.2) && same_projects(&now.1, &was.1)
        });
        if same {
            return false;
        }
        let mut lent: HashMap<&str, LentIcons> = HashMap::new();
        let lists = { screens.iter() }.map(|(id, main)| (*id, &main.view.shell.projects[..]));
        for group in groups(lists, "", &source.rules) {
            let mut rest: Vec<Twin<'_>> = { group.members.iter() }
                .map(|&member| {
                    let screen = screens.iter().find(|(id, _)| *id == member.server);
                    let found = screen.and_then(|(_, main)| main.found_picture(member.project));
                    Twin { member, found }
                })
                .collect();
            while let Some(first) = rest.first().copied() {
                let (same, others) = { rest.into_iter() }
                    .partition::<Vec<_>, _>(|one| same_folder(first.project(), one.project()));
                rest = others;
                if same.len() > 1 {
                    share(&same, &mut lent);
                }
            }
        }
        let mut lent: HashMap<String, LentIcons> = { lent.into_iter() }
            .map(|(server, icons)| (server.to_owned(), icons))
            .collect();
        drop(screens);
        let mut changed = false;
        for (server, ..) in &source.servers {
            let icons = lent.remove(server).unwrap_or_default();
            if let Some(main) = self.server_mut(server) {
                changed |= main.lend_icons(icons);
                // The chips of threads in its messages, whose rows are kept.
                main.each_pane(Main::follow_links);
            }
        }
        self.icons_from = source;
        changed
    }
}

impl Main {
    /// The other copy's icon that stands for this project's own; what was chosen here goes first.
    fn lent_icon(&self, project: &wire::Project) -> Option<&Lent> {
        if project.project_icon.is_some() {
            return None;
        }
        let lent = self.lent_icons().get(&project.id)?;
        (lent.of == project.favicon_path).then_some(lent)
    }

    /// The other copy's icon that is shown here, where somebody chose it there.
    pub(crate) fn lent_choice(&self, project: &wire::Project) -> Option<&Lent> {
        let lent = self.lent_icon(project)?;
        (lent.picture.is_some() || lent.icon.is_some()).then_some(lent)
    }

    /// Which picture was chosen for the project on this `server`; none where an icon stands for it.
    pub(crate) fn picked_picture(&self, server: &str, project: &wire::Project) -> Option<Picked> {
        let path = project.favicon_path.as_deref()?;
        let icon = project.project_icon.as_ref().and_then(Chosen::read);
        let found = self.found_picture(project);
        icon.is_none().then(|| Picked::of(server, path, found))
    }

    /// What the project is drawn with; none stands for the letters of its name.
    pub(crate) fn shown_icon(&self, project: &wire::Project) -> Option<Shown<'_>> {
        let lent = self.lent_icon(project);
        let icon = lent.map_or(&project.project_icon, |lent| &lent.icon);
        if let Some(chosen) = icon.as_ref().and_then(Chosen::read) {
            return Some(Shown::Chosen(chosen));
        }
        let lent = lent.and_then(|lent| lent.pixels.as_ref()?.pixels());
        let pixels = lent.or_else(|| self.project_picture(project));
        pixels.map(Shown::Picture)
    }

    /// For tests: the picture the project is drawn with, or what was chosen.
    #[doc(hidden)]
    #[must_use]
    pub fn drawn_icon(&self, project: &wire::Project) -> Option<Result<Pixels, Value>> {
        Some(match self.shown_icon(project)? {
            Shown::Chosen(chosen) => Err(chosen.value()),
            Shown::Picture(pixels) => Ok(pixels.clone()),
        })
    }

    /// The picture's path or what was chosen instead, here or for the copy whose icon is shown;
    /// neither where nobody chose. A chosen file that no checkout has is still what was chosen.
    pub(crate) fn icon_choice(&self, project: &wire::Project) -> (Option<String>, Option<Value>) {
        match self.lent_choice(project) {
            Some(lent) => (lent.picture.clone(), lent.icon.clone()),
            None => (project.favicon_path.clone(), project.project_icon.clone()),
        }
    }
}
