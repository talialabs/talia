//! Letting other devices in: pairing links, the list of devices, revoking: what is drawn. As the web
//! app's `settings/AuthorizedClientsSettings.tsx` and the pairing part of `ConnectionsSettings.tsx`.
//!
//! A pairing link and its code are drawn only here, as a secure text shown: in no element's name,
//! no value of the accessibility tree and no dump of the elements. A screen reader says "Pairing
//! link" for it.

use qrcodegen::{QrCode, QrCodeEcc};
use rune::{Color, El, Icon, Tx, col, el, icon, row, text};
use rune_kit::{SegmentedControl, TextInput};
use talia_native_client::access::{self, Device, DeviceKind, Link, Preset, SCOPES, Secret};
use talia_native_client::connect_devices::{Request, Trusted};
use talia_native_client::time::{self, Millis};
use talia_native_parts::badge::{self, Badge, Tone};
use talia_native_parts::button::{Button, Size, Variant};
use talia_native_parts::checkbox::Checkbox;
use talia_native_parts::values;

use crate::app::access::{After, Confirm, Dialog, paired, trusted_since};
use crate::app::{App, Main, Screen};
use crate::broadcast_view::{self, Mask};
use crate::icons;
use crate::look::{Look, SMALL, TINY, TITLE};
use crate::preferences_view::around;
use crate::settings_page::{card, heading};
use crate::sign_in_view::{alert, button, over_window, strong, words};

/// The side of the QR code, in points, at most.
const QR: f32 = 180.0;
/// The link beside its QR code is at least this wide. Where there is less, the code goes under it.
const LINK_LEAST: f32 = 240.0;
/// Light modules around the code, as the standard asks, so that a camera finds it.
const MARGIN: i32 = 4;
/// The list of single permissions scrolls beyond this.
const SCOPE_LIST: f32 = 232.0;

pub(crate) fn page(look: &Look, app: &App, main: &Main, layer: &mut Vec<El>) -> El {
    let now = app.now;
    let away = main.connection_banner().is_some();
    let mut page = col()
        .key("access")
        .gap(12.0)
        .child(crate::access_extras_view::machine_heading(look, main))
        .children(crate::offline_view::on_page(look, main).map(|banner| {
            col()
                .key("access-away")
                .pb(10.0)
                .radius(values::CARD)
                .border(1.0, look.line)
                .fill(look.raised)
                .child(banner)
        }));
    // Nothing of what was heard holds for a server that refuses this app.
    if main.access_refused() {
        return page;
    }
    page = page
        .children(crate::network_view::card_of(look, app, main).map(|one| one.key("network")))
        .children(
            crate::access_extras_view::section(look, app, main, layer)
                .map(|part| around(look, main, "connections-environment", part)),
        )
        .child(permissions(look, main));
    let (read, write) = (main.may(access::READ), main.may(access::WRITE));
    if read == Some(true) || write == Some(true) {
        let create = (write == Some(true)).then(|| {
            row()
                .key("pairing-actions")
                .flex_wrap()
                .max_w_full()
                .gap(8.0)
                .child(button(
                    look,
                    "use-in-another-app",
                    "Use in another app (MCP)",
                    Variant::Secondary,
                    false,
                    Main::open_mcp_wizard,
                ))
                .child(button(
                    look,
                    "create-link",
                    "Create pairing link",
                    Variant::Default,
                    away,
                    Main::new_pairing_link,
                ))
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
                Variant::DestructiveOutline,
                away || none || main.revoking_others(),
                Main::ask_revoke_others,
            )
        });
        // A session that may not see the list was not asked to: its refusal is no news.
        let lost = main.access_lost().filter(|_| read == Some(true));
        let problem = main.access_problem().or(lost);
        page = page
            .children(problem.map(|words| alert(look, words).key("access-problem")))
            .child(section(look, "pairing", "Pairing", create))
            .child(links(look, main).key("links"))
            .child(section(look, "authorized", "Authorized clients", others))
            .child(clients(look, main, read == Some(true), now).key("clients"));
        if read == Some(true)
            && let Some(devices) = connect_devices(look, main, now)
        {
            page = page
                .child(section(look, "connect", "Talia Connect devices", None))
                .child(devices.key("connect-devices"));
        }
    } else if let Some(words) = main.session_unverified() {
        page = page.child(alert(look, words).key("access-problem"));
    }
    page
}

