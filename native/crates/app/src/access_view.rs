//! Letting other devices in: pairing links, the list of devices, revoking: what is drawn. As the web
//! app's `settings/AuthorizedClientsSettings.tsx` and the pairing part of `ConnectionsSettings.tsx`.
//!
//! A pairing link and its code are drawn only here, and are in no element's name: a screen reader
//! and a dump of the elements say "Pairing link" for it.

use qrcodegen::{QrCode, QrCodeEcc};
use rune::{Color, El, Icon, Tx, col, el, icon, row, text};
use rune_kit::{Button, ButtonVariant, Checkbox, SegmentedControl, TextInput};
use talia_native_client::access::{
    self, Device, DeviceKind, Link, Preset, SCOPES, Secret, expires_in,
};
use talia_native_client::time::Millis;

use crate::app::access::{Confirm, Dialog};
use crate::app::{App, Main, Screen};
use crate::icons;
use crate::look::{Look, SMALL, TINY, TINY_MEDIUM, TITLE};
use crate::settings_page::{card, heading};
use crate::sign_in_view::{alert, button, over_window, strong, words};

/// The side of the QR code, in points, at most.
const QR: f32 = 180.0;
/// Light modules around the code, so that a camera finds it.
const MARGIN: i32 = 2;
/// The list of single permissions scrolls beyond this.
const SCOPE_LIST: f32 = 232.0;

pub(crate) fn page(look: &Look, app: &App, main: &Main, _layer: &mut Vec<El>) -> El {
    let now = app.now;
    let mut page = col()
        .key("access")
        .gap(12.0)
        .child(heading(look, &main.environment))
        .child(permissions(look, main));
    let (read, write) = (main.may(access::READ), main.may(access::WRITE));
    if read == Some(true) || write == Some(true) {
        let create = (write == Some(true)).then(|| {
            button(
                look,
                "create-link",
                "Create pairing link",
                ButtonVariant::Contrast,
                false,
                Main::new_pairing_link,
            )
        });
        let others = (write == Some(true)).then(|| {
            // Only when the list says there is nobody else is there nothing to do.
            let none = { main.devices() }
                .is_some_and(|devices| devices.iter().all(|device| device.current));
            let label = if main.revoking_others() {
                "Revoking\u{2026}"
            } else {
                "Revoke others"
            };
            button(
                look,
                "revoke-others",
                label,
                ButtonVariant::Danger,
                none || main.revoking_others(),
                Main::ask_revoke_others,
            )
        });
        // A session that may not see the list was not asked to: its refusal is no news.
        let lost = main.access_lost().filter(|_| read == Some(true));
        let problem = main.access_problem().or(lost);
        page = page
            .children(problem.map(|words| alert(look, words).key("access-problem")))
            .child(section(look, "pairing", "Pairing", create))
            .child(links(look, main, now).key("links"))
            .child(section(look, "authorized", "Authorized clients", others))
            .child(clients(look, main, read == Some(true), now).key("clients"));
    } else if let Some(words) = main.session_unverified() {
        page = page.child(alert(look, words).key("access-problem"));
    }
    page
}

fn section(look: &Look, key: &str, title: &str, action: Option<El>) -> El {
    row()
        .key(format!("{key}-head"))
        .gap(8.0)
        .pt(8.0)
        .items_center()
        .child(heading(look, title))
        .child(el().grow(1.0))
        .children(action)
}

/// What this connection may do, folded away.
fn permissions(look: &Look, main: &Main) -> El {
    let open = main.permissions_open();
    let head = row()
        .key("permissions")
        .role("button")
        .label("Permissions")
        .focusable(true)
        .expanded(open)
        .h(40.0)
        .px(16.0)
        .gap(8.0)
        .radius(12.0)
        .items_center()
        .hover_fill(look.hover)
        .child(text("Permissions").font(TITLE).color(look.text))
        .child(
            icon(
                if open {
                    &icons::CHEVRON_DOWN
                } else {
                    &icons::CHEVRON
                },
                12.0,
            )
            .color(look.muted),
        )
        .on_press(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.toggle_permissions();
            }
        });
    let body = open.then(|| {
        let Some(scopes) = main.session_scopes() else {
            return col()
                .px(16.0)
                .pb(12.0)
                .child(words(look, "Checking permissions\u{2026}"));
        };
        let list = SCOPES.iter().map(|option| {
            let granted = scopes.iter().any(|scope| scope == option.scope);
            row()
                .key(format!("permission-{}", option.scope))
                .gap(8.0)
                .child(text(option.title).font(SMALL).color(look.text).grow(1.0))
                .child(
                    text(if granted { "Allowed" } else { "Not granted" })
                        .font(SMALL)
                        .color(look.muted),
                )
        });
        col()
            .px(16.0)
            .pb(12.0)
            .gap(6.0)
            .child(words(
                look,
                "These permissions apply to this client\u{2019}s current connection.",
            ))
            .children(list.collect::<Vec<_>>())
    });
    col()
        .key("permissions-card")
        .radius(12.0)
        .border(1.0, look.line)
        .fill(look.raised)
        .child(head)
        .children(body)
}

