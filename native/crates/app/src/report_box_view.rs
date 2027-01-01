//! The button in the window's lower right corner, and the box it opens (`app/report_box.rs`).
//!
//! In that corner lies a conversation, whose message field ends at least 32 points before its pane:
//! the button is in that gutter. Anything else there, such as a terminal or a page, fills its pane
//! and ends above the button ([`BELOW`]).

use rune::{ClipboardContent, El, FileDialogOptions, KeyEvent, Span, Tx, col, el, icon, row, text};
use rune_kit::TextArea;
use talia_native_client::report_box::WRITING;
use talia_native_parts::button::{Button, Size, Variant};

use crate::about_view::open_link;
use crate::app::report_box::{FIELD, Note, Report, Sign, Stage, WAKE};
use crate::app::{App, Main};
use crate::floats::Floats as _;
use crate::keys::meant;
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY};
use crate::prose::Prose as _;
use crate::sign_in_view::alert;
use crate::{attachments, composer, dialogs, icons, pane_view, writing_view};

/// What a page in the window's corner leaves free under it.
pub(crate) const BELOW: f32 = 28.0;
const SIZE: f32 = 24.0;
/// From the window's right and lower edge.
const EDGE: f32 = 8.0;
const WIDTH: f32 = 400.0;
const PAD: f32 = 14.0;
const NAME: &str = "Report a problem with talia";

/// In a window of this size, or in the pane that ends in the window's corner.
pub(crate) fn button(app: &App, look: &Look, window: Option<(f32, f32)>) -> Option<El> {
    let (_, main) = app.report_screen()?;
    if !main.has_report_button() {
        return None;
    }
    let (sign, open) = (main.report_sign(), main.report_box_open());
    let said = match sign {
        Sign::Quiet => NAME.to_owned(),
        Sign::Working => format!("{NAME}. One is being written."),
        Sign::NeedsYou => format!("{NAME}. One needs you."),
    };
    let ink = if open { look.text } else { look.muted };
    let shown = match sign {
        Sign::Working => look.resting_spinner(12.0, look.muted),
        _ => icon(&icons::BUG, 14.0).color(ink),
    };
    let dot = (sign == Sign::NeedsYou).then(|| {
        el().key("report-dot")
            .absolute(SIZE - 8.0, 2.0)
            .size(6.0, 6.0)
            .radius(3.0)
            .fill(look.waiting)
    });
    let place = el().key("report-button");
    let place = match window {
        Some(window) => place.absolute(window.0 - EDGE - SIZE, window.1 - EDGE - SIZE),
        // A pane ends as far from the window's edges.
        None => place.pin(None, None, Some(0.0), Some(0.0)),
    };
    Some(
        place
            .role("button")
            .focusable(true)
            .label(said.clone())
            .help(said)
            .expanded(open)
            .size(SIZE, SIZE)
            .radius(8.0)
            .center()
            .hover_fill(look.hover)
            .on_press(App::toggle_report_box)
            .press_on_return()
            .child(shown)
            .children(dot),
    )
}

pub(crate) fn overlay(app: &App, dark: bool, window: (f32, f32)) -> Option<El> {
    let (server, main) = app.report_screen()?;
    if !main.report_box_open() {
        return None;
    }
    let look = app.look(dark);
    // As much of the text as the window has room for, under its title and over the buttons.
    let rows = ((window.1 - 270.0) / 18.0).clamp(6.0, 24.0) as usize;
    let part = || match main.report_shown() {
        Some(report) => one(look, app, main, report, rows),
        None => new(look, app, main),
    };
    let drawn = match server {
        Some(server) => app.drawn_in(server, part),
        None => part(),
    };
    let width = WIDTH.min(window.0 - 2.0 * EDGE);
    let bottom = EDGE + SIZE + 6.0;
    let most = (window.1 - bottom - 52.0).max(0.0);
    let card = col()
        .key("report-box")
        // A press that nothing in it takes is not one beside it.
        .surface("region")
        .label(NAME)
        .w_full()
        .max_h(most)
        .radius(14.0)
        .fill(look.raised)
        .border(1.0, look.line)
        .box_shadow(look.raised_shadow)
        .scroll(crate::issues_view::scrolls())
        .on_escape(|app: &mut App, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.close_report_box();
            }
        })
        .child(drawn);
    // It stands on its lower edge, however tall it is.
    let place = col()
        .key("report-place")
        .absolute(window.0 - EDGE - width, 52.0)
        .size(width, most)
        .justify_end()
        .child(card);
    Some(match server {
        Some(server) => pane_view::own_machine(server, place),
        None => place,
    })
}