/// What does not fit beside the title goes on under it.
fn section(look: &Look, key: &str, title: &str, action: Option<El>) -> El {
    row()
        .key(format!("{key}-head"))
        .flex_wrap()
        .gap(8.0)
        .pt(8.0)
        .items_center()
        .child(heading(look, title))
        .child(el().grow(1.0))
        .children(action)
}

/// Every right there is, and whether these scopes have it.
pub(crate) fn granted(look: &Look, scopes: &[String]) -> Vec<El> {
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
    list.collect()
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
        col()
            .px(16.0)
            .pb(12.0)
            .gap(6.0)
            .child(words(
                look,
                "These permissions apply to this client\u{2019}s current connection.",
            ))
            .children(granted(look, scopes))
    });
    col()
        .key("permissions-card")
        .radius(values::CARD)
        .border(1.0, look.line)
        .fill(look.raised)
        .child(head)
        .children(body)
}

fn quiet(look: &Look, said: &str) -> El {
    col()
        .px(16.0)
        .py(12.0)
        .radius(values::CARD)
        .border(1.0, look.line)
        .fill(look.raised)
        .child(words(look, said))
}

fn links(look: &Look, main: &Main) -> El {
    match main.open_links() {
        None => quiet(look, "Loading pairing links\u{2026}"),
        Some(links) if links.is_empty() => quiet(
            look,
            if main.may(access::READ) == Some(false) {
                "This connection cannot view pairing links. One made here is shown until it ends."
            } else if main.access_lost().is_some() {
                "Pairing links cannot be loaded."
            } else {
                "No open pairing links. Create one to pair another device."
            },
        ),
        Some(links) => card(
            look,
            links
                .into_iter()
                .map(|link| link_row(look, main, link))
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

fn link_row(look: &Look, main: &Main, link: &Link) -> El {
    let id = link.id.clone();
    let code = main.link_code(&link.id);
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
                // Who a link is for is not shown to others (`data-broadcast-private`).
                .child(
                    text(name.clone())
                        .font(TITLE)
                        .color(look.text)
                        .truncate()
                        .data(Mask::Private),
                ),
        )
        .child(
            text(main.link_expires_in(&link.id))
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
            .variant(Variant::Secondary)
            .size(Size::Xs)
            .build(look.paint())
            .on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.toggle_share(&id);
                }
            })
            .key(format!("share-{}", link.id))
            .expanded(shared)
    });
    let busy = main.revoking(&link.id);
    // What cannot be seen cannot be revoked.
    let hidden = main.device().on(broadcast_view::ON);
    let name = if hidden { "Pairing link".into() } else { name };
    let revoke = (!hidden && main.may(access::WRITE) == Some(true)).then(|| {
        let id = id.clone();
        let label = if busy { "Revoking\u{2026}" } else { "Revoke" };
        button(
            look,
            &format!("revoke-link-{id}"),
            label,
            Variant::DestructiveOutline,
            busy || main.connection_banner().is_some(),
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
                .map(|code| share_panel(look, main, &link.id, code).key("share-panel")),
        )
}

/// "Reach this machine via": the addresses the link with this id can name. Talia Connect's is the
/// last, and is never the chosen one by itself.
fn address_choice(look: &Look, main: &Main, id: &str, address: Option<&str>) -> Option<El> {
    let mut addresses: Vec<(String, String)> = { main.link_addresses().into_iter() }
        .map(|one| (one.clone(), one))
        .collect();
    let connect = main.link_connect_address(id);
    if connect.is_none() && addresses.len() < 2 {
        return None;
    }
    addresses.extend(connect.map(|one| (format!("Talia Connect: {one}"), one)));
    let options = addresses
        .into_iter()
        .enumerate()
        .map(|(index, (said, one))| {
            let on = address == Some(one.as_str());
            let id = id.to_owned();
            let entry = row()
                .key(format!("address-{index}"))
                .role("radio")
                .checked(on)
                .focusable(true)
                .label(said.clone())
                .h(28.0)
                .px(10.0)
                .radius(8.0)
                .border(1.0, if on { look.link } else { look.line })
                .items_center()
                .child(
                    text(said)
                        .font(TINY)
                        .color(if on { look.text } else { look.muted })
                        .truncate(),
                )
                .on_press(move |app: &mut App| {
                    if let Some(main) = app.main_mut() {
                        main.choose_link_address(&id, &one);
                    }
                });
            if on {
                entry
            } else {
                entry.hover_fill(look.hover)
            }
        });
    Some(
        col()
            .key("addresses")
            .role("radiogroup")
            .label("Endpoint the pairing QR code and URL use")
            .gap(4.0)
            .child(text("Reach this machine via").font(TINY).color(look.faint))
            .children(options.collect::<Vec<_>>()),
    )
}

/// The link, its QR code and its code alone. Without an address it is built the same, so that the
/// choice and the buttons stay the same controls when the link comes or goes.
fn share_panel(look: &Look, main: &Main, id: &str, code: &Secret) -> El {
    let address = main.link_address(id);
    let choice = address_choice(look, main, id, address.as_deref());
    let url = { address.as_deref() }.and_then(|address| access::pairing_url(address, code));
    let code_only = copy(
        look,
        main,
        &format!("copy-code-{id}"),
        "Copy code only",
        &format!("code-{id}"),
        code.clone(),
    );
    let code_only = row().key("code-only").child(code_only);
    let chooses = choice.is_some();
    let left = col()
        // The basis after `grow`, which sets it to nothing.
        .grow(1.0)
        .flex_basis(LINK_LEAST)
        .min_w(0.0)
        .gap(8.0)
        .children(choice);
    let panel = |left: El, right: Option<El>| {
        let both = row().gap(14.0).flex_wrap().child(left).children(right);
        col()
            .pt(10.0)
            .border_sides([1.0, 0.0, 0.0, 0.0], look.line)
            .child(both)
    };
    let (Some(address), Some(url)) = (address, url) else {
        let how = if chooses {
            "Choose the address for the link."
        } else {
            "Copy the token and pair from another client using this backend\u{2019}s reachable host."
        };
        let how = words(look, how).key("no-address");
        return panel(left.child(how).child(code_only), None);
    };
    let anywhere = main.link_from_anywhere(id);
    let what = format!("link-{id}");
    let shown = row()
        .key("url")
        .gap(8.0)
        .px(10.0)
        .py(6.0)
        .radius(values::CONTROL)
        .fill(look.code)
        .items_center()
        .child(
            col().data(Mask::Private).grow(1.0).min_w(0.0).child(
                // Secure and shown: drawn as it is, and left out of the accessibility tree.
                text(url.reveal().to_owned())
                    .secure()
                    .revealed(true)
                    .key("url-text")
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
        ));
    let left = left
        .child(shown)
        .children(anywhere.then(|| {
            text(access::FROM_ANYWHERE)
                .key("from-anywhere")
                .font(SMALL.lh(18.0))
                .color(look.waiting)
                .wrap()
        }))
        .children(main.link_audience(id).map(|said| {
            text(said)
                .key("audience")
                .font(TINY)
                .color(look.faint)
                .wrap()
        }))
        .child(code_only);
    let right = if access::loopback(&address) {
        col()
            .key("no-qr")
            .w(QR)
            .padding(12.0)
            .radius(values::CARD)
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
        col()
            .key("scan")
            .w(QR)
            .gap(6.0)
            .items_center()
            .child(qr(&url))
            .children((!anywhere).then(|| {
                text("The other device must be able to reach this address.")
                    .font(TINY)
                    .color(look.faint)
                    .wrap()
            }))
    };
    panel(left, Some(right))
}

pub(crate) fn copy(
    look: &Look,
    main: &Main,
    key: &str,
    label: &str,
    what: &str,
    secret: Secret,
) -> El {
    let done = main.copied_access(what);
    let what = what.to_owned();
    Button::new(if done { "Copied" } else { label })
        .variant(Variant::Ghost)
        .size(Size::Xs)
        .build(look.paint())
        .on_press(move |_: &mut App, tx: &mut Tx| {
            let what = what.clone();
            tx.copy_then(secret.reveal().to_owned(), move |app: &mut App, said, _| {
                app.note_access_copied(&what, said.is_ok());
            });
        })
        .key(key.to_owned())
}

fn qr(url: &Secret) -> El {
    qr_code(url.reveal(), "Pairing link. Scan to open on another device").data(Mask::Private)
}

/// The modules of a QR code as rectangles, black on white in both looks: that is what cameras read.
pub(crate) fn qr_code(words: &str, label: &str) -> El {
    let Ok(code) = QrCode::encode_text(words, QrCodeEcc::Medium) else {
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
        .label(label.to_owned())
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
        None if main.access_lost().is_some() => quiet(look, "Authorized clients cannot be loaded."),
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
        Badge::new("This device")
            .tone(Tone::Outline)
            .size(badge::Size::Small)
            .build(look.paint())
    });
    // Two devices of one name are told apart here, before the press.
    let facts = device.details.iter().cloned();
    let facts = facts.chain([paired(device, now)]).collect::<Vec<_>>();
    let about = col()
        // The whole of who a session is, as in the web app (`data-broadcast-private`).
        .data(Mask::Private)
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
        .child(
            text(device.last_seen(now))
                .key(format!("seen-{id}"))
                .font(TINY)
                .color(look.muted),
        )
        .children(
            { device.let_in_until.filter(|until| *until > now) }.map(|until| {
                let until = time::end(until, now);
                text(format!(
                    "Talia Connect cannot be reached. Let in without it until {until}."
                ))
                .key(format!("without-connect-{id}"))
                .font(TINY)
                .color(look.muted)
                .wrap()
            }),
        )
        .child(
            text(facts.join(" \u{b7} "))
                .key(format!("facts-{id}"))
                .font(TINY)
                .color(look.muted)
                .wrap(),
        )
        .child(scope_count(
            look,
            format!("client-scopes-{id}"),
            &device.scopes,
        ));
    // This app cannot take its own access away: the server refuses that.
    let hidden = main.device().on(broadcast_view::ON);
    let revoke = (!hidden && !device.current && main.may(access::WRITE) == Some(true)).then(|| {
        let busy = main.revoking(&device.session_id);
        let label = if busy { "Revoking\u{2026}" } else { "Revoke" };
        let id = id.clone();
        button(
            look,
            &format!("revoke-{id}"),
            label,
            Variant::DestructiveOutline,
            busy || main.connection_banner().is_some(),
            move |main| {
                main.ask_revoke(&id, now);
            },
        )
    });
    row()
        .key(format!("device-{id}"))
        .role("group")
        .label(if hidden {
            "Client session".to_owned()
        } else {
            device.name.clone()
        })
        .px(16.0)
        .py(12.0)
        .gap(12.0)
        .items_center()
        .child(icon(sign(device.kind), 18.0).color(look.muted))
        .child(about)
        .children(revoke)
}

