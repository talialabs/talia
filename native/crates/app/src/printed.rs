//! What an open tool call shows: the command and what it printed, or what a tool was given and what
//! it answered (the web app's `ShellCommandBlock`, `CommandOutputPanel` and `V2ItemInspector`).

use rune::{Color, El, ScrollSpec, Span, TextStyle, Tx, col, el, hex, row, text};
use rune_kit::syntax::{Highlighter, lang_for_path};
use talia_native_client::approval_text;
use talia_native_client::background::command_language;
use talia_native_client::file_read::Excerpt;
use talia_native_client::inline_scripts::inline_scripts;
use talia_native_client::output::{Color as Ink, Detail, Fetch, Style, Styled};
use talia_native_client::sign_in;
use talia_native_client::thread::cut_short;
use talia_native_client::thread::{Item, Status, Tool, ToolKind};
use talia_native_client::work;
use talia_native_parts::values;

use crate::app::{App, Aside};
use crate::late::{self, Late, What};
use crate::look::{Look, TINY, TINY_MEDIUM};
use crate::pressed_words;
use crate::{diff_stat, links_view, rows};

/// The lines of a command before "Show more".
const COMMAND_LINES: usize = 4;
/// The key that stands for "Show more" of an item.
pub const WHOLE: &str = "whole:";

/// Whether there is something to open.
#[must_use]
pub fn opens(tool: &Tool) -> bool {
    let pictured = tool.pictures > 0 || tool.viewed.is_some();
    pictured
        || match tool.kind {
            ToolKind::Command => !tool.subject.is_empty(),
            ToolKind::Edit => true,
            ToolKind::Other => tool.omitted || !tool.output.is_empty() || !tool.args.is_empty(),
            // The row of a search does not always say what was searched for.
            ToolKind::Web => !tool.subject.is_empty() || !tool.found.is_empty(),
            ToolKind::Search => {
                tool.subject.contains('\n')
                    || !tool.output.is_empty()
                    || !(tool.description.is_empty() || tool.description.contains(&tool.subject))
            }
        }
}

/// `label` is what the row itself says.
pub fn body(
    look: &Look,
    item: &Item,
    tool: &Tool,
    label: &str,
    root: Option<&str>,
    aside: &Aside,
    beside: Option<&str>,
) -> El {
    let id = &item.id;
    let late = Late {
        item: id,
        beside,
        away: aside.away,
    };
    let detail = aside.details.first().and_then(Option::as_deref);
    match tool.kind {
        ToolKind::Command => command(look, late, tool, aside.whole, detail),
        ToolKind::Edit => changed(look, item, tool, label, root, aside.call.as_deref()),
        ToolKind::Other => match detail.and_then(|detail| detail.read.as_ref()) {
            Some(read) if work::action(tool) == work::Action::Read => file(look, read, root),
            _ => match not_found(item, tool, detail, root) {
                Some(words) => mono(look, &words).color(look.failed),
                None => call(look, tool, detail, late),
            },
        },
        ToolKind::Search | ToolKind::Web => searched(look, tool),
    }
}

/// What was looked for and what came of it: a search of files says only why it failed.
fn searched(look: &Look, tool: &Tool) -> El {
    let failure = (!tool.output.is_empty()).then(|| {
        col()
            .max_h(320.0)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .child(mono(look, &tool.output).color(look.failed))
    });
    let found = tool.found.iter().enumerate().map(|(at, one)| {
        let name = text(one.name()).font(TINY_MEDIUM).wrap_anywhere();
        let name = if sign_in::is_web_address(&one.url) {
            let url = one.url.clone();
            name.color(look.link)
                .role("link")
                .focusable(true)
                .on_press(move |app: &mut App, tx: &mut Tx| links_view::press(app, &url, tx))
        } else {
            name.color(look.text).selectable(true)
        };
        let snippet = (!one.snippet.is_empty()).then(|| {
            text(one.snippet.as_str())
                .font(TINY)
                .color(look.muted)
                .wrap_anywhere()
                .selectable(true)
        });
        col()
            .key(at.to_string())
            .gap(2.0)
            .child(name)
            .children(snippet)
    });
    let found = (!tool.found.is_empty()).then(|| {
        col()
            .key("found")
            .max_h(320.0)
            .gap(6.0)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .children(found)
    });
    boxed(look)
        .px(12.0)
        .py(10.0)
        .gap(6.0)
        .children((!tool.subject.is_empty()).then(|| mono(look, &tool.subject)))
        .children(failure)
        .children(found)
}

/// Commands and what they print, at the web's 12.5 points.
pub(crate) const CODE: TextStyle = TextStyle::new(12.5, 400.0).mono().lh(17.5);