fn quiet(look: &Look, said: &str) -> El {
    col()
        .px(16.0)
        .py(12.0)
        .radius(12.0)
        .border(1.0, look.line)
        .fill(look.raised)
        .child(words(look, said))
}

fn links(look: &Look, main: &Main, now: Millis) -> El {
    match main.open_links(now) {
        None => quiet(look, "Loading pairing links\u{2026}"),
        Some(links) if links.is_empty() => quiet(
            look,
            "No open pairing links. Create one to pair another device.",
        ),
        Some(links) => card(
            look,
            links
                .into_iter()
                .map(|link| link_row(look, main, link, now))
                .collect(),
        ),
    }
}

fn dot(color: Color) -> El {
    el().size(8.0, 8.0).radius(4.0).fill(color)
}

/// "16 scopes", with their names on hover.
fn scope_count(look: &Look, key: String, scopes: &[String]) -> El {
    let count = scopes.len();
    let said = if count == 1 {
        "1 scope".to_owned()
    } else {
        format!("{count} scopes")
    };
    row().child(
        el().key(key)
            .help(scopes.join("\n"))
            .child(text(said).font(TINY).color(look.muted)),
    )
}

fn link_row(look: &Look, main: &Main, link: &Link, now: Millis) -> El {
    let id = link.id.clone();
    let code = main.link_code(&link.id, now);
    let shared = code.is_some() && main.link_is_shared(&link.id);
    let name = link.label.clone().unwrap_or_else(|| "Pairing link".into());
    let about = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(4.0)
        .child(
            row()
                .gap(6.0)
                .items_center()
                .child(dot(look.waiting))
                .child(text(name.clone()).font(TITLE).color(look.text).truncate()),
        )
        .child(
            text(expires_in(link.expires, now))
                .key(format!("expires-{id}"))
                .font(TINY)
                .color(look.muted),
        )
        .child(scope_count(look, format!("scopes-{id}"), &link.scopes))
        .children(code.is_none().then(|| {
            text("Create a new link to share from this client.")
                .font(TINY)
                .color(look.faint)
                .wrap()
        }));
    let share = code.is_some().then(|| {
        let id = id.clone();
        Button::new("Share")
            .variant(ButtonVariant::Neutral)
            .on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.toggle_share(&id);
                }
            })
            .build(&look.kit)
            .key(format!("share-{}", link.id))
            .expanded(shared)
    });
    let busy = main.revoking(&link.id);
    let revoke = (main.may(access::WRITE) == Some(true)).then(|| {
        let id = id.clone();
        let label = if busy { "Revoking\u{2026}" } else { "Revoke" };
        button(
            look,
            &format!("revoke-link-{id}"),
            label,
            ButtonVariant::Danger,
            busy,
            move |main| {
                main.revoke_link(&id);
            },
        )
    });
    col()
        .key(format!("link-{}", link.id))
        .role("group")
        .label(name)
        .px(16.0)
        .py(12.0)
        .gap(10.0)
        .child(
            row()
                .gap(8.0)
                .items_center()
                .child(about)
                .children(share)
                .children(revoke),
        )
        .children(
            code.filter(|_| shared)
                .map(|code| share_panel(look, main, &link.id, code, now).key("share-panel")),
        )
}

