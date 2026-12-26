//! Where the account's tunnel leads to this machine, for a pairing link
//! (`talia pair --connect`) and for an agent (`talia mcp url`). Only while the machine is linked and its tunnel is
//! open: a link with another address would lead nowhere. Not upstream's.

use std::path::Path;

use url::{Host, Url};

use crate::files::{FileError, Files, Word};

/// Why there is no address to give.
#[derive(Debug, thiserror::Error)]
pub enum NoAddressNow {
    #[error("This machine is not linked to Talia Connect.")]
    NotLinked,
    #[error("This machine's Talia Connect tunnel is not open.{}", .0.as_ref().map_or_else(String::new, |why| format!(" {why}")))]
    NotOpen(Option<String>),
    #[error(transparent)]
    File(#[from] FileError),
}

/// `https://<name>`, without a slash at its end, as the server with the process
/// id `pid` says it: what a killed one left does not count.
///
/// # Errors
/// When the machine is not linked, its tunnel is not open, or a file cannot be read.
pub fn open_address(state_dir: &Path, pid: u32) -> Result<String, NoAddressNow> {
    let files = Files::of(state_dir);
    // The wish goes first when a link is ended.
    let link = files.link()?.filter(|link| !link.revoked);
    let (Some(link), Some(_)) = (link, files.wish()?) else {
        return Err(NoAddressNow::NotLinked);
    };
    let told = files.told().filter(|told| told.pid == pid);
    let open = told
        .as_ref()
        .is_some_and(|told| told.state == Word::Open && told.host == link.host);
    let address = link.host.filter(|_| open && link.tunnel.is_some());
    let address = address.and_then(|host| {
        let address = format!("https://{host}");
        let url = Url::parse(&address).ok()?;
        (url.host() == Some(Host::Domain(host.as_str()))).then_some(address)
    });
    address.ok_or_else(|| NoAddressNow::NotOpen(told.and_then(|told| told.why)))
}
