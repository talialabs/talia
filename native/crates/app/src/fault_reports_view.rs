//! Settings, Reports: the faults in talia that agents and the person noted, each with the exact
//! text it would have in public, and the button that sends that one. There is no way to send
//! several, or to send later ones by themselves.

use rune::{El, col, el, icon, row, text};
use talia_native_client::fault_reports::{Public, Report, Reports, State};
use talia_native_client::issues::ago;
use talia_native_client::{report_box, settings};
use talia_native_parts::button::{Button, Size, Variant};
use talia_native_parts::group::Group;
use talia_native_parts::values;

use crate::about_view::link_button;
use crate::app::model_picker::{Offer, Place};
use crate::app::report_box::Sign;
use crate::app::{App, Main};
use crate::icons;
use crate::keys::meant_for;
use crate::look::{Look, SMALL, TINY, TITLE};
use crate::model_place_view::controls;
use crate::preferences_view::listed as listed_names;
use crate::settings_page::{card, group, setting, switch};
use crate::sign_in_view::{alert, button, words};
use crate::tools_view::saying;

/// What the button is for, to somebody who has never pressed it.
const ABOUT: [&str; 4] = [
    "Press this button in the window's lower right corner when something in talia is wrong or \
     missing, and say it in your own words.",
    "An agent makes an issue of it, with an account of this server. You read the exact text \
     and can change it. Nothing is published until you press “File issue”.",
    "The issue is public on GitHub, under the account this server is signed in to there. Leave out \
     names and anything private.",
    "An agent looks at the issues there and often repairs the fault by itself.",
];

pub(crate) fn page(look: &Look, app: &App, main: &Main, layer: &mut Vec<El>) -> El {
    col()
        .key("settings-reports-page")
        .gap(values::GROUP_APART)
        .child(own(look, app, main, layer))
        .child(kept(look, main, app.now))
}

/// The person's own reports: what the button is, whether it is there, and those that wait.
fn own(look: &Look, app: &App, main: &Main, layer: &mut Vec<El>) -> El {
    // As it is drawn in the corner (`report_box_view`).
    let sign = el()
        .key("report-button-picture")
        .size(32.0, 32.0)
        .radius(8.0)
        .center()
        .border(1.0, look.line)
        .child(icon(&icons::BUG, 16.0).color(look.muted));
    let about = row()
        .key("report-about")
        .px(16.0)
        .py(14.0)
        .gap(14.0)
        .child(sign)
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(8.0)
                .children(ABOUT.map(|line| words(look, line))),
        );
    let on = main.has_report_button();
    let shown = switch(look, on)
        .key("report-button-shown")
        .label("Show the report button")
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.show_report_button(!on);
            }
        });
    // The box is of the server where one waits, and shows that one first.
    let (state, label) = match app.report_sign() {
        Sign::Quiet => ("Also without the button.", "Write a report"),
        Sign::Working => ("One is being written.", "Open"),
        Sign::NeedsYou => ("One needs you.", "Open"),
    };
    let write = Button::new(label)
        .variant(Variant::Secondary)
        .size(Size::Xs)
        .build(look.paint())
        .on_press(App::show_report_box)
        .key("report-write")
        .press_on_return();
    let rows = vec![
        about,
        setting(
            look,
            "Show the report button",
            "In this app, for every server.",
            None,
            vec![shown],
        ),
        setting(
            look,
            "Written by",
            "Claude can also read your pictures, files and talia's source. The others write from \
             your words only.",
            None,
            writer(look, main, layer),
        ),
        setting(
            look,
            "Report a problem with talia",
            state,
            None,
            vec![write],
        ),
    ];
    group(look, "The report button", rows)
        .build(look.paint())
        .key("settings-report-box")
        .children(not_offered(main).map(|names| {
            words(
                look,
                format!(
                    "Not offered: {names}. A report is written after reading what strangers wrote, \
                     and talia cannot keep {} from using tools then.",
                    if names.contains(" and ") {
                        "them"
                    } else {
                        "it"
                    }
                ),
            )
            .key("report-not-offered")
        }))
}

