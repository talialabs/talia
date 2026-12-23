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