fn boxed(look: &Look) -> El {
    col().radius(values::CONTROL).fill(look.code)
}

fn mono(look: &Look, words: &str) -> El {
    text(words)
        .font(CODE)
        .color(look.text)
        .wrap_anywhere()
        .selectable(true)
}

/// A command in the colours of its words (`ShellCommandBlock`), and a script that it hands to
/// another program in the colours of that language.
pub(crate) fn shell_words(look: &Look, command: &str) -> El {
    mono(look, command).spans(command_colours(look, command))
}

fn command_colours(look: &Look, command: &str) -> Vec<Span> {
    let words = |language: &str, code: &str| {
        let words = Highlighter::builtin().highlight(Some(language), code);
        look.syntax_theme().spans(&words, 0)
    };
    let language = command_language(command);
    let colours = words(language, command);
    if language != command_language("") {
        return colours;
    }
    let scripts = inline_scripts(command);
    if scripts.is_empty() {
        return colours;
    }
    // Each byte of the command says which span colours it, so that a script replaces what was
    // there at the cost of its own length.
    let mut all = Vec::new();
    let mut of = vec![None; command.len()];
    let paint = |all: &mut Vec<Span>, of: &mut [Option<usize>], span: Span| {
        if let Some(bytes) = of.get_mut(span.start as usize..span.end as usize) {
            bytes.fill(Some(all.len()));
            all.push(span);
        }
    };
    for span in colours {
        paint(&mut all, &mut of, span);
    }
    for script in scripts {
        let inner = match script.language {
            "shellscript" | "zsh" => language,
            other => other,
        };
        // A language with no grammar keeps the colours it has in the shell.
        if !rune_kit::syntax::known(inner) {
            continue;
        }
        // The script has its own colours in place of those it had as a string.
        if let Some(bytes) = of.get_mut(script.covers()) {
            bytes.fill(None);
        }
        for span in words(inner, script.text()) {
            let at = script.place(span.start as usize..span.end as usize);
            let span = Span {
                start: at.start as u32,
                end: at.end as u32,
                ..span
            };
            paint(&mut all, &mut of, span);
        }
    }
    let mut colours = Vec::new();
    let mut start = 0;
    for run in of.chunk_by(|a, b| a == b) {
        let end = start + run.len();
        if let Some(span) = run[0].and_then(|at| all.get(at)) {
            colours.push(Span {
                start: start as u32,
                end: end as u32,
                ..*span
            });
        }
        start = end;
    }
    colours
}

fn quiet(look: &Look, words: &str) -> El {
    text(words).font(TINY.italic()).color(look.muted).wrap()
}

/// A command as a row shows it (the web app's `ShellCommandBlock`).
pub(crate) fn code(command: &str) -> String {
    approval_text::control_pictures(command.trim())
}

fn command(look: &Look, late: Late<'_>, tool: &Tool, whole: bool, detail: Option<&Detail>) -> El {
    let code = code(&tool.subject);
    let lines = code.lines().count();
    let long = lines > COMMAND_LINES;
    let shown = if long && !whole {
        let end = code.match_indices('\n').nth(COMMAND_LINES - 1);
        &code[..end.map_or(code.len(), |(at, _)| at)]
    } else {
        &code
    };
    let exit = tool.exit_code.filter(|code| *code != 0);
    let prompt = row()
        .px(12.0)
        .py(6.0)
        .gap(8.0)
        .child(text("$").font(CODE).color(look.muted))
        .child(col().grow(1.0).min_w(0.0).child(shell_words(look, shown)))
        .children(exit.map(|exit| text(format!("exit {exit}")).font(CODE).color(look.failed)));
    let more = long.then(|| {
        let key = format!("{WHOLE}{}", late.item);
        let words = if whole { "Show less" } else { "Show more" };
        row().px(12.0).pb(8.0).child(
            pressed_words::act(words)
                .build(look.paint())
                .key("more-command")
                .label(if whole {
                    "Show less of the command"
                } else {
                    "Show more of the command"
                })
                .expanded(whole)
                .press_on_return()
                .keyboard_focus_only()
                .on_press(move |app: &mut App, tx: &mut Tx| {
                    rows::hold(app, tx);
                    if let Some(main) = app.main_mut() {
                        main.toggle(&key);
                    }
                }),
        )
    });
    // Nothing under the line until there is something to say.
    let printed = printed(look, detail, Some(late)).map(|printed| {
        col()
            .border_sides([1.0, 0.0, 0.0, 0.0], look.line)
            .px(12.0)
            .py(10.0)
            .child(printed)
    });
    let cut = cut_short(&tool.subject).then(|| {
        let words = "The command is longer than 20,000 bytes: the rest of it is not shown here.";
        row().px(12.0).pb(8.0).child(quiet(look, words))
    });
    let shown = boxed(look).child(prompt).children(more).children(cut);
    shown.children(printed)
}

