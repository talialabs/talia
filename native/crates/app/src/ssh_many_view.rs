//! Settings, "Environments": the list of the person's own hosts, to connect several at once.

use rune::{El, col, el, row, text};
use talia_native_parts::button::{Button, Size, Variant};
use talia_native_parts::checkbox::Checkbox;

use crate::app::App;
use crate::app::ssh_many::{How, Many, Row};
use crate::look::{Look, SMALL, TINY};
use crate::settings_page::{card, heading};

const ABOUT: &str = "Connect the machines that your SSH settings name, several at once. talia has to be installed on them.";
const CHOOSE: &str = "Tick the ones to connect. They are signed in to over SSH one after the other, and \
     you are asked for passwords as ssh asks. talia's server is started there; nothing is installed.";
const NONE: &str = "Your SSH settings name no machine that is not here yet.";

pub(crate) fn section(look: &Look, app: &App) -> El {
    let many = app.ssh.many.as_ref();
    let words = |words: &str| text(words.to_owned()).font(TINY).color(look.muted).wrap();
    let open = many.is_none().then(|| {
        Button::new("Choose…")
            .variant(Variant::Secondary)
            .size(Size::Compact)
            .build(look.paint())
            .on_press(|app: &mut App| app.ssh_many_open())
            .key("ssh-many-open")
            .label("Choose machines to connect over SSH")
            .press_on_return()
    });
    let head = row()
        .key("ssh-many-head")
        .gap(8.0)
        .items_center()
        .child(heading(look, "Your machines over SSH"))
        .child(el().grow(1.0))
        .children(open);
    let about = match many {
        None => ABOUT,
        Some(many) if many.rows.is_empty() => NONE,
        Some(_) => CHOOSE,
    };
    col()
        .key("ssh-many")
        .gap(8.0)
        .child(head)
        .child(words(about).key("ssh-many-about"))
        .children(many.filter(|many| !many.rows.is_empty()).map(|many| {
            let rows = many.rows.iter().map(|one| host(look, one)).collect();
            card(look, rows)
                .key("ssh-many-hosts")
                .role("list")
                .label("Machines of your SSH settings")
        }))
        .children(many.map(|many| ends(look, many)))
}

fn host(look: &Look, one: &Row) -> El {
    let key = one.host.target.key();
    let name = one.host.name();
    let (state, color) = match &one.how {
        How::Offered | How::Failed(_) => (String::new(), look.muted),
        How::Waits => ("Waits".to_owned(), look.muted),
        How::Connecting => ("Connecting…".to_owned(), look.muted),
        How::Added(label) => (format!("Added as \u{201c}{label}\u{201d}"), look.text),
    };
    let tiny = |words: String, color| text(words).font(TINY).color(color);
    let toggled = key.clone();
    let tick = Checkbox::new(one.ticked)
        .label(format!("Connect {name}"))
        .hide_label()
        .disabled(!one.is_free())
        .on_toggle(move |app: &mut App| app.ssh_many_tick(&toggled))
        .build(look.paint())
        .key(format!("ssh-many-tick:{key}"));
    let line = row()
        .gap(10.0)
        .items_center()
        .child(tick)
        .child(
            text(name)
                .font(SMALL)
                .color(look.text)
                .min_w(0.0)
                .truncate(),
        )
        .children({ one.host.was_in_other_app }.then(|| tiny("was in T3 Code".into(), look.faint)))
        .child(el().grow(1.0))
        .children((!state.is_empty()).then(|| tiny(state, color).min_w(0.0).truncate()));
    let why = match &one.how {
        How::Failed(why) => Some(tiny(why.clone(), look.failed).wrap().key("why")),
        _ => None,
    };
    col()
        .key(format!("ssh-many-host:{key}"))
        .role("listitem")
        .px(12.0)
        .py(8.0)
        .gap(4.0)
        .child(line)
        .children(why)
}

fn ends(look: &Look, many: &Many) -> El {
    let chosen = many.chosen();
    let words = match chosen {
        0 if many.is_busy() => "Connecting…".to_owned(),
        0 => "Connect".to_owned(),
        1 => "Connect 1 machine".to_owned(),
        more => format!("Connect {more} machines"),
    };
    let connect = (!many.rows.is_empty()).then(|| {
        Button::new(words)
            .variant(Variant::Default)
            .size(Size::Compact)
            .disabled(chosen == 0)
            .build(look.paint())
            .on_press(|app: &mut App| app.ssh_many_connect())
            .key("ssh-many-connect")
    });
    let close = Button::new("Close")
        .variant(Variant::Ghost)
        .size(Size::Compact)
        .build(look.paint())
        .on_press(|app: &mut App| app.ssh_many_close())
        .key("ssh-many-close");
    // At the other end: the words of the first button change under a second press.
    row()
        .key("ssh-many-ends")
        .gap(8.0)
        .children(connect)
        .child(el().grow(1.0))
        .child(close)
}
