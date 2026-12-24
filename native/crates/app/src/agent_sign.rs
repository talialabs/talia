//! The sign of an agent of the ACP registry: its own icon, in the colour of the text of its place
//! (`AcpRegistryAgentIcon`). Where there is none to draw, the caller keeps the general sign. And
//! the signs of a thread's row: the accounts it ran on, with the badge that tells one account of
//! a provider from another (`SidebarProviderStack`).

use rune::{Color, El, el, icon, row, text};
use talia_native_client::acp_registry::instance_icon;
use talia_native_client::shell::ThreadRow;

use crate::app::Main;
use crate::look::{BADGE, Look};
use crate::{icons, printed};

/// How many of the accounts a thread was handed off from a row shows.
const EARLIER: usize = 2;

/// The icon at `address`, `size` points square; none while it is not here.
pub(crate) fn at(look: &Look, address: Option<&str>, size: f32, ink: Color) -> Option<El> {
    let pixels = look.icons.agent(address?, ink)?;
    Some(el().w(size).h(size).pixels(&pixels))
}

/// The icon of the provider instance `instance`; none for other providers.
pub(crate) fn of(look: &Look, main: &Main, instance: &str, size: f32, ink: Color) -> Option<El> {
    let address = instance_icon(main.server_config().value(), instance);
    at(look, address.as_deref(), size, ink)
}

/// What changes when the sign of `instance` does: for a row that is kept.
pub(crate) fn version(look: &Look, main: &Main, instance: &str) -> Option<(u64, u64)> {
    let address = instance_icon(main.server_config().value(), instance)?;
    let pixels = look.icons.agent(&address, look.muted)?;
    Some(pixels.signature())
}

/// The program that runs the account `instance`, which is what says which logo is its: an account
/// has an id of its own (`claude_work`). One that is not listed goes by its id.
pub(crate) fn driver<'a>(main: &'a Main, instance: &'a str) -> &'a str {
    let entry = main.catalog().list.provider(instance);
    entry.map_or(instance, |one| one.driver.as_str())
}

/// The sign of one instance on a row: its own, else its driver's.
fn on_row(look: &Look, main: &Main, instance: &str) -> El {
    of(look, main, instance, 12.0, look.muted).unwrap_or_else(|| {
        if driver(main, instance) == "claudeAgent" {
            icon(&icons::CLAUDE, 12.0).color(look.claude.alpha(0.6))
        } else {
            icon(&icons::AGENT, 12.0).color(look.muted)
        }
    })
}

/// The instances whose signs a row shows, the one the thread is on last.
fn stack(thread: &ThreadRow) -> impl Iterator<Item = &str> {
    let earlier = thread.handed_off_from.len().saturating_sub(EARLIER);
    let earlier = thread.handed_off_from[earlier..].iter().map(String::as_str);
    earlier.chain([thread.provider.as_str()])
}

/// What changes when the signs of a row do, for one that is kept.
pub(crate) fn row_version(look: &Look, main: &Main, thread: &ThreadRow) -> impl std::hash::Hash {
    let all = stack(thread).map(|instance| {
        let entry = main.catalog().list.provider(instance);
        (
            instance.to_owned(),
            version(look, main, instance),
            entry.map(|one| (one.driver.clone(), one.initials.clone(), one.accent.clone())),
        )
    });
    all.collect::<Vec<_>>()
}

/// The signs of a thread's row: faint under one another what it ran on before, and in front the
/// account it is on, badged where another has the same sign.
pub(crate) fn row_signs(look: &Look, main: &Main, thread: &ThreadRow) -> El {
    let mut signs = row().items_end();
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
        let entry = main.catalog().list.provider(instance);
        let badge = entry.and_then(|one| {
            let letters = one.initials.as_deref()?;
            Some(badge(look, letters, one.accent.as_deref()))
        });
        signs = signs.child(sign).children(badge);
    }
    signs
}

/// The tab of initials beside a logo, filled with the account's colour where it has one.
fn badge(look: &Look, letters: &str, accent: Option<&str>) -> El {
    let accent = accent.and_then(colour);
    let (fill, ink) = match accent {
        Some(fill) => (fill, printed::on(fill)),
        None => {
            let share = if look.kit.dark { 0.24 } else { 0.10 };
            (look.window.mix(look.title, share), look.title)
        }
    };
    row()
        .key("provider-badge")
        .role("img")
        .label(letters.to_owned())
        .ml(-4.0)
        .mb(-3.0)
        .h(14.0)
        .px(2.5)
        .radius(5.0)
        .items_center()
        .border(1.0, look.window)
        .fill(fill)
        .child(text(letters.to_owned()).font(BADGE).color(ink))
}

/// `#rrggbb` as a colour.
pub(crate) fn colour(hex: &str) -> Option<Color> {
    let value = u32::from_str_radix(hex.strip_prefix('#')?, 16).ok()?;
    Some(Color::srgb(value))
}