/// The output of a command, following its end while it grows. `late`: of a row that asks for it.
pub(crate) fn printed(look: &Look, detail: Option<&Detail>, late: Option<Late<'_>>) -> Option<El> {
    let nothing = detail.is_none_or(|detail| detail.output.text.is_empty());
    if let Some(late) = late.filter(|_| nothing)
        && let Some(said) = late::said(look, What::Output, detail, late)
    {
        return Some(said);
    }
    let Some(detail) = detail else {
        return Some(quiet(look, "Loading output…"));
    };
    if detail.output.text.is_empty() {
        return match &detail.fetch {
            Fetch::Failed(reason) => Some(failed(look, &reason.why)),
            Fetch::Loading => Some(quiet(look, "Loading output…")),
            Fetch::Gone => Some(quiet(look, "Output is no longer available.")),
            Fetch::Ready if detail.running => None,
            Fetch::Ready => Some(quiet(look, "No output.")),
        };
    }
    let earlier = detail
        .truncated
        .then(|| quiet(look, "Earlier output not shown"));
    Some(
        col()
            .key("output")
            .role("group")
            .label("Output")
            .max_h(320.0)
            .scroll(ScrollSpec { stick_bottom: true })
            .children(earlier)
            .child(styled(look, &detail.output).color(look.muted)),
    )
}

fn failed(look: &Look, reason: &str) -> El {
    text(format!("Couldn't load output: {reason}"))
        .font(TINY)
        .color(look.failed)
        .wrap()
}

/// A read file as its path in the project and its lines, in the colours of its language
/// (`FileReadResult`).
fn file(look: &Look, read: &Excerpt, root: Option<&str>) -> El {
    let last = |first: u64| first + (read.lines.len() as u64).saturating_sub(1);
    let which = read.start.map(|first| match last(first) {
        last if last == first => format!("L{first}"),
        last => format!("L{first}-{last}"),
    });
    let line = || el().h(1.0).w_full().fill(look.line);
    let head = row()
        .px(10.0)
        .py(6.0)
        .gap(8.0)
        .child(
            text(work::seen_from(&read.path, root))
                .font(CODE)
                .color(look.text)
                .help(read.path.clone())
                .grow(1.0)
                .min_w(0.0)
                .truncate(),
        )
        .children(which.map(|which| text(which).font(CODE).color(look.muted)));
    let whole = read.lines.join("\n");
    let words = Highlighter::builtin().highlight(lang_for_path(&read.path), &whole);
    let spans = look.syntax_theme().spans(&words, 0);
    let lines = match read.start {
        None => col().child(mono(look, &whole).spans(spans)),
        // Each line beside its number, where a long one is broken too.
        Some(first) => {
            let wide = last(first).to_string().len() as f32 * 7.6;
            let mut start = 0;
            let mut left = spans.as_slice();
            col().children((first..).zip(&read.lines).map(|(number, words)| {
                let end = start + words.len();
                let from = left.partition_point(|span| span.end as usize <= start);
                left = &left[from..];
                let own = left.iter().take_while(|span| (span.start as usize) < end);
                let own = own.map(|span| Span {
                    start: (span.start as usize).saturating_sub(start) as u32,
                    end: ((span.end as usize).min(end) - start) as u32,
                    ..*span
                });
                let code = mono(look, words).spans(own.collect::<Vec<_>>());
                start = end + 1;
                let number = text(number.to_string())
                    .font(CODE)
                    .color(look.muted.alpha(0.8));
                row()
                    .gap(12.0)
                    .min_h(17.5)
                    .child(row().w(wide).justify_end().child(number))
                    .child(col().grow(1.0).min_w(0.0).child(code))
            }))
        }
    };
    let lines = lines
        .key("read")
        .role("group")
        .label("File contents")
        .max_h(256.0)
        .px(10.0)
        .py(6.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        });
    let note = read.note.as_deref().map(|note| {
        let note = mono(look, note).color(look.muted);
        col()
            .child(line())
            .child(col().px(10.0).py(6.0).child(note))
    });
    let shown = boxed(look).child(head).child(line()).child(lines);
    shown.children(note)
}

