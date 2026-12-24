//! A picture or a file where it stands in the words of a message: the link that the words carry
//! and the record that goes with them (`imageContextReference`, `fileContextReference` and
//! `attachmentContextRecord` in `composerContextRecords.ts`).

use std::collections::HashSet;
use std::ops::Range;

use serde_json::{Value, json};

use crate::browser_draw;
use crate::forks::aside::{label_or, scoped_id};
use crate::places::files::File;
use crate::quotes::{context_links, reference_insertion, space};
use crate::raw_audio::voice_duration;
use crate::review::RECORDS_MAX;
use crate::send::Picture;
use crate::side::ATTACHMENTS_ONLY;

const PICTURE: &str = "image";
const FILE: &str = "file";

/// The id by which the words name a picture of the message.
#[must_use]
pub fn picture_id(picture: &Picture) -> String {
    scoped_id(PICTURE, &picture.id)
}

/// The same of a file.
#[must_use]
pub fn file_id(file: &File) -> String {
    scoped_id(FILE, &file.id)
}

/// `![shot.png](t3-context://v1/image/…)`.
#[must_use]
pub fn picture_link(id: &str, name: &str) -> String {
    let (label, id) = (label_or(name, PICTURE), scoped_id(PICTURE, id));
    format!("![{label}](t3-context://v1/image/{id})")
}

/// `[notes.txt](t3-context://v1/file/…)`; a voice message is called what it is.
#[must_use]
pub fn file_link(file: &File) -> String {
    let voice = voice_duration(&file.name, file.mime, file.bytes.len()).is_some();
    let name = if voice { "Voice" } else { &file.name };
    let (label, id) = (label_or(name, FILE), file_id(file));
    format!("[{label}](t3-context://v1/file/{id})")
}

/// The id in a link to a picture or a file of the message, if it is one.
#[must_use]
pub fn named(link: &str) -> Option<&str> {
    let mut links = context_links(link).into_iter();
    let one = links.next().filter(|_| links.next().is_none())?;
    [PICTURE, FILE].contains(&one.kind).then_some(one.id)
}

/// The ids of the pictures and files that the words name.
#[must_use]
pub fn ids(words: &str) -> HashSet<String> {
    let links = context_links(words).into_iter();
    links
        .filter(|one| [PICTURE, FILE].contains(&one.kind))
        .map(|one| one.id.to_owned())
        .collect()
}

/// Whether anything but links stands in the words: only then a picture gets a place in them
/// (`stripInlineContextReferences`).
#[must_use]
pub fn says_something(words: &str) -> bool {
    let mut at = 0;
    for link in context_links(words) {
        if !words[at..link.range.start].trim_matches(space).is_empty() {
            return true;
        }
        at = link.range.end;
    }
    !words[at..].trim_matches(space).is_empty()
}

/// What goes out of the words with a link that stands at `link`: one blank beside it too
/// (`removeInlineContextReference`).
#[must_use]
pub fn cut(words: &str, link: Range<usize>) -> Range<usize> {
    if words[link.end..].starts_with(' ') {
        link.start..link.end + 1
    } else if words[..link.start].ends_with(' ') {
        link.start - 1..link.end
    } else {
        link
    }
}

/// The words without the links to `id`.
#[must_use]
pub fn without(words: &str, id: &str) -> String {
    let mut left = words.to_owned();
    let links = context_links(words).into_iter();
    let links: Vec<Range<usize>> = { links.filter(|one| one.id == id) }
        .map(|one| one.range)
        .collect();
    let mut last = words.len();
    for link in links.into_iter().rev() {
        let cut = cut(&left, link);
        last = cut.start;
        left.replace_range(cut, "");
    }
    // The words ended with it: no blank stays there.
    if last != words.len() && last >= left.len() {
        left.truncate(left.trim_end_matches(space).len());
    }
    left
}

/// The words with these links at their end, those they have already left out
/// (`ensureInlineContextReferences`).
#[must_use]
pub fn ensured(words: &str, links: impl IntoIterator<Item = String>) -> String {
    let mut out = words.to_owned();
    for link in links {
        if named(&link).is_some_and(|id| ids(&out).contains(id)) {
            continue;
        }
        let (range, lead) = reference_insertion(&out, out.len());
        out.replace_range(range, &format!("{lead}{link} "));
    }
    out
}

/// What the agent is sent for a message: one of attachments alone says so.
#[must_use]
pub fn text<'a>(words: &'a str, pictures: &[Picture], files: &[File]) -> &'a str {
    if words.is_empty() && !(pictures.is_empty() && files.is_empty()) {
        ATTACHMENTS_ONLY
    } else {
        words
    }
}

/// What goes with a message for its pictures and files, whether the words name them or not.
/// `stored` is what the server answered for the pictures.
fn records(pictures: &[Picture], stored: &Value, files: &[File]) -> Vec<Value> {
    let record = |kind: &str, id: String, name: &str, attachment: &str, mime: &str, size: usize| {
        json!({
            "version": 1,
            "contextId": id,
            "label": label_or(name, kind),
            "attachmentId": attachment,
            "name": name,
            "mimeType": mime,
            "sizeBytes": size,
            "kind": kind,
        })
    };
    let pictures = pictures.iter().enumerate().filter_map(|(at, picture)| {
        // One that no id was given to cannot be named.
        let attachment = stored[at]["id"]
            .as_str()
            .filter(|_| !picture.id.is_empty())?;
        let (id, size) = (picture_id(picture), picture.bytes.len());
        let mut one = record(PICTURE, id, &picture.name, attachment, picture.mime, size);
        if let Some(source) = &picture.source {
            one["source"] = source.as_ref().clone();
        }
        Some(one)
    });
    let files = files.iter().filter_map(|file| {
        let sent = file.named().filter(|_| !file.id.is_empty())?;
        let attachment = sent["id"].as_str()?;
        let (id, size) = (file_id(file), file.bytes.len());
        Some(record(FILE, id, &file.name, attachment, file.mime, size))
    });
    pictures.chain(files).collect()
}