/// The devices of Talia Connect: those that wait, then those that are trusted. None while there are
/// none, and for a server that does not know of them.
fn connect_devices(look: &Look, main: &Main, now: Millis) -> Option<El> {
    let trusted = main.trusted_devices()?;
    let waiting = main.waiting_devices();
    if trusted.is_empty() && waiting.is_empty() {
        return None;
    }
    let waiting = waiting.into_iter().map(|one| waiting_row(look, main, one));
    let trusted = trusted.iter().map(|one| trusted_row(look, main, one, now));
    Some(card(look, waiting.chain(trusted).collect()))
}

/// Whether nothing of a device can be pressed now: this session may not, the connection is away, or
/// the list is from before it was.
fn connect_off(main: &Main) -> bool {
    let away = main.connection_banner().is_some() || !main.access_fresh();
    away || main.may(access::WRITE) != Some(true)
}

fn waiting_row(look: &Look, main: &Main, request: &Request) -> El {
    let (id, code) = (&request.id, &request.code);
    let busy = main.connect_busy(id);
    let off = busy || connect_off(main);
    let about = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(4.0)
        .child(
            row()
                .gap(6.0)
                .items_center()
                .child(dot(look.waiting))
                .child(
                    text("Waiting for approval \u{b7}")
                        .font(TITLE)
                        .color(look.text),
                )
                .child(
                    text(code.clone())
                        .key(format!("waiting-code-{id}"))
                        .font(TITLE.mono())
                        .color(look.text),
                ),
        )
        // What the device says of itself, which can be anything: the code is what counts.
        .child(
            text(request.client.line())
                .key(format!("waiting-line-{id}"))
                .data(Mask::Private)
                .font(TINY)
                .color(look.muted)
                .wrap_anywhere(),
        )
        .child(
            text("Approve only if the device in front of you shows this code.")
                .font(TINY)
                .color(look.muted)
                .wrap(),
        );
    let answer = |key: &str, label: &str, variant, yes: bool| {
        let (id, code) = (id.clone(), code.clone());
        Button::new(label)
            .variant(variant)
            .size(Size::Xs)
            .disabled(off)
            .build(look.paint())
            .on_press(move |app: &mut App, tx: &mut Tx| {
                if let Some(main) = app.main_mut()
                    && main.approves(tx)
                {
                    main.answer_waiting_device(&id, &code, yes);
                }
            })
            // With the code: a button that has the keyboard is not that of another code.
            .key(format!("{key}-{}-{}", request.id, request.code))
    };
    let approve = if busy { "Saving\u{2026}" } else { "Approve" };
    row()
        .key(format!("waiting-{id}"))
        .role("group")
        .label(format!("Waiting for approval, code {code}"))
        .px(16.0)
        .py(12.0)
        .gap(8.0)
        .items_center()
        .child(about)
        .child(answer("deny", "Deny", Variant::DestructiveOutline, false))
        .child(answer("approve", approve, Variant::Default, true))
}

