//! The sign of an agent of the ACP registry: its own icon, in the colour of the text of its place
//! (`AcpRegistryAgentIcon`). Where there is none to draw, the caller keeps the general sign. The
//! tab of letters that tells one account of a provider from another, for every place with a sign
//! (`ProviderInstanceIcon`): [`account`] says whether there is one, [`beside`] and [`cornered`]
//! draw it. And the signs of a thread's row: the accounts it ran on (`SidebarProviderStack`).

use rune::{Color, El, el, icon, row, text};
use talia_native_client::acp_registry::instance_icon;
use talia_native_client::model_list::{Entry, ModelList, initials};
use talia_native_client::shell::ThreadRow;

use crate::app::Main;
use crate::look::{ACCOUNT, Look};
use crate::{icons, printed};

mod logos;

/// How many of the accounts a thread was handed off from a row shows.
const EARLIER: usize = 2;

/// The icon at `address`, `size` points square; none while it is not here.
pub(crate) fn at(look: &Look, address: Option<&str>, size: f32, ink: Color) -> Option<El> {
    let pixels = look.icons.agent(address?, ink)?;
    Some(el().w(size).h(size).pixels(&pixels))
}

/// The icon of the provider instance `instance`; none for other providers.
pub(crate) fn of(look: &Look, main: &Main, instance: &str, size: f32, ink: Color) -> Option<El> {
    let address = instance_icon(main.drawn_config().value(), instance);
    at(look, address.as_deref(), size, ink)
}

/// What changes when the sign of `instance` does: for a row that is kept.
pub(crate) fn version(look: &Look, main: &Main, instance: &str) -> Option<(u64, u64)> {
    let address = instance_icon(main.drawn_config().value(), instance)?;
    let pixels = look.icons.agent(&address, look.muted)?;
    Some(pixels.signature())
}

/// The program that runs the account `instance`, which is what says which logo is its: an account
/// has an id of its own (`claude_work`). One that is not listed goes by its id.
pub(crate) fn driver<'a>(main: &'a Main, instance: &'a str) -> &'a str {
    let entry = main.drawn_accounts().provider(instance);
    entry.map_or(instance, |one| one.driver.as_str())
}

/// The sign of one instance on a row, its own or its driver's, a little faint.
fn on_row(look: &Look, main: &Main, instance: &str) -> El {
    let own = of(look, main, instance, 12.0, look.muted);
    let sign = own.unwrap_or_else(|| logo(look, driver(main, instance), 12.0));
    sign.opacity(0.6)
}

/// The instances whose signs a row shows, the one the thread is on last.
fn stack(thread: &ThreadRow) -> impl Iterator<Item = &str> {
    let earlier = thread.handed_off_from.len().saturating_sub(EARLIER);
    let earlier = thread.handed_off_from[earlier..].iter().map(String::as_str);
    earlier.chain([thread.provider.as_str()])
}

/// What changes when the signs of a row do, for one that is kept.
pub(crate) fn row_version(look: &Look, main: &Main, thread: &ThreadRow) -> impl std::hash::Hash {
    let to_come = main.config_to_come();
    let all = stack(thread).map(|instance| {
        let entry = main.drawn_accounts().provider(instance);
        (
            instance.to_owned(),
            version(look, main, instance),
            entry.map(|one| (one.driver.clone(), one.initials.clone(), one.accent.clone())),
        )
    });
    (to_come, all.collect::<Vec<_>>())
}

/// The signs of a thread's row: faint under one another what it ran on before, and in front the
/// account it is on, badged where another has the same sign.
pub(crate) fn row_signs(look: &Look, main: &Main, thread: &ThreadRow) -> El {
    let mut signs = row().items_end();
    if main.config_to_come() {
        // Which logo an account has, and whether it has a tab, is not known yet.
        return signs.size(12.0, 12.0);
    }
    let mut all = stack(thread).peekable();
    while let Some(instance) = all.next() {
        let sign = on_row(look, main, instance);
        if all.peek().is_some() {
            // The next one lies over it.
            let under = el()
                .key(format!("earlier:{instance}"))
                .mr(-6.0)
                .child(sign.opacity(0.35).grayscale(1.0));
            signs = signs.child(under);
            continue;
        }
        let account = plain(main.drawn_accounts(), instance);
        let tab = account.map(|account| inline(look, account, look.window));
        signs = signs.child(sign).children(tab);
    }
    signs
}

/// The account behind a sign, where the logo alone does not say which it is.
#[derive(Clone, Copy)]
pub(crate) struct Account<'a> {
    /// What its tab says.
    pub letters: &'a str,
    pub accent: Option<&'a str>,
    /// In full, for the tooltip and the screen reader.
    pub name: &'a str,
}

/// An [`Account`] kept apart from the list it was read from, in what a row is told.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Kept {
    pub letters: String,
    pub accent: Option<String>,
    pub name: String,
}

impl Account<'_> {
    pub(crate) fn keep(self) -> Kept {
        Kept {
            letters: self.letters.to_owned(),
            accent: self.accent.map(str::to_owned),
            name: self.name.to_owned(),
        }
    }
}

impl Kept {
    pub(crate) fn lend(&self) -> Account<'_> {
        Account {
            letters: &self.letters,
            accent: self.accent.as_deref(),
            name: &self.name,
        }
    }
}

/// The logo of the program `driver`; the general sign for one talia has no drawing for.
pub(crate) fn logo(look: &Look, driver: &str, size: f32) -> El {
    logos::of(look, driver, size).unwrap_or_else(|| {
        icon(&icons::AGENT, size)
            .color(look.muted)
            .key("sign-agent")
    })
}

