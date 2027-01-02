//! What the user has to do for work that waits on them, in the pill as a question stands there: the
//! agent's sentence, why and how, "Done", and a field to say something else ([`crate::ask`]'s). All
//! that runs is folded under it. The words are an agent's: they are drawn as plain text, a command
//! is only copied, and a link stands with the address that it opens.

use rune::{El, Span, Tx, col, el, icon, rich, row, text};
use talia_native_client::background::Line;
use talia_native_client::background::action::{Link, Need, Step};
use talia_native_client::time::Millis;
use talia_native_parts::button::{Button, Size, Variant};

use crate::app::to_do::Told;
use crate::app::{App, Main};
use crate::ask::{self, ANSWER};
use crate::look::{Look, SMALL, TINY, TINY_MEDIUM, TITLE};
use crate::pill_view::{once_still, room};
use crate::{background_view, dictation_view, icons, keys, pane_view, printed, rows};

/// A code of so many characters fits on one line in the lowest and narrowest window.
const SHORT: usize = 14;

/// Where the pill is narrower than this, half of it is too little for "Open GitHub" and its sign.
const HALVES: f32 = 320.0;

/// So many lines of what was last said of it are shown.
const SAID: usize = 2;

/// Tells it from every other one, also from what the same task asked for before.
pub(crate) fn named(request: &str, need: &Need) -> String {
    let marked = need.marked.as_deref().unwrap_or_default();
    format!("{request}:{marked}:{}", need.words).replace('/', " ")
}

/// What is read of the thing to do in the pill, and under it what is pressed and written.
pub(crate) fn in_pill(look: &Look, main: &Main) -> Option<(El, El)> {
    let (request, need) = main.to_do_in_pill()?;
    let shown = main.pill_ask()?;
    let name = named(&request, &need);
    let takes_files = |card: El| match main.answer_files() {
        Some(into) if !main.dictating_answer() => {
            card.on_drop_files(move |app: &mut App, paths, _: &mut Tx| {
                if let Some(main) = app.main_mut() {
                    main.attach_files_to(&into, paths);
                }
            })
        }
        _ => card,
    };
    let words = col()
        .key(format!("action:{}", need.key))
        .role("group")
        .label(need.words.as_str())
        .px(10.0)
        .pt(8.0)
        .gap(4.0)
        .children(ask::whose(look, main, &shown))
        .child(told(look, &need));
    let answer = keys::hands_on_nothing(col(), format!("to-do:{name}"))
        .on_unmount(|app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut()
                && main.ask().is_none()
            {
                main.question_left(None, tx.clock());
            }
        })
        .role("group")
        .label("Your answer to the agent")
        .px(10.0)
        .pt(4.0)
        .pb(8.0)
        .gap(4.0)
        .child(seen(&name))
        .children(answer(look, main, &request, &need, &name));
    Some((takes_files(words), takes_files(answer)))
}

/// Notes when it comes on the screen, for the keys that were meant for what was there before, and
/// takes the caret along where the same task asks for something else while one writes.
fn seen(name: &str) -> El {
    let mark = el().key(format!("seen:{name}"));
    mark.absolute(0.0, 0.0)
        .size(0.0, 0.0)
        .on_mount(|app: &mut App, tx: &mut Tx| {
            let clock = tx.clock();
            let Some(main) = app.main_mut() else {
                return;
            };
            main.question_seen(None, clock);
            let typed = std::mem::take(&mut main.pill.typed_on);
            if typed && tx.focused().is_none_or(|key| key == ANSWER) {
                pane_view::focus_now(main, tx, ANSWER, true);
            }
        })
}

/// The agent's words.
fn told(look: &Look, need: &Need) -> El {
    let action = need.action.as_ref();
    let head = text(need.words.as_str())
        .font(TITLE)
        .color(look.text)
        .wrap_anywhere()
        .selectable(true);
    let why = action.and_then(|action| action.why.as_deref()).map(|why| {
        text(why)
            .font(SMALL)
            .color(look.muted)
            .wrap_anywhere()
            .selectable(true)
    });
    let link = action.and_then(|action| action.link.as_ref());
    let steps = action.map_or(&[][..], |action| &action.steps);
    let many = steps.len() > 1;
    let steps = (!steps.is_empty()).then(|| {
        let steps = steps.iter().zip(1..);
        col()
            .gap(8.0)
            .children(steps.map(|(one, number)| step(look, one, many.then_some(number))))
    });
    col()
        .key("action-told")
        .py(4.0)
        .gap(8.0)
        .child(col().gap(4.0).child(head).children(why))
        .children(link.map(|link| address(look, link)))
        .children(steps)
}

