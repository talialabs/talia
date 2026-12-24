//! Pinned machines. One pin counts in every list of machines: the usage page's, "Run on" of a new
//! thread, the list at the foot of the sidebar (which is this app's list of saved machines) and the
//! preferences of load balancing (`useEnvironmentPin.ts`, `orderPinnedEnvironmentsFirst`).

use rune::Tx;
use serde_json::Value;

use super::{App, Main};

/// The pinned machines, as the web app keeps them among its connections (`pinnedEnvironmentIds`).
const PINNED: &str = "pinnedEnvironmentIds";

/// `kept` with `id` among the pinned or not.
fn pinned_with(kept: &Value, id: &str, pinned: bool) -> Value {
    let mut ids: Vec<&str> = (kept.as_array().into_iter().flatten())
        .filter_map(Value::as_str)
        .filter(|one| *one != id)
        .collect();
    if pinned {
        ids.push(id);
    }
    if ids.is_empty() {
        Value::Null
    } else {
        ids.into()
    }
}

/// Whether the line under the pinned machines stands above row `index`: the first that is not
/// pinned, with only pinned ones over it (`isPinnedSectionBoundary`).
pub(crate) fn boundary(pinned: impl IntoIterator<Item = bool>, index: usize) -> bool {
    let mut rows = pinned.into_iter();
    index > 0 && rows.by_ref().take(index).all(|one| one) && rows.next() == Some(false)
}

/// `items` with the pinned ones first, each part in the order it had
/// (`orderPinnedEnvironmentsFirst`).
pub(crate) fn pinned_first<T>(items: &mut [T], pinned: &[String], id: impl Fn(&T) -> &str) {
    items.sort_by_key(|one| !pinned.iter().any(|held| held == id(one)));
}

/// The machine after `current` in the order the list shows them.
pub(super) fn next_shown<'a>(
    mut by_name: Vec<&'a str>,
    pinned: &[String],
    current: Option<&str>,
) -> Option<&'a str> {
    pinned_first(&mut by_name, pinned, |id| id);
    let here = { by_name.iter() }
        .position(|id| Some(*id) == current)
        .unwrap_or(0);
    by_name.get((here + 1) % by_name.len().max(1)).copied()
}

impl App {
    /// Pins a machine, or unpins it.
    pub fn pin_machine(&mut self, id: &str, pinned: bool) {
        if let Some(main) = self.main_mut() {
            main.change_preference(PINNED, |kept| pinned_with(&kept, id, pinned));
        }
    }

    /// The web app's pin shortcut (`thread.pin`) on the row of a list of machines that has the
    /// keyboard (`handleHighlightedPinKeyDown`). False where no such row has it.
    pub(super) fn pin_highlighted_machine(&mut self, tx: &Tx) -> bool {
        let Some(id) = tx.focused().and_then(|key| {
            let run_on = key.strip_prefix("run-on:").filter(|id| *id != "auto");
            run_on
                .or_else(|| key.strip_prefix("usage-machine-"))
                .or_else(|| key.strip_prefix("environment:"))
                .or_else(|| key.strip_prefix("machine-pin:"))
        }) else {
            return false;
        };
        let id = id.to_owned();
        if !tx.key_repeat()
            && let Some(main) = self.main()
        {
            let pinned = main.machine_pinned(&id);
            self.pin_machine(&id, !pinned);
        }
        true
    }

    /// A machine that is forgotten loses its pin. A pin that stays is of no machine, and hurts
    /// nothing.
    pub(super) fn unpin_forgotten(&self, id: &str) {
        let _ = self
            .store
            .change_device(PINNED, |kept| pinned_with(&kept, id, false));
    }
}

impl Main {
    #[must_use]
    pub fn machine_pinned(&self, id: &str) -> bool {
        self.pinned_machines().iter().any(|one| one == id)
    }

    #[must_use]
    pub fn pinned_machines(&self) -> Vec<String> {
        let kept = self.device().value(PINNED);
        let ids = kept.as_array().into_iter().flatten();
        ids.filter_map(Value::as_str).map(str::to_owned).collect()
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_next_machine_by_key_is_the_next_one_shown() {
        let pinned = ["cellar".to_owned()];
        let next = |current| super::next_shown(vec!["attic", "barn", "cellar"], &pinned, current);
        // Shown: cellar, attic, barn.
        assert_eq!(next(Some("cellar")), Some("attic"));
        assert_eq!(next(Some("attic")), Some("barn"));
        assert_eq!(next(Some("barn")), Some("cellar"));
    }

    #[test]
    fn the_line_stands_once_under_the_pinned_rows() {
        let at = |rows: &[bool]| {
            (0..rows.len())
                .filter(|index| super::boundary(rows.iter().copied(), *index))
                .collect::<Vec<_>>()
        };
        assert_eq!(at(&[true, true, false, false]), [2]);
        assert!(at(&[false, false, true]).is_empty());
        assert!(at(&[true, true]).is_empty());
        assert_eq!(at(&[true, false, true, false]), [1]);
    }
}