fn quiet(look: &Look, words: &str) -> El {
    text(words.to_owned())
        .font(TINY.lh(16.0))
        .color(look.muted)
        .wrap()
}

/// A press in the box, at its own time: whether an account has room depends on it.
fn meant_for(act: impl Fn(&mut Main) + 'static) -> impl Fn(&mut App, &mut Tx) + 'static {
    meant(move |app, _| {
        let now = app.time();
        if let Some(main) = app.main_mut() {
            main.report_pressed(now);
            act(main);
        }
    })
}

fn press(look: &Look, key: &str, words: &str, off: bool, act: impl Fn(&mut Main) + 'static) -> El {
    Button::new(words)
        .variant(Variant::Secondary)
        .size(Size::Compact)
        .disabled(off)
        .build(look.paint())
        .on_press(meant_for(act))
        .key(key.to_owned())
        .press_on_return()
}

/// The one button that acts.
fn primary(
    look: &Look,
    key: &str,
    words: &str,
    off: bool,
    act: impl Fn(&mut Main) + 'static,
) -> El {
    Button::new(words)
        .variant(Variant::Default)
        .size(Size::Compact)
        .disabled(off)
        .build(look.paint())
        .on_press(meant_for(act))
        .key(key.to_owned())
}

/// The field for a new report, under those that are on their way.
fn new(look: &Look, app: &App, main: &Main) -> El {
    let field = TextArea::new(main.report_words())
        .label(NAME)
        .placeholder("What is wrong with talia, or missing?")
        .plain()
        .width(None)
        .auto_grow(3, 10)
        .on_edit(|app: &mut App| app.field(|main| Some(main.report_words_mut())))
        .on_key_preview(|app: &mut App, event: &KeyEvent, _: &mut Tx| {
            attach(app, |app| composer::paste(app, event, WRITING))
        })
        .on_change(|app: &mut App, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.report_typed();
            }
        })
        .on_input_paste(|app: &mut App, content: &ClipboardContent, _: &mut Tx| {
            let Some(main) = app.main_mut() else {
                return false;
            };
            if let Some(formatted) = writing_view::words_of(content) {
                main.report_words_mut().insert(formatted.text());
                main.report_typed();
                return true;
            }
            main.attach_to_report(|main| {
                writing_view::files_of(main, content, WRITING)
                    || writing_view::picture_of(main, content, WRITING)
            })
        })
        .on_submit(|app: &mut App, tx: &mut Tx| {
            let now = app.time();
            if let Some(main) = app.main_mut()
                && !tx.key_repeat()
            {
                main.report_pressed(now);
                main.send_report_box();
            }
        })
        .build(&look.field)
        .prose()
        .key(FIELD);
    let choose = el()
        .key("report-attach")
        .role("button")
        .focusable(true)
        .label("Attach files")
        .help("Attach files")
        .size(28.0, 28.0)
        .radius(8.0)
        .center()
        .hover_fill(look.hover)
        .child(icon(&icons::ATTACH, 16.0).color(look.muted))
        .press_on_return()
        .on_press(|app: &mut App, tx: &mut Tx| {
            let server = app.report_server();
            dialogs::open_several(tx, FileDialogOptions::default(), move |app, paths| {
                if let Some(main) = app.report_screen_of(server.as_deref()) {
                    main.attach_to_report(|main| main.attach_files_to(WRITING, &paths));
                }
            });
        });
    let note = main.report_note(app.time());
    let off = !main.report_can_be_sent() || matches!(note, Some(Note::Full(..)));
    let beside = match note {
        Some(Note::Alone(_)) => "Pictures and files are not published.",
        _ => "Pictures and files help the agent. They are not published.",
    };
    let foot = row()
        .key("report-foot")
        .gap(8.0)
        .items_center()
        .child(choose)
        .child(quiet(look, beside).grow(1.0).min_w(0.0))
        .child(primary(
            look,
            "report-send",
            "Send",
            off,
            Main::send_report_box,
        ));
    let starting = main
        .reports_starting()
        .map(|name| line(look, name, "Being written", false));
    let under_way = main.reports_under_way().iter().map(|one| {
        let (words, needs) = said(one);
        let thread = one.thread.clone();
        line(look, &one.name(), words, needs)
            .key(format!("report-line-{thread}"))
            .role("button")
            .focusable(true)
            .label(format!("{}, {words}", one.name()))
            .hover_fill(look.hover)
            .press_on_return()
            .on_press(meant_for(move |main| {
                main.show_report_of(Some(thread.clone()))
            }))
    });
    let lines: Vec<El> = starting.chain(under_way).collect();
    let lines = (!lines.is_empty()).then(|| {
        col()
            .key("report-lines")
            .padding(6.0)
            .border_sides([0.0, 0.0, 1.0, 0.0], look.line)
            .children(lines)
    });
    let written = col()
        .key("report-new")
        .px(PAD)
        .pb(PAD - 2.0)
        .pt(PAD - 2.0)
        .gap(8.0)
        .child(field)
        .children(
            main.report_error()
                .map(|why| alert(look, why).key("report-error")),
        )
        .children(note.map(|note| who_writes(look, note)))
        .child(foot);
    col()
        .on_drop_files(|app: &mut App, paths, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.attach_to_report(|main| main.attach_files_to(WRITING, paths));
            }
        })
        .children(lines)
        .children(attachments::view(look, main, WRITING))
        .child(written)
}