/// Where it is done and "Done", side by side as the choices of a question, then what was said of it
/// from here, and the field for more.
fn answer(look: &Look, main: &Main, request: &str, need: &Need, name: &str) -> Vec<El> {
    // Not laid out yet for this one: the field would show the words of another.
    let Some(asked) = main.to_do_ask() else {
        return Vec::new();
    };
    let speaks = main.dictating_answer();
    let (given, held) = main.to_do_words(request);
    let last = main.told_of(need);
    let field = ask::own_field(
        look,
        main,
        "Something to tell the agent",
        match last {
            Some(_) => "Tell the agent something else…",
            None => "Or tell the agent something…",
        },
        speaks,
    );
    let sign = icon(&icons::SEND, 16.0).color(look.panel);
    let why = held.filter(|_| given || main.no_answer_now().is_some());
    let ready = given && held.is_none() && !speaks;
    let send = ask::own_send(look, "Send to the agent", sign, ready, why, name, None);
    let after = { dictation_view::answer_button(look, main, true).into_iter() }.chain([send]);
    let attached = "Attach files for the agent";
    let line = ask::own_line(look, main, None, Some(field), attached, speaks, after);
    let error = asked.error.as_ref().map(|error| {
        col()
            .key("action-error")
            .role("alert")
            .child(text(error.as_str()).font(TINY).color(look.failed).wrap())
    });
    let narrow = room(look, main) < HALVES;
    let ends = ends(look, narrow, request, need, name, (given, held, speaks));
    { Some(ends).into_iter() }
        .chain(last.map(|last| said(look, last)))
        .chain([line.key("action-line")])
        .chain(error)
        .collect()
}

