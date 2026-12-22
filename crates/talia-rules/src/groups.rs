//! Thread groups, as launches and forks make them
//! (`orchestration-v2/threadGroups.ts`).

use std::sync::LazyLock;

use regex::Regex;
use talia_contracts::ThreadGroup;
use talia_model::Thread;
use talia_prims::js;
use unicode_segmentation::UnicodeSegmentation;

use crate::sessions::is_listed_thread_lineage;

const NAME_MAX_LENGTH: usize = 80;

/// False for a thread that lists show under another thread or run
/// (`canShareGroup`).
#[must_use]
pub fn can_share_group(thread: &Thread) -> bool {
    is_listed_thread_lineage(&thread.lineage)
        && !matches!(thread.delegated_from, Some(Some(_)))
        && !matches!(thread.workflow_run, Some(Some(_)))
}

/// A new group for an ungrouped thread and the thread made from it, named after
/// it. `None` when the thread cannot share one (`newGroupFor`).
#[must_use]
pub fn new_group_for(thread: &Thread, id: &str) -> Option<ThreadGroup> {
    can_share_group(thread).then(|| ThreadGroup {
        id: id.try_into().expect("a uuid is not blank"),
        name: { group_name(&thread.title).as_str().try_into() }.expect("a name is never blank"),
        icon: None,
    })
}

/// A title as a group name: one line, within the limit, never empty.
fn group_name(title: &str) -> String {
    static BLANKS: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"[\p{Cc}\s\x{feff}]+").expect("the pattern is written here"));
    static MARK: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^\p{M}").expect("the pattern is written here"));
    let line = BLANKS.replace_all(title, " ");
    let mut kept: Vec<&str> = Vec::new();
    let mut length = 0;
    let mut next = "";
    for segment in line.trim().graphemes(true) {
        let size = js::utf16_len(segment);
        if length + size > NAME_MAX_LENGTH {
            next = segment;
            break;
        }
        kept.push(segment);
        length += size;
    }
    // Some dependent vowel signs are segments of their own; the letter goes too.
    while !kept.is_empty() && MARK.is_match(next) {
        next = kept.pop().unwrap_or_default();
    }
    let name = kept.concat().trim().to_owned();
    match name.is_empty() {
        true => "Thread group".to_owned(),
        false => name,
    }
}
