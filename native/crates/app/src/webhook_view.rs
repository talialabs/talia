//! What the dialog of a scheduled task shows when a webhook is its schedule, and the question
//! before its address is replaced.

use rune::{El, Tx, col, row, text};
use rune_kit::SelectOption;
use talia_native_client::time::Millis;
use talia_native_client::webhook::{MAX_FILTERS, Op};
use talia_native_parts::button::{Button, IconButton, Size, Square, Variant};
use talia_native_parts::values;

use crate::app::schedule_form::{Editor, Field, List};
use crate::app::webhook::Hook;
use crate::app::{App, Main};
use crate::icons;
use crate::look::{Look, SMALL_MEDIUM, TINY};
use crate::schedule_form_view::{hint, input, labelled, select};
use crate::settings_page::{outlined, switch};
use crate::sign_in_view::{button, over_window, strong, words};

const PLACEHOLDERS: &str = "Each request runs the prompt. Use {{body.path}}, {{headers.name}}, \
                            {{query.name}}, {{body}} or {{request}} in the prompt; only what it \
                            names reaches the agent.";

/// `withheld`: the machine makes no address for this device now. The dialog says why.
pub fn fields(
    look: &Look,
    main: &Main,
    editor: &Editor,
    layer: &mut Vec<El>,
    (now, withheld): (Millis, bool),
) -> El {
    let field = |which: Hook, label: &str, placeholder: &str| {
        input(look, editor, Field::Hook(which), label, placeholder)
    };
    let hinted = |label: &str, note: &str, control: El| {
        labelled(
            look,
            label,
            col().gap(5.0).child(control).child(hint(look, note)),
        )
    };
    let mut all = col()
        .key("webhook-fields")
        .gap(14.0)
        .child(address(look, main, editor, (now, withheld)))
        .child(hint(look, PLACEHOLDERS))
        .child(labelled(
            look,
            "Skip requests older than",
            col()
                .gap(5.0)
                .child(field(
                    Hook::MaxAge,
                    "Skip requests older than",
                    "Run every request",
                ))
                .child(hint(look, "minutes, optional")),
        ))
        .child(filters(look, editor, layer))
        .child(hinted(
            "Duplicate request key",
            "Template, optional. Requests with the same key run only once within 7 days.",
            field(
                Hook::ReplayKey,
                "Duplicate request key",
                "{{headers.delivery-id}}",
            ),
        ))
        .child(labelled(
            look,
            "Coalesce key",
            col()
                .gap(5.0)
                .child(field(Hook::CoalesceKey, "Coalesce key", "{{body.id}}"))
                .child(hint(look, "template, optional")),
        ))
        .child(hinted(
            "Coalesce window",
            "Seconds, 10–3600. Coalescing runs the latest payload once when the window from the \
             first delivery closes. Empty keys run normally.",
            field(Hook::Window, "Coalesce window", "120"),
        ))
        .child(signature_switch(look, editor));
    if editor.form.hook.signature {
        let stored = (editor.form.editing())
            .and_then(|id| main.scheduled_task(id))
            .is_some_and(|task| task.raw["webhook"]["hasSecret"] == true);
        let encoding = select(
            editor,
            (List::Encoding, "task-form-encoding", "Encoding"),
            vec![
                SelectOption::new("hex", "hex"),
                SelectOption::new("base64", "base64"),
            ],
            Some(
                if editor.form.hook.base64 {
                    "base64"
                } else {
                    "hex"
                }
                .to_owned(),
            ),
            |main, id| main.choose_task_encoding(id == "base64"),
        );
        let signed = col()
            .key("webhook-signature")
            .gap(14.0)
            .child(labelled(look, "Header", field(Hook::Header, "Header", "")))
            .child(labelled(
                look,
                "Prefix",
                field(Hook::Prefix, "Prefix", "None"),
            ))
            .child(labelled(
                look,
                "Encoding",
                row().child(outlined(look, encoding.build(&look.kit, layer))),
            ))
            .child(labelled(
                look,
                "Secret",
                field(
                    Hook::Secret,
                    "Secret",
                    if stored { "Unchanged" } else { "Shared secret" },
                ),
            ));
        all = all.child(signed);
    }
    all
}

/// The address, its copy button and "Rotate".
fn address(look: &Look, main: &Main, editor: &Editor, (now, withheld): (Millis, bool)) -> El {
    let Some(address) = main.webhook_address() else {
        // A task comes without it there.
        let said = match main.is_at_the_port_at_home() {
            true => "The URL is not shown over the local network.",
            false => "The URL appears after you save.",
        };
        return words(look, said);
    };
    // Drawn as it is, and left out of the accessibility tree: it holds the webhook's secret.
    let shown = text(address.shown.reveal().to_owned())
        .key("webhook-url-words")
        .font(TINY.mono())
        .color(look.text)
        .secure()
        .revealed(true)
        .label("Webhook URL")
        .wrap_anywhere();
    let copy = if editor.hook.copied(now) {
        "Copied"
    } else {
        "Copy"
    };
    let copyable = address.copyable;
    let buttons = row()
        .gap(6.0)
        .child(
            Button::new(copy)
                .variant(Variant::Secondary)
                .size(Size::Xs)
                .disabled(!copyable)
                .build(look.paint())
                .on_press(|app: &mut App, tx: &mut Tx| {
                    let server = app.shown_server().to_owned();
                    if let Some(main) = app.main_mut() {
                        main.copy_webhook_address(server, tx);
                    }
                })
                .key("webhook-copy"),
        )
        .child(button(
            look,
            "webhook-rotate",
            "Rotate",
            Variant::Secondary,
            editor.hook.rotating() || withheld || !main.may_operate(),
            Main::ask_rotate_webhook,
        ));
    let shown = col()
        .key("webhook-url")
        .role("group")
        .label("Webhook URL")
        .px(10.0)
        .py(6.0)
        .radius(values::CONTROL)
        .fill(look.code)
        .child(shown);
    col()
        .gap(6.0)
        .child(shown)
        .child(buttons)
        .children(address.note.map(|note| hint(look, note)))
        .children(
            main.webhook_delivery()
                .map(|words| hint(look, words).key("webhook-delivery")),
        )
}

