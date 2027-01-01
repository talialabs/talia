//! A pull request's title and description rewritten in place, and the pickers of its labels and
//! reviewers.

use rune::{El, Key, KeyEvent, ScrollSpec, Side, Tx, col, el, row, text};
use rune_kit::{TextArea, TextInput};
use talia_native_client::commits::pulls::Detail;
use talia_native_client::pull_edit::{self, Person};
use talia_native_parts::button::{Button, Size, Variant};

use crate::app::comment_help::Field;
use crate::app::pull_edit::{Kind, Part, Picker};
use crate::app::{App, Main};
use crate::floats::Floats as _;
use crate::git_actions::pull::{card, quiet};
use crate::issues_view::{choice, dot};
use crate::left::Left as _;
use crate::look::{Look, SMALL, TINY, TINY_MEDIUM, TITLE};
use crate::opened::{opened, opened_in_pane};
use crate::pane_view;
use crate::prose::Prose as _;
use crate::{comment_help_view, icons};

fn act(app: &mut App, change: impl FnOnce(&mut Main)) {
    if let Some(main) = app.main_mut() {
        change(main);
    }
}

/// A button at the end of a title or a heading. It reaches over the line above and below, so that the
/// line is as high without it, and nothing under it moves when it comes or goes.
fn beside_line(button: El) -> El {
    button.my(-6.0)
}

/// Save and Cancel under a field being rewritten.
fn saving(look: &Look, main: &Main, page: &str, part: Part, ready: bool) -> El {
    let busy = main.pull_saving(part);
    let key = match part {
        Part::Title => "pull-title",
        Part::Body => "pull-body",
    };
    let cancel = Button::new("Cancel")
        .variant(Variant::Ghost)
        .size(Size::Compact)
        .disabled(busy)
        .build(look.paint())
        .on_press(cancel_press(page, part))
        .key(format!("{key}-cancel"));
    let changed = main.pull_field_changed(part);
    let words = if busy {
        "Saving..."
    } else if changed.is_some() {
        "Save over it"
    } else {
        "Save"
    };
    let save = Button::new(words)
        .variant(Variant::Default)
        .size(Size::Compact)
        .disabled(!ready)
        .busy(busy)
        .build(look.paint())
        .on_press(save(page, part))
        .key(format!("{key}-save"));
    let buttons = row()
        .key(format!("{key}-buttons"))
        .gap(8.0)
        .child(el().grow(1.0))
        .child(cancel)
        .child(save);
    let other = changed.map(|now| {
        let said = "Somebody changed it on the host since you began. It now reads:";
        col()
            .key(format!("{key}-changed"))
            .gap(4.0)
            .child(quiet(look, said.to_owned()))
            .child(text(now.to_owned()).font(SMALL).color(look.text).wrap())
    });
    col()
        .key(format!("{key}-saving"))
        .gap(8.0)
        .children(other)
        .child(buttons)
}

fn save(page: &str, part: Part) -> impl Fn(&mut App) + use<> {
    let page = page.to_owned();
    move |app: &mut App| {
        let now = app.time();
        act(app, |main| main.save_pull_edit(&page, part, now));
    }
}

fn cancel_press(page: &str, part: Part) -> impl Fn(&mut App) + use<> {
    let page = page.to_owned();
    move |app: &mut App| act(app, |main| main.cancel_pull_edit(&page, part))
}

/// The title, or the field that renames it.
pub(crate) fn title(look: &Look, main: &Main, detail: &Detail) -> El {
    let Some(typed) = main.pull_field(Part::Title) else {
        let words = text(detail.title.clone())
            .font(TITLE)
            .color(look.title)
            .wrap()
            .grow(1.0)
            .min_w(0.0);
        let edit = (main.pull_may_write() && pull_edit::can_edit(detail)).then(|| {
            Button::new("Edit title")
                .variant(Variant::Ghost)
                .size(Size::Compact)
                .build(look.paint())
                .on_press(|app: &mut App| act(app, |main| main.edit_pull(Part::Title)))
                .key("pull-title-edit")
        });
        return row()
            .key("pull-title")
            .gap(8.0)
            .child(words)
            .children(edit.map(beside_line));
    };
    let busy = main.pull_saving(Part::Title);
    let page = main.pull_key().unwrap_or_default();
    let entered = save(&page, Part::Title);
    let left = cancel_press(&page, Part::Title);
    let changed = main.pull_field_changed(Part::Title).is_some();
    let pane = main.pane();
    let input = TextInput::new(typed)
        .label("Pull request title")
        .width(None)
        .disabled(busy)
        .on_edit(move |app: &mut App| {
            app.field_of(pane, |main| main.pull_field_mut(pane, Part::Title))
        })
        .on_key_preview(move |app: &mut App, event: &KeyEvent, _: &mut Tx| {
            if event.key == Key::Enter {
                // Over somebody else's title only by the button that says so.
                if !changed {
                    entered(app);
                }
                return true;
            }
            let escape = event.key == Key::Escape;
            if escape {
                left(app);
            }
            escape
        })
        .build(&look.kit)
        .prose()
        .key("pull-title-field");
    let input = opened_in_pane(input, "pull-title-field");
    let ready = !typed.text.trim().is_empty();
    col().key("pull-title").gap(8.0).child(input).child(saving(
        look,
        main,
        &page,
        Part::Title,
        ready,
    ))
}

