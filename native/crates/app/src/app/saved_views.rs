//! The saved views of a list, whichever list it is: the state, and what its menu and dialog do.
//! A page brings [`ViewsPage`]; `saved_views_view` draws it.

use crate::app::notices::Notice;
use rune::TextEdit;
use talia_native_client::saved_views::{self, SavedView, ViewFilter};
use talia_native_client::store::Store;
use talia_native_client::time::Millis;

use crate::app::Main;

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

    #[must_use]
    pub fn editor(&self) -> Option<&Editor> {
        self.editor.as_ref()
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

    fn keep(&mut self, file: &str, list: Vec<SavedView<F>>) -> std::io::Result<()> {
        if let Some(store) = &self.store {
            store.keep_saved_views(file, &list)?;
        }
        self.list = list;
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
        let saved = V::saved_mut(self);
        saved.name = TextEdit::new(&name);
        saved.editor = Some(Editor { renaming });
    }

    pub fn close_view_dialog<V: ViewsPage>(&mut self) {
        V::saved_mut(self).editor = None;
    }

    /// The button "Save" of the dialog. `now` makes the new view's id.
    pub fn save_view<V: ViewsPage>(&mut self, now: Millis) {
        let current = V::current(self).clone();
        let saved = V::saved(self);
        let Some(editor) = &saved.editor else {
            return;
        };
        let name = saved.name.text.trim().to_owned();
        let renaming = editor.renaming.clone();
        if saved_views::view_name_error(&name, &saved.list, renaming.as_deref()).is_some() {
            return;
        }
        let mut list = saved.list.clone();
        let id = match renaming {
            Some(id) => {
                let Some(view) = list.iter_mut().find(|view| view.id == id) else {
                    return;
                };
                view.name = name;
                id
            }
            None => {
                let mut number = 0;
                let id = loop {
                    let id = format!("view-{now}-{number}");
                    if !list.iter().any(|view| view.id == id) {
                        break id;
                    }
                    number += 1;
                };
                list.push(SavedView {
                    id: id.clone(),
                    name,
                    preferences: current,
                });
                id
            }
        };
        if self.keep_views::<V>(list) {
            let saved = V::saved_mut(self);
            saved.chosen = Some(id);
            saved.editor = None;
        }
    }

    /// The chosen view takes what the list shows now.
    pub fn update_view<V: ViewsPage>(&mut self) {
        V::close_menu(self);
        let current = V::current(self).clone();
        let saved = V::saved(self);
        let chosen = saved.chosen.as_deref();
        let mut list = saved.list.clone();
        if let Some(view) = list
            .iter_mut()
            .find(|view| Some(view.id.as_str()) == chosen)
        {
            view.preferences = current;
            self.keep_views::<V>(list);
        }
    }

    pub fn delete_view<V: ViewsPage>(&mut self) {
        V::close_menu(self);
        let saved = V::saved(self);
        let chosen = saved.chosen.clone();
        let mut list = saved.list.clone();
        list.retain(|view| Some(&view.id) != chosen.as_ref());
        if self.keep_views::<V>(list) {
            let current = V::current(self).clone();
            let saved = V::saved_mut(self);
            saved.chosen = None;
            saved.follow(&current);
        }
    }

    /// False when they could not be written; then they stay as they were.
    fn keep_views<V: ViewsPage>(&mut self, list: Vec<SavedView<V::Filter>>) -> bool {
        match V::saved_mut(self).keep(V::FILE, list) {
            Ok(()) => true,
            Err(error) => {
                self.notify(Notice::error(V::WORDS.failed).text(error.to_string()));
                false
            }
        }
    }
}
