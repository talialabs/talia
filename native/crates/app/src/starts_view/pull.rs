//! A thread from a pull request: the rows of the list of refs that lead to it, and the dialog
//! (`PullRequestThreadDialog`).

use rune::{El, Tx, col, icon, row, text};
use rune_kit::TextInput;
use talia_native_client::commits::Term;
use talia_native_client::starts::pull::{self, Found};
use talia_native_parts::button::{Button, Size, Variant};
use talia_native_parts::values;

use super::{dim, line, mark, over, words};
use crate::app::starts::pull::Dialog;
use crate::app::{App, Main, Screen};
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY, TINY_MEDIUM, TITLE};
use crate::{composer, icons};

/// The forge's name and word for what was typed in a folder.
fn presentation(main: &Main, root: &str, typed: &str) -> (String, Term) {
    let folder = main.starts.folders.get(root);
    let provider = folder.and_then(|one| one.provider.as_ref());
    pull::presentation(typed, provider.map(|(k, n)| (k.as_str(), n.as_str())))
}

fn open(reference: String) -> impl Fn(&mut App, &mut Tx) + 'static {
    move |app: &mut App, _: &mut Tx| {
        if let Some(main) = app.main_mut() {
            main.open_checkout(&reference);
        }
    }
}

/// The key of the line that checks out what is typed, where that is a request.
pub(super) fn typed_key(main: &Main) -> Option<String> {
    if main.session_denies_write() {
        return None;
    }
    pull::reference(main.starts.search.text.trim()).map(|_| "checkout-pull".to_owned())
}

/// Takes the line of a request by its key; `false` where the key is of no request.
pub(super) fn take(app: &mut App, line: &str, tx: &mut Tx) -> bool {
    let Some(main) = app.main() else {
        return false;
    };
    let reference = if line == "checkout-pull" {
        pull::reference(main.starts.search.text.trim())
    } else if let Some(number) = line.strip_prefix("pull:") {
        let mut offered = main.offered_pulls().into_iter();
        let one = offered.find(|one| one.number.to_string() == number);
        one.map(|one| one.url.clone())
    } else {
        return false;
    };
    if let Some(reference) = reference {
        open(reference)(app, tx);
    }
    true
}

/// "Checkout pull request", where what was typed in the search is one.
pub(super) fn typed_line(look: &Look, main: &Main, root: &str, lit: Option<&str>) -> Option<El> {
    typed_key(main)?;
    let typed = main.starts.search.text.trim();
    let reference = pull::reference(typed)?;
    let (_, term) = presentation(main, root, typed);
    let name = format!("Checkout {}", term.long());
    let label = format!("{name} {reference}");
    let checkout = line(look, main, "checkout-pull".into(), label, None);
    Some(
        mark(checkout, look, lit == Some("checkout-pull"))
            .child(icon(&icons::PULL_REQUEST, 12.0).color(look.muted))
            .child(words(look, &name))
            .child(dim(look, &reference).max_w(140.0).truncate())
            .on_press(open(reference)),
    )
}

/// The heading and the rows of the project's open requests.
pub(super) fn open_lines(look: &Look, main: &Main, root: &str, lit: Option<&str>) -> Vec<El> {
    let offered = main.offered_pulls();
    if offered.is_empty() {
        return Vec::new();
    }
    let (_, term) = presentation(main, root, "");
    let mut lines = vec![super::heading(
        look,
        "group:pulls".into(),
        pull::plural(term),
    )];
    lines.extend(offered.into_iter().map(|one| {
        let name = format!("#{} {}", one.number, one.title);
        let url = one.url.clone();
        let button = row()
            .key("open")
            .role("button")
            .focusable(true)
            .label(format!("Open #{}", one.number))
            .w(20.0)
            .h(20.0)
            .items_center()
            .justify_center()
            .radius(5.0)
            .hover_fill(look.line)
            .child(icon(&icons::EXTERNAL, 12.0).color(look.muted))
            .on_press(move |app: &mut App, tx: &mut Tx| {
                let page = url.starts_with("http://") || url.starts_with("https://");
                if !(page && tx.open_url(&url).is_ok())
                    && let Some(main) = app.main_mut()
                {
                    main.notify(
                        crate::app::notices::Notice::error("Unable to open link").text(url.clone()),
                    );
                }
            });
        let key = format!("pull:{}", one.number);
        let lit = lit == Some(key.as_str());
        mark(line(look, main, key, name.clone(), None), look, lit)
            .child(icon(&icons::PULL_REQUEST, 12.0).color(look.muted))
            .child(words(look, &name))
            .child(button)
            .on_press(open(one.url.clone()))
    }));
    lines
}

fn found_card(look: &Look, found: &Found) -> El {
    let (state, color) = match found.state.as_str() {
        "open" => ("Open", look.added),
        "closed" => ("Closed", look.muted),
        "merged" => ("Merged", look.project(13)),
        other => (other, look.muted),
    };
    let numbered = format!("#{}", found.number);
    let branches = format!("{} to {}", found.head, found.base);
    let label = format!("{}, {numbered}, {branches}, {state}", found.title);
    row()
        .key("pull-found")
        .role("group")
        .label(label)
        .padding(12.0)
        .gap(12.0)
        .radius(values::ROW_CARD)
        .border(1.0, look.line)
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(
                    text(found.title.clone())
                        .font(SMALL_MEDIUM)
                        .color(look.text)
                        .truncate(),
                )
                .child(text(numbered).font(TINY).color(look.muted))
                .child(text(branches).font(TINY).color(look.muted).truncate()),
        )
        .child(text(state.to_owned()).font(TINY_MEDIUM).color(color))
}

