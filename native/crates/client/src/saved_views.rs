//! Searches, filters and sort orders kept under a name on this device: the web app's
//! `SavedViewsMenu.tsx`. It knows nothing of what is filtered; each list brings its own filter.

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::store::Store;

/// The longest name of a saved view.
pub const VIEW_NAME: usize = 80;

/// What a list is narrowed and ordered by, as far as a view keeps it.
pub trait ViewFilter: Clone + Default + Serialize + DeserializeOwned + 'static {
    /// Whether both narrow and order the list alike.
    fn same_view(&self, other: &Self) -> bool;
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, bound(deserialize = "F: Default + Deserialize<'de>"))]
pub struct SavedView<F> {
    pub id: String,
    pub name: String,
    pub preferences: F,
}

/// Why a view cannot be named so, in the web app's words. With `renaming`, that view's own name
/// is free.
#[must_use]
pub fn view_name_error<F>(
    name: &str,
    views: &[SavedView<F>],
    renaming: Option<&str>,
) -> Option<&'static str> {
    let name = name.trim().to_lowercase();
    if name.is_empty() {
        Some("Enter a name for this view.")
    } else if name.chars().count() > VIEW_NAME {
        Some("Use 80 characters or fewer.")
    } else {
        { views.iter() }
            .any(|view| Some(view.id.as_str()) != renaming && view.name.to_lowercase() == name)
            .then_some("A view with this name already exists.")
    }
}

impl Store {
    /// The views kept in `file`; none when it cannot be read. Each is read by itself, so that
    /// one of a later version takes no other along.
    #[must_use]
    pub fn saved_views<F: ViewFilter>(&self, file: &str) -> Vec<SavedView<F>> {
        let kept = std::fs::read_to_string(self.folder().join(file));
        let read: Option<Vec<serde_json::Value>> =
            kept.ok().and_then(|kept| serde_json::from_str(&kept).ok());
        let views = read.into_iter().flatten();
        views
            .filter_map(|view| serde_json::from_value(view).ok())
            .collect()
    }

    /// Changes the views as the file has them now, and gives back all of them.
    ///
    /// # Errors
    /// When the file cannot be written.
    pub fn change_saved_views<F: ViewFilter>(
        &self,
        file: &str,
        change: impl FnOnce(&mut Vec<SavedView<F>>),
    ) -> std::io::Result<Vec<SavedView<F>>> {
        let _lock = self.hold_choices()?;
        let mut views = self.saved_views(file);
        change(&mut views);
        self.put_choice(file, &serde_json::to_vec(&views)?)?;
        Ok(views)
    }

    pub(crate) fn keep_json(&self, file: &str, value: &impl Serialize) -> std::io::Result<()> {
        let _lock = self.hold_choices()?;
        self.put_choice(file, &serde_json::to_vec(value)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_view_that_cannot_be_read_takes_no_other_along() {
        let folder = tempfile::tempdir().expect("a folder");
        let store = Store::new(folder.path());
        // The second is of a later version, with an order this one does not know.
        let kept = r#"[{"id":"1","name":"Mine","preferences":{"q":"lamp"}},
            {"id":"2","name":"Later","preferences":{"sort":"loudest"}}]"#;
        std::fs::write(folder.path().join("views.json"), kept).expect("written");
        let views = store.saved_views::<crate::pull_list::Filter>("views.json");
        let names: Vec<&str> = views.iter().map(|view| view.name.as_str()).collect();
        assert_eq!(names, ["Mine"]);
    }

    #[test]
    fn a_views_name_is_there_once_and_short() {
        let views = vec![SavedView {
            id: "1".to_owned(),
            name: "Mine".to_owned(),
            preferences: (),
        }];
        assert_eq!(
            view_name_error("  ", &views, None),
            Some("Enter a name for this view.")
        );
        assert_eq!(
            view_name_error("mine", &views, None),
            Some("A view with this name already exists.")
        );
        assert_eq!(view_name_error("mine", &views, Some("1")), None);
        assert_eq!(
            view_name_error(&"x".repeat(81), &views, None),
            Some("Use 80 characters or fewer.")
        );
    }
}