/// The providers that are on and cannot write one.
fn not_offered(main: &Main) -> Option<String> {
    let config = main.server_config();
    let names: Vec<String> = { settings::providers(config).into_iter() }
        .filter(|one| one.enabled && report_box::keeps_tools(config.value(), &one.instance))
        .map(|one| one.name)
        .collect();
    (!names.is_empty()).then(|| listed_names(&names))
}

/// Who writes a report: any that has usage left, or one of the models that can.
pub(crate) fn writer_model() -> Place {
    Place {
        unset: "Any with usage left",
        clear: Some(Box::new(|main| main.choose_report_writer(None))),
        ..Place::new("report-writer-model", "Written by", offer, |main, model| {
            main.choose_report_writer(Some(&model));
        })
    }
}

fn offer(main: &Main) -> Offer {
    let config = main.server_config().value();
    let Offer { catalog, chosen } = main.report_writers();
    Offer {
        catalog: catalog.only(|instance| report_box::way(config, instance).is_some()),
        chosen,
    }
}

fn writer(look: &Look, main: &Main, layer: &mut Vec<El>) -> Vec<El> {
    let Offer { catalog, chosen } = offer(main);
    let place = writer_model();
    controls(look, main, layer, place, &catalog, chosen.as_ref())
}

/// The faults that agents noted, kept by the server.
fn kept(look: &Look, main: &Main, now: i64) -> El {
    let section = |list: El| Group::new("Reports of faults in talia", list);
    let key = "settings-reports";
    if let Some(problem) = main.fault_reports_problem() {
        let again = button(
            look,
            "reports-again",
            "Try again",
            Variant::Secondary,
            false,
            Main::read_reports,
        );
        return section(alert(look, problem))
            .build(look.paint())
            .key(key)
            .child(row().key("reports-foot").child(again));
    }
    let Some(list) = main.fault_reports() else {
        let reading = words(look, "Reading the reports…").role("status");
        return section(reading).build(look.paint()).key(key);
    };
    let about = words(
        look,
        format!(
            "They are kept on this server and go nowhere by themselves. If you send one, it becomes \
             a public issue of {} under the GitHub account this server is signed in to. Anyone can \
             read it there.",
            list.repository
        ),
    );
    if list.reports.is_empty() {
        let none = saying(look, "No reports", None, None).key("no-reports");
        return section(card(look, vec![none]))
            .note([about])
            .build(look.paint())
            .key(key);
    }
    let rows = list.reports.iter();
    let rows = rows.map(|one| listed(look, main, list, one, now)).collect();
    section(card(look, rows))
        .note([about])
        .build(look.paint())
        .key(key)
        .children((list.left == 0).then(|| {
            words(
                look,
                format!(
                    "{} reports were sent in the last day. The next can be sent tomorrow.",
                    list.per_day
                ),
            )
        }))
        .children(
            (list.more > 0)
                .then(|| words(look, format!("{} older ones are not shown.", list.more))),
        )
}

/// The words of a report in the list: its title, or the beginning of what happened.
fn name(one: &Report) -> String {
    match &one.state {
        State::Ready(public) => public.title.clone(),
        _ => one.actual.clone(),
    }
}