fn trusted_row(look: &Look, main: &Main, device: &Trusted, now: Millis) -> El {
    let key = &device.key;
    let busy = main.connect_busy(key);
    let line = device.client.line();
    // What cannot be seen cannot be revoked.
    let hidden = main.device().on(broadcast_view::ON);
    let about = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(4.0)
        .child(
            text(line.clone())
                .data(Mask::Private)
                .font(TITLE)
                .color(look.text)
                .wrap_anywhere(),
        )
        .child(
            text(trusted_since(device, now))
                .key(format!("trusted-since-{key}"))
                .font(TINY)
                .color(look.muted)
                .wrap(),
        );
    let revoke = (!hidden).then(|| {
        let key = key.clone();
        button(
            look,
            &format!("revoke-trusted-{key}"),
            if busy { "Revoking\u{2026}" } else { "Revoke" },
            Variant::DestructiveOutline,
            busy || connect_off(main),
            move |main| main.ask_revoke_trusted(&key, now),
        )
    });
    row()
        .key(format!("trusted-{key}"))
        .role("group")
        .label(if hidden {
            "Talia Connect device".to_owned()
        } else {
            line
        })
        .px(16.0)
        .py(12.0)
        .gap(12.0)
        .items_center()
        .child(about)
        .children(revoke)
}