/// The link, its QR code and its code alone.
fn share_panel(look: &Look, main: &Main, id: &str, code: &Secret, now: Millis) -> El {
    let Some(address) = main.link_address() else {
        return col();
    };
    let Some(url) = access::pairing_url(&address, code) else {
        return col().child(words(
            look,
            "Copy the token and pair from another client using this backend\u{2019}s reachable host.",
        ));
    };
    let addresses = main.link_addresses();
    let choice = (addresses.len() > 1).then(|| {
        let options = addresses.iter().enumerate().map(|(index, one)| {
            let on = *one == address;
            let chosen = one.clone();
            let entry = row()
                .key(format!("address-{index}"))
                .role("radio")
                .checked(on)
                .focusable(true)
                .label(one.clone())
                .h(28.0)
                .px(10.0)
                .radius(8.0)
                .border(1.0, if on { look.link } else { look.line })
                .items_center()
                .child(
                    text(one.clone())
                        .font(TINY)
                        .color(if on { look.text } else { look.muted })
                        .truncate(),
                )
                .on_press(move |app: &mut App| {
                    if let Some(main) = app.main_mut() {
                        main.choose_address(&chosen);
                    }
                });
            if on {
                entry
            } else {
                entry.hover_fill(look.hover)
            }
        });
        col()
            .key("addresses")
            .role("radiogroup")
            .label("Endpoint the pairing QR code and URL use")
            .gap(4.0)
            .child(text("Reach this machine via").font(TINY).color(look.faint))
            .children(options.collect::<Vec<_>>())
    });
    let what = format!("link-{id}");
    let shown = row()
        .key("url")
        .gap(8.0)
        .px(10.0)
        .py(6.0)
        .radius(8.0)
        .fill(look.code)
        .items_center()
        .child(
            col().grow(1.0).min_w(0.0).child(
                text(url.reveal().to_owned())
                    .key("url-text")
                    // Read out and listed by this name: the link itself is only drawn.
                    .label("Pairing link")
                    .font(TINY.mono())
                    .color(look.muted)
                    .wrap_anywhere(),
            ),
        )
        .child(copy(
            look,
            main,
            &format!("copy-link-{id}"),
            "Copy link",
            &what,
            url.clone(),
            now,
        ));
    let code_only = copy(
        look,
        main,
        &format!("copy-code-{id}"),
        "Copy code only",
        &format!("code-{id}"),
        code.clone(),
        now,
    );
    let left = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(8.0)
        .children(choice)
        .child(shown)
        .child(row().key("code-only").child(code_only));
    let right = if access::loopback(&address) {
        col()
            .key("no-qr")
            .w(QR)
            .padding(12.0)
            .radius(12.0)
            .border(1.0, look.line)
            .child(
                text(
                    "No QR for this endpoint. Another device scanning a loopback link would dial \
                     itself; copy the URL for use on this machine instead.",
                )
                .font(TINY)
                .color(look.faint)
                .wrap(),
            )
    } else {
        qr(&url)
    };
    col()
        .pt(10.0)
        .border_sides([1.0, 0.0, 0.0, 0.0], look.line)
        .child(row().gap(14.0).child(left).child(right))
}

fn copy(
    look: &Look,
    main: &Main,
    key: &str,
    label: &str,
    what: &str,
    secret: Secret,
    now: Millis,
) -> El {
    let done = main.copied_access(what, now);
    let what = what.to_owned();
    Button::new(if done { "Copied" } else { label })
        .variant(ButtonVariant::Ghost)
        .on_press(move |app: &mut App, tx: &mut Tx| {
            tx.copy(secret.reveal().to_owned());
            app.note_access_copied(&what);
        })
        .build(&look.kit)
        .key(key.to_owned())
}

/// The modules of a QR code as rectangles, black on white in both looks: that is what cameras read.
fn qr(url: &Secret) -> El {
    let Ok(code) = QrCode::encode_text(url.reveal(), QrCodeEcc::Medium) else {
        return col();
    };
    let across = code.size() + 2 * MARGIN;
    #[expect(clippy::cast_precision_loss, reason = "at most 181 modules")]
    let side = (QR / across as f32).floor().max(1.0);
    #[expect(clippy::cast_precision_loss, reason = "at most 181 modules")]
    let at = |module: i32| (module + MARGIN) as f32 * side;
    let mut dark = Vec::new();
    for y in 0..code.size() {
        let mut x = 0;
        while x < code.size() {
            let from = x;
            while x < code.size() && code.get_module(x, y) {
                x += 1;
            }
            if x > from {
                dark.push(
                    el().absolute(at(from), at(y))
                        .size(at(x) - at(from), side)
                        .fill(Color::BLACK),
                );
            }
            x += 1;
        }
    }
    let whole = at(across - MARGIN);
    el().key("qr")
        .role("img")
        .label("Pairing link. Scan to open on another device")
        .size(whole, whole)
        .fill(Color::WHITE)
        .children(dark)
}

fn clients(look: &Look, main: &Main, read: bool, now: Millis) -> El {
    if !read {
        return quiet(
            look,
            "This connection can create access links but cannot view authorized clients.",
        );
    }
    match main.devices() {
        None => quiet(look, "Loading authorized clients\u{2026}"),
        Some([]) => quiet(look, "No client sessions."),
        Some(devices) => card(
            look,
            devices
                .iter()
                .map(|device| device_row(look, main, device, now))
                .collect(),
        ),
    }
}