/// The `context` of a message with the records of its pictures and files, once the server has
/// them (`buildMessageContext`).
#[must_use]
pub fn bound(
    context: Option<Value>,
    pictures: &[Picture],
    stored: &Value,
    files: &[File],
) -> Option<Value> {
    let mut context = context;
    if let Some(context) = &mut context {
        browser_draw::bind_pictures(context, pictures);
    }
    let more = records(pictures, stored, files);
    if more.is_empty() {
        return context;
    }
    let mut context = context.unwrap_or_else(|| json!({"version": 1, "records": []}));
    if let Some(records) = context["records"].as_array_mut() {
        let held = |one: &Value| {
            records
                .iter()
                .any(|held| held["contextId"] == one["contextId"])
        };
        let more: Vec<Value> = more.into_iter().filter(|one| !held(one)).collect();
        let room = RECORDS_MAX.saturating_sub(records.len());
        records.extend(more.into_iter().take(room));
    }
    Some(context)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `tests/upstream/attached_words.mjs`: what the web app's own code makes of the same.
    fn recorded() -> Value {
        let text = include_str!("../../tests/upstream/expected/attached_words.json");
        serde_json::from_str(text).expect("the recorded answers")
    }

    fn text(value: &Value) -> &str {
        value.as_str().expect("a text")
    }

    /// The pictures and the files of the recording, as this app has them.
    fn attached(recorded: &Value) -> (Vec<Picture>, Vec<File>) {
        let (mut pictures, mut files) = (Vec::new(), Vec::new());
        for one in recorded["attached"].as_array().expect("attachments") {
            let one = &one["attached"];
            let size = one["sizeBytes"].as_u64().expect("a size") as usize;
            let (id, name) = (text(&one["id"]).to_owned(), text(&one["name"]));
            if one["type"] == "image" {
                pictures.push(Picture {
                    id,
                    name: name.to_owned(),
                    mime: "image/png",
                    bytes: vec![0; size].into(),
                    source: one
                        .get("source")
                        .map(|one| std::sync::Arc::new(one.clone())),
                });
            } else {
                let mut file = File::new(0, name, vec![0; size]);
                file.id = id;
                assert_eq!(file.mime, one["mimeType"], "{name}");
                files.push(file);
            }
        }
        (pictures, files)
    }

    #[test]
    fn a_picture_and_a_file_are_named_as_the_web_app_names_them() {
        let recorded = recorded();
        let (pictures, files) = attached(&recorded);
        let ours = { pictures.iter() }
            .map(|one| (picture_link(&one.id, &one.name), picture_id(one)))
            .chain(files.iter().map(|one| (file_link(one), file_id(one))));
        let mut count = 0;
        for ((link, id), one) in ours.zip(recorded["attached"].as_array().expect("attachments")) {
            assert_eq!(link, text(&one["link"]));
            assert_eq!(named(&link), Some(&*id));
            count += 1;
        }
        assert_eq!(count, 8);
    }

    #[test]
    fn what_goes_with_a_message_is_what_the_web_app_sends() {
        let recorded = recorded();
        let (pictures, mut files) = attached(&recorded);
        let stored: Vec<Value> = { 0..pictures.len() }
            .map(|at| json!({"id": format!("stored-{at}")}))
            .collect();
        for (at, file) in files.iter_mut().enumerate() {
            let id = format!("stored-{}", pictures.len() + at);
            file.upload = crate::places::files::Upload::Done(id);
        }
        let bound = bound(None, &pictures, &stored.into(), &files);
        assert_eq!(bound, Some(recorded["context"].clone()));
    }

    #[test]
    fn the_words_are_read_and_changed_as_the_web_app_does_it() {
        let recorded = recorded();
        let (pictures, _) = attached(&recorded);
        let put = picture_link(&pictures[2].id, &pictures[2].name);
        let mut places = 0;
        for case in recorded["words"].as_array().expect("words") {
            let words = text(&case["words"]);
            let mut found: Vec<String> = ids(words).into_iter().collect();
            found.sort_unstable();
            let mut theirs: Vec<&str> = { case["ids"].as_array().expect("ids").iter() }
                .map(text)
                .collect();
            theirs.sort_unstable();
            assert_eq!(found, theirs, "{words:?}");
            assert_eq!(
                says_something(words),
                case["saysSomething"] == true,
                "{words:?}"
            );
            assert_eq!(
                without(words, "image_a"),
                text(&case["without"]),
                "{words:?}"
            );
            let more = [
                picture_link("a", "shot.png"),
                "[notes.txt](t3-context://v1/file/file_b)".to_owned(),
            ];
            assert_eq!(ensured(words, more), text(&case["ensured"]), "{words:?}");
            for one in case["put"].as_array().expect("places") {
                let at = one[0].as_u64().expect("a place") as usize;
                let (range, lead) = reference_insertion(words, at);
                let caret = range.start + lead.len() + put.len() + 1;
                let mut now = words.to_owned();
                now.replace_range(range, &format!("{lead}{put} "));
                assert_eq!(now, text(&one[1]), "{words:?} at {at}");
                assert_eq!(Some(caret as u64), one[2].as_u64(), "{words:?} at {at}");
                places += 1;
            }
        }
        assert!(places > 40);
    }
}
