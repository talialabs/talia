//! `talia pair --connect`: the code goes into a link with the address of this
//! machine's Talia Connect tunnel. Not upstream's.
//!
//! **What gives access**: the code is the same as without the flag. But the
//! address is open to everybody, so whoever comes by the link can use it from
//! anywhere, once. "Require approval for new devices" is about devices that come
//! through the account, and does not ask for this one.

use std::path::Path;

use talia_connect::{NoAddressNow, open_address};
use talia_contracts::AuthEnvironmentScope as Scope;

use crate::failure::Failure;
use crate::spec::Line;

/// Stands under the link.
pub(super) const NOTE: &str = "Whoever has this link gets in once, from anywhere, until it is \
    used or expires. \"Require approval for new devices\" does not ask for it.";

/// What cannot be asked for together with `--connect`.
pub(super) fn check(line: &Line, scopes: &[Scope]) -> Result<(), Failure> {
    if line.switch("tailscale") {
        return Err(Failure::new(
            "--connect and --tailscale each name an address, and a link has one. Use one of them.",
        ));
    }
    // Also when that scope was named by itself: it is what makes the difference.
    if line.switch("administrative") || scopes.contains(&Scope::RelayConfigure) {
        return Err(Failure::new(
            "--connect makes a link that works from anywhere, so it cannot grant the right to set \
             up Talia Connect. Leave out --administrative and the scope relay:configure.",
        ));
    }
    Ok(())
}

pub(super) fn with_dev_url() -> Failure {
    // What the tunnel leads to is this server, where the pairing page is not.
    Failure::new(
        "The running server has its web app on a development server (--dev-url), which its Talia \
         Connect address does not lead to. Pair without --connect.",
    )
}

/// The address, of the server that runs as `pid` on the data in `base_dir`.
pub(super) fn address(base_dir: &Path, pid: i32) -> Result<String, Failure> {
    let pid = u32::try_from(pid).unwrap_or_default();
    open_address(&base_dir.join("userdata"), pid).map_err(|why| {
        let status = "`talia connect status` says how it is.";
        // What the system says of a file has no full stop.
        let (end, next) = match why {
            NoAddressNow::NotLinked => ("", "`talia connect` links it."),
            NoAddressNow::NotOpen(_) => ("", status),
            NoAddressNow::File(_) => (".", status),
        };
        Failure::new(format!("{why}{end} No pairing link was made. {next}"))
    })
}
