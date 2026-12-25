//! What `@` and `$` left in a sent message is a chip, as the web app decides it: a link to a file
//! that is named by the file (`isMarkdownFileLinkLabel`), and the name of a skill the provider has
//! (`matchInlineSkills`).

use std::ops::Range;

use rune_markdown::{Event, LinkType, Parser, Tag, TagEnd};

use crate::code_path;
use crate::file_link::{self, Target};
use crate::places::{is_currency, is_script_punctuation};

/// The address of the link a skill is written as, before the skill's name.
pub const SKILL: &str = "t3-context://v1/mentioned-skill/";
/// What may stand between a skill's name and the next space (`SKILL_TRAILING_PUNCTUATION`).
const TRAILING: &str = "*~.,;:!?…)]}\"'’”»";

#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Mentions {
    pub markdown: String,
    /// The addresses of the links that are file chips.
    pub files: Vec<String>,
    /// The address of each skill's chip, and the skill's name.
    pub skills: Vec<(String, String)>,
}

/// `cwd` is the thread's folder, and `skill` says what a skill of that name is called.
/// `answer` is what an agent said: there only skills are chips, and they are in tables too.
pub(super) fn mentions(
    markdown: &str,
    cwd: &str,
    skill: &dyn Fn(&str) -> Option<String>,
    answer: bool,
) -> Mentions {
    let mut found = Mentions::default();
    // Where no skill is read: code, links, pictures, headings, tables and markup.
    let mut closed: Vec<Range<usize>> = Vec::new();
    let mut edits: Vec<(Range<usize>, String)> = Vec::new();
    // The open link: its place, its address and the words of its name.
    let mut link: Option<(Range<usize>, String, String)> = None;
    // Every file the words name, and the links that become chips of one.
    let mut paths: Vec<String> = Vec::new();
    let mut chips: Vec<(Range<usize>, Target)> = Vec::new();
    for (event, range) in Parser::new_ext(markdown, super::options()).into_offset_iter() {
        match event {
            Event::Start(Tag::Link {
                link_type,
                dest_url,
                ..
            }) => {
                closed.push(range.clone());
                if link_type == LinkType::Inline {
                    link = Some((range, dest_url.to_string(), String::new()));
                }
            }
            Event::End(TagEnd::Link) => {
                let Some((range, url, name)) = link.take() else {
                    continue;
                };
                let Some(target) = file_link::target(&url, cwd) else {
                    continue;
                };
                paths.push(from_root(cwd, &target.path));
                if !answer
                    && names_its_file(&name, &url, &target)
                    && let Some(end) = markdown[range.clone()].rfind("](")
                    && markdown[range.clone()].starts_with('[')
                {
                    chips.push((range.start + 1..range.start + end, target));
                    found.files.push(url);
                }
            }
            Event::Text(words) | Event::Code(words) if link.is_some() => {
                if let Some((_, _, name)) = &mut link {
                    name.push_str(&words);
                }
            }
            Event::Code(code) => {
                // A path written as code takes part in telling files of one name apart.
                let named = code_path::link(&code, cwd, None, true)
                    .and_then(|url| file_link::target(&url, cwd));
                paths.extend(named.map(|target| from_root(cwd, &target.path)));
                closed.push(range);
            }
            Event::Html(_) | Event::InlineHtml(_) => closed.push(range),
            Event::Start(
                Tag::CodeBlock(_) | Tag::HtmlBlock | Tag::Image { .. } | Tag::Heading { .. },
            ) => closed.push(range),
            Event::Start(Tag::Table(_)) if !answer => closed.push(range),
            _ => {}
        }
    }
    let suffixes = file_link::parent_suffixes(&paths);
    for (words, target) in chips {
        let path = from_root(cwd, &target.path);
        let name = path.rsplit('/').next().unwrap_or(&path);
        let line = target.line.map(|line| format!("L{line}"));
        let shown = [Some(name), suffixes.get(&path).map(String::as_str)];
        let shown: Vec<&str> = (shown.into_iter().flatten())
            .chain(line.as_deref())
            .collect();
        let mut escaped = String::new();
        super::escape(&mut escaped, &shown.join(" · "));
        edits.push((words, escaped));
    }
    for (at, sign) in markdown.char_indices() {
        if !is_currency(sign) || closed.iter().any(|one| one.contains(&at)) {
            continue;
        }
        let start = at + sign.len_utf8();
        let Some(name) = name_at(&markdown[..at], &markdown[start..]) else {
            continue;
        };
        let Some(shown) = skill(name) else {
            continue;
        };
        let url = format!("{SKILL}{name}");
        let mut written = String::from("[");
        super::escape(&mut written, &shown);
        // In a cell of a table a bar would end the cell.
        written = written.replace('|', "\\|");
        written.push_str("](");
        written.push_str(&url);
        written.push(')');
        edits.push((at..start + name.len(), written));
        found.skills.push((url, name.to_owned()));
    }
    edits.sort_by_key(|(range, _)| range.start);
    let mut from = 0;
    for (range, written) in edits {
        found.markdown.push_str(&markdown[from..range.start]);
        found.markdown.push_str(&written);
        from = range.end;
    }
    found.markdown.push_str(&markdown[from..]);
    found
}

