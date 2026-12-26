//! One icon for all copies of a project. Each server finds the icon in its own checkout, so an old
//! checkout has an old logo: here every copy is drawn with the icon of the newest file among them,
//! and one that somebody chose for a copy goes before those that were only found. The copies are
//! those at the same folder of the repository, as the lists group them (`shell::groups`); none is
//! changed on its server.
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
use super::project_copies::{is_kept, is_outside, picture_name};
use super::project_setup::Found;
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
    pixels: Option<Pixels>,
    /// What was chosen for the other copy; neither where its picture was only found.
    picture: Option<String>,
    icon: Option<Value>,
}

impl PartialEq for Lent {
    fn eq(&self, other: &Self) -> bool {
        let drawn = |one: &Self| one.pixels.as_ref().map(Pixels::signature);
        drawn(self) == drawn(other)
            && (&self.of, &self.picture, &self.icon) == (&other.of, &other.picture, &other.icon)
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

/// One icon that somebody chose, on one machine or on several.
#[derive(PartialEq)]
enum Choice<'a> {
    Icon(Chosen),
    /// A picture by its path, and the machine where that is a path of one disk.
    Picture(&'a str, Option<&'a str>),
}

/// Whether the path is a picture of one machine only.
fn is_of_one(path: &str) -> bool {
    is_outside(path) && !is_kept(path)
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

    /// Whether the picture that was chosen for it is the one that was found: a checkout without
    /// that file has its automatic icon. `None` while its server has not said.
    fn holds(&self) -> Option<bool> {
        let source = self.found?.version.source.as_deref()?;
        Some(picture_name(source) == picture_name(self.picture()?))
    }

    /// What was chosen, if it is there.
    fn choice(&self) -> Option<Choice<'a>> {
        if let Some(icon) = self.icon() {
            return Some(Choice::Icon(icon));
        }
        let path = self.picture()?;
        let of = is_of_one(path).then_some(self.member.server);
        (self.holds() == Some(true)).then_some(Choice::Picture(picture_name(path), of))
    }

    /// The picture nobody chose.
    fn automatic(&self) -> Option<Found<'a>> {
        let own = self.picture().is_none() || self.holds() == Some(false);
        self.found.filter(|_| self.icon().is_none() && own)
    }

    fn lent(&self, found: Option<Found<'a>>, to: &Twin<'_>) -> Lent {
        let choice = self.choice();
        Lent {
            of: to.project().favicon_path.clone(),
            pixels: found.map(|one| one.pixels.clone()),
            picture: match &choice {
                Some(Choice::Picture(..)) => self.project().favicon_path.clone(),
                _ => None,
            },
            icon: match &choice {
                Some(Choice::Icon(_)) => self.project().project_icon.clone(),
                _ => None,
            },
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
    all.max_by(|(_, one), (_, other)| newer(one.version, other.version))
}

/// The icon `to` is drawn with instead of its own, of the copies in `from`.
fn lend<'a>(to: &Twin<'a>, from: &[Twin<'a>]) -> Option<Lent> {
    let holders = |wanted: &Choice<'a>| {
        let all = from.iter().copied();
        let all = all.filter(|one| one.choice().as_ref() == Some(wanted));
        newest(all.filter_map(|one| Some((one, one.found?))))
    };
    if to.icon().is_some() {
        return None;
    }
    if let Some(path) = to.picture() {
        let of = is_of_one(path).then_some(to.member.server);
        if let Some((one, found)) = holders(&Choice::Picture(picture_name(path), of)) {
            let own = to.holds() == Some(true) && found.version.changed_at.is_none();
            return (!own).then(|| one.lent(Some(found), to));
        }
        // Its own stays until its server has said which file that is.
        if to.found.is_some() && to.holds().is_none() {
            return None;
        }
    }
    let mut choices: Vec<(Choice<'a>, Twin<'a>)> = Vec::new();
    for one in from {
        if let Some(choice) = one.choice()
            && !choices.iter().any(|(known, _)| *known == choice)
        {
            choices.push((choice, *one));
        }
    }
    match &choices[..] {
        [(Choice::Icon(_), one)] => return Some(one.lent(None, to)),
        [(choice, _)] => {
            let (one, found) = holders(choice)?;
            return Some(one.lent(Some(found), to));
        }
        _ => {}
    }
    let automatic = { from.iter() }.filter_map(|one| Some((*one, one.automatic()?)));
    let (one, found) = newest(automatic)?;
    found.version.changed_at?;
    Some(one.lent(Some(found), to))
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

    /// What the project is drawn with; none stands for the letters of its name.
    pub(crate) fn shown_icon(&self, project: &wire::Project) -> Option<Shown<'_>> {
        let lent = self.lent_icon(project);
        let icon = lent.map_or(&project.project_icon, |lent| &lent.icon);
        if let Some(chosen) = icon.as_ref().and_then(Chosen::read) {
            return Some(Shown::Chosen(chosen));
        }
        let lent = lent.and_then(|lent| lent.pixels.as_ref());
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
        match self.lent_icon(project) {
            Some(lent) if lent.picture.is_some() || lent.icon.is_some() => {
                (lent.picture.clone(), lent.icon.clone())
            }
            _ => (project.favicon_path.clone(), project.project_icon.clone()),
        }
    }
}
