//! The icon of the group that "Edit group" is open on (`ThreadGroupDialog.tsx`,
//! `ThreadGroupIconEditor.tsx`).

use rune::TextEdit;
use serde_json::Value;
use talia_native_client::group_icon::{self, Draft, Kind};

use super::App;

pub struct IconEdit {
    draft: Draft,
    /// What the group has while nothing in the picker was touched.
    base: Option<Value>,
    /// The saved icon by name, which the picker keeps in sight.
    pub saved: Option<String>,
    pressed: bool,
    pub search: TextEdit,
    pub letters: TextEdit,
    /// An emoji typed or pasted, which goes before the one picked.
    pub custom: TextEdit,
    typed_before: (String, String),
}

impl IconEdit {
    /// `color` and `letters` are what the group's name gives.
    pub(crate) fn new(icon: Option<&Value>, color: usize, letters: String) -> Self {
        let draft = Draft::new(icon, color, letters);
        let offered = group_icon::picker().emojis.iter();
        let offered = (offered.flat_map(|one| &one.emojis)).any(|one| one.emoji == draft.emoji);
        let custom = if offered { "" } else { &draft.emoji };
        let saved = match icon.and_then(group_icon::Icon::of) {
            Some(group_icon::Icon::Lucide { name, .. }) => Some(name.to_owned()),
            _ => None,
        };
        Self {
            base: icon.cloned(),
            saved,
            pressed: false,
            search: TextEdit::new(""),
            letters: TextEdit::new(&draft.letters),
            custom: TextEdit::new(custom),
            typed_before: (draft.letters.clone(), custom.to_owned()),
            draft,
        }
    }

    /// The draft with what the fields hold.
    #[must_use]
    pub fn draft(&self) -> Draft {
        let mut draft = self.draft.clone();
        draft.letters.clone_from(&self.letters.text);
        let typed = self.custom.text.trim();
        if !typed.is_empty() {
            typed.clone_into(&mut draft.emoji);
        }
        draft
    }

    fn touched(&self) -> bool {
        let (letters, custom) = &self.typed_before;
        self.pressed || self.letters.text != *letters || self.custom.text != *custom
    }

    /// The icon to save, none for a group without one. The outer none: it cannot be saved yet.
    #[must_use]
    pub fn chosen(&self) -> Option<Option<Value>> {
        if !self.touched() {
            return Some(self.base.clone());
        }
        let draft = self.draft();
        // Only the kind that is shown has to be right.
        draft.icon().map(Some)
    }

    fn remove(&mut self) {
        self.base = None;
        self.pressed = false;
        self.typed_before = (self.letters.text.clone(), self.custom.text.clone());
    }
}

impl App {
    fn icon_edit(&mut self) -> Option<&mut IconEdit> {
        let dialog = self.groups.dialog.as_mut().filter(|it| !it.busy());
        dialog?.icon.as_mut()
    }

    /// A press in the picker.
    pub fn pick_group_icon(&mut self, pick: impl FnOnce(&mut Draft)) {
        if let Some(edit) = self.icon_edit() {
            pick(&mut edit.draft);
            edit.pressed = true;
        }
    }

    pub fn group_icon_kind(&mut self, at: usize) {
        let kind = [Kind::Lucide, Kind::Emoji, Kind::Monogram];
        if let Some(&kind) = kind.get(at) {
            self.pick_group_icon(|draft| draft.kind = kind);
        }
    }

    /// An emoji of the grid, which takes the place of one typed.
    pub fn pick_group_emoji(&mut self, emoji: &str) {
        if let Some(edit) = self.icon_edit() {
            edit.custom = TextEdit::new("");
        }
        self.pick_group_icon(|draft| emoji.clone_into(&mut draft.emoji));
    }

    pub fn remove_group_icon(&mut self) {
        if let Some(edit) = self.icon_edit() {
            edit.remove();
        }
    }

    pub(crate) fn group_icon_search(&mut self) -> &mut TextEdit {
        match self.groups.dialog.as_mut().and_then(|it| it.icon.as_mut()) {
            Some(edit) => &mut edit.search,
            None => &mut self.nowhere,
        }
    }

    pub(crate) fn group_icon_letters(&mut self) -> &mut TextEdit {
        match self.groups.dialog.as_mut().and_then(|it| it.icon.as_mut()) {
            Some(edit) => &mut edit.letters,
            None => &mut self.nowhere,
        }
    }

    pub(crate) fn group_icon_custom(&mut self) -> &mut TextEdit {
        match self.groups.dialog.as_mut().and_then(|it| it.icon.as_mut()) {
            Some(edit) => &mut edit.custom,
            None => &mut self.nowhere,
        }
    }
}
