//! Thread titles: placeholders, and whether someone chose a title already.

use talia_model::Thread;
use talia_prims::js;
use unicode_segmentation::UnicodeSegmentation;

/// The name of a thread an agent created with neither a title nor a prompt
/// (`placeholderThreadTitle.ts`). `index` counts from 0.
#[must_use]
pub fn placeholder_thread_title(parent_title: &str, index: u64) -> String {
    format!("{parent_title} thread {}", index + 1)
}

/// The title ends in ` thread <digits>` (`placeholderThreadTitle.ts`).
#[must_use]
pub fn is_placeholder_thread_title(title: &str) -> bool {
    let without_digits = title.trim_end_matches(|c: char| c.is_ascii_digit());
    without_digits.len() < title.len() && without_digits.ends_with(" thread ")
}

/// Clients seed a new thread with its first message, and empty threads start as
/// "New thread" or an agent's placeholder. Any other title on a thread without
/// messages was chosen on purpose. A fork or side chat starts with a title its
/// first message replaces, so only a rename keeps it
/// (`Orchestrator.ts`, `hasTitleSetBeforeFirstMessage`).
#[must_use]
pub fn has_title_set_before_first_message(thread: &Thread, title_seed: Option<&str>) -> bool {
    if thread.title_renamed == Some(Some(true)) {
        return true;
    }
    let title = js::trim(&thread.title);
    thread.forked_from.is_none()
        && thread.lineage.side_chat != Some(Some(true))
        && !title.is_empty()
        && title != "New thread"
        && !is_placeholder_thread_title(title)
        && Some(title) != title_seed.map(js::trim)
}

/// The title of a subagent's child thread
/// (`provider-core/subagentProjection.ts`, `subagentThreadTitle`): the task's
/// title or prompt, cut at a grapheme boundary.
#[must_use]
pub fn subagent_thread_title(
    parent_title: &str,
    title: Option<&str>,
    prompt: &str,
    ordinal: u64,
) -> String {
    let trimmed = |text: &str| Some(js::trim(text).to_owned()).filter(|text| !text.is_empty());
    let Some(detail) = title.and_then(trimmed).or_else(|| trimmed(prompt)) else {
        return format!("{parent_title} subagent {ordinal}");
    };
    if js::utf16_len(&detail) <= 72 {
        return detail;
    }
    let mut prefix = String::new();
    let mut length = 0;
    for segment in detail.graphemes(true) {
        length += js::utf16_len(segment);
        if length > 69 {
            break;
        }
        prefix.push_str(segment);
    }
    format!("{prefix}...")
}
