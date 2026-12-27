//! Settings, "Phone & browser": where the person's machines are on another device, how that gets onto
//! its home screen, and whether this computer is reached there (`PhoneSection` of the web app's
//! `WelcomePage.tsx`, where the code leads to upstream's own app).

use rune::{El, Tx, col, el, icon, row, text};
use talia_native_client::connect::SignIn;
use talia_native_client::preferences::PHONE;
use talia_native_parts::button::{Button, Size, Variant};

use crate::access_view::qr_code;
use crate::app::connect_switch::PhoneWay;
use crate::app::settings::Page;
use crate::app::{App, Main};
use crate::connect_view::{SIGN_IN, under};
use crate::icons;
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY};
use crate::preferences_view::around;
use crate::settings_page::{card, heading};

/// Beside the steps the code needs this much. In a narrower page it stands over them.
const BESIDE: f32 = 460.0;

fn button(look: &Look, key: &str, words: &str, press: impl Fn(&mut App, &mut Tx) + 'static) -> El {
    Button::new(words)
        .variant(Variant::Secondary)
        .size(Size::Micro)
        .build(look.paint())
        .on_press(press)
        .key(key.to_owned())
        .press_on_return()
}

fn said(look: &Look, words: impl Into<String>) -> El {
    text(words.into()).font(SMALL).color(look.text).wrap()
}

fn small(look: &Look, words: impl Into<String>) -> El {
    text(words.into()).font(TINY).color(look.muted).wrap()
}

/// `column`: how wide the page is.
pub(crate) fn page(look: &Look, app: &App, main: &Main, column: f32) -> El {
    let (id, here) = app.computer_for_phone();
    // None: the app has no connection to it. The shown machine says nothing about it.
    let subject = app.server_screen(id);
    let name = if here {
        "this computer".to_owned()
    } else {
        subject.unwrap_or(main).environment.clone()
    };
    let title = if here { "This computer" } else { &name };
    col()
        .key("phone-page")
        .gap(24.0)
        .child(around(
            look,
            main,
            PHONE,
            card(look, vec![way(look, app, column)]),
        ))
        .child(
            col()
                .key("phone-computer")
                .gap(8.0)
                .child(heading(look, title))
                .child(card(look, vec![reach(look, app, subject, &name)])),
        )
}

fn way(look: &Look, app: &App, column: f32) -> El {
    let address = app.connect_page_address().to_owned();
    let shown = address.trim_start_matches("https://").to_owned();
    let step = |number: &str, parts: Vec<El>| {
        row()
            .role("listitem")
            .gap(12.0)
            .child(
                text(number.to_owned())
                    .font(SMALL)
                    .color(look.muted)
                    .w(10.0),
            )
            .child(col().grow(1.0).min_w(0.0).gap(6.0).children(parts))
    };
    let (copied, opened) = (address.clone(), address.clone());
    let ways = row()
        .gap(8.0)
        .child(button(look, "phone-copy", "Copy address", move |_, tx| {
            tx.copy(copied.clone());
        }))
        .child(button(look, "phone-open", "Open here", move |app, tx| {
            crate::about_view::open_link(app, &opened, tx);
        }));
    let who = match app.connect_sign_in() {
        Some(SignIn::In { identity, .. }) => identity.as_deref(),
        _ => None,
    };
    let account = match who {
        Some(who) => format!("Sign in there with the same account: {who}"),
        None => "Sign in there with the same account as here.".to_owned(),
    };
    let steps = col()
        .key("phone-steps")
        .role("list")
        .grow(1.0)
        .min_w(0.0)
        .gap(16.0)
        .child(step(
            "1",
            vec![
                said(look, format!("Scan the code with your phone, or open {shown} in any browser.")),
                ways,
            ],
        ))
        .child(step("2", vec![said(look, account).key("phone-account")]))
        .child(step(
            "3",
            vec![
                said(look, "Put it on the home screen. It then opens like an app."),
                small(
                    look,
                    "iPhone, iPad: in Safari tap Share, then “Add to Home Screen”. Notices come only \
                     to the one on the home screen, from iOS 16.4 on.",
                ),
                small(look, "Android: open the menu of Chrome, then “Add to Home screen”."),
            ],
        ));
    // Only the page's address: whoever scans it has to sign in.
    let code = qr_code(&address, &format!("QR code for {shown}"));
    let code = col().key("phone-code").items_center().child(code);
    let body = if column < BESIDE {
        col().gap(16.0).child(code).child(steps)
    } else {
        row().gap(24.0).child(steps).child(code)
    };
    col()
        .px(16.0)
        .py(16.0)
        .gap(16.0)
        .child(small(
            look,
            "Your machines and their threads, in the browser of a phone, a tablet or another \
             computer. There is nothing to install.",
        ))
        .child(body)
}

