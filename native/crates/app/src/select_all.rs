//! "Select All" in the system's menus of a right press, as every page of T3 Code has it: Rune leaves
//! it out of a field's menu on a Mac, and out of the menu of chosen words everywhere.

use rune::{El, PopupEntry, PopupItem, PopupMenu, SelectionMenuContext, Tx};

use crate::app::App;

/// Rune's own name for it in a field's menu, which selects what is in the field.
const IN_FIELD: &str = "select-all";
const IN_TEXT: &str = "select-all-text";

fn entry(id: &str) -> PopupItem {
    PopupItem::new(id, rune::labels::label(rune::Label::SelectAll))
}

/// A field's menu, with the entry after "Paste" where Rune gave none.
pub(crate) fn in_field(menu: PopupMenu) -> PopupMenu {
    if menu.find(IN_FIELD).is_some() || menu.find("paste").is_none() {
        return menu;
    }
    let mut with = PopupMenu::new();
    for one in menu.entries().iter().cloned() {
        with = match one {
            PopupEntry::Item(item) => {
                let last = item.id() == "paste";
                let with = with.item(item);
                if last {
                    with.item(entry(IN_FIELD))
                } else {
                    with
                }
            }
            PopupEntry::Submenu {
                title,
                menu,
                enabled,
            } => with.submenu_enabled(title, menu, enabled),
            _ => with.separator(),
        };
    }
    with
}

pub(crate) trait SelectAll {
    /// One selection over all texts in this element, whose key is `key`, and "Select All" in the
    /// menu of chosen words: also those that are not drawn.
    fn one_selection(self, key: &'static str) -> Self;
}

impl SelectAll for El {
    fn one_selection(self, key: &'static str) -> El {
        self.selection_group(true).selection_menu(
            |_: &App, _: &SelectionMenuContext, menu: PopupMenu| {
                if menu.find("copy").is_some() {
                    menu.item(entry(IN_TEXT))
                } else {
                    menu
                }
            },
            move |_: &mut App, id: &str, menu: &SelectionMenuContext, tx: &mut Tx| {
                if id == IN_TEXT
                    && let Some(path) = up_to(menu.target_path(), key)
                {
                    tx.select_all_text(path);
                }
            },
        )
    }
}

/// The path of the element `key` that `path` is in. Two panes may each have one of that key.
fn up_to<'a>(path: &'a str, key: &str) -> Option<&'a str> {
    let mut end = 0;
    for part in path.split('/') {
        end += part.len();
        if part == key {
            return path.get(..end);
        }
        end += 1;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(menu: &PopupMenu) -> Vec<&str> {
        let ids = menu.entries().iter().map(|one| match one {
            PopupEntry::Item(item) => item.id(),
            PopupEntry::Submenu { title, .. } => title,
            _ => "-",
        });
        ids.collect()
    }

    #[test]
    fn a_fields_menu_has_it_once_after_paste() {
        let menu = PopupMenu::new()
            .item(PopupItem::new("copy", "Copy"))
            .item(PopupItem::new("paste", "Paste"))
            .separator()
            .item(PopupItem::new("spellcheck", "Spellcheck"))
            .submenu("Languages", PopupMenu::new());
        let with = in_field(menu);
        let all = [
            "copy",
            "paste",
            "select-all",
            "-",
            "spellcheck",
            "Languages",
        ];
        assert_eq!(ids(&with), all);
        assert_eq!(ids(&in_field(with)), all);
    }

    #[test]
    fn the_texts_are_those_of_the_pane_pressed_in() {
        assert_eq!(up_to("a/two/rows/m1/text", "rows"), Some("a/two/rows"));
        assert_eq!(up_to("rows/m1", "rows"), Some("rows"));
        assert_eq!(up_to("a/arrows/m1", "rows"), None);
    }
}
