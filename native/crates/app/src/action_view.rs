//! What the user has to do for work that waits on them, in the opened pill: the agent's sentence, why
//! and how, and under it all that runs. The words are an agent's: they are drawn as plain text, a
//! command is only copied, and a link stands with the address that it opens.

use rune::{El, Span, Tx, col, rich, row, text};
use talia_native_client::background::action::{Link, Need, Step};
use talia_native_client::background::{Line, elapsed_seconds};
use talia_native_client::time::Millis;
use talia_native_parts::button::{Button, Size, Variant};

use crate::app::{App, Main};
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY, TINY_MEDIUM, TITLE};
use crate::pill_view::{Part, once_still};
use crate::{background_view, icons, printed, rows};

/// What the buttons take of a part, with the gap over them.
pub(crate) const ENDS: f32 = 24.0 + GAP;
const GAP: f32 = 8.0;

/// A code of so many characters fits on one line in the lowest and narrowest window.
const SHORT: usize = 14;

/// Each thing to do as a part of the pill, then what runs. `apart`: the buttons of the only one stand
/// under all of it, where they do not scroll away ([`foot`]).
pub(crate) fn sections(
    look: &Look,
    main: &Main,
    now: Millis,
    (user, own): (&Line, Option<&Line>),
    apart: bool,
) -> Vec<Part> {
    let needs = user.needs();
    let alone = needs.len() == 1;
    let takes = main.takes_done();
    let mut parts: Vec<Part> = { needs.iter() }
        .map(|need| {
            let ends = (!(alone && apart)).then(|| ends(look, need, takes));
            let part = one(look, need, now, alone, apart).children(ends);
            (format!("need:{}", need.key), part)
        })
        .collect();
    parts.push(("work".to_owned(), work(look, main, now, user, own)));
    parts
}

/// The buttons of the only thing to do, for the foot of the pill; with several, each keeps its own.
pub(crate) fn foot(look: &Look, main: &Main, user: &Line) -> Option<El> {
    match &*user.needs() {
        [only] => Some(ends(look, only, main.takes_done()).px(13.0).py(GAP)),
        _ => None,
    }
}

/// `alone`: the pill's own line counts the time of the only one. `apart`: its button does not stand
/// under it, so the address is not left to the end, where nobody may scroll to.
fn one(look: &Look, need: &Need, now: Millis, alone: bool, apart: bool) -> El {
    let action = need.action.as_ref();
    let time = need.since.filter(|_| !alone).map(|since| {
        text(elapsed_seconds(now - since))
            .font(TINY)
            .color(look.muted)
            .font_features([(*b"tnum", 1)])
            .shrink_by(0.0)
    });
    let head = row()
        .gap(8.0)
        .items_start()
        .child(
            text(need.words.as_str())
                .font(SMALL_MEDIUM)
                .color(look.text)
                .wrap_anywhere()
                .selectable(true)
                .min_w(0.0)
                .grow(1.0),
        )
        .children(time);
    let why = action.and_then(|action| action.why.as_deref()).map(|why| {
        text(why)
            .font(TINY)
            .color(look.muted)
            .wrap_anywhere()
            .selectable(true)
    });
    let steps = action.map_or(&[][..], |action| &action.steps);
    let many = steps.len() > 1;
    let steps = (!steps.is_empty()).then(|| {
        let steps = steps.iter().zip(1..);
        col()
            .gap(8.0)
            .children(steps.map(|(one, number)| step(look, one, many.then_some(number))))
    });
    let link = action.and_then(|action| action.link.as_ref());
    let link = link.map(|link| address(look, link));
    let (before, after) = if alone && apart {
        (link, None)
    } else {
        (None, link)
    };
    col()
        .key(format!("action:{}", need.key))
        .role("group")
        .label(need.words.as_str())
        .px(13.0)
        .pt(11.0)
        .pb(9.0)
        .gap(GAP)
        .child(col().gap(3.0).child(head).children(why))
        .children(before)
        .children(steps)
        .children(after)
}

/// Where it is done, and "Done". What comes under a hand on its way is not pressed: another need, or
/// another address, takes the place of one that goes.
fn ends(look: &Look, need: &Need, takes: bool) -> El {
    let link = { need.action.as_ref() }.and_then(|action| action.link.as_ref());
    let key = need.key.clone();
    let done = Button::new("Done")
        .disabled(!takes)
        .variant(match link {
            Some(_) => Variant::Secondary,
            None => Variant::Default,
        })
        .size(Size::Xs)
        .build(look.paint())
        .key("action-done")
        .label(format!("Done: {}", need.words))
        .shrink_by(0.0)
        .on_press(once_still(move |app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.say_done(&key, tx);
            }
        }));
    let opens = link.map(|link| {
        let href = link.href.clone();
        Button::new(link.label.as_deref().unwrap_or("Open page"))
            .variant(Variant::Default)
            .size(Size::Xs)
            .trailing(&icons::EXTERNAL)
            .help(link.href.as_str())
            .build(look.paint())
            .key("action-link")
            .min_w(0.0)
            .on_press(once_still(move |app: &mut App, tx: &mut Tx| {
                crate::about_view::open_link(app, &href, tx);
            }))
    });
    row()
        .gap(6.0)
        .items_center()
        .justify_end()
        .children(opens)
        .child(done)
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

/// All that runs: first what waits for the user, then the rest. One Stop ends all of it, so it
/// stands over all of it.
fn work(look: &Look, main: &Main, now: Millis, user: &Line, own: Option<&Line>) -> El {
    let head = row()
        .h(24.0)
        .gap(8.0)
        .items_center()
        .child(
            text("Running in the background")
                .font(TINY)
                .color(look.muted)
                .min_w(0.0)
                .grow(1.0)
                .truncate(),
        )
        .child(background_view::stop(look, main, now, "action-work"));
    let own = own.map(|own| background_view::entries(look, main, now, own));
    col()
        .key("action-work")
        .pl(13.0)
        .pr(8.0)
        .pt(5.0)
        .pb(9.0)
        .gap(6.0)
        .child(head)
        .child(
            col()
                .pr(5.0)
                .gap(8.0)
                .children(background_view::entries(look, main, now, user))
                .children(own.into_iter().flatten()),
        )
}
