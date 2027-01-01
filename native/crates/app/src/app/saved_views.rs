//! The saved views of a list, whichever list it is: the state, and what its menu and dialog do.
//! A page brings [`ViewsPage`]; `saved_views_view` draws it.

use crate::app::notices::Notice;
use rune::TextEdit;
use talia_native_client::saved_views::{self, SavedView, ViewFilter};
use talia_native_client::store::Store;
use talia_native_client::time::Millis;

use crate::app::Main;
use crate::app::pages::Page;

/// The web app's sentences that name the list.
pub struct Words {
    /// "Saved issue views"
    pub saved: &'static str,
    /// "Save issue view"
    pub save: &'static str,
    /// "Rename issue view"
    pub rename: &'static str,
    /// "Could not save issue views"
    pub failed: &'static str,
    /// An example in the empty field of a name.
    pub placeholder: &'static str,
}

/// A list page with saved views.
pub trait ViewsPage: 'static {
    type Filter: ViewFilter;
    const WORDS: Words;
    /// The file the views are kept in.
    const FILE: &'static str;
    /// The page with the list.
    const PAGE: Page;

    fn saved(main: &Main) -> &SavedViews<Self::Filter>;
    fn saved_mut(main: &mut Main) -> &mut SavedViews<Self::Filter>;
    /// What the list shows now.
    fn current(main: &Main) -> &Self::Filter;
    /// Narrows the list as a view says.
    fn apply(main: &mut Main, filter: Self::Filter);
    /// What a new view's name starts as; empty for none.
    fn suggested_name(main: &Main) -> &'static str;
    fn menu_open(main: &Main) -> bool;
    fn toggle_menu(main: &mut Main);
    fn close_menu(main: &mut Main);
}

/// The dialog that names a view; with `renaming`, one there already is.
#[derive(Debug, Default)]
pub struct Editor {
    pub renaming: Option<String>,
}

pub struct SavedViews<F> {
    list: Vec<SavedView<F>>,
    /// The view that was picked, or last matched what the list shows.
    chosen: Option<String>,
    editor: Option<Editor>,
    /// The view whose deletion is asked about.
    deleting: Option<String>,
    /// What the list showed when that was opened.
    asked: Option<F>,
    /// The field of a view's name.
    pub name: TextEdit,
    /// Where the views are kept.
    store: Option<Store>,
}

impl<F> Default for SavedViews<F> {
    fn default() -> Self {
        Self {
            list: Vec::new(),
            chosen: None,
            editor: None,
            deleting: None,
            asked: None,
            name: TextEdit::default(),
            store: None,
        }
    }
}

impl<F: ViewFilter> SavedViews<F> {
    #[must_use]
    pub fn list(&self) -> &[SavedView<F>] {
        &self.list
    }

    /// The chosen view, and whether the list is now narrowed otherwise than it says.
    #[must_use]
    pub fn chosen(&self, current: &F) -> Option<(&SavedView<F>, bool)> {
        let id = self.chosen.as_deref()?;
        let view = self.list.iter().find(|view| view.id == id)?;
        Some((view, !view.preferences.same_view(current)))
    }

    /// Without a chosen view, one that says what the list shows is it. To be called whenever the
    /// filter changes.
    pub fn follow(&mut self, current: &F) {
        if self.chosen(current).is_none() {
            let matching = { self.list.iter() }.find(|view| view.preferences.same_view(current));
            self.chosen = matching.map(|view| view.id.clone());
        }
    }

    /// Takes up the views kept in `file` of the app's folder.
    pub fn load(&mut self, store: Store, file: &str, current: &F) {
        self.list = store.saved_views(file);
        self.store = Some(store);
        self.follow(current);
    }

    /// Reads the views anew; the chosen one stays chosen while it is there.
    pub(super) fn take_up(&mut self, store: &Store, file: &str, current: &F) {
        self.list = store.saved_views(file);
        let chosen = self.chosen.take();
        self.chosen = chosen.filter(|id| self.list.iter().any(|view| view.id == *id));
        self.follow(current);
    }

    fn keep(
        &mut self,
        file: &str,
        change: impl FnOnce(&mut Vec<SavedView<F>>),
    ) -> std::io::Result<()> {
        match &self.store {
            Some(store) => self.list = store.change_saved_views(file, change)?,
            None => change(&mut self.list),
        }
        Ok(())
    }
}

impl Main {
    /// Narrows the list as a saved view says.
    pub fn apply_view<V: ViewsPage>(&mut self, id: &str) {
        V::close_menu(self);
        let saved = V::saved_mut(self);
        let Some(view) = saved.list.iter().find(|view| view.id == id) else {
            return;
        };
        let wanted = view.preferences.clone();
        saved.chosen = Some(id.to_owned());
        V::apply(self, wanted);
    }