/// The sign of a text generator of the brand `brand` (`textGeneratorBrand`): the service's logo,
/// or, for a server of one's own, the letters of its name marked with the protocol it speaks.
pub(crate) fn generator(look: &Look, brand: &str, name: &str, size: f32) -> El {
    if brand != "openaiCompatible" {
        return logo(look, brand, size);
    }
    let letters = text(initials(name)).font(ACCOUNT).color(look.text);
    let mark = el()
        .size(12.0, 12.0)
        .radius(6.0)
        .center()
        .border(1.0, look.line)
        .fill(look.card)
        .child(logo(look, "openai", 8.0).color(look.text))
        .pin(None, None, Some(-5.0), Some(-5.0));
    el().key("sign-custom")
        .size(size, size)
        .radius(6.0)
        .center()
        .border(1.0, look.line)
        .fill(look.card)
        .child(letters)
        .child(mark)
}

/// The sign of a subagent: its own icon where it has one, else its program's logo.
pub(crate) fn of_agent(
    look: &Look,
    main: &Main,
    instance: Option<&str>,
    driver: &str,
    size: f32,
) -> El {
    let own = instance.and_then(|instance| of(look, main, instance, size, look.muted));
    own.unwrap_or_else(|| logo(look, driver, size))
}

/// The sign of an entry of a list of models, `size` points square, with its account. A text
/// generator is no account of the server's: it has its service's sign, also where it stands in for
/// an account of the same id.
pub(crate) fn of_entry<'a>(
    look: &Look,
    main: &'a Main,
    entry: &'a Entry,
    size: f32,
) -> (El, Option<Account<'a>>) {
    let known = main.drawn_accounts().provider(&entry.instance);
    if known.is_some_and(|one| one.driver == entry.driver) {
        let sign = of_agent(look, main, Some(&entry.instance), &entry.driver, size);
        return (sign, account(main, &entry.instance));
    }
    let account = entry.letters.as_deref().map(|letters| Account {
        letters,
        accent: entry.accent.as_deref(),
        name: &entry.name,
    });
    // A service without a sign of its own has letters, which a line of small text has no room for.
    let sign = if size < 20.0 && entry.driver == "openaiCompatible" {
        logo(look, "openai", size)
    } else {
        generator(look, &entry.driver, &entry.name, size)
    };
    (sign, account)
}

/// The sign of the account `instance` with its tab beside it, as a small sign in a line has it.
pub(crate) fn in_line(look: &Look, main: &Main, instance: &str, size: f32, ground: Color) -> El {
    let sign = of_agent(look, main, Some(instance), driver(main, instance), size);
    beside(look, sign, plain(main.drawn_accounts(), instance), ground)
}

/// The account `instance` is, as the model button and the list's rail tell it: none where there
/// is one account of its kind, without a colour (`shouldShowInstanceBadge`).
pub(crate) fn account<'a>(main: &'a Main, instance: &str) -> Option<Account<'a>> {
    let entry = main.drawn_accounts().provider(instance)?;
    Some(Account {
        letters: entry.letters.as_deref()?,
        accent: entry.accent.as_deref(),
        name: &entry.name,
    })
}

/// [`account`] as the lists of threads and the settings tell it: the plain two letters of its
/// name, whatever another account's are.
pub(crate) fn plain<'a>(list: &'a ModelList, instance: &str) -> Option<Account<'a>> {
    let entry = list.provider(instance)?;
    Some(Account {
        letters: entry.initials.as_deref()?,
        accent: entry.accent.as_deref(),
        name: &entry.name,
    })
}

/// `sign` with its account's tab over its lower corner, taking its own room: for a small sign.
/// `ground` is what lies behind, which the ring round the tab is drawn in.
pub(crate) fn beside(look: &Look, sign: El, account: Option<Account>, ground: Color) -> El {
    match account {
        Some(account) => row()
            .items_end()
            .child(sign)
            .child(inline(look, account, ground)),
        None => sign,
    }
}

/// `sign`, `size` points square, with the tab on its lower corner and no room of its own: for a
/// large sign.
pub(crate) fn cornered(
    look: &Look,
    sign: El,
    size: f32,
    account: Option<Account>,
    ground: Color,
) -> El {
    match account {
        Some(account) => el()
            .size(size, size)
            .child(sign)
            .child(tab(look, account, ground).pin(None, None, Some(-3.0), Some(-5.0))),
        None => sign,
    }
}

/// The tab where it stands beside its logo, over the lower corner.
fn inline(look: &Look, account: Account, ground: Color) -> El {
    tab(look, account, ground).ml(-4.0).mb(-3.0)
}

/// The tab of letters of a logo, filled with the account's colour where it has one.
pub(crate) fn tab(look: &Look, account: Account, ground: Color) -> El {
    let accent = account.accent.and_then(colour);
    let (fill, ink) = match accent {
        Some(fill) => (fill, printed::on(fill)),
        None => {
            let share = if look.kit.dark { 0.24 } else { 0.10 };
            (ground.mix(look.title, share), look.title)
        }
    };
    row()
        .key("provider-badge")
        .role("img")
        .label(account.name.to_owned())
        .h(14.0)
        .px(2.5)
        .radius(5.0)
        .items_center()
        .border(1.0, ground)
        .fill(fill)
        .child(text(account.letters.to_owned()).font(ACCOUNT).color(ink))
}

/// `#rrggbb` as a colour.
pub(crate) fn colour(hex: &str) -> Option<Color> {
    let value = u32::from_str_radix(hex.strip_prefix('#')?, 16).ok()?;
    Some(Color::srgb(value))
}