fn apart(c: char) -> bool {
    c.is_whitespace() || is_script_punctuation(c)
}

/// The skill's name behind a `$`, if it stands as a mention there (`SKILL_MENTION_PATTERN`):
/// apart from what is before it, but for marks of bold or struck words, and from what follows.
fn name_at<'a>(before: &str, after: &'a str) -> Option<&'a str> {
    let before = before.trim_end_matches(['*', '~']);
    if !before.chars().next_back().is_none_or(apart) {
        return None;
    }
    let word = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
    if !after.starts_with(|c: char| c.is_ascii_alphanumeric()) {
        return None;
    }
    let length = |text: &str| text.find(|c| !word(c)).unwrap_or(text.len());
    let mut end = length(after);
    while let Some(more) = after[end..].strip_prefix(':') {
        let more = length(more);
        if more == 0 {
            break;
        }
        end += 1 + more;
    }
    let ends = |text: &str| text.chars().next().is_none_or(apart);
    let rest = &after[end..];
    let marks = rest.trim_start_matches(|c| TRAILING.contains(c));
    (ends(rest) || marks.len() < rest.len() && ends(marks)).then(|| &after[..end])
}

/// The names in `words` that would be chips if they stand where one is read, which is not looked
/// at: cheap enough to ask whenever the skills may have changed.
pub fn named(words: &str) -> impl Iterator<Item = &str> {
    let signs = words.char_indices().filter(|(_, sign)| is_currency(*sign));
    signs.filter_map(|(at, sign)| name_at(&words[..at], &words[at + sign.len_utf8()..]))
}

/// The path from the root, written with `/`.
fn from_root(cwd: &str, path: &str) -> String {
    let path = path.replace('\\', "/");
    let rooted = path.starts_with('/') || path.starts_with('~') || path.chars().nth(1) == Some(':');
    if rooted || cwd.is_empty() {
        return path;
    }
    format!("{}/{path}", cwd.replace('\\', "/").trim_end_matches('/'))
}

/// Whether the link's words are only the file it names.
fn names_its_file(words: &str, url: &str, target: &Target) -> bool {
    let Target { path, line } = target;
    let line = *line;
    let normal = |path: &str| {
        let path = path.replace('\\', "/");
        let path = path.strip_prefix("./").unwrap_or(&path);
        path.trim_end_matches('/').to_owned()
    };
    let name = path.rsplit('/').next().unwrap_or(path);
    let said = words.trim();
    let said = match line {
        Some(line) => said.strip_suffix(&format!(":{line}")).unwrap_or(said),
        None => said,
    };
    let written = url.split(['#', '?']).next().unwrap_or(url);
    let written = file_link::decode(written.strip_prefix("file://").unwrap_or(written));
    let written = normal(&written);
    let written = match line {
        Some(line) => written
            .split(&format!(":{line}"))
            .next()
            .unwrap_or(&written),
        None => &written,
    };
    let said = normal(said);
    said.is_empty() || said == name || said == *path || said == written
}
