//! How the person who started the server gets in: upstream's `startupAccess.ts`
//! and `openStartupBrowser`. The token is printed to standard output; as
//! upstream has it, it also lies in clear in the database until it is used or
//! too old.

use std::io::Write as _;
use std::net::{IpAddr, Ipv4Addr, UdpSocket};
use std::process::Stdio;

use talia_app::HookError;
use talia_auth::StartupPairing;
use talia_cli::qr;
use tokio::process::Command;

use crate::options::{is_loopback, is_wildcard};
use crate::{front, private_network};

/// Who can reach the server.
#[derive(Clone, Copy, Debug)]
pub enum Reach<'a> {
    /// Whoever reaches the address it listens on.
    Host(Option<&'a str>),
    /// `--lan`: this machine, its local networks and the tailnet. With the
    /// address other devices are told; loopback when none was found.
    Lan(Ipv4Addr),
}

impl<'a> Reach<'a> {
    pub fn of(host: Option<&'a str>, lan: bool) -> Self {
        if lan {
            Self::Lan(private_network::address())
        } else {
            Self::Host(host)
        }
    }
}

/// [`connection_string`] for `talia pair`, which reads what a server wrote of
/// itself.
pub(crate) fn address(host: Option<&str>, port: u16, lan: bool) -> String {
    connection_string(Reach::of(host, lan), port)
}

/// [`beyond_this_machine`] for `talia service`.
pub(crate) fn exposure(host: &str, lan: bool) -> Option<String> {
    beyond_this_machine(Reach::of(Some(host), lan), false)
}

/// The address another device uses.
fn connection_string(reach: Reach<'_>, port: u16) -> String {
    let host = match reach {
        Reach::Host(host) => host,
        Reach::Lan(address) => return front::origin(Some(&address.to_string()), port),
    };
    match host {
        Some(host) if is_wildcard(host) => {
            let address = outward_address().map(|address| address.to_string());
            front::origin(address.as_deref(), port)
        }
        _ => front::origin(host, port),
    }
}

/// The address of the network this machine reaches others by. Connecting a
/// datagram socket sends nothing; it only picks the route.
fn outward_address() -> Option<IpAddr> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    // An address reserved for documentation: nobody has it.
    socket.connect((Ipv4Addr::new(192, 0, 2, 1), 9)).ok()?;
    Some(socket.local_addr().ok()?.ip())
}

fn headless_text(reach: Reach<'_>, address: &str, pairing_url: &str) -> Option<String> {
    let (_, fragment) = pairing_url.split_once('#')?;
    let (_, token) =
        url::form_urlencoded::parse(fragment.as_bytes()).find(|(name, _)| name == "token")?;
    let mut text = format!(
        "talia server is ready.\n\
         Connection string: {address}\n\
         Token: {token}\n\
         Pairing URL: {pairing_url}\n\
         App link: {}\n",
        qr::app_link(pairing_url)
    );
    if let Some(warning) = beyond_this_machine(reach, address.starts_with("https://")) {
        text.push('\n');
        text.push_str(&warning);
    }
    if let Some(code) = qr::terminal(pairing_url) {
        text.push('\n');
        text.push_str(&code);
        text.push('\n');
    }
    Some(text)
}

/// What to know when others can reach the server. The address can come from a
/// variable that was set for another one. `https` is true when the address
/// printed above is that of Tailscale Serve: then only the others are plain.
fn beyond_this_machine(reach: Reach<'_>, https: bool) -> Option<String> {
    let host = match reach {
        Reach::Host(host) => host.filter(|_| !is_loopback(host))?,
        Reach::Lan(address) => {
            let risk = if https {
                "Its other addresses use plain HTTP: anyone on the same network can\n\
                 read the token on its way there and control this machine.\n"
            } else if address.is_loopback() {
                "No address for other devices was found. talia speaks plain HTTP: whoever\n\
                 reads the token on its way can control this machine.\n"
            } else {
                "talia speaks plain HTTP: anyone on the same network can read the token on\n\
                 its way and control this machine.\n"
            };
            return Some(format!(
                "Warning: talia serves your local networks and tailnet (--lan or T3CODE_LAN);\n\
                 connections from elsewhere are closed. {risk}"
            ));
        }
    };
    let at = if is_wildcard(host) {
        "on every network of this machine"
    } else {
        host
    };
    let (which, them) = if https {
        ("Its other addresses use", "them")
    } else {
        ("This address uses", "it")
    };
    Some(format!(
        "Warning: talia listens on more than this machine: {at}\n\
         (--host or T3CODE_HOST; --host 127.0.0.1 keeps it to this machine).\n\
         {which} plain HTTP. Anyone on the same network can read the\n\
         token and control this machine. Use {them} over a VPN or tailnet you trust.\n"
    ))
}