/// The heading of the description, and its words or the field that rewrites them. Folded away,
/// the field keeps what was typed (`PullRequestSection`'s `keepMounted`), and "Edit" goes with it.
pub(crate) fn description(look: &Look, main: &Main, detail: &Detail) -> [El; 2] {
    let typed = main.pull_field(Part::Body);
    let may = main.pull_may_write() && pull_edit::can_edit(detail);
    let shut = crate::pull_description_view::shut(main);
    let edit = (typed.is_none() && may && !shut).then(|| {
        Button::new("Edit description")
            .variant(Variant::Ghost)
            .size(Size::Compact)
            .build(look.paint())
            .on_press(|app: &mut App| act(app, |main| main.edit_pull(Part::Body)))
            .key("pull-body-edit")
    });
    let head = row()
        .key("pull-body-head")
        .items_center()
        .flex_wrap()
        .child(crate::pull_description_view::title(look, main))
        .child(el().grow(1.0))
        // It goes while the description is rewritten or folded away.
        .children(edit.map(beside_line));
    let body = match typed {
        _ if shut => el().key("pull-body-shut"),
        None => crate::pull_description_view::words(look, main, detail),
        Some(typed) => {
            let busy = main.pull_saving(Part::Body);
            let page = main.pull_key().unwrap_or_default();
            let submitted = save(&page, Part::Body);
            let changed = main.pull_field_changed(Part::Body).is_some();
            let pane = main.pane();
            let area = TextArea::new(typed)
                .label("Description")
                .placeholder("Describe the change")
                .width(None)
                .auto_grow(4, 14)
                .return_inserts_newline(true)
                .disabled(busy)
                .on_edit(move |app: &mut App| {
                    app.field_of(pane, |main| main.pull_field_mut(pane, Part::Body))
                })
                .on_submit(move |app: &mut App, _: &mut Tx| {
                    if !changed {
                        submitted(app);
                    }
                });
            let area = comment_help_view::field(look, main, Field::Body, "pull-body-field", area);
            let area = opened_in_pane(area, "pull-body-field");
            col()
                .key("pull-body-editing")
                .gap(8.0)
                .child(area)
                .child(saving(look, main, &page, Part::Body, true))
        }
    };
    [head, body]
}

fn note(look: &Look, key: &str, words: String) -> El {
    quiet(look, words).key(key.to_owned()).px(8.0).py(4.0)
}

fn label_rows(look: &Look, picker: &Picker) -> Vec<El> {
    let labels = match &picker.labels {
        None => return vec![note(look, "pick-loading", "Loading…".to_owned())],
        Some(Err(error)) => {
            let words = format!("The labels could not be read. {error}");
            return vec![note(look, "pick-failed", words)];
        }
        Some(Ok(labels)) => labels,
    };
    let query = &picker.query.text;
    let found = pull_edit::matching_labels(&labels.candidates, query);
    let mut rows: Vec<El> = Vec::new();
    if found.is_empty() {
        let words = if query.is_empty() {
            "This repository has no labels."
        } else {
            "No label matches that."
        };
        rows.push(note(look, "pick-none", words.to_owned()));
    }
    let ticked = |name: &str, applied| pull_edit::is_selected(&picker.label_draft, name, applied);
    rows.extend(found.iter().map(|label| {
        let name = label.name.clone();
        choice(
            look,
            format!("pick-label:{name}"),
            dot(look, label.color.as_deref()),
            &label.name,
            label.description.as_deref(),
            ticked(&label.name, label.is_applied),
        )
        .on_press(move |app: &mut App| act(app, |main| main.toggle_pull_candidate(&name)))
    }));
    if labels.truncated {
        let words = "This repository has more labels than are listed here. Apply the rest on the \
                     host.";
        rows.push(note(look, "pick-cut", words.to_owned()));
    }
    let applied = labels.candidates.iter();
    let applied = applied
        .filter(|one| ticked(&one.name, one.is_applied))
        .count();
    let words = format!("{applied} applied · Changes save when you close");
    rows.push(note(look, "pick-footer", words));
    rows
}