/// Who writes, where that is not what the person is used to, or why nobody does.
fn who_writes(look: &Look, note: Note) -> El {
    match note {
        Note::Says(words) | Note::Alone(words) => quiet(look, &words).key("report-writer"),
        Note::Full(words, other) => col()
            .key("report-writer")
            .gap(8.0)
            .child(alert(look, &words))
            .children(other.then(|| {
                row().child(press(
                    look,
                    "report-instead",
                    "Use another one this time",
                    false,
                    Main::write_report_with_another,
                ))
            })),
    }
}

/// What a press of a key attaches goes into the box, with what is said of it.
fn attach(app: &mut App, paste: impl FnOnce(&mut App) -> bool) -> bool {
    let earlier = app.main_mut().and_then(|main| main.notice.take());
    let taken = paste(app);
    if let Some(main) = app.main_mut() {
        let said = main.notice.take();
        main.notice = earlier;
        if taken {
            main.attach_to_report(|main| main.notice = said);
        }
    }
    taken
}

/// How far it is, and whether it waits for the person.
fn said(report: &Report) -> (&'static str, bool) {
    match report.stage() {
        Stage::Working => ("Being written", false),
        Stage::Asks => ("Has a question", true),
        Stage::Ready => ("Ready to read", true),
        Stage::Stopped => ("Stopped", true),
        Stage::Filed => ("Filed", false),
        Stage::Unsure => ("Sent, not confirmed", false),
    }
}

fn line(look: &Look, name: &str, words: &str, needs: bool) -> El {
    let ink = if needs { look.waiting } else { look.muted };
    row()
        .h(28.0)
        .px(8.0)
        .gap(10.0)
        .radius(8.0)
        .items_center()
        .child(
            text(name.to_owned())
                .font(SMALL)
                .color(look.text)
                .truncate()
                .grow(1.0)
                .min_w(0.0),
        )
        .child(text(words.to_owned()).font(TINY).color(ink))
}