/// What a tool says of a file that is not there, with the whole path of it
/// (`fileReadNotFoundText`).
fn not_found(
    item: &Item,
    tool: &Tool,
    detail: Option<&Detail>,
    root: Option<&str>,
) -> Option<String> {
    if item.status != Status::Failed || work::action(tool) != work::Action::Read {
        return None;
    }
    let said = detail.map(|detail| detail.output.text.as_str());
    let said = said.filter(|said| !said.is_empty()).unwrap_or(&tool.output);
    let path = said.trim().strip_prefix("File not found:")?.trim();
    (!path.is_empty() && !path.contains(['\n', '\r']))
        .then(|| format!("File not found: {}", work::whole_path(path, root)))
}

/// What a tool was called with and what it answered.
fn call(look: &Look, tool: &Tool, detail: Option<&Detail>, late: Late<'_>) -> El {
    let fetched = detail.filter(|detail| detail.fetch == Fetch::Ready);
    let args = match fetched {
        Some(detail) if !detail.args.is_empty() => &detail.args,
        _ => &tool.args,
    };
    let args = args.iter().map(|(name, value)| {
        let name = (!name.is_empty()).then_some(name.as_str());
        row()
            .gap(8.0)
            .children(name.map(|name| text(name).font(CODE).color(look.muted)))
            .child(col().grow(1.0).min_w(0.0).child(mono(look, value)))
    });
    let output = match fetched {
        Some(detail) if !detail.output.text.is_empty() => Some(mono(look, &detail.output.text)),
        _ if !tool.output.is_empty() => Some(mono(look, &tool.output)),
        Some(_) => Some(quiet(look, "No output.")),
        None => match detail.map(|detail| &detail.fetch) {
            Some(Fetch::Loading | Fetch::Failed(_)) => Some(
                late::said(look, What::Output, detail, late)
                    .unwrap_or_else(|| quiet(look, "Loading output…")),
            ),
            Some(Fetch::Gone) => Some(quiet(look, "Output is no longer available.")),
            Some(Fetch::Ready) | None => None,
        },
    };
    let output = output.map(|output| {
        col()
            .max_h(320.0)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .child(output)
    });
    boxed(look)
        .px(12.0)
        .py(10.0)
        .gap(6.0)
        .children(args)
        .children(output)
}

/// What a file change did (the web app's file change in `V2ItemInspector`): the files, how many
/// lines, the way to its diff in the Diff tab, and for one that failed what it would have changed.
fn changed(
    look: &Look,
    item: &Item,
    tool: &Tool,
    label: &str,
    root: Option<&str>,
    thread: Option<&str>,
) -> El {
    let (path, lines) = work::changed(tool, root);
    let named = |words: &str| {
        text(words)
            .font(CODE)
            .color(look.text)
            .wrap_anywhere()
            .selectable(true)
    };
    // Not said twice where the row's own words name the file: the button stands below it.
    let path = path.filter(|path| {
        !path.is_empty()
            && !(work::names_file(label, path) && (tool.lines.is_some() || thread.is_some()))
    });
    let counts = tool.lines.map(|(added, removed)| {
        diff_stat::lines(look, added.unsigned_abs(), removed.unsigned_abs()).key("counts")
    });
    let open = thread.map(|thread| {
        let (thread, id) = (thread.to_owned(), item.id.clone());
        pressed_words::place(look, "Open diff")
            .build(look.paint())
            .on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.open_call_diff(&thread, &id);
                }
            })
            .key("open-diff")
    });
    let refused = (item.status == Status::Failed && !tool.output.trim().is_empty()).then(|| {
        col()
            .max_h(320.0)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .child(mono(look, &tool.output).color(look.muted))
    });
    let foot = (counts.is_some() || open.is_some()).then(|| {
        row()
            .gap(8.0)
            .items_center()
            .children(counts)
            .children(open)
    });
    col()
        .gap(4.0)
        .children(lines.iter().map(|line| named(line)))
        .children(path.as_deref().map(named))
        .children(foot)
        .children(refused)
}

/// The sixteen colours of the web app's terminal, in the light and the dark look.
const PALETTES: [[&str; 16]; 2] = [
    [
        "#24292f", "#cf222e", "#116329", "#7d4e00", "#0550ae", "#8250df", "#1b7c83", "#6e7781",
        "#57606a", "#a40e26", "#1a7f37", "#633c01", "#0969da", "#6639ba", "#3192aa", "#8c959f",
    ],
    [
        "#3b4048", "#f47067", "#57ab5a", "#c69026", "#539bf5", "#b083f0", "#39c5cf", "#adbac7",
        "#768390", "#ff938a", "#6bc46d", "#daaa3f", "#6cb6ff", "#dcbdfb", "#56d4dd", "#cdd9e5",
    ],
];