fn sign(kind: DeviceKind) -> &'static Icon {
    match kind {
        DeviceKind::Mobile | DeviceKind::Tablet => &icons::PHONE,
        _ => &icons::MONITOR,
    }
}

fn device_row(look: &Look, main: &Main, device: &Device, now: Millis) -> El {
    let id = device.session_id.clone();
    let this = device.current.then(|| {
        row()
            .px(5.0)
            .radius(5.0)
            .border(1.0, look.line)
            .child(text("This device").font(TINY_MEDIUM).color(look.muted))
    });
    let mut seen = el().key(format!("seen-{id}"));
    if !device.details.is_empty() {
        seen = seen.help(device.details.join("\n"));
    }
    let about = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(4.0)
        .child(
            row()
                .gap(6.0)
                .items_center()
                .child(dot(if device.live() { look.done } else { look.faint }))
                .child(
                    text(device.name.clone())
                        .font(TITLE)
                        .color(look.text)
                        .truncate(),
                )
                .children(this),
        )
        .child(row().child(seen.child(text(device.last_seen(now)).font(TINY).color(look.muted))))
        .child(scope_count(
            look,
            format!("client-scopes-{id}"),
            &device.scopes,
        ));
    // This app cannot take its own access away: the server refuses that.
    let revoke = (!device.current && main.may(access::WRITE) == Some(true)).then(|| {
        let busy = main.revoking(&device.session_id);
        let label = if busy { "Revoking\u{2026}" } else { "Revoke" };
        let id = id.clone();
        button(
            look,
            &format!("revoke-{id}"),
            label,
            ButtonVariant::Danger,
            busy,
            move |main| {
                main.ask_revoke(&id);
            },
        )
    });
    row()
        .key(format!("device-{id}"))
        .role("group")
        .label(device.name.clone())
        .px(16.0)
        .py(12.0)
        .gap(12.0)
        .items_center()
        .child(icon(sign(device.kind), 18.0).color(look.muted))
        .child(about)
        .children(revoke)
}

// The dialogs, over the settings.

pub(crate) fn dialogs(look: &Look, main: &Main, window: (f32, f32)) -> Option<El> {
    if let Some(dialog) = main.pairing_dialog() {
        return Some(create(look, main, dialog, window));
    }
    main.access_question()
        .map(|question| confirm(look, question, window))
}

fn confirm(look: &Look, question: &Confirm, window: (f32, f32)) -> El {
    let (title, said) = match question {
        Confirm::Device { name, .. } => (
            format!("Revoke {name}?"),
            "This client will need a new pairing link before reconnecting.",
        ),
        Confirm::Others => (
            "Revoke all other clients?".to_owned(),
            "Other paired clients will need a new pairing link before reconnecting.",
        ),
    };
    let content = col()
        .gap(14.0)
        .child(
            col()
                .gap(4.0)
                .child(strong(look, title))
                .child(words(look, said)),
        )
        .child(
            row()
                .gap(8.0)
                .justify_end()
                // It has the keyboard, so that Return says no.
                .child(
                    button(
                        look,
                        "revoke-no",
                        "Cancel",
                        ButtonVariant::Neutral,
                        false,
                        |main| main.answer_access_question(false),
                    )
                    .autofocus(),
                )
                .child(button(
                    look,
                    "revoke-yes",
                    "Revoke",
                    ButtonVariant::Danger,
                    false,
                    |main| main.answer_access_question(true),
                )),
        );
    over_window(
        look,
        "revoke-question",
        400.0_f32.min(window.0 - 32.0),
        |main| main.answer_access_question(false),
        content,
    )
}