/// One report that is on its way.
fn one(look: &Look, app: &App, main: &Main, report: &Report, rows: usize) -> El {
    // What became of the last reply.
    let said = main.report_says(report);
    let stage = report.stage();
    let thread = report.thread.clone();
    let title = match stage {
        Stage::Ready => "This text will be public".to_owned(),
        _ => report.name(),
    };
    let back = el()
        .key("report-back")
        .role("button")
        .focusable(true)
        .label("Back to a new report")
        .help("Back to a new report")
        .size(24.0, 24.0)
        .radius(8.0)
        .center()
        .hover_fill(look.hover)
        .press_on_return()
        .on_press(meant_for(|main| main.show_report_of(None)))
        .child(icon(&icons::CHEVRON_LEFT, 14.0).color(look.muted));
    let head = row()
        .key("report-head")
        .gap(6.0)
        .items_center()
        .child(back)
        .child(
            text(title)
                .font(SMALL_MEDIUM)
                .color(look.text)
                .truncate()
                .grow(1.0)
                .min_w(0.0),
        );
    let part = col()
        .key("report-one")
        .px(PAD)
        .pt(10.0)
        .pb(PAD - 2.0)
        .gap(10.0)
        .child(head);
    let said = said.map(|said| alert(look, &said).key("report-lost"));
    let foot = || row().key("report-foot").gap(8.0).items_center();
    let space = || el().grow(1.0);
    let (opened, discarded, again) = (thread.clone(), thread.clone(), thread.clone());
    let look_in = press(look, "report-thread", "Open thread", false, move |main| {
        main.close_report_box();
        main.open_thread(&opened);
    });
    let discard = |words: &str, off: bool| {
        press(look, "report-discard", words, off, move |main| {
            main.put_report_away(&discarded)
        })
    };
    match stage {
        Stage::Ready => part
            .child(draft(look, report, rows))
            .children(trouble(look, report))
            .child(
                foot()
                    .child(discard("Discard", report.filing))
                    .child(space())
                    .child(primary(
                        look,
                        "report-file",
                        if report.filing {
                            "Filing…"
                        } else {
                            "File issue"
                        },
                        !report.may_go(),
                        move |main| main.file_report(&thread),
                    )),
            ),
        Stage::Working => part
            .child(
                row()
                    .gap(8.0)
                    .items_center()
                    .child(look.resting_spinner(12.0, look.muted))
                    .child(quiet(look, "An agent is writing the issue.")),
            )
            .child(
                foot()
                    .child(discard("Discard", false))
                    .child(space())
                    .child(look_in),
            ),
        Stage::Asks => {
            let (typed, edited, sent) = (thread.clone(), thread.clone(), thread.clone());
            let field = TextArea::new(&report.reply)
                .label("Your answer")
                .placeholder("Your answer")
                .width(None)
                .auto_grow(2, 6)
                .on_edit_opt(move |app: &mut App| Some(&mut app.report_of(&edited)?.reply))
                .on_change(move |app: &mut App, _: &mut Tx| {
                    if let Some(main) = app.main_mut() {
                        main.report_reply_typed(&typed);
                    }
                })
                .on_submit(move |app: &mut App, _: &mut Tx| {
                    if let Some(main) = app.main_mut() {
                        main.answer_report(&sent);
                    }
                })
                .build(&look.kit)
                .prose()
                .key("report-reply");
            let question = text(report.question().unwrap_or_default().to_owned())
                .font(SMALL.lh(18.0))
                .color(look.text)
                .selectable(true)
                .wrap()
                .key("report-question");
            let off = report.reply.text.trim().is_empty();
            part.child(question).child(field).children(said).child(
                foot()
                    .child(discard("Discard", false))
                    .child(space())
                    .child(primary(look, "report-answer", "Send", off, move |main| {
                        main.answer_report(&again);
                    })),
            )
        }
        Stage::Stopped => {
            let stopped = main.report_stopped(report, app.time());
            part.child(alert(look, &stopped.why).key("report-stopped"))
                .children(said)
                .child(
                    foot()
                        .child(discard("Discard", false))
                        .child(space())
                        .child(look_in)
                        .child(primary(
                            look,
                            "report-again",
                            "Try again",
                            !stopped.again,
                            move |main| {
                                main.answer_report(&again);
                            },
                        )),
                )
        }
        Stage::Filed => {
            let address = report.issue().unwrap_or_default().to_owned();
            part.child(quiet(look, &address).selectable(true).key("report-address"))
                .child(
                    foot()
                        .child(space())
                        .child(discard("Done", false))
                        .child(to_page(look, "report-issue", "Open on GitHub", address)),
                )
        }
        Stage::Unsure => part
            .child(quiet(
                look,
                "GitHub did not say whether it took the issue, so it is not sent again.",
            ))
            .child(
                foot()
                    .child(space())
                    .child(discard("Done", false))
                    .child(to_page(look, "report-issues", "Look on GitHub", issues())),
            ),
    }
}

