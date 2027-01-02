//! The one list of the threads of every paired server, put together as the web app does it
//! (`partitionThreadList`, `packages/client-runtime/src/state/threadList.ts`). Each server's rows
//! come in the order it lists them alone; here they become one list, and the copy a thread left
//! behind when it was handed to another server gives way to the one that goes on there.

use std::collections::HashSet;
use std::sync::Arc;

use super::{Section, ThreadRow};

/// A row of the list: which server it is of, and what it says there. Two servers may both have a
/// thread of one id.
#[derive(Clone, Copy, Debug)]
pub struct Placed<'a> {
    pub server: &'a str,
    pub row: &'a Arc<ThreadRow>,
}

/// `lists` is each server's id (its environment's) with its rows, in the order its view has them.
/// `shown` is what the screen lists, such as the projects it is narrowed to.
pub fn merged<'a>(
    lists: impl IntoIterator<Item = (&'a str, &'a [Arc<ThreadRow>])>,
    shown: impl Fn(&str, &ThreadRow) -> bool,
) -> Vec<Placed<'a>> {
    let mut placed: Vec<Placed<'a>> = lists
        .into_iter()
        .flat_map(|(server, rows)| rows.iter().map(move |row| Placed { server, row }))
        .filter(|it| it.row.section != Section::Unlisted && shown(it.server, it.row))
        .collect();
    // It gives way only to a continuation that is listed itself, or neither would be.
    let listed: HashSet<(&str, &str)> = placed
        .iter()
        .map(|it| (it.server, it.row.id.as_str()))
        .collect();
    placed.retain(|it| {
        let goes_on = it.row.moved_to.as_ref();
        goes_on.is_none_or(|(server, thread)| !listed.contains(&(server.as_str(), thread.as_str())))
    });
    // Stable: what one server holds keeps the order it has alone.
    placed.sort_by(|a, b| super::before(a.row, b.row).then_with(|| a.server.cmp(b.server)));
    placed
}

impl ThreadRow {
    /// Whether it stands in the one list where `was`, the same thread's row before, stood: then
    /// only this row of the list is another.
    #[must_use]
    pub fn placed_as(&self, was: &Self) -> bool {
        // Named one by one, so that a new field has to be thought of here.
        let Self {
            id,
            title: _,
            project: _,
            model: _,
            provider: _,
            handed_off_from: _,
            access: _,
            plan_mode: _,
            selection: _,
            branch: _,
            cwd: _,
            worktree: _,
            turn_over: _,
            project_id,
            kin: _,
            listed: _,
            delegated: _,
            runs_under: _,
            asking: _,
            newest_ask: _,
            root: _,
            actions: _,
            issues: _,
            state: _,
            error: _,
            section,
            at: _,
            since: _,
            run: _,
            said: _,
            marks: _,
            used: _,
            facts: _,
            glance: _,
            pull: _,
            pulls: _,
            linked_pull: _,
            branch_pull: _,
            group,
            pinned,
            unsettled_at: _,
            unsettled_guessed: _,
            settled_at: _,
            moved_to,
            handoff: _,
            adopt_from: _,
            move_blocked: _,
            server_name: _,
            background: _,
            settled: _,
            retitling: _,
            retitling_since: _,
            menu: _,
            can_archive: _,
            can_mark_unread: _,
            snooze: _,
            goal: _,
            limited: _,
            may_be_snoozed: _,
            unadopted: _,
            pin_key,
            order,
            active_key,
            active_at,
            seen: _,
            pending: _,
            settles: _,
            snoozes: _,
            active_sort,
            made_sort,
            sent: _,
            stirred: _,
            created: _,
            written: _,
        } = self;
        // One that no list has stands nowhere.
        *id == was.id
            && *section == was.section
            && (*section == Section::Unlisted
                || *project_id == was.project_id
                    && *group == was.group
                    && *pinned == was.pinned
                    && *moved_to == was.moved_to
                    && *pin_key == was.pin_key
                    && *order == was.order
                    && *active_key == was.active_key
                    && *active_at == was.active_at
                    && *active_sort == was.active_sort
                    && *made_sort == was.made_sort)
    }
}

#[cfg(test)]
mod tests {
    use super::super::ThreadState;
    use super::*;

    #[test]
    fn a_row_stays_where_it_is_until_something_that_places_it_changes() {
        let was = ThreadRow::sample("one", "One", "talia", ThreadState::Working, 5);
        let but = |change: &dyn Fn(&mut ThreadRow)| {
            let mut row = was.clone();
            change(&mut row);
            row.placed_as(&was)
        };
        assert!(but(&|_| ()));
        assert!(but(&|row| "Another".clone_into(&mut row.title)));
        assert!(but(&|row| row.state = ThreadState::Completed));
        assert!(but(&|row| row.at += 1));
        let places: [&dyn Fn(&mut ThreadRow); 11] = [
            &|row| "two".clone_into(&mut row.id),
            &|row| "another".clone_into(&mut row.project_id),
            &|row| row.section = Section::Settled,
            &|row| row.pinned = !row.pinned,
            &|row| row.pin_key = Some("a".to_owned()),
            &|row| row.order += 1,
            &|row| row.active_sort.push('a'),
            &|row| row.made_sort.push('a'),
            &|row| row.active_key = Some("a".to_owned()),
            &|row| row.active_at = Some(1),
            &|row| row.moved_to = Some(("there".to_owned(), "one".to_owned())),
        ];
        for (at, change) in places.into_iter().enumerate() {
            assert!(!but(change), "change {at}");
        }
        // One that no list has.
        let mut hidden = was.clone();
        hidden.section = Section::Unlisted;
        let mut later = hidden.clone();
        later.order += 1;
        assert!(later.placed_as(&hidden));
        assert!(!hidden.placed_as(&was));
    }
}