fn create(look: &Look, main: &Main, dialog: &Dialog, window: (f32, f32)) -> El {
    let allowed = main.session_scopes().unwrap_or_default();
    let can = access::delegatable(allowed);
    let chosen = dialog.scopes();
    let preset = Preset::of(chosen, allowed);
    let label = col()
        .gap(5.0)
        .child(text("Client label (optional)").font(SMALL).color(look.text))
        .child(
            TextInput::new(&dialog.label)
                .label("Client label (optional)")
                .placeholder("e.g. Living room iPad")
                .width(None)
                .on_submit(|app: &mut App, _: &mut Tx| {
                    if let Some(main) = app.main_mut() {
                        main.create_pairing_link();
                    }
                })
                .on_edit(|app: &mut App| match &mut app.screen {
                    Screen::Main(main) => match main.pairing_label_mut() {
                        Some(field) => field,
                        None => &mut app.nowhere,
                    },
                    Screen::Pairing(_) => &mut app.nowhere,
                })
                .build(&look.kit)
                .key("link-label")
                .autofocus(),
        );
    let presets = SegmentedControl::new(
        &["Read only", "Standard"],
        preset.map(|one| usize::from(one == Preset::Standard)),
    )
    .label("Permission preset")
    .on_pick(|app: &mut App, picked, _: &mut Tx| {
        if let Some(main) = app.main_mut() {
            main.choose_preset(if picked == 0 {
                Preset::ReadOnly
            } else {
                Preset::Standard
            });
        }
    })
    .build(&look.kit)
    .key("preset");
    let head = row()
        .gap(12.0)
        .items_center()
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(text("Permissions").font(SMALL).color(look.text))
                .child(words(look, Preset::said(preset))),
        )
        .child(presets);
    let customize = (!can.is_empty()).then(|| {
        row()
            .key("customize")
            .role("button")
            .label("Customize permissions")
            .focusable(true)
            .expanded(dialog.customize)
            .h(28.0)
            .gap(6.0)
            .radius(6.0)
            .items_center()
            .hover_fill(look.hover)
            .child(
                icon(
                    if dialog.customize {
                        &icons::CHEVRON_DOWN
                    } else {
                        &icons::CHEVRON
                    },
                    12.0,
                )
                .color(look.muted),
            )
            .child(
                text("Customize permissions")
                    .font(SMALL)
                    .color(look.muted)
                    .grow(1.0),
            )
            .child(
                text(format!("{}/{}", chosen.len(), can.len()))
                    .font(TINY)
                    .color(look.faint),
            )
            .on_press(|app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.toggle_customize();
                }
            })
    });
    let scopes = dialog.customize.then(|| {
        let rows = (SCOPES.iter())
            .filter(|option| can.contains(&option.scope))
            .map(|option| scope_row(look, option, chosen.contains(&option.scope)));
        col()
            .key("scope-list")
            .max_h(SCOPE_LIST.min(window.1 - 420.0).max(100.0))
            .scroll(rune::ScrollSpec {
                stick_bottom: false,
            })
            .radius(8.0)
            .fill(look.code)
            .children(rows.collect::<Vec<_>>())
    });
    let note = if chosen.is_empty() {
        Some(("Select at least one permission.", look.failed))
    } else if chosen.contains(&access::WRITE) {
        Some((
            "This client can create or revoke access for other devices.",
            look.waiting,
        ))
    } else {
        None
    };
    let creating = dialog.creating;
    let content = col()
        .gap(12.0)
        .child(
            col()
                .gap(4.0)
                .child(strong(look, "Create pairing link"))
                .child(words(
                    look,
                    "Generate a one-time link that another device can use to pair with this \
                     backend as an authorized client.",
                )),
        )
        .child(label)
        .child(head)
        .children(customize)
        .children(scopes)
        .children(note.map(|(said, color)| {
            text(said)
                .key("permission-note")
                .font(SMALL.lh(18.0))
                .color(color)
                .wrap()
        }))
        .child(
            // By key: the note above comes and goes.
            row()
                .key("link-actions")
                .gap(8.0)
                .justify_end()
                .child(button(
                    look,
                    "link-cancel",
                    "Cancel",
                    ButtonVariant::Neutral,
                    creating,
                    Main::close_pairing_dialog,
                ))
                .child(button(
                    look,
                    "link-create",
                    if creating {
                        "Creating\u{2026}"
                    } else {
                        "Create link"
                    },
                    ButtonVariant::Contrast,
                    creating || chosen.is_empty(),
                    Main::create_pairing_link,
                )),
        );
    over_window(
        look,
        "create-pairing-link",
        440.0_f32.min(window.0 - 32.0),
        Main::close_pairing_dialog,
        content,
    )
}

fn scope_row(look: &Look, option: &'static access::ScopeOption, on: bool) -> El {
    let scope = option.scope;
    let tick = Checkbox::new(on)
        .label(option.title)
        .hide_label()
        .on_toggle(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.toggle_pairing_scope(scope);
            }
        })
        .build(&look.kit)
        .key("tick");
    row()
        .key(format!("scope-{scope}"))
        .px(12.0)
        .py(8.0)
        .gap(10.0)
        .child(tick)
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(text(option.title).font(SMALL).color(look.text))
                .child(words(look, option.description))
                .children(
                    on.then(|| access::warning(scope))
                        .flatten()
                        .map(|said| text(said).font(SMALL.lh(18.0)).color(look.waiting).wrap()),
                ),
        )
}