/// Opens a page on GitHub.
fn to_page(look: &Look, key: &str, words: &str, address: String) -> El {
    Button::new(words)
        .variant(Variant::Secondary)
        .size(Size::Compact)
        .build(look.paint())
        .on_press(move |app: &mut App, tx: &mut Tx| open_link(app, &address, tx))
        .key(key.to_owned())
        .press_on_return()
}

fn issues() -> String {
    "https://github.com/talialabs/talia/issues".to_owned()
}

/// The exact title and text, to change. What may be private is marked in it: what keeps the issue
/// from being filed in one colour, and what only may be a name in another.
fn draft(look: &Look, report: &Report, most: usize) -> El {
    let field = |body: bool, rows: (usize, usize)| {
        let edit = if body { &report.body } else { &report.title };
        let (edited, typed) = (report.thread.clone(), report.thread.clone());
        TextArea::new(edit)
            .label(if body {
                "Text of the issue"
            } else {
                "Title of the issue"
            })
            .width(None)
            .auto_grow(rows.0, rows.1)
            .return_inserts_newline(body)
            .disabled(report.filing)
            .decorations(marks(look, report, &edit.text))
            .on_edit_opt(move |app: &mut App| {
                let report = app.report_of(&edited)?;
                Some(if body {
                    &mut report.body
                } else {
                    &mut report.title
                })
            })
            .on_change(move |app: &mut App, tx: &mut Tx| {
                let now = app.time();
                let main = app.main_mut();
                if let Some(due) = main.and_then(|main| main.report_text_typed(&typed, now)) {
                    tx.wake_at_unix_key(WAKE, due);
                }
            })
            .build(&look.kit)
            .prose()
            .key(if body { "report-body" } else { "report-title" })
    };
    col()
        .key("report-draft")
        .gap(8.0)
        .child(field(false, (1, 3)))
        .child(field(true, (6, most)))
}

fn marks(look: &Look, report: &Report, words: &str) -> Vec<Span> {
    let Some(Ok(checked)) = report.checked() else {
        return Vec::new();
    };
    let of = |found: &[String], ink: rune::Color| {
        let places = talia_native_client::report_box::places(words, found);
        let span = move |place: std::ops::Range<usize>| {
            Span::new(place.start, place.end).bg(ink.alpha(0.22), 1.0)
        };
        places.into_iter().map(span).collect::<Vec<_>>()
    };
    let mut marks = of(&checked.doubtful, look.waiting);
    marks.extend(of(&checked.private, look.failed));
    marks
}

/// What is said under the text: why it cannot be filed, or what to look at.
fn trouble(look: &Look, report: &Report) -> Option<El> {
    let mut said = Vec::new();
    match report.checked() {
        None => said.push(quiet(look, "Checking the text…")),
        Some(Err(why)) => said.push(alert(look, why)),
        Some(Ok(checked)) => {
            if !checked.private.is_empty() {
                let words = format!("Private, change it first: {}", checked.private.join(", "));
                said.push(alert(look, &words).key("report-private"));
            }
            said.extend(checked.problem.as_deref().map(|why| alert(look, why)));
            if !checked.doubtful.is_empty() {
                said.push(quiet(look, "Is a marked word a name?").key("report-doubt"));
            }
        }
    }
    if let Some(number) = report.same {
        let address = format!("{}/{number}", issues());
        said.push(
            row()
                .gap(8.0)
                .items_center()
                .child(
                    quiet(look, "An open issue may say the same.")
                        .grow(1.0)
                        .min_w(0.0),
                )
                .child(to_page(
                    look,
                    "report-same",
                    &format!("Look at #{number}"),
                    address,
                )),
        );
    }
    if let Some(failure) = report.failure() {
        // The look after a refused press is refused for the same reason: said once.
        if !matches!(report.checked(), Some(Err(why)) if *why == failure.why) {
            said.push(alert(look, &failure.why).key("report-failure"));
        }
        let page = failure.page.clone();
        said.extend(page.map(|page| {
            row().child(to_page(
                look,
                "report-page",
                "File it on GitHub's page",
                page,
            ))
        }));
    }
    (!said.is_empty()).then(|| col().key("report-said").gap(6.0).children(said))
}