/// Whether a phone gets to the machine now, or what is still to do for that.
fn reach(look: &Look, app: &App, subject: Option<&Main>, name: &str) -> El {
    let is_in = matches!(app.connect_sign_in(), Some(SignIn::In { .. }));
    let way = subject.map_or(PhoneWay::Unknown, Main::phone_way);
    let is_there = matches!(way, PhoneWay::Reached | PhoneWay::On);
    let same = if is_in {
        "Sign in there with the same account."
    } else {
        "Sign in there with the account that it was linked with."
    };
    // Where it is switched on, which is of the machine it is about.
    let settings = |words: &str| {
        let id = app.computer_for_phone().0.to_owned();
        button(look, "phone-settings", words, move |app, _| {
            app.open_settings_of(&id, Page::Access);
        })
    };
    let (words, ends) = match &way {
        PhoneWay::Asking => (
            format!("Checking whether your phone can reach {name}…"),
            None,
        ),
        PhoneWay::Reached => (format!("Your phone can reach {name}. {same}"), None),
        PhoneWay::On => (
            format!(
                "Talia Connect is on for {name}. Whether your phone can reach it has not been \
                 checked yet."
            ),
            None,
        ),
        PhoneWay::Shut { .. } => (
            format!("Talia Connect is on, but your phone cannot reach {name}."),
            Some(settings("Check Talia Connect")),
        ),
        PhoneWay::Anothers => (
            format!("Your phone cannot reach {name} with this account: it is in another one."),
            Some(settings("Check Talia Connect")),
        ),
        PhoneWay::Off if is_in => (
            format!(
                "Your phone cannot reach {name} yet. Switch on Talia Connect for it, \
                 then it can."
            ),
            Some(settings("Set up Talia Connect")),
        ),
        PhoneWay::Off => (
            format!(
                "Your phone cannot reach {name} yet. Sign in here first, then switch on \
                 Talia Connect for it."
            ),
            None,
        ),
        PhoneWay::Unknown => (
            format!("The app cannot tell now whether your phone can reach {name}."),
            subject.map(|_| settings("Check Talia Connect")),
        ),
    };
    let why = match &way {
        PhoneWay::Shut { why } => why.clone(),
        _ => None,
    };
    // Only what was looked at and found to work.
    let sign = match way {
        PhoneWay::Reached => icon(&icons::CIRCLE_CHECK, 16.0)
            .key("phone-tick")
            .color(look.done),
        _ => icon(&icons::PHONE, 16.0).color(look.muted),
    };
    // Nothing leads on without it, except where the machine is reached already.
    let signs_in = (!is_in && !is_there).then(|| {
        let offered = matches!(app.connect_sign_in(), Some(SignIn::Out { .. }));
        col()
            .key("phone-sign-in-part")
            .gap(8.0)
            .items_start()
            .children(offered.then(|| {
                button(look, "phone-sign-in", SIGN_IN, |app, _| {
                    app.sign_in_to_connect(|_, _, _| ());
                })
            }))
            .children(under(look, app, "phone"))
    });
    row()
        .px(16.0)
        .py(12.0)
        .gap(12.0)
        .child(el().pt(1.0).child(sign))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(8.0)
                .items_start()
                .child(
                    text(words)
                        .key("phone-reach")
                        .role("status")
                        .font(SMALL_MEDIUM)
                        .color(look.text)
                        .wrap(),
                )
                .children(why.map(|why| {
                    text(why)
                        .key("phone-why")
                        .font(TINY)
                        .color(look.failed)
                        .wrap_anywhere()
                }))
                .children(ends)
                .children(signs_in),
        )
}