fn person_row(look: &Look, picker: &Picker, person: &Person) -> El {
    let key = person.key();
    let on = pull_edit::is_selected(&picker.people_draft, &key, person.is_requested);
    let more = match (person.is_requested, on) {
        (true, true) => Some("Pending"),
        (true, false) => Some("Request will be taken back"),
        (false, true) => Some("Will be asked"),
        _ => person.suggestion.as_deref(),
    };
    let sign = dot(look, None);
    choice(
        look,
        format!("pick-person:{key}"),
        sign,
        &person.login,
        more,
        on,
    )
    .on_press(move |app: &mut App| act(app, |main| main.toggle_pull_reviewer(&key)))
}

fn people_rows(look: &Look, detail: &Detail, picker: &Picker) -> Vec<El> {
    let loaded = match &picker.people {
        None => return vec![note(look, "pick-loading", "Loading…".to_owned())],
        Some(Err(error)) => {
            let words = format!("The people with access could not be read. {error}");
            return vec![note(look, "pick-failed", words)];
        }
        Some(Ok(people)) => people,
    };
    let query = picker.query.text.trim();
    let searched = picker.found();
    let extra = match searched {
        Some(Ok(found)) => found.candidates.as_slice(),
        _ => &[],
    };
    let found = pull_edit::matching_people(&loaded.candidates, extra, query);
    let searchable = detail.capabilities.reviewers.search_candidates == Some(true);
    let mut rows: Vec<El> = Vec::new();
    if found.is_empty() {
        let waiting =
            pull_edit::host_query(Some(loaded), searchable, query).is_some() && searched.is_none();
        let words = match searched {
            _ if waiting => "Loading…".to_owned(),
            Some(Err(error)) => format!("The people with access could not be read. {error}"),
            _ if query.is_empty() => "Nobody else has access to this repository.".to_owned(),
            _ => "Nobody with access matches that.".to_owned(),
        };
        rows.push(note(look, "pick-none", words));
    }
    for (heading, person) in pull_edit::grouped(found) {
        if let Some(words) = heading {
            rows.push(note(look, &format!("pick-group:{words}"), words.to_owned()));
        }
        rows.push(person_row(look, picker, person));
    }
    let answered = searched.map(|one| match one {
        Ok(found) => Ok(found.truncated),
        Err(error) => Err(error.as_str()),
    });
    if let Some(words) = pull_edit::truncation(Some(loaded), searchable, query, answered) {
        rows.push(note(look, "pick-cut", words));
    }
    rows
}

/// What stays under the reviewers: nobody is asked but by this button, which says whom.
fn send(look: &Look, page: &str, words: Option<String>) -> El {
    let Some(words) = words else {
        let hint = "Nobody is asked until you press the button that names them".to_owned();
        return note(look, "pick-footer", hint);
    };
    let (page, said) = (page.to_owned(), words.clone());
    col()
        .key("pick-send")
        .role("button")
        .focusable(true)
        .preserve_focus_on_press(true)
        .label(words.clone())
        .px(8.0)
        .py(5.0)
        .radius(7.0)
        .border(1.0, look.edge)
        .hover_fill(look.hover)
        .child(text(words).font(SMALL).color(look.title).wrap().w_full())
        .on_press(move |app: &mut App| act(app, |main| main.send_pull_reviewers(&page, &said)))
}

