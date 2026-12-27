//! The draft of the icon picker (`ProjectIconPickerDialog`), and the choosing of an icon.

use rune::TextEdit;
use serde_json::Value;
use talia_native_client::project_setup::icon::{self, Chosen};

use super::super::Main;
use crate::app::notices::Notice;
use crate::app::project_copies::is_outside;

/// What the picker's three tabs choose.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    Icons,
    Emoji,
    Monogram,
}

pub struct Picker {
    pub project: String,
    pub tab: Tab,
    /// The Lucide icon's name.
    pub name: String,
    /// The one the project has, which stays shown at the top.
    pub saved: Option<String>,
    pub color: String,
    pub letters: TextEdit,
    pub emoji: String,
    /// What was written instead of picking an emoji of the grid.
    pub custom: TextEdit,
    /// The emoji of the grid that emptying `custom` goes back to.
    pub picked: String,
    pub query: TextEdit,
}

const FIRST_ICON: &str = "folder-code";
const FIRST_EMOJI: &str = "💻";

impl Picker {
    fn new(project: &str, title: &str, chosen: Option<&Chosen>) -> Self {
        let color = match chosen {
            Some(Chosen::Lucide { color, .. } | Chosen::Monogram { color, .. }) => color.clone(),
            _ => icon::color(title).to_owned(),
        };
        let (name, saved) = match chosen {
            Some(Chosen::Lucide { name, .. }) => (name.clone(), Some(name.clone())),
            _ => (FIRST_ICON.to_owned(), None),
        };
        let letters = match chosen {
            Some(Chosen::Monogram { text, .. }) => text.clone(),
            _ => icon::monogram(title),
        };
        let emoji = match chosen {
            Some(Chosen::Emoji(emoji)) => emoji.clone(),
            _ => FIRST_EMOJI.to_owned(),
        };
        let tab = match chosen {
            Some(Chosen::Emoji(_)) => Tab::Emoji,
            Some(Chosen::Monogram { .. }) => Tab::Monogram,
            _ => Tab::Icons,
        };
        Self {
            project: project.to_owned(),
            tab,
            name,
            saved,
            color,
            letters: TextEdit::new(&letters),
            custom: TextEdit::new(if in_grid(&emoji) { "" } else { &emoji }),
            picked: if in_grid(&emoji) {
                emoji.clone()
            } else {
                String::new()
            },
            emoji,
            query: TextEdit::new(""),
        }
    }

    /// The letters as they would be saved.
    fn monogram(&self) -> String {
        self.letters.text.trim().to_uppercase()
    }

    /// What Save would give the project; none while the letters or the emoji are not right.
    #[must_use]
    pub fn chosen(&self) -> Option<Chosen> {
        match self.tab {
            Tab::Icons => Some(Chosen::Lucide {
                name: self.name.clone(),
                color: self.color.clone(),
            }),
            Tab::Emoji => icon::first_emoji(&self.emoji).map(Chosen::Emoji),
            Tab::Monogram => {
                let text = self.monogram();
                icon::valid_monogram(&text).then(|| Chosen::Monogram {
                    text,
                    color: self.color.clone(),
                })
            }
        }
    }

    pub fn pick_emoji(&mut self, emoji: &str) {
        self.custom.replace_text(String::new());
        emoji.clone_into(&mut self.picked);
        emoji.clone_into(&mut self.emoji);
    }

    /// Follows what is written in the field of the emoji.
    pub fn typed_emoji(&mut self) {
        let written = self.custom.text.trim();
        self.emoji = if written.is_empty() {
            self.picked.clone()
        } else {
            icon::first_emoji(written).unwrap_or_else(|| written.to_owned())
        };
    }
}

fn in_grid(emoji: &str) -> bool {
    use talia_native_client::project_setup::offered::EMOJI_CATEGORIES;
    let mut all = EMOJI_CATEGORIES.iter().flat_map(|(_, all)| all.iter());
    all.any(|(one, _)| *one == emoji)
}

impl Main {
    /// Opens the picker for the project whose page is open.
    pub fn open_icon_picker(&mut self) {
        let Some((_, project)) = self.project_page() else {
            return;
        };
        let (_, icon) = self.icon_choice(project);
        let chosen = icon.as_ref().and_then(Chosen::read);
        let picker = Picker::new(&project.id, &project.title, chosen.as_ref());
        self.close_choice();
        self.project_setup.picker = Some(picker);
    }

    #[must_use]
    pub fn icon_picker(&self) -> Option<&Picker> {
        self.project_setup.picker.as_ref()
    }

    pub fn icon_picker_mut(&mut self) -> Option<&mut Picker> {
        self.project_setup.picker.as_mut()
    }

    pub fn close_icon_picker(&mut self) {
        self.project_setup.picker = None;
    }

    pub fn save_icon(&mut self) {
        let Some(picker) = &self.project_setup.picker else {
            return;
        };
        let Some(chosen) = picker.chosen() else {
            return;
        };
        let project = picker.project.clone();
        self.project_setup.picker = None;
        self.give_icon(&project, None, Some(&chosen));
    }

    /// Takes away what was chosen.
    pub fn reset_icon(&mut self) {
        let Some((_, project)) = self.project_page() else {
            return;
        };
        let (id, scratch) = (project.id.clone(), self.is_scratch(project));
        let chosen = icon::unchosen(scratch);
        self.give_icon(&id, None, chosen.as_ref());
    }

    /// Gives every machine that has the project the icon it is drawn with here, also where another
    /// machine's is.
    pub fn use_icon_everywhere(&mut self) {
        let Some((_, project)) = self.project_page() else {
            return;
        };
        let id = project.id.clone();
        // As it is, also when a newer server keeps what this app cannot read.
        let (picture, icon) = self.icon_choice(project);
        match picture {
            Some(path) if is_outside(&path) => {
                let picked = self.lent_choice(project);
                let picked = picked.and_then(|lent| lent.picked.clone());
                if !self.still_giving_icon() {
                    self.spread_picture(&id, path, picked);
                }
            }
            picture => self.change_icon(&id, picture, icon),
        }
    }

    pub(crate) fn give_icon(
        &mut self,
        project: &str,
        picture: Option<&str>,
        chosen: Option<&Chosen>,
    ) {
        self.change_icon(
            project,
            picture.map(str::to_owned),
            chosen.map(Chosen::value),
        );
    }

    fn change_icon(&mut self, project: &str, picture: Option<String>, icon: Option<Value>) {
        if !self.still_giving_icon() {
            self.give_icon_to(project, picture, icon);
        }
    }

    /// One change of the icon is on its way at a time, which is said.
    fn still_giving_icon(&mut self) -> bool {
        let giving = self.giving_icon();
        if giving {
            self.notify(Notice::warning("The last icon is still being saved"));
        }
        giving
    }

    /// What the server answered for this picture before may not hold now.
    pub(crate) fn forget_project_picture(&mut self, project: &str, picture: Option<&str>) {
        let found = { self.view.shell.projects.iter() }.find(|one| one.id == project);
        if let Some(mut found) = found.map(|one| (**one).clone()) {
            found.favicon_path = picture.map(str::to_owned);
            self.project_setup.pictures.forget(&found);
        }
    }
}