fn listed(look: &Look, main: &Main, list: &Reports, one: &Report, now: i64) -> El {
    let open = main.open_report() == Some(one.id.as_str());
    let times = match one.seen {
        0 | 1 => String::new(),
        many => format!(", met {many} times"),
    };
    let state = match &one.state {
        State::Ready(_) => "Not sent",
        State::Held(_) => "Stays here",
        State::Sent(Some(_)) => "On GitHub",
        State::Sent(None) => "Sent, not confirmed",
    };
    let id = one.id.clone();
    let look_at = button(
        look,
        &format!("report-look-{}", one.id),
        if open { "Close" } else { "Look at it" },
        Variant::Secondary,
        false,
        move |main| main.show_report(&id),
    );
    let title = text(name(one)).font(TITLE).color(look.text);
    let head = row()
        .gap(12.0)
        .items_center()
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(3.0)
                // Open, it stands below in full.
                .child(if open { title.wrap() } else { title.truncate() })
                .child(
                    text(format!("{state}, {}{times}", ago(&one.created_at, now)))
                        .font(TINY)
                        .color(look.muted),
                ),
        )
        .child(look_at);
    col()
        .key(format!("report-{}", one.id))
        .px(16.0)
        .py(12.0)
        .gap(12.0)
        .child(head)
        .children(open.then(|| whole(look, main, list, one)))
}

/// All of a report: what would be public, or why nothing is.
fn whole(look: &Look, main: &Main, list: &Reports, one: &Report) -> El {
    let part = col().key("report-whole").gap(10.0);
    match &one.state {
        State::Ready(public) => part
            .child(words(
                look,
                "This exact text will be public. talia holds back the names it knows. Look for \
                 others before you send it, such as the name of a project you deleted.",
            ))
            .child(exact(look, public))
            .children(failure(look, main, &one.id))
            .child(
                row()
                    .key("report-foot")
                    .justify_end()
                    .child(press(look, main, list, one)),
            ),
        State::Held(why) => part
            .child(said(look, &one.actual))
            .child(words(look, format!("It cannot be sent. {why}"))),
        State::Sent(Some(issue)) => {
            part.child(said(look, &one.actual))
                .child(row().justify_end().child(link_button(
                    look,
                    "report-issue",
                    "Open on GitHub",
                    issue.clone(),
                )))
        }
        State::Sent(None) => part
            .child(said(look, &one.actual))
            .child(words(
                look,
                "It was sent and GitHub did not say whether it took it, so it is not sent again.",
            ))
            .child(row().justify_end().child(link_button(
                look,
                "report-issues",
                "Look on GitHub",
                format!("https://github.com/{}/issues", list.repository),
            ))),
    }
}

fn said(look: &Look, words: &str) -> El {
    text(words.to_owned())
        .font(SMALL)
        .color(look.text)
        .selectable(true)
        .wrap()
}

/// Nothing of it is cut or drawn as something else: every sign that is sent is in view.
fn exact(look: &Look, public: &Public) -> El {
    let part = |key: &str, words: &str| {
        text(words.to_owned())
            .font(TINY.mono())
            .color(look.text)
            .selectable(true)
            .wrap()
            .key(key.to_owned())
    };
    col()
        .gap(12.0)
        .padding(12.0)
        .radius(8.0)
        .border(1.0, look.line)
        .child(part("report-title", &public.title))
        .child(part("report-body", &public.body))
}

fn press(look: &Look, main: &Main, list: &Reports, one: &Report) -> El {
    let sending = main.sending_report().is_some();
    let id = one.id.clone();
    let label = if sending {
        "Sending…"
    } else {
        "Send to GitHub"
    };
    Button::new(label)
        .variant(Variant::Default)
        .size(Size::Xs)
        .disabled(list.left == 0)
        .busy(sending)
        .build(look.paint())
        // A double press on "Look at it" of the report below closes this text and brings the
        // button of that one to where the pointer is. Its second press sends nothing.
        .on_press(meant_for(move |main| main.send_report(&id)))
        .key("report-send")
}

fn failure(look: &Look, main: &Main, id: &str) -> Option<El> {
    let failure = main.report_failure(id)?;
    let page = failure.page.clone();
    Some(
        col()
            .key("report-failure")
            .gap(8.0)
            .child(alert(look, &failure.why))
            .children(page.map(|page| {
                row().child(link_button(
                    look,
                    "report-page",
                    "Send it on GitHub's page",
                    page,
                ))
            })),
    )
}