/// The open list, under the button that opened it, and what closes it from outside.
fn picker(
    look: &Look,
    main: &Main,
    detail: &Detail,
    open: &Picker,
    anchor: &'static str,
) -> [El; 2] {
    let (search, rows) = match open.kind {
        Kind::Labels => ("Search labels", label_rows(look, open)),
        Kind::Reviewers => ("Search people with access", people_rows(look, detail, open)),
    };
    let pane = main.pane();
    let input = TextInput::new(&open.query)
        .label(search)
        .placeholder(search)
        .width(None)
        .height(28.0)
        .text_style(SMALL)
        .leading_icon(&icons::SEARCH)
        .leading_icon_size(14.0)
        .on_edit(move |app: &mut App| app.field_of(pane, |main| main.pull_picker_query_mut(pane)))
        .build(&look.kit)
        .key("pick-search");
    let input = opened(input, "pick-search");
    let scrim = crate::floats::scrim(
        "pick-scrim",
        pane_view::way_back(main, anchor),
        |app: &mut App| act(app, Main::close_pull_picker),
    );
    let footer = (open.kind == Kind::Reviewers)
        .then(|| main.pull_key())
        .flatten()
        .map(|page| send(look, &page, main.pull_reviewer_words()));
    let rows = col()
        .key("pick-rows")
        .max_h(300.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .children(rows);
    let list = col()
        .key("pick-menu")
        .surface("menu")
        .label(search)
        .w(300.0)
        .padding(4.0)
        .radius(10.0)
        .fill(look.raised)
        .border(1.0, look.edge)
        .box_shadow(look.raised_shadow)
        // A press on a row leaves the caret in the search field.
        .preserve_focus_on_press(true)
        // Before the search field, which takes Escape to leave itself.
        .on_key_preview(|app: &mut App, event: &KeyEvent, _: &mut Tx| {
            if event.key != Key::Escape {
                return false;
            }
            act(app, Main::close_pull_picker);
            true
        })
        // Wherever else the keyboard is: the running turn is not stopped under the list.
        .closes(|app: &mut App| act(app, Main::close_pull_picker))
        .child(input)
        .child(rows)
        .children(footer)
        .anchored(
            pane_view::way_back(main, anchor),
            Side::Bottom,
            rune::Align::Start,
            4.0,
        );
    [scrim, list]
}

/// The open list of labels or people. It is mounted at the window's root: inside the page,
/// what comes after its button would be painted over it and would take its presses.
pub(crate) fn overlay(look: &Look, main: &Main) -> Option<[El; 2]> {
    let open = main.pull_picker()?;
    let detail = main.pull_page()?.detail.as_ref()?;
    let anchor = match open.kind {
        Kind::Labels => "pull-labels",
        Kind::Reviewers => "pull-reviewers",
    };
    Some(picker(look, main, detail, open, anchor))
}

/// The button that changes who is asked to review, and why it cannot be pressed.
pub(crate) fn ask(look: &Look, main: &Main, detail: &Detail) -> (Option<El>, Option<El>) {
    let reviewers = &detail.capabilities.reviewers;
    let offered = reviewers.request && reviewers.list_candidates && main.pull_may_write();
    let Some(page) = main.pull_key().filter(|_| offered) else {
        return (None, None);
    };
    let allowed = detail.viewer_permissions.request_reviewers;
    let button = picker_button(
        look,
        main,
        &page,
        Kind::Reviewers,
        "pull-reviewers",
        "Request a review",
        allowed,
    );
    let why = (!allowed).then(|| {
        let why = "Asking someone to review needs write access on this repository";
        quiet(look, why.to_owned()).key("pull-reviewers-why")
    });
    (Some(button), why)
}

fn picker_button(
    look: &Look,
    main: &Main,
    page: &str,
    kind: Kind,
    key: &'static str,
    words: &'static str,
    allowed: bool,
) -> El {
    let page = page.to_owned();
    let button = Button::new(words)
        .variant(Variant::Ghost)
        .size(Size::Compact)
        .disabled(!allowed)
        .build(look.paint())
        .on_press(move |app: &mut App| {
            act(app, |main| main.toggle_pull_picker(&page, kind));
        })
        .key(key);
    pane_view::opens(main, key, button)
}

/// The labels, with the button that changes them.
pub(crate) fn people(look: &Look, main: &Main, detail: &Detail) -> Option<El> {
    let offered = detail.capabilities.labels == Some(true);
    if !offered && detail.labels.is_empty() {
        return None;
    }
    let may = main.pull_may_write();
    let page = main.pull_key()?;
    let allowed = detail.viewer_permissions.labels != Some(false);
    let chips = detail.labels.iter().map(|label| {
        row()
            .key(format!("pull-label:{}", label.name))
            .gap(4.0)
            .max_w_full()
            .items_center()
            .child(dot(look, label.color.as_deref()))
            .child(
                text(label.name.clone())
                    .font(TINY)
                    .color(look.text)
                    .truncate()
                    .min_w(0.0),
            )
    });
    let change = (offered && may).then(|| {
        picker_button(
            look,
            main,
            &page,
            Kind::Labels,
            "pull-labels",
            "Change labels",
            allowed,
        )
    });
    let head = row()
        .key("pull-labels-row")
        .gaps(4.0, 8.0)
        .items_center()
        // All of it in one line that wraps: Rune takes one inside another for as high as one line.
        .flex_wrap()
        .child(text("Labels").font(TINY_MEDIUM).color(look.title))
        .children(chips)
        .child(el().grow(1.0))
        .children(change);
    let why = (offered && may && !allowed).then(|| {
        let why = "Changing labels needs triage access on this repository";
        quiet(look, why.to_owned()).key("pull-labels-why")
    });
    Some(
        card(look).key("pull-people").child(
            col()
                .key("pull-labels-part")
                .gap(4.0)
                .child(head)
                .children(why),
        ),
    )
}
