//! The sign of an agent of the ACP registry: its own icon, in the colour of the text of its place
//! (`AcpRegistryAgentIcon`). Where there is none to draw, the caller keeps the general sign.

use rune::{Color, El, el};
use talia_native_client::acp_registry::instance_icon;

use crate::app::Main;
use crate::look::Look;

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
