//! A Markdown file shown as a page (`FileMarkdownPreview.tsx`): its front matter is left out, and
//! its links and pictures start from the file's own folder.

use std::borrow::Cow;

use rune_markdown::{Event, Options, Parser, Tag, TagEnd};

use super::absolute;
use crate::file_link::{self, Target};

/// The text with a leading block of YAML front matter blanked (`maskMarkdownFrontmatter`): line
/// breaks stay, and so does every byte's place.
#[must_use]
pub fn masked(text: &str) -> Cow<'_, str> {
    let Some(end) = frontmatter(text) else {
        return Cow::Borrowed(text);
    };
    let blank: String = text.as_bytes()[..end]
        .iter()
        .map(|&byte| match byte {
            b'\r' => '\r',
            b'\n' => '\n',
            _ => ' ',
        })
        .collect();
    Cow::Owned(blank + &text[end..])
}

/// Where the front matter ends, if the text starts with some: a line of `---`, and the first line
/// after it that is `---` or `...`.
fn frontmatter(text: &str) -> Option<usize> {
    let start = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut rest = start.strip_prefix("---")?.trim_start_matches([' ', '\t']);
    rest = after_break(rest)?;
    loop {
        let line = &rest[..rest.find(['\r', '\n']).unwrap_or(rest.len())];
        if matches!(line.trim_end_matches([' ', '\t']), "---" | "...") {
            return Some(text.len() - rest.len() + line.len());
        }
        rest = after_break(&rest[line.len()..])?;
    }
}

fn after_break(text: &str) -> Option<&str> {
    let rest = text.strip_prefix("\r\n");
    rest.or_else(|| text.strip_prefix(['\r', '\n']))
}

/// The text with the box whose `[` is at `at` ticked or not (`setMarkdownTaskChecked`). None
/// when there is no box there, or it says so already. A `[~]`, which the app draws as a box of its
/// own and the web app as text, is one too.
#[must_use]
pub fn with_task(text: &str, at: usize, checked: bool) -> Option<String> {
    let marker = text.as_bytes().get(at..at + 3)?;
    let [b'[', state @ (b' ' | b'x' | b'X' | b'~'), b']'] = *marker else {
        return None;
    };
    let new = if checked { b'x' } else { b' ' };
    if state == new {
        return None;
    }
    let mut ticked = text.to_owned();
    ticked.replace_range(at + 1..at + 2, if checked { "x" } else { " " });
    Some(ticked)
}

/// The folder of the file `from`, as a path from the root.
fn folder(cwd: &str, from: &str) -> String {
    let file = absolute(cwd, from);
    let end = file.rfind('/').unwrap_or(0);
    file[..end].to_owned()
}

/// What a link of the file `from` opens. A relative one starts from that file's folder, with `.`
/// and `..` taken out as in an address.
#[must_use]
pub fn link(href: &str, cwd: &str, from: &str) -> Option<Target> {
    let mut target = file_link::target(href, cwd)?;
    let href = href.trim();
    let relative = !href.starts_with('/')
        && !href.starts_with("file:")
        && !target.path.starts_with(['/', '~']);
    if !relative {
        return Some(target);
    }
    let folder = folder(cwd, from);
    let mut parts: Vec<&str> = folder.split('/').filter(|part| !part.is_empty()).collect();
    for part in target.path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            part => parts.push(part),
        }
    }
    let joined = parts.join("/");
    let whole = if folder.starts_with('~') {
        joined
    } else {
        format!("/{joined}")
    };
    let inside = whole
        .strip_prefix(cwd.trim_end_matches('/'))
        .and_then(|rest| rest.strip_prefix('/'));
    target.path = inside.map_or_else(|| whole.clone(), str::to_owned);
    Some(target)
}

/// The file of the host a picture of the file `from` names by `src`
/// (`classifyMarkdownImageSource`). None for one that is not a file.
#[must_use]
pub fn picture_path(src: &str, cwd: &str, from: &str) -> Option<String> {
    let src = src.trim_matches([' ', '\t', '\r', '\n']);
    let src = src
        .strip_prefix('<')
        .and_then(|rest| rest.strip_suffix('>'))
        .unwrap_or(src);
    if src.is_empty() || src.starts_with(['#', '?']) || src.starts_with("//") {
        return None;
    }
    let file = src.strip_prefix("file://");
    let path = file.unwrap_or(src);
    let path = &path[..path.find(['#', '?']).unwrap_or(path.len())];
    let path = file_link::decode(path);
    if path.starts_with('/') {
        return Some(path);
    }
    // `https:`, `data:` and the like are no file, and nor is one of another's home.
    if path.is_empty() || file.is_some() || file_link::has_scheme_word(&path) {
        return None;
    }
    if path.starts_with("~/") {
        return None;
    }
    let folder = folder(cwd, from);
    Some(format!("{}/{path}", folder.trim_end_matches('/')))
}