/// What is wrong with the field, else what the server refused.
fn complaint(dialog: &Dialog, term: Term, parsed: bool, refusal: Option<&str>) -> Option<String> {
    let term = term.long();
    if dialog.dirty && dialog.field.text.trim().is_empty() {
        return Some(format!(
            "Paste a {term} URL, checkout command, or enter 123 / #123."
        ));
    }
    if dialog.dirty && !parsed {
        return Some(format!("Use a {term} URL, checkout command, 123, or #123."));
    }
    refusal.map(str::to_owned)
}

fn confirm(worktree: bool) -> impl Fn(&mut App, &mut Tx) + 'static {
    move |app: &mut App, _: &mut Tx| {
        if let Some(main) = app.main_mut() {
            main.confirm_checkout(worktree);
        }
    }
}

fn field(look: &Look, dialog: &Dialog, label: &str, term: Term) -> El {
    TextInput::new(&dialog.field)
        .label(label.to_owned())
        .placeholder(format!("{} URL, checkout command, or #42", term.short()))
        .width(None)
        .on_submit(confirm(true))
        .on_edit(|app: &mut App| match &mut app.screen {
            Screen::Main(main) => match main.checkout_dialog_mut() {
                Some(dialog) => &mut dialog.field,
                None => &mut app.nowhere,
            },
            Screen::Pairing(_) => &mut app.nowhere,
        })
        .build(&look.kit)
        .key("pull-reference")
        .autofocus()
}

pub(super) fn button(
    look: &Look,
    key: &str,
    words: &str,
    variant: Variant,
    disabled: bool,
    press: impl Fn(&mut App, &mut Tx) + 'static,
) -> El {
    Button::new(words.to_owned())
        .variant(variant)
        .size(Size::Xs)
        .disabled(disabled)
        .build(look.paint())
        .on_press(press)
        .key(key.to_owned())
        .press_on_return()
}

/// The open dialog, over the window.
pub(crate) fn dialog(app: &App, main: &Main, dark: bool, layer: &mut Vec<El>) {
    let Some(dialog) = main.checkout_dialog() else {
        return;
    };
    let shown = main.starts.pulls.shown(dialog);
    let look = &app.look(dark);
    let (provider, term) = presentation(main, dialog.cwd(), &dialog.field.text);
    let title = format!("Checkout {}", term.long());
    let mut label = term.long().to_owned();
    if let Some(first) = label.get_mut(0..1) {
        first.make_ascii_uppercase();
    }
    let preparing = dialog.preparing;
    let waits = shown.found.is_none() || shown.resolving || preparing.is_some();
    let complaint = complaint(dialog, term, shown.reference.is_some(), shown.refusal);
    let resolving = shown.resolving.then(|| {
        let words = format!("Resolving {}...", term.long());
        row()
            .key("pull-resolving")
            .role("status")
            .label(words.clone())
            .child(text(words).font(TINY).color(look.muted))
    });
    let close = |app: &mut App, tx: &mut Tx| {
        if let Some(main) = app.main_mut()
            && main.close_checkout()
        {
            composer::focus(main, tx);
        }
    };
    let local = if preparing == Some(false) {
        "Preparing local..."
    } else {
        "Local"
    };
    let worktree = if preparing == Some(true) {
        "Preparing worktree..."
    } else {
        "Worktree"
    };
    let neutral = Variant::Secondary;
    let buttons = row()
        .key("pull-buttons")
        .gap(8.0)
        .justify_end()
        .child(button(
            look,
            "pull-cancel",
            "Cancel",
            neutral,
            preparing.is_some(),
            close,
        ))
        .child(button(
            look,
            "pull-local",
            local,
            neutral,
            waits,
            confirm(false),
        ))
        .child(button(
            look,
            "pull-worktree",
            worktree,
            Variant::Default,
            waits,
            confirm(true),
        ));
    let description = format!(
        "Resolve a {provider} {}, then create the draft thread in the main repo or in a dedicated \
         worktree.",
        term.long()
    );
    let card = col()
        .key("pull-dialog")
        .role("dialog")
        .label(title.clone())
        .w(520.0)
        .max_w_full()
        .padding(20.0)
        .gap(12.0)
        .radius(14.0)
        .fill(look.raised)
        .border(1.0, look.line)
        .box_shadow(look.raised_shadow)
        .modal(true, |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.close_checkout();
            }
        })
        .child(
            col()
                .key("pull-head")
                .gap(4.0)
                .child(
                    row()
                        .gap(8.0)
                        .items_center()
                        .child(icon(&icons::PULL_REQUEST, 16.0).color(look.text))
                        .child(text(title).font(TITLE).color(look.text)),
                )
                .child(text(description).font(SMALL).color(look.muted).wrap()),
        )
        .child(
            col()
                .key("pull-field")
                .gap(4.0)
                .child(text(label.clone()).font(TINY_MEDIUM).color(look.text))
                .child(field(look, dialog, &label, term)),
        )
        .children(shown.found.map(|found| found_card(look, found)))
        .children(resolving)
        .children(complaint.map(|words| {
            col()
                .key("pull-error")
                .role("alert")
                .label(words.clone())
                .child(text(words).font(TINY).color(look.failed).wrap().min_w(0.0))
        }))
        .child(buttons);
    layer.push(over("pull-scrim", card));
}