/// `println!` would end the server when nobody reads its output any more, as in
/// `talia serve | head -3`.
fn print(text: &str) {
    if let Err(error) = writeln!(std::io::stdout().lock(), "{text}") {
        tracing::warn!(%error, "could not print how to sign in");
    }
}

/// Prints the way in for `serve`.
pub async fn print_details(
    pairing: &dyn StartupPairing,
    reach: Reach<'_>,
    port: u16,
    // The https address of `--tailscale-serve`, when it answers.
    served: Option<String>,
) -> Result<(), HookError> {
    let address = served.unwrap_or_else(|| connection_string(reach, port));
    let url = pairing.pairing_url(&address).await?;
    let text = headless_text(reach, &address, &url).ok_or("the pairing address has no token")?;
    print(&text);
    Ok(())
}

/// Prints a way in from the internet, with a code of its own.
pub async fn print_public(pairing: &dyn StartupPairing, host: &str) -> Result<(), HookError> {
    let url = pairing
        .public_pairing_url(&format!("https://{host}"))
        .await?;
    print(&format!(
        "Through your tunnel, once it is connected:\n\
         Public pairing URL: {url}\n\
         Whoever opens it first controls this machine. It works once, for five minutes."
    ));
    Ok(())
}

/// Prints the way in and opens a browser, without the token: other accounts of
/// this machine can read a command line.
pub async fn open(
    pairing: &dyn StartupPairing,
    reach: Reach<'_>,
    origin: &str,
    browser: bool,
) -> Result<(), HookError> {
    let url = pairing.pairing_url(origin).await?;
    tracing::info!("Authentication required. Open talia using the pairing URL.");
    print(&format!("  pairingUrl: {url}"));
    if let Some(warning) = beyond_this_machine(reach, false) {
        print(&warning);
    }
    if browser {
        browse(origin);
    }
    Ok(())
}

/// Opens a browser at `address`; false when there is none.
pub fn browse(address: &str) -> bool {
    let program = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let opened = Command::new(program)
        .arg(address)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    if opened.is_err() {
        tracing::info!("No browser could be opened.");
    }
    opened.is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn details_hold_the_token_and_warn_only_when_others_can_listen() {
        let url = "http://10.0.0.2:1/pair#token=AB%2BC";
        let text = headless_text(Reach::Host(Some("10.0.0.2")), "http://10.0.0.2:1", url).unwrap();
        assert!(text.contains("\nToken: AB+C\n"), "{text}");
        assert!(text.contains(&format!("\nPairing URL: {url}\n")));
        // What a phone takes in.
        assert!(text.contains("\nApp link: t3code://pair?pairingUrl=http%3A%2F%2F10.0.0.2"));
        assert!(text.contains(&qr::terminal(url).unwrap()), "{text}");
        assert!(text.contains("more than this machine: 10.0.0.2"), "{text}");
        let every = beyond_this_machine(Reach::Host(Some("0.0.0.0")), false).unwrap();
        assert!(every.contains("every network"), "{every}");
        let lan = beyond_this_machine(Reach::Lan(Ipv4Addr::new(192, 168, 1, 5)), false).unwrap();
        assert!(lan.contains("elsewhere are closed"), "{lan}");
        assert!(lan.contains("on the same network"), "{lan}");
        let alone = beyond_this_machine(Reach::Lan(Ipv4Addr::LOCALHOST), false).unwrap();
        assert!(alone.contains("elsewhere are closed"), "{alone}");
        assert!(alone.contains("No address for other devices"), "{alone}");
        assert_eq!(beyond_this_machine(Reach::Host(Some("::1")), false), None);
        let text = headless_text(Reach::Host(None), "http://127.0.0.1:1", url).unwrap();
        assert!(!text.contains("Warning"));
        assert_eq!(headless_text(Reach::Host(None), "x", "http://x/pair"), None);
        // Under an https address, only the others are plain.
        let served = "https://desktop.tail.ts.net";
        for reach in [
            Reach::Host(Some("0.0.0.0")),
            Reach::Lan(Ipv4Addr::new(192, 168, 1, 5)),
            Reach::Lan(Ipv4Addr::LOCALHOST),
        ] {
            let text = headless_text(reach, served, url).unwrap();
            assert!(text.contains("other addresses use"), "{text}");
            assert!(!text.contains("This address uses plain HTTP"), "{text}");
            assert!(!text.contains("No address for other devices"), "{text}");
        }
    }
}