// The dialogs, over the settings.

pub(crate) fn dialogs(look: &Look, main: &Main, window: (f32, f32)) -> Option<El> {
    if let Some(dialog) = crate::mcp_apps_view::dialog(look, main, window) {
        return Some(dialog);
    }
    if let Some(dialog) = main.pairing_dialog() {
        return Some(create(look, main, dialog, window));
    }
    main.access_question()
        .map(|question| confirm(look, main, question, window))
}

fn confirm(look: &Look, main: &Main, question: &Confirm, window: (f32, f32)) -> El {
    let after = main.after_revoking();
    let (title, facts, said) = match question {
        // A device of Talia Connect needs no pairing link.
        Confirm::Device { name, facts, .. } => (
            format!("Revoke {name}?"),
            Some(facts.clone()),
            (after.is_none())
                .then_some("This client will need a new pairing link before reconnecting."),
        ),
        Confirm::Trusted { name, facts, .. } => {
            (format!("Revoke {name}?"), Some(facts.clone()), None)
        }
        Confirm::Others => (
            "Revoke all other clients?".to_owned(),
            None,
            Some(
                "Other paired clients will need a new pairing link before reconnecting. Open \
                 pairing links stop working too.",
            ),
        ),
    };
    let securing = main.securing();
    let content = col()
        .gap(14.0)
        .child(
            col()
                .gap(4.0)
                .child(strong(look, title))
                .children(facts.map(|facts| {
                    text(facts)
                        .key("revoke-facts")
                        .font(SMALL.lh(18.0))
                        .color(look.muted)
                        .wrap()
                }))
                .children(said.map(|said| words(look, said)))
                .children(after.map(|after| {
                    let said = match after {
                        After::Returns { sure: false, .. } => {
                            "It is not certain that approval for new devices is on, so a revoked \
                             device signed in to your Talia Connect account may connect again on \
                             its own."
                        }
                        After::Returns { .. } => {
                            "Approval for new devices is off, so a revoked device signed in to \
                             your Talia Connect account can connect again on its own."
                        }
                        After::Waits => APPROVED_AGAIN,
                    };
                    words(look, said).key("revoke-after")
                })),
        )
        .children(match after {
            Some(After::Returns { require, .. }) => Some(require_approval(look, require, securing)),
            _ => None,
        })
        .children(main.unsecured().map(|why| {
            let why = format!("Nothing was revoked, as approval was not turned on. {why}");
            alert(look, &why).key("revoke-unsecured")
        }))
        .child(
            row()
                .key("revoke-actions")
                .gap(8.0)
                .justify_end()
                // It has the keyboard, so that Return says no.
                .child(
                    button(
                        look,
                        "revoke-no",
                        "Cancel",
                        Variant::Secondary,
                        securing,
                        |main| main.answer_access_question(false),
                    )
                    .autofocus(),
                )
                .child(button(
                    look,
                    "revoke-yes",
                    if securing {
                        "Revoking\u{2026}"
                    } else {
                        "Revoke"
                    },
                    Variant::DestructiveOutline,
                    securing || main.revoke_waits() || main.connection_banner().is_some(),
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

const APPROVED_AGAIN: &str = "The device has to be approved here before it can connect again.";

/// The tick that turns approval on before the device is revoked.
fn require_approval(look: &Look, on: bool, off: bool) -> El {
    const TITLE: &str = "Require approval for new devices";
    let tick = Checkbox::new(on)
        .label(TITLE)
        .hide_label()
        .disabled(off)
        .on_toggle(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.toggle_require_approval();
            }
        })
        .build(look.paint())
        .key("revoke-require-approval");
    row()
        .key("require-approval")
        .items_start()
        .gap(10.0)
        .child(tick)
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(text(TITLE).font(SMALL).color(look.text))
                .child(words(look, APPROVED_AGAIN)),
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
                .data(Mask::Field)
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
        // The presets go under the words where these would have no room.
        .flex_wrap()
        .child(
            col()
                .grow(1.0)
                .shrink()
                // The dialog is 400 points wide at the most, and there they stand beside each other.
                .flex_basis(150.0)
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
            .radius(values::CONTROL)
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
                    Variant::Secondary,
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
                    Variant::Default,
                    creating || chosen.is_empty() || main.connection_banner().is_some(),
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
        .build(look.paint())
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