    /// Opens the dialog for a new view, or with `rename` for the chosen one.
    pub fn name_view<V: ViewsPage>(&mut self, rename: bool) {
        V::close_menu(self);
        let chosen = rename
            .then(|| V::saved(self).chosen(V::current(self)))
            .flatten();
        let (renaming, name) = match chosen {
            Some((view, _)) => (Some(view.id.clone()), view.name.clone()),
            None => (None, V::suggested_name(self).to_owned()),
        };
        let current = V::current(self).clone();
        let saved = V::saved_mut(self);
        saved.asked = Some(current);
        saved.name = TextEdit::new(&name);
        saved.editor = Some(Editor { renaming });
    }

    /// The dialog that names a view, while its page is in front. Elsewhere it waits.
    #[must_use]
    pub fn view_editor<V: ViewsPage>(&self) -> Option<&Editor> {
        let editor = V::saved(self).editor.as_ref();
        editor.filter(|_| self.page() == Some(V::PAGE))
    }

    pub fn close_view_dialog<V: ViewsPage>(&mut self) {
        V::saved_mut(self).editor = None;
    }

    /// The button "Save" of the dialog. `now` makes the new view's id.
    pub fn save_view<V: ViewsPage>(&mut self, now: Millis) {
        let saved = V::saved(self);
        let (Some(editor), Some(asked)) = (&saved.editor, saved.asked.clone()) else {
            return;
        };
        let name = saved.name.text.trim().to_owned();
        let renaming = editor.renaming.clone();
        if saved_views::view_name_error(&name, &saved.list, renaming.as_deref()).is_some() {
            return;
        }
        let id = match &renaming {
            Some(id) => id.clone(),
            None => {
                let mut number = 0;
                loop {
                    let id = format!("view-{now}-{number}");
                    if !saved.list.iter().any(|view| view.id == id) {
                        break id;
                    }
                    number += 1;
                }
            }
        };
        let new = renaming.is_none().then(|| SavedView {
            id: id.clone(),
            name: name.clone(),
            preferences: asked,
        });
        let of = id.clone();
        if self.keep_views::<V>(move |list| match new {
            Some(view) => list.push(view),
            None => {
                if let Some(view) = list.iter_mut().find(|view| view.id == of) {
                    view.name = name;
                }
            }
        }) {
            let saved = V::saved_mut(self);
            saved.chosen = Some(id);
            saved.editor = None;
        }
    }

    /// The chosen view takes what the list shows now.
    pub fn update_view<V: ViewsPage>(&mut self) {
        V::close_menu(self);
        let current = V::current(self).clone();
        let Some(chosen) = V::saved(self).chosen.clone() else {
            return;
        };
        self.keep_views::<V>(move |list| {
            if let Some(view) = list.iter_mut().find(|view| view.id == chosen) {
                view.preferences = current;
            }
        });
    }

    /// "Delete view": asks about the chosen one first.
    pub fn ask_delete_view<V: ViewsPage>(&mut self) {
        V::close_menu(self);
        let saved = V::saved_mut(self);
        saved.deleting.clone_from(&saved.chosen);
    }

    /// The view that is asked about, while it is there and its page is in front.
    #[must_use]
    pub fn view_deleting<V: ViewsPage>(&self) -> Option<&SavedView<V::Filter>> {
        let saved = V::saved(self);
        let id = saved.deleting.as_ref()?;
        let view = saved.list.iter().find(|view| view.id == *id);
        view.filter(|_| self.shows_views::<V>())
    }

    /// Its list is in front, and no settings stand in its place.
    fn shows_views<V: ViewsPage>(&self) -> bool {
        self.page() == Some(V::PAGE) && self.settings_page().is_none()
    }

    /// The question goes with its page. True when one was taken away.
    pub(super) fn drop_unseen_view<V: ViewsPage>(&mut self) -> bool {
        !self.shows_views::<V>() && V::saved_mut(self).deleting.take().is_some()
    }

    pub fn keep_view<V: ViewsPage>(&mut self) {
        V::saved_mut(self).deleting = None;
    }

    /// The question was agreed to, for the view that was drawn in it.
    pub fn delete_view<V: ViewsPage>(&mut self, id: &str) {
        self.keep_view::<V>();
        let gone = id.to_owned();
        if self.keep_views::<V>(move |list| list.retain(|view| view.id != gone)) {
            let current = V::current(self).clone();
            let saved = V::saved_mut(self);
            saved.chosen.take_if(|chosen| chosen == id);
            saved.follow(&current);
        }
    }

    /// False when they could not be written; then they stay as they were.
    fn keep_views<V: ViewsPage>(
        &mut self,
        change: impl FnOnce(&mut Vec<SavedView<V::Filter>>),
    ) -> bool {
        match V::saved_mut(self).keep(V::FILE, change) {
            Ok(()) => true,
            Err(error) => {
                self.notify(Notice::error(V::WORDS.failed).text(error.to_string()));
                false
            }
        }
    }
}