/// What comes under a hand on its way is not pressed: another need, or another address, takes the
/// place of one that goes. `given`: there are words, which go along; `held`: why nothing goes now.
fn ends(
    look: &Look,
    narrow: bool,
    request: &str,
    need: &Need,
    name: &str,
    (given, held, speaks): (bool, Option<&'static str>, bool),
) -> El {
    let link = { need.action.as_ref() }.and_then(|action| action.link.as_ref());
    let off = held.is_some() || speaks;
    let done = Button::new("Done").unavailable(off).variant(match link {
        Some(_) => Variant::Secondary,
        None => Variant::Default,
    });
    let done = match held.or(given.then_some("What you wrote goes along")) {
        Some(words) => done.help(words),
        None => done,
    };
    let done = { done.build(look.paint()).grow(1.0).shrink_by(0.0) }
        .key("action-done")
        .label(format!("Done: {}", need.words))
        .preserve_focus_on_press(true);
    let done = keys::comes(done, format!("{name}:done"));
    let request = request.to_owned();
    let done = match off {
        true => done,
        false => done.on_press(once_still(keys::answers_question(
            None,
            move |app, _, tx| {
                if let Some(main) = app.main_mut() {
                    main.say_done(&request, tx);
                }
            },
        ))),
    };
    let opens = link.map(|link| {
        let href = link.href.clone();
        let button = Button::new(link.label.as_deref().unwrap_or("Open page"))
            .variant(Variant::Default)
            .trailing(&icons::EXTERNAL)
            .help(link.href.as_str())
            .build(look.paint());
        // In a narrow window its name gets the room that "Done" does not need: how much each takes
        // goes by these shares alone, not by its words.
        { button.grow(if narrow { 2.0 } else { 1.0 }).min_w(0.0) }
            .key("action-link")
            .on_press(once_still(move |app: &mut App, tx: &mut Tx| {
                crate::about_view::open_link(app, &href, tx);
            }))
    });
    row()
        .key("action-ends")
        .gap(6.0)
        .children(opens)
        .child(done)
}

/// That the last words about it went off, and which they were.
fn said(look: &Look, last: &Told) -> El {
    let what = match (last.words.is_empty(), last.files) {
        (false, _) => {
            let words = last.words.split_whitespace().collect::<Vec<_>>().join(" ");
            format!("\u{201c}{words}\u{201d}")
        }
        (true, 1) => "1 file".to_owned(),
        (true, count) => format!("{count} files"),
    };
    let (sign, words) = match last.arrived {
        true => (
            icon(&icons::CHECK, 12.0).color(look.muted),
            format!("Sent to the agent: {what}"),
        ),
        false => (look.spinner(12.0, look.muted), format!("Sending: {what}")),
    };
    row()
        .key("action-said")
        .role("status")
        .label(words.as_str())
        .pt(4.0)
        .px(2.0)
        .gap(6.0)
        .items_start()
        .child(row().h(16.0).shrink_by(0.0).items_center().child(sign))
        .child(
            text(words)
                .font(TINY)
                .color(look.muted)
                .wrap_anywhere()
                .max_lines(SAID)
                .grow(1.0)
                .min_w(0.0),
        )
}

/// The whole address, with whose page it is in the ink of the text.
fn address(look: &Look, link: &Link) -> El {
    let host = Span::new(link.host.start, link.host.end).color(look.text);
    rich(link.href.as_str(), vec![host])
        .font(TINY)
        .color(look.muted)
        .wrap_anywhere()
        .help(link.href.as_str())
}

fn step(look: &Look, step: &Step, number: Option<usize>) -> El {
    let number = number.map(|number| {
        row()
            .size(17.0, 17.0)
            .shrink_by(0.0)
            .center()
            .radius(8.5)
            .fill(look.text.alpha(0.08))
            .child(text(number.to_string()).font(TINY_MEDIUM).color(look.muted))
    });
    let words = (!step.words.is_empty()).then(|| {
        text(step.words.as_str())
            .font(SMALL)
            .color(look.text)
            .wrap_anywhere()
            .selectable(true)
    });
    let command = { step.command.as_deref() }.map(|words| copied(look, words, true));
    let code = { step.code.as_deref() }.map(|words| copied(look, words, false));
    row().gap(9.0).items_start().children(number).child(
        col()
            .grow(1.0)
            .min_w(0.0)
            .gap(5.0)
            .children(words)
            .children(command)
            .children(code),
    )
}

/// A command or a code, on a ground of its own and with a button that copies it.
fn copied(look: &Look, words: &str, command: bool) -> El {
    // A short code is as wide as it is; anything else has the whole width to wrap in.
    let short = !command && words.chars().count() <= SHORT;
    let (label, font) = match command {
        true => ("Copy command", printed::CODE),
        false => ("Copy code", TITLE.mono()),
    };
    let shown = talia_native_client::approval_text::named(words);
    let sign = command.then(|| text("$").font(printed::CODE).color(look.muted));
    let ground = row()
        .pl(10.0)
        .pr(2.0)
        .py(2.0)
        .gap(8.0)
        .radius(8.0)
        .items_center()
        .min_w(0.0)
        .fill(look.text.alpha(0.06))
        .children(sign)
        .child({
            let shown = text(shown).font(font).color(look.text).selectable(true);
            match short {
                true => shown,
                false => shown.wrap_anywhere().min_w(0.0).grow(1.0),
            }
        })
        .child(rows::copy_button(
            look.muted, look.hover, "copy", label, words,
        ));
    match short {
        true => row().child(ground),
        false => ground,
    }
}

/// All that runs, folded to one line until it is asked for: first what waits for the user, then the
/// rest, and what the turn does (`rows`). One Stop ends all of it, so it stands over all of it.
pub(crate) fn work(
    look: &Look,
    main: &Main,
    now: Millis,
    (user, own): (&Line, Option<&Line>),
    rows: Vec<El>,
) -> El {
    let open = main.work_unfolded();
    let count = user.tasks.len() + own.map_or(0, |own| own.tasks.len());
    let fold = Button::new(format!("Running in the background ({count})"))
        .variant(Variant::GhostMuted)
        .size(Size::Xs)
        .trailing(match open {
            true => &icons::CHEVRON_UP,
            false => &icons::CHEVRON_DOWN,
        })
        .build(look.paint())
        .key("action-work-fold")
        .expanded(open)
        .min_w(0.0)
        .on_press(once_still(|app: &mut App, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.fold_work();
            }
        }));
    let head = row()
        .h(24.0)
        .gap(8.0)
        .items_center()
        .child(row().grow(1.0).min_w(0.0).child(fold))
        .children(open.then(|| background_view::stop(look, main, now, "action-work")));
    let listed = open.then(|| {
        let own = own.map(|own| background_view::entries(look, main, now, own));
        col()
            .px(8.0)
            .gap(8.0)
            .children(background_view::entries(look, main, now, user))
            .children(own.into_iter().flatten())
            .children(rows)
    });
    col()
        .key("action-work")
        .px(6.0)
        .py(5.0)
        .gap(6.0)
        .child(head)
        .children(listed)
}