fn signature_switch(look: &Look, editor: &Editor) -> El {
    let control = switch(look, editor.form.hook.signature)
        .key("task-form-signature")
        .label("Require signature")
        .on_press(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.toggle_task_signature();
            }
        });
    row()
        .gap(12.0)
        .items_center()
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(3.0)
                .child(
                    text("Require signature")
                        .font(SMALL_MEDIUM)
                        .color(look.text),
                )
                .child(hint(
                    look,
                    "Reject requests without a valid HMAC-SHA256 signature of the body.",
                )),
        )
        .child(control)
}

fn filters(look: &Look, editor: &Editor, layer: &mut Vec<El>) -> El {
    let keys = editor.hook.filter_keys();
    let head = row()
        .gap(8.0)
        .items_center()
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(3.0)
                .child(text("Filters").font(SMALL_MEDIUM).color(look.text))
                .child(hint(
                    look,
                    "Run only when every filter matches. Other requests are logged as filtered. \
                     Separate “is one of” values with commas; a value can't contain a comma.",
                )),
        )
        .child(button(
            look,
            "task-form-add-filter",
            "Add filter",
            Variant::Secondary,
            keys.len() >= MAX_FILTERS,
            Main::add_task_filter,
        ));
    let rows = keys.into_iter().enumerate().map(|(index, key)| {
        let number = index + 1;
        let op = editor.form.hook.ops.get(index).copied().unwrap_or_default();
        let options = (Op::ALL.iter())
            .map(|one| SelectOption::new(one.wire(), one.label()))
            .collect();
        let test = select(
            editor,
            (List::Test(key), &format!("task-form-test-{key}"), "Test"),
            options,
            Some(op.wire().to_owned()),
            move |main, id| {
                if let Some(op) = Op::read(id) {
                    main.choose_task_filter_op(key, op);
                }
            },
        );
        let remove = IconButton::new(&icons::CLOSE, format!("Remove filter {number}"))
            .size(Square::Sm)
            .icon_size(12.0)
            .build(look.paint())
            .key(format!("task-form-remove-filter-{key}"))
            .on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.remove_task_filter(key);
                }
            });
        let path = input(
            look,
            editor,
            Field::Hook(Hook::Path(key)),
            &format!("Filter {number} path"),
            "body.action",
        );
        let value = (op != Op::Exists).then(|| {
            let placeholder = if op == Op::In {
                "opened, reopened"
            } else {
                "opened"
            };
            col().grow(1.0).min_w(0.0).child(input(
                look,
                editor,
                Field::Hook(Hook::Value(key)),
                &format!("Filter {number} value"),
                placeholder,
            ))
        });
        col()
            .key(format!("task-form-filter-{key}"))
            .gap(6.0)
            .child(
                row()
                    .gap(8.0)
                    .items_center()
                    .child(col().grow(1.0).min_w(0.0).child(path))
                    .child(remove),
            )
            .child(
                row()
                    .gap(8.0)
                    .items_center()
                    .child(outlined(look, test.build(&look.kit, layer)))
                    .children(value),
            )
    });
    col()
        .key("webhook-filters")
        .gap(8.0)
        .child(head)
        .children(rows.collect::<Vec<_>>())
}

/// The question over the dialog before the address is replaced.
pub fn rotate_question(look: &Look, editor: &Editor, window: (f32, f32)) -> Option<El> {
    if !editor.hook.asked() {
        return None;
    }
    let content = col()
        .gap(14.0)
        .child(
            col()
                .gap(4.0)
                .child(strong(look, "Rotate this webhook URL?"))
                .child(words(look, "The current URL stops working.")),
        )
        .child(
            row()
                .gap(8.0)
                .justify_end()
                .child(button(
                    look,
                    "webhook-rotate-no",
                    "Cancel",
                    Variant::Secondary,
                    false,
                    |main| main.answer_rotate_webhook(false),
                ))
                .child(button(
                    look,
                    "webhook-rotate-yes",
                    "Rotate",
                    Variant::DestructiveOutline,
                    false,
                    |main| main.answer_rotate_webhook(true),
                )),
        );
    Some(over_window(
        look,
        "rotate-webhook",
        400.0_f32.min(window.0 - 32.0),
        |main| main.answer_rotate_webhook(false),
        content,
    ))
}