fn resolve(look: &Look, ink: Ink) -> Color {
    match ink {
        Ink::Palette(index) => {
            let palette = &PALETTES[usize::from(look.kit.dark)];
            let text = palette.get(usize::from(index)).copied().unwrap_or_default();
            hex(text).unwrap_or(look.text)
        }
        Ink::Rgb(red, green, blue) => {
            hex(&format!("#{red:02x}{green:02x}{blue:02x}")).unwrap_or(look.text)
        }
    }
}

/// Black or white, whichever reads better on `fill` (`providerAccentForegroundColor`).
pub(crate) fn on(fill: Color) -> Color {
    let light = light(fill);
    if (light + 0.05) / 0.05 >= 1.05 / (light + 0.05) {
        Color::srgb(0x00_0000)
    } else {
        Color::srgb(0xff_ffff)
    }
}

/// How light a colour is, for the contrast of a text on it (WCAG).
fn light(color: Color) -> f32 {
    let channel = |value: f32| {
        if value <= 0.039_28 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * channel(color.r) + 0.7152 * channel(color.g) + 0.0722 * channel(color.b)
}

fn span(look: &Look, start: usize, end: usize, style: Style) -> Span {
    let mut span = Span::new(start, end);
    let mut ink = style.color.map(|ink| resolve(look, ink));
    let mut back = style.background.map(|ink| resolve(look, ink));
    if style.inverse {
        (ink, back) = (back, ink.or_else(|| Some(resolve(look, Ink::Palette(7)))));
    }
    // A badge such as "PASS" on green assumes the terminal's own text colour.
    if let Some(back) = back {
        let readable = ink.is_some_and(|ink| {
            let (one, other) = (light(ink), light(back));
            (one.max(other) + 0.05) / (one.min(other) + 0.05) >= 3.0
        });
        if !readable {
            let dark = hex("#1f2328").unwrap_or(look.text);
            ink = Some(if light(back) > 0.3 {
                dark
            } else {
                Color::WHITE
            });
        }
        span = span.bg(back, 0.0);
    }
    if style.dim {
        ink = Some(ink.unwrap_or(look.muted).alpha(0.65));
    }
    if let Some(ink) = ink {
        span = span.color(ink);
    }
    if style.bold {
        span = span.weight(600.0);
    }
    if style.italic {
        span = span.italic();
    }
    if style.underline {
        span.underline = Some(ink.unwrap_or(look.muted));
    }
    span
}

fn styled(look: &Look, words: &Styled) -> El {
    let spans: Vec<Span> = words
        .runs
        .iter()
        .map(|(range, style)| span(look, range.start, range.end, *style))
        .collect();
    text(words.text.as_str())
        .spans(spans)
        .font(CODE)
        .wrap_anywhere()
        .selectable(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune_kit::syntax::known;
    use talia_native_client::preferences::Device;

    #[test]
    fn a_script_of_every_language_has_colours() {
        // What a program's arguments or a heredoc's delimiter can name.
        let named = "sh fish javascript typescript python ruby perl applescript powershell sql \
                     json yaml toml html css markdown xml diff";
        for language in named.split_whitespace() {
            assert!(known(language), "{language}");
        }
        // What a written file's ending can name, but for those the app has no colours for.
        let endings = include_str!("../../client/src/inline_scripts/endings.txt");
        let mut plain: Vec<&str> = (endings.lines())
            .filter_map(|line| line.split_once(' '))
            .map(|(_, language)| language)
            .filter(|language| !known(language))
            .collect();
        plain.sort_unstable();
        plain.dedup();
        assert_eq!(plain, ["asciidoc", "imba", "marko", "rst"]);
    }

    /// An escape inside a script shifts nothing: its words are coloured where they stand.
    #[test]
    fn an_escaped_script_is_coloured_where_it_stands() {
        let [look, _] = Look::both(&Device::default());
        let ink = |command: &str, word: &str| {
            let at = command.find(word).map(|at| at as u32);
            (command_colours(&look, command).into_iter())
                .find(|span| Some(span.start) == at)
                .map(|span| (span.end - span.start, span.color))
        };
        // `return` is a keyword to Python and a letter of a string to the shell.
        let python = "python3 -c \"x = \\\"é\\\"; return\"";
        let shell = "echo \"x = \\\"é\\\"; return\"";
        let coloured = ink(python, "return");
        assert_eq!(coloured.map(|(length, _)| length), Some(6), "{coloured:?}");
        assert_ne!(coloured, ink(shell, "return"));
        let inside = ink("echo \"$(python3 -c 'return')\"", "return");
        assert_eq!(inside, coloured);
    }
}
