//! Voice messages: a recording with nothing written beside it.

use std::sync::LazyLock;

use regex::Regex;
use talia_prims::js;

/// What stands in for the text of a message that is only attachments.
const ATTACHMENT_ONLY: &str = "[User attached one or more files without additional text. Respond using the conversation context and the attached files.]";

/// Whether `voiceMessageDuration` (`packages/shared/src/speech.ts`) names a
/// length for the file.
#[must_use]
pub fn is_voice_message(name: &str, mime_type: &str, size_bytes: u64) -> bool {
    static M4A: LazyLock<Option<Regex>> =
        LazyLock::new(|| Regex::new(r"^recording-[0-9]{13}-[1-9][0-9]{0,8}ms\.m4a$").ok());
    static WAV: LazyLock<Option<Regex>> =
        LazyLock::new(|| Regex::new(r"^(?:Voice(?: [1-9][0-9]*)?|recording-[0-9]{13})\.wav$").ok());
    let matches = |pattern: &Option<Regex>| pattern.as_ref().is_some_and(|p| p.is_match(name));
    if name.ends_with(".m4a") {
        return size_bytes > 0
            && (mime_type.is_empty() || mime_type == "audio/mp4")
            && matches(&M4A);
    }
    (mime_type.is_empty() || mime_type == "audio/wav")
        && matches(&WAV)
        && size_bytes > 44
        && size_bytes.is_multiple_of(2)
}

/// `isAttachmentOnlyBootstrapPrompt`
#[must_use]
pub fn is_attachment_only_bootstrap_prompt(text: &str) -> bool {
    let rest = match text.get(.."ultrathink:".len()) {
        Some(start) if start.eq_ignore_ascii_case("ultrathink:") => {
            js::trim_start(&text[start.len()..])
        }
        _ => text,
    };
    rest == ATTACHMENT_ONLY
}