/// The sources of the pictures a text shows, as written, each once.
#[must_use]
pub fn picture_sources(text: &str) -> Vec<String> {
    let named = named_pictures(text).into_iter();
    named.map(|(source, _)| source).collect()
}

/// The same with the words that stand for each picture, of the first place that shows it.
#[must_use]
pub fn named_pictures(text: &str) -> Vec<(String, String)> {
    let mut found: Vec<(String, String)> = Vec::new();
    let mut had = std::collections::HashSet::new();
    // The pictures whose words are being read; none for one that was there already.
    let mut open: Vec<Option<usize>> = Vec::new();
    for event in Parser::new_ext(text, Options::all()) {
        let words = match event {
            Event::Start(Tag::Image { dest_url, .. }) => {
                let new = had.insert(dest_url.to_string());
                open.push(new.then_some(found.len()));
                if new {
                    found.push((dest_url.into_owned(), String::new()));
                }
                continue;
            }
            Event::End(TagEnd::Image) => {
                open.pop();
                continue;
            }
            Event::Text(words) | Event::Code(words) => words,
            Event::SoftBreak | Event::HardBreak => " ".into(),
            _ => continue,
        };
        for index in open.iter().copied().flatten() {
            found[index].1.push_str(&words);
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;

    const CWD: &str = "/work/app";

    fn upstream() -> Value {
        let text = include_str!("../../tests/upstream/expected/file_markdown.json");
        serde_json::from_str(text).expect("recorded answers")
    }

    fn of(value: &Value) -> impl Iterator<Item = &Value> {
        value.as_array().expect("a list").iter()
    }

    fn string(value: &Value) -> &str {
        value.as_str().expect("a string")
    }

    #[test]
    fn front_matter_is_blanked_as_upstream_does() {
        for one in of(&upstream()["masked"]) {
            let text = string(&one["text"]);
            let mut got = masked(text).into_owned();
            // A byte order mark is one space there and one for each of its bytes here.
            if text.starts_with('\u{feff}') && got != text {
                got.replace_range(..3, " ");
            }
            assert_eq!(got, string(&one["masked"]), "{text:?}");
        }
        // Bytes keep their places.
        let text = "---\ntitle: é\n---\nbody";
        assert_eq!(masked(text).len(), text.len());
    }

    #[test]
    fn a_box_is_ticked_as_upstream_does() {
        for one in of(&upstream()["tasks"]) {
            let text = string(&one["text"]);
            let units = usize::try_from(one["at"].as_u64().expect("an offset")).expect("small");
            // Upstream counts in UTF-16, this in bytes.
            let at = text
                .char_indices()
                .scan(0, |seen, (byte, letter)| {
                    let before = *seen;
                    *seen += letter.len_utf16();
                    Some((before, byte))
                })
                .find_map(|(before, byte)| (before == units).then_some(byte))
                .unwrap_or(text.len());
            let checked = one["checked"] == true;
            let ticked = with_task(text, at, checked);
            assert_eq!(
                ticked.as_deref().unwrap_or(text),
                string(&one["ticked"]),
                "{text:?} {units} {checked}"
            );
        }
    }

    #[test]
    fn links_start_from_the_files_folder_as_upstream_does() {
        for one in of(&upstream()["links"]) {
            let (file, href) = (string(&one["file"]), string(&one["href"]));
            let target = link(href, CWD, file).map(|target| match target.line {
                Some(line) => format!("{}:{line}", target.path),
                None => target.path,
            });
            let theirs = one["target"].as_str().map(|target| {
                let inside = target.strip_prefix("/work/app/");
                inside.unwrap_or(target).to_owned()
            });
            assert_eq!(target, theirs, "{file} {href}");
        }
    }

    #[test]
    fn pictures_start_from_the_files_folder_as_upstream_does() {
        for one in of(&upstream()["pictures"]) {
            let (file, src) = (string(&one["file"]), string(&one["src"]));
            assert_eq!(
                picture_path(src, CWD, file).as_deref(),
                one["path"].as_str(),
                "{file} {src}"
            );
        }
    }

    #[test]
    fn the_pictures_of_a_text_are_found_once_each() {
        let text =
            "![a](x.png) `![b](y.png)` [![c](z.png)](l) ![a again](x.png)\n\n```\n![d](w.png)\n```";
        assert_eq!(picture_sources(text), ["x.png", "z.png"]);
    }

    #[test]
    fn a_picture_has_the_words_that_stand_for_it() {
        let text = "Here ![The *two* `curves`](x.png) and ![](y.png) ![again](x.png) there";
        let own = |source: &str, words: &str| (source.to_owned(), words.to_owned());
        assert_eq!(
            named_pictures(text),
            [own("x.png", "The two curves"), own("y.png", "")]
        );
    }
}
